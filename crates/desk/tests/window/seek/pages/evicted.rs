//! Moving beyond the eight live feeds should cost one watch on return,
//! plus one page only when the old line no longer belongs to the tail.
use super::*;

fn nine(cx: &mut TestAppContext) -> Scene {
    let rows = ["a", "b", "c", "d", "e", "f", "g", "h", "i"]
        .into_iter()
        .enumerate()
        .map(|(i, k)| row(k, 100 - i as u64, Status::Idle))
        .collect();
    let mut scene = Scene::new(cx, None, rows);
    scene.press("row-a");
    scene.hear(vec![watch(0, 100)]);
    scene.frame(120);
    assert!(scene.sees("said-i198"));
    scene.asked();
    scene
}

fn leave(s: &mut Scene) {
    let first = s.model(|m| m.here().unwrap().feed.downgrade());
    for name in ["b", "c", "d", "e", "f", "g", "h", "i"] {
        s.go(Page::Chat(name.into()));
        s.tell(name, Head::default());
    }
    let lost = s
        .asked()
        .into_iter()
        .filter_map(|r| match r {
            Request::Unwatch { chat } => Some(chat),
            _ => None,
        })
        .collect::<Vec<_>>();
    // Unwatch follows visibility. The ninth feed must still evict the
    // first widget, independently of when its subscription ended.
    assert_eq!(lost, ["a", "b", "c", "d", "e", "f", "g", "h"]);
    assert!(first.upgrade().is_none());
}

fn back(s: &mut Scene, w: Word) {
    s.press("row-a");
    assert_eq!(
        s.asked()
            .iter()
            .filter(|r| matches!(r, Request::Watch { chat } if chat=="a"))
            .count(),
        1
    );
    s.hear(vec![w]);
    s.frame(100);
}

fn no_page(s: &mut Scene) {
    assert!(
        !s.asked()
            .iter()
            .any(|r| matches!(r, Request::History { .. } | Request::Older { .. }))
    );
}

#[gpui::test]
fn same_row_and_offset_without_keeping_the_widget_or_reading_again(cx: &mut TestAppContext) {
    let mut s = nine(cx);
    let initial = s.model(|m| m.here().unwrap().feed.entity_id());
    wheel(&mut s, 341.);
    let at = location(&s);
    assert!(at.1 > gpui::px(0.));
    leave(&mut s);
    back(&mut s, watch(5, 105));
    assert_ne!(s.model(|m| m.here().unwrap().feed.entity_id()), initial);
    assert_eq!(location(&s), at);
    no_page(&mut s);
    s.press("to-end");
    leave(&mut s);
    back(&mut s, watch(1000, 1100));
    no_page(&mut s);
    assert!(s.sees("said-i2198") && !s.sees("to-end"));
}

#[gpui::test]
fn the_old_row_survives_a_second_eviction_during_the_read(cx: &mut TestAppContext) {
    let mut s = nine(cx);
    wheel(&mut s, 383.);
    let at = location(&s);
    leave(&mut s);
    back(&mut s, watch(1000, 1100));
    let old = read(&mut s);
    let Cursor::Around(ref key) = old.cursor else {
        panic!()
    };
    assert_eq!(key.id, format!("i{}", at.0));
    assert_eq!(key.at, Some(1));
    leave(&mut s);
    back(&mut s, watch(1000, 1100));
    let next = read(&mut s);
    assert_ne!(old.ticket, next.ticket);
    assert_eq!(next.cursor, old.cursor);
    s.hear(vec![none(&old), response(&next, 0, 100)]);
    s.frame(100);
    assert_eq!(location(&s), at);
    assert_eq!(live(&s), (2000, 2200));
    no_page(&mut s);
    s.press("to-end");
    assert!(s.sees("said-i2198"));
}

#[gpui::test]
fn reading_somewhere_else_cancels_the_automatic_jump(cx: &mut TestAppContext) {
    let mut s = nine(cx);
    wheel(&mut s, 331.);
    leave(&mut s);
    back(&mut s, watch(1000, 1100));
    let old = read(&mut s);
    wheel(&mut s, 833.);
    let now = location(&s);
    assert!(now.0 > 2000);
    s.hear(vec![response(&old, 0, 100)]);
    s.frame(100);
    assert_eq!(location(&s), now);
    assert!(!s.sees("history-read"));
}

#[gpui::test]
fn an_id_reused_by_a_later_message_is_not_a_match(cx: &mut TestAppContext) {
    let mut s = nine(cx);
    wheel(&mut s, 384.);
    leave(&mut s);
    let mut snapshot = watch(0, 100);
    let Word::News(News::Chat { items, .. }) = &mut snapshot else {
        panic!()
    };
    for item in items {
        item.at += 1;
    }
    back(&mut s, snapshot);
    no_page(&mut s);
    assert!(s.sees("said-i198") && !s.sees("to-end"));
}

#[gpui::test]
fn deleting_a_chat_discards_its_saved_position(cx: &mut TestAppContext) {
    let mut s = nine(cx);
    wheel(&mut s, 401.);
    leave(&mut s);
    s.rows(vec![], &["a"]);
    s.rows(vec![row("a", 100, Status::Idle)], &[]);
    back(&mut s, watch(1000, 1100));
    no_page(&mut s);
    assert!(s.sees("said-i2198") && !s.sees("to-end"));
}

#[gpui::test]
fn retrying_a_silent_read_restores_the_original_row_and_offset(cx: &mut TestAppContext) {
    let mut s = nine(cx);
    wheel(&mut s, 337.);
    let at = location(&s);
    leave(&mut s);
    back(&mut s, watch(1000, 1100));
    let lost = read(&mut s);
    s.frame(11_000);
    no_page(&mut s);
    s.press("history-read");
    let retry = read(&mut s);
    assert_ne!(lost.ticket, retry.ticket);
    assert_eq!(lost.cursor, retry.cursor);
    s.hear(vec![none(&lost), response(&retry, 0, 100)]);
    s.frame(100);
    assert_eq!(location(&s), at);
    no_page(&mut s);
}

#[gpui::test]
fn the_next_watch_replaces_the_pending_ticket_not_the_anchor(cx: &mut TestAppContext) {
    let mut s = nine(cx);
    wheel(&mut s, 337.);
    let at = location(&s);
    leave(&mut s);
    back(&mut s, watch(1000, 1100));
    let lost = read(&mut s);
    s.hear(vec![Word::Here, watch(1000, 1100)]);
    let retry = read(&mut s);
    assert_ne!(lost.ticket, retry.ticket);
    assert_eq!(lost.cursor, retry.cursor);
    s.hear(vec![none(&lost), response(&retry, 0, 100)]);
    s.frame(100);
    assert_eq!(location(&s), at);
    no_page(&mut s);
}

#[gpui::test]
fn paging_by_keyboard_wins_over_the_pending_location(cx: &mut TestAppContext) {
    let mut s = nine(cx);
    wheel(&mut s, 312.);
    leave(&mut s);
    back(&mut s, watch(1000, 1100));
    let old = read(&mut s);
    let at = location(&s);
    s.keys("pageup");
    s.frame(80);
    let now = location(&s);
    assert_ne!(now, at);
    s.hear(vec![response(&old, 0, 100)]);
    s.frame(100);
    assert_eq!(location(&s), now);
    assert!(!s.sees("history-read"));
}

#[gpui::test]
fn another_session_cannot_inherit_the_first_sessions_mark(cx: &mut TestAppContext) {
    let mut s = nine(cx);
    wheel(&mut s, 401.);
    leave(&mut s);
    let mut new = row("a", 100, Status::Idle);
    new.session = Some("different".into());
    s.rows(vec![new], &[]);
    back(&mut s, watch(1000, 1100));
    no_page(&mut s);
    assert!(s.sees("said-i2198") && !s.sees("to-end"));
}

#[gpui::test]
fn sending_before_the_first_snapshot_also_returns_to_live_messages(cx: &mut TestAppContext) {
    let mut s = nine(cx);
    wheel(&mut s, 391.);
    leave(&mut s);
    s.press("row-a");
    s.write("Check the shop");
    s.keys("enter");
    assert!(
        s.asked()
            .iter()
            .any(|r| matches!(r, Request::Send { chat, .. } if chat=="a"))
    );
    s.hear(vec![watch(1000, 1100)]);
    s.frame(100);
    no_page(&mut s);
    assert!(s.sees("said-i2198") && !s.sees("to-end"));
}

#[gpui::test]
fn an_unavailable_anchor_resumes_following_and_does_not_retry_itself(cx: &mut TestAppContext) {
    let mut s = nine(cx);
    wheel(&mut s, 311.);
    leave(&mut s);
    back(&mut s, watch(1000, 1100));
    let old = read(&mut s);
    s.hear(vec![none(&old), watch(1000, 1101)]);
    s.frame(100);
    no_page(&mut s);
    assert!(s.sees("said-i2200") && !s.sees("to-end") && !s.sees("history-read"));
}
