//! A local picker. No search terms or attachment paths go to the engine.
use super::*;
use crate::composer::{Composer, chips::Choice};
use crate::model::DraftTarget;
use gpui::WeakEntity;

pub(super) struct References {
    to: DraftTarget,
    composer: WeakEntity<Composer>,
    entries: Vec<Choice>,
}

pub(crate) fn open(
    model: &Entity<Model>,
    composer: WeakEntity<Composer>,
    entries: Vec<Choice>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(to) = model.read(cx).draft_target() else {
        return;
    };
    let refs = References {
        to,
        composer,
        entries,
    };
    let of = model.clone();
    over::open(
        model,
        "references",
        Place::Top(TOP),
        window,
        cx,
        move |window, cx| Find::new(of, Source::References(Box::new(refs)), window, cx),
    );
}

impl References {
    pub(super) fn rows(&self, sought: &Sought) -> Vec<Found> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, row)| sought.in_any(&[&row.title, &row.about]))
            .take(THREADS)
            .map(|(index, _)| Found::Reference(index))
            .collect()
    }

    pub(super) fn line(
        &self,
        n: usize,
        look: Look,
    ) -> (gpui::AnyElement, String, String, Option<Mark>) {
        let row = &self.entries[n];
        let glyph = icon(row.icon, 14., look.dim).into_any_element();
        (glyph, row.title.clone(), row.about.clone(), None)
    }
}

impl Find {
    pub(super) fn reference(&self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Source::References(state) = &self.source else {
            return;
        };
        over::close(&self.model, window, cx);
        if self.model.read(cx).draft_target().as_ref() == Some(&state.to)
            && let Some(entry) = state.entries.get(n)
        {
            let _ = state.composer.update(cx, |composer, cx| {
                composer.insert_reference(entry, window, cx);
            });
        }
    }
}
