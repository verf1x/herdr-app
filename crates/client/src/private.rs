//! Windows profile files. Inspect the opened object before reading a key,
//! changing its permissions or writing any data. A junction or hard link
//! must not turn a lock or log into a write to another file.
use std::fs::{self, File};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{
    GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    GetSecurityInfo, SE_FILE_OBJECT, SetSecurityInfo,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_REVISION, AddAccessAllowedAceEx,
    DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetTokenInformation, InitializeAcl,
    InitializeSecurityDescriptor, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR,
    SUB_CONTAINERS_AND_OBJECTS_INHERIT, SetSecurityDescriptorControl, SetSecurityDescriptorDacl,
    SetSecurityDescriptorOwner, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CREATE_NEW, CreateDirectoryW, CreateFileW, DELETE, FILE_ALL_ACCESS,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, GetFileInformationByHandle, READ_CONTROL, WRITE_DAC,
};
use windows_sys::Win32::System::SystemServices::{
    ACCESS_ALLOWED_ACE_TYPE, SECURITY_DESCRIPTOR_REVISION,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

fn denied<T>(reason: &'static str) -> io::Result<T> {
    Err(io::Error::new(io::ErrorKind::PermissionDenied, reason))
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn info(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut meta = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the file outlives the call and Windows fills a single record.
    unsafe { check(GetFileInformationByHandle(file.as_raw_handle(), &mut meta))? };
    Ok(meta)
}

/// Equivalent to the device and inode of an open history file.
pub fn identity(file: &File) -> io::Result<(u64, u64)> {
    let meta = info(file)?;
    Ok((
        meta.dwVolumeSerialNumber.into(),
        (u64::from(meta.nFileIndexHigh) << 32) | u64::from(meta.nFileIndexLow),
    ))
}

/// An explicitly selected source may have inherited permissions. Inspect
/// its file type and links without taking ownership or changing its ACL.
pub fn open_import(path: &Path) -> io::Result<File> {
    let Some(parent) = path.parent() else {
        return denied("missing import directory");
    };
    let _directory = pin_directory(parent)?;
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = info(&file)?;
    if meta.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0
        || meta.nNumberOfLinks != 1
        || !file.metadata()?.is_file()
    {
        return denied("invalid import source");
    }
    Ok(file)
}

struct Descriptor(PSECURITY_DESCRIPTOR);
impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: GetSecurityInfo allocates this descriptor with LocalAlloc.
        unsafe { LocalFree(self.0) };
    }
}

/// The returned SID lives in the caller's aligned token buffer.
fn account(user: &mut [usize; 32]) -> io::Result<PSID> {
    // SAFETY: this pseudo-handle always refers to the current process.
    account_of(unsafe { GetCurrentProcess() }, user)
}

pub(crate) fn same_account(process: &OwnedHandle) -> bool {
    let (mut me, mut them) = ([0; 32], [0; 32]);
    let (Ok(mine), Ok(theirs)) = (
        account(&mut me),
        account_of(process.as_raw_handle(), &mut them),
    ) else {
        return false;
    };
    // SAFETY: both aligned token buffers remain alive throughout the call.
    unsafe { EqualSid(mine, theirs) != 0 }
}

fn account_of(
    process: windows_sys::Win32::Foundation::HANDLE,
    user: &mut [usize; 32],
) -> io::Result<PSID> {
    let mut token = null_mut();
    // SAFETY: OpenProcessToken returns an owned process-token handle.
    let token = unsafe {
        check(OpenProcessToken(process, TOKEN_QUERY, &mut token))?;
        OwnedHandle::from_raw_handle(token)
    };
    let mut needed = 0;
    // SAFETY: the successful call writes TOKEN_USER at the start of user.
    unsafe {
        check(GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            user.as_mut_ptr().cast(),
            size_of_val(user) as u32,
            &mut needed,
        ))?;
        Ok((*user.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

fn inheritance(folder: bool) -> u32 {
    if folder {
        SUB_CONTAINERS_AND_OBJECTS_INHERIT
    } else {
        0
    }
}

fn grants(sid: PSID, flags: u32, bytes: &mut [u32; 32]) -> io::Result<*mut ACL> {
    let acl = bytes.as_mut_ptr().cast::<ACL>();
    // SAFETY: DWORD aligned storage fits the ACL and one maximum-sized SID.
    // The calling scope retains the token throughout construction.
    unsafe {
        check(InitializeAcl(acl, size_of_val(bytes) as u32, ACL_REVISION))?;
        check(AddAccessAllowedAceEx(
            acl,
            ACL_REVISION,
            flags,
            FILE_ALL_ACCESS,
            sid,
        ))?;
    }
    Ok(acl)
}

/// An elevated token can default to a group owner. Supply both the process
/// user and a private ACL at creation, before even an empty file is visible.
fn create<T>(
    path: &Path,
    folder: bool,
    make: impl FnOnce(*const u16, &SECURITY_ATTRIBUTES) -> io::Result<T>,
) -> io::Result<T> {
    // Rust expands a long path before calling the Windows file APIs. Do the
    // same for CreateDirectoryW/CreateFileW, without resolving the leaf (it
    // must not exist). The parent has already passed check_folder.
    let extended;
    let path = if path.as_os_str().encode_wide().count() >= 248 {
        let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let leaf = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        extended = parent.canonicalize()?.join(leaf);
        &extended
    } else {
        path
    };
    let mut name: Vec<_> = path.as_os_str().encode_wide().collect();
    if name.contains(&0) || name.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    name.push(0);
    let mut user = [0usize; 32];
    let sid = account(&mut user)?;
    let mut bytes = [0u32; 32];
    let acl = grants(sid, inheritance(folder), &mut bytes)?;
    let mut desc = SECURITY_DESCRIPTOR::default();
    let raw = (&raw mut desc).cast();
    // SAFETY: all fields of the absolute descriptor refer to storage in
    // this frame. Only synchronous creation uses it.
    unsafe {
        check(InitializeSecurityDescriptor(
            raw,
            SECURITY_DESCRIPTOR_REVISION,
        ))?;
        check(SetSecurityDescriptorOwner(raw, sid, 0))?;
        check(SetSecurityDescriptorDacl(raw, 1, acl, 0))?;
        check(SetSecurityDescriptorControl(
            raw,
            SE_DACL_PROTECTED,
            SE_DACL_PROTECTED,
        ))?;
    }
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: raw,
        bInheritHandle: 0,
    };
    make(name.as_ptr(), &attributes)
}

fn create_file(path: &Path, access: u32) -> io::Result<File> {
    create(path, false, |name, security| {
        // SAFETY: create supplies a terminated path and a descriptor that
        // live through the call. CREATE_NEW cannot modify an existing entry.
        unsafe {
            let handle = CreateFileW(
                name,
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                security,
                CREATE_NEW,
                FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            );
            if handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            Ok(File::from_raw_handle(handle))
        }
    })
}

/// The descriptor and the current user's token storage stay alive for
/// the comparison. No ACL or SID borrowed from them escapes this function.
fn protect(file: &File, folder: bool, adjust: bool) -> io::Result<()> {
    let meta = info(file)?;
    if meta.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (meta.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != folder
        || !folder && meta.nNumberOfLinks != 1
    {
        return denied("unexpected file type, reparse point or additional link in private storage");
    }
    let raw = file.as_raw_handle();
    let (mut owner, mut acl, mut descriptor) = (null_mut(), null_mut(), null_mut());
    // SAFETY: all non-null outputs refer to our own variables. The descriptor
    // owns both the returned owner SID and ACL until it is freed.
    let error = unsafe {
        GetSecurityInfo(
            raw,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut descriptor,
        )
    };
    if error != 0 {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    let _descriptor = Descriptor(descriptor);
    let mut user = [0usize; 32];
    let sid = account(&mut user)?;
    // SAFETY: the descriptor and the caller's token buffer are both live.
    if owner.is_null() || unsafe { EqualSid(owner, sid) } == 0 {
        return denied("the profile entry does not belong to the process user");
    }
    let flags = inheritance(folder);
    // SAFETY: the security descriptor is live. Check the header before
    // treating an entry as ACCESS_ALLOWED_ACE, whose final field starts a SID.
    unsafe {
        let mut entry = null_mut();
        if !acl.is_null()
            && (*acl).AceCount == 1
            && GetAce(acl, 0, &mut entry) != 0
            && (*entry.cast::<ACE_HEADER>()).AceType as u32 == ACCESS_ALLOWED_ACE_TYPE
        {
            let ace = &*entry.cast::<ACCESS_ALLOWED_ACE>();
            if ace.Mask == FILE_ALL_ACCESS
                && (ace.Header.AceFlags as u32 & flags) == flags
                && EqualSid(sid, (&raw const ace.SidStart) as PSID) != 0
            {
                return Ok(());
            }
        }
    }
    if !adjust {
        return denied("the profile entry is not private to its owner");
    }
    let mut bytes = [0u32; 32];
    let acl = grants(sid, flags, &mut bytes)?;
    // SAFETY: the handle and the one-user ACL outlive this call. We never
    // change the owner of an existing entry.
    let error = unsafe {
        SetSecurityInfo(
            raw,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            acl,
            null(),
        )
    };
    if error != 0 {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    Ok(())
}

pub(crate) fn check_folder(folder: &Path) -> io::Result<()> {
    for path in folder.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        match fs::symlink_metadata(path) {
            Ok(meta)
                if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 =>
            {
                return denied("the profile path crosses a reparse point or non-directory");
            }
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

/// Keep a user-selected folder in place until the form is closed. Do not
/// create a directory or change the permissions of an existing one.
pub fn pin_directory(folder: &Path) -> io::Result<File> {
    check_folder(folder)?;
    let dir = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(folder)?;
    let attributes = info(&dir)?.dwFileAttributes;
    if attributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)
        != FILE_ATTRIBUTE_DIRECTORY
    {
        return denied("invalid folder");
    }
    Ok(dir)
}

pub fn directory(folder: &Path) -> io::Result<()> {
    check_folder(folder)?;
    if !folder.try_exists()? {
        if let Some(parent) = folder.parent() {
            fs::create_dir_all(parent)?;
        }
        check_folder(folder)?;
        let result = create(folder, true, |name, security| {
            // SAFETY: both inputs are owned by the enclosing call.
            unsafe { check(CreateDirectoryW(name, security)) }
        });
        if let Err(error) = result
            && error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(error);
        }
    }
    let dir = File::options()
        .access_mode(READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(folder)?;
    protect(&dir, true, true)
}

/// Check an existing profile without creating it or changing its ACL.
pub fn verify_directory(folder: &Path) -> io::Result<()> {
    check_folder(folder)?;
    let dir = File::options()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(folder)?;
    protect(&dir, true, false)
}

pub fn open_read(path: &Path) -> io::Result<File> {
    existing(path, GENERIC_READ)
}

/// Hold one verified private file for inspection. No writer or replacement
/// can race the check of its contents with removal through the same handle.
pub struct Removable(File);

impl Removable {
    pub fn open(path: &Path) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            verify_directory(dir)?;
        }
        let file = File::options()
            .access_mode(GENERIC_READ | DELETE)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        protect(&file, false, false)?;
        Ok(Self(file))
    }

    pub fn file(&self) -> &File {
        &self.0
    }

    pub fn remove(self) -> io::Result<()> {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
        };
        protect(&self.0, false, false)?;
        let info = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: the live handle names exactly the checked object and the
        // buffer remains valid for the duration of this synchronous call.
        unsafe {
            check(SetFileInformationByHandle(
                self.0.as_raw_handle(),
                FileDispositionInfo,
                (&raw const info).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            ))
        }
    }
}

/// A verified read-only handoff can have its timestamp refreshed or its
/// read-only flag removed on expiry. Do not grant write access to its data.
pub fn open_attributes(path: &Path) -> io::Result<File> {
    existing(path, GENERIC_READ | FILE_WRITE_ATTRIBUTES)
}

fn existing(path: &Path, access: u32) -> io::Result<File> {
    if let Some(dir) = path.parent() {
        check_folder(dir)?;
    }
    let file = File::options()
        .access_mode(access)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    protect(&file, false, false)?;
    Ok(file)
}

/// Open without truncating. Only the verified handle can be written to.
pub fn open_rw(path: &Path) -> io::Result<File> {
    if let Some(dir) = path.parent() {
        check_folder(dir)?;
    }
    let access = GENERIC_READ | GENERIC_WRITE | WRITE_DAC;
    let file = match create_file(path, access) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => File::options()
            .access_mode(access)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?,
        Err(e) => return Err(e),
    };
    protect(&file, false, true)?;
    Ok(file)
}

pub(crate) fn staged(dir: &Path) -> io::Result<tempfile::NamedTempFile> {
    check_folder(dir)?;
    // Keep the handle used for the ACL check through to publication. Use
    // normal attributes from the beginning, even if a reader keeps its
    // handle open for the entire lifetime of this file.
    let file = tempfile::Builder::new().make_in(dir, |name| {
        create_file(name, GENERIC_READ | GENERIC_WRITE | DELETE | WRITE_DAC)
    })?;
    protect(file.as_file(), false, true)?;
    Ok(file)
}

/// MoveFileExW can refuse a replacement while another window is reading
/// the old file. FileRenameInfoEx lets existing readers finish on that
/// version while a new open sees the complete replacement.
pub(crate) fn replace(mut file: tempfile::NamedTempFile, path: &Path) -> io::Result<()> {
    use windows_sys::Win32::Foundation::{
        ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_RENAME_INFO, FileRenameInfoEx, SetFileInformationByHandle,
    };
    use windows_sys::Win32::System::WindowsProgramming::{
        FILE_RENAME_FLAG_POSIX_SEMANTICS, FILE_RENAME_FLAG_REPLACE_IF_EXISTS,
    };
    let absolute = std::path::absolute(path)?;
    let name = absolute.as_os_str().encode_wide().collect::<Vec<_>>();
    if name.contains(&0) || name.len() > 32767 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let bytes = size_of_val(name.as_slice());
    let len = size_of::<FILE_RENAME_INFO>() + bytes;
    let mut buffer = vec![0usize; len.div_ceil(size_of::<usize>())];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: the aligned, zeroed record has room for the entire UTF-16
    // path and trailing NUL. The count excludes that NUL. The temporary
    // file and record both stay alive throughout the synchronous call.
    let renamed = unsafe {
        (*info).Anonymous.Flags =
            FILE_RENAME_FLAG_REPLACE_IF_EXISTS | FILE_RENAME_FLAG_POSIX_SEMANTICS;
        (*info).FileNameLength = bytes as u32;
        std::ptr::copy_nonoverlapping(
            name.as_ptr(),
            (&raw mut (*info).FileName).cast(),
            name.len(),
        );
        SetFileInformationByHandle(
            file.as_file().as_raw_handle(),
            FileRenameInfoEx,
            info.cast(),
            len as u32,
        )
    };
    if renamed != 0 {
        file.disable_cleanup(true);
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if matches!(
        error.raw_os_error().map(|n| n as u32),
        Some(ERROR_INVALID_FUNCTION | ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED)
    ) {
        // Older filesystems can still perform an ordinary atomic move.
        // Never unlink the destination to get around a failed rename.
        file.persist(path)?;
        return Ok(());
    }
    Err(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn importing_settings_leaves_the_source_alone_and_rejects_an_extra_link() -> io::Result<()> {
        let home = tempfile::tempdir()?;
        let source = home.path().join("shared.json");
        fs::write(&source, b"{}")?;
        assert_eq!(io::read_to_string(open_import(&source)?)?, "{}");
        fs::hard_link(&source, home.path().join("settings.json"))?;
        assert!(open_import(&source).is_err());
        assert_eq!(fs::read_to_string(&source)?, "{}");
        Ok(())
    }

    #[test]
    fn a_deep_private_profile_and_its_file_keep_their_owner() -> io::Result<()> {
        let parent = tempfile::tempdir()?;
        let mut dir = parent.path().to_owned();
        for _ in 0..5 {
            dir.push("склад магазина ".repeat(6).trim_end());
        }
        directory(&dir)?;
        verify_directory(&dir)?;
        let path = dir.join("новый файл");
        let handle = create_file(&path, GENERIC_READ | GENERIC_WRITE)?;
        protect(&handle, false, false)?;
        assert_eq!(identity(&handle)?, identity(&open_rw(&path)?)?);
        Ok(())
    }

    #[test]
    fn a_new_private_file_is_owned_and_readable_before_publication() -> io::Result<()> {
        let parent = tempfile::tempdir()?;
        let folder = parent.path().join("shop tools").join("склад");
        directory(&folder)?;
        verify_directory(&folder)?;
        let path = folder.join("new");
        let handle = create_file(&path, GENERIC_READ | GENERIC_WRITE)?;
        protect(&handle, false, false)?;
        assert_eq!(identity(&handle)?, identity(&open_read(&path)?)?);
        assert_eq!(
            create_file(&path, GENERIC_READ | GENERIC_WRITE)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        Ok(())
    }

    #[test]
    fn profile_ownership_and_inheritance_cover_existing_and_new_files() -> io::Result<()> {
        let parent = tempfile::tempdir()?;
        let profile = parent.path().join("Мой проект");
        assert!(verify_directory(&profile).is_err());
        assert!(!profile.exists());
        directory(&profile)?;
        verify_directory(&profile)?;
        let path = profile.join("journal.db");
        fs::write(&path, "shop")?;
        let original = identity(&open_read(&path)?)?;
        let alias = parent.path().join("link");
        fs::hard_link(&path, &alias)?;
        assert!(open_rw(&path).is_err() && open_read(&alias).is_err());
        fs::remove_file(alias)?;
        assert_eq!(identity(&open_rw(&path)?)?, original);
        assert_eq!(fs::read_to_string(path)?, "shop");
        Ok(())
    }

    #[test]
    fn a_junction_cannot_redirect_the_home_or_read_another_profiles_key() -> io::Result<()> {
        let parent = tempfile::tempdir()?;
        let profile = parent.path().join("shop");
        let other = parent.path().join("other");
        directory(&profile)?;
        let key = profile.join("engine.key");
        crate::create_private(&key, b"private")?;
        let made = crate::background(&mut std::process::Command::new("cmd.exe"))
            .current_dir(parent.path())
            .args(["/D", "/C", "mklink", "/J", "other", "shop"])
            .output()?;
        assert!(made.status.success(), "{made:?}");
        assert!(verify_directory(&other).is_err());
        assert!(directory(&other.join("run")).is_err());
        assert!(open_read(&other.join("engine.key")).is_err());
        assert!(crate::replace_private(&other.join("engine.key"), b"redirected").is_err());
        assert!(!profile.join("run").exists());
        assert_eq!(fs::read(key)?, b"private");
        fs::remove_dir(other)?;
        Ok(())
    }
}
