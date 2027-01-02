//! Measure only while the profile storage dialog is open, on explicit request.
use crate::{Happened, Model, over};
use feed::{
    lang::book as tr,
    look::{Look, SMALL},
};
use gpui::{App, Context, Entity, Role, Window, div, prelude::*, px};
use papers::storage::Sizes;
use refresh::Download;
use std::path::PathBuf;

pub(crate) fn open(model: &Entity<Model>, window: &mut Window, cx: &mut App) {
    let Some(home) = model.read(cx).home_folder().map(PathBuf::from) else {
        return;
    };
    over::open(
        model,
        "storage",
        over::Place::Center,
        window,
        cx,
        move |_, cx| {
            let mut panel = Storage {
                model: model.clone(),
                home,
                controls: Default::default(),
                sizes: None,
                unused: 0,
                archive: None,
                loading: false,
                deleting: false,
                failed: false,
                confirm: None,
            };
            cx.subscribe(model, |this: &mut Storage, _, ev, cx| {
                if matches!(ev, Happened::Updates) {
                    if this.confirm == Some(Choice::Archive) {
                        this.confirm = None;
                    }
                    let updates = &this.model.read(cx).updates;
                    if this.deleting && updates.ready() {
                        let failed = updates.failed();
                        this.deleting = false;
                        this.load(None, failed, cx);
                    }
                    cx.notify();
                }
            })
            .detach();
            panel.load(None, false, cx);
            panel
        },
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    Previews,
    Archive,
}

struct Storage {
    model: Entity<Model>,
    home: PathBuf,
    controls: over::Controls,
    sizes: Option<Sizes>,
    unused: u64,
    archive: Option<Download>,
    loading: bool,
    deleting: bool,
    failed: bool,
    confirm: Option<Choice>,
}

impl Storage {
    fn load(&mut self, remove: Option<Sizes>, failed: bool, cx: &mut Context<Self>) {
        if self.loading || self.deleting {
            return;
        }
        self.confirm = None;
        self.loading = true;
        self.failed = false;
        let home = self.home.clone();
        let work = cx.background_executor().spawn(async move {
            let removed = remove.is_none_or(|sizes| sizes.clear_previews().is_ok());
            let sizes = Sizes::measure(&home).ok();
            let unused = sizes.as_ref().map_or(0, Sizes::unused);
            let archive = refresh::Layout::for_window()
                .map(|app| app.download())
                .transpose();
            let failed = failed || !removed || sizes.is_none() || archive.is_err();
            (sizes, unused, archive.ok().flatten().flatten(), failed)
        });
        cx.spawn(async move |panel, cx| {
            let result = work.await;
            let _ = panel.update(cx, |panel, cx| {
                (panel.sizes, panel.unused, panel.archive, panel.failed) = result;
                panel.loading = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.deleting {
            return;
        }
        match self.confirm.take() {
            Some(Choice::Previews) => {
                let plan = self.sizes.take();
                self.load(plan, false, cx);
            }
            Some(Choice::Archive) if self.model.read(cx).updates.ready() => {
                if let Some(package) = self.archive.take().filter(|p| !p.queued) {
                    self.deleting = true;
                    self.model.update(cx, |m, cx| {
                        m.update_build(refresh::Action::Discard(package), cx)
                    });
                }
            }
            _ => {}
        }
        cx.notify();
    }
}

fn bytes(n: u64) -> String {
    if n < 1024 {
        return format!("{n} {}", tr::BYTES_ABBR.get());
    }
    let (unit, scale) = if n < 1 << 20 {
        (tr::KB, 1024.)
    } else {
        (tr::MB, 1_048_576.)
    };
    let count = format!("{:.1}", n as f64 / scale).replace('.', tr::DECIMAL_SEPARATOR.get());
    format!("{count} {}", unit.get())
}

impl Render for Storage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let room = window.viewport_size();
        let action = |id: &'static str, text: &'static str| {
            self.controls
                .item(id, look, cx)
                .debug_selector(|| id.into())
                .role(Role::Button)
                .aria_label(text)
                .flex()
                .items_center()
                .justify_center()
                .min_h(px(30.))
                .px(px(9.))
                .rounded(px(7.))
                .bg(look.hover)
                .hover(|s| s.bg(look.selected))
                .cursor_pointer()
                .child(text)
        };
        let row = || div().flex().flex_none().items_center().gap(px(7.));
        let size = |id: &'static str, text: &'static str, count: u64| {
            let value = bytes(count);
            row()
                .id(id)
                .debug_selector(|| id.into())
                .role(Role::Label)
                .aria_label(format!("{text} · {value}"))
                .child(div().flex_1().child(text))
                .child(value)
        };
        let note = |text| div().flex_none().text_color(look.muted).child(text);
        let mut body =
            div()
                .id("storage-body")
                .w(px((f32::from(room.width) - 24.).clamp(120., 410.)))
                .max_h(px((f32::from(room.height) - 24.).max(60.)))
                .overflow_y_scroll()
                .track_scroll(&self.controls.scroll)
                .p(px(15.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .text_size(px(SMALL))
                .child(
                    row()
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .flex_1()
                                .child(tr::STORAGE.get()),
                        )
                        .child(action("storage-close", tr::CLOSE.get()).on_click(
                            cx.listener(|this, _, w, cx| over::close(&this.model, w, cx)),
                        )),
                );
        if self.loading || self.deleting {
            return body.child(note(tr::LOADING.get()));
        }
        if self.failed {
            body = body.child(note(tr::STORAGE_FAILED.get()).text_color(look.bad));
        }
        if let Some(sizes) = &self.sizes {
            body = body
                .child(size(
                    "storage-journal",
                    tr::STORAGE_JOURNAL.get(),
                    sizes.journal,
                ))
                .child(size("storage-turns", tr::STORAGE_TURNS.get(), sizes.turns))
                .child(size(
                    "storage-attachments",
                    tr::STORAGE_ATTACHMENTS.get(),
                    sizes.attachments,
                ))
                .child(size(
                    "storage-previews",
                    tr::STORAGE_PREVIEWS.get(),
                    sizes.previews,
                ));
            if sizes.partial {
                body = body.child(note(tr::STORAGE_PARTIAL.get()));
            }
            if self.unused > 0 {
                body = body.child(size("storage-old", tr::STORAGE_OLD.get(), self.unused));
            }
        }
        if let Some(archive) = &self.archive {
            body = body.child(size(
                "storage-download",
                tr::STORAGE_DOWNLOAD.get(),
                archive.bytes,
            ));
            if archive.queued {
                body = body.child(note(tr::STORAGE_QUEUED.get()));
            } else if archive.prefetch {
                body = body.child(note(tr::STORAGE_PREFETCH.get()));
            }
        }
        body = body.child(note(tr::STORAGE_PROTECTED.get()));
        if let Some(choice) = self.confirm {
            let (label, amount) = match choice {
                Choice::Previews => (tr::STORAGE_CLEAR_PREVIEWS, self.unused),
                Choice::Archive => (
                    tr::STORAGE_CLEAR_UPDATE,
                    self.archive.as_ref().map_or(0, |p| p.bytes),
                ),
            };
            return body
                .child(
                    div()
                        .flex_none()
                        .child(format!("{} · {}?", label.get(), bytes(amount))),
                )
                .child(
                    row()
                        .justify_end()
                        .child(
                            action("storage-cancel", tr::CANCEL.get()).on_click(cx.listener(
                                move |this, _, w, cx| {
                                    this.confirm = None;
                                    let back = match choice {
                                        Choice::Previews => "storage-clear-previews",
                                        Choice::Archive => "storage-clear-update",
                                    };
                                    this.controls.focus(back, w, cx);
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            action("storage-confirm", tr::DELETE.get())
                                .text_color(look.bad)
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.controls.focus("storage-close", w, cx);
                                    this.remove(cx);
                                })),
                        ),
                );
        }
        let clear = |id, label, choice| {
            action(id, label).on_click(cx.listener(move |this, _, w, cx| {
                this.confirm = Some(choice);
                this.controls.focus("storage-cancel", w, cx);
                cx.notify();
            }))
        };
        if self.unused > 0 {
            body = body.child(clear(
                "storage-clear-previews",
                tr::STORAGE_CLEAR_PREVIEWS.get(),
                Choice::Previews,
            ));
        }
        if self.archive.as_ref().is_some_and(|p| !p.queued) && self.model.read(cx).updates.ready() {
            body = body.child(clear(
                "storage-clear-update",
                tr::STORAGE_CLEAR_UPDATE.get(),
                Choice::Archive,
            ));
        }
        body.child(
            action("storage-import-thread", tr::IMPORT_THREAD.get()).on_click(cx.listener(
                |this, _, w, cx| {
                    over::close(&this.model, w, cx);
                    this.model.update(cx, |m, cx| m.import_thread(w, cx));
                },
            )),
        )
        .child(
            action("storage-reload", tr::STORAGE_REFRESH.get()).on_click(cx.listener(
                |this, _, w, cx| {
                    this.controls.focus("storage-close", w, cx);
                    this.load(None, false, cx);
                },
            )),
        )
    }
}
