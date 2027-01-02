//! What the person pastes that is not words for the field: a long text, a
//! picture, files. It becomes files that go with the message. They have no
//! other copy, so nobody takes them away.

use crate::composer::Composer;
use crate::model::Model;
use feed::lang::book as tr;
use gpui::{ClipboardEntry, Context, ImageFormat, Window};
use std::path::{Path, PathBuf};
pub(crate) mod host;
pub(crate) mod wsl;

pub(crate) fn keep(folder: &Path, kind: &str, data: &[u8]) -> std::io::Result<PathBuf> {
    let file = folder.join(format!("{}.{kind}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(folder)?;
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut output = options.write(true).create_new(true).open(&file)?;
    if let Err(why) = output.write_all(data) {
        drop(output);
        let _ = std::fs::remove_file(&file);
        return Err(why);
    }
    Ok(file)
}

/// As agents take pictures: what they don't know becomes a PNG.
pub(crate) fn as_known(picture: &gpui::Image) -> Option<(&'static str, Vec<u8>)> {
    use ImageFormat::*;
    if matches!(picture.format, Png | Jpeg | Gif | Webp | Svg) {
        return Some((picture.format.extension(), picture.bytes.clone()));
    }
    let read = image::load_from_memory(&picture.bytes).ok()?;
    let mut data = std::io::Cursor::new(vec![]);
    read.write_to(&mut data, image::ImageFormat::Png).ok()?;
    Some(("png", data.into_inner()))
}

impl Model {
    pub(crate) fn has_paste_folder(&self) -> bool {
        self.home_folder().is_some() || self.windows.pasted().is_some()
    }

    pub(crate) fn pasted(&self) -> Option<PathBuf> {
        self.home_folder()
            .map(|home| home.join("pasted"))
            .or_else(|| self.windows.pasted().map(Path::to_owned))
    }

    /// Writes a long paste down, for the agent to read as a file.
    pub fn keep_paste(&mut self, text: &str, cx: &mut Context<Self>) -> Option<String> {
        self.begin_action(cx);
        match keep(&self.pasted()?, "txt", text.as_bytes()) {
            Ok(file) => Some(file.to_string_lossy().into_owned()),
            Err(e) => {
                self.not_kept(e.to_string(), cx);
                None
            }
        }
    }

    fn not_kept(&mut self, why: String, cx: &mut Context<Self>) {
        let words = tr::PASTE_COULD_NOT_BE_SAVED.get();
        self.field_issue = Some((words.to_owned(), Some(why)));
        cx.notify();
    }
}

impl Composer {
    /// Files or a picture out of the clipboard. False: there are only words in it.
    pub(crate) fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let board = cx.read_from_clipboard();
        let fallback = board.is_none() && cfg!(target_os = "linux") && !cx.is_test();
        let entries = board.map(|b| b.entries).unwrap_or_default();
        // A file manager gives the names of the files as words, too.
        let files = entries.iter().find_map(|e| match e {
            ClipboardEntry::ExternalPaths(paths) => Some(paths.paths().to_vec()),
            _ => None,
        });
        if let Some(files) = files.filter(|f| !f.is_empty()) {
            self.attach(&files, cx);
            return true;
        }
        if let Some(text) = entries.iter().find_map(|e| match e {
            ClipboardEntry::String(words) if !words.text().is_empty() => Some(words.text()),
            _ => None,
        }) {
            return self.paste_long(text, window, cx);
        }
        let picture = entries.into_iter().find_map(|e| match e {
            ClipboardEntry::Image(picture) => Some(picture),
            _ => None,
        });
        if !fallback && picture.is_none() {
            return false;
        }
        let Some(folder) = self.model.read(cx).pasted() else {
            return true;
        };
        let page = self.model.read(cx).desk.page.clone();
        let epoch = self.model.read(cx).draft_epoch;
        let action = self.model.update(cx, Model::begin_action);
        let start = std::time::Instant::now();
        // Large pictures can be slow. Consult the host only when GPUI
        // offered no data, and never on the window thread.
        let kept = cx.background_executor().spawn(async move {
            use host::Paste;
            if let Some(picture) = picture {
                let (kind, data) = as_known(&picture).ok_or_else(|| {
                    let words = tr::THIS_IS_NOT_PICTURE.get();
                    std::io::Error::other(words)
                })?;
                return keep(&folder, kind, &data).map(Incoming::New);
            }
            let host = host::take(
                crate::launch::in_wsl(),
                std::env::var_os("WAYLAND_DISPLAY").is_some(),
            );
            match host {
                Some(Paste::Files(paths)) => Ok(Incoming::Existing(paths)),
                Some(Paste::Picture(png)) => keep(&folder, "png", &png).map(Incoming::New),
                None => Ok(Incoming::Existing(vec![])),
            }
        });
        // Decode in parallel, deliver in order. A previous chat does not
        // get to hold up this one, even when the clipboard is unavailable.
        let (finished, wait) = async_channel::bounded(1);
        let earlier = self.last_paste.replace((epoch, wait));
        cx.spawn_in(window, async move |composer, cx| {
            let kept = kept.await;
            if let Some((before, read)) = earlier
                && before == epoch
            {
                let _ = read.recv().await;
            }
            let _ = composer.update(cx, |composer, cx| {
                let model = composer.model.read(cx);
                if model.desk.page != page
                    || model.draft_epoch != epoch
                    || (fallback && start.elapsed() > host::WAIT)
                {
                    return;
                }
                match kept {
                    Ok(incoming) => {
                        let paths = incoming.into_paths();
                        if !paths.is_empty() {
                            composer.attach(&paths, cx)
                        }
                    }
                    Err(_) if model.field_action != action => {}
                    Err(e) => composer
                        .model
                        .update(cx, |model, cx| model.not_kept(e.to_string(), cx)),
                }
            });
            drop(finished);
        })
        .detach();
        true
    }
}

/// A temporary file made for a paste belongs to its draft only after
/// delivery. Losing the window or the target must not leak the new file.
enum Incoming {
    New(PathBuf),
    Existing(Vec<PathBuf>),
}

impl Incoming {
    fn into_paths(mut self) -> Vec<PathBuf> {
        match &mut self {
            Self::New(file) => vec![std::mem::take(file)],
            Self::Existing(files) => std::mem::take(files),
        }
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        if let Self::New(file) = self
            && !file.as_os_str().is_empty()
        {
            let _ = std::fs::remove_file(file);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_new_undelivered_paste_is_discarded() {
        let dir = tempfile::tempdir().unwrap();
        let external = keep(dir.path(), "txt", b"shop").unwrap();
        let lost = keep(dir.path(), "png", b"site").unwrap();
        let accepted = keep(dir.path(), "png", b"shop").unwrap();
        drop(Incoming::Existing(vec![external.clone()]));
        drop(Incoming::New(lost.clone()));
        let paths = Incoming::New(accepted.clone()).into_paths();
        assert_eq!(paths, std::slice::from_ref(&accepted));
        assert!(external.is_file() && accepted.is_file() && !lost.exists());
    }
}
