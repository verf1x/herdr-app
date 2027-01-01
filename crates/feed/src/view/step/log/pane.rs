//! Local state for one command or result. No second copy of the output.
use super::*;

#[derive(Default)]
pub(super) struct Pane {
    pub(super) expanded: bool,
    pub(super) scroll: gpui::ScrollHandle,
    list: Option<ListState>,
    top: Option<gpui::ListOffset>,
    seen: Option<(u32, usize, usize)>,
    search: Option<u64>,
    pub(super) found: Option<std::ops::Range<usize>>,
}

impl Pane {
    pub(super) fn show(
        &mut self,
        text: &str,
        version: u32,
        sought: Option<(u64, &Phrase)>,
    ) -> Option<ListState> {
        // A reloaded snapshot may reuse a row version and length. Include
        // the allocation only as a hint to refresh an active search.
        let stamp = (version, text.len(), text.as_ptr() as usize);
        let changed = self.seen.replace(stamp) != Some(stamp);
        let search = self.search != sought.map(|(id, _)| id);
        let mut jump = None;
        if search || (changed && sought.is_some()) {
            self.search = sought.map(|(id, _)| id);
            let found = sought.and_then(|(_, p)| p.find(text, 0));
            if search || (self.found.is_none() && found.is_some()) {
                jump = found.as_ref().map(|r| r.start);
                self.expanded |= jump.is_some();
            }
            self.found = found;
        }
        let count = blocks::count(text);
        if !self.expanded {
            if let Some(list) = self.list.take() {
                self.top = Some(list.logical_scroll_top());
            }
            return None;
        }
        let list = self.list.get_or_insert_with(|| {
            ListState::new(count, ListAlignment::Top, px(16.)).with_estimated_height(px(150.))
        });
        if let Some(top) = self.top.take() {
            list.scroll_to(top);
        }
        let old = list.item_count();
        if old != count {
            let at = old.min(count);
            list.splice(at..old, count - at);
        }
        if changed {
            // Only the last existing chunk can grow. GPUI lays out visible
            // chunks afresh, including an in-place replacement.
            let common = old.min(count);
            list.remeasure_items(common.saturating_sub(1)..common);
        }
        if let Some(byte) = jump {
            let item_ix = blocks::find(text, byte);
            let start = blocks::range(text, item_ix).start;
            let lines = text[start..byte].bytes().filter(|c| *c == b'\n').count();
            list.scroll_to(gpui::ListOffset {
                item_ix,
                offset_in_item: px(lines as f32 * (crate::look::code_size() + 6.)),
            });
        }
        Some(list.clone())
    }
}
