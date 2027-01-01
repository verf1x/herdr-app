// Adapted from KirillSachkov/herdr-kit@fceaae27b3f0d7435d512a1f23f1cd91d58eeb40
// (src/update.rs, MIT, see licenses/herdr-kit-MIT.txt).
//! Public release metadata, bounded downloads and provenance. The ZIP reader
//! only accepts a Signed file and never reopens a selected local path.
use crate::{Build, Channel, Offer, Problem, Result, Target};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Seek};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tempfile::NamedTempFile;

const CAP: u64 = 512 << 20;
const RELEASES: u64 = 16 << 20;

pub(crate) struct Network {
    pub(crate) curl: PathBuf,
    pub(crate) gh: PathBuf,
}

impl Default for Network {
    fn default() -> Self {
        Self {
            curl: "curl".into(),
            gh: "gh".into(),
        }
    }
}

pub(crate) struct Signed(File);
impl Signed {
    #[cfg(all(test, any(windows, target_os = "linux")))]
    pub(crate) fn fixture(file: File) -> Self {
        Self(file)
    }

    pub(crate) fn file(self) -> File {
        self.0
    }
}

pub(crate) fn regular(path: &Path) -> Result<File> {
    #[cfg(windows)]
    let file = crate::windows::regular(path)?;
    #[cfg(unix)]
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(Problem::Storage);
    }
    Ok(file)
}

pub(crate) fn sum(file: &mut File) -> Result<String> {
    if file.metadata()?.len() > CAP {
        return Err(Problem::Checksum);
    }
    let mut sha = Sha256::new();
    file.rewind()?;
    let count = io::copy(&mut file.take(CAP + 1), &mut sha)?;
    if count > CAP {
        return Err(Problem::Checksum);
    }
    file.rewind()?;
    Ok(format!("{:x}", sha.finalize()))
}

fn check(file: &mut File, build: &Build) -> Result<()> {
    if sum(file)? != build.digest {
        return Err(Problem::Checksum);
    }
    Ok(())
}

pub(crate) fn run(command: &mut Command, seconds: u64) -> io::Result<bool> {
    let command = client::background(command)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let end = Instant::now() + Duration::from_secs(seconds);
    let mut child = loop {
        match command.spawn() {
            // Another child of ours, not yet at its own program, still holds
            // the file just unpacked. Nothing has started.
            Err(e) if e.kind() == io::ErrorKind::ExecutableFileBusy && Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(20));
            }
            child => break child?,
        }
    };
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.success());
        }
        if Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

impl Network {
    fn fetch(&self, root: &Path, url: &str, limit: u64, seconds: u64) -> Result<NamedTempFile> {
        let temp = NamedTempFile::new_in(root)?;
        let mut cmd = Command::new(&self.curl);
        cmd.args([
            "-q",
            "--fail",
            "--silent",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "10",
            "--user-agent",
            "herdr-desktop-updater",
            "--max-time",
        ])
        .arg(seconds.to_string())
        .arg("--max-filesize")
        .arg(limit.to_string())
        .arg("--output")
        .arg(temp.path())
        .arg(url);
        if !run(&mut cmd, seconds + 2).unwrap_or_default()
            || temp.as_file().metadata()?.len() > limit
        {
            return Err(Problem::Download);
        }
        Ok(temp)
    }

    pub(crate) fn find(
        &self,
        root: &Path,
        channel: &Channel,
        pinned: Option<&str>,
    ) -> Result<Offer> {
        let target = Target::here()?;
        let url = channel.endpoint(pinned)?;
        let mut bytes = vec![];
        self.fetch(root, &url, RELEASES, 25)?
            .take(RELEASES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > RELEASES {
            return Err(Problem::Download);
        }
        channel.choose(&bytes, target, pinned)
    }

    pub(crate) fn cache(&self, root: &Path, build: &Build) -> Result<()> {
        build.validate()?;
        let path = root.join("package.zip");
        if let Ok(mut file) = regular(&path)
            && check(&mut file, build).is_ok()
        {
            return Ok(());
        }
        let url = format!(
            "https://github.com/{}/releases/download/{}/{}",
            build.repo,
            build.tag,
            Target::here()?.file()
        );
        let mut temp = self.fetch(root, &url, CAP, 180)?;
        check(temp.as_file_mut(), build)?;
        temp.persist(&path).map_err(|_| Problem::Storage)?;
        Ok(())
    }

    /// The caller can replace or move a local archive at any point. Keep the
    /// exact bytes checked by gh in a private file until extraction finishes.
    pub(crate) fn verify(
        &self,
        root: &Path,
        build: &Build,
        local: Option<&Path>,
    ) -> Result<Signed> {
        build.validate()?;
        let private;
        let path = if let Some(path) = local {
            let from = regular(path)?;
            private = {
                let mut out = NamedTempFile::new_in(root)?;
                if io::copy(&mut from.take(CAP + 1), out.as_file_mut())? > CAP {
                    return Err(Problem::Checksum);
                }
                out
            };
            private.path().to_owned()
        } else {
            root.join("package.zip")
        };
        let mut file = regular(&path)?;
        check(&mut file, build)?;
        let mut cmd = Command::new(&self.gh);
        cmd.env("GH_PROMPT_DISABLED", "1")
            .args(["attestation", "verify"])
            .arg(&path)
            .args([
                "--hostname",
                "github.com",
                "--repo",
                &build.repo,
                "--deny-self-hosted-runners",
                "--signer-workflow",
            ])
            .arg(format!("{}/.github/workflows/release.yml", build.repo));
        if let Some((branch, commit)) = build.commit() {
            cmd.args(["--source-digest", commit, "--source-ref"])
                .arg(format!("refs/heads/{branch}"));
        } else {
            cmd.arg("--source-ref")
                .arg(format!("refs/tags/{}", build.tag));
        }
        match run(&mut cmd, 90) {
            Ok(true) => {
                check(&mut file, build)?;
                Ok(Signed(file))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Err(Problem::MissingGh),
            _ => Err(Problem::Proof),
        }
    }

    pub(crate) fn clear(root: &Path) {
        let _ = fs::remove_file(root.join("package.zip"));
    }
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::TempDir;

    /// Written by another process. One that a parallel test is starting would
    /// keep our own handle open, and Linux runs no file that is open for writing.
    pub(crate) fn program(root: &Path, name: &str, body: &str) -> PathBuf {
        let path = root.join(name);
        let body = format!("#!/bin/sh\nset -eu\ncd \"$(dirname \"$0\")\"\n{body}\n");
        let write = "printf %s \"$2\" > \"$1\" && chmod 700 \"$1\"";
        let mut writer = Command::new("/bin/sh");
        writer.args(["-c", write, "sh"]).arg(&path).arg(body);
        assert!(writer.status().unwrap().success());
        path
    }

    fn rig() -> (TempDir, Network, Build) {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        fs::write(dir.join("site.zip"), b"shop").unwrap();
        let net = Network {
            curl: program(
                dir,
                "curl",
                r#"printf '%s\n' "$@" >> downloads
while [ "$1" != "--output" ]; do shift; done
cp site.zip "$2""#,
            ),
            gh: program(
                dir,
                "gh",
                r#"printf '%s\n' "$@" > verification
test "$1" = attestation && test "$2" = verify && test -f "$3"
test ! -f reject"#,
            ),
        };
        let build = Build {
            repo: "verf1x/herdr-app".into(),
            tag: "v1.0.0".into(),
            digest: format!("{:x}", Sha256::digest(b"shop")),
        };
        (root, net, build)
    }

    #[test]
    fn prefetch_reuses_only_verified_bytes_and_cleans_partial_files() {
        let (root, net, build) = rig();
        let dir = root.path();
        net.cache(dir, &build).unwrap();
        net.cache(dir, &build).unwrap();
        let calls = fs::read_to_string(dir.join("downloads")).unwrap();
        assert_eq!(calls.matches("--output").count(), 1);
        assert!(calls.contains("--proto-redir\n=https\n"));
        assert!(calls.contains(&format!(
            "https://github.com/verf1x/herdr-app/releases/download/v1.0.0/{}",
            Target::here().unwrap().file()
        )));
        fs::write(dir.join("package.zip"), b"damaged").unwrap();
        net.cache(dir, &build).unwrap();
        assert_eq!(fs::read(dir.join("package.zip")).unwrap(), b"shop");
        Network::clear(dir);
        fs::write(dir.join("site.zip"), b"partial").unwrap();
        let count = dir.read_dir().unwrap().count();
        assert_eq!(net.cache(dir, &build), Err(Problem::Checksum));
        assert_eq!(dir.read_dir().unwrap().count(), count);
        assert!(!dir.join("package.zip").exists());
    }

    #[test]
    fn provenance_is_for_the_exact_workflow_tag_or_branch_and_commit() {
        let (root, net, mut build) = rig();
        let dir = root.path();
        net.cache(dir, &build).unwrap();
        let mut bytes = vec![];
        net.verify(dir, &build, None)
            .unwrap()
            .file()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, b"shop");
        let proof = || fs::read_to_string(dir.join("verification")).unwrap();
        assert!(proof().contains("--repo\nverf1x/herdr-app\n--deny-self-hosted-runners\n--signer-workflow\nverf1x/herdr-app/.github/workflows/release.yml\n--source-ref\nrefs/tags/v1.0.0\n"));
        let sha = "a".repeat(40);
        build.tag = format!("build-site-new-{sha}");
        net.verify(dir, &build, None).unwrap();
        assert!(proof().contains(&format!(
            "--source-digest\n{sha}\n--source-ref\nrefs/heads/site-new\n"
        )));
        fs::write(dir.join("reject"), b"").unwrap();
        assert!(matches!(net.verify(dir, &build, None), Err(Problem::Proof)));
        fs::remove_file(&net.gh).unwrap();
        assert!(matches!(
            net.verify(dir, &build, None),
            Err(Problem::MissingGh)
        ));
    }

    #[test]
    fn local_packages_need_the_same_proof_and_are_never_reopened() {
        let (root, net, build) = rig();
        let dir = root.path();
        let path = dir.join("site.zip");
        let held = net.verify(dir, &build, Some(&path)).unwrap();
        assert!(
            !fs::read_to_string(dir.join("verification"))
                .unwrap()
                .contains("site.zip")
        );
        fs::write(&path, b"replaced").unwrap();
        let mut bytes = vec![];
        held.file().read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"shop");
        assert!(matches!(
            net.verify(dir, &build, Some(&path)),
            Err(Problem::Checksum)
        ));
        symlink(&path, dir.join("link")).unwrap();
        assert!(matches!(
            net.verify(dir, &build, Some(&dir.join("link"))),
            Err(Problem::Storage)
        ));
        fs::write(&path, b"shop").unwrap();
        fs::write(dir.join("reject"), b"").unwrap();
        let count = dir.read_dir().unwrap().count();
        assert!(matches!(
            net.verify(dir, &build, Some(&path)),
            Err(Problem::Proof)
        ));
        assert_eq!(dir.read_dir().unwrap().count(), count);
        assert!(!dir.join("downloads").exists());
    }
}
