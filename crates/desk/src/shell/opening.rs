//! Keep the last conversation on screen while the next short tail
//! fills. A late read or timeout belongs only to its own opening.
use super::*;
use feed::FillingFor;

pub(super) struct Filling {
    feed: WeakEntity<Feed>,
    until: Instant,
    read: Option<Waiting>,
}

struct Waiting {
    for_what: FillingFor,
    _parse: Option<gpui::Subscription>,
    _timer: Task<()>,
}

impl Shell {
    pub(super) fn previous(&self) -> AnyElement {
        let last = self.last.as_ref().and_then(WeakEntity::upgrade);
        match last {
            Some(last) if !matches!(self.waits, Wait::Long) => div()
                .debug_selector(|| "last".into())
                .size_full()
                .child(gpui::AnyView::from(last).cached(StyleRefinement::default().size_full()))
                // A gesture now belongs to neither conversation.
                .child(div().absolute().size_full().occlude())
                .into_any_element(),
            _ => div().into_any_element(),
        }
    }

    pub(super) fn opening(
        &mut self,
        feed: &Entity<Feed>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.last.as_ref().is_some_and(|last| last == feed) || !feed.read(cx).may_fill_on_open()
        {
            self.last = Some(feed.downgrade());
            self.filling = None;
            return None;
        }
        let now = cx.background_executor().now();
        if self.filling.as_ref().is_none_or(|f| f.feed != *feed) {
            self.filling = Some(Filling {
                feed: feed.downgrade(),
                until: now + PATIENCE,
                read: None,
            });
        }
        let fill = self.filling.as_ref()?;
        // Never start another read outside the budget. The last one
        // requested gets a full interval to reach the window.
        let until = fill.until;
        let old = fill.read.as_ref().map(|r| r.for_what.clone());
        let feed = feed.clone();
        let shell = cx.weak_entity();
        Some(
            div()
                .size_full()
                .child(self.previous())
                .child(
                    canvas(
                        move |bounds, window, cx| {
                            let can_read = cx.background_executor().now() < until;
                            let ticket = feed.update(cx, |feed, cx| {
                                feed.prepare_end(bounds.size, can_read, window, cx)
                            });
                            if ticket.is_some() && ticket == old {
                                return;
                            }
                            cx.defer(move |cx| {
                                let _ = shell.update(cx, |shell, cx| {
                                    if let Some(ticket) = ticket {
                                        shell.wait_for(&feed, until, ticket, cx);
                                    } else {
                                        shell.reveal(&feed, until, cx);
                                    }
                                });
                            });
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
                .into_any_element(),
        )
    }

    fn wait_for(
        &mut self,
        feed: &Entity<Feed>,
        until: Instant,
        ticket: FillingFor,
        cx: &mut Context<Self>,
    ) {
        let Some(fill) = &mut self.filling else {
            return;
        };
        if fill.feed != *feed || fill.until != until {
            return;
        }
        let feed = feed.clone();
        let parse = if let FillingFor::Layout(state) = &ticket {
            if !state.read(cx).awaiting_document() {
                cx.notify();
                return;
            }
            Some(cx.observe(state, |_, state, cx| {
                if !state.read(cx).awaiting_document() {
                    cx.notify();
                }
            }))
        } else {
            None
        };
        fill.read = Some(Waiting {
            for_what: ticket,
            _parse: parse,
            _timer: cx.spawn(async move |shell, cx| {
                cx.background_executor().timer(PATIENCE).await;
                let _ = shell.update(cx, |s, cx| s.reveal(&feed, until, cx));
            }),
        });
    }

    fn reveal(&mut self, feed: &Entity<Feed>, until: Instant, cx: &mut Context<Self>) {
        if self
            .filling
            .as_ref()
            .is_some_and(|f| f.feed == *feed && f.until == until)
        {
            self.filling = None;
            self.last = Some(feed.downgrade());
            cx.notify();
        }
    }
}
