//! Neither test service has credentials. The model records requests and
//! the GPUI test platform records URLs without opening a browser.
use super::*;
use gpui::{MouseButton, MouseDownEvent, MouseUpEvent, px};

fn ready() -> Resets {
    Resets {
        count: 2,
        until: Some(feed::now() + 2 * 86_400_000),
        offer: Some([1; 16]),
        state: ResetState::Ready,
    }
}

fn display(scene: &mut Scene, resets: Option<Resets>) {
    let now = feed::now();
    let codex = Plan {
        at: now,
        resets,
        limits: vec![
            Limit {
                span: Stretch::Hours(5),
                used: 42.,
                resets: Some(now + 132 * 60_000),
                ..Limit::default()
            },
            Limit {
                span: Stretch::Week,
                used: 100.,
                model: Some("Shop".into()),
                ..Limit::default()
            },
        ],
        ..Default::default()
    };
    scene.hear(vec![Word::News(News::Plans {
        plans: vec![("codex".into(), codex)],
        asking: false,
    })]);
    scene.frame(380);
}

fn opened(cx: &mut TestAppContext) -> Scene {
    let mut scene = Scene::with(cx, Head::default());
    scene.write("a preserved draft");
    scene.adapter(true);
    scene.press("limits-line");
    scene.frame(200);
    scene.asked();
    scene
}

fn requests(scene: &mut Scene) -> Vec<[u8; 16]> {
    scene
        .asked()
        .into_iter()
        .filter_map(|r| match r {
            Request::UseReset { offer } => Some(offer),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn plan_windows_show_time_left_exact_time_and_a_reduced_motion_balance(cx: &mut TestAppContext) {
    let mut scene = opened(cx);
    display(&mut scene, Some(ready()));
    let row = scene
        .tree()
        .into_iter()
        .find(|node| {
            node["aria"]["label"]
                .as_str()
                .is_some_and(|text| text.starts_with("codex · 5h · 58% · Resets "))
        })
        .expect("exact date and local time");
    assert_eq!(row["aria"]["description"], "resets in 2h 12m");
    let percent = |s: &mut Scene| {
        let track = s.cx.debug_bounds("limit-codex-0-track").unwrap().size.width;
        let bar = s.cx.debug_bounds("limit-codex-0-fill").unwrap().size.width;
        (100. * f32::from(bar) / f32::from(track)).round() as u8
    };
    assert_eq!(percent(&mut scene), 58);
    scene.cx.update(|_, cx| cx.set_reduce_motion(true));
    let mut plan = scene.model(|m| m.plan("codex").unwrap().clone());
    plan.limits[0].used = 91.;
    plan.limits[0].resets = Some(1);
    scene.hear(vec![Word::News(News::Plans {
        plans: vec![("codex".into(), plan)],
        asking: false,
    })]);
    scene.frame(16);
    assert_eq!(percent(&mut scene), 9);
    assert_eq!(
        scene.control("codex · 5h · 9% · –")["aria"]["role"],
        "Label"
    );
    assert!(requests(&mut scene).is_empty());
}

#[gpui::test]
fn upcoming_times_have_minutes_days_and_the_exact_local_clock(cx: &mut TestAppContext) {
    let mut scene = opened(cx);
    display(&mut scene, None);
    let mut plan = scene.model(|m| m.plan("codex").unwrap().clone());
    let mut show = |at| {
        plan.limits[0].resets = at;
        scene.hear(vec![Word::News(News::Plans {
            plans: vec![("codex".into(), plan.clone())],
            asking: false,
        })]);
        scene
            .tree()
            .into_iter()
            .find(|node| {
                node["aria"]["label"]
                    .as_str()
                    .is_some_and(|label| label.starts_with("codex · 5h · 58% · "))
            })
            .expect("five-hour window")
    };
    for (minutes, near) in [
        (1, "resets in 1m"),
        (132, "resets in 2h 12m"),
        (24 * 60, "resets in 1 day"),
        (77 * 60, "resets in 3 days"),
    ] {
        let row = show(Some(feed::now() + minutes * 60_000));
        assert_eq!(row["aria"]["description"], near);
    }
    for old in [None, Some(feed::now()), Some(1), Some(Time::MAX)] {
        let row = show(old);
        assert_eq!(row["aria"]["label"], "codex · 5h · 58% · –");
        assert!(row["aria"]["description"].is_null());
    }
    let future = jiff::civil::date(2099, 1, 3)
        .at(11, 5, 0, 0)
        .to_zoned_datetime(jiff::tz::TimeZone::system())
        .unwrap()
        .timestamp()
        .as_millisecond() as Time;
    assert_eq!(
        show(Some(future))["aria"]["label"],
        "codex · 5h · 58% · Resets 3 Jan, 11:05"
    );
    scene.hover("limit-codex-0");
    scene.frame(850);
    assert!(scene.sees("tip: 5h · 58% · Resets 3 Jan, 11:05"));
}

#[test]
fn sums_keep_small_exact_counts_and_round_large_ones_in_each_language() {
    private_language_test("limits::resets::token_sums");
}

#[gpui::test]
#[ignore = "the parent test gives the application a private language"]
fn token_sums(cx: &mut TestAppContext) {
    let mut scene = opened(cx);
    for choice in [Language::En, Language::Ru] {
        scene.hear(vec![Word::News(News::Language { choice })]);
        for (total, en, ru) in [
            (0, "tokens-codex-0", "tokens-codex-0"),
            (9999, "tokens-codex-9,999", "tokens-codex-9\u{a0}999"),
            (10_000, "tokens-codex-10K", "tokens-codex-10 тыс."),
            (12_550, "tokens-codex-12.6K", "tokens-codex-12,6 тыс."),
            (1_550_000, "tokens-codex-1.6M", "tokens-codex-1,6 млн"),
            (1_000_000_000, "tokens-codex-1B", "tokens-codex-1 млрд"),
            (
                u64::MAX,
                "tokens-codex-18,446,744,073.7B",
                "tokens-codex-18\u{a0}446\u{a0}744\u{a0}073,7 млрд",
            ),
        ] {
            scene.hear(vec![Word::News(News::Tokens {
                days: scene.model(|m| m.week().to_vec()),
                models: vec![],
                used: vec![("codex".into(), vec![total, 0, 0, 0, 0, 0, 0])],
            })]);
            let label = if choice == Language::En { en } else { ru };
            assert!(scene.sees(label), "{label}");
        }
    }
}

#[gpui::test]
fn daily_bars_keep_idle_days_and_scale_to_the_agents_own_peak(cx: &mut TestAppContext) {
    let mut scene = opened(cx);
    let days = scene.model(|m| m.week().to_vec());
    scene.hear(vec![Word::News(News::Tokens {
        days,
        models: vec![],
        used: vec![
            ("codex".into(), vec![0, 1, 50, 100, 25, 1, 0]),
            ("claude".into(), vec![3000; 7]),
        ],
    })]);
    let mut height = |id| scene.cx.debug_bounds(id).unwrap().size.height;
    assert_eq!(height("day-codex-0-bar"), px(2.));
    assert_eq!(height("day-codex-1-bar"), px(3.));
    assert_eq!(height("day-codex-2-bar"), px(8.));
    assert_eq!(height("day-codex-3-bar"), px(16.));
    assert_eq!(height("day-claude-3-bar"), px(16.));
    assert!(scene.sees("tokens-claude-21K"));
    assert_eq!(
        scene.control("claude · Tokens · 7 days · 21,000")["aria"]["role"],
        "Label"
    );
    let row = scene.cx.debug_bounds("tokens-claude").unwrap();
    for selector in ["day-claude-0-bar", "day-claude-6-bar", "tokens-claude-21K"] {
        let b = scene.cx.debug_bounds(selector).unwrap();
        assert!(
            b.top() >= row.top() && b.bottom() <= row.bottom(),
            "{selector} {b:?} in {row:?}"
        );
    }
}

#[gpui::test]
fn automatic_refresh_has_a_trailing_switch_in_the_compact_popup(cx: &mut TestAppContext) {
    let mut scene = opened(cx);
    let label = "At 0%, refresh when the limit resets";
    assert_eq!(scene.control(label)["aria"]["role"], "Switch");
    let panel = scene.cx.debug_bounds("limits-popup").unwrap();
    assert_eq!(panel.size.width, px(300.));
    let track = scene.cx.debug_bounds("limits-toggle").unwrap();
    assert!(track.left() > panel.center().x);
    let thumb = scene.cx.debug_bounds("limits-thumb").unwrap();
    assert!(thumb.center().x < track.center().x);
    scene.press("limits-thumb");
    assert_eq!(scene.control(label)["aria"]["toggled"], "True");
    let thumb = scene.cx.debug_bounds("limits-thumb").unwrap();
    assert!(thumb.center().x > track.center().x);
    assert!(scene.asked().is_empty());
}

#[gpui::test]
fn manual_refresh_shows_the_latest_update_before_requesting_limits(cx: &mut TestAppContext) {
    let mut scene = opened(cx);
    let updated = |minutes: Time| Plan {
        at: feed::now() - minutes * 60_000,
        ..Plan::default()
    };
    scene.hear(vec![Word::News(News::Plans {
        plans: vec![("claude".into(), updated(3)), ("codex".into(), updated(2))],
        asking: false,
    })]);
    assert_eq!(scene.control("Refresh")["aria"]["role"], "Button");
    assert_eq!(
        scene.control("Refresh")["aria"]["description"],
        "Refresh · Updated 2m"
    );
    assert!(!scene.sees("tip: Refresh · Updated 2m"));
    scene.hover("limits-refresh");
    scene.frame(850);
    assert!(scene.sees("tip: Refresh · Updated 2m"));
    // The open project's delayed Changes request is independent of limits.
    assert!(
        scene
            .asked()
            .iter()
            .all(|r| matches!(r, Request::Changes { .. }))
    );
    scene.press("limits-refresh");
    assert!(scene.sees("limits-refreshing") && !scene.sees("limits-refresh"));
    assert_eq!(scene.asked(), [Request::Plans]);
    display(&mut scene, None);
    assert!(scene.sees("limits-refresh") && !scene.sees("limits-refreshing"));
    assert!(scene.cx.opened_url().is_none());
}

#[gpui::test]
fn a_missing_reset_summary_is_distinct_from_zero(cx: &mut TestAppContext) {
    let mut scene = opened(cx);
    display(&mut scene, None);
    assert!(!scene.sees("codex-resets") && !scene.sees("reset-count"));
    display(&mut scene, Some(Resets::default()));
    assert!(scene.sees("reset-count") && !scene.sees("codex-resets"));
    assert_eq!(scene.control("No resets")["aria"]["role"], "Label");
    assert!(requests(&mut scene).is_empty());
}

#[gpui::test]
fn an_unverified_balance_keeps_the_count_and_explains_why_it_is_read_only(cx: &mut TestAppContext) {
    let mut scene = opened(cx);
    display(
        &mut scene,
        Some(Resets {
            state: ResetState::Unverified,
            offer: None,
            ..ready()
        }),
    );
    assert_eq!(scene.control("2 resets")["aria"]["role"], "Label");
    assert_eq!(
        scene.control("Can’t verify the account for a reset")["aria"]["role"],
        "Status"
    );
    assert!(!scene.sees("codex-resets"));
    assert!(requests(&mut scene).is_empty());
}

#[gpui::test]
fn only_an_explicit_click_opens_the_claude_usage_page(cx: &mut TestAppContext) {
    let mut scene = opened(cx);
    display(&mut scene, None);
    assert!(scene.cx.opened_url().is_none());
    scene.press("claude-resets");
    assert_eq!(
        scene.cx.opened_url().as_deref(),
        Some("https://claude.ai/settings/usage")
    );
    assert_eq!(over(&scene), None);
    assert_eq!(scene.field(), "a preserved draft");
    assert!(requests(&mut scene).is_empty());
}

#[gpui::test]
fn codex_requires_the_same_offer_until_the_confirmation_click(cx: &mut TestAppContext) {
    let mut scene = opened(cx);
    let initial = ready();
    display(&mut scene, Some(initial));
    scene.press("codex-resets");
    assert!(scene.sees("reset-question"));
    let question = scene.control("Codex · Use one reset now?");
    let details = question["aria"]["description"].as_str().unwrap();
    assert!(details.contains("58% is still left.") && details.contains("good until"));
    scene.press("reset-cancel");
    assert!(requests(&mut scene).is_empty());
    scene.press("codex-resets");
    let other = Resets {
        offer: Some([2; 16]),
        ..initial
    };
    display(&mut scene, Some(other));
    assert!(!scene.sees("reset-confirm"));
    assert!(scene.sees("reset-cancel"));
    scene.press("reset-cancel");
    assert!(requests(&mut scene).is_empty());
    scene.press("codex-resets");
    scene.press("reset-confirm");
    assert_eq!(requests(&mut scene), [[2; 16]]);
    assert!(scene.sees("reset-result") && !scene.sees("codex-resets"));
    assert_eq!(
        scene.control("Resetting the limit…")["aria"]["role"],
        "Status"
    );
    scene.keys("escape");
    assert_eq!(scene.field(), "a preserved draft");
}

#[gpui::test]
fn losing_the_reset_capability_retires_an_open_confirmation(cx: &mut TestAppContext) {
    let mut scene = opened(cx);
    display(&mut scene, Some(ready()));
    scene.press("codex-resets");
    scene.hear(vec![Word::News(News::Agent(AgentRow {
        installed: false,
        ..agent("codex")
    }))]);
    assert!(!scene.sees("reset-confirm"));
    scene.press("reset-cancel");
    assert!(!scene.sees("codex-resets"));
    assert!(requests(&mut scene).is_empty());
}

#[gpui::test]
fn a_catalogue_cannot_grant_a_reset_action_to_another_agent(cx: &mut TestAppContext) {
    let mut scene = opened(cx);
    display(&mut scene, Some(ready()));
    for (id, action) in [
        ("codex", None),
        ("claude", Some(PlanReset::Confirm)),
        ("shop", Some(PlanReset::OpenUsage)),
    ] {
        let mut row = agent(id);
        row.can.plan_reset = action;
        scene.hear(vec![Word::News(News::Agent(row))]);
    }
    assert!(!scene.sees("codex-resets") && !scene.sees("claude-resets"));
    assert!(!scene.sees("reset-count") && requests(&mut scene).is_empty());
    assert!(scene.cx.opened_url().is_none());
}

#[gpui::test]
fn a_refresh_cannot_rearm_an_old_confirmation(cx: &mut TestAppContext) {
    let mut scene = opened(cx);
    let initial = ready();
    display(&mut scene, Some(initial));
    scene.press("codex-resets");
    scene.keys("tab");
    scene.hear(vec![Word::News(News::Plans {
        plans: vec![],
        asking: true,
    })]);
    display(&mut scene, Some(initial));
    assert!(!scene.sees("reset-confirm"));
    // The vanished confirmation must not leave the keyboard in the draft.
    scene.activate("enter");
    assert_eq!(scene.field(), "a preserved draft");
    assert!(!scene.sees("reset-question"));
    assert!(requests(&mut scene).is_empty());
    scene.press("codex-resets");
    display(
        &mut scene,
        Some(Resets {
            count: 1,
            ..initial
        }),
    );
    assert!(!scene.sees("reset-confirm"));
    scene.keys("escape");
    assert_eq!(scene.field(), "a preserved draft");
    assert!(requests(&mut scene).is_empty());
}

#[gpui::test]
fn a_double_click_cannot_confirm_a_reset(cx: &mut TestAppContext) {
    let mut scene = opened(cx);
    let first = ready();
    display(&mut scene, Some(first));
    scene.spoken_click("2 resets");
    let position = scene.cx.debug_bounds("reset-confirm").unwrap().center();
    let button = MouseButton::Left;
    let modifiers = Modifiers::default();
    scene.cx.simulate_event(MouseDownEvent {
        position,
        button,
        modifiers,
        click_count: 2,
        first_mouse: false,
    });
    scene.cx.simulate_event(MouseUpEvent {
        position,
        button,
        modifiers,
        click_count: 2,
    });
    scene.frame(30);
    assert!(scene.sees("reset-confirm") && requests(&mut scene).is_empty());
    scene.spoken_click("Use");
    assert_eq!(requests(&mut scene), [[1; 16]]);
}

#[gpui::test]
fn duplicate_reports_of_a_lost_reply_still_need_an_explicit_retry(cx: &mut TestAppContext) {
    let mut scene = opened(cx);
    let first = ready();
    display(&mut scene, Some(first));
    scene.spoken_click("2 resets");
    scene.spoken_click("Use");
    assert_eq!(requests(&mut scene), [[1; 16]]);
    let retry = Resets {
        state: ResetState::Unknown,
        offer: Some([3; 16]),
        ..first
    };
    for _ in 0..2 {
        display(&mut scene, Some(retry));
    }
    assert_eq!(
        scene.control("Couldn’t confirm the reset")["aria"]["role"],
        "Status"
    );
    scene.spoken_click("Try again");
    assert_eq!(
        scene.control("Codex · Check the same reset again?")["aria"]["description"],
        "Trying again won’t use up a second reset."
    );
    assert!(scene.sees("reset-confirm") && requests(&mut scene).is_empty());
    scene.press("reset-confirm");
    assert_eq!(requests(&mut scene), [[3; 16]]);
}

#[gpui::test]
fn a_lost_reply_without_a_retry_offer_keeps_the_outcome_unknown(cx: &mut TestAppContext) {
    let mut scene = opened(cx);
    display(
        &mut scene,
        Some(Resets {
            state: ResetState::Unknown,
            ..Resets::default()
        }),
    );
    assert_eq!(
        scene.control("Couldn’t confirm the reset")["aria"]["role"],
        "Status"
    );
    assert_eq!(scene.control("No resets")["aria"]["role"], "Label");
    assert!(!scene.sees("codex-resets") && requests(&mut scene).is_empty());
}

#[gpui::test]
fn a_reset_outcome_without_an_offer_only_displays_its_status(cx: &mut TestAppContext) {
    let mut scene = opened(cx);
    for (state, text) in [
        (ResetState::Reset, "Done, the limit is full again"),
        (
            ResetState::AlreadyRedeemed,
            "The reset has gone through, the limit is full again",
        ),
        (
            ResetState::NothingToReset,
            "The limit is already full, so the reset is still yours",
        ),
        (ResetState::NoCredit, "There are no resets left"),
        (
            ResetState::Changed,
            "The available resets changed. Check the latest limits.",
        ),
    ] {
        display(
            &mut scene,
            Some(Resets {
                state,
                offer: None,
                ..ready()
            }),
        );
        assert_eq!(scene.control(text)["aria"]["role"], "Status");
        assert!(!scene.sees("codex-resets") && !scene.sees("reset-confirm"));
        assert!(requests(&mut scene).is_empty());
    }
}

#[test]
fn reset_controls_are_reachable_in_both_languages_at_triple_zoom() {
    private_language_test("limits::resets::zoomed");
}

fn zoomed_click(scene: &mut Scene, id: &'static str) {
    let bounds = scene
        .cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"));
    let size = scene.cx.update(|window, _| window.viewport_size());
    assert!(
        bounds.top() >= px(0.)
            && bounds.bottom() <= size.height
            && bounds.left() >= px(0.)
            && bounds.right() <= size.width,
        "{id} {bounds:?} in {size:?}"
    );
    scene
        .cx
        .simulate_click(bounds.center().map(|p| p * 3.), Modifiers::default());
    scene.frame(35);
}

#[gpui::test]
#[ignore = "the parent test gives the application a private language"]
fn zoomed(cx: &mut TestAppContext) {
    for (choice, count, question) in [
        (Language::En, "2 resets", "Codex · Use one reset now?"),
        (Language::Ru, "2 сброса", "Codex · Потратить один сброс?"),
    ] {
        let mut scene = opened(cx);
        scene.hear(vec![Word::News(News::Language { choice })]);
        display(&mut scene, Some(ready()));
        scene.cx.simulate_resize(gpui::size(px(560.), px(420.)));
        scene.cx.update(|window, cx| {
            cx.set_reduce_motion(true);
            window.set_content_zoom(3., cx);
        });
        scene.frame(50);
        assert_eq!(scene.control(count)["aria"]["role"], "Button");
        // Refresh, the account page, then Codex.
        for _ in 0..3 {
            scene.keys("tab");
            scene.frame(30);
        }
        zoomed_click(&mut scene, "codex-resets");
        assert_eq!(scene.control(question)["aria"]["role"], "Status");
        assert!(requests(&mut scene).is_empty());
        zoomed_click(&mut scene, "reset-cancel");
        scene.activate("space");
        assert!(scene.sees("reset-confirm"));
        // Cancel is the initial focus. Reopening with the keyboard must
        // still require a distinct Tab and Enter before using one.
        scene.activate("enter");
        assert!(!scene.sees("reset-question"));
        scene.activate("space");
        assert!(scene.sees("reset-confirm") && requests(&mut scene).is_empty());
        scene.keys("tab");
        scene.activate("enter");
        assert_eq!(requests(&mut scene), [[1; 16]]);
        zoomed_click(&mut scene, "limits-toggle");
        assert!(scene.desk(|desk| desk.kept.limits_again));
        assert!(requests(&mut scene).is_empty());
        scene.keys("escape");
        assert_eq!(scene.field(), "a preserved draft");
    }
}
