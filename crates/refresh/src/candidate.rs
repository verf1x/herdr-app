//! Local CI candidates only. Production installation still requires an attestation.
use super::*;
use anyhow::ensure;
use std::fs;
use std::io::Write;
use std::path::Path;
use zip::{ZipWriter, write::SimpleFileOptions};

fn pack(bin: &Path, core: &Path, out: &Path, tag: &str, probe: bool) -> anyhow::Result<()> {
    Channel::Release.endpoint(Some(tag))?;
    ensure!(core.is_absolute(), "DESKTOP_CORE_DIR must be absolute");
    let target = Target::here()?.file();
    let wire = talk::wire::VERSION;
    let manifest = package::Manifest {
        format: 2,
        repo: REPOSITORY.into(),
        tag: tag.into(),
        target: target.clone(),
        wire,
    };
    fs::create_dir(out)?;
    let launcher = bin.join(layout::executable("herdr-desktop-launcher"));
    let mut zip = ZipWriter::new(fs::File::create_new(out.join(&target))?);
    let options = SimpleFileOptions::default();
    for (name, executable) in package::files(manifest.format)? {
        zip.start_file(&name, options)?;
        if let Some(relative) = name.strip_prefix("core/") {
            std::io::copy(&mut network::regular(&core.join(relative))?, &mut zip)?;
        } else if executable {
            let path = match name.strip_prefix("bin/").unwrap().trim_end_matches(".exe") {
                "window" => bin.join(layout::executable("herdr-app")),
                "herdr-desktop" => launcher.clone(),
                "herdr-native-engine" => bin.join(layout::executable("herdr-native-engine")),
                _ => anyhow::bail!("unexpected program {name}"),
            };
            std::io::copy(&mut network::regular(&path)?, &mut zip)?;
        } else {
            match name.as_str() {
                "build.json" => serde_json::to_writer(&mut zip, &manifest)?,
                "THIRD-PARTY-NOTICES" => {
                    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
                    for file in ["LICENSE", "THIRD-PARTY-NOTICES"] {
                        let bytes = fs::read(repo.join(file))?;
                        ensure!(!bytes.is_empty());
                        zip.write_all(&bytes)?;
                        zip.write_all(b"\n")?;
                    }
                }
                _ => anyhow::bail!("unexpected file {name}"),
            }
        }
    }
    drop(zip.finish()?);
    let mut file = network::regular(&out.join(&target))?;
    let build = Build {
        digest: network::sum(&mut file)?,
        repo: REPOSITORY.into(),
        tag: tag.into(),
    };
    ensure!(Channel::Release.accepts(&build));
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("candidate");
    layout::mkdir(&root)?;
    let layout = Layout::create(&root)?;
    let stage = package::unpack(&layout, &build, network::Signed::fixture(file))?;
    ensure!(package::inspect(stage.path(), &build)? == manifest);
    if probe {
        service::check(stage.path(), wire)?;
    }
    let stem = target.strip_suffix(".zip").unwrap();
    let bootstrap = format!("{stem}-launcher{}", std::env::consts::EXE_SUFFIX);
    fs::copy(launcher, out.join(&bootstrap))?;
    let digest = network::sum(&mut network::regular(&out.join(&bootstrap))?)?;
    fs::write(
        out.join("SHA256SUMS"),
        format!("{}  {target}\n{digest}  {bootstrap}\n", build.digest),
    )?;
    Ok(())
}

#[cfg(windows)]
pub(super) fn windows_update_fixtures() -> anyhow::Result<tempfile::TempDir> {
    let path = |key| {
        std::env::var_os(key)
            .map(std::path::PathBuf::from)
            .ok_or_else(|| anyhow::anyhow!("missing {key}"))
    };
    let bin = path("DESKTOP_BIN")?;
    let core = path("DESKTOP_CORE_DIR")?;
    let dir = tempfile::tempdir()?;
    for tag in ["v1.0.0", "v1.1.0"] {
        pack(&bin, &core, &dir.path().join(tag), tag, true)?;
    }
    Ok(dir)
}

#[test]
#[ignore = "requires locally built release binaries"]
fn build_desktop_candidate() -> anyhow::Result<()> {
    let bin = std::env::var("DESKTOP_BIN")?;
    let core = std::env::var_os("DESKTOP_CORE_DIR")
        .ok_or_else(|| anyhow::anyhow!("missing DESKTOP_CORE_DIR"))?;
    let tag = std::env::var("DESKTOP_CANDIDATE_TAG")?;
    pack(
        Path::new(&bin),
        Path::new(&core),
        &Path::new(&bin).join("candidate"),
        &tag,
        true,
    )
}

#[test]
fn candidate_matches_the_installer() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    for bin in ["herdr-app", "herdr-native-engine", "herdr-desktop-launcher"] {
        fs::write(dir.path().join(layout::executable(bin)), bin)?;
    }
    let core = dir.path().join("core");
    for name in package::files(2)?
        .keys()
        .filter(|name| name.starts_with("core/"))
    {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, name)?;
    }
    let out = dir.path().join("out");
    assert!(pack(dir.path(), &core, &out, "v1.0.0-beta", false).is_err());
    pack(dir.path(), &core, &out, "v1.0.0", false)?;
    let target = Target::here()?;
    let digest = network::sum(&mut fs::File::open(out.join(target.file()))?)?;
    let release = serde_json::json!({
        "tag_name":"v1.0.0", "draft":false, "prerelease":false,
        "assets":[{"name":target.file(),"digest":format!("sha256:{digest}")}]
    });
    let offer = Channel::Release.choose(release.to_string().as_bytes(), target, None)?;
    assert_eq!(offer.build.digest, digest);
    assert_eq!(offer.build.repo, REPOSITORY);
    Ok(())
}
