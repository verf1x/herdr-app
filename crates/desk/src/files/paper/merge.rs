//! Git's three index stages are read-only references. A choice replaces just
//! the active marker block in the editor. Save and undo are unchanged.
mod markers;

use super::*;
use crate::{Engine, Happened};
use gpui::Focusable as _;
use markers::{Block, Take};
use talk::wire::{MergeSides, Request};

pub(super) struct Comparison {
    tag: u64,
    version: String,
    doc: String,
    waiting: Option<Subscription>,
    sides: Option<Rc<MergeSides>>,
    at: usize,
    parsed: u64,
    blocks: Option<Vec<Block>>,
    reference: Option<Reference>,
    pane: usize,
}

struct Reference {
    panes: [Option<Entity<EditorState>>; 3],
    dark: bool,
}

impl Reference {
    fn new(info: &MergeSides, look: Look, window: &mut Window, cx: &mut App) -> Self {
        let panes = [&info.ours, &info.base, &info.theirs].map(|text| {
            let text = text.as_deref()?;
            Some(cx.new(|cx| {
                let mut editor = EditorState::new(window, cx)
                    .folding(false)
                    .indent_guides(false)
                    .searchable(false);
                editor.set_line_number(true, window, cx);
                editor.set_editor_style(style(look));
                editor.set_value(text.to_owned(), window, cx);
                editor.set_readonly(true, cx);
                editor
            }))
        });
        Self {
            panes,
            dark: look.dark,
        }
    }

    fn columns(
        &mut self,
        pane: usize,
        narrow: bool,
        look: Look,
        cx: &mut Context<Paper>,
    ) -> gpui::Div {
        if self.dark != look.dark {
            for editor in self.panes.iter().flatten() {
                editor.update(cx, |editor, _| editor.set_editor_style(style(look)));
            }
            self.dark = look.dark;
        }
        let labels = [
            tr::MERGE_OURS.get(),
            tr::MERGE_BASE.get(),
            tr::MERGE_THEIRS.get(),
        ];
        let head =
            div()
                .flex()
                .gap(px(4.))
                .items_center()
                .children(labels.into_iter().enumerate().map(|(i, label)| {
                    let id = [
                        "merge-current-file",
                        "merge-base-file",
                        "merge-incoming-file",
                    ][i];
                    let column = div().flex_1().min_w_0();
                    if narrow {
                        column.child(action(id, label, pane == i, look).on_click(cx.listener(
                            move |paper, _, _, cx| {
                                if let Some(state) = paper.merge.as_mut() {
                                    state.pane = i;
                                    cx.notify();
                                }
                            },
                        )))
                    } else {
                        column.pl(px(5.)).child(label)
                    }
                }));
        let body = div().flex().gap(px(4.)).flex_1().min_h_0().children(
            self.panes
                .iter()
                .enumerate()
                .filter(|(i, _)| !narrow || *i == pane)
                .map(|(i, editor)| {
                    let col = div()
                        .debug_selector(move || format!("merge-stage-{i}"))
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .bg(look.back)
                        .overflow_hidden();
                    if let Some(editor) = editor {
                        col.font_family(mono())
                            .text_size(px(feed::look::code_size()))
                            .line_height(px(code_line()))
                            .child(Editor::new(editor))
                    } else {
                        col.p(px(8.))
                            .text_color(look.dim)
                            .child(tr::MERGE_MISSING.get())
                    }
                }),
        );
        div()
            .debug_selector(|| "merge-index".into())
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(4.))
            .h(px(154.))
            .child(head)
            .child(body)
    }
}

fn action(id: &'static str, text: &str, active: bool, look: Look) -> gpui::Stateful<gpui::Div> {
    act(id, text, active, look)
        .role(gpui::Role::Button)
        .aria_label(text.to_owned())
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
}

impl Paper {
    fn unmerged<'a>(&self, cx: &'a App) -> Option<&'a str> {
        if !self.doc.can_merge() {
            return None;
        }
        let model = self.model.read(cx);
        if model.desk.engine != Engine::Here || model.in_snapshot() {
            return None;
        }
        let checkout = model.checkout()?;
        if checkout.root != self.doc.root || checkout.error.is_some() {
            return None;
        }
        // The engine sends the work list in path order, before display sorting.
        let files = &checkout.changes.as_ref()?.work;
        let index = files
            .binary_search_by(|row| row.path.cmp(&self.doc.path))
            .ok()?;
        let file = &files[index];
        (file.how == talk::How::Conflict).then_some(&file.version)
    }

    fn still_unmerged(&self, cx: &App) -> bool {
        self.merge.as_ref().is_some_and(|state| {
            state.doc == self.doc.version && self.unmerged(cx) == Some(state.version.as_str())
        })
    }

    fn compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(version) = self.unmerged(cx).map(str::to_owned) else {
            return;
        };
        let tag = uuid::Uuid::new_v4().as_u64_pair().0;
        // Switching to the source of a conflicted page is local to this file.
        self.as_text = true;
        self.editor(window, cx);
        let waiting = cx.subscribe_in(&self.model, window, move |paper, _, event, window, cx| {
            let Happened::Merge(reply, sides) = event else {
                return;
            };
            if *reply != tag || !paper.still_unmerged(cx) {
                return;
            }
            let Some(state) = paper.merge.as_mut().filter(|s| s.tag == tag) else {
                return;
            };
            state.waiting = None;
            if let Some(sides) = sides
                .as_ref()
                .filter(|s| !s.stages.is_empty() && state.version.ends_with(&s.stages))
            {
                state.sides = Some(sides.clone());
                paper.parse_blocks(cx);
                paper.reveal_block(window, cx);
            }
            cx.notify();
        });
        self.merge = Some(Comparison {
            tag,
            version,
            doc: self.doc.version.clone(),
            waiting: Some(waiting),
            sides: None,
            at: 0,
            parsed: u64::MAX,
            blocks: None,
            reference: None,
            pane: 0,
        });
        self.model.read(cx).ask(Request::Merge {
            folder: self.doc.root.clone(),
            path: self.doc.path.clone(),
            tag,
        });
        cx.notify();
    }

    fn parse_blocks(&mut self, cx: &App) {
        let Some(state) = &self.merge else { return };
        if state.parsed == self.turn {
            return;
        }
        let Some(sides) = &state.sides else { return };
        let blocks = markers::find(&self.text(cx), sides.marker_size);
        let state = self.merge.as_mut().unwrap();
        state.parsed = self.turn;
        state.at = state
            .at
            .min(blocks.as_ref().map_or(0, |all| all.len().saturating_sub(1)));
        state.blocks = blocks;
    }

    fn reveal_block(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = &self.merge else { return };
        let Some(block) = state.blocks.as_ref().and_then(|b| b.get(state.at)) else {
            return;
        };
        let start = block.range.start;
        let line = block.line;
        self.editor(window, cx).update(cx, |editor, cx| {
            let line_height = editor.line_height().unwrap_or(px(code_line()));
            editor.set_selected_range(start..start, cx);
            editor.set_scroll_offset(
                point(px(0.), -(line_height * line.saturating_sub(1) as f32)),
                cx,
            );
        });
    }

    // A click or keyboard navigation into another conflict changes which
    // block "Keep" affects. Scrolling or reading the reference panes does not.
    fn follow_caret(&mut self, cx: &App) {
        let Some(state) = self.merge.as_mut() else {
            return;
        };
        let Some(blocks) = state.blocks.as_ref() else {
            return;
        };
        let Some((editor, ..)) = &self.editor else {
            return;
        };
        let range = editor.read(cx).selected_range();
        let index = blocks.partition_point(|b| b.range.end <= range.start);
        if blocks
            .get(index)
            .is_some_and(|b| b.range.contains(&range.start) && range.end <= b.range.end)
        {
            state.at = index;
        }
    }

    fn take_side(
        &mut self,
        (tag, turn, at): (u64, u64, usize),
        which: Take,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if turn != self.turn || !self.still_unmerged(cx) {
            return;
        }
        let Some(state) = &self.merge else { return };
        if tag != state.tag || at != state.at || state.parsed != turn {
            return;
        }
        let Some(block) = state.blocks.as_ref().and_then(|b| b.get(at)) else {
            return;
        };
        let text = self.text(cx);
        let Some(next) = block.replacement(&text, which) else {
            return;
        };
        let range = block.range.clone();
        let start = range.start;
        self.bubble = None;
        self.editor(window, cx).update(cx, |editor, cx| {
            editor.set_selected_range(range, cx);
            editor.replace(next, window, cx);
            editor.set_selected_range(start..start, cx);
            editor.focus_handle(cx).focus(window, cx);
        });
        // Wait for InputEvent::Change so this remains one ordinary, undoable edit.
        cx.defer_in(window, move |paper, window, cx| {
            if paper.still_unmerged(cx) && paper.merge.as_ref().is_some_and(|s| s.tag == tag) {
                paper.parse_blocks(cx);
                paper.reveal_block(window, cx);
                cx.notify();
            }
        });
    }

    fn question_target(&self, cx: &App) -> Option<crate::model::DraftTarget> {
        let model = self.model.read(cx);
        if self.doc.dirty
            || model.desk.next_agent().is_some()
            || model.home().as_ref() != Some(&self.doc.root)
        {
            return None;
        }
        model.draft_target()
    }

    pub(super) fn merge_bar(
        &mut self,
        width: f32,
        look: Look,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        if !self.still_unmerged(cx) {
            self.merge = None;
        }
        self.unmerged(cx)?;
        self.parse_blocks(cx);
        self.follow_caret(cx);
        let target = self.question_target(cx);
        let Some(state) = &mut self.merge else {
            let start = action("merge-open", tr::MERGE_OPEN.get(), true, look)
                .on_click(cx.listener(|paper, _, window, cx| paper.compare(window, cx)));
            return Some(Self::bar(
                tr::CONFLICT.get().into(),
                look,
                vec![start.into_any_element()],
            ));
        };
        let close = action("merge-close", tr::CLOSE.get(), false, look).on_click(cx.listener(
            |paper, _, _, cx| {
                paper.merge = None;
                cx.notify();
            },
        ));
        if state.waiting.is_some() {
            return Some(Self::bar(
                tr::LOADING.get().into(),
                look,
                vec![close.into_any_element()],
            ));
        }
        if state.sides.is_none() {
            let retry = action("merge-retry", tr::TRY_AGAIN.get(), false, look)
                .on_click(cx.listener(|paper, _, window, cx| paper.compare(window, cx)));
            return Some(Self::bar(
                tr::MERGE_FAILED.get().into(),
                look,
                vec![retry.into_any_element(), close.into_any_element()],
            ));
        }
        let turn = self.turn;
        let tag = state.tag;
        let at = state.at;
        let mut menu = div().flex().flex_wrap().gap(px(4.)).items_center();
        let mut choices = None;
        if let Some(blocks) = state.blocks.as_ref().filter(|b| !b.is_empty()) {
            let count = blocks.len();
            menu = menu.child(format!("{} {}/{}", tr::CONFLICT.get(), at + 1, count));
            if let Some(target) = target {
                let draft = action("merge-ask", tr::MERGE_ASK.get(), false, look);
                menu = menu.child(draft.on_click(cx.listener(move |paper, _, _, cx| {
                    if paper.turn != turn
                        || !paper.still_unmerged(cx)
                        || paper.merge.as_ref().is_none_or(|s| s.tag != tag)
                        || paper.question_target(cx).as_ref() != Some(&target)
                    {
                        return;
                    }
                    let name = serde_json::to_string(&paper.doc.path).unwrap();
                    let prompt = tr::MERGE_QUESTION.with(&name);
                    paper.model.update(cx, |_, cx| {
                        cx.emit(Happened::ReviewDraft(target.clone(), prompt));
                    });
                })));
            }
            if count > 1 {
                for (id, label, step, delta) in [
                    ("merge-prev", tr::PREVIOUS.get(), "chevron-up", count - 1),
                    ("merge-next", tr::NEXT.get(), "chevron-down", 1),
                ] {
                    menu = menu.child(
                        button(id.into(), step, label, look)
                            .debug_selector(|| id.into())
                            .role(gpui::Role::Button)
                            .aria_label(label)
                            .on_click(cx.listener(move |paper, _, window, cx| {
                                if let Some(s) = &mut paper.merge
                                    && s.tag == tag
                                    && paper.turn == turn
                                {
                                    s.at = (at + delta) % count;
                                    paper.reveal_block(window, cx);
                                    cx.notify();
                                }
                            })),
                    );
                }
            }
            let mut keep = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.))
                .child(tr::MERGE_USE.get());
            for (id, label, which) in [
                ("merge-ours", tr::MERGE_OURS.get(), Take::Ours),
                ("merge-base", tr::MERGE_BASE.get(), Take::Base),
                ("merge-theirs", tr::MERGE_THEIRS.get(), Take::Theirs),
                ("merge-both", tr::MERGE_BOTH.get(), Take::Both),
            ] {
                if which == Take::Base && blocks[at].base.is_none() {
                    continue;
                }
                keep = keep.child(action(id, label, false, look).on_click(cx.listener(
                    move |paper, _, window, cx| paper.take_side((tag, turn, at), which, window, cx),
                )));
            }
            choices = Some(keep);
        } else {
            let hint = if state.blocks.is_none() {
                tr::MERGE_BROKEN
            } else if self.doc.dirty {
                tr::MERGE_UNSAVED
            } else {
                tr::MERGE_NO_MARKERS
            };
            menu = menu.child(
                div()
                    .debug_selector(|| "merge-summary".into())
                    .child(hint.get()),
            );
        }
        let label = if state.reference.is_some() {
            tr::MERGE_HIDE
        } else {
            tr::MERGE_COMPARE
        };
        let compare = action("merge-compare", label.get(), false, look).on_click(cx.listener(
            move |paper, _, window, cx| {
                if let Some(state) = paper.merge.as_mut().filter(|s| s.tag == tag) {
                    if state.reference.take().is_none()
                        && let Some(sides) = &state.sides
                    {
                        state.reference = Some(Reference::new(sides, Look::of(cx), window, cx));
                    }
                    cx.notify();
                }
            },
        ));
        let versions = state
            .reference
            .as_mut()
            .map(|show| show.columns(state.pane, width < 620., look, cx));
        Some(
            div()
                .flex()
                .flex_none()
                .flex_col()
                .rounded(px(9.))
                .mx(px(8.))
                .mb(px(6.))
                .bg(look.raised)
                .p(px(7.))
                .gap(px(5.))
                .text_size(px(SMALL))
                .child(menu.child(compare).child(close))
                .children(choices)
                .children(versions),
        )
    }
}
