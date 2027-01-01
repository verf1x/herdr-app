//! Effects of file actions. File reads, conversions, listing applications and
//! starting them run away from the window. A late reply cannot reopen a menu.
use super::platform::{self, Handler, Target};
use super::{Action, Asset, Do, Line, Model, Verb, places, reveal_label, tr};
use gpui::{
    App, AppContext as _, ClipboardEntry, ClipboardItem, Context, ExternalPaths, Global, Image,
    ImageFormat, Window,
};
use papers::export;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};

/// Only the actual app may invoke other applications or use the system
/// clipboard. Offscreen windows use their GPUI platform's private facilities.
pub(crate) struct Desktop;
impl Global for Desktop {}

fn pixels(path: &Path) -> io::Result<Vec<u8>> {
    let source = export::image(path)?;
    let image = feed::prints::pixels(&source).ok_or(io::ErrorKind::InvalidData)?;
    if source.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Ok(source);
    }
    let mut out = Cursor::new(Vec::new());
    image
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(io::Error::other)?;
    Ok(out.into_inner())
}

/// Keep the pixels selected at the press, including while a Save dialog is open.
/// Channel conversion and PNG encoding run only on request, off the UI thread.
enum Source {
    File(PathBuf),
    Page(std::sync::Arc<gpui::RenderImage>),
    Picture(std::sync::Arc<str>),
    Frame(PathBuf, std::time::Duration),
}

impl Source {
    fn new(file: &Asset) -> Self {
        if let Some(data) = &file.pixels {
            return Self::Picture(data.clone());
        }
        match &file.rendered {
            Some(page) => Self::Page(page.clone()),
            None => Self::File(PathBuf::from(&file.place.path)),
        }
    }

    fn png(&self) -> io::Result<Vec<u8>> {
        use image::ImageEncoder as _;
        let page = match self {
            Self::Page(page) => page,
            Self::Picture(data) => {
                let bytes = export::inline_png(data)?;
                feed::prints::pixels(&bytes).ok_or(io::ErrorKind::InvalidData)?;
                return Ok(bytes);
            }
            Self::Frame(path, at) => {
                return papers::frame(path, *at).map_err(|why| match why {
                    papers::Why::Gone => io::ErrorKind::NotFound.into(),
                    papers::Why::Nothing => io::ErrorKind::Unsupported.into(),
                    _ => io::ErrorKind::InvalidData.into(),
                });
            }
            Self::File(path) => return pixels(path),
        };
        let size = page.size(0);
        let mut bytes = page.as_bytes(0).ok_or(io::ErrorKind::InvalidData)?.to_vec();
        for dot in bytes.chunks_exact_mut(4) {
            dot.swap(0, 2);
        }
        let mut out = Vec::new();
        image::codecs::png::PngEncoder::new(&mut out)
            .write_image(
                &bytes,
                size.width.into(),
                size.height.into(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(io::Error::other)?;
        Ok(out)
    }

    fn save(self, folder: Option<PathBuf>, name: Option<&str>) -> io::Result<PathBuf> {
        let folder = match folder {
            Some(folder) => folder,
            None => {
                let folder = downloads()?;
                std::fs::create_dir_all(&folder)?;
                folder
            }
        };
        match self {
            Self::File(path) => export::copy(&path, &folder, name),
            Self::Page(_) | Self::Picture(_) | Self::Frame(..) => {
                export::bytes(&self.png()?, &folder, name.unwrap_or("image.png"))
            }
        }
    }
}

fn downloads() -> io::Result<PathBuf> {
    #[cfg(target_os = "linux")]
    if crate::launch::in_wsl() {
        return crate::pasted::wsl::downloads();
    }
    export::downloads()
}

fn reveal(path: PathBuf, cx: &mut Context<Model>) {
    // Both the menu and the notice must select the file in the same shell.
    #[cfg(target_os = "linux")]
    if crate::launch::in_wsl() && cx.has_global::<Desktop>() {
        return external(move || super::windows::reveal(&path), cx);
    }
    cx.reveal_path(&path)
}

fn clipboard(item: ClipboardEntry, cx: &mut App) {
    cx.write_to_clipboard(item.into());
}

pub(crate) fn saved(path: PathBuf, model: &mut Model, cx: &mut Context<Model>) {
    let title = format!("{} · {}", tr::COPY_SAVED.get(), reveal_label());
    let owner = cx.weak_entity();
    model.attention(
        title,
        path.display().to_string(),
        move |_, cx| {
            let _ = owner.update(cx, |_, cx| reveal(path.clone(), cx));
        },
        cx,
    );
}

fn save(source: Source, folder: Option<PathBuf>, name: Option<String>, cx: &mut Context<Model>) {
    save_with(move || source.save(folder, name.as_deref()), cx);
}

pub(crate) fn download(root: PathBuf, path: PathBuf, name: String, cx: &mut Context<Model>) {
    let desktop = cx.has_global::<Desktop>();
    save_with(
        move || {
            let folder = if desktop {
                downloads()?
            } else {
                root.join("Downloads")
            };
            export::from_page(&root, &path, &folder, &name)
        },
        cx,
    )
}

fn save_with(
    write: impl FnOnce() -> io::Result<PathBuf> + Send + 'static,
    cx: &mut Context<Model>,
) {
    let slots = crate::preview_slots(cx);
    let task = cx.background_spawn(async move {
        let _slot = slots.preparing().await;
        write()
    });
    cx.spawn(async move |model, cx| {
        let result = task.await;
        let _ = model.update(cx, |model, cx| match result {
            Ok(path) => saved(path, model, cx),
            Err(error) => {
                model.diagnostic(tr::FILE_COULD_NOT_BE_SAVED.get(), error.to_string(), cx)
            }
        });
    })
    .detach();
}

fn save_as(file: &Asset, window: &mut Window, cx: &mut Context<Model>) {
    let source = Source::new(file);
    let path = Path::new(&file.place.path);
    let Some(folder) = path.parent() else {
        return;
    };
    let default = file
        .suggested
        .as_deref()
        .or_else(|| path.file_name().and_then(|n| n.to_str()));
    let answer = cx.prompt_for_new_path(folder, default);
    cx.spawn_in(window, async move |model, cx| {
        let Ok(result) = answer.await else { return };
        let _ = model.update(cx, |model, cx| match result {
            Ok(Some(path)) => {
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .filter(|name| export::valid_name(name));
                if let Some((folder, name)) = path.parent().filter(|p| p.is_absolute()).zip(name) {
                    save(source, Some(folder.to_owned()), Some(name.to_owned()), cx);
                } else {
                    model.failure(tr::ENTER_A_FILE_NAME_WITHOUT_A_PATH.get().into(), cx);
                }
            }
            Err(err) => model.diagnostic(tr::COULDNT_SELECT_A_FOLDER.get(), err.to_string(), cx),
            Ok(None) => {}
        });
    })
    .detach();
}

fn copy(source: Source, picture: bool, cx: &mut Context<Model>) {
    let desktop = cx.has_global::<Desktop>();
    let slots = crate::preview_slots(cx);
    let task = cx.background_spawn(async move {
        if picture {
            let _slot = slots.preparing().await;
            let png = source.png()?;
            if desktop {
                platform::copy_pixels(&png)?;
                return Ok(None);
            }
            Ok(Some(ClipboardEntry::Image(Image::from_bytes(
                ImageFormat::Png,
                png,
            ))))
        } else if let Source::File(path) = source {
            if desktop {
                platform::copy_file(&path)?;
                Ok(None)
            } else {
                if !path.is_file() && !path.is_dir() {
                    return Err(io::ErrorKind::NotFound.into());
                }
                Ok::<_, io::Error>(Some(ClipboardEntry::ExternalPaths(ExternalPaths(
                    [path].into_iter().collect(),
                ))))
            }
        } else {
            Err(io::ErrorKind::InvalidInput.into())
        }
    });
    cx.spawn(async move |model, cx| {
        let result = task.await;
        let _ = model.update(cx, |model, cx| match result {
            Ok(Some(item)) => clipboard(item, cx),
            Ok(None) => {}
            Err(error) => model.diagnostic(tr::COPY_FAILED.get(), error.to_string(), cx),
        });
    })
    .detach();
}

fn contents(path: PathBuf, file: &Asset, cx: &mut Context<Model>) {
    if !file.text {
        return;
    }
    if let Some(text) = &file.draft {
        return cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
    }
    let task = cx.background_spawn(async move { papers::read(&path, None) });
    cx.spawn(async move |model, cx| {
        let result = task.await;
        let _ = model.update(cx, |model, cx| match result {
            Ok(papers::Found::Text(text)) if !text.is_part => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.text))
            }
            _ => model.warn(
                tr::COPY_FAILED.get(),
                tr::COPY_THE_FILE_INSTEAD.get().into(),
                cx,
            ),
        });
    })
    .detach();
}

fn open_error(error: io::Error, model: &mut Model, cx: &mut Context<Model>) {
    model.diagnostic(tr::COULDNT_OPEN_IT.get(), error.to_string(), cx);
}

fn external(work: impl FnOnce() -> io::Result<()> + Send + 'static, cx: &mut Context<Model>) {
    let task = cx.background_spawn(async move { work() });
    cx.spawn(async move |model, cx| {
        if let Err(error) = task.await {
            let _ = model.update(cx, |model, cx| open_error(error, model, cx));
        }
    })
    .detach();
}

fn launch(target: Target, app: Option<PathBuf>, cx: &mut Context<Model>) {
    if cx.has_global::<Desktop>() {
        return external(move || platform::open(target.resolve()?, app), cx);
    }
    let task = cx.background_spawn(async move { target.resolve() });
    cx.spawn(async move |model, cx| {
        let result = task.await;
        let _ = model.update(cx, |model, cx| match result {
            Ok(Target::File(path)) => cx.open_with_system(&path),
            Ok(target) => cx.open_url(&target.address()),
            Err(error) => open_error(error, model, cx),
        });
    })
    .detach();
}

fn choose(
    file: std::rc::Rc<Asset>,
    target: Target,
    model: &Model,
    window: &mut Window,
    cx: &mut Context<Model>,
) {
    #[cfg(not(target_os = "macos"))]
    if platform::windows()
        && cx.has_global::<Desktop>()
        && let Some(path) = target.path()
    {
        let path = path.to_owned();
        return external(move || super::windows::choose(&path), cx);
    }
    let finder = cx.has_global::<Desktop>();
    let path = target.path().map(Path::to_owned);
    let default_label = tr::DEFAULT.get();
    let list = cx.background_spawn(async move {
        if finder {
            platform::handlers(path.as_deref())
        } else {
            Ok(vec![Handler {
                name: default_label.into(),
                path: PathBuf::new(),
                default: false,
            }])
        }
    });
    let entity = cx.entity();
    let at = window.mouse_position();
    let page = model.desk.page.clone();
    window.defer(cx, move |window, cx| {
        if entity.read(cx).desk.page != page || entity.read(cx).menu.is_some() {
            return;
        }
        super::waiting(&entity, at, window, cx, list, move |result, _| {
            let mut lines = vec![];
            let act = |verb| {
                Do::Asset(Box::new(Action {
                    file: file.clone(),
                    verb,
                }))
            };
            match result {
                Ok(handlers) => {
                    for app in handlers {
                        let action = act(Verb::Launch(target.clone(), app.path));
                        let mut line = Line::pick(app.name, false, action).with("external-link");
                        if app.default {
                            line = line.tail(tr::DEFAULT.get());
                        }
                        lines.push(line);
                    }
                }
                Err(_) => lines.push(Line::Say(tr::COULDNT_LIST_APPLICATIONS.get().into())),
            }
            #[cfg(target_os = "macos")]
            if target.path().is_some() {
                lines.push(Line::pick(tr::OTHER_APP.get(), false, act(Verb::Other)).with("folder"));
            }
            if lines.is_empty() {
                lines.push(Line::Say(tr::NO_APPLICATIONS_FOUND.get().into()));
            }
            lines
        });
    });
}

#[cfg(target_os = "macos")]
fn pick_app(path: PathBuf, window: &mut Window, cx: &mut Context<Model>) {
    let answer = cx.prompt_for_paths(gpui::PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some(tr::OPEN_WITH.get().into()),
    });
    cx.spawn_in(window, async move |model, cx| {
        let Ok(Ok(Some(chosen))) = answer.await else {
            return;
        };
        if let Some(app) = chosen.into_iter().next().filter(|a| {
            a.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        }) {
            let _ = model.update(cx, |_, cx| launch(Target::File(path), Some(app), cx));
        }
    })
    .detach();
}

/// Only a real window can write into the person's Downloads folder.
/// A missing fixture directory must fail inside that fixture.
fn destination(path: &Path, cx: &App) -> Option<PathBuf> {
    if cx.has_global::<Desktop>() {
        return None;
    }
    Some(
        path.parent()
            .filter(|p| p.is_absolute())
            .map(|p| p.join("Downloads"))
            .unwrap_or_default(),
    )
}

impl Action {
    pub fn run(self, model: &mut Model, window: &mut Window, cx: &mut Context<Model>) {
        use Verb::*;
        let mut file = self.file;
        if let Some(guest) = client::wsl::current()
            && (file.place.path.starts_with(['/', '\\'])
                || file.place.path.as_bytes().get(1) == Some(&b':'))
        {
            let Some(name) = guest.paths.in_window(&file.place.path) else {
                model.say(tr::REMOTE_FILES_UNAVAILABLE.get().into(), cx);
                return;
            };
            if name != file.place.path {
                std::rc::Rc::make_mut(&mut file).place.path = name;
            }
        }
        let path = PathBuf::from(&file.place.path);
        let text = |s: String, cx: &mut App| cx.write_to_clipboard(ClipboardItem::new_string(s));
        let link = || file.link.as_deref().and_then(places::leads);
        match self.verb {
            Here => model.open_place(file.place.clone(), file.from, cx),
            Selected => {
                if let Some(s) = file.selected.as_ref() {
                    text(s.clone(), cx)
                }
            }
            Follow => match link() {
                Some(places::Leads::Page(url) | places::Leads::Out(url)) => cx.open_url(&url),
                Some(places::Leads::File(p)) => model.open_place(p, file.from, cx),
                None => {}
            },
            Linked => {
                if let Some(s) = file.link.as_ref() {
                    text(s.clone(), cx)
                }
            }
            CopyPath => text(file.place.path.clone(), cx),
            Relative(s) => text(s, cx),
            Link => text(file.place.as_url(), cx),
            Resource => {
                if let Some(s) = file.resource.as_ref() {
                    text(s.clone(), cx)
                }
            }
            Reveal => reveal(path, cx),
            Preferred(editor) => {
                if editor.system()
                    || model.desk.kept.editor != editor
                    || model.remote_machine().is_some()
                    || file.gone
                    || file.folder
                    || !path.is_absolute()
                {
                    return;
                }
                if cx.has_global::<Desktop>() {
                    let project = model.root();
                    external(
                        move || super::editor::open(editor, &path, project.as_deref()),
                        cx,
                    );
                } else {
                    launch(Target::File(path), None, cx);
                }
            }
            Browser | Outside | PickBrowser | With | LinkBrowser => {
                let target = if path.as_os_str().is_empty() || self.verb == LinkBrowser {
                    match link() {
                        Some(places::Leads::Page(url)) => Target::Web(url),
                        Some(places::Leads::Out(url)) if self.verb == Outside => {
                            Target::External(url)
                        }
                        _ => return,
                    }
                } else {
                    if matches!(self.verb, Browser | PickBrowser) {
                        Target::Browser(path, file.place.suffix.clone())
                    } else {
                        Target::File(path)
                    }
                };
                if matches!(self.verb, PickBrowser | With | LinkBrowser) {
                    choose(file, target, model, window, cx);
                } else {
                    launch(target, None, cx);
                }
            }
            Launch(target, app) => launch(target, Some(app), cx),
            #[cfg(target_os = "macos")]
            Other => pick_app(path, window, cx),
            Image => copy(Source::new(&file), true, cx),
            File => copy(Source::new(&file), false, cx),
            CopyFrame | SaveFrame => {
                let Some(at) = file.frame else { return };
                let source = Source::Frame(path.clone(), at);
                if self.verb == CopyFrame {
                    copy(source, true, cx);
                } else {
                    let name = format!("frame-{}ms.png", at.as_millis());
                    save(source, destination(&path, cx), Some(name), cx);
                }
            }
            Contents => contents(path, &file, cx),
            Save => save_as(&file, window, cx),
            Download => {
                save(
                    Source::new(&file),
                    destination(&path, cx),
                    file.suggested.clone(),
                    cx,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_saved_page_has_the_colours_of_the_screen() {
        let page = feed::prints::bare((2, 1), vec![3, 2, 1, 255, 1, 2, 255, 255]);
        let png = Source::Page(page.clone()).png().unwrap();
        let image = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(image.as_raw(), &[1, 2, 3, 255, 255, 2, 1, 255]);
        assert_eq!(page.as_bytes(0).unwrap()[..4], [3, 2, 1, 255]);
    }
}
