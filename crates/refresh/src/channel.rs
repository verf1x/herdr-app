// Adapted from KirillSachkov/herdr-kit@fceaae27b3f0d7435d512a1f23f1cd91d58eeb40
// (src/update.rs, MIT, see licenses/herdr-kit-MIT.txt).
use crate::{Problem, Result};
use semver::Version;
use serde::{Deserialize, Serialize};

pub const REPOSITORY: &str = "verf1x/herdr-app";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    #[default]
    Release,
    Preview,
    Main,
    Custom {
        repo: String,
        branch: String,
    },
    Off,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Build {
    pub repo: String,
    pub tag: String,
    pub digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    pub build: Build,
    pub notes: String,
}

/// Package names and download URLs come from this program, never from a
/// release description or a package author.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    os: &'static str,
    arch: &'static str,
}

impl Target {
    pub fn here() -> Result<Self> {
        Self::new(std::env::consts::OS, std::env::consts::ARCH)
    }

    pub fn new(os: &str, arch: &str) -> Result<Self> {
        let os = match os {
            "macos" => "macos",
            "linux" => "linux",
            "windows" => "windows",
            _ => return Err(Problem::Platform),
        };
        let arch = match arch {
            "x86_64" => "x64",
            "aarch64" => "arm64",
            _ => return Err(Problem::Platform),
        };
        Ok(Self { os, arch })
    }

    pub fn file(self) -> String {
        format!("herdr-native-{}-{}.zip", self.os, self.arch)
    }
}

fn plain(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && !s.contains("..")
        && !s.ends_with(['.', '/'])
        && !s.starts_with(['.', '-'])
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn sha(s: &str, size: usize) -> bool {
    s.len() == size && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn release(tag: &str) -> Option<Version> {
    let v = tag.strip_prefix('v')?;
    plain(tag).then(|| Version::parse(v).ok())?
}

impl Build {
    pub(crate) fn validate(&self) -> Result<()> {
        let Some((owner, name)) = self.repo.split_once('/') else {
            return Err(Problem::Source);
        };
        if !plain(owner) || !plain(name) || !plain(&self.tag) {
            return Err(Problem::Source);
        }
        if !sha(&self.digest, 64) {
            return Err(Problem::Checksum);
        }
        if release(&self.tag).is_none() && self.commit().is_none() {
            return Err(Problem::Source);
        }
        Ok(())
    }

    pub(crate) fn commit(&self) -> Option<(&str, &str)> {
        let (branch, commit) = self.tag.strip_prefix("build-")?.rsplit_once('-')?;
        (plain(branch) && !branch.ends_with(".lock") && sha(commit, 40)).then_some((branch, commit))
    }

    pub(crate) fn older_than(&self, current: &Self) -> bool {
        if current.repo != self.repo {
            return false;
        }
        match (release(&self.tag), release(&current.tag)) {
            (Some(new), Some(old)) => new < old,
            _ => false,
        }
    }
}

impl Channel {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Release | Self::Off => Ok(()),
            _ => Err(Problem::Source),
        }
    }

    pub fn repo(&self) -> &str {
        REPOSITORY
    }

    pub(crate) fn accepts(&self, build: &Build) -> bool {
        if self.validate().is_err() || build.validate().is_err() || build.repo != self.repo() {
            return false;
        }
        release(&build.tag).is_some_and(|v| v.pre.is_empty())
    }

    pub fn endpoint(&self, pinned: Option<&str>) -> Result<String> {
        self.validate()?;
        let base = format!("https://api.github.com/repos/{}/releases", self.repo());
        match pinned {
            Some(tag) if release(tag).is_some_and(|v| v.pre.is_empty()) => {
                Ok(format!("{base}/tags/{tag}"))
            }
            Some(_) => Err(Problem::Source),
            None => Ok(format!("{base}/latest")),
        }
    }

    pub fn choose(&self, json: &[u8], target: Target, pinned: Option<&str>) -> Result<Offer> {
        self.endpoint(pinned)?;
        let rows: Releases = serde_json::from_slice(json).map_err(|_| Problem::Download)?;
        let rows = match rows {
            Releases::List(rows) => rows,
            Releases::One(row) => vec![row],
        };
        let row = rows
            .into_iter()
            .find(|row| {
                if row.draft || pinned.is_some_and(|t| t != row.tag_name) {
                    return false;
                }
                !row.prerelease && release(&row.tag_name).is_some_and(|v| v.pre.is_empty())
            })
            .ok_or(Problem::NoBuild)?;
        let file = target.file();
        let asset = row
            .assets
            .iter()
            .find(|a| a.name == file)
            .ok_or(Problem::Platform)?;
        let digest = asset
            .digest
            .as_deref()
            .and_then(|d| d.strip_prefix("sha256:"))
            .ok_or(Problem::Checksum)?;
        let build = Build {
            repo: self.repo().to_owned(),
            tag: row.tag_name,
            digest: digest.to_ascii_lowercase(),
        };
        build.validate()?;
        Ok(Offer {
            build,
            notes: row
                .body
                .as_deref()
                .unwrap_or_default()
                .chars()
                .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                .take(3500)
                .collect(),
        })
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Releases {
    One(Release),
    List(Vec<Release>),
}
#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
}
