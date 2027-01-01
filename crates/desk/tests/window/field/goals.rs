use super::*;
use talk::goal::{Access as Support, Action, Controls, Goal, Status as State, Suggestion};

fn shown(access: Support, status: Option<State>) -> Head {
    Head {
        goal_controls: Some(Controls {
            access,
            can_start: true,
        }),
        goal: status.map(|status| {
            Box::new(Goal {
                objective: "check shop".into(),
                status,
                budget: Some(1200),
                tokens: Some(300),
                seconds: Some(91),
                created: Some(100),
                updated: Some(160),
            })
        }),
        ..Default::default()
    }
}

fn running(cx: &mut TestAppContext, agent: &str, h: Head) -> Scene {
    let mut scene = Scene::with(cx, Head::default());
    let mut selected = row("a", 1, Status::Idle);
    selected.session = Some("shop-session".into());
    selected.agent = agent.into();
    scene.rows(vec![selected], &[]);
    head(&mut scene, h);
    scene.frame(230);
    scene.asked();
    scene
}

// The project watcher polls for changes after advancing the frame clock.
fn actions(scene: &mut Scene) -> Vec<Request> {
    scene
        .asked()
        .into_iter()
        .filter(|r| !matches!(r, Request::Changes { .. }))
        .collect()
}

fn received(s: &mut Scene, h: Head) {
    s.hear(vec![Word::News(News::Reply {
        to: s.last.get(),
        error: None,
    })]);
    head(s, h);
    s.frame(230);
}

#[gpui::test]
fn goal_actions_keep_the_regular_draft_and_never_implicitly_submit_it(cx: &mut TestAppContext) {
    let mut s = running(cx, "codex", shown(Support::Unknown, None));
    s.write("ordinary draft");
    s.press("thread-goal");
    assert!(
        matches!(actions(&mut s).as_slice(),[Request::Goal { chat,expected,action:Action::Read }]
        if chat=="a" && expected.to.session.as_deref()==Some("shop-session"))
    );
    received(&mut s, shown(Support::Ready, None));
    s.press("goal-edit");
    s.frame(230);
    s.write("check shop");
    s.keys("enter");
    assert_eq!(s.field(), "ordinary draft");
    assert_eq!(actions(&mut s), []);
    s.press("goal-budget");
    s.write("0");
    s.press("goal-start");
    assert_eq!(actions(&mut s), []);
    s.press("goal-budget");
    s.keys("cmd-a");
    s.write("1200");
    s.press("goal-start");
    assert!(
        matches!(actions(&mut s).as_slice(),[Request::Goal {chat,expected,action:Action::Set{objective,budget:Some(1200)}}]
        if chat=="a" && expected.turn==7 && objective=="check shop" && expected.goal.is_none())
    );
    received(&mut s, shown(Support::Ready, Some(State::Active)));
    assert!(!s.sees("goal-start"));
    for (selector, action, after) in [
        ("goal-pause", Action::Pause, Some(State::Paused)),
        ("goal-resume", Action::Resume, Some(State::Active)),
        ("goal-clear", Action::Clear, None),
    ] {
        s.press(selector);
        assert!(
            matches!(actions(&mut s).as_slice(),[Request::Goal {action:what,..}] if *what==action)
        );
        received(&mut s, shown(Support::Ready, after));
    }
    s.press("close-goal");
    assert_eq!(s.field(), "ordinary draft");
    assert!(!s.sees("goal-card") && !s.sees("show-goal"));
}

#[gpui::test]
fn a_read_only_or_unavailable_goal_never_enables_a_mutation(cx: &mut TestAppContext) {
    let mut acp = shown(Support::Ready, Some(State::Active));
    acp.goal_controls = None;
    let mut s = running(cx, "opencode", acp);
    assert!(!s.sees("thread-goal"));
    s.press("show-goal");
    s.frame(230);
    assert!(s.sees("goal-card") && !s.sees("goal-pause") && !s.sees("goal-clear"));
    assert_eq!(actions(&mut s), []);
    s.press("close-goal");
    head(&mut s, shown(Support::Unknown, None));
    s.press("thread-goal");
    assert!(matches!(
        actions(&mut s).as_slice(),
        [Request::Goal {
            action: Action::Read,
            ..
        }]
    ));
    received(&mut s, shown(Support::Unsupported, None));
    assert!(s.sees("goal-hint") && !s.sees("goal-edit") && !s.sees("goal-refresh"));
    s.press("close-goal");
    assert!(!s.sees("thread-goal") && actions(&mut s).is_empty());
}

#[gpui::test]
fn a_suggestion_needs_a_click_and_can_only_fill_an_empty_field(cx: &mut TestAppContext) {
    let prompt = |id: &str| Head {
        suggestion: Some(Box::new(Suggestion {
            id: id.into(),
            text: "try a test".into(),
        })),
        ..Default::default()
    };
    let mut s = running(cx, "claude", prompt("one"));
    assert!(s.sees("use-suggestion") && s.field().is_empty() && actions(&mut s).is_empty());
    s.press("hide-suggestion");
    s.frame(230);
    assert!(!s.sees("use-suggestion"));
    s.write("my words");
    head(&mut s, prompt("two"));
    assert!(!s.sees("use-suggestion") && s.field() == "my words");
    s.keys("cmd-a backspace");
    s.frame(230);
    s.press("attach");
    s.press("use-suggestion");
    s.chose_file("/w/shop/cart.txt");
    assert!(s.desk(|d| d.draft().files.is_empty()));
    assert_eq!(s.field(), "try a test");
    assert_eq!(actions(&mut s), []);
    s.keys("cmd-a backspace");
    assert!(!s.sees("use-suggestion"));
}

#[gpui::test]
fn the_agent_cap_allows_goal_refresh_and_pause_but_never_an_automatic_resume(
    cx: &mut TestAppContext,
) {
    let mut scene = running(cx, "codex", shown(Support::Ready, Some(State::Paused)));
    scene.press("show-goal");
    let _ = actions(&mut scene);
    let work = Work {
        turns: Some(TurnUsage {
            limit: 1,
            active: 1,
            waiting: 0,
        }),
        ..Work::default()
    };
    scene.hear(vec![Word::News(News::Work(Box::new(work)))]);
    assert!(scene.sees("goal-hint") && scene.sees("goal-refresh") && scene.sees("goal-clear"));
    assert!(!scene.sees("goal-resume") && !scene.sees("goal-edit"));
    head(&mut scene, shown(Support::Ready, Some(State::Active)));
    assert!(scene.sees("goal-pause") && !scene.sees("goal-hint"));
    head(&mut scene, shown(Support::Ready, Some(State::Paused)));
    scene.hear(vec![Word::News(News::Work(Box::default()))]);
    assert!(scene.sees("goal-resume") && actions(&mut scene).is_empty());
}
