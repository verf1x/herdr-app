//! Window-local order, adapted from Kit thread-tabs.js at 123d489.
//! Leaving a tab never ends a thread or alters the sidebar.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub(crate) struct Tabs {
    groups: std::collections::BTreeMap<String, Group>,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
struct Group {
    ids: Vec<String>,
}

impl crate::desk::Desk {
    pub(crate) fn record_tab(&mut self) {
        let Some(row) = self.open() else { return };
        let root = checkout(row).to_owned();
        let id = row.chat.clone();
        self.kept.thread_tabs.visit(&root, &id, |_| true);
    }

    pub(crate) fn prune_tabs(&mut self) {
        let mut tabs = std::mem::take(&mut self.kept.thread_tabs);
        let mut moved = Vec::new();
        tabs.groups.retain(|root, group| {
            group.ids.retain(|id| {
                let Some(row) = self.row(id) else {
                    return false;
                };
                let destination = checkout(row);
                if destination == root {
                    return true;
                }
                moved.push((destination.to_owned(), id.clone()));
                false
            });
            !group.ids.is_empty()
        });
        for (root, id) in moved {
            tabs.visit(&root, &id, |_| true);
        }
        self.kept.thread_tabs = tabs;
        self.record_tab();
    }
}

impl Tabs {
    pub(crate) fn empty(&self) -> bool {
        self.groups.is_empty()
    }

    fn visit(&mut self, root: &str, chat: &str, present: impl Fn(&str) -> bool) -> &mut Group {
        let group = self.groups.entry(root.to_owned()).or_default();
        group.ids.retain(|id| present(id));
        if !group.ids.iter().any(|id| id == chat) {
            group.ids.push(chat.to_owned());
        }
        group
    }
}

impl Group {
    fn close(&mut self, chat: &str) -> Option<String> {
        let at = self.ids.iter().position(|id| id == chat)?;
        self.ids.remove(at);
        self.ids.get(at).or_else(|| self.ids.last()).cloned()
    }
    fn reorder(&mut self, chat: &str, over: &str) {
        let Some(from) = self.ids.iter().position(|id| id == chat) else {
            return;
        };
        let Some(to) = self.ids.iter().position(|id| id == over) else {
            return;
        };
        let id = self.ids.remove(from);
        self.ids.insert(to, id);
    }
}
use super::*;
use talk::wire::Row;

pub(crate) fn checkout(row: &Row) -> &str {
    if row.checkout.is_empty() {
        &row.folder
    } else {
        &row.checkout
    }
}

#[derive(Clone)]
struct Drag {
    owner: gpui::EntityId,
    chat: String,
    title: String,
}

impl Render for Drag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        div()
            .rounded(px(6.))
            .bg(look.over)
            .text_color(look.text)
            .px(px(9.))
            .py(px(4.))
            .max_w(px(220.))
            .truncate()
            .child(self.title.clone())
    }
}

const STRIP_HEIGHT: f32 = 32.;

pub(crate) fn compact_chat(model: &Model, window: &Window, look: Look) -> bool {
    // At 180px the tabs return. Keep them accessible until the full
    // top gap, single-line field and project footer fit alongside them.
    let full = side::BAR + STRIP_HEIGHT + 10. + 85. + 44.;
    let height = f32::from(window.viewport_size().height);
    !look.stillglass
        && (180.0..full).contains(&height)
        && !model.windows.single()
        && model.desk.open().is_some_and(|row| {
            model
                .desk
                .kept
                .thread_tabs
                .groups
                .contains_key(checkout(row))
        })
}

impl Shell {
    pub(super) fn thread_strip(&mut self, look: Look, cx: &Context<Self>) -> Option<AnyElement> {
        let model = self.model.read(cx);
        if model.windows.single() {
            return None;
        }
        let current = model.desk.open()?;
        let root = checkout(current);
        let group = model.desk.kept.thread_tabs.groups.get(root)?;
        let owner = cx.entity_id();
        let mut strip = div()
            .id("thread-tabs")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(if look.stillglass { 3. } else { 4. }))
            .px(px(8.))
            .h(px(STRIP_HEIGHT))
            .w_full()
            .overflow_x_scroll()
            .text_size(px(SMALL))
            .when(!look.stillglass, |d| {
                d.border_b_1().border_color(look.border)
            });
        for (index, id) in group.ids.iter().enumerate() {
            let Some(row) = model.desk.row(id) else {
                continue;
            };
            let title = called(&row.title);
            let active = id == &current.chat;
            let drag = Drag {
                owner,
                chat: id.clone(),
                title: title.clone(),
            };
            let select = id.clone();
            let close = id.clone();
            let over = id.clone();
            let tab = div()
                .id(("thread-tab", index))
                .debug_selector(|| format!("thread-tab-{index}"))
                .flex()
                .items_center()
                .flex_none()
                .px(px(7.))
                .when(look.stillglass, |d| {
                    d.gap(px(4.)).h(px(28.)).max_w(px(175.)).rounded(px(14.))
                })
                .when(!look.stillglass, |d| {
                    d.gap(px(6.)).h(px(25.)).max_w(px(210.)).rounded(px(6.))
                })
                .cursor_pointer()
                .aria_label(title.clone())
                .aria_selected(active)
                .text_color(if active { look.text } else { look.dim })
                .when(active && !look.stillglass, |d| d.bg(look.selected))
                .when(active && look.stillglass, |d| {
                    d.bg(gpui::rgb(0x2d2d32)).text_color(gpui::rgb(0xf5f5f7))
                })
                .when(!active, |d| d.hover(|s| s.bg(look.hover)))
                .child(div().min_w_0().truncate().child(title))
                .child(
                    div()
                        .id(("close-thread-tab", index))
                        .debug_selector(|| format!("close-thread-tab-{index}"))
                        .aria_label(tr::CLOSE.get())
                        .flex_none()
                        .rounded(px(4.))
                        .p(px(2.))
                        .hover(|s| s.bg(look.hover))
                        .child(icon("x", 12., look.dim))
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            cx.stop_propagation();
                            shell.close_tab(&close, cx);
                        })),
                )
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.model.update(cx, |model, cx| {
                        if model.desk.row(&select).is_some() {
                            model.visit_thread(&select, cx);
                        }
                    });
                }))
                .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
                .drag_over::<Drag>(move |s, _, _, _| s.bg(look.selected))
                .on_drop(cx.listener(move |shell, d: &Drag, _, cx| {
                    if d.owner == owner {
                        shell.model.update(cx, |m, cx| {
                            if let Some(group) = current_tabs(m) {
                                group.reorder(&d.chat, &over);
                                m.save(cx);
                                cx.notify();
                            }
                        });
                    }
                }));
            strip = strip.child(tab);
        }
        Some(strip.into_any_element())
    }

    fn close_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| {
            let Some(group) = current_tabs(model) else {
                return;
            };
            let next = group.close(id);
            model.save(cx);
            if model.desk.page.chat() == Some(id) {
                if let Some(chat) = next.filter(|chat| model.desk.row(chat).is_some()) {
                    model.visit_thread(&chat, cx);
                } else {
                    model.go(Page::New, cx);
                }
            }
        });
        cx.notify();
    }
}

fn current_tabs(model: &mut Model) -> Option<&mut Group> {
    let root = checkout(model.desk.open()?).to_owned();
    model.desk.kept.thread_tabs.groups.get_mut(&root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visits_and_reordering_stay_in_one_checkout_and_window() {
        let mut tabs = Tabs::default();
        for chat in ["a", "b", "c", "a"] {
            tabs.visit("main", chat, |_| true);
        }
        tabs.visit("branch", "d", |_| true);
        let main = tabs.groups.get_mut("main").unwrap();
        main.reorder("c", "a");
        assert_eq!(main.ids, ["c", "a", "b"]);
        assert_eq!(main.close("a").as_deref(), Some("b"));
        assert_eq!(main.close("b").as_deref(), Some("c"));
        assert_eq!(main.close("c"), None);
        assert!(main.ids.is_empty());
        assert_eq!(tabs.groups["branch"].ids, ["d"]);
        let mut other = Tabs::default();
        other.visit("main", "a", |_| true);
        assert!(tabs.groups["main"].ids.is_empty());
    }

    #[test]
    fn reopening_appends_and_gone_threads_disappear() {
        let mut tabs = Tabs::default();
        tabs.visit("main", "a", |_| true);
        tabs.visit("main", "b", |_| true).close("a");
        assert_eq!(tabs.visit("main", "b", |_| true).ids, ["b"]);
        assert_eq!(tabs.visit("main", "a", |_| true).ids, ["b", "a"]);
        assert_eq!(tabs.visit("main", "a", |id| id != "b").ids, ["a"]);
    }
}
