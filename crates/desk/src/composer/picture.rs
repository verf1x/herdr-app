//! Marking an attachment never edits the file that the person chose.
//! A system window capture uses the same preview before entering a draft.
mod capture;
mod data;
mod ink;
mod view;

use super::*;
use crate::{DraftTarget, over};
use data::{CopyFile, Picture};
use gpui::{Bounds, Pixels, Task, WeakEntity};
use ink::{Mark, Tool};

type Loaded = Result<Option<Picture>, ()>;

struct Editor {
    model: WeakEntity<Model>,
    composer: WeakEntity<Composer>,
    target: DraftTarget,
    action: u64,
    original: Option<(usize, String)>,
    picture: Option<Picture>,
    tool: Tool,
    marks: Vec<Mark>,
    drag: Option<Mark>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    controls: over::Controls,
    busy: bool,
    failed: bool,
}

impl Composer {
    pub(super) fn mark_picture(&self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.files.get(n).filter(|p| is_picture(p)).cloned() else {
            return;
        };
        let original = Some((n, path.clone()));
        let read = cx.background_executor().spawn(async move {
            Picture::read(std::path::Path::new(&path))
                .map(Some)
                .map_err(|_| ())
        });
        self.picture_editor(original, read, window, cx);
    }

    pub(super) fn pick_window(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.model.read(cx).can_insert() {
            return;
        }
        // Not even an accidentally activated button in a GPUI test is
        // allowed to start a picker on the developer's desktop.
        if cx.is_test() {
            self.model.update(cx, |m, cx| {
                m.say(tr::WINDOW_PICKER_UNAVAILABLE.get().into(), cx)
            });
            return;
        }
        #[cfg(target_os = "macos")]
        {
            let Some(folder) = self.model.read(cx).pasted() else {
                return;
            };
            let read = cx
                .background_executor()
                .spawn(async move { capture::choose(&folder).map_err(|_| ()) });
            self.picture_editor(None, read, window, cx);
        }
        #[cfg(target_os = "linux")]
        {
            let read = cx
                .background_executor()
                .spawn(async move { capture::choose().await.ok_or(()) });
            self.picture_editor(None, read, window, cx);
        }
        #[cfg(windows)]
        {
            let Some(pick) = capture::choose(window) else {
                self.model.update(cx, |m, cx| {
                    m.say(tr::WINDOW_PICKER_UNAVAILABLE.get().into(), cx)
                });
                return;
            };
            let action = self.model.update(cx, Model::begin_action);
            cx.spawn_in(window, async move |composer, cx| {
                let result = pick.await;
                let _ = composer.update_in(cx, |composer, window, cx| {
                    if composer.model.read(cx).field_action != action {
                        return;
                    }
                    composer.focus(window, cx);
                    let text = match result {
                        Some(true) => tr::WINDOW_PICKER_PASTE,
                        Some(false) => return,
                        None => tr::WINDOW_PICKER_UNAVAILABLE,
                    };
                    composer
                        .model
                        .update(cx, |m, cx| m.say(text.get().into(), cx));
                });
            })
            .detach();
        }
    }

    fn picture_editor(
        &self,
        original: Option<(usize, String)>,
        read: Task<Loaded>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.model.read(cx).draft_target() else {
            return;
        };
        let action = self.model.update(cx, Model::begin_action);
        let composer = cx.entity().downgrade();
        let model = self.model.downgrade();
        over::open(
            &self.model,
            "picture-editor",
            over::Place::Center,
            window,
            cx,
            |window, cx| {
                cx.spawn_in(window, async move |editor, cx| {
                    let result = read.await;
                    let _ = editor.update_in(cx, |editor: &mut Editor, window, cx| {
                        editor.loaded(result, window, cx)
                    });
                })
                .detach();
                Editor {
                    model,
                    composer,
                    target,
                    action,
                    original,
                    picture: None,
                    tool: Tool::Arrow,
                    marks: vec![],
                    drag: None,
                    bounds: Rc::new(Cell::new(Bounds::default())),
                    controls: over::Controls::default(),
                    busy: false,
                    failed: false,
                }
            },
        );
    }

    fn replace_picture(
        &mut self,
        n: usize,
        from: &str,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A file chip is a real reference in the outgoing words. Retarget
        // only matching chips. A manually typed path is still the user's text.
        let key = format!("file:{from}");
        let links = self
            .field
            .read(cx)
            .tokens()
            .iter()
            .rev()
            .filter(|t| t.token().id().as_ref() == key)
            .map(|t| (t.range(), t.token().text().replacen(from, &path, 1)))
            .collect::<Vec<_>>();
        self.files[n] = path.clone();
        if !links.is_empty() {
            self.field.update(cx, |field, cx| {
                for (range, text) in links {
                    let _ = field.replace_range_with_token(
                        range,
                        chips::file(&path, &text),
                        window,
                        cx,
                    );
                }
            });
            self.typed(window, cx);
        }
        self.changed(cx);
    }
}

impl Editor {
    /// Escape, a dismissed picker, switching threads and sending from
    /// elsewhere must not deliver the image to a different draft.
    fn current(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<Model>> {
        let model = self.model.upgrade()?;
        let state = model.read(cx);
        if !state
            .over
            .as_ref()
            .is_some_and(|o| o.contains(cx.entity_id()))
        {
            return None;
        }
        if state.field_action != self.action || state.draft_target().as_ref() != Some(&self.target)
        {
            over::close(&model, window, cx);
            return None;
        }
        Some(model)
    }

    fn loaded(&mut self, result: Loaded, window: &mut Window, cx: &mut Context<Self>) {
        let Some(model) = self.current(window, cx) else {
            return;
        };
        match result {
            Ok(Some(picture)) => {
                self.picture = Some(picture);
                cx.notify()
            }
            Ok(None) => over::close(&model, window, cx),
            Err(()) => {
                over::close(&model, window, cx);
                let message = if self.original.is_some() {
                    tr::PICTURE_UNAVAILABLE
                } else {
                    tr::WINDOW_PICKER_UNAVAILABLE
                };
                model.update(cx, |m, cx| m.say(message.get().into(), cx));
            }
        }
    }

    fn can_save(&self) -> bool {
        !self.busy
            && self.picture.is_some()
            && self.drag.is_none()
            && (self.original.is_none() || !self.marks.is_empty())
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(model) = self.current(window, cx) else {
            return;
        };
        if !self.can_save() {
            return;
        }
        let Some(folder) = model.read(cx).pasted() else {
            return;
        };
        let data = self.picture.as_ref().unwrap().data.clone();
        let marks = self.marks.clone();
        self.busy = true;
        self.failed = false;
        cx.notify();
        let saved = cx
            .background_executor()
            .spawn(async move { CopyFile::write(&folder, &data, &marks) });
        cx.spawn_in(window, async move |editor, cx| {
            let file = saved.await;
            let _ = editor.update_in(cx, |editor, window, cx| {
                if editor.current(window, cx).is_none() {
                    return;
                }
                editor.busy = false;
                match file {
                    Ok(saved) => editor.deliver(saved, window, cx),
                    Err(_) => {
                        editor.failed = true;
                        cx.notify()
                    }
                }
            });
        })
        .detach();
    }

    fn deliver(&self, saved: CopyFile, window: &mut Window, cx: &mut Context<Self>) {
        let Some(model) = self.current(window, cx) else {
            return;
        };
        over::close(&model, window, cx);
        let _ = self.composer.update(cx, |composer, cx| {
            let Some(path) = Composer::attachment_name(saved.path()) else {
                composer.unreachable_attachment(cx);
                return;
            };
            if let Some((n, original)) = &self.original {
                if composer.files.get(*n) != Some(original) {
                    return;
                }
                composer.replace_picture(*n, original, path, window, cx);
            } else {
                composer.files.push(path);
                composer.changed(cx);
            }
            saved.retain();
            composer.focus(window, cx);
        });
    }
}

#[gpui::test]
fn a_chosen_window_is_a_private_attachment_only_after_accepting_its_preview(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("site.png");
    image::RgbImage::from_pixel(350, 140, image::Rgb([70, 120, 88]))
        .save(&source)
        .unwrap();
    cx.update(|cx| {
        gpui_base::init(cx);
        crate::keys(None, cx);
        if std::env::var_os("HERDR_TEST_DARK").is_some() {
            Look::dark()
        } else {
            Look::light()
        }
        .install(cx);
    });
    let model = cx.new(|cx| Model::new(|_| 1, Some(dir.path().join("window.json")), cx));
    let (shell, cx) = cx.add_window_view(|w, cx| crate::Shell::new(model.clone(), w, cx));
    model.update(cx, |m, cx| m.hear([client::Word::Here], cx));
    cx.run_until_parked();
    let composer = shell.read_with(cx, |s, _| s.composer.clone());
    let pick = |cx: &mut gpui::VisualTestContext, selected: bool| {
        let picture = selected.then(|| Picture::read(&source).unwrap());
        cx.update(|w, cx| {
            composer.update(cx, |c, cx| {
                c.picture_editor(None, Task::ready(Ok(picture)), w, cx)
            })
        });
        cx.run_until_parked();
    };
    let click = |cx: &mut gpui::VisualTestContext, id: &'static str| {
        let at = cx.debug_bounds(id).unwrap().center();
        cx.simulate_click(at, gpui::Modifiers::default());
        cx.run_until_parked();
    };
    pick(cx, false);
    assert!(cx.debug_bounds("picture-editor").is_none());
    pick(cx, true);
    click(cx, "picture-cancel");
    assert!(!dir.path().join("pasted").exists());
    pick(cx, true);
    model.update(cx, Model::begin_action);
    click(cx, "picture-accept");
    assert!(!dir.path().join("pasted").exists());
    // Park after accepting the preview, before its rendered copy arrives.
    cx.simulate_input("One apple");
    pick(cx, true);
    let position = cx.debug_bounds("picture-accept").unwrap().center();
    cx.simulate_mouse_down(
        position,
        gpui::MouseButton::Left,
        gpui::Modifiers::default(),
    );
    cx.update(|window, cx| {
        window.dispatch_event(
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                position,
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
            }),
            cx,
        );
        composer.update(cx, |c, cx| c.park(window, cx));
    });
    cx.run_until_parked();
    assert!(composer.read_with(cx, |c, cx| c.draft(cx)).is_empty());
    assert_eq!(
        std::fs::read_dir(dir.path().join("pasted"))
            .unwrap()
            .count(),
        0
    );
    pick(cx, true);
    assert!(cx.debug_bounds("picture-paper").is_some());
    click(cx, "picture-accept");
    let draft = composer.read_with(cx, |c, cx| c.draft(cx));
    assert_eq!(draft.files.len(), 1);
    let path = std::path::Path::new(&draft.files[0]);
    assert!(path.starts_with(dir.path().join("pasted")));
    assert_eq!(
        image::open(path).unwrap().into_rgb8(),
        image::open(source).unwrap().into_rgb8()
    );
    assert!(draft.text.is_empty());
}
