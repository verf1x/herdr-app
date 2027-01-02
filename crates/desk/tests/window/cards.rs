//! What the agent asks, and what becomes of words that are on their way.

use super::*;

mod answer_files;

fn blocked(asks: Vec<Ask>) -> Head {
    Head {
        status: Status::Blocked,
        asks,
        ..Head::default()
    }
}

fn update(scene: &mut Scene, head: Head) {
    let update = Update {
        head: Some(head),
        ..Update::default()
    };
    scene.hear(vec![Word::News(News::Update {
        chat: "a".into(),
        update: Box::new(update),
    })]);
}

fn no(scene: &mut Scene, error: Refusal) {
    let error = Some(error);
    let to = scene.last.get() - u64::from(error == Some(Refusal::NoAgent));
    scene.hear(vec![Word::News(News::Reply { to, error })]);
}

fn ask(id: &str, what: AskWhat) -> Ask {
    Ask {
        id: id.into(),
        from: None,
        what,
    }
}

pub(super) fn question(id: &str, texts: &[&str]) -> Ask {
    let one = |text: &&str| Question {
        id: text.to_string(),
        header: String::new(),
        text: text.to_string(),
        many: false,
        attachments: false,
        options: ["red", "blue"]
            .map(|label| Choice {
                label: label.into(),
                about: String::new(),
            })
            .into(),
    };
    let questions = texts.iter().map(one).collect();
    ask(id, AskWhat::Questions { questions })
}

#[gpui::test]
fn a_message_that_did_not_go_comes_back(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.write("fix it");
    scene.keys("enter");
    // What is written meanwhile is another message.
    scene.write("and then");
    assert_eq!(scene.field(), "and then");
    no(&mut scene, Refusal::InUse);
    assert_eq!(scene.field(), "fix it\n\nand then");
    assert!(scene.sees("field-issue"));
    scene.cx.executor().advance_clock(Duration::from_secs(30));
    scene.cx.run_until_parked();
    assert!(scene.sees("field-issue"));
    // It is told once.
    no(&mut scene, Refusal::InUse);
    assert_eq!(scene.field(), "fix it\n\nand then");
    scene.press("send");
    assert!(!scene.sees("field-issue"));
}

#[gpui::test]
fn a_missing_folder_restores_the_first_draft_and_an_unavailable_one_keeps_the_chat(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    scene.go(Page::New);
    scene.write("new words");
    scene.keys("enter");
    let send = scene.last.get();
    scene.hear(vec![
        Word::News(News::Reply {
            to: send - 1,
            error: Some(Refusal::MissingFolder),
        }),
        Word::News(News::Reply {
            to: send,
            error: Some(Refusal::NoChat),
        }),
    ]);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::New);
    assert_eq!(scene.desk(|d| d.rows().len()), 1);
    assert_eq!(scene.field(), "new words");
    assert!(scene.sees("field-issue"));
    assert!(scene.model(|m| m.notice().is_none()));
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.write("old words");
    scene.keys("enter");
    no(&mut scene, Refusal::FolderUnavailable);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    assert_eq!(scene.field(), "old words");
    assert!(scene.sees("field-issue"));
}

#[gpui::test]
fn a_thread_that_was_not_made_leaves_its_words_for_another(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    scene.go(Page::New);
    scene.write("fix it");
    scene.keys("enter");
    no(&mut scene, Refusal::NoAgent);
    assert!(scene.sees("field-issue"));
    assert_eq!(scene.desk(|d| d.page.clone()), Page::New);
    assert_eq!(scene.desk(|d| d.rows().len()), 1);
    assert_eq!(scene.field(), "fix it");
    // One who has gone elsewhere stays there, and finds them on that page.
    scene.keys("enter");
    scene.go(Page::Chat("a".into()));
    scene.write("mine");
    no(&mut scene, Refusal::NoAgent);
    assert_eq!(scene.field(), "mine");
    scene.go(Page::New);
    assert_eq!(scene.field(), "fix it");
}

#[gpui::test]
fn the_field_comes_down_with_the_first_message_only(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    scene.go(Page::Chat("a".into()));
    assert!(!scene.sees("glides"));
    scene.go(Page::New);
    assert!(scene.sees("fresh-project: shop"));
    let middle = scene.cx.debug_bounds("field: lit").unwrap();
    scene.write("fix it");
    scene.keys("enter");
    assert!(scene.sees("glides"));
    let down = scene.cx.debug_bounds("field: lit").unwrap();
    assert!(down.top() >= middle.top());
    // Another one that is opened has its field where it is.
    scene.go(Page::New);
    scene.go(Page::Chat("a".into()));
    assert!(!scene.sees("glides"));
}

#[gpui::test]
fn the_server_card_offers_only_the_permission_span_it_was_given(cx: &mut TestAppContext) {
    for session in [false, true] {
        let question = ask(
            "page",
            AskWhat::Leave {
                act: Act::Other {
                    name: "shop".into(),
                    input: "https://shop.invalid/cart".into(),
                },
                edits: vec![],
                why: String::new(),
                always: session.then(Vec::new),
                only_no: false,
                choices: vec![],
                rights: vec![],
            },
        );
        let mut scene = Scene::with(cx, blocked(vec![question]));
        assert!(scene.sees("asks: shop?") && scene.sees("asked: https://shop.invalid/cart"));
        assert_eq!(scene.sees("always"), session);
        look_at_the_card();
        scene.press(if session { "always" } else { "allow" });
        assert_eq!(
            scene.answers(),
            [if session {
                Answer::Always
            } else {
                Answer::Allow
            }]
        );
    }
}

#[gpui::test]
fn the_card_says_what_is_asked_and_who_waits(cx: &mut TestAppContext) {
    let mut long = Edit::of("/w/shop/a.rs", "", &"x\n".repeat(300));
    long.lines.truncate(300);
    let edit = AskWhat::Leave {
        act: Act::Edit {
            path: "/w/shop/a.rs".into(),
        },
        edits: vec![long],
        why: "It is outside of the folder".into(),
        always: Some(vec![]),
        only_no: false,
        choices: vec![],
        rights: vec![],
    };
    let mut scene = Scene::with(cx, blocked(vec![ask("1", edit), leave("2"), leave("3")]));
    for words in [
        "asks: Edit a.rs?",
        "asks: and more: 2",
        "asked: It is outside of the folder",
    ] {
        assert!(scene.sees(words), "{words}");
    }
    // A long one is scrolled inside of the card.
    let tall = scene.cx.debug_bounds("asked").unwrap().size.height;
    let window = scene.cx.update(|window, _| window.viewport_size().height);
    assert!(tall < window * 0.35, "{tall}");
    assert!(scene.sees("says: More lines: 100"));
    let bottom = |s: &mut Scene| {
        s.cx.debug_bounds("asked: It is outside of the folder")
            .unwrap()
            .top()
    };
    let before = bottom(&mut scene);
    let area = scene.cx.debug_bounds("asked").unwrap();
    assert!(before > area.bottom());
    scene.cx.simulate_event(gpui::ScrollEvent {
        position: area.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-8000.))),
        ..Default::default()
    });
    scene.cx.run_until_parked();
    assert!(bottom(&mut scene) < area.bottom());
    // The choices, and the first of them stands out.
    assert!(scene.sees("allow") && scene.sees("always") && scene.sees("deny"));
    // Another question does not take its place while it waits.
    let head = blocked(vec![leave("2"), leave("3")]);
    update(&mut scene, head);
    assert!(scene.sees("asks: Run this command?") && scene.sees("asked: rm x"));
    scene.frame(200);
    look_at_the_card();
    scene.press("allow");
    assert_eq!(scene.answers(), [Answer::Allow]);
}

#[gpui::test]
fn a_plan_is_accepted_or_goes_on(cx: &mut TestAppContext) {
    let plan = AskWhat::Plan {
        text: "# One\n\n- two".into(),
    };
    let mut scene = Scene::with(cx, blocked(vec![ask("p", plan)]));
    assert!(scene.sees("asks: The plan is ready"));
    look_at_the_card();
    scene.press("plan-on");
    assert_eq!(scene.answers(), [Answer::Deny(String::new())]);
    scene.press("accept");
    assert!(scene.answers().is_empty());
    no(&mut scene, Refusal::InUse);
    scene.press("accept");
    assert_eq!(scene.answers(), [Answer::Allow]);
}

#[gpui::test]
fn one_that_only_can_be_denied_says_why(cx: &mut TestAppContext) {
    let form = AskWhat::Leave {
        act: Act::Other {
            name: "shop".into(),
            input: "{}".into(),
        },
        edits: vec![],
        why: "Answer it in a terminal".into(),
        always: None,
        only_no: true,
        choices: vec![],
        rights: vec![],
    };
    let mut scene = Scene::with(cx, blocked(vec![ask("f", form)]));
    assert!(scene.sees("asked: Answer it in a terminal"));
    assert!(scene.sees("deny") && !scene.sees("allow") && !scene.sees("always"));
    look_at_the_card();
    scene.press("deny");
    assert_eq!(scene.answers(), [Answer::Deny(String::new())]);
}

#[gpui::test]
fn words_with_a_file_are_no_answer(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, blocked(vec![question("q", &["one", "two"])]));
    let composer = scene.shell.read_with(&scene.cx, |s, _| s.composer.clone());
    scene.write("look here");
    composer.update(&mut scene.cx, |c, cx| {
        c.attach(&[PathBuf::from("/w/shop/a.txt")], cx)
    });
    scene.cx.run_until_parked();
    scene.asked();
    scene.keys("enter");
    assert_eq!(scene.sent(), [("look here".into(), false)]);
    // Plain words are.
    scene.write("green");
    scene.keys("enter");
    assert!(scene.sent().is_empty());
    assert!(scene.sees("asks: two"));
}

#[gpui::test]
fn a_question_asked_anew_begins_anew(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, blocked(vec![question("q", &["one", "two"])]));
    look_at_the_card();
    scene.press("option-0");
    assert!(scene.sees("asks: two"));
    // Another one comes behind it: the card stays, and so does the place in it.
    let both = vec![question("q", &["one", "two"]), question("r", &["three"])];
    update(&mut scene, blocked(both));
    assert!(scene.sees("asks: two"));
    update(&mut scene, blocked(vec![question("q2", &["one", "two"])]));
    assert!(scene.sees("asks: one"));
    look_at_the_card();
    scene.press("option-1");
    look_at_the_card();
    scene.press("option-1");
    let blue = || vec!["blue".to_owned()];
    let both = BTreeMap::from([("one".to_owned(), blue()), ("two".to_owned(), blue())]);
    assert_eq!(scene.answers(), [Answer::Chosen(both)]);
}

#[gpui::test]
fn a_late_refusal_returns_only_its_own_words_to_their_thread(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.write("first");
    scene.keys("enter");
    let first = scene.last.get();
    scene.write("second");
    scene.keys("enter");
    let second = scene.last.get();
    scene.go(Page::New);
    scene.write("somewhere else");
    let reply = |to, error| Word::News(News::Reply { to, error });
    scene.hear(vec![
        reply(second, None),
        reply(first, Some(Refusal::InUse)),
        reply(second, Some(Refusal::NoChat)),
    ]);
    assert_eq!(scene.field(), "somewhere else");
    assert!(!scene.sees("field-issue"));
    scene.go(Page::Chat("a".into()));
    assert_eq!(scene.field(), "first");
    assert!(scene.sees("field-issue"));
}

#[gpui::test]
fn a_thread_waiting_for_permission_opens_and_takes_an_answer(cx: &mut TestAppContext) {
    let rows = ["a", "b", "c"].map(|chat| row(chat, 1, Status::Idle));
    let mut scene = Scene::new(cx, None, rows.into());
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    for (chat, selector, look) in [("b", "row-b", Look::light()), ("c", "row-c", Look::dark())] {
        scene.cx.update(|window, cx| {
            look.install(cx);
            window.refresh();
        });
        scene.cx.run_until_parked();
        scene.rows(vec![row(chat, 1, Status::Blocked)], &[]);
        scene.press(selector);
        scene.tell(chat, blocked(vec![leave("run")]));
        assert!(scene.sees("asks: Run this command?"));
        assert!(scene.sees("asked: rm x"));
        let hint = scene
            .shell
            .read_with(&scene.cx, |s, cx| s.composer.read(cx).placeholder(cx));
        assert_eq!(hint, "Or write what to do instead");
        look_at_the_card();
        scene.press("allow");
        let answer = scene
            .asked()
            .into_iter()
            .find(|r| matches!(r, Request::Answer { .. }));
        assert_eq!(
            answer,
            Some(Request::Answer {
                chat: chat.into(),
                ask: "run".into(),
                answer: Answer::Allow,
            })
        );
        scene.go(Page::Chat("a".into()));
    }
}

#[gpui::test]
fn the_card_answers_the_oldest_child_but_typing_stays_here(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, blocked(vec![question("q", &["parent"])]));
    let child = |id: &str, at, text: &str| Row {
        parent: Some("a".into()),
        child_asks: vec![question("q", &[text])],
        ..row(id, at, Status::Blocked)
    };
    scene.rows(vec![child("c", 3, "later"), child("b", 2, "first")], &[]);
    assert!(scene.sees("asks: first"));
    scene.write("for the parent");
    scene.keys("enter");
    let requests = scene.asked();
    assert!(requests.iter().any(|r|matches!(r,Request::Send{chat,message,now:false} if chat=="a" && message.text=="for the parent")));
    assert!(!requests.iter().any(|r| matches!(r, Request::Answer { .. })));
    look_at_the_card();
    scene.press("option-0");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r,Request::Answer{chat,ask,..} if chat=="b" && ask=="q"))
    );
    scene.rows(vec![], &["b"]);
    assert!(scene.sees("asks: later"));
    scene.frame(200);
    scene.press("child-words");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("c".into()));
    scene.rows(vec![], &["c"]);
    scene.go(Page::Chat("a".into()));
    assert!(scene.sees("asks: parent"));
}

#[gpui::test]
fn a_provider_can_offer_several_distinct_grants(cx: &mut TestAppContext) {
    let mut permission = leave("p");
    let AskWhat::Leave { choices, .. } = &mut permission.what else {
        unreachable!()
    };
    *choices = vec![
        ("once".into(), "Only now".into()),
        ("local".into(), "Always in shop".into()),
        ("all".into(), "Everywhere".into()),
    ];
    let mut scene = Scene::with(cx, blocked(vec![permission]));
    assert!(scene.sees("deny") && !scene.sees("allow") && !scene.sees("always"));
    scene.press("grant-1");
    assert!(scene.answers().is_empty());
    look_at_the_card();
    scene.press("grant-1");
    assert_eq!(
        scene.answers(),
        [Answer::Chosen(
            [("permission".into(), vec!["local".into()])].into()
        )]
    );
}

#[gpui::test]
fn the_next_question_grows_in_place_and_cannot_take_a_stray_click(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, blocked(vec![leave("1")]));
    scene.cx.update(|_, cx| cx.set_reduce_motion(false));
    scene.frame(220);
    let top = |s: &mut Scene, name| f32::from(s.cx.debug_bounds(name).unwrap().top());
    let before = top(&mut scene, "asks: Run this command?");
    let field = top(&mut scene, "field: lit");
    let plan = AskWhat::Plan {
        text: "A step\n\n".repeat(24),
    };
    update(&mut scene, blocked(vec![ask("2", plan)]));
    let first = top(&mut scene, "asks: The plan is ready");
    assert_eq!(before, first);
    scene.frame(50);
    let middle = top(&mut scene, "asks: The plan is ready");
    assert!(middle < before);
    update(&mut scene, blocked(vec![leave("3")]));
    assert_eq!(top(&mut scene, "asks: Run this command?"), middle);
    scene.press("allow");
    assert!(scene.answers().is_empty());
    scene.frame(220);
    assert_eq!(top(&mut scene, "asks: Run this command?"), before);
    assert_eq!(top(&mut scene, "field: lit"), field);
    update(&mut scene, Head::default());
    assert!(!scene.sees("allow"));
    scene.frame(50);
    assert!(scene.sees("dock-card"));
    scene.frame(220);
    assert!(!scene.sees("dock-card"));
}

#[gpui::test]
fn the_tray_follows_its_content_without_borrowing_space_from_another_chat(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.cx.update(|_, cx| cx.set_reduce_motion(false));
    scene.frame(220);
    let tasks = Head {
        tasks: vec![Task {
            id: "1".into(),
            state: TaskState::Now,
            text: "Check the order".into(),
        }],
        ..Head::default()
    };
    update(&mut scene, tasks.clone());
    let h = |s: &mut Scene| f32::from(s.cx.debug_bounds("dock-tray").unwrap().size.height);
    scene.frame(45);
    let middle = h(&mut scene);
    scene.frame(220);
    let closed = h(&mut scene);
    assert!(0. < middle && middle < closed, "{middle} {closed}");
    scene.press("Tasks 0 of 1");
    scene.frame(45);
    let more = h(&mut scene);
    scene.frame(220);
    assert!(closed < more && more < h(&mut scene));
    update(&mut scene, Head::default());
    assert!(!scene.sees("tray"));
    assert!(scene.sees("dock-tray"));
    scene.go(Page::New);
    assert!(!scene.sees("dock-tray"));
    scene.go(Page::Chat("a".into()));
    scene.cx.update(|_, cx| cx.set_reduce_motion(true));
    update(&mut scene, tasks);
    assert_eq!(
        h(&mut scene),
        f32::from(scene.cx.debug_bounds("tray").unwrap().size.height)
    );
    update(&mut scene, Head::default());
    assert!(!scene.sees("dock-tray"));
}

/// Check the position of the final row throughout the transition.
#[gpui::test]
fn the_end_stays_above_the_field_on_every_frame(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent, point, px};
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Blocked)]);
    scene.go(Page::Chat("a".into()));
    scene.cx.update(|_, cx| cx.set_reduce_motion(false));
    let items = (0..60)
        .map(|i| Item {
            id: format!("reply{i}"),
            at: 1,
            end: None,
            over: true,
            body: Body::Text {
                text: format!("Order number {i}."),
            },
        })
        .collect();
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items,
        head: Box::new(blocked(vec![leave("1")])),
    })]);
    scene.frame(220);
    let feed = scene.model(|m| m.here().unwrap().feed.clone());
    let list = feed.read_with(&scene.cx, |f, _| f.list().clone());
    let last = list.item_count() - 1;
    let gap = |s: &mut Scene| {
        let end = list.bounds_for_item(last).unwrap().bottom();
        let top = s.cx.debug_bounds("dock-card").unwrap().top();
        f32::from(top - end)
    };
    let start = gap(&mut scene);
    assert!((0.0..24.).contains(&start), "{start}");
    let first = list.logical_scroll_top().item_ix;
    let check = |s: &mut Scene| assert!((gap(s) - start).abs() <= 1., "{} != {start}", gap(s));
    scene.write("a\nb\nc\nd\ne");
    check(&mut scene);
    let mut head = blocked(vec![ask(
        "2",
        AskWhat::Plan {
            text: "A step\n\n".repeat(12),
        },
    )]);
    head.tasks = vec![Task {
        id: "1".into(),
        state: TaskState::Now,
        text: "Check the order".into(),
    }];
    update(&mut scene, head);
    for ms in [0, 20, 45, 75, 80] {
        scene.frame(ms);
        check(&mut scene);
    }
    scene.press("Tasks 0 of 1");
    for ms in [0, 35, 75, 120] {
        scene.frame(ms);
        check(&mut scene);
    }
    assert!(list.logical_scroll_top().item_ix > first);
    let position = list.bounds_for_item(last).unwrap().center();
    scene.cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(850.))),
        ..Default::default()
    });
    scene.cx.run_until_parked();
    assert!(list.logical_scroll_top().item_ix <= first);
    assert!(scene.sees("to-end"));
    scene.press("to-end");
    check(&mut scene);
}

fn child_form(form: Ask) -> Row {
    Row {
        parent: Some("a".into()),
        child_asks: vec![form],
        ..row("b", 2, Status::Blocked)
    }
}

#[gpui::test]
fn a_childs_refused_last_answer_survives_leaving_the_parent(cx: &mut TestAppContext) {
    let mut form = question("q", &["first", "last"]);
    let AskWhat::Questions { questions } = &mut form.what else {
        unreachable!()
    };
    questions[1].many = true;
    let mut scene = Scene::with(cx, Head::default());
    scene.write("parent draft");
    scene.rows(vec![child_form(form)], &[]);
    scene.frame(220);
    assert!(scene.sees("asks: first"));
    look_at_the_card();
    scene.press("option-0");
    scene.frame(220);
    assert!(scene.sees("asks: last"));
    look_at_the_card();
    scene.press("option-1");
    scene.press("next");
    let to = scene.last.get();
    let expected = Answer::Chosen(BTreeMap::from([
        ("first".into(), vec!["red".into()]),
        ("last".into(), vec!["blue".into()]),
    ]));
    assert_eq!(scene.answers(), std::slice::from_ref(&expected));
    scene.go(Page::New);
    scene.write("another draft");
    scene.hear(vec![Word::News(News::Reply {
        to,
        error: Some(Refusal::NotReceived),
    })]);
    assert_eq!(scene.field(), "another draft");
    scene.go(Page::Chat("a".into()));
    assert_eq!(scene.field(), "parent draft");
    scene.frame(220);
    assert!(scene.sees("asks: last"));
    scene.press("next");
    assert!(scene.answers().is_empty());
    look_at_the_card();
    scene.press("next");
    assert_eq!(scene.answers(), [expected]);
    assert_eq!(scene.field(), "parent draft");
}

#[gpui::test]
fn withdrawing_a_child_form_clears_its_progress_before_the_same_id_returns(
    cx: &mut TestAppContext,
) {
    let child = child_form(question("q", &["first", "last"]));
    let update = |row| {
        Word::News(News::Rows {
            revision: [0; 2],
            rows: vec![row],
            gone: vec![],
        })
    };
    for (case, away) in [
        ("withdrawn", true),
        ("turn", true),
        ("owner", true),
        ("changed", true),
        ("withdrawn", false),
    ] {
        let mut scene = Scene::with(cx, Head::default());
        scene.rows(vec![child.clone()], &[]);
        scene.frame(220);
        look_at_the_card();
        scene.press("option-0");
        scene.frame(220);
        assert!(scene.sees("asks: last"));
        look_at_the_card();
        scene.press("option-1");
        let to = scene.last.get();
        assert_eq!(scene.answers().len(), 1);
        if away {
            scene.go(Page::New);
            scene.write("another draft");
        }
        let mut replaced = child.clone();
        match case {
            "turn" => replaced.turn += 1,
            "owner" => replaced.parent = Some("c".into()),
            "changed" => replaced.child_asks = vec![question("q", &["changed", "last"])],
            _ => replaced.child_asks.clear(),
        }
        // A withdrawal and a new question can arrive in one draw.
        scene.hear(vec![
            update(replaced),
            update(child.clone()),
            Word::News(News::Reply {
                to,
                error: Some(Refusal::NotWaiting),
            }),
        ]);
        if away {
            assert_eq!(scene.field(), "another draft");
            scene.go(Page::Chat("a".into()));
        }
        scene.frame(220);
        assert!(scene.sees("asks: first"), "{case} away={away}");
        assert!(scene.answers().is_empty());
    }
}

#[gpui::test]
fn a_child_card_and_the_childs_own_page_keep_separate_answers(cx: &mut TestAppContext) {
    let form = question("q", &["first", "last"]);
    let mut scene = Scene::with(cx, Head::default());
    scene.write("parent draft");
    scene.rows(vec![child_form(form.clone())], &[]);
    scene.frame(220);
    look_at_the_card();
    scene.press("option-0");
    assert!(scene.sees("asks: last"));
    scene.frame(220);
    scene.press("child-words");
    scene.tell("b", blocked(vec![form]));
    assert!(scene.sees("asks: first"));
    assert_eq!(scene.field(), "");
    scene.frame(220);
    scene.write("in b");
    scene.press("send");
    assert!(scene.sees("asks: last"));
    scene.write("child draft");
    scene.go(Page::Chat("a".into()));
    assert!(scene.sees("asks: last"));
    assert_eq!(scene.field(), "parent draft");
    scene.frame(220);
    look_at_the_card();
    scene.press("option-1");
    let expected = Answer::Chosen(BTreeMap::from([
        ("first".into(), vec!["red".into()]),
        ("last".into(), vec!["blue".into()]),
    ]));
    assert!(scene.asked().iter().any(|r| matches!(r, Request::Answer {
        chat, ask, answer
    } if chat == "b" && ask == "q" && answer == &expected)));
    no(&mut scene, Refusal::NotReceived);
    scene.go(Page::Chat("b".into()));
    assert_eq!(scene.field(), "child draft");
    scene.keys("enter");
    assert_eq!(
        scene.answers(),
        [Answer::Chosen(BTreeMap::from([
            ("first".into(), vec!["in b".into()]),
            ("last".into(), vec!["child draft".into()]),
        ]))]
    );
}

#[gpui::test]
fn a_late_refusal_never_fills_a_replacement_question_or_overwrites_a_saved_draft(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::with(cx, Head::default());
    scene.write("kept");
    scene.press("attach");
    scene
        .cx
        .simulate_path_prompt_response(|_| Some(vec!["/w/shop/cart.rs".into()]));
    scene.cx.run_until_parked();
    scene.press("park-draft");
    update(&mut scene, blocked(vec![question("q", &["first", "last"])]));
    scene.keys("cmd-l");
    scene.write("first answer");
    scene.keys("enter");
    scene.write("old answer");
    scene.keys("enter");
    let to = scene.last.get();
    assert_eq!(scene.answers().len(), 1);
    scene.go(Page::New);
    update(&mut scene, blocked(vec![question("q", &["other"])]));
    scene.go(Page::Chat("a".into()));
    assert!(scene.sees("asks: other"));
    scene.write("fresh answer");
    scene.hear(vec![Word::News(News::Reply {
        to,
        error: Some(Refusal::NotWaiting),
    })]);
    assert_eq!(scene.field(), "fresh answer");
    assert!(scene.model(|m| m.notice().is_some_and(|n| n.body.contains("set aside"))));
    assert!(!scene.asked().iter().any(|r| matches!(
        r,
        Request::Answer { .. } | Request::AnswerFiles { .. } | Request::Send { .. }
    )));
    scene.keys("enter");
    assert_eq!(
        scene.answers(),
        [Answer::Chosen(BTreeMap::from([(
            "other".into(),
            vec!["fresh answer".into()]
        ),]))]
    );
    update(&mut scene, Head::default());
    scene.frame(220);
    scene.press("park-draft");
    assert_eq!(scene.field(), "kept");
    assert!(scene.sees("file: cart.rs"));
    scene.press("park-draft");
    assert_eq!(scene.field(), "old answer");
    assert!(!scene.sees("file: cart.rs"));
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn a_refusal_after_withdrawal_cannot_supply_words_to_the_next_question(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, blocked(vec![question("q", &["first"])]));
    scene.write("previous answer");
    scene.keys("enter");
    let to = scene.last.get();
    assert_eq!(scene.answers().len(), 1);
    update(&mut scene, Head::default());
    scene.hear(vec![Word::News(News::Reply {
        to,
        error: Some(Refusal::NotWaiting),
    })]);
    update(&mut scene, blocked(vec![question("q", &["next"])]));
    assert!(scene.field().is_empty());
    scene.keys("enter");
    assert!(scene.answers().is_empty());
    update(&mut scene, Head::default());
    scene.frame(240);
    scene.press("park-draft");
    assert_eq!(scene.field(), "previous answer");
}

#[gpui::test]
fn a_button_after_refusal_cannot_give_the_previous_words_to_a_new_question(
    cx: &mut TestAppContext,
) {
    for permission in [true, false] {
        let form = |id| {
            if permission {
                leave(id)
            } else {
                question(id, &["first"])
            }
        };
        let mut scene = Scene::with(cx, blocked(vec![form("one")]));
        scene.write("private reply");
        scene.keys("enter");
        assert_eq!(scene.answers().len(), 1);
        no(&mut scene, Refusal::NotReceived);
        assert_eq!(scene.field(), "private reply");
        look_at_the_card();
        scene.press(if permission { "allow" } else { "option-0" });
        let expected = if permission {
            Answer::Allow
        } else {
            Answer::Chosen(BTreeMap::from([("first".into(), vec!["red".into()])]))
        };
        assert_eq!(scene.answers(), [expected]);
        update(&mut scene, blocked(vec![form("two")]));
        scene.keys("enter");
        assert!(scene.answers().is_empty());
        assert_eq!(scene.field(), "");
        update(&mut scene, Head::default());
        scene.frame(240);
        scene.press("park-draft");
        assert_eq!(scene.field(), "private reply");
    }
}

#[gpui::test]
fn restarting_with_a_returned_answer_keeps_only_an_explicitly_recoverable_draft(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("window.json");
    let rows = || vec![row("a", 1, Status::Blocked)];
    let mut scene = Scene::new(cx, Some(path.clone()), rows());
    scene.go(Page::Chat("a".into()));
    scene.tell(
        "a",
        blocked(vec![question("old", &["first", "sensitive question"])]),
    );
    scene.write("a previous choice");
    scene.keys("enter");
    scene.write("private reply");
    scene.keys("enter");
    assert_eq!(scene.answers().len(), 1);
    no(&mut scene, Refusal::NotReceived);
    scene.write(" revised");
    assert_eq!(scene.field(), "private reply revised");
    scene.pass(450);
    drop(scene);
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(!saved.contains("sensitive question") && !saved.contains("a previous choice"));
    assert_eq!(saved.matches("private reply revised").count(), 1);
    let mut next = Scene::new(cx, Some(path), rows());
    next.tell(
        "a",
        blocked(vec![question("new", &["first", "sensitive question"])]),
    );
    assert!(next.field().is_empty());
    next.keys("enter");
    assert!(next.answers().is_empty());
    update(&mut next, Head::default());
    next.frame(240);
    next.press("park-draft");
    assert_eq!(next.field(), "private reply revised");
}

#[gpui::test]
fn attaching_a_file_cannot_turn_a_refused_answer_into_an_answer_to_someone_else(
    cx: &mut TestAppContext,
) {
    for remove in [false, true] {
        let mut scene = Scene::with(cx, blocked(vec![leave("one")]));
        scene.write("first explanation");
        scene.keys("enter");
        assert_eq!(scene.answers().len(), 1);
        no(&mut scene, Refusal::NotReceived);
        scene.press("attach");
        scene
            .cx
            .simulate_path_prompt_response(|_| Some(vec!["/w/shop/cart.md".into()]));
        scene.cx.run_until_parked();
        assert!(scene.sees("file: cart.md"));
        if remove {
            scene.press("off-0");
        }
        update(&mut scene, blocked(vec![leave("two")]));
        assert!(scene.field().is_empty());
        assert!(!scene.sees("file: cart.md"));
        scene.keys("cmd-l enter");
        assert!(scene.answers().is_empty());
        update(&mut scene, Head::default());
        scene.frame(240);
        scene.press("park-draft");
        assert_eq!(scene.field(), "first explanation");
        assert_eq!(scene.sees("file: cart.md"), !remove);
    }
}

#[gpui::test]
fn switching_the_recipient_keeps_a_refused_answer_out_of_the_new_message(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, blocked(vec![leave("one")]));
    scene.write("old explanation");
    scene.keys("enter");
    assert_eq!(scene.answers().len(), 1);
    no(&mut scene, Refusal::NotReceived);
    scene.press("agent");
    scene.press("line-1");
    assert_eq!(scene.field(), "");
    assert!(!scene.sees("park-draft"));
    scene.write("review this");
    scene.keys("enter");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Pass { next, message, .. }
        if next.agent == "codex" && message.text == "review this"))
    );
}

#[gpui::test]
fn deleting_the_returned_answer_releases_the_field_for_independent_words(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, blocked(vec![leave("one")]));
    scene.write("old explanation");
    scene.keys("enter");
    no(&mut scene, Refusal::NotReceived);
    assert_eq!(scene.field(), "old explanation");
    scene.keys("cmd-a backspace");
    scene.write("new draft");
    update(&mut scene, Head::default());
    scene.frame(240);
    assert_eq!(scene.field(), "new draft");
    scene.press("park-draft");
    assert_eq!(scene.field(), "");
    scene.press("park-draft");
    assert_eq!(scene.field(), "new draft");
}

#[gpui::test]
fn refused_last_answers_stay_with_each_live_form_when_switching_chats(cx: &mut TestAppContext) {
    let rows = vec![
        row("a", 1, Status::Blocked),
        row("b", 2, Status::Blocked),
        row("site", 3, Status::Idle),
    ];
    let mut scene = Scene::new(cx, None, rows.clone());
    let head = blocked(vec![question("q", &["first", "city"])]);
    let replies = [("a", "red", "Paris"), ("b", "blue", "Rome")];
    for (chat, first, last) in replies {
        scene.go(Page::Chat(chat.into()));
        scene.tell(chat, head.clone());
        scene.write(first);
        scene.keys("enter");
        scene.write(last);
        scene.keys("enter");
        if chat == "a" {
            scene.hear(vec![
                Word::Away("offline".into()),
                Word::Here,
                Word::News(News::Rows {
                    revision: [0; 2],
                    rows: rows.clone(),
                    gone: vec![],
                }),
            ]);
            scene.tell(chat, head.clone());
        }
        no(&mut scene, Refusal::NotReceived);
        assert_eq!(scene.field(), last);
        assert_eq!(scene.answers().len(), 1);
    }
    scene.go(Page::Chat("site".into()));
    scene.tell("site", Head::default());
    scene.write("Site invoice");
    for (chat, first, last) in replies {
        scene.go(Page::Chat(chat.into()));
        scene.tell(chat, head.clone());
        assert!(scene.sees("asks: city"));
        assert_eq!(scene.field(), last);
        scene.keys("enter");
        assert_eq!(
            scene.answers(),
            [Answer::Chosen(BTreeMap::from([
                ("first".into(), vec![first.into()]),
                ("city".into(), vec![last.into()]),
            ]))]
        );
    }
    scene.go(Page::Chat("site".into()));
    assert_eq!(scene.field(), "Site invoice");
}

#[gpui::test]
fn returned_words_never_seed_an_identical_question_after_an_inactive_watch(
    cx: &mut TestAppContext,
) {
    for left_before_refusal in [true, false] {
        let mut scene = Scene::with(cx, blocked(vec![question("old", &["first"])]));
        scene.write("private reply");
        scene.keys("enter");
        let to = scene.last.get();
        assert_eq!(scene.answers().len(), 1);
        if left_before_refusal {
            scene.go(Page::New);
            scene.write("different chat");
        }
        scene.hear(vec![Word::News(News::Reply {
            to,
            error: Some(Refusal::NotReceived),
        })]);
        if left_before_refusal {
            assert_eq!(scene.field(), "different chat");
            scene.go(Page::Chat("a".into()));
        } else {
            assert_eq!(scene.field(), "private reply");
            scene.write(" revised");
        }
        scene.tell("a", blocked(vec![question("new", &["first"])]));
        assert!(scene.field().is_empty());
        update(&mut scene, Head::default());
        scene.frame(240);
        scene.press("park-draft");
        let expected = if left_before_refusal {
            "private reply"
        } else {
            "private reply revised"
        };
        assert_eq!(scene.field(), expected);
        assert!(scene.answers().is_empty());
    }
}

#[gpui::test]
fn returning_to_the_same_question_restores_only_an_unoccupied_field(cx: &mut TestAppContext) {
    for revised in [false, true] {
        let mut scene = Scene::with(cx, blocked(vec![question("q", &["first", "last"])]));
        scene.write("earlier");
        scene.keys("enter");
        scene.write("original");
        scene.keys("enter");
        let to = scene.last.get();
        assert_eq!(scene.answers().len(), 1);
        scene.go(Page::New);
        scene.write("another draft");
        scene.go(Page::Chat("a".into()));
        assert!(scene.sees("asks: last"));
        if revised {
            scene.write("revised");
        }
        scene.hear(vec![Word::News(News::Reply {
            to,
            error: Some(Refusal::NotReceived),
        })]);
        let expected = if revised { "revised" } else { "original" };
        assert_eq!(scene.field(), expected);
        assert!(scene.answers().is_empty());
        scene.keys("enter");
        assert_eq!(
            scene.answers(),
            [Answer::Chosen(BTreeMap::from([
                ("first".into(), vec!["earlier".into()]),
                ("last".into(), vec![expected.into()]),
            ]))]
        );
        update(&mut scene, Head::default());
        scene.frame(220);
        assert_eq!(scene.sees("park-draft"), revised);
        if revised {
            scene.press("park-draft");
            assert_eq!(scene.field(), "original");
        }
        scene.go(Page::New);
        assert_eq!(scene.field(), "another draft");
    }
}

#[gpui::test]
fn a_pending_child_answer_keeps_only_the_page_that_submitted_it(cx: &mut TestAppContext) {
    let form = question("q", &["first", "last"]);
    let mut scene = Scene::with(cx, Head::default());
    scene.rows(vec![child_form(form.clone())], &[]);
    scene.frame(220);
    look_at_the_card();
    scene.press("option-0");
    scene.frame(220);
    look_at_the_card();
    scene.press("option-1");
    let to = scene.last.get();
    let submitted = scene.answers();
    assert_eq!(submitted.len(), 1);
    let parent = scene.model(|m| m.here().unwrap().feed.downgrade());
    scene.go(Page::Chat("b".into()));
    scene.tell("b", blocked(vec![form]));
    let child = scene.model(|m| m.here().unwrap().feed.downgrade());
    for (n, chat) in ["c", "d", "e", "f", "g", "h", "i"].into_iter().enumerate() {
        scene.rows(vec![row(chat, 3 + n as u64, Status::Idle)], &[]);
        scene.go(Page::Chat(chat.into()));
        scene.tell(chat, Head::default());
    }
    let dropped: Vec<_> = scene
        .asked()
        .into_iter()
        .filter_map(|r| match r {
            Request::Unwatch { chat } => Some(chat),
            _ => None,
        })
        .collect();
    assert_eq!(dropped, ["a", "b", "c", "d", "e", "f", "g", "h"]);
    assert!(parent.upgrade().is_some());
    assert!(child.upgrade().is_none());
    scene.hear(vec![Word::News(News::Reply {
        to,
        error: Some(Refusal::NotReceived),
    })]);
    scene.go(Page::Chat("a".into()));
    scene.frame(220);
    assert!(scene.sees("asks: last"));
    look_at_the_card();
    scene.press("option-1");
    assert_eq!(scene.answers(), submitted);
}

#[gpui::test]
fn a_refused_last_answer_keeps_the_earlier_answers_and_ticks(cx: &mut TestAppContext) {
    let mut form = question("q", &["first", "last"]);
    let AskWhat::Questions { questions } = &mut form.what else {
        unreachable!()
    };
    questions[1].many = true;
    let mut scene = Scene::with(cx, blocked(vec![form]));
    look_at_the_card();
    scene.press("option-0");
    scene.frame(220);
    assert!(scene.sees("asked: 2 of 2"));
    look_at_the_card();
    scene.press("next");
    assert!(scene.answers().is_empty());
    scene.press("option-1");
    scene.write("green");
    scene.press("send");
    let expected = Answer::Chosen(BTreeMap::from([
        ("first".into(), vec!["red".into()]),
        ("last".into(), vec!["blue".into(), "green".into()]),
    ]));
    assert_eq!(scene.answers(), std::slice::from_ref(&expected));
    assert_eq!(scene.field(), "");
    assert!(scene.sees("asks: last"));
    scene.press("next");
    scene.press("send");
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Answer { .. } | Request::Stop { .. }))
    );
    no(&mut scene, Refusal::InUse);
    assert!(scene.sees("asks: last"));
    assert_eq!(scene.field(), "green");
    scene.press("send");
    assert_eq!(scene.answers(), [expected]);
}

#[gpui::test]
fn two_chats_with_the_same_question_id_never_share_an_answer(cx: &mut TestAppContext) {
    let rows = ["a", "b"].map(|id| row(id, 1, Status::Blocked));
    let mut scene = Scene::new(cx, None, rows.into());
    let head = blocked(vec![question("q", &["first", "last"])]);
    for chat in ["b", "a"] {
        scene.go(Page::Chat(chat.into()));
        scene.tell(chat, head.clone());
    }
    scene.write("only in a");
    scene.press("send");
    assert!(scene.sees("asks: last"));
    scene.press("row-b");
    assert!(scene.sees("asks: first"));
    scene.press("option-1");
    assert!(scene.answers().is_empty());
    scene.write("only in b");
    scene.press("send");
    scene.write("green");
    scene.press("send");
    let options = BTreeMap::from([
        ("first".into(), vec!["only in b".into()]),
        ("last".into(), vec!["green".into()]),
    ]);
    assert_eq!(scene.answers(), [Answer::Chosen(options)]);
}

#[gpui::test]
fn a_send_refused_as_the_question_changes_keeps_the_draft_and_the_new_card(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::with(cx, Head::default());
    scene.cx.update(|_, cx| cx.set_reduce_motion(false));
    scene.frame(220);
    scene.write("check the order");
    scene.press("send");
    assert_eq!(scene.sent(), [("check the order".into(), false)]);
    let id = scene.last.get();
    update(&mut scene, blocked(vec![leave("1")]));
    scene.frame(55);
    scene.write("second line");
    let mut elsewhere = row("a", 1, Status::Idle);
    elsewhere.live = Some(Live {
        app: "cli".into(),
        ..Live::default()
    });
    scene.rows(vec![elsewhere], &[]);
    scene.hear(vec![Word::News(News::Reply {
        to: id,
        error: Some(Refusal::InUse),
    })]);
    update(&mut scene, blocked(vec![question("2", &["which?"])]));
    let height = |s: &mut Scene, id| f32::from(s.cx.debug_bounds(id).unwrap().size.height);
    scene.frame(40);
    let issue = height(&mut scene, "dock-issue");
    let away = height(&mut scene, "dock-away");
    scene.frame(200);
    assert!(issue > 0. && issue < height(&mut scene, "dock-issue"));
    assert!(away > 0. && away < height(&mut scene, "dock-away"));
    assert!(scene.sees("away-copy") && scene.sees("field-issue") && scene.sees("asks: which?"));
    assert_eq!(scene.field(), "check the order\n\nsecond line");
    let old = scene.cx.debug_bounds("away-copy").unwrap().center();
    scene.rows(vec![row("a", 1, Status::Blocked)], &[]);
    scene.frame(20);
    assert!(scene.sees("dock-away") && !scene.sees("away-copy"));
    scene.cx.simulate_click(old, Modifiers::default());
    scene.cx.run_until_parked();
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Copy { .. } | Request::Answer { .. }))
    );
    scene.frame(220);
    assert!(!scene.sees("dock-away"));
    assert_eq!(scene.field(), "check the order\n\nsecond line");
    update(&mut scene, Head::default());
    scene.rows(vec![row("a", 1, Status::Idle)], &[]);
    scene.press("send");
    assert_eq!(
        scene.sent(),
        [("check the order\n\nsecond line".into(), false)]
    );
    assert!(!scene.sees("field-issue"));
    scene.frame(220);
    assert!(!scene.sees("dock-card") && !scene.sees("dock-issue"));
}

#[gpui::test]
fn the_closing_card_only_keeps_its_paint(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, blocked(vec![leave("1")]));
    scene.cx.update(|_, cx| cx.set_reduce_motion(false));
    scene.frame(220);
    let at = scene.cx.debug_bounds("allow").unwrap();
    let button = |s: &mut Scene| {
        s.cx.update(|w, _| {
            let size = at.size.scale(w.scale_factor());
            w.painted_quads().into_iter().find(|q| {
                (q.bounds.size.height.0 - size.height.0).abs() <= 1.
                    && (q.bounds.size.width.0 - size.width.0).abs() <= 1.
                    && (q.bounds.left().0 - at.left().scale(w.scale_factor()).0).abs() <= 1.
            })
        })
    };
    let active = button(&mut scene).expect("a painted permission button");
    update(&mut scene, Head::default());
    assert!(!scene.sees("allow"));
    let first = button(&mut scene).expect("the closing card keeps its contents");
    assert_eq!(first.bounds, active.bounds);
    scene.frame(5);
    let second = button(&mut scene).expect("the card is folding");
    assert!(second.bounds.top() > first.bounds.top());
    assert_ne!(second.background, first.background);
    scene.cx.simulate_click(at.center(), Modifiers::default());
    scene.cx.run_until_parked();
    assert!(scene.answers().is_empty());
    scene.cx.update(|w, _| w.set_scale_factor(1.5));
    scene.frame(1);
    assert!(button(&mut scene).is_none());
    scene.cx.update(|w, _| w.set_scale_factor(1.));
    scene.frame(1);
    assert!(button(&mut scene).is_none());
    scene.frame(210);
    assert!(!scene.sees("dock-card") && button(&mut scene).is_none());
}

#[gpui::test]
fn the_second_click_of_a_reply_cannot_stop_the_following_turn(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, blocked(vec![leave("1")]));
    scene.write("try again");
    scene.press("send");
    assert_eq!(scene.answers(), [Answer::Deny("try again".into())]);
    scene.hear(vec![Word::News(News::Reply {
        to: scene.last.get(),
        error: None,
    })]);
    scene.rows(vec![row("a", 1, Status::Working)], &[]);
    update(
        &mut scene,
        Head {
            status: Status::Working,
            ..Default::default()
        },
    );
    let position = scene.cx.debug_bounds("send").unwrap().center();
    scene.cx.simulate_event(gpui::MouseDownEvent {
        position,
        button: gpui::MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    scene.cx.simulate_event(gpui::MouseUpEvent {
        position,
        button: gpui::MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    scene.cx.run_until_parked();
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Stop { .. }))
    );
    scene.press("send");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Stop { .. }))
    );
}

#[gpui::test]
fn the_next_question_starts_at_the_top_even_after_scrolling(cx: &mut TestAppContext) {
    let mut form = question("q", &["first", "second"]);
    let AskWhat::Questions { questions } = &mut form.what else {
        unreachable!()
    };
    for q in questions.iter_mut() {
        q.header = "Colour".into();
        q.many = true;
        q.options = (0..20)
            .map(|i| Choice {
                label: format!("Shade {i}"),
                about: format!("Sample {i}"),
            })
            .collect();
    }
    let mut scene = Scene::with(cx, blocked(vec![form]));
    let top = |s: &mut Scene| s.cx.debug_bounds("option-0").unwrap().top();
    let area = scene.cx.debug_bounds("asked").unwrap();
    let first = top(&mut scene);
    assert!(scene.sees("asked: Colour · 1 of 2") && scene.sees("asked: Sample 0"));
    look_at_the_card();
    scene.press("option-0");
    scene.cx.simulate_event(gpui::ScrollEvent {
        position: area.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-8000.))),
        ..Default::default()
    });
    scene.cx.run_until_parked();
    assert!(top(&mut scene) < area.top());
    scene.press("option-19");
    scene.press("next");
    scene.frame(220);
    assert!(scene.sees("asked: Colour · 2 of 2"));
    assert_eq!(top(&mut scene), first);
    look_at_the_card();
    scene.press("option-1");
    scene.press("next");
    assert_eq!(
        scene.answers(),
        [Answer::Chosen(BTreeMap::from([
            ("first".into(), vec!["Shade 0".into(), "Shade 19".into()]),
            ("second".into(), vec!["Shade 1".into()]),
        ]))]
    );
}

#[gpui::test]
fn the_ask_in_front_stays_then_the_parent_precedes_other_subagents(cx: &mut TestAppContext) {
    let subagent = |id: &str| Ask {
        from: Some(format!("job-{id}")),
        ..question(id, &[id])
    };
    let mut scene = Scene::with(cx, blocked(vec![subagent("one")]));
    let waiting = vec![subagent("two"), leave("parent")];
    let mut all = waiting.clone();
    all.push(subagent("one"));
    update(&mut scene, blocked(all));
    assert!(scene.sees("asks: one") && scene.sees("asked: A subagent"));
    assert!(scene.sees("asks: and more: 2"));
    look_at_the_card();
    scene.press("option-0");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Answer{chat,ask,..} if chat=="a" && ask=="one"))
    );
    update(&mut scene, blocked(waiting));
    assert!(scene.sees("asks: Run this command?") && !scene.sees("asked: A subagent"));
    scene.frame(200);
    look_at_the_card();
    scene.press("deny");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Answer{chat,ask,..} if chat=="a" && ask=="parent"))
    );
    update(&mut scene, blocked(vec![subagent("two")]));
    assert!(scene.sees("asks: two"));
}

#[gpui::test]
fn always_lists_each_rule_and_its_scope_before_it_is_given(cx: &mut TestAppContext) {
    let mut permission = leave("p");
    let AskWhat::Leave { always, .. } = &mut permission.what else {
        unreachable!()
    };
    *always = Some(vec![
        Grant {
            what: Granted::Rule("Read(src)".into()),
            span: Span::Session,
        },
        Grant {
            what: Granted::Folder("shop".into()),
            span: Span::Project,
        },
        Grant {
            what: Granted::Tool("Search".into()),
            span: Span::ProjectForAll,
        },
        Grant {
            what: Granted::Same,
            span: Span::Everywhere,
        },
    ]);
    let mut scene = Scene::with(cx, blocked(vec![permission]));
    for label in [
        "asked: Always: Read(src), until the session ends",
        "asked: Always: the folder shop, in this project",
        "asked: Always: any call of Search, in this project, for everyone",
        "asked: Always: the same rights, in all projects",
    ] {
        assert!(scene.sees(label), "{label}");
    }
    look_at_the_card();
    scene.press("always");
    assert_eq!(scene.answers(), [Answer::Always]);
}

#[gpui::test]
fn wider_rights_are_named_including_ones_the_window_does_not_know(cx: &mut TestAppContext) {
    let rights = AskWhat::Rights {
        why: "Check the price".into(),
        rights: vec![
            Right::Network,
            Right::Read("/w/shop".into()),
            Right::Write("/w/shop/out".into()),
            Right::Other("device".into()),
        ],
    };
    let mut scene = Scene::with(cx, blocked(vec![ask("rights", rights)]));
    for label in [
        "asked: Check the price",
        "asked: The network",
        "asked: Read: /w/shop",
        "asked: Write: /w/shop/out",
        "asked: device",
        "allow",
        "always",
        "deny",
    ] {
        assert!(scene.sees(label), "{label}");
    }
    look_at_the_card();
    scene.press("always");
    assert_eq!(scene.answers(), [Answer::Always]);
}

#[gpui::test]
fn the_question_and_checked_answers_change_in_the_accessibility_tree(cx: &mut TestAppContext) {
    let mut ask = question("q", &["first", "second"]);
    let AskWhat::Questions { questions } = &mut ask.what else {
        unreachable!()
    };
    questions[1].many = true;
    let mut scene = Scene::with(cx, blocked(vec![ask]));
    scene.adapter(true);
    assert_eq!(scene.control("first")["aria"]["role"], "Heading");
    assert_eq!(scene.control("blue")["aria"]["role"], "RadioButton");
    look_at_the_card();
    scene.spoken_click("blue");
    assert_eq!(scene.control("second")["aria"]["role"], "Heading");
    look_at_the_card();
    assert_eq!(scene.control("red")["aria"]["role"], "CheckBox");
    scene.spoken_click("red");
    assert_eq!(scene.control("red")["aria"]["toggled"], "True");
    scene.press("option-0");
    assert_eq!(scene.control("red")["aria"]["toggled"], "False");
}
