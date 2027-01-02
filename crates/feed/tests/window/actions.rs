//! Steps and late updates under a pointer in the same window.
use super::*;

#[path = "actions/logs.rs"]
mod logs;

fn working(cx: &mut TestAppContext, items: Vec<Item>) -> Scene {
    let mut scene = Scene::new(cx, Path::new("/w/shop"), items);
    scene.head(Head {
        status: Status::Working,
        ..Default::default()
    });
    scene
}

#[gpui::test]
fn a_live_run_keeps_one_header_and_shows_failed_steps_only_inside(cx: &mut TestAppContext) {
    let call = |n: usize, cmd: &str, state| {
        let mut action = step(run(cmd), state);
        if state == StepState::Failed {
            action.out = "missing cart".into();
        } else if n == 5 && state == StepState::Done {
            action.act = Act::Run {
                command: cmd.into(),
                about: "Verify cart".into(),
            };
        }
        item(&format!("cmd-{n}"), Body::Step(action))
    };
    let mut scene = working(
        cx,
        vec![said("u", "check"), call(1, "bun test", StepState::Failed)],
    );
    assert!(scene.sees("command: bun test") && !scene.sees("steps: 1 step"));
    let mut header_top = None;
    for n in 2..=4 {
        scene.hear(Update {
            items: vec![(n, call(n, &format!("check {n}"), StepState::Done))],
            ..Default::default()
        });
        let name = format!("line: check {n}");
        let at = scene.cx.debug_bounds(name.leak()).unwrap().top();
        assert_eq!(*header_top.get_or_insert(at), at);
        assert!(scene.sees(&format!("steps: {n} steps")));
        assert!(!scene.sees("failure: 1 failure") && !scene.sees("command: bun test"));
    }
    let mut back = step(run("serve"), StepState::Runs);
    back.back = true;
    scene.hear(Update {
        items: vec![
            (5, call(5, "bun test", StepState::Runs)),
            (6, item("back", Body::Step(back))),
        ],
        ..Default::default()
    });
    let top = scene.cx.debug_bounds("line: Run tests").unwrap().top();
    assert_eq!(header_top, Some(top));
    assert!(scene.sees("steps: 6 steps") && !scene.sees("failure: 1 failure"));
    scene.hear(Update {
        items: vec![
            (5, call(5, "bun test", StepState::Done)),
            (7, text("end", "Finished")),
        ],
        ..Default::default()
    });
    assert!(scene.sees("line: 6 commands") && !scene.sees("steps: 6 steps"));
    assert!(!scene.sees("failure: Retry passed") && !scene.sees("tail: failed"));
    scene.click("line: 6 commands");
    assert!(scene.sees("tail: failed") && scene.sees("line: check 2"));
    scene.click("line: Run tests");
    assert!(scene.sees("step-output"));
    scene.click("copy-output-cmd-1");
    assert_eq!(scene.copied(), "missing cart");
    scene.click("line: 6 commands");
    assert!(!scene.sees("line: check 2") && !scene.sees("tail: failed"));
}

#[gpui::test]
fn a_finished_turn_keeps_its_failed_read_inside_the_steps(cx: &mut TestAppContext) {
    let mut read = step(
        Act::Read {
            path: "lost.txt".into(),
        },
        StepState::Failed,
    );
    read.out = "not found".into();
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![
            said("u", "check"),
            item("lost", Body::Step(read)),
            item(
                "first",
                Body::Step(step(run("cargo test"), StepState::Failed)),
            ),
            item("next", Body::Step(step(run("cargo test"), StepState::Done))),
            over(text("a", "One problem remains.")),
        ],
    );
    assert!(!scene.sees("step-output") && !scene.sees("failure: 2 failures"));
    scene.click("worked: Worked for 2m 5s");
    scene.click("line: 2 commands, 1 file read");
    assert!(scene.sees("tail: failed"));
    scene.click("line: Read lost.txt");
    assert!(scene.sees("line: Read lost.txt") && scene.sees("step-output"));
    scene.click("copy-output-lost");
    assert_eq!(scene.copied(), "not found");
    scene.click("line: Read lost.txt");
    assert!(!scene.sees("step-output") && scene.heard.take().is_empty());
}

#[gpui::test]
fn a_step_keeps_its_full_command_and_output_in_separate_scrolling_panes(cx: &mut TestAppContext) {
    let command = (0..100).map(|i| format!("echo {i}\n")).collect::<String>();
    let output = (0..100).map(|i| format!("{i}  \n")).collect::<String>();
    let mut task = step(run(&command), StepState::Done);
    task.out.clone_from(&output);
    let mut scene = working(
        cx,
        vec![
            said("u", "run"),
            item("cmd", Body::Step(task)),
            text("more", &"other paragraphs\n\n".repeat(120)),
        ],
    );
    scene.cx.update(|_, cx| {
        scene
            .feed
            .update(cx, |feed, cx| assert!(feed.show_step("cmd", cx)))
    });
    scene.rest();
    let offset = |scene: &Scene| {
        scene
            .feed
            .read_with(&scene.cx, |feed, _| feed.list().logical_scroll_top())
    };
    let top = offset(&scene);
    for (name, body, copy, value) in [
        ("log-command", "step-command", "copy-command-cmd", command),
        ("log-output", "step-output", "copy-output-cmd", output),
    ] {
        let pane = scene.cx.debug_bounds(name).unwrap();
        assert!(
            (px(100.)..=px(240.)).contains(&pane.size.height),
            "{name} {pane:?}"
        );
        let original = scene.cx.debug_bounds(body).unwrap();
        assert!(original.size.height > pane.size.height);
        for amount in [-240., -5000., -60.] {
            scene.cx.simulate_event(gpui::ScrollEvent {
                position: pane.center(),
                delta: gpui::ScrollDelta::Pixels(point(px(0.), px(amount))),
                ..Default::default()
            });
            scene.rest();
            assert_eq!(offset(&scene), top, "{name} changed the main feed");
        }
        assert!(scene.cx.debug_bounds(body).unwrap().top() < original.top());
        scene.click(copy);
        assert_eq!(scene.copied(), value);
    }
}

#[gpui::test]
fn the_command_stays_open_for_the_last_result_after_its_clock_stops(cx: &mut TestAppContext) {
    let task = |state: StepState, output: &str| {
        let mut call = step(
            Act::Run {
                command: "shop test".into(),
                about: "Check cart".into(),
            },
            state,
        );
        call.out = output.into();
        item("c", Body::Step(call))
    };
    let mut scene = working(
        cx,
        vec![said("u", "run"), task(StepState::Runs, "First\nSecond\n")],
    );
    assert!(scene.sees("news: Second"));
    scene.click("line: Check cart");
    assert!(scene.sees("step-output"));
    scene.tell(task(StepState::Done, ""));
    assert!(!scene.sees("news: Second") && !scene.sees("step-output"));
    scene.tell(task(StepState::Done, "cart passed"));
    assert!(scene.sees("step-output") && scene.sees("line: Check cart"));
    scene.click("line: Check cart");
    assert!(!scene.sees("step-output"));
    scene.tell(task(StepState::Stopped, ""));
    assert!(scene.sees("tail: stopped"));
}

#[gpui::test]
fn a_question_explains_each_choice_and_a_plan_omits_the_acknowledgement(cx: &mut TestAppContext) {
    let mut ask = step(
        Act::Ask {
            questions: vec!["Which?".into(), "Size?".into()],
            answers: vec![
                ("Size?".into(), "Large".into()),
                ("Which?".into(), "Blue".into()),
            ],
        },
        StepState::Done,
    );
    ask.out = "the raw response".into();
    let mut plan = step(Act::plan("# Send\n\nCheck **cart**"), StepState::Done);
    plan.out = "accepted".into();
    let mut scene = working(
        cx,
        vec![
            said("u", "plan"),
            item("q", Body::Step(ask)),
            item("p", Body::Step(plan)),
        ],
    );
    assert!(scene.sees("plan-detail") && !scene.sees("step-output"));
    scene.click("line: Questions: 2");
    assert!(scene.sees("answers: Which?\n→ Blue\n\nSize?\n→ Large"));
    assert!(!scene.sees("step-output"));
    scene.click("line: Plan");
    assert!(!scene.sees("plan-detail"));
}

#[gpui::test]
fn a_change_has_one_heading_per_file_and_only_shows_extra_output_for_errors(
    cx: &mut TestAppContext,
) {
    let change = |state| {
        let mut call = step(Act::Write { path: "a".into() }, state);
        call.edits = vec![Edit::of("a", "", "one"), Edit::of("b", "old", "new")];
        call.out = "details".into();
        item("c", Body::Step(call))
    };
    let mut scene = working(cx, vec![said("u", "update"), change(StepState::Done)]);
    let row = "line: Edited files: 2";
    assert!(scene.sees("tail: +2") && scene.sees("tail: −1"));
    scene.click(row);
    for path in ["a", "b"] {
        assert!(scene.sees(&format!("edit-file: {path}")));
    }
    assert!(!scene.sees("step-output"));
    scene.tell(change(StepState::Failed));
    assert!(scene.sees("step-output") && scene.sees("tail: failed"));
    scene.click("open-file");
    assert!(
        matches!(&scene.heard.take()[..],[FeedEvent::Open(place)] if place.path.ends_with("/a")||place.path=="a")
    );
}

#[gpui::test]
fn a_folded_image_and_the_eighth_picture_of_a_tool_can_be_opened(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..8)
        .map(|i| {
            let path = dir.path().join(format!("{i}.png"));
            image::RgbaImage::from_pixel(32, 32, image::Rgba([0, 60, 90 + i, 255]))
                .save(&path)
                .unwrap();
            path.to_string_lossy().to_string()
        })
        .collect();
    let mut made = step(
        Act::Picture {
            prompt: String::new(),
        },
        StepState::Done,
    );
    made.pictures = paths[..1].to_vec();
    let mut scene = Scene::new(
        cx,
        dir.path(),
        vec![
            said("u", "draw"),
            item("p", Body::Step(made)),
            over(text("a", "done")),
        ],
    );
    assert!(!scene.sees("line: Picture"));
    scene.click("shot-0");
    assert!(scene.sees("large-picture"));
    scene.click("large-close");
    let mut tool = step(
        Act::Other {
            name: "shop · sample".into(),
            input: String::new(),
        },
        StepState::Done,
    );
    tool.pictures = paths;
    scene.tell(item("p", Body::Step(tool)));
    scene.click("worked: Worked for 2m 5s");
    scene.click("line: shop · sample");
    assert!(!scene.sees("says: No output"));
    assert!(!scene.sees("step-frame"));
    scene.click("shot-7");
    assert!(scene.sees("picture: 8 of 8"));
    scene.click("large-left");
    assert!(scene.sees("picture: 7 of 8"));
}

#[gpui::test]
fn narrow_code_wraps_without_changing_the_tabs_or_wide_letters_on_copy(cx: &mut TestAppContext) {
    let source = "\tlet price = shop.price() + total + extra + expenses + delivery + shipping;\nlet 漢 = 1;\nlet цена = 2;";
    let answer = text("a", &format!("```rust\n{source}\n```"));
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![answer]);
    let height = |s: &Scene| {
        s.feed.read_with(&s.cx, |f, _| {
            f.list().bounds_for_item(0).unwrap().size.height
        })
    };
    let before = height(&scene);
    scene.cx.simulate_resize(gpui::size(px(390.), px(600.)));
    scene.rest();
    assert!(height(&scene) > before);
    scene.click("copy-a-code-8");
    assert_eq!(scene.copied(), source);
}

#[gpui::test]
fn more_work_after_a_finished_answer_has_its_own_footer(cx: &mut TestAppContext) {
    let acted = |id: &str| item(id, Body::Step(step(run(id), StepState::Done)));
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![said("u", "check"), acted("check"), over(text("a", "One."))],
    );
    assert!(scene.sees("copy-u-answer"));
    scene.hear(Update {
        items: vec![(3, acted("verify"))],
        head: Some(Head {
            status: Status::Working,
            ..Default::default()
        }),
        ..Default::default()
    });
    assert!(scene.sees("copy-u-answer"));
    assert!(scene.sees("line: verify") && !scene.sees("line: check"));
    scene.hear(Update {
        items: vec![(4, over(text("b", "Two.")))],
        head: Some(Head::default()),
        ..Default::default()
    });
    assert!(!scene.sees("line: verify"));
    scene.click("copy-u-answer");
    assert_eq!(scene.copied(), "One.");
    scene.click("copy-verify-answer");
    assert_eq!(scene.copied(), "Two.");
}

#[gpui::test]
fn a_process_that_stops_names_the_agent_and_its_last_words(cx: &mut TestAppContext) {
    let fault = |message: &str| {
        item(
            "exit",
            Body::Error(Problem {
                why: Why::Gone,
                text: message.into(),
            }),
        )
    };
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![said("u", "go"), fault("")]);
    assert!(scene.sees("fault: Claude Code has exited"));
    scene.tell(fault("missing command"));
    assert!(scene.sees("fault: Claude Code has exited – missing command"));
    scene.tell(fault("first line\nsecond line"));
    assert!(scene.sees("fault: Claude Code has exited. Hover to see the details"));
    scene.click("again: Try again");
    assert!(matches!(scene.heard.take().as_slice(),[FeedEvent::Again{text,..}] if text=="go"));
}

#[gpui::test]
fn picture_controls_wheel_and_pinch_stay_in_the_selected_image(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let picture = image::RgbaImage::from_pixel(350, 240, image::Rgba([36, 98, 152, 255]));
    for name in ["front.png", "back.png"] {
        picture.save(dir.path().join(name)).unwrap();
    }
    let mut scene = Scene::new(
        cx,
        dir.path(),
        vec![text("a", "![one](front.png) ![two](back.png)")],
    );
    scene.click("shot-0");
    assert!(scene.sees("picture: 100%"));
    scene.click("picture-plus");
    assert!(scene.sees("picture: 125%"));
    scene.click("picture-minus");
    assert!(scene.sees("picture: 100%"));
    let position = scene.cx.debug_bounds("large-picture").unwrap().center();
    scene.cx.simulate_event(gpui::PinchEvent {
        position,
        delta: 0.5,
        ..Default::default()
    });
    scene.rest();
    assert!(scene.sees("picture: 150%"));
    scene.cx.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(90.))),
        modifiers: Modifiers {
            platform: true,
            ..Default::default()
        },
        ..Default::default()
    });
    scene.rest();
    assert!(scene.sees("picture: 247%"));
    scene.click("picture-actual");
    assert!(scene.sees("picture: 100%"));
    scene.click("picture-plus");
    scene.click("large-right");
    assert!(scene.sees("picture: 100%") && scene.sees("picture: 2 of 2"));
    scene.click("large-picture");
    assert!(scene.sees("picture: 200%"));
    scene.click("large-picture");
    assert!(scene.sees("picture: 100%"));
    scene.click("large-close");
    assert!(scene.sees("shot-0") && !scene.sees("zoom-frame"));
}

#[gpui::test]
fn picture_thumbnails_show_tools_only_on_hover_and_copy_keeps_the_gallery_open(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let make = |file: &str, w, h| {
        let path = dir.path().join(file);
        image::RgbaImage::from_pixel(w, h, image::Rgba([6, 7, 8, 90]))
            .save(&path)
            .unwrap();
        path.to_string_lossy().into_owned()
    };
    let big = make("shop.png", 180, 122);
    let tiny = make("small.png", 79, 41);
    let mut scene = Scene::new(
        cx,
        dir.path(),
        vec![text("a", "![big](shop.png) ![tiny](small.png)")],
    );
    let first = scene.cx.debug_bounds("shot-0").unwrap().center();
    let second = scene.cx.debug_bounds("shot-1").unwrap().center();
    scene
        .cx
        .simulate_mouse_move(second, None, Modifiers::default());
    scene.rest();
    assert!(!scene.sees("shot-copy-1") && !scene.sees("shot-copy-0"));
    scene
        .cx
        .simulate_mouse_move(first, None, Modifiers::default());
    scene.rest();
    scene.click("shot-copy-0");
    assert_eq!(
        scene.heard.take(),
        [FeedEvent::Picture(big.clone(), feed::PictureAction::Copy)]
    );
    assert!(!scene.sees("picture"));
    scene.click("shot-download-0");
    assert_eq!(
        scene.heard.take(),
        [FeedEvent::Picture(
            big.clone(),
            feed::PictureAction::Download
        )]
    );
    scene
        .cx
        .simulate_mouse_down(second, gpui::MouseButton::Right, Modifiers::default());
    scene
        .cx
        .simulate_mouse_up(second, gpui::MouseButton::Right, Modifiers::default());
    scene.rest();
    assert!(
        matches!(&scene.heard.take()[..],[FeedEvent::LinkMenu(_,feed::places::Leads::File(p),None)] if p.path==tiny)
    );
    scene.click("shot-0");
    scene.cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-c"
    } else {
        "ctrl-c"
    });
    scene.rest();
    assert_eq!(
        scene.heard.take(),
        [FeedEvent::Picture(big, feed::PictureAction::Copy)]
    );
    scene.click("large-right");
    scene.click("large-copy");
    assert_eq!(
        scene.heard.take(),
        [FeedEvent::Picture(tiny.clone(), feed::PictureAction::Copy)]
    );
    scene.click("large-download");
    assert_eq!(
        scene.heard.take(),
        [FeedEvent::Picture(
            tiny.clone(),
            feed::PictureAction::Download
        )]
    );
    scene.click("large-more");
    assert!(
        matches!(&scene.heard.take()[..],[FeedEvent::Picture(p,feed::PictureAction::Menu(_))] if p==&tiny)
    );
    assert!(scene.sees("picture: 2 of 2"));
}

#[gpui::test]
fn selection_keeps_the_reply_and_its_steps_in_place_through_the_last_update(
    cx: &mut TestAppContext,
) {
    for finish in ["over", "idle", "user", "snapshot"] {
        let mut items = vec![
            said("u", "run"),
            item("cmd", Body::Step(step(run("check"), StepState::Done))),
            text("a", "One two.\n\nThree four."),
        ];
        let mut scene = working(cx, items.clone());
        let follows = |scene: &Scene| {
            scene
                .feed
                .read_with(&scene.cx, |f, _| f.list().is_following_tail())
        };
        assert!(follows(&scene));
        let copy = scene.select((2, 4.), (3, 5.), 2);
        assert_eq!(copy, "One two.\n\nThree");
        assert!(!follows(&scene), "{finish}");
        let at = scene.cx.debug_bounds("line: check").unwrap().top();
        let reply = over(items[2].clone());
        match finish {
            "over" => scene.hear(Update {
                items: vec![(2, reply)],
                ..Default::default()
            }),
            "idle" => scene.head(Head::default()),
            "user" => scene.hear(Update {
                items: vec![(3, said("v", "again"))],
                ..Default::default()
            }),
            _ => {
                items[2] = reply;
                scene.feed.update(&mut scene.cx, |f, cx| {
                    f.on_screen(false, cx);
                    f.reconnect(items, &Head::default(), cx);
                    f.on_screen(true, cx);
                });
                scene.rest();
            }
        }
        assert_eq!(
            scene.cx.debug_bounds("line: check").unwrap().top(),
            at,
            "{finish}"
        );
        assert!(!follows(&scene));
        let selected = scene.cx.update(gpui_base::TextSelection::selected_text);
        assert_eq!(selected.trim_end(), copy, "{finish}");
        let held = scene.feed.read_with(&scene.cx, |f, _| f.rows().get(4).part);
        assert_eq!(held, feed::Part::Worked { open: true }, "{finish}");
        scene.head(Head::default());
        assert!(scene.sees("line: check"));
        scene.cx.simulate_event(gpui::ScrollEvent {
            position: point(px(300.), px(180.)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-20.))),
            ..Default::default()
        });
        scene.rest();
        assert!(
            follows(&scene),
            "{finish}: scrolling to the bottom should resume follow mode"
        );
    }
}

#[gpui::test]
fn opening_a_step_even_on_a_short_page_pauses_until_a_downward_gesture(cx: &mut TestAppContext) {
    let mut scene = working(
        cx,
        vec![
            said("u", "start"),
            item("cmd", Body::Step(step(run("check"), StepState::Done))),
        ],
    );
    let follows = |scene: &Scene| {
        scene
            .feed
            .read_with(&scene.cx, |f, _| f.list().is_following_tail())
    };
    scene.click("line: check");
    assert!(!follows(&scene));
    let y = scene.cx.debug_bounds("line: check").unwrap().top();
    scene.hear(Update {
        items: vec![(2, text("reply", &"new paragraph\n\n".repeat(75)))],
        ..Default::default()
    });
    assert!(scene.sees("to-end"));
    scene.hear(Update {
        items: vec![(2, over(text("reply", &"new paragraph\n\n".repeat(75))))],
        ..Default::default()
    });
    assert_eq!(scene.cx.debug_bounds("line: check").unwrap().top(), y);
    assert!(scene.sees("step-command"));
    scene.click("to-end");
    assert!(follows(&scene));
}

#[gpui::test]
fn streaming_redraws_only_the_nearby_rows_of_a_long_conversation(cx: &mut TestAppContext) {
    for count in [100, 1_000, 5_000] {
        let mut items: Vec<_> = (0..count)
            .flat_map(|i| {
                [
                    said(&format!("u{i}"), "Check cart"),
                    over(text(&format!("r{i}"), "Ready.")),
                ]
            })
            .collect();
        let place = items.len() + 1;
        items.push(said("last", "continue"));
        items.push(text("reply", "I am"));
        let mut scene = working(cx, items);
        let draws = |scene: &Scene| scene.feed.read_with(&scene.cx, |f, _| f.rows_drawn());
        let before = draws(&scene);
        scene.hear(Update {
            grown: vec![Grown {
                place,
                more: " here".into(),
            }],
            ..Default::default()
        });
        let measured = draws(&scene) - before;
        assert!(
            measured > 0 && measured < 100,
            "{count} turns, {measured} row views"
        );
        scene.feed.read_with(&scene.cx, |f, _| {
            assert_eq!(f.rows().words(place).unwrap().all(), "I am here");
            assert!(f.list().is_following_tail());
            assert!(f.list().logical_scroll_top().item_ix > count * 2);
        });
    }
}

#[gpui::test]
fn the_clicked_header_below_the_first_paragraph_keeps_its_inset(cx: &mut TestAppContext) {
    let paragraph = |i| text(&format!("part{i}"), "A paragraph to read.");
    let mut items: Vec<_> = (0..20).map(paragraph).collect();
    items.extend((0..3).map(|i| {
        item(
            &format!("step{i}"),
            Body::Step(step(run("check"), StepState::Done)),
        )
    }));
    items.extend((20..100).map(paragraph));
    let mut scene = working(cx, items);
    scene.feed.update(&mut scene.cx, |f, cx| {
        f.list().scroll_to(gpui::ListOffset {
            item_ix: 16,
            offset_in_item: px(7.),
        });
        cx.notify();
    });
    scene.rest();
    let label = "line: 3 commands";
    let header = scene.cx.debug_bounds(label).unwrap().top();
    assert!(header > px(12.));
    let top = |s: &Scene| {
        s.feed
            .read_with(&s.cx, |f, _| f.list().logical_scroll_top())
    };
    let first = top(&scene);
    assert_eq!(first.offset_in_item, px(7.));
    for open in [true, false, true] {
        scene.click(label);
        assert_eq!(scene.sees("line: check"), open);
        assert_eq!(scene.cx.debug_bounds(label).unwrap().top(), header);
        assert_eq!(top(&scene), first);
    }
}

#[gpui::test]
fn a_run_split_across_pages_keeps_one_header_and_its_inset_on_return(cx: &mut TestAppContext) {
    let call = |i: usize| {
        item(
            &format!("step{i}"),
            Body::Step(step(run(&format!("check {i}")), StepState::Done)),
        )
    };
    let mut tail: Vec<_> = (50..56).map(call).collect();
    tail.push(text("answer", &"Long reply.\n\n".repeat(90)));
    let mut scene = Scene::new(cx, Path::new("/w/shop"), vec![]);
    let status = Head {
        status: Status::Working,
        ..Default::default()
    };
    scene.feed.update(&mut scene.cx, |f, cx| {
        f.rewatch(50, tail.clone(), &status, cx)
    });
    scene.rest();
    scene.feed.update(&mut scene.cx, |f, cx| {
        f.list().scroll_to(gpui::ListOffset {
            item_ix: 0,
            offset_in_item: px(3.),
        });
        cx.notify();
    });
    scene.rest();
    scene.click("line: 6 commands");
    let header = scene.cx.debug_bounds("line: 6 commands").unwrap().top();
    assert_eq!(header, px(-3.));
    let mut earlier = vec![said("u", "check")];
    earlier.extend((1..50).map(call));
    scene.feed.update(&mut scene.cx, |f, cx| {
        assert!(f.older(0, earlier.clone(), cx))
    });
    scene.rest();
    let check = |s: &mut Scene| {
        assert_eq!(
            s.cx.debug_bounds("line: 55 commands").unwrap().top(),
            header
        );
        assert!(s.sees("line: check 1"));
        s.feed.read_with(&s.cx, |f, _| {
            let at = f.list().logical_scroll_top();
            assert_eq!((at.item_ix, at.offset_in_item), (1, px(3.)));
            let headers = (0..f.rows().len())
                .filter(|&i| matches!(f.rows().get(i).part, feed::Part::Group { .. }));
            assert_eq!(headers.count(), 1);
            assert!(!f.list().is_following_tail());
        });
    };
    check(&mut scene);
    earlier.extend(tail);
    scene.feed.update(&mut scene.cx, |f, cx| {
        f.on_screen(false, cx);
        f.rewatch(0, earlier, &Head::default(), cx);
        f.on_screen(true, cx);
    });
    scene.rest();
    check(&mut scene);
}

#[gpui::test]
fn a_command_with_edits_keeps_the_command_name_and_its_saved_output(cx: &mut TestAppContext) {
    let mut build = step(run("cargo build"), StepState::Done);
    build.edits = vec![Edit::of("a", "", "1"), Edit::of("b", "", "2")];
    build.out = "built\n".into();
    let mut scene = Scene::new(
        cx,
        Path::new("/w/shop"),
        vec![item("build", Body::Step(build))],
    );
    assert!(scene.sees("command: cargo build"));
    scene.click("line: Build project");
    for path in ["a", "b"] {
        assert!(scene.sees(&format!("edit-file: {path}")));
    }
    scene.click("copy-command-build");
    assert_eq!(scene.copied(), "cargo build");
    scene.click("copy-output-build");
    assert_eq!(scene.copied(), "built\n");
}

#[gpui::test]
fn the_released_selection_ends_before_later_words_in_the_same_paragraph(cx: &mut TestAppContext) {
    for (from, to, start, visible) in [
        ((1, -8.), (1, 200.), "Read cart.", "Read cart."),
        ((1, 200.), (1, -8.), "**Касса** 🛍️", "Касса 🛍️"),
        ((1, -8.), (2, 200.), "One.\n\nTwo.", "One.\n\nTwo."),
    ] {
        let mut scene = working(cx, vec![said("u", "review"), text("r", start)]);
        assert_eq!(scene.select(from, to, 1), visible);
        let mut source = start.to_string();
        for more in [" Another sentence.", " With **bold** words."] {
            source.push_str(more);
            scene.hear(Update {
                grown: vec![Grown {
                    place: 1,
                    more: more.into(),
                }],
                ..Update::default()
            });
            let copy = scene.cx.update(gpui_base::TextSelection::selected_text);
            assert_eq!(copy.trim_end(), visible);
            assert_eq!(scene.copies_at(to.0), [visible, &source]);
        }
        let end = from.0.max(to.0);
        let copy = scene.select((1, -8.), (end, 500.), 1);
        assert_eq!(
            copy,
            format!("{visible} Another sentence. With bold words.")
        );
    }
}

#[gpui::test]
fn appending_to_a_selected_word_does_not_change_the_copy_or_a_new_drag(cx: &mut TestAppContext) {
    let mut scene = working(cx, vec![said("u", "review"), text("r", "cart")]);
    assert_eq!(scene.select((1, 10.), (1, 10.), 2), "cart");
    scene.hear(Update {
        grown: vec![Grown {
            place: 1,
            more: "ography".into(),
        }],
        ..Update::default()
    });
    let copy = scene.cx.update(gpui_base::TextSelection::selected_text);
    assert_eq!(copy.trim_end(), "cart");
    assert_eq!(scene.select((1, 10.), (1, 10.), 2), "cartography");
    scene.hear(Update {
        items: vec![(1, text("r", "Replaced."))],
        ..Update::default()
    });
    assert!(
        scene
            .cx
            .update(gpui_base::TextSelection::selected_text)
            .is_empty()
    );
    assert_eq!(scene.select((1, -8.), (1, 200.), 1), "Replaced.");
}
