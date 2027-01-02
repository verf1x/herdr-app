use super::*;

mod resets;

#[gpui::test]
fn compact_stillglass_limits_show_placeholders_without_requesting_plans(cx: &mut TestAppContext) {
    let mut scene = Scene::starting(cx, None);
    scene.hear(vec![Word::Here]);
    for id in ["claude", "codex"] {
        let mut missing = agent(id);
        missing.installed = false;
        scene.hear(vec![Word::News(News::Agent(missing))]);
    }
    scene.frame(240);
    assert!(scene.sees("limits-caption: Limits"));
    assert!(!scene.sees("placeholder-claude: –"));
    scene.asked();
    scene.cx.update(|window, cx| {
        Look {
            stillglass: true,
            ..Look::dark()
        }
        .install(cx);
        window.refresh();
    });
    scene.frame(240);
    assert!(scene.sees("placeholder-claude: –"));
    assert!(scene.sees("placeholder-codex: –"));
    assert!(!scene.sees("limits-caption: Limits"));
    assert!(!scene.sees("limits-caption: Left"));
    let button = scene.cx.debug_bounds("limits-line").unwrap();
    assert_eq!(button.size.height, gpui::px(26.));
    assert!(!scene.asked().iter().any(|r| matches!(r, Request::Plans)));
    scene.adapter(true);
    assert_eq!(scene.control("Limits")["aria"]["role"], "Button");
    scene.press("limits-line");
    assert!(scene.sees("limits"));
    scene.keys("escape");
    scene.hear(vec![Word::News(News::Agent(agent("claude")))]);
    scene.frame(240);
    assert!(!scene.sees("placeholder-claude: –"));
    assert!(!scene.sees("placeholder-codex: –"));
    assert!(scene.sees("limits-line"));
}

#[gpui::test]
fn the_empty_sidebar_still_opens_limits_without_a_dangling_caption(cx: &mut TestAppContext) {
    let mut scene = Scene::starting(cx, None);
    scene.hear(vec![Word::Here]);
    for id in ["claude", "codex"] {
        let mut missing = agent(id);
        missing.installed = false;
        scene.hear(vec![Word::News(News::Agent(missing))]);
    }
    scene.frame(240);
    assert!(scene.sees("limits-caption: Limits"));
    scene.press("limits-line");
    assert!(scene.sees("limits"));
    scene.keys("escape");
    scene.hear(vec![Word::News(News::Agent(agent("claude")))]);
    assert!(scene.sees("limits-caption: Left"));
}

#[gpui::test]
fn the_start_page_keeps_kit_insets_and_search_shows_its_key_on_hover(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![]);
    let room = scene.cx.update(|w, _| w.viewport_size());
    let body = scene.cx.debug_bounds("workspace-body").unwrap();
    assert_eq!(room.width - body.right(), gpui::px(8.));
    assert_eq!(room.height - body.bottom(), gpui::px(8.));
    let search = scene.cx.debug_bounds("search").unwrap().center();
    let inbox = scene.cx.debug_bounds("inbox").unwrap().center();
    for (point, shown) in [(inbox, false), (search, true), (inbox, false)] {
        scene
            .cx
            .simulate_mouse_move(point, None, Modifiers::default());
        scene.frame(30);
        assert_eq!(scene.sees("search-shortcut"), shown);
    }
    scene.keys(if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-shift-k"
    });
    assert_eq!(over(&scene), Some("find"));
}

#[gpui::test]
fn an_imported_glass_theme_preserves_the_list_width_in_system_mode(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![]);
    scene
        .cx
        .simulate_resize(gpui::size(gpui::px(1180.), gpui::px(780.)));
    scene.cx.update(|window, cx| {
        Look {
            stillglass: true,
            ..Look::dark()
        }
        .install(cx);
        window.refresh();
    });
    scene.frame(240);
    let list = scene.cx.debug_bounds("desk-sidebar").unwrap();
    assert_eq!(list.left(), gpui::px(6.));
    assert_eq!(list.size.width, gpui::px(268.));
    assert_eq!(
        scene.cx.debug_bounds("fresh-bar-title").unwrap().left(),
        gpui::px(286.)
    );
}

#[gpui::test]
fn stillglass_insets_the_sidebar_and_aligns_the_window_title(cx: &mut TestAppContext) {
    use gpui::{px, size};

    let mut scene = Scene::new(cx, None, vec![]);
    scene.cx.simulate_resize(size(px(1180.), px(780.)));
    scene.frame(240);
    let bounds = |scene: &mut Scene, id| {
        scene
            .cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"))
    };
    let plain = bounds(&mut scene, "desk-sidebar");
    let plain_title = bounds(&mut scene, "fresh-bar-title");
    assert_eq!(
        (plain.left(), plain.top(), plain.bottom()),
        (px(0.), px(0.), px(780.))
    );

    scene.press("preferences");
    scene.frame(240);
    scene.press("theme-glass");
    scene.keys("escape");
    scene.frame(240);

    let sidebar = bounds(&mut scene, "desk-sidebar");
    assert_eq!((sidebar.left(), sidebar.top()), (px(6.), px(4.)));
    assert_eq!((sidebar.size.width, sidebar.bottom()), (px(268.), px(776.)));
    let title = bounds(&mut scene, "fresh-bar-title");
    assert_eq!(title.left(), sidebar.right() + px(12.));
    assert_eq!(title.center().y, plain_title.center().y + px(4.));
    assert_eq!(bounds(&mut scene, "search").top(), px(58.));
    let body = bounds(&mut scene, "workspace-body");
    assert_eq!((body.right(), body.bottom()), (px(1166.), px(768.)));
    assert_eq!(body.top(), px(50.));

    scene.keys("cmd-shift-g");
    scene.frame(240);
    let panel = bounds(&mut scene, "panel-content");
    assert_eq!(panel.top(), body.top(), "no line above the glass panel");
    scene.keys("cmd-shift-g");
    scene.frame(240);

    scene.press("preferences");
    scene.frame(240);
    scene.press("theme-light");
    scene.keys("escape");
    scene.frame(240);
    assert_eq!(bounds(&mut scene, "desk-sidebar"), plain);
    assert_eq!(
        bounds(&mut scene, "fresh-bar-title").origin,
        plain_title.origin
    );
}

#[gpui::test]
fn plans_preserve_the_old_windows_reason_and_each_agents_seven_token_labels(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::with(cx, Head::default());
    scene.adapter(true);
    let known = Plan {
        at: feed::now(),
        resets: None,
        error: Some("offline".into()),
        limits: vec![
            Limit {
                span: Stretch::Hours(5),
                used: 42.,
                ..Limit::default()
            },
            Limit {
                span: Stretch::Week,
                model: Some("Shop".into()),
                used: 105.,
                ..Limit::default()
            },
        ],
    };
    scene.hear(vec![Word::News(News::Plans {
        plans: vec![("claude".into(), known)],
        asking: false,
    })]);
    scene.press("limits-line");
    scene.frame(150);
    let days = scene.model(|m| m.week().to_vec());
    assert_eq!(days.len(), 8);
    assert_eq!(
        scene.control("claude · 5h · 58% · –")["aria"]["role"],
        "Label"
    );
    assert_eq!(
        scene.control("claude · Shop · Week · 0% · –")["aria"]["role"],
        "Label"
    );
    assert_eq!(
        scene.control("claude · Limits unavailable")["aria"]["description"],
        "offline"
    );
    assert_eq!(
        scene.control("claude · Tokens · 7 days · …")["aria"]["role"],
        "Label"
    );
    let deliver = |claude, codex| {
        Word::News(News::Tokens {
            days: days.clone(),
            models: vec![],
            used: vec![("claude".into(), claude), ("codex".into(), codex)],
        })
    };
    scene.hear(vec![deliver(vec![], vec![0; 7])]);
    assert_eq!(
        scene.control("claude · Tokens · 7 days · Unavailable")["aria"]["role"],
        "Label"
    );
    let used = vec![0, 1, 21, 21, 1, 1, 1234];
    scene.hear(vec![deliver(used.clone(), vec![3000; 7])]);
    assert_eq!(
        scene.control("claude · Tokens · 7 days · 1,279")["aria"]["role"],
        "Label"
    );
    assert_eq!(
        scene.control("codex · Tokens · 7 days · 21,000")["aria"]["role"],
        "Label"
    );
    assert_eq!(scene.model(Model::most_tokens), 3000);
    for (n, at) in days[..7].iter().enumerate() {
        let date = jiff::Timestamp::from_millisecond(*at as i64)
            .unwrap()
            .to_zoned_datetime(jiff::tz::TimeZone::system())
            .date();
        let day = feed::lang::day(date);
        let tokens = if n == 6 {
            "1,234".to_owned()
        } else {
            used[n].to_string()
        };
        for (agent, amount) in [("claude", tokens.as_str()), ("codex", "3,000")] {
            let label = format!("{agent} · {day} · Tokens: {amount}");
            assert_eq!(scene.control(&label)["aria"]["role"], "Image");
        }
    }
}

#[gpui::test]
fn the_context_meter_matches_its_menu_and_warns_only_above_eighty_five_percent(
    cx: &mut TestAppContext,
) {
    let head = |used| Head {
        context: Some((used, 200_000)),
        ..Default::default()
    };
    let mut scene = Scene::with(cx, head(120_000));
    scene.adapter(true);
    assert_eq!(
        scene.control("Context: 120K of 200K, 60%")["aria"]["role"],
        "Meter"
    );
    scene.press("context");
    assert!(scene.sees("menu: Context: 120K of 200K, 60%"));
    scene.keys("escape");
    scene.tell("a", head(170_000));
    assert!(scene.sees("context-room") && !scene.sees("context-full"));
    scene.tell("a", head(170_001));
    assert!(scene.sees("context-full") && !scene.sees("context-room"));
    scene.tell("a", head(0));
    assert!(!scene.sees("context"));
}

#[gpui::test]
fn the_refresh_preference_survives_reopening_a_window_without_scheduling_a_turn(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("window.json");
    let mut scene = Scene::new(cx, Some(file.clone()), vec![]);
    assert!(!scene.desk(|desk| desk.kept.limits_again));
    scene.press("limits-line");
    let _ = scene.asked();
    scene.press("limits-again");
    scene.frame(500);
    assert!(scene.asked().is_empty());
    drop(scene);
    let mut restored = Scene::new(cx, Some(file), vec![]);
    assert!(restored.desk(|desk| desk.kept.limits_again));
    restored.press("limits-line");
    assert!(!restored.sees("work-cancel-resume"));
    assert!(
        !restored
            .asked()
            .iter()
            .any(|ask| matches!(ask, Request::ContinueAfterLimit { .. }))
    );
}

#[gpui::test]
fn usage_per_model_keeps_recorded_charges_separate_from_local_estimates(cx: &mut TestAppContext) {
    use talk::usage::{Day, Parts, Series};
    let mut scene = Scene::with(cx, Head::default());
    scene.adapter(true);
    scene.write("my draft");
    scene.press("limits-line");
    scene.frame(150);
    let days = scene.model(|m| m.week().to_vec());
    let mut measured = vec![Day::default(); 7];
    measured[6].record(20, Parts::default(), Some(20_000_000));
    measured[6].record(
        1_000_007,
        Parts {
            input: 1_000_000,
            output: 7,
            ..Parts::default()
        },
        None,
    );
    let mut missing = vec![Day::default(); 7];
    missing[0].record(90, Parts::default(), None);
    let usage = |days: Vec<Time>| {
        Word::News(News::Tokens {
            days,
            used: vec![("claude".into(), vec![90, 0, 0, 0, 0, 0, 1_000_027])],
            models: vec![
                Series {
                    agent: "claude".into(),
                    model: "shop".into(),
                    days: measured.clone(),
                },
                Series {
                    agent: "claude".into(),
                    model: String::new(),
                    days: missing.clone(),
                },
            ],
        })
    };
    let _ = scene.asked();
    scene.hear(vec![usage(vec![1, 2])]);
    assert!(!scene.sees("usage-claude"));
    scene.hear(vec![usage(days.clone())]);
    assert!(!scene.sees("usage-codex"));
    scene.press("usage-claude");
    scene.press("usage-model-0");
    let known = "7 days · 1,000,027 Tokens · Recorded · USD 0.02";
    let _ = scene.control(&format!("{known} · Unpriced tokens · 1,000,007"));
    scene.press("usage-rates");
    scene.press("price-save");
    assert!(scene.sees("price-error"));
    scene.press("price-currency");
    scene.write("eur");
    scene.press("price-input");
    scene.write("1,5");
    scene.press("price-save");
    let estimated =
        "1,000,027 Tokens · Recorded · USD 0.02 · Estimate · EUR 1.5 · Unpriced tokens · 7";
    let _ = scene.control(&format!("7 days · {estimated}"));
    let date = jiff::Timestamp::from_millisecond(days[6] as i64)
        .unwrap()
        .to_zoned_datetime(jiff::tz::TimeZone::system())
        .date();
    let _ = scene.control(&format!("{} · {estimated}", feed::lang::day(date)));
    scene.press("usage-back");
    scene.press("usage-model-1");
    assert!(!scene.sees("usage-rates"));
    let _ = scene.control("7 days · 90 Tokens · No cost data");
    scene.press("usage-back");
    scene.press("usage-model-0");
    let _ = scene.control(&format!("7 days · {estimated}"));
    scene.press("usage-rates");
    scene.press("price-clear");
    let _ = scene.control(&format!("{known} · Unpriced tokens · 1,000,007"));
    assert!(scene.desk(|d| {
        serde_json::to_value(&d.kept)
            .unwrap()
            .get("model_prices")
            .is_none()
    }));
    assert!(!scene.asked().iter().any(|r| matches!(
        r,
        Request::Tokens { .. } | Request::Send { .. } | Request::Plans
    )));
    scene.keys("escape");
    assert_eq!(scene.field(), "my draft");
}

#[gpui::test]
fn returning_to_system_restores_the_imported_window_palette(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![]);
    let mut imported = Look::dark();
    imported.stillglass = true;
    imported.focus = gpui::rgb(0x235ea2).into();
    scene.cx.update(|_, cx| imported.install(cx));
    scene.shell.update_in(&mut scene.cx, |shell, window, cx| {
        shell.follow_desktop(Rc::new(()), window, cx);
    });
    let choose = |scene: &mut Scene, id| {
        scene.press("preferences");
        scene.frame(240);
        scene.press(id);
        scene.keys("escape");
        scene.frame(240);
    };
    choose(&mut scene, "theme-light");
    assert_eq!(scene.cx.update(|_, cx| Look::of(cx)), Look::light());
    choose(&mut scene, "theme-auto");
    assert_eq!(scene.cx.update(|_, cx| Look::of(cx)), imported);

    choose(&mut scene, "theme-dark");
    let mut edited = imported;
    edited.focus = gpui::rgb(0x5dcaa2).into();
    scene.shell.update(&mut scene.cx, |shell, cx| {
        shell.apply_desktop_theme(edited, cx);
    });
    assert_eq!(scene.cx.update(|_, cx| Look::of(cx)), Look::dark());
    choose(&mut scene, "theme-auto");
    assert_eq!(scene.cx.update(|_, cx| Look::of(cx)), edited);
}

#[gpui::test]
fn dragging_the_sidebar_keeps_the_width_without_the_glass_inset(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, point, px, size};
    let mut scene = Scene::new(cx, None, vec![]);
    scene.cx.simulate_resize(size(px(1180.), px(780.)));
    scene.frame(240);
    scene.press("preferences");
    scene.frame(240);
    scene.press("theme-glass");
    scene.keys("escape");
    scene.frame(240);
    for (x, expected) in [(350., 344.), (600., 480.), (150., 220.)] {
        let from = scene.cx.debug_bounds("desk-sidebar").unwrap();
        let start = point(from.right() - px(3.), from.center().y);
        let end = point(px(x - 3.), start.y);
        let (left, mods) = (MouseButton::Left, Modifiers::default());
        scene.cx.simulate_mouse_down(start, left, mods);
        for at in [start + (end - start) / 2., end, end] {
            scene.cx.simulate_mouse_move(at, left, mods);
        }
        scene.cx.simulate_mouse_up(end, left, mods);
        scene.frame(240);
        assert_eq!(scene.desk(|d| d.kept.sidebar), Some(expected));
        assert_eq!(
            scene.cx.debug_bounds("desk-sidebar").unwrap().size.width,
            px(expected)
        );
    }
    scene.cx.simulate_resize(size(px(490.), px(780.)));
    scene.frame(240);
    assert!(!scene.sees("pull-sidebar"));
}

#[gpui::test]
fn the_sidebar_grip_hides_when_a_panel_would_leave_no_chat_room(cx: &mut TestAppContext) {
    use gpui::{px, size};
    let mut scene = Scene::new(cx, None, vec![]);
    scene.cx.simulate_resize(size(px(800.), px(780.)));
    scene.frame(240);
    scene.press("files-tab");
    scene.frame(240);
    assert!(!scene.sees("pull-sidebar"));
    assert!(scene.desk(|d| d.kept.list_hidden));
    scene.keys("cmd-b");
    scene.frame(240);
    assert!(!scene.desk(|d| d.kept.list_hidden));
    assert_eq!(
        scene.cx.debug_bounds("desk-sidebar").unwrap().size.width,
        px(268.)
    );
}
