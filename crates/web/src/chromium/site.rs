//! A private origin per preview. Chromium never receives a file URL or
//! a server port. Relative resources are read from the granted directory.
//! The player gets just two resources, its markup and the chosen movie.

use crate::{Fail, Want};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use percent_encoding::percent_decode_str;
use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use url::Url;

const MAX_BODY: u64 = 24 * 1024 * 1024;
const CHUNK: u64 = 1024 * 1024;
const PLAYER: &str = r#"<!doctype html><meta charset="utf-8"><style>
html,body,video{margin:0;width:100%;height:100%;background:#000;overflow:hidden}
video{display:block;object-fit:contain;outline:none}
</style><video controls playsinline preload="metadata" tabindex="0" autofocus src="media#t=0.001"></video>"#;
const POLICY: &str = "default-src 'self' blob: data:; script-src 'self' 'unsafe-inline' 'unsafe-eval' blob: data:; style-src 'self' 'unsafe-inline' data:; object-src 'none'; form-action 'none'; frame-src 'none'; worker-src 'none'; base-uri 'self'";

#[derive(Clone)]
pub(super) struct Site {
    pub(super) start: Url,
    base: PathBuf,
    file: PathBuf,
    movie: bool,
}

impl Site {
    pub(super) fn new(want: &Want, id: u64) -> Result<Self, Fail> {
        if !want.path.is_absolute() || !want.root.is_absolute() {
            return Err(Fail::Gone);
        }
        let root = if want.path.starts_with(&want.root) && !want.plays {
            &want.root
        } else {
            want.path.parent().ok_or(Fail::Gone)?
        };
        let resolve = |p: &Path| p.canonicalize().map_err(failure);
        let base = resolve(root)?;
        let file = resolve(&want.path)?;
        if !file.starts_with(&base) || !file.is_file() {
            return Err(Fail::Gone);
        }
        let mut start = Url::parse(&format!("https://preview-{id}.invalid/")).expect("fixed host");
        if want.plays {
            start.set_path("player.html");
        } else {
            let path = want.path.strip_prefix(root).map_err(|_| Fail::Gone)?;
            let mut segments = start.path_segments_mut().expect("https base");
            for part in path.components() {
                let Component::Normal(name) = part else {
                    return Err(Fail::Gone);
                };
                segments.push(name.to_str().ok_or(Fail::Gone)?);
            }
            drop(segments);
            if want.suffix.starts_with(['?', '#']) && !want.suffix.chars().any(char::is_control) {
                start = start.join(&want.suffix).map_err(|_| Fail::Gone)?;
            }
        }
        Ok(Self {
            start,
            base,
            file,
            movie: want.plays,
        })
    }

    fn local(&self, url: &Url) -> Option<PathBuf> {
        if url.origin() != self.start.origin()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return None;
        }
        if self.movie {
            return (url.path() == "/media").then(|| self.file.clone());
        }
        let mut path = self.base.clone();
        for part in url.path_segments()? {
            let name = percent_decode_str(part).decode_utf8().ok()?;
            if name.is_empty()
                || name.contains(['/', '\\', '\0'])
                || !matches!(
                    Path::new(name.as_ref()).components().next(),
                    Some(Component::Normal(_))
                )
            {
                return None;
            }
            #[cfg(windows)]
            if name.contains(':') || name.ends_with(['.', ' ']) {
                return None;
            }
            path.push(name.as_ref());
        }
        Some(path)
    }

    pub(super) fn is_page(&self, url: &Url) -> bool {
        url[..url::Position::AfterQuery] == self.start[..url::Position::AfterQuery]
    }

    pub(super) fn link(&self, address: &str) -> Option<String> {
        if address.len() > 32768 {
            return None;
        }
        let url = Url::parse(address).ok()?;
        if url.origin() == self.start.origin() {
            let mut local = Url::from_file_path(self.local(&url)?).ok()?;
            local.set_query(url.query());
            local.set_fragment(url.fragment());
            return Some(local.into());
        }
        match url.scheme() {
            "http" | "https" | "mailto" | "tel" => Some(url.into()),
            _ => None,
        }
    }

    pub(super) fn download(&self, address: &str) -> Option<PathBuf> {
        self.local(&Url::parse(address).ok()?)
    }

    /// The caller can only request a body for a URL in this origin.
    pub(super) fn serve(
        &self,
        url: &Url,
        range: Option<&str>,
        document: bool,
    ) -> Result<Value, Fail> {
        if document && !self.is_page(url) {
            return Err(Fail::Gone);
        }
        if self.movie && self.is_page(url) {
            return Ok(response(
                "text/html; charset=utf-8",
                PLAYER.as_bytes(),
                None,
            ));
        }
        let path = self.local(url).ok_or(Fail::Gone)?;
        let resolved = path.canonicalize().map_err(failure)?;
        if !resolved.starts_with(&self.base) || ((document || self.movie) && resolved != self.file)
        {
            return Err(Fail::Gone);
        }
        let mut file = regular(&resolved).map_err(failure)?;
        let len = file.metadata().map_err(failure)?.len();
        let kind = mime_guess::from_path(&path).first_or_octet_stream();
        let mime = if document
            && path.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("xhtml") || ext.eq_ignore_ascii_case("xhtm")
            }) {
            "application/xhtml+xml"
        } else if document {
            "text/html; charset=utf-8"
        } else {
            kind.as_ref()
        };
        let span = match range {
            None if len > MAX_BODY => return Err(Fail::Other("File too large".into())),
            None => None,
            Some(header) => match section(header, len) {
                Some((first, last)) => Some((first, last, len)),
                None => {
                    return Ok(json!({"responseCode":416, "responseHeaders":[
                    {"name":"Content-Range", "value":format!("bytes */{len}")}]}));
                }
            },
        };
        let count = if let Some((first, last, _)) = span {
            file.seek(SeekFrom::Start(first)).map_err(failure)?;
            last - first + 1
        } else {
            len
        };
        let mut bytes = vec![0; count as usize];
        file.read_exact(&mut bytes).map_err(failure)?;
        Ok(response(mime, &bytes, span))
    }
}

fn failure(e: io::Error) -> Fail {
    if e.kind() == io::ErrorKind::NotFound {
        Fail::Gone
    } else {
        Fail::Other(e.to_string())
    }
}

fn regular(path: &Path) -> io::Result<File> {
    if !path.is_file() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.read(true).open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok(file)
}

fn section(header: &str, len: u64) -> Option<(u64, u64)> {
    let end = len.checked_sub(1)?;
    let (a, b) = header.strip_prefix("bytes=")?.split_once('-')?;
    if a.is_empty() {
        let n = b.parse::<u64>().ok()?.min(CHUNK);
        return (n != 0).then(|| (len.saturating_sub(n), end));
    }
    let start = a.parse::<u64>().ok()?;
    let last = if b.is_empty() {
        end
    } else {
        b.parse::<u64>().ok()?.min(end)
    };
    (start <= last).then(|| (start, last.min(start.saturating_add(CHUNK - 1))))
}

fn response(mime: &str, body: &[u8], range: Option<(u64, u64, u64)>) -> Value {
    let mut headers = vec![
        json!({"name":"Content-Type","value":mime}),
        json!({"name":"Content-Length","value":body.len().to_string()}),
        json!({"name":"Accept-Ranges","value":"bytes"}),
        json!({"name":"Cache-Control","value":"no-store"}),
        json!({"name":"Content-Security-Policy","value":POLICY}),
        json!({"name":"Referrer-Policy","value":"no-referrer"}),
    ];
    if let Some((first, last, len)) = range {
        headers.push(json!({"name":"Content-Range","value":format!("bytes {first}-{last}/{len}")}));
    }
    json!({"responseCode": if range.is_some() {206} else {200}, "responseHeaders":headers, "body":STANDARD.encode(body)})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn one_bounded_read_for_seek_start_or_tail() {
        assert_eq!(section("bytes=2-6", 12), Some((2, 6)));
        assert_eq!(section("bytes=6-90", 12), Some((6, 11)));
        assert_eq!(section("bytes=-3", 12), Some((9, 11)));
        assert_eq!(section("bytes=42-", u64::MAX), Some((42, 41 + CHUNK)));
        for bad in [
            "bytes=8-7",
            "bytes=6-8,9-10",
            "bytes=-0",
            "bytes=12-",
            "bytes=-",
        ] {
            assert!(section(bad, 12).is_none());
        }
        assert!(section("bytes=0-", 0).is_none());
    }

    #[test]
    fn local_origin_preserves_names_but_cannot_grant_more_disk() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("shop");
        let pages = root.join("pages");
        fs::create_dir_all(&pages).unwrap();
        let page = pages.join("тест #100%.html");
        fs::write(&page, "hello").unwrap();
        let other = dir.path().join("elsewhere");
        fs::write(&other, "private").unwrap();
        fs::write(root.join("price.txt"), "abc").unwrap();
        let mut want = Want {
            path: page.clone(),
            root,
            downloads: dir.path().into(),
            suffix: "?a=b#cart".into(),
            plays: false,
            dark: false,
            keeps: false,
        };
        let site = Site::new(&want, 5).unwrap();
        assert_eq!(site.start.query(), Some("a=b"));
        assert_eq!(site.start.fragment(), Some("cart"));
        assert_eq!(
            site.serve(&site.start, None, true).unwrap()["body"],
            STANDARD.encode("hello")
        );
        let file = site.start.join("../price.txt").unwrap();
        assert_eq!(
            site.serve(&file, Some("bytes=1-"), false).unwrap()["body"],
            STANDARD.encode("bc")
        );
        assert!(site.serve(&file, None, true).is_err());
        assert_eq!(
            Url::parse(&site.link(file.as_str()).unwrap())
                .unwrap()
                .to_file_path()
                .unwrap()
                .canonicalize()
                .unwrap(),
            want.root.canonicalize().unwrap().join("price.txt")
        );
        for bad in [
            "file:///etc/hosts",
            "https://preview-6.invalid/price.txt",
            "//site.example/price.txt",
            "/%2e%2e%2felsewhere",
            "/..%5celsewhere",
            "/x%00.html",
            "/../elsewhere",
        ] {
            assert!(
                site.serve(&site.start.join(bad).unwrap(), None, false)
                    .is_err(),
                "{bad}"
            );
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&other, pages.join("link")).unwrap();
            assert!(
                site.serve(&site.start.join("link").unwrap(), None, false)
                    .is_err()
            );
        }
        want.plays = true;
        let film = Site::new(&want, 6).unwrap();
        assert!(
            film.serve(&film.start.join("price.txt").unwrap(), None, false)
                .is_err()
        );
        assert!(
            film.serve(&film.start.join("media").unwrap(), Some("bytes=2-"), false)
                .is_ok()
        );
    }
}
