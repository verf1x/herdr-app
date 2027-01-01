//! When requested, stop at the beginning of a newly finished answer.
//! An existing position (including a manual one or a search) always wins.
use super::*;

#[derive(Default)]
pub(super) struct Reading {
    pub(super) enabled: bool,
    pub(super) settling: bool,
    /// The last item and the idle head can arrive in separate frames.
    completed: bool,
}

impl Feed {
    /// This choice applies to future replies. Toggling it never moves the list.
    pub fn hold_long_answers(&mut self, enabled: bool) {
        self.answers.enabled = enabled;
        if !enabled {
            self.answers.completed = false;
        }
    }

    pub(super) fn finished_here(&mut self, update: &Update, following: bool) -> bool {
        if !following || self.page.is_some() || self.history.live.is_some() || update.cut.is_some()
        {
            self.answers.completed = false;
            return false;
        }
        for (place, next) in &update.items {
            if !self.rows.is_last(*place) {
                continue;
            }
            if matches!(next.body, Body::User(_)) {
                self.answers.completed = false
            }
            if next.over && self.rows.item(*place).is_none_or(|old| !old.over) {
                self.answers.completed = true;
            }
        }
        if update.head.as_ref().unwrap_or(&self.head).status != Status::Idle {
            return false;
        }
        std::mem::take(&mut self.answers.completed)
            || (self.head.status != Status::Idle
                && self
                    .rows
                    .item(self.rows.end().saturating_sub(1))
                    .is_some_and(|last| !last.over && matches!(last.body, Body::Text { .. })))
    }

    pub(super) fn begin_answer(&mut self, cx: &mut Context<Self>) {
        let Some(item_ix) = self.rows.answer_row() else {
            return;
        };
        self.arrival = Default::default();
        self.answers.settling = true;
        // Scroll before layout. Tail mode automatically re-engages when a
        // short answer fits. Wait for Markdown before judging its height.
        let weak = cx.weak_entity();
        self.list.set_item_measurement_readiness(move |_, cx| {
            weak.upgrade()
                .is_none_or(|feed| feed.read(cx).prose.borrow().parsing(cx).is_none())
        });
        self.list.scroll_to(gpui::ListOffset {
            item_ix,
            offset_in_item: px(0.),
        });
    }

    pub(super) fn measured_answer(&mut self, cx: &App) {
        if self.answers.settling && self.prose.get_mut().parsing(cx).is_none() {
            self.answers.settling = false;
            self.prose.get_mut().measuring = false;
            self.list.set_item_measurement_readiness(|_, _| true);
        }
    }
}
