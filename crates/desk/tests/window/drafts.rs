//! Draft swaps and submission controls work through the actual message field.
use super::*;

fn attach(scene: &mut Scene) {
    scene.press("attach");
    scene
        .cx
        .simulate_path_prompt_response(|_| Some(vec!["/w/shop/cart.rs".into()]));
    scene.cx.run_until_parked();
    scene.keys("cmd-l");
}

fn modified(scene: &mut Scene) {
    scene.press("preferences");
    scene.press("send-modified");
    scene.keys("escape");
    assert!(scene.desk(|d| d.kept.send_with_modifier));
    assert!(scene.sees("field: lit"));
}

#[gpui::test]
fn the_parked_draft_returns_with_files_chips_and_cursor_after_a_restart(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("window.json");
    let rows = vec![row("a", 1, Status::Idle), row("b", 2, Status::Idle)];
    let mut scene = Scene::new(cx, Some(path.clone()), rows.clone());
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    attach(&mut scene);
    scene.write("look");
    scene.press("insert-reference");
    scene.press("found-0");
    scene.write("здесь");
    scene.keys("shift-left shift-left shift-left shift-left shift-left");
    scene.press("park-draft");
    assert!(scene.field().is_empty() && !scene.sees("file: cart.rs"));
    scene.go(Page::Chat("b".into()));
    scene.tell("b", Head::default());
    assert!(!scene.sees("park-draft"));
    scene.write("another");
    scene.go(Page::Chat("a".into()));
    scene.write("second");
    modified(&mut scene);
    scene.pass(600);
    assert!(scene.sent().is_empty());
    drop(scene);

    let mut again = Scene::new(cx, Some(path), rows);
    again.go(Page::Chat("a".into()));
    again.tell("a", Head::default());
    assert!(again.desk(|d| d.kept.send_with_modifier));
    assert_eq!(again.field(), "second");
    again.press("park-draft");
    assert!(again.sees("file: cart.rs") && again.sees("inline: cart.rs"));
    assert_eq!(again.field(), "look @/w/shop/cart.rs здесь");
    again.write("there");
    assert_eq!(again.field(), "look @/w/shop/cart.rs there");
    again.press("park-draft");
    assert_eq!(again.field(), "second");
    assert!(!again.sees("file: cart.rs"));
    again.go(Page::Chat("b".into()));
    again.tell("b", Head::default());
    assert_eq!(again.field(), "another");
    assert!(again.sent().is_empty());
}

#[gpui::test]
fn the_palette_never_restores_a_parked_attachment_for_the_other_agent(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    attach(&mut scene);
    scene.keys("cmd-shift-p");
    scene.write("put draft aside");
    scene.keys("enter");
    assert!(scene.desk(|d| d.draft().is_empty()));
    scene.press("agent");
    scene.press("line-1");
    assert!(scene.desk(|d| d.next_agent().is_some()));
    assert!(!scene.sees("park-draft"));
    scene.press("agent");
    scene.press("line-0");
    assert!(scene.desk(|d| d.next_agent().is_none()));
    scene.keys("cmd-shift-p");
    scene.write("restore saved draft");
    scene.press("found-0");
    assert!(scene.sees("file: cart.rs"));
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn modified_send_is_shown_by_the_sheet_and_enter_keeps_typing(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.adapter(true);
    scene.write("one");
    modified(&mut scene);
    scene.keys("enter");
    assert_eq!(scene.field(), "one\n");
    scene.write("two");
    scene.keys("shift-enter");
    scene.write("three");
    assert_eq!(scene.field(), "one\ntwo\nthree");
    assert!(scene.sent().is_empty());
    let key = if cfg!(target_os = "macos") {
        "⌘↵"
    } else {
        "Ctrl+↵"
    };
    assert_eq!(scene.control("Send")["aria"]["keyboard_shortcut"], key);
    scene.keys(if cfg!(target_os = "macos") {
        "cmd-/"
    } else {
        "ctrl-?"
    });
    assert_eq!(scene.control("New line")["aria"]["keyboard_shortcut"], "↵");
    scene.keys("escape cmd-l cmd-enter");
    assert_eq!(scene.sent(), [("one\ntwo\nthree".into(), false)]);
}

#[gpui::test]
fn modified_send_keeps_steering_a_separate_explicit_action(cx: &mut TestAppContext) {
    for (keys, now) in [("cmd-enter", false), ("cmd-shift-enter", true)] {
        let mut scene = Scene::with(
            cx,
            Head {
                status: Status::Working,
                ..Default::default()
            },
        );
        modified(&mut scene);
        scene.write("next");
        scene.keys(keys);
        assert_eq!(scene.sent(), [("next".into(), now)]);
    }
}

#[gpui::test]
fn plain_enter_still_chooses_a_file_under_the_modified_send_preference(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    modified(&mut scene);
    scene.write("@ca");
    scene.hear(vec![Word::News(News::Found {
        folder: "/w/shop".into(),
        words: "ca".into(),
        files: vec!["cart.rs".into()],
    })]);
    scene.keys("enter");
    assert_eq!(scene.field(), "@cart.rs ");
    assert!(scene.sent().is_empty());
    scene.press("preferences");
    scene.press("send-enter");
    scene.keys("escape");
    assert!(!scene.desk(|d| d.kept.send_with_modifier));
    assert!(scene.sees("field: lit"));
    scene.keys("enter");
    assert_eq!(scene.sent(), [("@cart.rs".into(), false)]);
}

#[gpui::test]
fn a_reused_pinned_name_and_time_never_give_another_project_the_old_field(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let mut empty = row("a", 1, Status::Idle);
    empty.turn = 0;
    empty.temporary = true;
    empty.pinned = 2;
    scene.rows(vec![empty], &[]);
    attach(&mut scene);
    scene.write("One red apple");
    scene.rows(vec![], &["a"]);
    let mut other = row("a", 1, Status::Idle);
    other.project = "/w/site".into();
    other.folder = "/w/site".into();
    other.agent = "codex".into();
    other.session = Some("session-two".into());
    scene.rows(vec![other], &[]);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    assert_eq!(scene.field(), "");
    assert!(!scene.sees("file: cart.rs") && !scene.sees("park-draft"));
    scene.go(Page::New);
    assert!(!scene.sees("park-draft"));
    scene.go(Page::Chat("b".into()));
    scene.go(Page::New);
    scene.press("park-draft");
    assert_eq!(scene.field(), "One red apple");
    assert!(scene.sees("file: cart.rs"));
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn a_real_session_at_turn_zero_only_offers_its_field_to_the_reopened_thread(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::three(cx);
    let mut original = row("a", 1, Status::Idle);
    original.turn = 0;
    original.session = Some("shop-one".into());
    scene.rows(vec![original.clone()], &[]);
    scene.write("submit later");
    scene.rows(vec![], &["a"]);
    scene.go(Page::New);
    assert!(!scene.sees("park-draft"));
    original.opened = 101;
    original.original = Some(1);
    scene.rows(vec![original], &[]);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    assert_eq!(scene.field(), "submit later");
    scene.rows(vec![row("a", 102, Status::Idle)], &[]);
    assert_eq!(scene.field(), "");
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn closing_a_copy_without_a_first_message_discards_the_local_field_on_success(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::with(cx, Head::default());
    let mut copy = row("a", 1, Status::Idle);
    copy.copy = true;
    scene.rows(vec![copy], &[]);
    scene.write("начал");
    assert_eq!(scene.desk(|d| d.draft().text), "начал");
    scene.keys("cmd-w");
    let to = scene.last.get();
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::CloseIf { chat,mode: CloseMode::Close,..} if chat=="a"))
    );
    scene.rows(vec![], &["a"]);
    assert!(scene.desk(|d| d.page == Page::New));
    assert!(!scene.sees("park-draft"));
    scene.hear(vec![Word::News(News::Reply { to, error: None })]);
    assert!(scene.desk(|d| d.kept.drafts.is_empty() && d.row("a").is_none()));
    assert_eq!(scene.field(), "");
    assert!(!scene.sees("park-draft"));
}

#[gpui::test]
fn a_close_receipt_before_the_list_keeps_only_the_explicitly_parked_message(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::with(cx, Head::default());
    let mut copy = row("a", 1, Status::Idle);
    copy.copy = true;
    scene.rows(vec![copy], &[]);
    scene.write("kept");
    scene.press("park-draft");
    attach(&mut scene);
    scene.write("discard this one");
    scene.keys("cmd-w");
    scene.hear(vec![Word::News(News::Reply {
        to: scene.last.get(),
        error: None,
    })]);
    scene.rows(vec![], &["a"]);
    assert!(scene.desk(|d| d.kept.drafts.is_empty()));
    scene.press("park-draft");
    assert_eq!(scene.field(), "kept");
    assert!(!scene.sees("file: cart.rs"));
    scene.press("park-draft");
    assert_eq!(scene.field(), "");
}

#[gpui::test]
fn if_another_client_wins_the_close_the_local_field_is_not_lost(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let mut copy = row("a", 1, Status::Idle);
    copy.copy = true;
    scene.rows(vec![copy], &[]);
    scene.write("kept");
    scene.keys("cmd-w");
    let to = scene.last.get();
    scene.rows(vec![], &["a"]);
    scene.hear(vec![Word::News(News::Reply {
        to,
        error: Some(Refusal::NoChat),
    })]);
    assert!(scene.desk(|d| d.row("a").is_none()));
    scene.press("park-draft");
    assert_eq!(scene.field(), "kept");
}

#[gpui::test]
fn refusing_a_copy_close_restores_its_field_and_never_duplicates_the_attachment(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::three(cx);
    let mut copy = row("a", 1, Status::Idle);
    copy.copy = true;
    scene.rows(vec![copy], &[]);
    attach(&mut scene);
    scene.write("new direction");
    scene.keys("cmd-w");
    let to = scene.last.get();
    assert!(scene.desk(|d| d.row("a").is_none()));
    scene.go(Page::New);
    assert!(!scene.sees("park-draft"));
    scene.hear(vec![Word::News(News::Reply {
        to,
        error: Some(Refusal::NotReceived),
    })]);
    assert!(scene.desk(|d| d.row("a").is_some()));
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    assert_eq!(scene.field(), "new direction");
    assert!(scene.sees("file: cart.rs"));
    scene.press("park-draft");
    assert_eq!(scene.field(), "");
    assert!(!scene.sees("file: cart.rs"));
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn a_late_close_success_cannot_discard_a_later_revision(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let mut copy = row("a", 1, Status::Idle);
    copy.copy = true;
    scene.rows(vec![copy.clone()], &[]);
    scene.write("old");
    scene.keys("cmd-w");
    let to = scene.last.get();
    scene.rows(vec![copy], &[]);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.write(" and new");
    scene.hear(vec![Word::News(News::Reply { to, error: None })]);
    assert_eq!(scene.desk(|d| d.draft().text), "old and new");
}

#[gpui::test]
fn a_late_close_refusal_cannot_give_a_reused_name_someone_elses_draft(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let mut copy = row("a", 1, Status::Idle);
    copy.copy = true;
    scene.rows(vec![copy], &[]);
    scene.write("new direction");
    scene.keys("cmd-w");
    let to = scene.last.get();
    scene.rows(vec![row("a", 2, Status::Idle)], &[]);
    scene.hear(vec![Word::News(News::Reply {
        to,
        error: Some(Refusal::NotReceived),
    })]);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    assert_eq!(scene.field(), "");
    assert!(!scene.sees("park-draft"));
    scene.go(Page::New);
    scene.press("park-draft");
    assert_eq!(scene.field(), "new direction");
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn a_deleted_copy_keeps_its_attachment_for_the_explicit_next_agent(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let mut copy = row("a", 1, Status::Idle);
    copy.copy = true;
    scene.rows(vec![copy], &[]);
    attach(&mut scene);
    scene.write("new direction");
    scene.press("agent");
    scene.press("line-1");
    assert!(scene.desk(|d| d.next_agent().is_some()));
    scene.rows(vec![], &["a"]);
    scene.go(Page::New);
    assert!(!scene.sees("park-draft"));
    scene.press("agent");
    scene.press("line-1");
    scene.press("park-draft");
    assert_eq!(scene.field(), "new direction");
    assert!(scene.sees("file: cart.rs"));
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn an_empty_thread_lost_on_restart_keeps_the_chosen_recipient(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("window.json");
    let mut empty = row("a", 1, Status::Idle);
    empty.temporary = true;
    empty.turn = 0;
    let mut scene = Scene::new(cx, Some(path.clone()), vec![empty]);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.write("for codex");
    scene.press("agent");
    scene.press("line-1");
    assert!(scene.desk(|d| d.next_agent().is_some_and(|n| n.agent == "codex")));
    scene.pass(450);
    drop(scene);
    let mut scene = Scene::new(cx, Some(path), vec![row("b", 2, Status::Idle)]);
    scene.go(Page::Chat("b".into()));
    scene.go(Page::New);
    assert!(scene.desk(|d| d.agent_here().unwrap().agent == "claude"));
    assert!(!scene.sees("park-draft"));
    scene.press("agent");
    scene.press("line-1");
    scene.press("park-draft");
    assert_eq!(scene.field(), "for codex");
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn an_unstarted_copy_with_a_parked_draft_is_kept_on_switch(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let mut copy = row("a", 1, Status::Idle);
    copy.copy = true;
    scene.rows(vec![copy], &[]);
    scene.write("new direction");
    scene.press("park-draft");
    scene.go(Page::Chat("b".into()));
    assert!(scene.desk(|d| d.row("a").is_some()));
    assert!(!scene.asked().iter().any(|r| r.closing() == Some("a")));
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.press("park-draft");
    assert_eq!(scene.field(), "new direction");
}
