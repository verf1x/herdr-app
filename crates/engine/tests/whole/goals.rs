use super::*;
use talk::goal::{Access as Support, Action, Status as State, Target};

fn request(seen: &Seen, action: Action) -> Request {
    Request::Goal {
        chat: CHAT.into(),
        expected: Box::new(Target::new(seen.row(), seen.head.goal.as_deref())),
        action,
    }
}

fn support(s: &Seen, access: Support) -> bool {
    s.head.goal_controls.is_some_and(|c| c.access == access)
}

fn set() -> Action {
    Action::Set {
        objective: "check shop".into(),
        budget: Some(1200),
    }
}

fn started(rig: &Rig, view: &mut View) -> Seen {
    view.begin(rig, "codex");
    view.send("first", "shop", false);
    view.answered("shop");
    view.till("live provider", |s| {
        s.row().session.is_some() && s.row().status == Status::Idle && support(s, Support::Unknown)
    })
}

#[test]
fn the_host_takes_one_explicit_goal_even_across_a_crash() {
    let mut rig = Rig::new("goals-host", USUAL);
    let home = rig.root.join("agent");
    let calls = home.join("goal-calls");
    let hold = home.join("hold-goal");
    let mut view = rig.view();
    let seen = started(&rig, &mut view);
    assert!(!calls.exists());
    assert_eq!(view.ask(request(&seen, set())), Some(Refusal::PendingWork));
    assert_eq!(view.ask(request(&seen, Action::Read)), None);
    let ready = view.till("goal access", |s| support(s, Support::Ready));
    let activate = request(&ready, set());
    std::fs::write(&hold, "").unwrap();
    assert_eq!(view.ask(activate.clone()), None);
    let waiting = view.till("single outstanding goal", |s| support(s, Support::Pending));
    until("provider took the request", || {
        std::fs::read_to_string(&calls)
            .unwrap_or_default()
            .contains("thread/goal/set")
    });
    assert_eq!(
        view.ask(request(&waiting, set())),
        Some(Refusal::PendingWork)
    );
    rig.crash();
    rig.again();
    view = rig.view();
    view.watch();
    view.till("the previous request still pending", |s| {
        support(s, Support::Pending)
    });
    std::fs::remove_file(hold).unwrap();
    let active = view.till("the provider's goal", |s| {
        support(s, Support::Ready)
            && s.head
                .goal
                .as_deref()
                .is_some_and(|g| g.status == State::Active)
    });
    assert_eq!(active.head.goal.as_ref().unwrap().budget, Some(1200));
    assert_eq!(view.ask(activate), Some(Refusal::Over));
    assert_eq!(view.ask(request(&active, Action::Pause)), None);
    let paused = view.till("paused goal", |s| {
        support(s, Support::Ready)
            && s.head
                .goal
                .as_deref()
                .is_some_and(|g| g.status == State::Paused)
    });
    assert_eq!(view.ask(request(&paused, Action::Resume)), None);
    let resumed = view.till("resumed goal", |s| {
        support(s, Support::Ready)
            && s.head
                .goal
                .as_deref()
                .is_some_and(|g| g.status == State::Active)
    });
    assert_eq!(view.ask(request(&resumed, Action::Clear)), None);
    let clear = view.till("cleared goal", |s| {
        support(s, Support::Ready) && s.head.goal.is_none()
    });
    assert_eq!(clear.texts(), ["Done: shop"]);
    assert_eq!(
        std::fs::read_to_string(calls)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        [
            "thread/goal/get",
            "thread/goal/set",
            "thread/goal/set",
            "thread/goal/set",
            "thread/goal/clear"
        ]
    );
}

#[test]
fn a_goal_cannot_reuse_different_permissions_or_a_different_session() {
    let rig = Rig::new("goal-permissions", USUAL);
    let mut view = rig.view();
    let live = started(&rig, &mut view);
    assert_eq!(view.ask(request(&live, Action::Read)), None);
    let ready = view.till("can set a goal", |s| {
        s.head
            .goal_controls
            .is_some_and(|c| c.can_start && c.access == Support::Ready)
    });
    let mut wrong = request(&ready, set());
    if let Request::Goal { expected, .. } = &mut wrong {
        expected.to.session = Some("other".into());
    }
    assert_eq!(view.ask(wrong), Some(Refusal::Over));
    let mut settings = ready.row().settings.clone();
    settings.access = Some(Access::Full);
    assert_eq!(
        view.ask(Request::Set {
            chat: CHAT.into(),
            settings: settings.clone()
        }),
        None
    );
    let changed = view.till("new choice not applied yet", |s| {
        s.row().settings == settings && s.head.goal_controls.is_some_and(|c| !c.can_start)
    });
    assert_eq!(view.ask(request(&ready, set())), Some(Refusal::Over));
    assert_eq!(
        view.ask(request(&changed, set())),
        Some(Refusal::PendingWork)
    );
    assert_eq!(
        std::fs::read_to_string(rig.root.join("agent/goal-calls"))
            .unwrap()
            .trim(),
        "thread/goal/get"
    );
}

#[test]
fn a_provider_that_refuses_goals_keeps_its_normal_chat() {
    let rig = Rig::new("goal-refused", USUAL);
    let mut view = rig.view();
    let live = started(&rig, &mut view);
    std::fs::write(rig.root.join("agent/disable-goals"), "").unwrap();
    assert_eq!(view.ask(request(&live, Action::Read)), None);
    let refused = view.till("no goal API", |s| support(s, Support::Unsupported));
    assert_eq!(
        view.ask(request(&refused, set())),
        Some(Refusal::PendingWork)
    );
    view.send("next", "site", false);
    assert_eq!(view.answered("site").texts(), ["Done: shop", "Done: site"]);
}

#[test]
fn a_suggestion_from_claude_is_never_an_extra_turn() {
    let rig = Rig::new("suggested-prompt", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    std::fs::write(rig.root.join("agent/suggest-next"), "").unwrap();
    view.send("first", "shop", false);
    let seen = view.till("explicit suggestion", |s| s.head.suggestion.is_some());
    assert_eq!(
        seen.head.suggestion.as_deref().unwrap().text,
        "check the cart"
    );
    assert_eq!(seen.texts(), ["Done: shop"]);
    assert!(seen.head.queue.is_empty() && seen.head.goal_controls.is_none());
    view.send("next", "website", false);
    let next = view.answered("website");
    assert_eq!(next.texts(), ["Done: shop", "Done: website"]);
    assert!(next.head.suggestion.is_none());
}
