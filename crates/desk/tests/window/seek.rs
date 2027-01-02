//! The search in the conversation on the screen.

mod pages;

use super::*;

fn item(n: usize, body: Body) -> Item {
    Item {
        id: format!("i{n}"),
        at: 1,
        end: None,
        over: false,
        body,
    }
}

fn said(n: usize, text: &str) -> Item {
    let said = Said {
        transition: None,
        text: text.into(),
        files: vec![],
        mid: false,
        reached: Reached::Taken,
        turn: None,
    };
    item(n, Body::User(said))
}

/// A turn of three: a message, a command with this output, a long answer.
fn turn(n: usize, out: &str, last: &str) -> [Item; 3] {
    let mut step = Step::new(Act::Run {
        command: "npm test".into(),
        about: String::new(),
    });
    (step.state, step.out) = (StepState::Done, out.into());
    let text = format!("{}{last}", "A paragraph of the answer.\n\n".repeat(30));
    [
        said(n, "go on"),
        item(n + 1, Body::Step(step)),
        item(n + 2, Body::Text { text }),
    ]
}

/// Items 30 to 59 are here, the ones before are asked for.
fn scene(cx: &mut TestAppContext) -> Scene {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    scene.go(Page::Chat("a".into()));
    let items = (10..20).flat_map(|n| turn(n * 3, "twelve Passed", "The end."));
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 30,
        items: items.collect(),
        head: Box::default(),
    })]);
    scene.asked();
    scene
}

impl Scene {
    fn seek(&mut self, words: &str) {
        self.keys("cmd-f");
        self.write(words);
        self.cx.executor().advance_clock(Duration::from_millis(150));
        self.cx.run_until_parked();
        let mut asked = self.asked();
        asked.retain(|r| !matches!(r, Request::Changes { .. }));
        let look = Request::Look {
            chat: "a".into(),
            words: words.into(),
        };
        assert_eq!(asked, [look]);
    }

    fn found(&mut self, words: &str, places: &[usize]) {
        self.hear(vec![Word::News(News::Looked {
            chat: "a".into(),
            words: words.into(),
            places: places.into(),
        })]);
    }

    /// What stands at the top: its place and its part.
    fn top(&self) -> (usize, String) {
        self.shell.read_with(&self.cx, |s, cx| {
            let feed = s.model.read(cx).here().unwrap().feed.read(cx);
            let row = feed
                .list_row(feed.list().logical_scroll_top().item_ix)
                .expect("a content row");
            let words = match row.part {
                feed::Part::Words { piece, .. } => {
                    feed.rows().words(row.place).unwrap().text(piece).to_owned()
                }
                feed::Part::Detail { task: None } => "Detail".into(),
                part => panic!("unexpected part at the top: {part:?}"),
            };
            (row.place, words)
        })
    }
}

#[gpui::test]
fn what_is_found_is_unfolded_and_brought_to_the_top(cx: &mut TestAppContext) {
    let mut scene = scene(cx);
    scene.seek("passed");
    // The newest first, out of the folded steps of its turn.
    scene.found("passed", &[31, 34, 55]);
    assert_eq!(scene.top(), (55, "Detail".into()));
    for (key, place) in [
        ("enter", 34),
        ("up", 31),
        ("enter", 55),
        ("down", 31),
        ("shift-enter", 34),
    ] {
        scene.keys(key);
        assert_eq!(scene.top(), (place, "Detail".into()), "{key}");
    }
    // Deep in a long answer it is the very paragraph.
    scene.keys("escape");
    scene.seek("the end");
    scene.found("the end", &[32]);
    assert_eq!(scene.top(), (32, "The end.".into()));
    assert_eq!(scene.asked(), []);
}

#[gpui::test]
fn earlier_items_come_for_what_is_found_in_them(cx: &mut TestAppContext) {
    let mut scene = scene(cx);
    scene.seek("Needle");
    // An answer to other words is late and no longer wanted.
    scene.found("Need", &[40]);
    scene.found("Needle", &[5]);
    let older = Request::Older {
        chat: "a".into(),
        before: 30,
        count: 45,
    };
    assert_eq!(scene.asked(), [older]);
    let items = (0..10).flat_map(|n| turn(n * 3, "ok", if n == 1 { "A needle." } else { "." }));
    scene.hear(vec![Word::News(News::Older {
        chat: "a".into(),
        start: 0,
        items: items.collect(),
    })]);
    assert_eq!(scene.top(), (5, "A needle.".into()));
}

#[gpui::test]
fn the_search_ends_with_escape_and_with_another_thread(cx: &mut TestAppContext) {
    let mut scene = scene(cx);
    scene.seek("x");
    scene.found("x", &[]);
    assert!(scene.sees("seek"));
    scene.keys("escape");
    assert!(!scene.sees("seek"));
    // The keyboard is in the field again.
    scene.write("hi");
    assert_eq!(scene.field(), "hi");
    scene.keys("cmd-f");
    assert!(scene.sees("seek"));
    scene.go(Page::New);
    assert!(!scene.sees("seek"));
}

/// The field has the keyboard all the while.
#[gpui::test]
fn selected_words_of_the_conversation_are_copied(cx: &mut TestAppContext) {
    let mut scene = scene(cx);
    scene.write("mine");
    let feed = scene.model(|m| m.here().unwrap().feed.clone());
    let bounds = feed.read_with(&scene.cx, |f, _| {
        let last = |n: &usize| {
            f.list_row(*n)
                .is_some_and(|row| matches!(row.part, feed::Part::Words { .. }))
        };
        let row = (0..f.list().item_count()).rev().find(last).unwrap();
        f.list().bounds_for_item(row).unwrap()
    });
    let y = bounds.top() + gpui::px(16.);
    let side = (bounds.size.width - gpui::px(feed::WIDTH)).max(gpui::px(0.)) / 2.;
    // Start in the gutter with a draft focused. Copy belongs to the feed.
    let from = bounds.left() + side + gpui::px(8.);
    let to = from + gpui::px(300.);
    let (left, none) = (gpui::MouseButton::Left, Modifiers::default());
    scene
        .cx
        .simulate_mouse_down(gpui::point(from, y), left, none);
    scene.cx.simulate_mouse_move(gpui::point(to, y), left, none);
    scene.cx.simulate_mouse_up(gpui::point(to, y), left, none);
    scene.cx.run_until_parked();
    scene.keys("cmd-c");
    let copied = scene.cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("The end."));
    let right = gpui::MouseButton::Right;
    let at = gpui::point(from + gpui::px(10.), y);
    scene.cx.simulate_mouse_down(at, right, none);
    scene.cx.simulate_mouse_up(at, right, none);
    scene.cx.run_until_parked();
    scene
        .cx
        .write_to_clipboard(gpui::ClipboardItem::new_string("cleared".into()));
    scene.press("line-0");
    assert_eq!(
        scene
            .cx
            .read_from_clipboard()
            .and_then(|c| c.text())
            .as_deref(),
        Some("The end.")
    );
    scene.write("!");
    assert_eq!(scene.field(), "mine!");
}

pub(super) fn turns(from: usize, to: usize) -> Vec<Item> {
    (from..to)
        .flat_map(|n| {
            let prompt = said(2 * n, &format!("Order {n}"));
            let mut answer = item(
                2 * n + 1,
                Body::Text {
                    text: format!("Delivery day {n}."),
                },
            );
            answer.over = true;
            [prompt, answer]
        })
        .collect()
}

pub(super) fn history(cx: &mut TestAppContext, from: usize, to: usize) -> Scene {
    let mut scene = Scene::three(cx);
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: from * 2,
        items: turns(from, to),
        head: Box::default(),
    })]);
    scene.frame(500);
    scene.asked();
    scene
}

fn first(scene: &Scene) -> usize {
    scene.shell.read_with(&scene.cx, |s, cx| {
        let feed = s.model.read(cx).here().unwrap().feed.read(cx);
        feed.list_row(0).or_else(|| feed.list_row(1)).unwrap().place
    })
}

fn wheel(scene: &mut Scene, delta: f32) {
    scene.cx.simulate_event(gpui::ScrollEvent {
        position: gpui::point(gpui::px(530.), gpui::px(250.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(delta))),
        ..Default::default()
    });
    scene.frame(40);
}

fn offset(scene: &Scene) -> gpui::ListOffset {
    scene.shell.read_with(&scene.cx, |s, cx| {
        s.model
            .read(cx)
            .here()
            .unwrap()
            .feed
            .read(cx)
            .list()
            .logical_scroll_top()
    })
}

fn beginning(scene: &mut Scene) {
    for _ in 0..60 {
        wheel(scene, 3500.);
        if offset(scene) == gpui::ListOffset::default() {
            return;
        }
    }
    panic!("the beginning was unreachable: {:?}", offset(scene))
}

#[gpui::test]
fn switching_tabs_keeps_the_thread_its_scroll_and_the_focused_draft(cx: &mut TestAppContext) {
    let mut scene = history(cx, 0, 40);
    beginning(&mut scene);
    wheel(&mut scene, -235.);
    scene.write("draft");
    let was = offset(&scene);
    let open = scene.model(|m| m.here().unwrap().feed.entity_id());
    let tabs = |scene: &mut Scene, names: &[&'static str]| {
        for &name in names {
            scene.press(name);
            scene.frame(200);
            assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
            assert_eq!(scene.model(|m| m.here().unwrap().feed.entity_id()), open);
            assert_eq!(offset(scene), was, "after {name}");
            assert_eq!(scene.field(), "draft");
        }
        assert_eq!(scene.desk(|d| d.kept.panel.tab), None);
        assert!(scene.sees("field: lit"));
    };
    assert!(
        !scene.sees("guest-task-kit")
            && !scene.sees("guest-skill-library")
            && !scene.sees("guest-wiki-kit")
    );
    tabs(&mut scene, &["files-tab", "changes-tab", "changes-tab"]);
    let panels = ["task-kit", "skill-library", "wiki-kit"];
    let guests = panels
        .into_iter()
        .map(|name| desk::Guest {
            id: name.into(),
            name: name.into(),
            title: name.into(),
            width: 410.,
            props: serde_json::Value::Null,
            icon: None,
        })
        .collect();
    scene.shell.update(&mut scene.cx, |shell, cx| {
        shell.install_guests(
            guests,
            Box::new(|_, _, cx| Ok(cx.new(|_| gpui::Empty).into())),
            cx,
        )
    });
    scene.frame(30);
    tabs(
        &mut scene,
        &[
            "guest-task-kit",
            "files-tab",
            "guest-wiki-kit",
            "changes-tab",
            "guest-skill-library",
            "guest-skill-library",
        ],
    );
    scene.write("!");
    assert_eq!(scene.field(), "draft!");
    assert!(!scene.asked().iter().any(|r| matches!(
        r,
        Request::Watch { .. } | Request::Unwatch { .. } | Request::Send { .. }
    )));
}

#[gpui::test]
fn returning_preserves_the_measured_paragraph_and_its_pixel_offset(cx: &mut TestAppContext) {
    let mut scene = history(cx, 0, 31);
    assert_eq!(first(&scene), 0);
    assert!(scene.sees("said-i60"));
    beginning(&mut scene);
    assert!(scene.sees("to-end"));
    assert!(scene.sees("said-i0"));
    assert!(!scene.sees("show-earlier"));
    wheel(&mut scene, -235.);
    let was = offset(&scene);
    assert!(was.item_ix > 0 && was.offset_in_item > gpui::px(0.));
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Older { .. } | Request::History { .. }))
    );
    let id = scene.model(|m| m.here().unwrap().feed.entity_id());
    scene.press("row-b");
    scene.tell("b", Head::default());
    scene.press("row-a");
    scene.frame(230);
    assert_eq!(id, scene.model(|m| m.here().unwrap().feed.entity_id()));
    assert_eq!(offset(&scene), was);
    assert!(scene.sees("to-end") && !scene.sees("said-i60"));
    scene.write("reply");
    assert_eq!(scene.field(), "reply");
    scene.press("to-end");
    assert!(scene.sees("said-i60"));
}

#[gpui::test]
fn scrolling_to_the_top_asks_once_and_preserves_the_message_on_legacy_hosts(
    cx: &mut TestAppContext,
) {
    let mut scene = history(cx, 100, 110);
    scene.adapter(true);
    beginning(&mut scene);
    let y = |s: &mut Scene| s.cx.debug_bounds("said-i200").unwrap().top();
    let before = y(&mut scene);
    scene.control("Loading…");
    wheel(&mut scene, 300.);
    let requests: Vec<_> = scene
        .asked()
        .into_iter()
        .filter(|r| matches!(r, Request::Older { .. }))
        .collect();
    assert_eq!(
        requests,
        [Request::Older {
            chat: "a".into(),
            before: 200,
            count: 200
        }]
    );
    scene.hear(vec![Word::News(News::Older {
        chat: "a".into(),
        start: 0,
        items: turns(0, 100),
    })]);
    scene.frame(180);
    assert_eq!(first(&scene), 0);
    assert!((y(&mut scene) - before).abs() < gpui::px(1.));
    assert!(!scene.sees("history-read"));
    scene.press("to-end");
    scene.frame(200);
    assert_eq!(first(&scene), 0);
    assert!(scene.sees("said-i218"));
}

#[gpui::test]
fn live_steps_keep_a_short_tail_filled_and_a_long_reconnect_draws_only_the_end(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::three(cx);
    scene.press("row-b");
    scene.press("row-a");
    scene
        .cx
        .simulate_resize(gpui::size(gpui::px(1350.), gpui::px(1140.)));
    let head = Head {
        status: Status::Working,
        ..Head::default()
    };
    let chat = |items| {
        Word::News(News::Chat {
            chat: "a".into(),
            start: 0,
            items,
            head: Box::new(head.clone()),
        })
    };
    let step = |n, count| {
        item(
            n,
            Body::Step(Step {
                state: StepState::Done,
                ..Step::new(Act::Run {
                    command: format!("check {count}"),
                    about: String::new(),
                })
            }),
        )
    };
    let mut items = turns(0, 1);
    items.push(said(2, "Review"));
    items.extend((3..38).map(|i| step(i, 1)));
    for i in 0..6 {
        items.push(item(
            items.len(),
            Body::Text {
                text: format!("Check {i}"),
            },
        ));
        items.push(step(items.len(), 1));
    }
    let last = items.len() - 1;
    scene.hear(vec![chat(items.clone())]);
    scene.frame(500);
    let review = scene.cx.debug_bounds("said-i2").unwrap();
    assert!(review.top() > gpui::px(44.));
    for count in 2..12 {
        items[last] = step(last, count);
        scene.hear(vec![Word::News(News::Update {
            chat: "a".into(),
            update: Box::new(Update {
                items: vec![(last, items[last].clone())],
                ..Default::default()
            }),
        })]);
        scene.frame(16);
        assert_eq!(scene.cx.debug_bounds("said-i2"), Some(review));
        assert!(!scene.sees("to-end"));
    }
    let work = |scene: &Scene| {
        scene.shell.read_with(&scene.cx, |s, cx| {
            let feed = s.model.read(cx).here().unwrap().feed.read(cx);
            (
                feed.rows_drawn(),
                feed.list().item_count(),
                feed.list().is_following_tail(),
            )
        })
    };
    let (before, displayed, _) = work(&scene);
    // A few additions grow the current page. A much larger gap only lays
    // out its visible end when following the reply.
    for i in last + 1..=last + 12 {
        items.push(item(
            i,
            Body::Text {
                text: format!("Next {i}"),
            },
        ));
        scene.hear(vec![Word::News(News::Update {
            chat: "a".into(),
            update: Box::new(Update {
                items: vec![(i, items[i].clone())],
                ..Default::default()
            }),
        })]);
        scene.frame(16);
    }
    let (_, grown, follows) = work(&scene);
    assert!(follows && grown > displayed);
    let last = last + 12;
    let start = work(&scene).0;
    assert!(start >= before);
    items.extend((last + 1..=last + 420).map(|i| {
        item(
            i,
            Body::Text {
                text: format!("Result {i}"),
            },
        )
    }));
    scene.hear(vec![Word::Away("again".into()), Word::Here, chat(items)]);
    scene.frame(16);
    let (after, total, tail) = work(&scene);
    assert!(tail && total >= 420, "tail {tail}, total {total}");
    assert!(after.saturating_sub(start) < 150, "built {start} → {after}");
    assert!(!scene.sees("said-i2"));
}

#[gpui::test]
fn updates_before_the_first_visible_turn_keep_the_page_bounded(cx: &mut TestAppContext) {
    let mut scene = history(cx, 0, 31);
    assert_eq!(first(&scene), 0);
    let mut early = turns(0, 1).pop().unwrap();
    early.body = Body::Text {
        text: "The day has changed.".into(),
    };
    let update = |update| {
        Word::News(News::Update {
            chat: "a".into(),
            update: Box::new(update),
        })
    };
    scene.hear(vec![update(Update {
        items: vec![(1, early)],
        ..Default::default()
    })]);
    scene.frame(120);
    assert_eq!(first(&scene), 0);
    assert!(scene.sees("said-i60"));
    scene.hear(vec![update(Update {
        cut: Some(24),
        ..Default::default()
    })]);
    scene.frame(200);
    assert_eq!(first(&scene), 0);
    assert!(scene.sees("said-i22"));
    scene.hear(vec![update(Update {
        cut: Some(0),
        ..Default::default()
    })]);
    scene.frame(120);
    assert!(scene.sees("blank: Write the first message"));
}

#[gpui::test]
fn a_search_match_above_the_shown_turns_is_revealed_from_memory(cx: &mut TestAppContext) {
    let mut scene = history(cx, 0, 22);
    scene.seek("Delivery day 3.");
    scene.found("Delivery day 3.", &[7]);
    scene.frame(150);
    assert_eq!(scene.top(), (7, "Delivery day 3.".to_owned()));
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Older { .. }))
    );
    scene.keys("escape");
    scene.press("to-end");
    scene.frame(60);
    assert_eq!(first(&scene), 0);
}

fn file_tail(cx: &mut TestAppContext, from: usize) -> Scene {
    let mut scene = Scene::three(cx);
    scene.hear(vec![Word::News(News::Chat {
        chat: "a".into(),
        start: 0,
        items: turns(from, 110),
        head: Box::new(Head {
            earlier: true,
            ..Head::default()
        }),
    })]);
    scene.frame(500);
    if from < 110 {
        scene.asked();
    }
    scene
}

fn counted() -> Word {
    Word::News(News::Counted {
        chat: "a".into(),
        added: 200,
    })
}

fn beginning_of_file() -> Word {
    Word::News(News::Older {
        chat: "a".into(),
        start: 0,
        items: turns(0, 100),
    })
}

#[gpui::test]
fn counting_the_file_preserves_the_visible_page_and_its_position(cx: &mut TestAppContext) {
    let mut scene = file_tail(cx, 100);
    scene.adapter(true);
    beginning(&mut scene);
    scene.control("Loading…");
    let y = |s: &mut Scene| s.cx.debug_bounds("said-i200").unwrap().top();
    let before = y(&mut scene);
    assert_eq!(
        scene.asked(),
        [Request::Older {
            chat: "a".into(),
            before: 0,
            count: 200
        }]
    );
    scene.hear(vec![counted()]);
    scene.frame(160);
    scene.control("Loading…");
    assert_eq!(first(&scene), 200);
    assert!((y(&mut scene) - before).abs() < gpui::px(1.));
    scene.hear(vec![beginning_of_file()]);
    scene.frame(160);
    assert_eq!(first(&scene), 0);
    assert!((y(&mut scene) - before).abs() < gpui::px(1.));
    assert!(!scene.sees("history-read"));
}

#[gpui::test]
fn a_search_in_the_file_uses_places_from_its_real_beginning(cx: &mut TestAppContext) {
    let mut scene = file_tail(cx, 100);
    scene.seek("Delivery day 3.");
    scene.hear(vec![counted()]);
    scene.found("Delivery day 3.", &[7]);
    assert_eq!(
        scene.asked(),
        [Request::Older {
            chat: "a".into(),
            before: 200,
            count: 200
        }]
    );
    scene.hear(vec![beginning_of_file()]);
    scene.frame(150);
    assert_eq!(scene.top(), (7, "Delivery day 3.".to_owned()));
    scene.keys("escape");
    scene.press("to-end");
    scene.frame(160);
    assert_eq!(first(&scene), 0);
    assert!(scene.sees("said-i218"));
}

#[gpui::test]
fn counting_after_a_switch_only_moves_the_original_thread(cx: &mut TestAppContext) {
    let mut scene = file_tail(cx, 100);
    beginning(&mut scene);
    scene.press("row-b");
    scene.tell("b", Head::default());
    scene.write("new order");
    scene.hear(vec![counted(), beginning_of_file()]);
    scene.frame(150);
    assert_eq!(scene.field(), "new order");
    assert!(!scene.sees("show-earlier"));
    scene.press("row-a");
    scene.frame(230);
    assert_eq!(first(&scene), 0);
    assert!(scene.sees("said-i200"));
}

#[gpui::test]
fn even_an_empty_tail_can_ask_for_the_preceding_record(cx: &mut TestAppContext) {
    let mut scene = file_tail(cx, 110);
    assert_eq!(
        scene
            .asked()
            .into_iter()
            .filter(|r| matches!(r, Request::Older { .. }))
            .collect::<Vec<_>>(),
        [Request::Older {
            chat: "a".into(),
            before: 0,
            count: 200
        }]
    );
    scene.hear(vec![counted(), beginning_of_file()]);
    scene.frame(160);
    assert_eq!(first(&scene), 0);
}

#[gpui::test]
fn the_search_waits_for_the_last_letter_then_counts_clicks_and_restores_the_field(
    cx: &mut TestAppContext,
) {
    let mut scene = history(cx, 0, 50);
    scene.write("kept");
    scene.adapter(true);
    scene.keys("cmd-f");
    scene.write("delivery");
    scene.pass(115);
    scene.write(" day");
    scene.pass(125);
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Look { .. }))
    );
    scene.pass(20);
    assert_eq!(
        scene.asked(),
        [Request::Look {
            chat: "a".into(),
            words: "delivery day".into()
        }]
    );
    scene.found("delivery day", &[1, 9, 47]);
    scene.frame(40);
    scene.control("1 of 3");
    assert_eq!(scene.top().0, 47);
    scene.press("seek-up");
    scene.control("2 of 3");
    assert_eq!(scene.top().0, 9);
    scene.press("seek-down");
    scene.press("seek-down");
    scene.control("3 of 3");
    assert_eq!(scene.top().0, 1);
    scene.keys("cmd-f");
    scene.write("not found");
    scene.pass(150);
    scene.found("not found", &[]);
    scene.frame(40);
    scene.control("None found");
    scene.press("seek-close");
    assert!(scene.sees("field: lit"));
    assert!(!scene.sees("seek"));
    scene.write("!");
    assert_eq!(scene.field(), "kept!");
}
