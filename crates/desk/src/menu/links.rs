// File actions and labels follow KirillSachkov/herdr-kit@0fe9b6676509f299e2064c234807dfd3fac2f44e
// (actions.js, file-tools.js, ru.js, MIT, see licenses/herdr-kit-MIT.txt).
//! One set of choices for a file in a chat, a tree, a change or an open document.
//! The menu holds a value, so a later press cannot target the next document.
#[cfg(target_os = "macos")]
mod apple;
pub(crate) mod editor;
mod page;
pub(crate) use page::page;
mod platform;
mod run;
pub(crate) use run::{Desktop, download, saved};
#[cfg(not(target_os = "macos"))]
mod windows;
#[cfg(not(target_os = "macos"))]
mod xdg;

use super::{Do, Line, Model, open};
use crate::Tab;
use feed::lang::book as tr;
use feed::places::{self, Leads, Place, is_page};
use gpui::{App, AppContext as _, Entity, Pixels, Point, Window};
use gpui_base::input::Rope;
use std::path::PathBuf;
use std::rc::Rc;

pub(crate) fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        tr::SHOW_IN_FINDER.get()
    } else if platform::windows() {
        tr::SHOW_IN_EXPLORER.get()
    } else {
        tr::SHOW_IN_FILE_MANAGER.get()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Asset {
    pub place: Place,
    pub folder: bool,
    pub gone: bool,
    pub current: bool,
    pub linked: bool,
    pub from: Option<Tab>,
    pub text: bool,
    pub draft: Option<Rope>,
    pub suggested: Option<String>,
    /// A rendered page has pixels and a suggested name, but no file of its own.
    pub rendered: Option<std::sync::Arc<gpui::RenderImage>>,
    pub pixels: Option<std::sync::Arc<str>>,
    pub frame: Option<std::time::Duration>,
    pub resource: Option<String>,
    pub link: Option<String>,
    pub selected: Option<String>,
    quote_chat: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    file: Rc<Asset>,
    verb: Verb,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Verb {
    Selected,
    Follow,
    LinkBrowser,
    Linked,
    Here,
    Browser,
    PickBrowser,
    Outside,
    Preferred(editor::Editor),
    With,
    Reveal,
    Image,
    CopyFrame,
    SaveFrame,
    File,
    Contents,
    CopyPath,
    Relative(String),
    Resource,
    Link,
    Download,
    Save,
    Launch(platform::Target, PathBuf),
    #[cfg(target_os = "macos")]
    Other,
}

use Verb::*;

impl Verb {
    pub fn id(&self) -> &'static str {
        match self {
            Selected => "selected",
            Follow => "follow",
            LinkBrowser => "link-browser",
            Linked => "linked",
            Here => "here",
            Browser => "browser",
            PickBrowser => "choose-browser",
            Outside => "outside",
            Preferred(editor) => editor.control(),
            With => "with",
            Reveal => "reveal",
            Image => "image",
            CopyFrame => "copy-frame",
            SaveFrame => "save-frame",
            File => "file",
            Contents => "text",
            CopyPath => "path",
            Relative(_) => "relative",
            Resource => "resource",
            Link => "link",
            Download => "download",
            Save => "save",
            Launch(..) => "launch",
            #[cfg(target_os = "macos")]
            Other => "other",
        }
    }

    pub fn button(&self, folder: bool) -> (&'static str, &'static str) {
        match self {
            Selected => ("copy", tr::COPY_SELECTED_TEXT.get()),
            Follow => ("external-link", tr::OPEN_LINK.get()),
            LinkBrowser | PickBrowser => ("layers", tr::CHOOSE_BROWSER.get()),
            Here => (
                if folder { "folder" } else { "panel-right" },
                tr::OPEN_IN_HERDR.get(),
            ),
            Browser => ("globe", tr::OPEN_IN_BROWSER.get()),
            Outside if folder => ("folder-open", tr::OPEN_THE_FOLDER.get()),
            Outside => ("external-link", tr::OPEN_IN_ITS_APP.get()),
            Preferred(_) => ("external-link", tr::EXTERNAL_EDITOR.get()),
            With => ("layers", tr::OPEN_WITH.get()),
            Reveal => ("folder", reveal_label()),
            Image => ("image", tr::COPY_IMAGE.get()),
            CopyFrame => ("image", tr::COPY_VIDEO_FRAME.get()),
            SaveFrame => ("download", tr::SAVE_VIDEO_FRAME.get()),
            File => (
                "copy",
                if folder {
                    tr::COPY_FOLDER.get()
                } else {
                    tr::COPY_FILE.get()
                },
            ),
            Contents => ("file-text", tr::COPY_FILE_CONTENTS.get()),
            CopyPath => ("files", tr::COPY_PATH.get()),
            Relative(_) => ("list-tree", tr::COPY_RELATIVE_PATH.get()),
            Resource => ("globe", tr::COPY_IMAGE_ADDRESS.get()),
            Link | Linked => ("globe", tr::COPY_LINK.get()),
            Download => ("download", tr::SAVE_TO_DOWNLOADS.get()),
            Save => ("folder-plus", tr::SAVE_A_COPY_TO.get()),
            Launch(..) => ("external-link", tr::OPEN_IN_ITS_APP.get()),
            #[cfg(target_os = "macos")]
            Other => ("folder", tr::OTHER_APP.get()),
        }
    }
}

impl Action {
    pub fn id(&self) -> &'static str {
        self.verb.id()
    }
}

pub fn picture(path: &str) -> bool {
    places::is_picture(path)
        || papers::kind(std::path::Path::new(path)) == Some(papers::Kind::Picture)
}

fn browser_can_read(path: &str) -> bool {
    is_page(path)
        || picture(path)
        || path.rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "pdf"
                    | "mp4"
                    | "m4v"
                    | "mov"
                    | "webm"
                    | "ogv"
                    | "mp3"
                    | "wav"
                    | "m4a"
                    | "ogg"
                    | "opus"
            )
        })
}

/// Reserve 28 points per control and always keep More and the reload key.
pub fn quick(path: &str, folder: bool, room: f32, live: bool) -> Vec<Verb> {
    let count = (room / 28.) as usize;
    let count = count.saturating_sub(1 + usize::from(live));
    let choices = if folder {
        vec![Reveal, File]
    } else {
        vec![
            if is_page(path) { Browser } else { Outside },
            Reveal,
            if picture(path) { Image } else { File },
            Download,
        ]
    };
    choices.into_iter().take(count).collect()
}

impl Asset {
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            place: Place {
                path: path.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    pub fn action(self, verb: Verb) -> Action {
        Action {
            file: Rc::new(self),
            verb,
        }
    }

    fn choices(&self, root: Option<&str>) -> Vec<Option<Verb>> {
        let mut lines = vec![];
        if self.selected.as_ref().is_some_and(|s| !s.is_empty()) {
            lines.push(Some(Selected));
        }
        let link = self.link.as_deref().and_then(places::leads);
        let path = &self.place.path;
        if path.is_empty() {
            match link {
                Some(Leads::Page(_)) => {
                    lines.extend([Some(Browser), Some(PickBrowser), Some(Linked)])
                }
                Some(Leads::Out(_)) => lines.extend([Some(Outside), Some(Linked)]),
                _ => {}
            }
            if self.resource.is_some() {
                lines.push(Some(Resource));
            }
            return lines;
        }
        if let Some(to) = &link {
            lines.push(Some(Follow));
            if matches!(to, Leads::Page(_)) {
                lines.push(Some(LinkBrowser));
            }
            lines.push(Some(Linked));
        }
        if self.rendered.is_some() || self.pixels.is_some() {
            if !lines.is_empty() {
                lines.push(None);
            }
            lines.push(Some(Image));
            if self.resource.is_some() {
                lines.push(Some(Resource));
            }
            lines.extend([None, Some(Download), Some(Save)]);
            return lines;
        }
        let html = !self.folder && is_page(path);
        if !self.gone {
            if !self.current {
                if !lines.is_empty() {
                    lines.push(None);
                }
                lines.push(Some(Here));
            }
            if !self.folder && browser_can_read(path) {
                lines.push(Some(Browser));
            }
            if html {
                lines.push(Some(PickBrowser));
            }
            lines.push(Some(Outside));
            if !self.folder {
                lines.push(Some(With));
            }
            lines.extend([Some(Reveal), None]);
            if self.frame.is_some() && !self.folder {
                lines.extend([Some(CopyFrame), Some(SaveFrame), None]);
            }
            if !self.folder && picture(path) {
                lines.push(Some(Image));
            }
            lines.push(Some(File));
            if self.text && !self.folder {
                lines.push(Some(Contents));
            }
        }
        lines.push(Some(CopyPath));
        if let Some(root) = root.filter(|s| !s.is_empty())
            && let Ok(rel) = std::path::Path::new(path).strip_prefix(root)
            && !rel.as_os_str().is_empty()
            && !rel
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            lines.push(Some(Relative(rel.to_string_lossy().into_owned())));
        }
        if self.resource.is_some() {
            lines.push(Some(Resource));
        } else if link.is_none()
            && (self.linked || html || self.place.line.is_some() || !self.place.suffix.is_empty())
        {
            lines.push(Some(Link));
        }
        if !self.gone && !self.folder {
            lines.extend([None, Some(Download), Some(Save)]);
        }
        lines
    }

    fn lines(self, model: &Model) -> Vec<Line> {
        let root = model.root();
        let file = Rc::new(self);
        let mut choices = file.choices(root.as_deref());
        let editor = model.desk.kept.editor;
        if !editor.system()
            && model.remote_machine().is_none()
            && places::absolute(&file.place.path)
            && let Some(index) = choices.iter().position(|v| *v == Some(With))
        {
            choices.insert(index, Some(Preferred(editor)));
        }
        let mut lines: Vec<_> = choices
            .into_iter()
            .map(|verb| {
                let Some(verb) = verb else { return Line::Rule };
                let (icon, name) = verb.button(file.folder);
                let name = if let Preferred(editor) = &verb {
                    tr::EDIT_WITH_APP.with(editor.name())
                } else {
                    name.to_owned()
                };
                let act = Action {
                    file: file.clone(),
                    verb,
                };
                Line::pick(name, false, Do::Asset(Box::new(act))).with(icon)
            })
            .collect();
        if let (Some(chat), Some(text)) = (&file.quote_chat, &file.selected)
            && !text.trim().is_empty()
            && model.can_append(chat)
        {
            lines.insert(
                1,
                Line::pick(
                    tr::QUOTE_SELECTION.get(),
                    false,
                    Do::Quote(chat.clone(), text.clone()),
                )
                .with("message-square-plus"),
            );
        }
        lines
    }

    pub fn menu(self, model: &Entity<Model>, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let lines = self.lines(model.read(cx));
        if !lines.is_empty() {
            open(
                model,
                "link",
                move |_, _| lines.clone().into(),
                Some(at),
                window,
                cx,
            );
        }
    }
}

pub(crate) fn image_action(
    model: &Entity<Model>,
    path: &str,
    action: feed::PictureAction,
    window: &mut Window,
    cx: &mut App,
) {
    let mut asset = Asset::new(path);
    asset.current = true;
    let verb = match action {
        feed::PictureAction::Menu(at) => return asset.menu(model, at, window, cx),
        feed::PictureAction::Copy => Image,
        feed::PictureAction::Download => Download,
    };
    model.update(cx, |model, cx| asset.action(verb).run(model, window, cx));
}

pub(crate) fn link(
    model: &Entity<Model>,
    target: &Leads,
    at: Point<Pixels>,
    from: Option<Tab>,
    link: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let selection = gpui_base::TextSelection::selected_text(window, cx);
    let mut asset = Asset {
        from,
        link,
        selected: (!selection.is_empty()).then_some(selection),
        ..Default::default()
    };
    match target {
        Leads::File(place) => {
            asset.place = place.clone();
            asset.linked = true;
            let path = PathBuf::from(&place.path);
            let task = cx.background_spawn(async move { papers::stands(&path) });
            waiting(model, at, window, cx, task, move |kind, model| {
                asset.folder = kind == Some(true);
                asset.gone = kind.is_none();
                asset.lines(model)
            });
        }
        Leads::Page(url) | Leads::Out(url) => {
            asset.link = Some(url.clone());
            asset.menu(model, at, window, cx);
        }
    }
}

/// Keep the keyboard and cancellation available while looking up a file
/// or listing the system handlers. Each open gets a new focus handle.
fn waiting<T: 'static>(
    model: &Entity<Model>,
    at: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
    task: gpui::Task<T>,
    finish: impl FnOnce(T, &Model) -> Vec<Line> + 'static,
) {
    open(
        model,
        "link",
        |_, _| vec![Line::Say(tr::LOADING.get().to_owned())].into(),
        Some(at),
        window,
        cx,
    );
    let Some(focus) = model.read(cx).menu.as_ref().map(|m| m.focus.clone()) else {
        return;
    };
    let weak = model.downgrade();
    cx.spawn(async move |cx| {
        let result = task.await;
        let _ = weak.update(cx, |model, cx| {
            if !model.menu.as_ref().is_some_and(|menu| menu.focus == focus) {
                return;
            }
            let lines = finish(result, model);
            if let Some(menu) = model.menu.as_mut() {
                menu.lines = lines.clone().into();
                menu.make = Rc::new(move |_, _| lines.clone().into());
                menu.chosen = None;
                cx.notify();
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ids(asset: &Asset) -> Vec<&'static str> {
        asset
            .choices(Some("/shop"))
            .into_iter()
            .flatten()
            .map(|a| a.id())
            .collect()
    }
    #[test]
    fn header_actions_fit_and_are_also_in_the_menu() {
        for (path, folder, live) in [
            ("shop.rs", false, false),
            ("shop.html", false, true),
            ("cart.png", false, false),
            ("cart.png", true, false),
        ] {
            let mut asset = Asset::new(path);
            asset.current = true;
            asset.folder = folder;
            let ids = ids(&asset);
            for n in 0..10 {
                let shown = quick(path, folder, 28. * n as f32, live);
                assert!(shown.iter().all(|v| ids.contains(&v.id())));
                assert!(shown.len() <= (n as usize).saturating_sub(1 + usize::from(live)));
            }
        }
        assert_eq!(quick("shop.html", false, 84., true), [Browser]);
        assert_eq!(
            quick("shop.png", false, 140., false),
            [Outside, Reveal, Image, Download]
        );
        assert_eq!(quick("shop.png", true, 140., false), [Reveal, File]);
    }

    #[test]
    fn the_browser_is_offered_for_pages_and_media_not_text_or_archives() {
        for name in [
            "shop.xhtml",
            "shop.HTM",
            "shop.html",
            "shop.xhtm",
            "shop.pdf",
            "shop.mp4",
            "shop.m4v",
            "shop.mov",
            "shop.webm",
            "shop.ogv",
            "shop.mp3",
            "shop.wav",
            "shop.m4a",
            "shop.ogg",
            "shop.opus",
            "shop.avif",
            "shop.heif",
            "shop.png",
            "shop.svg",
        ] {
            let file = Asset::new(name);
            assert!(ids(&file).contains(&"browser"), "{name}");
            assert_eq!(ids(&file).contains(&"choose-browser"), is_page(name));
        }
        for name in ["shop.rs", "shop.tar", "shop.html.txt"] {
            assert!(!ids(&Asset::new(name)).contains(&"browser"));
        }
    }

    #[test]
    fn only_a_file_in_the_project_has_a_relative_path() {
        let mut file = Asset::new("/shop/cart.js");
        file.gone = true;
        assert_eq!(ids(&file), ["path", "relative"]);
        for name in ["/shop/../site", "/shopping/a", "/shop"] {
            file.place.path = name.into();
            assert_eq!(ids(&file), ["path"]);
        }
    }
    #[test]
    fn folders_and_missing_files_are_not_pictures_or_web_pages() {
        let mut folder = Asset::new("/shop/cart.html");
        folder.folder = true;
        assert_eq!(
            ids(&folder),
            ["here", "outside", "reveal", "file", "path", "relative"]
        );
        folder.place.path = "/shop/cart.png".into();
        assert_eq!(
            ids(&folder),
            ["here", "outside", "reveal", "file", "path", "relative"]
        );
        folder.gone = true;
        assert_eq!(ids(&folder), ["path", "relative"]);
        for name in ["promo.svg", "sale.JPEG", "shop.heic", "cart.avif"] {
            let pic = Asset::new(name);
            assert!(ids(&pic).contains(&"image"));
            assert!(ids(&pic).contains(&"browser"));
        }
    }
    #[test]
    fn linked_images_keep_the_selection_the_link_and_the_original_address_separate() {
        let mut file = Asset::new("/shop/cart.png");
        file.resource = Some("https://shop.example/cart.png".into());
        file.selected = Some("Buy".into());
        file.link = Some("https://shop.example/store".into());
        assert_eq!(
            ids(&file),
            [
                "selected",
                "follow",
                "link-browser",
                "linked",
                "here",
                "browser",
                "outside",
                "with",
                "reveal",
                "image",
                "file",
                "path",
                "relative",
                "resource",
                "download",
                "save"
            ]
        );
        file.link = Some("javascript:run()".into());
        assert!(!ids(&file).contains(&"follow"));
    }
}
