//! What a file that is no plain text is made into: something the window can
//! draw. It knows pictures, tables, pages and Markdown, and nothing else.
//! Programs that may be missing (ffmpeg, those of macOS) only add to it.
//! After herdr-kit, `src/view.rs` at a473c25 (MIT).

use crate::disk::Stamp;
use crate::{Pages, Table, office, tables, tools};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::time::Duration;

/// How a file is shown that has no text to edit, or has a look besides it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Picture,
    Pdf,
    Sheet,
    /// A document that is told in Markdown.
    Page,
    Video,
    Sound,
    Font,
    Archive,
    Base,
    /// Only the preview of the system knows it.
    Other,
}

/// Why there is nothing to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    Gone,
    Shut(String),
    /// By a password, or it is no such file at all.
    Locked,
    Password,
    NotSuch,
    Damaged,
    Empty,
    OnlyMac,
    /// Nothing on this computer can show it.
    Nothing,
    /// Nothing can play it without ffmpeg.
    Mute,
    TooLarge,
    Long,
}

impl From<io::Error> for Why {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            ErrorKind::NotFound => Self::Gone,
            _ => Self::Shut(error.to_string()),
        }
    }
}

pub enum Made {
    Tables(Vec<Table>),
    /// Markdown; its pictures are named by their whole paths.
    Page(String),
    Pages(Pages),
    Picture(PathBuf),
    /// How long it is, in seconds.
    Sound(Option<f64>),
    Film(Film),
}

/// What of a film can be seen without playing it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Film {
    /// A large one of its beginning, and a sheet of small ones if it is long enough.
    pub shots: Vec<PathBuf>,
    pub seconds: Option<f64>,
}

fn end(path: &Path) -> String {
    let end = path.extension().unwrap_or_default();
    end.to_string_lossy().to_lowercase()
}

/// Of a file that is never shown as text. None: it is read as text first.
pub fn kind(path: &Path) -> Option<Kind> {
    Some(match end(path).as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tif" | "tiff" | "heic"
        | "heif" | "avif" => Kind::Picture,
        "pdf" => Kind::Pdf,
        "xlsx" | "xlsm" | "xlsb" | "xls" | "ods" => Kind::Sheet,
        "docx" | "docm" | "pptx" | "pptm" | "doc" | "rtf" | "odt" => Kind::Page,
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "mpg" | "mpeg" | "ogv" | "wmv" | "flv"
        | "3gp" => Kind::Video,
        "mp3" | "wav" | "m4a" | "aac" | "flac" | "ogg" | "opus" | "aif" | "aiff" => Kind::Sound,
        "ttf" | "otf" | "ttc" => Kind::Font,
        "zip" | "jar" | "tar" | "tgz" | "gz" | "bz2" | "xz" => Kind::Archive,
        "sqlite" | "sqlite3" | "db" => Kind::Base,
        "key" | "numbers" | "pages" | "psd" | "ppt" => Kind::Other,
        _ => return None,
    })
}

/// How a text can be shown besides its letters.
pub fn look(path: &Path) -> Option<Kind> {
    match end(path).as_str() {
        "csv" | "tsv" => Some(Kind::Sheet),
        "ipynb" | "mmd" | "mermaid" => Some(Kind::Page),
        _ => None,
    }
}

/// Where what is made of this version of a file lies. `all`: the folder for all
/// of them; those nobody asked for in a week go.
pub fn parts(all: &Path, path: &Path, stamp: Stamp) -> io::Result<PathBuf> {
    parts_for(all, path, stamp, None)
}

/// Two unsaved notebooks can have the same file on disk and different images.
pub fn parts_for(all: &Path, path: &Path, stamp: Stamp, edit: Option<&str>) -> io::Result<PathBuf> {
    let mut hash = DefaultHasher::new();
    (path, stamp, edit, env!("CARGO_PKG_VERSION")).hash(&mut hash);
    let to = all.join(format!("{:016x}", hash.finish()));
    fs::create_dir_all(all)?;
    #[cfg(unix)]
    let created = {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&to)
    };
    #[cfg(not(unix))]
    let created = fs::create_dir(&to);
    match created {
        Ok(()) => {
            #[cfg(windows)]
            client::private::directory(&to)?;
            // A failed cleanup cannot prevent displaying this version.
            let _ = crate::storage::expire(all);
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists && to.symlink_metadata()?.is_dir() => {
            #[cfg(windows)]
            client::private::directory(&to)?;
            // Opening an existing result extends its lifetime, too.
            #[cfg(unix)]
            fs::File::open(&to)?.set_modified(std::time::SystemTime::now())?;
            #[cfg(not(unix))]
            drop(tempfile::NamedTempFile::new_in(&to)?);
        }
        Err(e) => return Err(e),
    }
    Ok(to)
}

/// Retain the derived Markdown for disk documents alongside its extracted
/// pictures. Draft text stays in the editor.
fn page(parts: &Path, render: impl FnOnce() -> Result<String, Why>) -> Result<Made, Why> {
    let mut fresh = None;
    // Older conversions could omit all but the first notebook sheet.
    let path = crate::preview::made(parts.join("page-2.md"), |part| {
        let text = render()?;
        fs::write(part, &text)?;
        fresh = Some(text);
        Ok(())
    })?;
    let text = match fresh {
        Some(text) => text,
        None => fs::read_to_string(path)?,
    };
    Ok(Made::Page(text))
}

/// `text`: as it is in the editor, when the disk does not have it yet.
/// `parts`: a folder of this version of the file.
pub fn make(path: &Path, kind: Kind, text: Option<&str>, parts: &Path) -> Result<Made, Why> {
    let end = end(path);
    let quick = || tools::quick(path, parts).map(Made::Picture);
    match (kind, end.as_str()) {
        (Kind::Picture, "heic" | "heif" | "avif") => {
            tools::familiar(path, parts).map(Made::Picture)
        }
        (Kind::Picture, _) => Ok(Made::Picture(path.to_owned())),
        (Kind::Pdf, _) => Pages::open(path, parts).map(Made::Pages),
        (Kind::Sheet, "csv" | "tsv") => {
            let table = match text {
                Some(text) => tables::words(text, end == "tsv"),
                None => tables::text(path, end == "tsv")?,
            };
            Ok(Made::Tables(vec![table]))
        }
        (Kind::Sheet, _) => tables::book(path).map(Made::Tables),
        (Kind::Page, "ipynb") => match text {
            Some(text) => office::notebook(text.as_bytes(), parts).map(Made::Page),
            None => page(parts, || office::notebook(&fs::read(path)?, parts)),
        },
        (Kind::Page, "mmd" | "mermaid") => {
            let text = match text {
                Some(text) => text.to_owned(),
                None => fs::read_to_string(path)?,
            };
            let runs = text.split(|c| c != '`').map(str::len);
            let fence = "`".repeat(runs.max().unwrap_or(0).max(2) + 1);
            let text = text.trim();
            Ok(Made::Page(format!("{fence}mermaid\n{text}\n{fence}")))
        }
        (Kind::Page, "pptx" | "pptm") => page(parts, || office::slides(path, parts)),
        (Kind::Page, "doc" | "rtf" | "odt") => {
            let path = tools::anew(path, parts)?;
            page(parts, || office::document(&path, parts))
        }
        (Kind::Page, _) => page(parts, || office::document(path, parts)),
        (Kind::Archive, "zip" | "jar") => tables::zip(path).map(|t| Made::Tables(vec![t])),
        (Kind::Archive, _) => tables::tar(path).map(|t| Made::Tables(vec![t])),
        (Kind::Base, _) => match tables::base(path) {
            Ok(tables) => Ok(Made::Tables(tables)),
            Err(Why::TooLarge) => Err(Why::TooLarge),
            Err(_) => quick(),
        },
        (Kind::Sound, _) => Ok(Made::Sound(tools::seconds(path))),
        // The window asks for a specimen itself: it depends on its colours.
        (Kind::Video, _) => tools::film(path, parts).map(Made::Film),
        (Kind::Font | Kind::Other, _) => quick(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires ffprobe or afinfo to measure audio duration"]
    fn a_valid_pcm_wave_has_a_duration_in_the_sound_preview() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("silence.wav");
        // 1.25 seconds of mono, unsigned 8-bit PCM at 8 kHz.
        let mut wav = b"RIFF".to_vec();
        wav.extend(10_036_u32.to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16_u32.to_le_bytes());
        wav.extend(1_u16.to_le_bytes());
        wav.extend(1_u16.to_le_bytes());
        wav.extend(8_000_u32.to_le_bytes());
        wav.extend(8_000_u32.to_le_bytes());
        wav.extend(1_u16.to_le_bytes());
        wav.extend(8_u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(10_000_u32.to_le_bytes());
        wav.resize(44 + 10_000, 128);
        std::fs::write(&path, wav).unwrap();

        let preview = make(&path, kind(&path).unwrap(), None, home.path()).unwrap();
        let Made::Sound(Some(seconds)) = preview else {
            panic!("expected an audio preview with a duration");
        };
        assert!((seconds - 1.25).abs() < 0.001, "{seconds}");
    }

    #[test]
    fn a_file_is_known_by_its_end() {
        let of = |name: &str| kind(Path::new(name));
        assert_eq!(of("a.PNG"), Some(Kind::Picture));
        assert_eq!(of("shop.tar.gz"), Some(Kind::Archive));
        assert_eq!(of("a.rs"), None);
        assert_eq!(of("Makefile"), None);
        // These are texts first.
        assert_eq!(of("a.csv"), None);
        assert_eq!(look(Path::new("a.CSV")), Some(Kind::Sheet));
        assert_eq!(look(Path::new("a.rs")), None);
    }

    #[test]
    fn media_and_system_previews_choose_the_right_viewer() {
        for (ends, expected) in [
            ("heic heif avif", Kind::Picture),
            (
                "mp4 m4v mov webm mkv avi mpg mpeg ogv wmv flv 3gp",
                Kind::Video,
            ),
            ("mp3 wav m4a aac flac ogg opus aif aiff", Kind::Sound),
            ("ttf otf ttc", Kind::Font),
            ("key numbers pages psd ppt", Kind::Other),
        ] {
            for end in ends.split_whitespace() {
                let name = format!("shop.{}", end.to_uppercase());
                assert_eq!(kind(Path::new(&name)), Some(expected), "{end}");
            }
        }
        for end in ["mmd", "MERMAID"] {
            let name = format!("shop.{end}");
            assert_eq!(kind(Path::new(&name)), None);
            assert_eq!(look(Path::new(&name)), Some(Kind::Page));
        }
    }

    #[test]
    fn a_diagram_is_a_page_with_nothing_else() {
        let path = Path::new("/w/shop/a.mmd");
        assert_eq!(look(path), Some(Kind::Page));
        let made = make(path, Kind::Page, Some("flowchart LR\nA[```] --> B\n"), path);
        let Ok(Made::Page(text)) = made else {
            panic!("no page");
        };
        assert_eq!(text, "````mermaid\nflowchart LR\nA[```] --> B\n````");
    }

    #[test]
    fn a_converted_page_is_shared_but_draft_words_are_not_cached() {
        let all = tempfile::tempdir().unwrap();
        let path = Path::new("/w/shop/book.ipynb");
        let draft = |s: Option<&str>| parts_for(all.path(), path, Stamp::default(), s).unwrap();
        let saved = draft(None);
        assert!(matches!(
            page(&saved, || Err(Why::Damaged)),
            Err(Why::Damaged)
        ));
        let get = |v: Result<Made, Why>| match v.unwrap() {
            Made::Page(s) => s,
            _ => panic!("expected a page"),
        };
        assert_eq!(get(page(&saved, || Ok("saved".into()))), "saved");
        assert_eq!(get(page(&saved, || panic!("decoded twice"))), "saved");
        for (i, png) in ["b25l", "dHdv"].iter().enumerate() {
            let body=serde_json::json!({"cells":[{"cell_type":"code","source":"draft","outputs":[{"output_type":"display_data","data":{"image/png":png}}]}]}).to_string();
            let parts = draft(Some(&body));
            assert_ne!(parts, saved);
            let result = get(make(path, Kind::Page, Some(&body), &parts));
            assert!(result.contains("draft"));
            assert!(!parts.join("page-2.md").exists());
            assert_eq!(fs::read(parts.join("1.png")).unwrap(), [b"one", b"two"][i]);
        }
    }

    #[test]
    fn what_was_made_of_another_version_is_not_taken() {
        let all = tempfile::tempdir().unwrap();
        let path = Path::new("/w/shop/a.docx");
        let a = parts(all.path(), path, Stamp::sized(5)).unwrap();
        assert_eq!(a, parts(all.path(), path, Stamp::sized(5)).unwrap());
        assert_ne!(a, parts(all.path(), path, Stamp::sized(6)).unwrap());
        assert!(a.is_dir());
    }

    #[test]
    fn what_nobody_asked_for_in_a_week_goes() {
        let all = tempfile::tempdir().unwrap();
        let old = parts(all.path(), Path::new("/w/a.docx"), Stamp::sized(5)).unwrap();
        let week = std::time::SystemTime::now() - Duration::from_secs(8 * 86_400);
        fs::File::open(&old).unwrap().set_modified(week).unwrap();
        let new = parts(all.path(), Path::new("/w/b.docx"), Stamp::sized(5)).unwrap();
        assert_eq!((old.exists(), new.exists()), (false, true));
    }

    #[test]
    fn viewing_an_old_version_resets_its_week_and_does_not_prune_unrelated_files() {
        let all = tempfile::tempdir().unwrap();
        let age = std::time::SystemTime::now() - Duration::from_secs(8 * 86400);
        let keep = || parts(all.path(), Path::new("/w/shop.docx"), Stamp::sized(5)).unwrap();
        let held = keep();
        let other = all.path().join("site");
        fs::create_dir(&other).unwrap();
        for path in [&held, &other] {
            fs::write(path.join("note"), "text").unwrap();
            fs::File::open(path).unwrap().set_modified(age).unwrap();
        }
        assert_eq!(keep(), held);
        parts(all.path(), Path::new("/w/site.docx"), Stamp::sized(6)).unwrap();
        for path in [&held, &other] {
            assert_eq!(fs::read(path.join("note")).unwrap(), b"text");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_replacement_with_the_same_size_and_time_gets_its_own_previews() {
        let all = tempfile::tempdir().unwrap();
        let path = all.path().join("shop.heic");
        fs::write(&path, "one").unwrap();
        let when = path.metadata().unwrap().modified().unwrap();
        let start = || {
            parts(
                &all.path().join("view"),
                &path,
                Stamp::from(&path.metadata().unwrap()),
            )
            .unwrap()
        };
        let first = start();
        let other = all.path().join("site.heic");
        fs::write(&other, "two").unwrap();
        fs::File::options()
            .write(true)
            .open(&other)
            .unwrap()
            .set_modified(when)
            .unwrap();
        fs::rename(&other, &path).unwrap();
        assert_ne!(first, start());
    }
}
