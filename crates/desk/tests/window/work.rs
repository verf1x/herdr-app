use super::*;

fn state(scene: &mut Scene, work: &Work) {
    scene.hear(vec![Word::News(News::Work(Box::new(work.clone())))]);
}

fn menu(scene: &mut Scene) {
    scene.press("limits-line");
    scene.frame(150);
    let _ = scene.asked();
}

#[gpui::test]
fn the_limits_menu_only_offers_supported_controls_and_changes_one_setting_at_a_time(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::with(cx, Head::default());
    scene.write("draft");
    menu(&mut scene);
    assert!(!scene.sees("work-awake") && !scene.sees("work-memory-512"));
    let mut work = Work {
        can_keep_awake: true,
        can_guard: true,
        ..Work::default()
    };
    state(&mut scene, &work);
    for (name, after) in [
        (
            "work-awake",
            WorkSettings {
                keep_awake: true,
                guard_mib: None,
                turn_limit: None,
            },
        ),
        (
            "work-memory-2048",
            WorkSettings {
                keep_awake: true,
                guard_mib: Some(2048),
                turn_limit: None,
            },
        ),
        (
            "work-awake",
            WorkSettings {
                keep_awake: false,
                guard_mib: Some(2048),
                turn_limit: None,
            },
        ),
        ("work-memory-off", WorkSettings::default()),
    ] {
        scene.press(name);
        assert_eq!(
            scene.asked(),
            [Request::WorkSettings {
                before: work.settings,
                after
            }]
        );
        work.settings = after;
        state(&mut scene, &work);
    }
    scene.keys("escape");
    assert_eq!(scene.field(), "draft");
}

#[gpui::test]
fn a_new_memory_warning_cannot_inherit_the_confirmation_from_a_previous_command(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::with(cx, Head::default());
    let mut work = Work {
        can_guard: true,
        settings: WorkSettings {
            guard_mib: Some(1024),
            ..Default::default()
        },
        warning: Some(LargeCommand {
            chat: "a".into(),
            name: "shop".into(),
            mib: 1600,
            token: "old".into(),
        }),
        ..Work::default()
    };
    state(&mut scene, &work);
    assert!(scene.sees("work-badge"));
    menu(&mut scene);
    scene.press("work-ask-stop");
    assert!(scene.sees("work-confirm-stop") && scene.asked().is_empty());
    work.warning.as_mut().unwrap().token = "new".into();
    state(&mut scene, &work);
    assert!(!scene.sees("work-confirm-stop"));
    scene.press("work-ask-stop");
    scene.press("work-cancel-stop");
    assert!(scene.asked().is_empty());
    scene.press("work-ask-stop");
    scene.press("work-confirm-stop");
    assert_eq!(
        scene.asked(),
        [Request::StopLarge {
            chat: "a".into(),
            token: "new".into()
        }]
    );
    work.warning = None;
    state(&mut scene, &work);
    assert!(!scene.sees("work-badge") && !scene.sees("work-ask-stop"));
}

#[gpui::test]
fn a_known_limit_allows_one_explicit_continuation_independent_of_refresh(cx: &mut TestAppContext) {
    let mut here = row("a", 1, Status::Idle);
    here.ended = Ended::Broken;
    here.session = Some("one".into());
    let mut scene = Scene::new(cx, None, vec![here.clone()]);
    scene.go(Page::Chat("a".into()));
    let limited = |until| {
        Word::News(News::Chat {
            chat: "a".into(),
            start: 0,
            items: vec![Item {
                id: "problem".into(),
                at: 1,
                end: None,
                over: true,
                body: Body::Error(Problem {
                    why: Why::Limit { until },
                    text: "used up".into(),
                }),
            }],
            head: Box::default(),
        })
    };
    let mut work = Work::default();
    state(&mut scene, &work);
    scene.hear(vec![limited(None)]);
    menu(&mut scene);
    scene.press("limits-again");
    assert!(scene.asked().is_empty() && !scene.sees("work-resume"));
    scene.hear(vec![limited(Some(1))]);
    assert!(!scene.sees("work-resume"));
    let at = feed::now() + 100_000;
    scene.hear(vec![limited(Some(at))]);
    scene.press("work-resume");
    let expected = Box::new(here.interruption().unwrap());
    assert_eq!(
        scene.asked(),
        [Request::ContinueAfterLimit {
            chat: "a".into(),
            expected: expected.clone(),
            until: Some(at),
            russian: false,
        }]
    );
    work.resumes.insert("a".into(), at);
    state(&mut scene, &work);
    assert!(scene.sees("work-badge") && !scene.sees("work-resume"));
    scene.press("work-cancel-resume");
    assert_eq!(
        scene.asked(),
        [Request::ContinueAfterLimit {
            chat: "a".into(),
            expected,
            until: None,
            russian: false,
        }]
    );
}

#[gpui::test]
fn the_agent_cap_survives_menu_updates_and_keeps_unrelated_work_settings(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    scene.write("draft");
    scene.adapter(true);
    let mut work = Work {
        processors: 3,
        can_guard: true,
        settings: WorkSettings {
            guard_mib: Some(1024),
            ..WorkSettings::default()
        },
        ..Work::default()
    };
    state(&mut scene, &work);
    menu(&mut scene);
    assert!(!scene.sees("work-turns-count"));
    for (name, turn_limit) in [
        ("work-turns-auto", Some(TurnLimit::Auto)),
        ("work-turns-2", Some(TurnLimit::Fixed(2))),
        ("work-turns-pause", Some(TurnLimit::Fixed(0))),
        ("work-turns-free", None),
    ] {
        scene.press(name);
        let before = work.settings;
        let after = WorkSettings {
            turn_limit,
            ..before
        };
        assert_eq!(scene.asked(), [Request::WorkSettings { before, after }]);
        work.settings = after;
        work.turns = turn_limit.map(|cap| TurnUsage {
            limit: cap.capacity(work.processors),
            active: 1,
            waiting: 2,
        });
        state(&mut scene, &work);
        assert_eq!(scene.sees("work-turns-count"), turn_limit.is_some());
        if let Some(usage) = work.turns {
            let text = format!("Active 1/{} · Waiting 2", usage.limit);
            let _ = scene.control(&text);
        }
    }
    scene.keys("escape");
    assert_eq!(scene.field(), "draft");
}
