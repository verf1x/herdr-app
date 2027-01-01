//! Paths at the boundary between Windows and one selected Linux distribution.
// Behaviour follows KirillSachkov/herdr-kit@0fe9b6676509f299e2064c234807dfd3fac2f44e
// (src/windows.rs and src/attach.rs, MIT, licenses/herdr-kit-MIT.txt).
use std::borrow::Cow;

mod selection;
pub use selection::{active, assigned, check_settings, marker};
mod machine;
pub use machine::{Machine, Refused, activate, ask, current};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    distribution: Option<String>,
    drives: Option<String>,
}

pub fn distribution(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '.', ' '])
        && !name.ends_with(['.', ' '])
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' '))
}

fn drives(conf: &str) -> Option<String> {
    let mut automount = false;
    let mut root = "/mnt".to_owned();
    for line in conf.trim_start_matches('\u{feff}').lines() {
        let line = line.split([';', '#']).next()?.trim();
        if line.starts_with('[') {
            automount = line.eq_ignore_ascii_case("[automount]");
        } else if automount && let Some((key, value)) = line.split_once('=') {
            let value = value.trim().trim_matches('"');
            if key.trim().eq_ignore_ascii_case("root") {
                if !value.starts_with('/') || value.starts_with("//") || !components(value) {
                    return None;
                }
                root = value.trim_end_matches('/').into();
            } else if key.trim().eq_ignore_ascii_case("enabled")
                && value.eq_ignore_ascii_case("false")
            {
                return None;
            }
        }
    }
    Some(root)
}

fn components(path: &str) -> bool {
    !path
        .chars()
        .any(|c| c.is_control() || matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        && !path.split('/').any(|p| p.ends_with(['.', ' ']))
}

impl Paths {
    /// An unnamed Linux can use a mounted drive. It cannot claim any
    /// distribution's UNC share without knowing its own name.
    pub fn new(name: &str, conf: &str) -> Self {
        Self {
            distribution: distribution(name).then(|| name.to_owned()),
            drives: drives(conf),
        }
    }

    pub fn name(&self) -> Option<&str> {
        self.distribution.as_deref()
    }

    /// A Windows engine must not resolve a Linux root against its current drive.
    pub fn from_windows(&self, path: &str) -> Option<String> {
        let host = crate::place::wire(std::path::Path::new(path));
        if host.starts_with('/') && !host.starts_with("//") {
            return None;
        }
        self.linux(&host).map(Cow::into_owned)
    }

    /// Resolve an agent's Linux link or an already translated Windows name.
    pub fn in_window(&self, path: &str) -> Option<String> {
        if path.starts_with('/') && !path.starts_with("//") {
            return self.windows(path);
        }
        self.from_windows(path)?;
        Some(crate::place::wire(std::path::Path::new(path)))
    }

    /// Keep a Linux name intact. Drive-relative names, devices, ordinary
    /// network shares and another Linux's file must never become local files.
    pub fn linux<'a>(&self, path: &'a str) -> Option<Cow<'a, str>> {
        if let [drive, b':', b'/' | b'\\', ..] = path.as_bytes()
            && drive.is_ascii_alphabetic()
        {
            let drive = char::from(drive.to_ascii_lowercase());
            let suffix = path[2..].replace('\\', "/");
            if !components(&suffix) {
                return None;
            }
            return Some(format!("{}/{drive}{suffix}", self.drives.as_ref()?).into());
        }
        if path.starts_with(r"\\") || path.starts_with("//") {
            let net = path[2..].replace('\\', "/");
            let mut parts = net.splitn(3, '/');
            let host = parts.next()?;
            let distro = parts.next()?;
            let suffix = parts.next().unwrap_or_default();
            if !(host.eq_ignore_ascii_case("wsl.localhost") || host.eq_ignore_ascii_case("wsl$"))
                || !distro.eq_ignore_ascii_case(self.name()?)
                || suffix.starts_with('/')
                || !components(suffix)
            {
                return None;
            }
            return Some(format!("/{suffix}").into());
        }
        (path.starts_with('/') && !path.contains('\0')).then_some(Cow::Borrowed(path))
    }

    /// Translate a Linux agent's absolute name for the Windows window.
    /// The rest of the window uses '/' separators even for Windows paths.
    pub fn windows(&self, path: &str) -> Option<String> {
        if !path.starts_with('/') || path.starts_with("//") || !components(path) {
            return None;
        }
        if let Some(drives) = &self.drives
            && let Some(disks) = path.strip_prefix(drives).and_then(|d| d.strip_prefix('/'))
            && let [drive, rest @ ..] = disks.as_bytes()
            && drive.is_ascii_lowercase()
            && (rest.is_empty() || rest[0] == b'/')
        {
            let drive = char::from(drive.to_ascii_uppercase());
            return Some(format!("{drive}:/{}", disks.get(2..).unwrap_or_default()));
        }
        Some(format!("//wsl.localhost/{}{path}", self.name()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drives_and_distribution_shares_have_paths_inside_the_subsystem() {
        let paths = Paths::new(
            "Shop",
            "[user]\nroot=/bad\n[automount]\n root = \"/disks/\" # volumes\n[network]\nroot = /other",
        );
        for (host, inside, wire) in [
            (
                r"C:\Shop\Чай с мятой.png",
                "/disks/c/Shop/Чай с мятой.png",
                "C:/Shop/Чай с мятой.png",
            ),
            ("D:/site/tea.md", "/disks/d/site/tea.md", "D:/site/tea.md"),
            ("Z:/", "/disks/z/", "Z:/"),
            (
                r"\\wsl.localhost\Shop\home\cart.txt",
                "/home/cart.txt",
                "//wsl.localhost/Shop/home/cart.txt",
            ),
            (
                r"\\wsl$\shop\work\shop",
                "/work/shop",
                "//wsl.localhost/Shop/work/shop",
            ),
            ("//WSL$/Shop", "/", "//wsl.localhost/Shop/"),
            ("/work/shop", "/work/shop", "//wsl.localhost/Shop/work/shop"),
            (
                "/disks/cache",
                "/disks/cache",
                "//wsl.localhost/Shop/disks/cache",
            ),
        ] {
            assert_eq!(paths.linux(host).unwrap(), inside);
            assert_eq!(paths.windows(inside).unwrap(), wire);
        }
        assert_eq!(
            Paths::new("Shop", "[automount]\nroot=/")
                .linux(r"c:\shop")
                .unwrap(),
            "/c/shop"
        );
        assert_eq!(
            Paths::new("", "[network]\nroot=/bad")
                .linux(r"c:\shop")
                .unwrap(),
            "/mnt/c/shop"
        );
        for conf in ["enabled=false", "root=bad", "root=/../drive"] {
            let paths = Paths::new("Shop", &format!("[automount]\n{conf}"));
            assert!(paths.linux(r"c:\site").is_none());
            assert_eq!(
                paths.windows("/mnt/c/site").unwrap(),
                "//wsl.localhost/Shop/mnt/c/site"
            );
        }
    }

    #[test]
    fn a_foreign_distribution_or_ambiguous_path_is_never_reinterpreted_locally() {
        let paths = Paths::new("Shop", "");
        for path in [
            r"\\wsl$\Site\work\shop",
            "//wsl.localhost/site",
            "//site/shop/a",
            r"\\.\C:\shop",
            r"\\?\C:\shop",
            "D:",
            "d:next",
            "./site",
            r"\cart",
            "C:/../site",
            "C:/shop/./site",
            "C:/shop:cart",
            "C:/shop\0site",
            r"\\wsl$\Shop\..\site",
            r"\\wsl$\Shop\site. ",
            "C:/site\ncart",
            "a",
            "",
        ] {
            assert!(paths.linux(path).is_none(), "{path:?}");
        }
        for path in [
            "/shop/../site",
            r"/shop\site",
            "foo",
            "/a:b",
            "/b.",
            "//host/share",
        ] {
            assert!(paths.windows(path).is_none(), "{path:?}");
        }
        for name in ["", "-d", "../site", " .", "Shop\n", "a$b", "Site."] {
            let unknown = Paths::new(name, "");
            assert!(unknown.linux("//wsl$/Shop/a").is_none());
            assert!(unknown.windows("/site").is_none());
        }
    }
}
