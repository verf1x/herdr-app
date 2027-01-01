// Behaviour adapted from KirillSachkov/herdr-kit@0fe9b6676509f299e2064c234807dfd3fac2f44e
// (src/export.rs and actions.js, MIT, see licenses/herdr-kit-MIT.txt).
//! Saving a separate copy. A racing click must never replace a file or a link.
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub fn valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && !matches!(name, "." | "..")
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
        && (!cfg!(windows) || !name.contains(':'))
}

/// A page can suggest a different base name but cannot turn an image into a script.
pub fn suggested<'a>(path: &Path, name: &'a str) -> Option<&'a str> {
    let own = path.extension().unwrap_or_default();
    let given = Path::new(name).extension().unwrap_or_default();
    (valid_name(name) && own.eq_ignore_ascii_case(given)).then_some(name)
}

/// Another process may replace a file between the metadata check and the open.
pub fn regular(path: &Path) -> io::Result<File> {
    let wrong = || io::Error::from(ErrorKind::InvalidInput);
    if !path.metadata()?.is_file() {
        return Err(wrong());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let source = options.open(path)?;
    if !source.metadata()?.is_file() {
        return Err(wrong());
    }
    Ok(source)
}

/// A page may name any URL. Give its request the same directory scope
/// as the preview. Keep the chosen descriptor open through the whole copy.
pub fn from_page(root: &Path, from: &Path, folder: &Path, hint: &str) -> io::Result<PathBuf> {
    use cap_std::{
        ambient_authority,
        fs::{Dir, OpenOptions},
    };
    let relative = from
        .strip_prefix(root)
        .map_err(|_| ErrorKind::PermissionDenied)?;
    let dir = Dir::open_ambient_dir(root, ambient_authority())?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let mut file = dir.open_with(relative, &options)?.into_std();
    if !file.metadata()?.is_file() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let name = match suggested(from, hint) {
        Some(name) => OsStr::new(name),
        None => relative.file_name().ok_or(ErrorKind::InvalidInput)?,
    };
    fs::create_dir_all(folder)?;
    write(folder, name, |out| io::copy(&mut file, out).map(|_| ()))
}

/// The caller chooses whether to create Downloads. Never re-create a folder
/// removed after the system file picker closed.
pub fn copy(from: &Path, folder: &Path, name: Option<&str>) -> io::Result<PathBuf> {
    let mut source = regular(from)?;
    let name = match name {
        Some(name) if valid_name(name) => OsStr::new(name),
        Some(_) => return Err(ErrorKind::InvalidInput.into()),
        None => from.file_name().ok_or(ErrorKind::InvalidInput)?,
    };
    write(folder, name, |output| {
        io::copy(&mut source, output)?;
        Ok(())
    })
}

/// The page can supply only pixels it already displayed. Decode off
/// the UI thread, cap both representations and check the PNG signature.
pub fn inline_png(data: &str) -> io::Result<Vec<u8>> {
    use base64::prelude::{BASE64_STANDARD, Engine as _};
    if data.len() > 32 << 20 {
        return Err(ErrorKind::InvalidData.into());
    }
    let bytes = BASE64_STANDARD
        .decode(data)
        .map_err(|_| ErrorKind::InvalidData)?;
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

pub fn bytes(data: &[u8], folder: &Path, name: &str) -> io::Result<PathBuf> {
    use std::io::Write;
    if !valid_name(name) {
        return Err(ErrorKind::InvalidInput.into());
    }
    write(folder, name.as_ref(), |output| output.write_all(data))
}

fn write(
    folder: &Path,
    name: &OsStr,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<PathBuf> {
    // The temp file lives beside its final name. Publish it only after
    // all bytes are there and the device has reported any errors.
    let mut pending = NamedTempFile::new_in(folder)?;
    fill(pending.as_file_mut())?;
    pending.as_file().sync_all()?;
    for number in 0..10_000 {
        let path = if number == 0 {
            folder.join(name)
        } else {
            let path = Path::new(name);
            let mut next = path.file_stem().unwrap_or(name).to_owned();
            next.push(format!(" ({number})"));
            if let Some(ext) = path.extension() {
                next.push(".");
                next.push(ext);
            }
            folder.join(next)
        };
        match pending.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(err) if err.error.kind() == ErrorKind::AlreadyExists => pending = err.file,
            Err(err) => return Err(err.error),
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

pub fn downloads() -> io::Result<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        if let Ok(result) = std::process::Command::new("xdg-user-dir")
            .arg("DOWNLOAD")
            .output()
            && result.status.success()
            && let Ok(text) = std::str::from_utf8(&result.stdout)
            && Path::new(text.trim()).is_absolute()
        {
            return Ok(text.trim().into());
        }
    }
    let home = std::env::home_dir().ok_or(ErrorKind::NotFound)?;
    Ok(home.join("Downloads"))
}

pub fn to_downloads(path: &Path, name: Option<&str>) -> io::Result<PathBuf> {
    let folder = downloads()?;
    fs::create_dir_all(&folder)?;
    copy(path, &folder, name)
}

/// Read only a regular, bounded file. Convert vectors and the formats the
/// platform knows to a PNG before handing them to the shared raster decoder.
pub fn image(path: &Path) -> io::Result<Vec<u8>> {
    use std::io::Read;
    const MAX: u64 = 64 << 20;
    let input = regular(path)?;
    if input.metadata()?.len() > MAX {
        return Err(ErrorKind::FileTooLarge.into());
    }
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    if matches!(ext.as_str(), "heic" | "heif" | "avif") {
        let temp = tempfile::tempdir()?;
        let png = crate::tools::familiar(path, temp.path()).map_err(|_| ErrorKind::InvalidData)?;
        return image(&png);
    }
    let mut bytes = vec![];
    input.take(MAX + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX {
        return Err(ErrorKind::FileTooLarge.into());
    }
    if ext != "svg" {
        return Ok(bytes);
    }
    use resvg::tiny_skia::{Pixmap, Transform};
    use resvg::usvg::{ImageHrefResolver, Options, Tree};
    let options = Options {
        image_href_resolver: ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            ..Default::default()
        },
        ..Default::default()
    };
    let tree = Tree::from_data(&bytes, &options).map_err(|_| ErrorKind::InvalidData)?;
    let size = tree.size().to_int_size();
    if u64::from(size.width()) * u64::from(size.height()) > 64_000_000 {
        return Err(ErrorKind::FileTooLarge.into());
    }
    let mut img = Pixmap::new(size.width(), size.height()).ok_or(ErrorKind::InvalidData)?;
    resvg::render(&tree, Transform::identity(), &mut img.as_mut());
    img.encode_png().map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, thread};

    #[test]
    fn a_vector_becomes_pixels_without_loading_other_files() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("shop.svg");
        let other = temp.path().join("other.png");
        let mut pixels = resvg::tiny_skia::Pixmap::new(1, 1).unwrap();
        pixels.fill(resvg::tiny_skia::Color::BLACK);
        pixels.save_png(&other).unwrap();
        fs::write(&path, format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="32"><image href="{}" width="50" height="32"/><rect width="8" height="5" fill="red"/></svg>"#,other.display())).unwrap();
        let img = resvg::tiny_skia::Pixmap::decode_png(&image(&path).unwrap()).unwrap();
        assert_eq!((img.width(), img.height()), (50, 32));
        assert_eq!(img.pixel(3, 3).unwrap().red(), 255);
        assert_eq!(img.pixel(31, 21).unwrap().alpha(), 0);
        fs::write(
            &path,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="20000" height="20000"/>"#,
        )
        .unwrap();
        assert_eq!(image(&path).unwrap_err().kind(), ErrorKind::FileTooLarge);
    }

    #[test]
    fn concurrent_saves_keep_the_original_and_each_other() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path();
        let from = folder.join("shop.tar.gz");
        let body = b"\x00\x01\x80\xfe";
        fs::write(&from, body).unwrap();
        thread::scope(|s| {
            for _ in 0..6 {
                s.spawn(|| copy(&from, folder, None).unwrap());
            }
        });
        assert_eq!(folder.read_dir().unwrap().count(), 7);
        assert_eq!(fs::read(from).unwrap(), body);
        for n in 1..=6 {
            let copy = folder.join(format!("shop.tar ({n}).gz"));
            assert_eq!(fs::read(&copy).unwrap(), body);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(copy.metadata().unwrap().permissions().mode() & 0o077, 0);
            }
        }
    }

    #[test]
    fn a_suggested_name_has_no_path_and_keeps_the_type() {
        let photo = Path::new("shop.jpg");
        for bad in [
            "../a.jpg",
            "x/y.jpg",
            r"x\y.jpg",
            "a.txt",
            "a\nb.jpg",
            "a.jpg\u{7f}",
            ".jpg",
        ] {
            assert_eq!(suggested(photo, bad), None);
        }
        assert_eq!(suggested(photo, "Site.JPG"), Some("Site.JPG"));
        assert_eq!(suggested(Path::new("README"), "copy"), Some("copy"));
        for bad in ["", " ", ".", "..", "a/b", r"a\b", "a\0b", "/tmp"] {
            assert!(!valid_name(bad));
        }
    }

    #[test]
    fn a_page_can_only_download_a_file_in_its_read_grant() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("shop");
        let dest = home.path().join("Downloads");
        fs::create_dir(&root).unwrap();
        let src = root.join("b.txt");
        fs::write(&src, "tea").unwrap();
        let outside = home.path().join("site.txt");
        fs::write(&outside, "other").unwrap();
        for path in [&outside, &root.join("../site.txt"), &root] {
            assert!(from_page(&root, path, &dest, "copy.txt").is_err());
        }
        #[cfg(unix)]
        {
            let link = root.join("link.txt");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(from_page(&root, &link, &dest, "copy.txt").is_err());
        }
        assert!(!dest.exists());
        for (requested, actual) in [
            ("receipt.TXT", "receipt.TXT"),
            ("run.command", "b.txt"),
            ("../other.txt", "b (1).txt"),
        ] {
            let file = from_page(&root, &src, &dest, requested).unwrap();
            assert_eq!(file, dest.join(actual));
            assert_eq!(fs::read_to_string(file).unwrap(), "tea");
        }
    }

    #[test]
    fn a_partial_write_never_publishes_any_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path();
        write(folder, "shop".as_ref(), |f| {
            f.write_all(b"first")?;
            Err(ErrorKind::WriteZero.into())
        })
        .unwrap_err();
        copy(folder, folder, None).unwrap_err();
        assert_eq!(folder.read_dir().unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_link_cannot_choose_the_destination() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path();
        let outside = folder.join("other");
        std::os::unix::fs::symlink(&outside, folder.join(".env")).unwrap();
        let saved = bytes(b"shop", folder, ".env").unwrap();
        assert_eq!(saved, folder.join(".env (1)"));
        assert_eq!(fs::read(saved).unwrap(), b"shop");
        assert!(!outside.exists());
        assert!(folder.join(".env").is_symlink());
    }
}
