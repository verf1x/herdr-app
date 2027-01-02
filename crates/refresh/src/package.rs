//! The package is a short list of ordinary files. The archive never chooses a
//! destination, file mode or executable name, even after provenance passes.
use crate::layout::{BIN, directory, executable};
use crate::network::{Signed, regular, sum};
use crate::{Build, Layout, Problem, Result, Target};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use tempfile::TempDir;
use zip::ZipArchive;

const LIMIT: u64 = 1 << 30;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Manifest {
    pub format: u32,
    pub repo: String,
    pub tag: String,
    pub target: String,
    pub wire: u32,
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    build: Build,
    files: BTreeMap<String, String>,
}

pub(crate) fn files(format: u32) -> Result<BTreeMap<String, bool>> {
    let mut list = BTreeMap::new();
    for bin in ["herdr-desktop", "herdr-native-engine", "window"] {
        list.insert(format!("{BIN}/{}", executable(bin)), true);
    }
    for file in ["build.json", "THIRD-PARTY-NOTICES"] {
        list.insert(file.into(), false);
    }
    #[cfg(target_os = "macos")]
    for item in [
        "Info.plist",
        "Resources/Native.icns",
        "_CodeSignature/CodeResources",
    ] {
        list.insert(format!("{}/Contents/{item}", crate::layout::APP), false);
    }
    match format {
        1 => {}
        2 => {
            list.insert(format!("core/{}", executable("herdr-core")), true);
            list.insert("core/LICENSE".into(), false);
            list.insert("core/THIRD-PARTY-NOTICES".into(), false);
            #[cfg(windows)]
            {
                list.insert("core/conpty/conpty.dll".into(), false);
                list.insert("core/conpty/x64/OpenConsole.exe".into(), true);
            }
        }
        _ => return Err(Problem::Package),
    }
    Ok(list)
}

fn manifest(reader: impl Read, build: &Build) -> Result<Manifest> {
    let info: Manifest =
        serde_json::from_reader(reader.take(4096)).map_err(|_| Problem::Package)?;
    if info.repo != build.repo
        || info.tag != build.tag
        || info.target != Target::here()?.file()
        || info.wire == 0
    {
        return Err(Problem::Package);
    }
    Ok(info)
}

pub(crate) fn unpack(layout: &Layout, build: &Build, signed: Signed) -> Result<TempDir> {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    builder.permissions(fs::Permissions::from_mode(0o700));
    let stage = builder.prefix(".unpack-").tempdir_in(layout.versions())?;
    let root = stage.path();
    #[cfg(windows)]
    client::private::directory(root)?;
    let mut zip = ZipArchive::new(signed.file()).map_err(|_| Problem::Package)?;
    let info = {
        let entry = zip.by_name("build.json").map_err(|_| Problem::Package)?;
        if entry.size() > 4096 {
            return Err(Problem::Package);
        }
        manifest(entry, build)?
    };
    let names = files(info.format)?;
    if zip.len() != names.len() {
        return Err(Problem::Package);
    }
    let mut seen = BTreeSet::new();
    let mut remaining = LIMIT;
    let mut receipt = Receipt {
        build: build.clone(),
        files: BTreeMap::new(),
    };
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|_| Problem::Package)?;
        let name = entry.name().map_err(|_| Problem::Package)?.into_owned();
        let executable = names.get(&name).ok_or(Problem::Package)?;
        if entry.is_symlink()
            || !entry.is_file()
            || entry.size() == 0
            || entry.size() > remaining
            || !seen.insert(name.clone())
        {
            return Err(Problem::Package);
        }
        let path = root.join(&name);
        let parent = path.parent().ok_or(Problem::Package)?;
        let mut directories = fs::DirBuilder::new();
        let mut options = File::options();
        #[cfg(unix)]
        {
            directories.mode(0o700);
            options.mode(if *executable { 0o700 } else { 0o600 });
        }
        #[cfg(windows)]
        if *executable != name.ends_with(".exe") {
            return Err(Problem::Package);
        }
        directories.recursive(true).create(parent)?;
        directory(parent)?;
        let mut file = options
            .create_new(true)
            .write(true)
            .read(true)
            .open(&path)?;
        let bytes = io::copy(&mut entry.by_ref().take(remaining + 1), &mut file)
            .map_err(|_| Problem::Package)?;
        if bytes != entry.size() {
            return Err(Problem::Package);
        }
        remaining -= bytes;
        receipt.files.insert(name, sum(&mut file)?);
    }
    if manifest(regular(&root.join("build.json"))?, build)? != info {
        return Err(Problem::Package);
    }
    if info.format == 2 {
        let core = root.join("core");
        fs::hard_link(core.join(executable("herdr-core")), core.join(executable("hc")))?;
    }
    let data = serde_json::to_vec(&receipt).map_err(|_| Problem::Storage)?;
    client::create_private(&root.join("verified.json"), &data)?;
    Ok(stage)
}

pub(crate) fn inspect(root: &Path, build: &Build) -> Result<Manifest> {
    directory(root)?;
    let receipt: Receipt =
        serde_json::from_reader(regular(&root.join("verified.json"))?.take(16384))
            .map_err(|_| Problem::Package)?;
    let info = manifest(regular(&root.join("build.json"))?, build)?;
    let names = files(info.format)?;
    if receipt.build != *build || names.len() != receipt.files.len() {
        return Err(Problem::Package);
    }
    for (name, executable) in names {
        let path = root.join(&name);
        let mut parent = path.parent().unwrap();
        while parent != root {
            directory(parent)?;
            parent = parent.parent().ok_or(Problem::Package)?;
        }
        let mut file = regular(&path)?;
        #[cfg(unix)]
        let program = file.metadata()?.permissions().mode() & 0o111 != 0;
        #[cfg(windows)]
        let program = name.ends_with(".exe");
        if receipt.files.get(&name) != Some(&sum(&mut file)?) || program != executable {
            return Err(Problem::Package);
        }
    }
    Ok(info)
}
