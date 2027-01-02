//! Manual order is opt-in. Keyboard commands and dragging both reach
//! the same checked operation, without opening the thread being moved.
use super::*;
use crate::list::sections::{Arrange, Sections};
use crate::shape::{Group, List};
use gpui::{App, EntityId};

fn pick(label: &str, edit: Arrange) -> menu::Line {
    menu::Line::pick(label, false, Do::Arrange(Box::new(edit)))
}

pub(super) fn for_thread(model: &Model, row: &Row) -> Option<menu::Line> {
    (offered(model) && Sections::top(row))
        .then(|| pick(tr::ARRANGE_THREAD.get(), Arrange::Pick(row.chat.clone())).with("layers"))
}

fn offered(model: &Model) -> bool {
    !model.desk.inbox
        && !model.desk.list_hidden()
        && model.desk.kept.list.shape.list != List::Projects
}

fn moves<T>(all: &[T], at: usize, edit: impl Fn(&T) -> Arrange) -> Vec<menu::Line> {
    let mut lines = vec![];
    if at > 0 {
        lines.push(pick(tr::MOVE_UP.get(), edit(&all[at - 1])).with("arrow-up"));
    }
    if at + 1 < all.len() {
        lines.push(pick(tr::MOVE_DOWN.get(), edit(&all[at + 1])).with("arrow-down"));
    }
    lines
}

fn choose(model: &Model, chat: &str, query: &str) -> menu::Lines {
    let Some(row) = model.desk.row(chat).filter(|r| Sections::top(r)) else {
        return menu::Lines::default();
    };
    let keep = &model.desk.kept.list;
    let sections = &keep.sections;
    let manual = keep.shape.group == Group::Manual;
    let positions = sections.positions();
    let part = positions.of(row).0;
    let mut all = vec![];
    if query.is_empty() {
        if manual {
            // Use this part of the list, respecting the visible project filter.
            let drawn = model.desk.list();
            let lines = if keep.shape.list == List::Split && !keep.shape.threads_first {
                drawn.lower.as_deref().unwrap_or_default()
            } else {
                &drawn.upper
            };
            let visible: Vec<_> = lines
                .iter()
                .filter_map(|line| {
                    let Line::Thread {
                        at,
                        child: false,
                        nested: false,
                        ..
                    } = line
                    else {
                        return None;
                    };
                    let r = model.desk.rows().get(*at)?;
                    (Sections::top(r) && positions.of(r).0 == part).then_some(r.chat.as_str())
                })
                .collect();
            if let Some(at) = visible.iter().position(|id| *id == chat) {
                all.extend(moves(&visible, at, |to| {
                    Arrange::Beside(chat.into(), (*to).into())
                }));
            }
        }
        let label = if manual {
            tr::PREVIOUS_GROUPING.get()
        } else {
            tr::MANUAL_ORDER.get()
        };
        all.push(pick(label, Arrange::Manual(!manual)).with("list"));
    }
    if row.pinned > 0 {
        return all.into();
    }
    if query.is_empty() && matches!(part, Part::Section(_)) {
        all.push(pick(
            tr::UNGROUPED.get(),
            Arrange::Place(chat.into(), Part::Threads),
        ));
    }
    let needle = query.to_lowercase();
    for g in &sections.groups {
        if g.name.to_lowercase().contains(&needle) {
            let to = Part::Section(g.id);
            all.push(menu::Line::pick(
                &g.name,
                part == to,
                Do::Arrange(Box::new(Arrange::Place(chat.into(), to))),
            ));
        }
    }
    if !query.is_empty() && sections.named(query).is_none() {
        all.insert(
            0,
            if Sections::valid(query) {
                pick(
                    tr::CREATE_SECTION.get(),
                    Arrange::Create(chat.into(), query.into()),
                )
                .tail(query)
                .with("folder-plus")
            } else {
                menu::Line::Say(tr::SECTION_LIMIT.get().into())
            },
        );
    }
    menu::Lines {
        all,
        find: Some(tr::SECTION_CHOICE),
        ..Default::default()
    }
}

fn heading(model: &Model, id: u64, query: &str) -> menu::Lines {
    let sections = &model.desk.kept.list.sections;
    let Some(at) = sections.groups.iter().position(|g| g.id == id) else {
        return menu::Lines::default();
    };
    let all = if query.is_empty() {
        let mut lines = moves(&sections.groups, at, |g| Arrange::Order(id, g.id));
        lines.push(pick(tr::UNGROUP.get(), Arrange::Dissolve(id)).with("layers"));
        lines
    } else if !Sections::valid(query) {
        vec![menu::Line::Say(tr::SECTION_LIMIT.get().into())]
    } else if sections.named(query).is_some() {
        vec![menu::Line::Say(tr::SECTION_EXISTS.get().into())]
    } else {
        vec![
            pick(tr::RENAME.get(), Arrange::Rename(id, query.into()))
                .tail(query)
                .with("pencil"),
        ]
    };
    menu::Lines {
        all,
        find: Some(tr::SECTION_NAME),
        ..Default::default()
    }
}

impl Model {
    pub(crate) fn arrange(&mut self, edit: Arrange, window: &mut Window, cx: &mut Context<Self>) {
        if !offered(self) {
            return;
        }
        if let Arrange::Pick(chat) = edit {
            let model = cx.entity();
            window.defer(cx, move |window, cx| {
                menu::open(
                    &model,
                    "row",
                    move |m, q| choose(m, &chat, q),
                    Some(window.mouse_position()),
                    window,
                    cx,
                );
            });
            return;
        }
        let mut keep = std::mem::take(&mut self.desk.kept.list);
        let change = match edit {
            Arrange::Manual(on) => Some(on),
            _ => keep.sections.apply(edit, self.desk.rows()).then_some(true),
        };
        if let Some(on) = change {
            if on && keep.shape.group != Group::Manual {
                keep.sections.previous = keep.shape.group;
                keep.shape.group = Group::Manual;
            } else if !on && keep.shape.group == Group::Manual {
                keep.shape.group = keep.sections.previous;
            }
        }
        self.desk.kept.list = keep;
        if change.is_some() {
            self.save(cx);
            cx.notify();
        }
    }
}

#[derive(Clone)]
enum Item {
    Row(String, bool),
    Group(u64),
}

#[derive(Clone)]
struct Drag {
    owner: EntityId,
    item: Item,
    label: String,
}

impl Render for Drag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        div()
            .rounded(px(7.))
            .px(px(11.))
            .py(px(6.))
            .shadow_md()
            .bg(look.over)
            .text_color(look.text)
            .text_size(px(13.))
            .max_w(px(280.))
            .truncate()
            .child(self.label.clone())
    }
}

fn ghost(drag: &Drag, _: gpui::Point<gpui::Pixels>, _: &mut Window, cx: &mut App) -> Entity<Drag> {
    cx.new(|_| drag.clone())
}

impl Side {
    pub(super) fn sortable(
        &self,
        card: Stateful<gpui::Div>,
        row: &Row,
        look: Look,
        cx: &Context<Self>,
    ) -> Stateful<gpui::Div> {
        let owner = self.model.entity_id();
        let target = row.chat.clone();
        let pinned = row.pinned > 0;
        let drag = Drag {
            owner,
            item: Item::Row(target.clone(), pinned),
            label: called(&row.title),
        };
        card.on_drag(drag, ghost)
            .drag_over::<Drag>(move |s, d, _, _| {
                if matches!(d.item,Item::Row(_,p) if p==pinned) {
                    s.bg(look.selected)
                } else {
                    s
                }
            })
            .on_drop(cx.listener(move |side, d: &Drag, window, cx| {
                let Item::Row(chat, pin) = &d.item else {
                    return;
                };
                if d.owner != owner || *pin != pinned {
                    return;
                }
                side.model.update(cx, |m, cx| {
                    let still = |id: &str| m.desk.row(id).is_some_and(|r| (r.pinned > 0) == pinned);
                    if m.desk.kept.list.shape.group == Group::Manual
                        && still(chat)
                        && still(&target)
                    {
                        m.arrange(Arrange::Beside(chat.clone(), target.clone()), window, cx);
                    }
                });
            }))
    }

    pub(super) fn section(
        &self,
        line: Stateful<gpui::Div>,
        part: Part,
        open: Option<bool>,
        look: Look,
        cx: &Context<Self>,
    ) -> AnyElement {
        let owner = self.model.entity_id();
        let line = line
            .drag_over::<Drag>(move |s, d, _, _| {
                if matches!(d.item, Item::Row(_, true)) {
                    s
                } else {
                    s.bg(look.selected)
                }
            })
            .on_drop(cx.listener(move |side, d: &Drag, window, cx| {
                if d.owner != owner {
                    return;
                }
                let edit = match (&d.item, part) {
                    (Item::Row(chat, false), _) => Arrange::Place(chat.clone(), part),
                    (Item::Group(id), Part::Section(to)) => Arrange::Order(*id, to),
                    _ => return,
                };
                side.model.update(cx, |m, cx| {
                    if m.desk.kept.list.shape.group == Group::Manual {
                        m.arrange(edit, window, cx)
                    }
                });
            }));
        let Part::Section(id) = part else {
            return line.into_any_element();
        };
        let Some(g) = self.model.read(cx).desk.kept.list.sections.group(id) else {
            return div().into_any_element();
        };
        let name = g.name.clone();
        let open = open == Some(true);
        let model = self.model.clone();
        let actions = move |window: &mut Window, cx: &mut App| {
            menu::open(
                &model,
                "row",
                move |m, q| heading(m, id, q),
                Some(window.mouse_position()),
                window,
                cx,
            );
        };
        let right = actions.clone();
        let more = button(
            gpui::ElementId::Name(format!("section-actions-{id}").into()),
            "more",
            tr::SECTION_ACTIONS.get(),
            look,
        )
        .size(px(21.))
        .debug_selector(move || format!("section-actions-{id}"))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, w, cx| {
            cx.stop_propagation();
            actions(w, cx)
        });
        line.role(gpui::Role::Button)
            .aria_label(name.clone())
            .aria_expanded(open)
            .cursor_pointer()
            .hover(|s| s.text_color(look.text))
            .child(chevron(open, look))
            .child(div().flex_1())
            .child(more)
            .on_drag(
                Drag {
                    owner,
                    item: Item::Group(id),
                    label: name,
                },
                ghost,
            )
            .on_click(cx.listener(move |side, _, w, cx| {
                side.model
                    .update(cx, |m, cx| m.arrange(Arrange::Fold(id, open), w, cx))
            }))
            .on_mouse_down(MouseButton::Right, move |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
                right(w, cx)
            })
            .into_any_element()
    }
}
