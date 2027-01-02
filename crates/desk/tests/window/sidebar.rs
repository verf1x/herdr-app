use super::*;

fn work(scene: &Scene) -> (u64, u64, [usize; 2]) {
    scene.shell.read_with(&scene.cx, |s, cx| s.sidebar_work(cx))
}

fn tree(cx: &mut TestAppContext, count: usize) -> Scene {
    let rows = (0..count)
        .map(|n| {
            let mut r = row(&format!("c{n}"), (count - n) as Time, Status::Idle);
            r.session = Some(format!("s{n}"));
            r
        })
        .collect();
    let mut scene = Scene::new(cx, None, rows);
    let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene.cx.update(|_, cx| {
        model.update(cx, |m, cx| {
            m.change_list(
                |desk| {
                    let list = &mut desk.kept.list;
                    list.shape = ready()
                        .into_iter()
                        .find(|r| r.id == "tree")
                        .unwrap()
                        .of(list.shape);
                    list.shape.few = 0;
                    list.shape.nest_two = true;
                    list.shape.words = true;
                    list.unfold("/w/shop", true, false);
                },
                cx,
            )
        });
    });
    scene.frame(240);
    scene
}

#[gpui::test]
fn a_thousand_sessions_share_one_layout_while_the_wheel_moves(cx: &mut TestAppContext) {
    let mut scene = tree(cx, 1_000);
    assert_eq!(scene.desk(|d| d.list().order().len()), 1_000);
    let (draws, layouts, [count, _]) = work(&scene);
    assert!((5..60).contains(&count), "{count}");
    assert!(scene.sees("row-c0") && !scene.sees("row-c999"));
    let at = scene.cx.debug_bounds("row-c2").unwrap().center();
    for amount in [-100_000., 100_000.] {
        scene.cx.simulate_event(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(amount))),
            ..Default::default()
        });
        scene.cx.run_until_parked();
        let (paint, groups, [visible, _]) = work(&scene);
        assert!(
            paint > draws && (5..60).contains(&visible),
            "{paint} {draws} {visible}"
        );
        assert_eq!(layouts, groups);
        assert_eq!(scene.sees("row-c999"), amount < 0.);
        assert_eq!(scene.sees("row-c0"), amount > 0.);
    }
    scene.press("row-c2");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("c2".into()));
    scene.press("project-/w/shop");
    scene.frame(250);
    assert!(!scene.sees("row-c2"));
    assert!(work(&scene).1 > layouts);
    scene.press("project-/w/shop");
    scene.frame(250);
    assert!(scene.sees("row-c2"));
}

#[gpui::test]
fn context_and_unseen_words_leave_the_sidebar_alone(cx: &mut TestAppContext) {
    let mut scene = tree(cx, 8);
    scene.press("row-c0");
    let mut first = scene.desk(|d| d.rows()[0].clone());
    first.status = Status::Working;
    scene.rows(vec![first.clone()], &[]);
    scene.tell(
        "c0",
        Head {
            status: Status::Working,
            ..Head::default()
        },
    );
    scene.frame(250);
    let before = work(&scene);
    for n in 1..=5 {
        let head = Head {
            status: Status::Working,
            context: Some((n, 1000)),
            ..Head::default()
        };
        let update = Update {
            head: Some(head),
            ..Default::default()
        };
        scene.hear(vec![Word::News(News::Update {
            chat: "c0".into(),
            update: Box::new(update),
        })]);
        first.line = format!("working {n}");
        first.turn += 1;
        scene.rows(vec![first.clone()], &[]);
    }
    assert_eq!(
        scene.model(|m| m.here().unwrap().head.context),
        Some((5, 1000))
    );
    assert_eq!(work(&scene), before);
    first.title = Title::Words("New title".into());
    scene.rows(vec![first.clone()], &[]);
    let titled = work(&scene);
    assert!(titled.0 > before.0);
    assert_eq!(titled.1, before.1);
    first.status = Status::Blocked;
    scene.rows(vec![first.clone()], &[]);
    let blocked = work(&scene);
    assert!(blocked.1 > titled.1);
    first.line = "Allow?".into();
    scene.rows(vec![first.clone()], &[]);
    let asked = work(&scene);
    assert!(asked.0 > blocked.0);
    assert_eq!(asked.1, blocked.1);
    first.status = Status::Idle;
    first.unread = true;
    first.ended = Ended::Done;
    scene.rows(vec![first], &[]);
    assert!(work(&scene).1 > asked.1);
}

#[gpui::test]
fn the_clock_of_work_and_jobs_ticks_once_a_second_only_on_screen(cx: &mut TestAppContext) {
    for jobs in [false, true] {
        let head = if jobs {
            Head {
                jobs: vec![field::job("a", true)],
                ..Default::default()
            }
        } else {
            Head {
                status: Status::Working,
                ..Default::default()
            }
        };
        let mut scene = Scene::new(cx, None, vec![row("a", 1, head.status)]);
        scene.go(Page::Chat("a".into()));
        scene.hear(vec![Word::News(News::Chat {
            chat: "a".into(),
            start: 0,
            items: vec![back::text("answer", "Shop")],
            head: Box::new(head),
        })]);
        scene.frame(240);
        let feed = scene.model(|m| m.here().unwrap().feed.clone());
        let count = scene.cx.update(|_, cx| {
            cx.new(|cx| {
                cx.observe(&feed, |n: &mut usize, _, _| *n += 1).detach();
                0
            })
        });
        let ticks = |s: &Scene| count.read_with(&s.cx, |n, _| *n);
        let initial = ticks(&scene);
        // The first frame above already advanced the clock by 240 ms.
        scene.pass(759);
        assert_eq!(ticks(&scene), initial);
        scene.pass(1);
        assert_eq!(ticks(&scene), initial + 1);
        scene.pass(999);
        assert_eq!(ticks(&scene), initial + 1);
        scene.pass(1);
        assert_eq!(ticks(&scene), initial + 2);
        scene.press("new-thread");
        scene.frame(300);
        let left = ticks(&scene);
        scene.pass(2_000);
        assert_eq!(ticks(&scene), left);
        scene.press("row-a");
        scene.frame(300);
        let back = ticks(&scene);
        scene.pass(1_000);
        assert_eq!(ticks(&scene), back + 1);
        scene.tell("a", Head::default());
        scene.frame(300);
        let idle = ticks(&scene);
        scene.pass(2_000);
        assert_eq!(ticks(&scene), idle);
    }
}

#[gpui::test]
fn only_a_second_line_that_shows_words_needs_a_new_question(cx: &mut TestAppContext) {
    let mut scene = tree(cx, 12);
    let mut first = scene.desk(|d| d.rows()[0].clone());
    first.status = Status::Blocked;
    scene.rows(vec![first.clone()], &[]);
    let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    for (two, words) in [(true, false), (false, true), (true, true)] {
        scene.cx.update(|_, cx| {
            model.update(cx, |m, cx| {
                m.change_list(
                    |desk| {
                        let shape = &mut desk.kept.list.shape;
                        shape.nest_two = two;
                        shape.words = words;
                    },
                    cx,
                )
            });
        });
        scene.frame(240);
        let before = work(&scene);
        first.line.push('?');
        scene.rows(vec![first.clone()], &[]);
        let after = work(&scene);
        assert_eq!(after.0 > before.0, two && words);
        assert_eq!(after.1, before.1);
    }
    scene.press_right("row-c0");
    assert!(scene.sees("line-0"));
    scene.keys("down escape");
    assert!(!scene.sees("line-0"));
}

#[gpui::test]
fn the_sidebar_divider_keeps_the_grab_point_at_each_zoom(cx: &mut TestAppContext) {
    use gpui::{MouseButton, point, px, size};

    let rows = (0..40)
        .map(|n| row(&format!("c{n}"), n, Status::Idle))
        .collect();
    let mut scene = Scene::new(cx, None, rows);
    let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene.cx.simulate_resize(size(px(1200.), px(900.)));
    scene.cx.update(|_, cx| {
        model.update(cx, |m, cx| {
            m.change_list(
                |desk| {
                    let shape = &mut desk.kept.list.shape;
                    *shape = ready()[4].of(*shape);
                    shape.all_threads = true;
                    desk.kept.list.share = 0.5;
                },
                cx,
            )
        });
    });
    let left = MouseButton::Left;
    for zoom in [1., 1.5] {
        scene.cx.update(|w, cx| w.set_content_zoom(zoom, cx));
        scene.frame(240);
        for (offset, delta) in [(0., -30.), (-4., 60.), (4., -30.)] {
            let at = scene.cx.debug_bounds("pull").unwrap().center();
            let pointer = |dy| point(at.x, at.y + px(offset + dy)).map(|p| p * zoom);
            scene
                .cx
                .simulate_mouse_down(pointer(0.), left, Modifiers::default());
            for dy in [delta / 2., delta] {
                scene
                    .cx
                    .simulate_mouse_move(pointer(dy), Some(left), Modifiers::default());
            }
            scene
                .cx
                .simulate_mouse_up(pointer(delta), left, Modifiers::default());
            scene.frame(30);
            let now = scene.cx.debug_bounds("pull").unwrap().center();
            let moved = f32::from(now.y - at.y);
            assert!((moved - delta).abs() <= 1., "{zoom} {offset} {moved}");
        }
    }
}
