//! A message that is said anew, and copies of a thread.

use super::*;
use talk::wire::Refusal;
mod rewind;

fn item(id: &str, body: Body) -> Item {
    Item {
        id: id.into(),
        at: 1,
        end: None,
        over: matches!(body, Body::Text { .. }),
        body,
    }
}

fn said(id: &str, text: &str, turn: bool) -> Item {
    let said = Said {
        transition: None,
        text: text.into(),
        files: vec!["/w/shop/plan.md".into()],
        mid: false,
        reached: Reached::Taken,
        turn: turn.then(|| format!("turn of {id}")),
    };
    item(id, Body::User(said))
}

pub(super) fn text(id: &str, text: &str) -> Item {
    item(id, Body::Text { text: text.into() })
}

/// Two answers, and one to a message that was sent on the way.
pub(super) fn scene(cx: &mut TestAppContext) -> Scene {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    scene.go(Page::Chat("a".into()));
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: vec![
            said("u1", "one", true),
            text("a1", "The first."),
            said("u2", "two", true),
            text("a2", "The second."),
            said("u3", "on the way", false),
            text("a3", "The third."),
        ],
        head: Box::default(),
    })]);
    scene.asked();
    scene
}

impl Scene {
    pub(super) fn hover(&mut self, what: &'static str) {
        let at = self.cx.debug_bounds(what).unwrap().center();
        self.cx.simulate_mouse_move(at, None, Modifiers::default());
        self.cx.run_until_parked();
    }

    /// The pencil is there while the pointer is over the message.
    pub(super) fn rewrite(&mut self, message: &'static str, pencil: &'static str) {
        self.hover(message);
        self.press(pencil);
    }

    fn no(&mut self, error: Refusal) {
        let error = Some(error);
        self.hear(vec![Word::News(News::Reply {
            to: self.last.get(),
            error,
        })]);
    }

    /// The copy that was asked for just now.
    fn copied(&mut self, before: Option<&str>) -> String {
        let asked = self.asked();
        let [
            Request::Copy {
                chat,
                of,
                before: cut,
            },
            Request::Unwatch { chat: hidden },
            Request::Watch { chat: watched },
        ] = &asked[..]
        else {
            panic!("{asked:#?}");
        };
        assert_eq!((of.as_str(), cut.as_deref(), watched), ("a", before, chat));
        assert_eq!(hidden, of);
        assert_eq!(self.desk(|d| d.page.clone()), Page::Chat(chat.clone()));
        chat.clone()
    }
}

#[gpui::test]
fn a_refused_copy_keeps_its_first_attachment_out_of_an_occupied_chat(cx: &mut TestAppContext) {
    let mut scene = scene(cx);
    scene.press("copy-u3");
    let chat = scene.copied(None);
    let creation = scene.last.get();
    scene.write("delivery");
    scene.press("attach");
    scene
        .cx
        .simulate_path_prompt_response(|_| Some(vec!["/w/shop/cart.md".into()]));
    scene.cx.run_until_parked();
    scene.keys("enter");
    let sent = scene.last.get();
    assert!(sent > creation);
    scene.write("newer");
    let other = Row {
        opening: 32,
        original: Some(11),
        status: Status::Idle,
        copy: false,
        ..scene.desk(|d| d.open().unwrap().clone())
    };
    scene.hear(vec![
        Word::News(News::Rows {
            revision: [4, 1],
            rows: vec![other],
            gone: vec![],
        }),
        Word::News(News::Reply {
            to: creation,
            error: Some(Refusal::Exists),
        }),
        Word::News(News::Reply {
            to: sent,
            error: Some(Refusal::Over),
        }),
    ]);
    assert!(scene.desk(|d| d.row(&chat).is_some_and(|r| r.opening == 32)));
    scene.go(Page::Chat(chat));
    assert!(scene.field().is_empty() && !scene.sees("park-draft"));
    scene.go(Page::New);
    scene.press("park-draft");
    assert_eq!(scene.field(), "delivery\n\nnewer");
    assert!(scene.sees("file: cart.md"));
}

#[gpui::test]
fn a_message_is_said_anew_and_the_draft_stays(cx: &mut TestAppContext) {
    let mut scene = scene(cx);
    scene.write("half a thought");
    scene.adapter(true);
    // One that the agent has no turn for has no way back.
    scene.hover("said-u3");
    assert!(!scene.sees("rewrite-u1") && !scene.sees("rewrite-u3"));
    scene.rewrite("said-u2", "rewrite-u2");
    assert_eq!(scene.field(), "two");
    scene.keys("escape");
    assert_eq!(
        (scene.field().as_str(), scene.asked().len()),
        ("half a thought", 0)
    );
    // Another one is chosen on the way: the draft is still there.
    scene.rewrite("said-u2", "rewrite-u2");
    scene.write("!");
    scene.rewrite("said-u1", "rewrite-u1");
    assert_eq!(scene.field(), "one");
    scene.frame(240);
    scene.control(
        "You are editing a message. The conversation after it starts anew, files stay as they are",
    );
    assert_eq!(scene.asked(), []);
    scene.press("end-edit");
    assert_eq!(scene.field(), "half a thought");
    scene.rewrite("said-u1", "rewrite-u1");
    scene.write(" more");
    scene.keys("enter");
    let asked = scene.asked();
    let [
        Request::Rewrite {
            chat,
            instead,
            message,
        },
    ] = &asked[..]
    else {
        panic!("{asked:#?}");
    };
    assert_eq!((chat.as_str(), instead.as_str()), ("a", "u1"));
    assert_eq!(message.text, "one more");
    assert_eq!(message.files, ["/w/shop/plan.md"]);
    assert_eq!(scene.field(), "half a thought");
    assert!(!scene.sees("end-edit"));
    // And the next words are a message as any other.
    scene.keys("enter");
    assert_eq!(scene.sent(), [("half a thought".into(), false)]);
}

#[gpui::test]
fn only_a_delivered_message_at_a_turn_boundary_offers_the_pencil(cx: &mut TestAppContext) {
    let mut scene = scene(cx);
    let mut mid = said("one", "during the turn", true);
    let mut pending = said("two", "still sending", true);
    if let Body::User(u) = &mut mid.body {
        u.mid = true;
    }
    if let Body::User(u) = &mut pending.body {
        u.reached = Reached::Sent;
    }
    let mut row = row("a", 1, Status::Idle);
    row.agent = "codex".into();
    scene.rows(vec![row], &[]);
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: vec![
            said("first", "begin", true),
            text("answer", "Done."),
            mid,
            pending,
            said("three", "unknown", false),
            said("four", "ready", true),
        ],
        head: Box::default(),
    })]);
    assert!(!scene.sees("copy-first"));
    for (name, pencil) in [
        ("said-one", "rewrite-one"),
        ("said-two", "rewrite-two"),
        ("said-three", "rewrite-three"),
    ] {
        scene.hover(name);
        assert!(!scene.sees(pencil), "{pencil}");
    }
    scene.hover("said-four");
    assert!(scene.sees("rewrite-four"));
    scene.press("copy-four-said");
    assert_eq!(
        scene
            .cx
            .read_from_clipboard()
            .and_then(|i| i.text())
            .as_deref(),
        Some("ready")
    );
}

#[gpui::test]
fn typing_replaces_the_selection_in_a_rewritten_message(cx: &mut TestAppContext) {
    let mut scene = scene(cx);
    scene.write("draft");
    scene.rewrite("said-u1", "rewrite-u1");
    scene.keys("cmd-a s h o p");
    assert_eq!(scene.field(), "shop");
    scene.keys("shift-left shift-left i p enter");
    let requests = scene.asked();
    let [
        Request::Rewrite {
            instead, message, ..
        },
    ] = &requests[..]
    else {
        panic!("{requests:#?}");
    };
    assert_eq!((instead.as_str(), message.text.as_str()), ("u1", "ship"));
    assert_eq!(scene.field(), "draft");
    scene.no(Refusal::NoReturn);
    assert_eq!(scene.field(), "ship");
    scene.keys("escape");
    assert_eq!(scene.field(), "draft");
}

#[gpui::test]
fn words_come_back_when_there_is_no_way_back(cx: &mut TestAppContext) {
    let mut scene = scene(cx);
    for (failure, reason) in [
        (Refusal::NoReturn, "no longer"),
        (Refusal::Midway, "middle of the work"),
        (Refusal::NoMessage, "already gone"),
    ] {
        scene.rewrite("said-u1", "rewrite-u1");
        scene.write(" more");
        // Advancing time between edits can refresh the changed files.
        assert!(
            scene
                .asked()
                .iter()
                .all(|r| matches!(r, Request::Changes { .. }))
        );
        scene.press("send");
        assert_eq!(scene.field(), "");
        let requests = scene.asked();
        assert!(
            matches!(&requests[..], [Request::Rewrite { instead, message, .. }] if instead == "u1" && message.text == "one more"),
            "{requests:?}"
        );
        scene.no(failure);
        assert_eq!(scene.field(), "one more");
        assert!(scene.model(|m| m.notice().is_some_and(|n| n.body.contains(reason))));
        scene.keys("escape");
        scene.frame(500);
    }
}

#[gpui::test]
fn a_refused_edit_keeps_its_target_and_files_apart_from_the_next_draft(cx: &mut TestAppContext) {
    let mut scene = scene(cx);
    scene.rows(vec![row("b", 2, Status::Idle)], &[]);
    scene.frame(500);
    scene.write("another");
    scene.rewrite("said-u1", "rewrite-u1");
    scene.write(" more");
    scene.press("send");
    scene.write(" day");
    scene.press("row-b");
    scene.tell("b", Head::default());
    scene.write("other thread");
    scene.no(Refusal::NoReturn);
    assert_eq!(scene.field(), "other thread");
    assert!(!scene.sees("end-edit") && scene.model(|m| m.notice().is_none()));
    scene.press("row-a");
    assert!(scene.sees("end-edit"));
    assert_eq!(scene.field(), "one more");
    scene.write(" try");
    scene.asked();
    scene.press("send");
    assert!(matches!(scene.asked().as_slice(),
        [Request::Rewrite{chat,instead,message}] if chat=="a" && instead=="u1" && message.text=="one more try" && message.files==["/w/shop/plan.md"]));
    assert_eq!(scene.field(), "another day");
}

#[gpui::test]
fn the_next_edit_is_not_overwritten_by_a_late_refusal(cx: &mut TestAppContext) {
    let mut scene = scene(cx);
    scene
        .cx
        .simulate_resize(gpui::size(gpui::px(1180.), gpui::px(780.)));
    scene.frame(200);
    scene.write("first draft");
    scene.rewrite("said-u1", "rewrite-u1");
    scene.write(" more");
    scene.keys("enter");
    scene.rewrite("said-u2", "rewrite-u2");
    scene.write(" items");
    scene.no(Refusal::NoReturn);
    scene.frame(200);
    assert_eq!(scene.field(), "two items");
    let cancel = scene.cx.debug_bounds("end-edit").unwrap();
    let notice = scene.cx.debug_bounds("notice: It didn't work").unwrap();
    assert!(notice.bottom() < cancel.top(), "{notice:?} {cancel:?}");
    scene.press("end-edit");
    assert!(scene.sees("end-edit"));
    assert_eq!(scene.field(), "one more");
    scene.keys("escape");
    assert_eq!(scene.field(), "first draft");
    assert!(!scene.sees("end-edit"));
}

#[gpui::test]
fn an_edit_keeps_the_feed_warm_and_its_own_draft_while_other_threads_open(cx: &mut TestAppContext) {
    let mut scene = scene(cx);
    let next = ["b", "c", "d", "e", "f", "g", "h", "i"];
    scene.rows(
        next.iter()
            .enumerate()
            .map(|(i, id)| row(id, 2 + i as u64, Status::Idle))
            .collect(),
        &[],
    );
    scene.write("before");
    scene.rewrite("said-u1", "rewrite-u1");
    scene.write(" more");
    let first = scene.model(|m| m.here().unwrap().feed.entity_id());
    for name in next {
        scene.go(Page::Chat(name.into()));
        scene.tell(name, Head::default());
        assert_eq!(scene.field(), "");
    }
    assert!(
        scene
            .asked()
            .contains(&Request::Unwatch { chat: "b".into() })
    );
    scene.go(Page::Chat("a".into()));
    assert_eq!(scene.model(|m| m.here().unwrap().feed.entity_id()), first);
    assert!(scene.sees("end-edit"));
    assert_eq!(scene.field(), "one more");
    scene.press("end-edit");
    assert_eq!(scene.field(), "before");
}

#[gpui::test]
fn an_edit_wins_over_the_turn_and_what_it_asks(cx: &mut TestAppContext) {
    let mut scene = scene(cx);
    let head = Head {
        status: Status::Blocked,
        asks: vec![leave("x")],
        ..Head::default()
    };
    scene.rows(vec![row("a", 1, Status::Blocked)], &[]);
    scene.hear(vec![Word::News(News::Update {
        chat: "a".into(),
        update: Box::new(Update {
            head: Some(head),
            ..Update::default()
        }),
    })]);
    scene.rewrite("said-u1", "rewrite-u1");
    scene.keys("enter");
    assert!(matches!(&scene.asked()[..], [Request::Rewrite { .. }]));
    // Esc leaves the edit; only then it stops the agent.
    scene.rewrite("said-u1", "rewrite-u1");
    scene.keys("escape");
    assert_eq!(scene.asked(), []);
    scene.keys("escape");
    assert!(matches!(&scene.asked()[..], [Request::Stop { .. }]));
}

#[gpui::test]
fn a_copy_ends_with_the_answer_it_was_made_under(cx: &mut TestAppContext) {
    let mut scene = scene(cx);
    // What follows was said on the way: the turn has no clean end there.
    assert!(!scene.sees("copy-u2"));
    scene.press("copy-u1");
    let copy = scene.copied(Some("u2"));
    let creation = scene.last.get();
    let row = scene.desk(|d| d.open().cloned()).unwrap();
    assert!(row.copy && row.title == Title::Words("thread a".into()));
    // Nobody wrote a word: it is gone with a look at another thread.
    scene.go(Page::Chat("a".into()));
    assert_eq!(
        scene.asked(),
        [
            Request::Unwatch { chat: copy.clone() },
            row.close_request(0, Some(creation), CloseMode::Sweep),
            Request::WatchFrom {
                chat: "a".into(),
                start: 0
            }
        ]
    );
    assert_eq!(scene.desk(|d| d.rows().len()), 1);
    // The agent may finish making the session before the engine sees Close.
    scene.rows(
        vec![Row {
            session: Some("late-session".into()),
            ..row
        }],
        &[],
    );
    assert_eq!(scene.desk(|d| d.rows().len()), 1);
    scene.rows(vec![], &[&copy]);
    assert!(scene.desk(|d| d.kept.drafts.is_empty() && d.kept.closed.is_empty()));
    scene.keys("cmd-shift-t");
    assert_eq!(scene.asked(), []);
    scene.press("copy-u3");
    let copy = scene.copied(None);
    scene.write("words");
    scene.go(Page::Chat("a".into()));
    assert_eq!(
        scene.asked(),
        [
            Request::Unwatch { chat: copy.clone() },
            Request::WatchFrom {
                chat: "a".into(),
                start: 0
            }
        ]
    );
    assert_eq!(scene.desk(|d| d.rows().len()), 2);
    // Closed by the person, it does not come back.
    scene.go(Page::Chat(copy.clone()));
    assert_eq!(scene.field(), "words");
    scene.keys("cmd-w");
    assert!(scene.asked().iter().any(|r| matches!(r, Request::CloseIf { chat, copy:true, mode: CloseMode::Close,..} if chat == &copy)));
    scene.keys("cmd-shift-t");
    assert_eq!(scene.asked(), []);
    assert!(scene.desk(|d| d.kept.drafts.is_empty()));
}

#[gpui::test]
fn the_menu_of_a_thread_copies_it_and_a_refusal_leads_back(cx: &mut TestAppContext) {
    let mut scene = scene(cx);
    scene.press_right("row-a");
    let place = scene.model(|m| {
        let lines = &m.menu.as_ref().unwrap().lines;
        lines
            .all
            .iter()
            .position(|l| format!("{l:?}").contains("Copy(\"a\")"))
    });
    scene.press(["line-0", "line-1", "line-2", "line-3", "line-4"][place.unwrap()]);
    scene.copied(None);
    scene.no(Refusal::NoReturn);
    assert_eq!(
        scene.desk(|d| (d.page.clone(), d.rows().len())),
        (Page::Chat("a".into()), 1)
    );
}

#[gpui::test]
fn a_copy_left_by_a_window_that_ended_is_not_in_the_list(cx: &mut TestAppContext) {
    let copy = Row {
        copy: true,
        ..row("b", 2, Status::Idle)
    };
    let scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle), copy]);
    assert_eq!(scene.desk(|d| d.rows().len()), 1);
}

#[gpui::test]
fn the_feed_menu_copies_the_block_the_message_and_the_thread(cx: &mut TestAppContext) {
    let mut scene = scene(cx);
    let read = |s: &mut Scene| s.cx.read_from_clipboard().and_then(|i| i.text()).unwrap();
    scene.press_right("message-menu-1");
    scene.press("line-0");
    assert_eq!(read(&mut scene), "The first.");
    scene.press_right("said-u2");
    scene.press("line-0");
    assert_eq!(read(&mut scene), "two");
    let full = "Try this\n\n```rs\nlet total = 5;\n```\n\nThen test.";
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: vec![said("u", "Review", true), text("a", full)],
        head: Box::default(),
    })]);
    scene.press_right("code-menu-1");
    scene.press("line-0");
    assert_eq!(read(&mut scene).trim(), "let total = 5;");
    scene.press_right("code-menu-1");
    scene.press("line-1");
    assert_eq!(read(&mut scene), full);
    scene.press_right("code-menu-1");
    // Both branch choices precede the thread actions.
    scene.press("line-7");
    assert_eq!(read(&mut scene), "a");
}

fn child_results() -> (Vec<Row>, String) {
    let a = row("a", 1, Status::Idle);
    let b = row("b", 2, Status::Idle);
    let mut c = row("c", 3, Status::Idle);
    c.ended = Ended::Broken;
    c.agent = "codex".into();
    let words = talk::kit::pack_reports(
        &a,
        &[(b.clone(), "Ready".into()), (c.clone(), "Missing".into())],
    );
    (vec![a, b, c], words)
}

#[gpui::test]
fn a_group_has_one_fold_and_separate_authors_and_errors(cx: &mut TestAppContext) {
    let (rows, words) = child_results();
    let mut scene = Scene::new(cx, None, rows);
    scene.adapter(true);
    scene.go(Page::Chat("a".into()));
    let mut letter = said("answer", &words, true);
    let Body::User(u) = &mut letter.body else {
        unreachable!()
    };
    u.files.clear();
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: vec![letter],
        head: Box::default(),
    })]);
    assert!(scene.sees("thread-preview: Ready") && scene.sees("thread-preview: Missing"));
    assert!(
        !scene.sees("letter-broken-answer-report-0") && scene.sees("letter-broken-answer-report-1")
    );
    assert_eq!(
        scene.control("Reply from, thread c")["aria"]["description"],
        "Broke off"
    );
    scene.press("thread-preview: Missing");
    assert!(!scene.sees("thread-preview: Ready") && !scene.sees("thread-preview: Missing"));
    scene.press("letter-to-answer-report-1");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("c".into()));
    scene.tell("c", Head::default());
    scene.go(Page::Chat("a".into()));
    scene.press("letter-to-answer-report-0");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
}

#[gpui::test]
fn a_queued_group_names_both_children_and_can_only_be_sent_as_a_whole(cx: &mut TestAppContext) {
    let (_, words) = child_results();
    let head = Head {
        queue: vec![message("reply/a/one", &words)],
        queue_paused: true,
        ..Head::default()
    };
    let mut scene = Scene::with(cx, head);
    scene.adapter(true);
    scene.frame(240);
    scene.control("Up next: replies from “thread b”, “thread c” (Broke off)");
    assert!(scene.sees("now-0") && !scene.sees("edit-0"));
    scene.press("now-0");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Deliver { message, .. } if message == "reply/a/one"))
    );
}

#[gpui::test]
fn an_error_reply_links_to_the_child_until_it_closes(cx: &mut TestAppContext) {
    let mut scene = Scene::new(
        cx,
        None,
        vec![row("a", 1, Status::Idle), row("b", 2, Status::Idle)],
    );
    scene.go(Page::Chat("a".into()));
    let mut letter = said(
        "answer",
        r#"<thread kind="reply" id="b" agent="claude" title="Review" project="shop" end="error">
Failed
<note>Check</note>
</thread>"#,
        true,
    );
    let Body::User(u) = &mut letter.body else {
        unreachable!()
    };
    u.files.clear();
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: vec![letter],
        head: Box::default(),
    })]);
    assert!(scene.sees("letter-broken-answer"));
    scene.press("letter-to-answer");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
    scene.tell("b", Head::default());
    scene.go(Page::Chat("a".into()));
    scene.rows(vec![], &["b"]);
    scene.press("letter-to-answer");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    assert!(scene.model(|m| m.notice().is_some()));
}

#[gpui::test]
fn the_message_menu_branches_from_the_selected_speaker_only(cx: &mut TestAppContext) {
    use talk::kit::{Kit, Mode};
    for (selector, id, label) in [
        ("said-u2", "u2", "branch: two"),
        ("message-menu-1", "a1", "branch: The first."),
    ] {
        let mut scene = scene(cx);
        let mut child = row("a", 1, Status::Working);
        child.parent = Some("parent".into());
        scene.rows(vec![child], &[]);
        scene.press_right(selector);
        scene.press("branch-from-message");
        assert!(scene.sees("assign") && scene.sees(label));
        assert!(scene.sees("mode-Full") && scene.sees("mode-Latest"));
        assert!(!scene.sees("mode-Ask") && !scene.sees("mode-Task") && !scene.sees("task-tree"));
        scene.press("mode-Full");
        scene.write("new direction");
        scene.press("assign-go");
        assert!(scene.asked().iter().any(|r| matches!(r, Request::Kit {
            caller: Some(source), command: Kit::Transfer {mode:Mode::Full, pick: Some(p), text, copy:false, worktree:false,..}, ..
        } if source=="a" && text=="new direction" && p.through.as_ref().is_some_and(|t|t.id==id && t.at==1))));
    }
}

#[gpui::test]
fn a_conversation_that_moves_to_another_app_cannot_be_branched(cx: &mut TestAppContext) {
    let mut scene = scene(cx);
    scene.press_right("said-u2");
    scene.press("branch-from-message");
    let mut external = row("a", 1, Status::Idle);
    external.live = Some(Live {
        app: "cli".into(),
        ..Live::default()
    });
    external.session = Some("shop".into());
    scene.rows(vec![external], &[]);
    scene.press("assign-go");
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Kit { .. }))
    );
    scene.press("give-close");
    scene.press_right("message-menu-1");
    assert!(!scene.sees("branch-from-message"));
}

#[gpui::test]
fn an_incoming_handoff_shows_the_next_step_before_the_historical_brief(cx: &mut TestAppContext) {
    for (next, label) in [
        ("Review totals", "thread-preview: Review totals"),
        ("", "thread-preview: Context"),
    ] {
        let mut scene = scene(cx);
        let words = format!(
            r#"<thread kind="handoff" id="b" agent="claude" title="Review" project="shop" next="{next}">
Earlier requests
<note>Read this in private</note>
</thread>"#
        );
        let mut card = said("from", &words, true);
        let Body::User(u) = &mut card.body else {
            unreachable!()
        };
        u.files.clear();
        scene.hear(vec![Word::News(News::Chat {
            chat: "a".into(),
            start: 0,
            items: vec![card],
            head: Box::default(),
        })]);
        assert!(!scene.sees("thread-preview: Earlier requests"));
        scene.press(label);
        assert!(scene.sees("letter-to-from") && !scene.sees(label));
    }
}

#[gpui::test]
fn a_limit_can_handoff_to_the_other_agent_without_resending(cx: &mut TestAppContext) {
    let mut scene = scene(cx);
    let mut original = row("a", 1, Status::Idle);
    original.ended = Ended::Broken;
    scene.rows(vec![original], &[]);
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: vec![
            said("ask", "Check shop", true),
            item(
                "limit",
                Body::Error(Problem {
                    why: Why::Limit { until: None },
                    text: "Limit".into(),
                }),
            ),
        ],
        head: Box::default(),
    })]);
    scene.press("limit-handoff");
    assert!(scene.sees("destination: codex"));
    scene.press("assign-go");
    let requests = scene.asked();
    assert!(requests.iter().any(|r| matches!(r, Request::Kit {command:talk::kit::Kit::Transfer{mode:talk::kit::Mode::Latest,agent,..},..} if agent=="codex")));
    assert!(
        !requests
            .iter()
            .any(|r| matches!(r, Request::Send { .. } | Request::Set { .. }))
    );
}

#[gpui::test]
fn escape_steps_out_of_a_picture_search_and_edit_before_it_can_stop_the_agent(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shop.png");
    image::RgbaImage::from_pixel(100, 50, image::Rgba([41, 72, 148, 255]))
        .save(&path)
        .unwrap();
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Working)]);
    scene.go(Page::Chat("a".into()));
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: vec![
            said("u1", "check", true),
            text("a1", &format!("![Logo]({})", path.display())),
        ],
        head: Box::new(Head {
            status: Status::Working,
            ..Default::default()
        }),
    })]);
    scene.frame(250);
    scene.write("draft");
    scene.rewrite("said-u1", "rewrite-u1");
    scene.keys("cmd-f");
    assert!(scene.sees("seek"));
    scene.frame(250);
    scene.press("shot-0");
    assert!(scene.sees("large-picture"));
    scene.asked();
    scene.keys("escape");
    assert!(!scene.sees("large-picture") && scene.sees("seek"));
    scene.keys("escape");
    assert!(!scene.sees("seek") && scene.sees("end-edit"));
    assert_eq!(scene.field(), "check");
    scene.keys("escape");
    assert_eq!(scene.field(), "draft");
    assert!(
        scene
            .asked()
            .iter()
            .all(|r| !matches!(r, Request::Stop { .. }))
    );
    scene.keys("escape");
    assert!(matches!(
        &scene.asked()[..],
        [Request::Stop { turn: 7, .. }]
    ));
}
