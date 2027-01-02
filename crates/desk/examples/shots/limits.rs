//! Reproducible plan windows. No provider, agent process or engine.
use super::*;
use talk::wire::Language;
use talk::{Limit, Plan, ResetState, Resets, Stretch};

pub(super) fn show(folder: String) {
    let (heard, words) = channel();
    let mut stage = Stage::over(
        |r| {
            assert!(!matches!(r, Request::UseReset { .. }));
            0
        },
        words,
        folder,
    );
    let send = |news| heard.send(Word::News(news)).unwrap();
    heard.send(Word::Here).unwrap();
    for (id, name) in [("claude", "Claude Code"), ("codex", "Codex")] {
        send(News::Agent(AgentRow {
            agent: id.into(),
            name: name.into(),
            installed: true,
            acp: None,
            can: Can {
                plan_reset: talk::PlanReset::builtin(id),
                ..Can::default()
            },
            models: vec![],
            usual: talk::Settings::default(),
        }));
    }
    send(News::Language {
        choice: if is("--ru") {
            Language::Ru
        } else {
            Language::En
        },
    });
    stage.till("the agents", |m| m.desk.agents.len() == 2);
    stage.click(60., 760., MouseButton::Left);
    let days = stage.with(|shell, _, cx| shell.model.read(cx).week().to_vec());
    assert_eq!(days.len(), 8);
    send(News::Tokens {
        days,
        models: vec![],
        used: vec![
            ("claude".into(), vec![0, 7125, 1510, 97, 4300, 2180, 3040]),
            (
                "codex".into(),
                vec![118_000, 389_000, 0, 77_000, 78, 519_000, 431_200],
            ),
        ],
    });
    let now = feed::now();
    let window = |span, used, minutes| Limit {
        span,
        used,
        resets: Some(now + minutes * 60_000_u64),
        ..Limit::default()
    };
    let plan = |limits, resets| Plan {
        at: now - 3 * 60_000,
        limits,
        resets,
        ..Plan::default()
    };
    let quotas = |state| {
        let claude = plan(
            vec![
                window(Stretch::Hours(5), 14., 132_u64),
                window(Stretch::Week, 75., 3 * 1440),
                Limit {
                    model: Some("Sonnet".into()),
                    ..window(Stretch::Week, 32., 1440)
                },
            ],
            None,
        );
        let codex = plan(
            vec![
                window(Stretch::Hours(5), 90., 23),
                window(Stretch::Week, 59., 6 * 1440),
            ],
            Some(Resets {
                count: 2,
                until: Some(now + 12 * 86_400_000),
                offer: Some([7; 16]),
                state,
            }),
        );
        send(News::Plans {
            plans: vec![("claude".into(), claude), ("codex".into(), codex)],
            asking: false,
        });
    };
    quotas(ResetState::Ready);
    stage.wait(420);
    stage.shot("limits");
    quotas(ResetState::Unknown);
    stage.turn();
    stage.shot("limits-retry");
    quotas(ResetState::Ready);
    stage.turn();
    // Refresh, the account page, then Codex.
    for _ in 0..3 {
        stage.key("tab");
    }
    stage.key("space");
    stage.with(|_, window, cx| {
        let release = gpui::KeyUpEvent {
            keystroke: Keystroke::parse("space").unwrap(),
        };
        window.dispatch_event(release.to_platform_input(), cx);
    });
    stage.turn();
    stage.shot("limits-confirm");
}
