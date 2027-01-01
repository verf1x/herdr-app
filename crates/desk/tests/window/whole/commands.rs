//! A side question is a real fork. Clearing the first conversation
//! cannot affect that fork, even when the next speaker changes.
use super::*;

#[gpui::test]
fn the_side_question_and_the_new_conversation_are_independent(cx: &mut TestAppContext) {
    let rig = Rig::new("window-slash", USUAL);
    let mut observer = rig.view();
    observer.begin(&rig, "claude");
    observer.send("u1", "shop", true);
    observer.answered_by("shop", "claude");
    let mut r = open(cx, &rig);
    r.done("claude", "shop");
    let source = r.current();
    r.post("/side why");
    r.done("claude", "why");
    let copy = r.current();
    assert_ne!(copy.chat, CHAT);
    assert_eq!(copy.title, talk::Title::Words("why".into()));
    assert_eq!(r.texts(), ["Done: shop", "Done: why"]);
    r.scene.press("row-c1");
    r.done("claude", "shop");
    assert_eq!(r.current().session, source.session);
    assert_eq!(r.texts(), ["Done: shop"]);
    r.scene.write("/cl");
    r.scene.press("hint-0");
    assert_eq!(r.scene.field(), "/clear ");
    r.scene.press("send");
    r.till("cleared", |m, last| {
        last.is_empty()
            && m.desk.open().is_some_and(|row| row.session.is_none())
            && m.here().is_some_and(|o| o.head.status == Status::Idle)
    });
    r.scene.frame(230);
    assert!(r.texts().is_empty());
    assert_eq!(r.current().chat, CHAT);
    r.choose("line-1");
    r.post("site");
    r.done("codex", "site");
    assert_eq!(r.texts(), ["Done: site"]);
    r.scene.go(Page::Chat(copy.chat));
    r.done("claude", "why");
    assert_eq!(r.texts(), ["Done: shop", "Done: why"]);
}
