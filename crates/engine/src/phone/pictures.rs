//! Local images in the Herdr Kit 0.17 companion. Each connection owns a
//! gallery for just its current subscription. A request never supplies a path.
use super::{
    map,
    upload::{MAX, PART},
};
use anyhow::{Context, Result, ensure};
use base64::prelude::{BASE64_STANDARD, Engine as _};
#[cfg(unix)]
use cap_std::fs::OpenOptionsExt;
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use markdown::{ParseOptions, mdast::Node};
use percent_encoding::percent_decode_str;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs::File;
#[cfg(unix)]
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Weak};
use talk::{Body, Item, wire::Row};
use uuid::Uuid;

#[cfg(test)]
mod tests;

const PREVIEW: usize = 256 * 1024;
const MAX_IN_ITEM: usize = 256;
const IN_FLIGHT: usize = 3;
// Spare the host a simultaneous decoder for every connected device.
static PREVIEWS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

#[derive(Default)]
pub(super) struct Gallery {
    rows: HashMap<String, Vec<Arc<Picture>>>,
    known: HashMap<PathBuf, Weak<Picture>>,
}

struct Picture {
    key: String,
    path: PathBuf,
    root: PathBuf,
    stamp: Stamp,
}

#[derive(PartialEq)]
struct Stamp {
    dev: u64,
    ino: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

#[cfg(unix)]
fn stamp(file: &File) -> Result<Stamp> {
    let m = file.metadata()?;
    Ok(Stamp {
        dev: m.dev(),
        ino: m.ino(),
        size: m.size(),
        modified: (m.mtime(), m.mtime_nsec()),
        changed: (m.ctime(), m.ctime_nsec()),
    })
}

#[cfg(windows)]
fn stamp(file: &File) -> Result<Stamp> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_BASIC_INFO, FileBasicInfo, GetFileInformationByHandleEx,
    };
    let (dev, ino) = client::private::identity(file)?;
    let mut info = FILE_BASIC_INFO::default();
    // SAFETY: the live file is queried into the matching metadata record.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileBasicInfo,
            (&raw mut info).cast(),
            size_of_val(&info) as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(Stamp {
        dev,
        ino,
        size: file.metadata()?.len(),
        modified: (info.LastWriteTime, 0),
        changed: (info.ChangeTime, 0),
    })
}

fn open(root: &Path, path: &Path) -> Result<File> {
    let dir = Dir::open_ambient_dir(root, ambient_authority())?;
    let relative = path.strip_prefix(root)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NONBLOCK);
    let file = dir.open_with(relative, &options)?.into_std();
    ensure!(file.metadata()?.is_file(), "not a file");
    Ok(file)
}

fn media(file: &File) -> Option<&'static str> {
    let mut head = [0; 16];
    #[cfg(unix)]
    let len = file.read_at(&mut head, 0).ok()?;
    #[cfg(windows)]
    let len = {
        use std::io::{Read, Seek};
        let mut reader = file;
        let n = reader.read(&mut head).ok()?;
        reader.rewind().ok()?;
        n
    };
    match &head[..len] {
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [0x89, b'P', b'N', b'G', 13, 10, 26, 10, ..] => Some("image/png"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some("image/gif"),
        b if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") => Some("image/webp"),
        b if matches!(b.get(4..12), Some(b"ftypavif" | b"ftypavis")) => Some("image/avif"),
        _ => None,
    }
}

impl Picture {
    fn read(&self, offset: usize, preview: bool) -> Result<Value> {
        let file = open(&self.root, &self.path)?;
        ensure!(stamp(&file)? == self.stamp, "picture changed");
        let size = self.stamp.size as usize;
        ensure!(offset < size, "missing part");
        let kind = media(&file).context("not a picture")?;
        if preview
            && offset == 0
            && size > PREVIEW
            && let Ok(_permit) = PREVIEWS.try_acquire()
            && let Some(data) = crate::shrink::thumbnail(&file, 720, 75, PART)
        {
            ensure!(stamp(&file)? == self.stamp, "picture changed");
            return Ok(
                json!({"type":"image/jpeg","size":data.len(),"data":BASE64_STANDARD.encode(data)}),
            );
        }
        let mut bytes = vec![0; PART.min(size - offset)];
        #[cfg(unix)]
        file.read_exact_at(&mut bytes, offset as u64)?;
        #[cfg(windows)]
        {
            use std::io::{Read, Seek, SeekFrom};
            let mut reader = &file;
            reader.seek(SeekFrom::Start(offset as u64))?;
            reader.read_exact(&mut bytes)?;
        }
        ensure!(stamp(&file)? == self.stamp, "picture changed");
        Ok(json!({"type":kind,"size":size,"data":BASE64_STANDARD.encode(bytes)}))
    }
}

/// A request can finish after a replacement, a close or a change of thread.
pub(super) struct Part {
    id: u64,
    item: String,
    photo: Arc<Picture>,
    offset: usize,
    preview: bool,
}

impl Part {
    pub fn read(self) -> (Self, Option<Value>) {
        let data = self.photo.read(self.offset, self.preview).ok();
        (self, data)
    }
    pub fn reply(self, gallery: &Gallery, data: Option<Value>) -> (u64, Value) {
        let valid = gallery
            .rows
            .get(&self.item)
            .is_some_and(|photos| photos.iter().any(|p| Arc::ptr_eq(p, &self.photo)));
        let data = data.filter(|_| valid);
        let id = self.id;
        (
            id,
            json!({"id":id,"part":true,"ok":data.is_some(),"data":data}),
        )
    }
}

fn paths(item: &Item, mut add: impl FnMut(&str, Option<&str>)) {
    match &item.body {
        Body::User(s) => s.files.iter().for_each(|p| add(p, None)),
        Body::Step(s) => s.pictures.iter().for_each(|p| add(p, None)),
        Body::Text { text } if text.contains("](") && text.len() <= 4 * 1024 * 1024 => {
            let Ok(root) = markdown::to_mdast(text, &ParseOptions::gfm()) else {
                return;
            };
            let mut work = vec![&root];
            while let Some(node) = work.pop() {
                let url = match node {
                    Node::Link(link) => Some(link.url.as_str()),
                    Node::Image(image) => Some(image.url.as_str()),
                    _ => None,
                };
                if let Some(link) = url
                    && link.len() <= 4096
                    && let Ok(decoded) = percent_decode_str(link).decode_utf8()
                {
                    let path = decoded
                        .strip_prefix("file://")
                        .filter(|p| p.starts_with('/'))
                        .unwrap_or(&decoded);
                    add(path, Some(link));
                }
                if let Some(children) = node.children() {
                    work.extend(children.iter().rev());
                }
            }
        }
        _ => {}
    }
}

fn raster(raw: &str) -> bool {
    #[cfg(windows)]
    let raw = if Path::new(raw).is_absolute() && raw.as_bytes().get(1) == Some(&b':') {
        &raw[2..]
    } else {
        raw
    };
    !raw.is_empty()
        && raw.len() <= 4096
        && !raw.starts_with("//")
        && !raw.contains(['\\', ':'])
        && !raw.chars().any(char::is_control)
        && raw.rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif"
            )
        })
}

impl Gallery {
    fn picture(&mut self, folder: &Path, path: &Path, prose: bool) -> Option<Arc<Picture>> {
        if path.components().any(|c| matches!(c, Component::ParentDir)) {
            return None;
        }
        let full = folder.join(path);
        if !full.is_absolute() {
            return None;
        }
        // A link in generated prose must stay in the thread folder. The
        // engine also has explicit file attachments, e.g. a pasted image.
        let root = if folder.is_absolute() && full.starts_with(folder) {
            folder
        } else if !prose && path.is_absolute() {
            full.parent()?
        } else {
            return None;
        };
        let file = open(root, &full).ok()?;
        let stamp = stamp(&file).ok()?;
        if !(1..=MAX as u64).contains(&stamp.size) || media(&file).is_none() {
            return None;
        }
        if let Some(photo) = self.known.get(&full).and_then(Weak::upgrade)
            && photo.stamp == stamp
            && photo.root == root
        {
            return Some(photo);
        }
        let photo = Arc::new(Picture {
            key: Uuid::new_v4().simple().to_string(),
            root: root.to_owned(),
            path: full,
            stamp,
        });
        self.known
            .insert(photo.path.clone(), Arc::downgrade(&photo));
        Some(photo)
    }

    pub fn item(&mut self, item: &Item, row: &Row) -> Value {
        let mut message = map::item(item, row);
        let folder = Path::new(&row.folder);
        let mut seen = HashSet::new();
        let mut images = Vec::new();
        let mut pictures = Vec::new();
        paths(item, |raw, link| {
            #[cfg(windows)]
            let raw = client::place::wire(Path::new(raw));
            #[cfg(windows)]
            let raw = raw
                .strip_prefix('/')
                .filter(|s| s.as_bytes().get(1) == Some(&b':'))
                .unwrap_or(&raw);
            if seen.len() >= MAX_IN_ITEM || !raster(raw) || !seen.insert(folder.join(raw)) {
                return;
            }
            let Some(photo) = self.picture(folder, Path::new(raw), link.is_some()) else {
                return;
            };
            let name = photo.path.file_name().unwrap_or_default().to_string_lossy();
            let mut exposed = json!({"name":name,"key":photo.key});
            if let Some(link) = link {
                exposed["link"] = json!(link)
            }
            images.push(exposed);
            pictures.push(photo);
        });
        if images.is_empty() {
            self.rows.remove(&item.id);
        } else {
            message["mobilePictures"] = Value::Array(images);
            self.rows.insert(item.id.clone(), pictures);
        }
        if self.known.len() > self.rows.len().saturating_mul(2) + 256 {
            self.known.retain(|_, photo| photo.strong_count() > 0);
        }
        message
    }

    pub fn snapshot<'a>(&mut self, items: impl Iterator<Item = &'a Item>, row: &Row) -> Vec<Value> {
        let old = std::mem::take(&mut self.rows);
        let messages = items.map(|i| self.item(i, row)).collect();
        drop(old);
        self.known.retain(|_, photo| photo.strong_count() > 0);
        messages
    }

    pub fn part(&self, id: u64, input: &Value, active: usize) -> Option<Part> {
        let offset = usize::try_from(input["offset"].as_u64()?).ok()?;
        if active >= IN_FLIGHT || offset >= MAX || !offset.is_multiple_of(PART) {
            return None;
        }
        let item = input["item"].as_str()?;
        let key = input["key"].as_str()?;
        let photo = self.rows.get(item)?.iter().find(|p| p.key == key)?.clone();
        Some(Part {
            id,
            item: item.to_owned(),
            photo,
            offset,
            preview: input["preview"] == true,
        })
    }
}
