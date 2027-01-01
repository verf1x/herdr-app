//! Work settings persist. Process handles and one-shot continuations do not.
use super::*;
use std::fs;

mod capacity;

fn settings(before: WorkSettings, after: WorkSettings) -> Request {
    Request::WorkSettings { before, after }
}

#[test]
fn memory_guard_requires_a_fresh_confirmation_and_leaves_the_agent_and_other_commands_alive() {
    let mut rig = Rig::new("memory-guard", USUAL);
    let mut view = rig.view();
    let mut other = rig.view();
    view.begin(&rig, "codex");
    let gate = rig.root.join("agent/hold-step");
    fs::write(&gate, "").unwrap();
    view.send("1", "shell large-command hold-step", true);
    let agent = rig.agent();
    let shell = rig.pid("shell");
    let command = rig.pid("large-pid");
    assert!(alive(command) && alive(shell) && alive(agent));
    let before = WorkSettings::default();
    let after = WorkSettings {
        guard_mib: Some(6),
        ..before
    };
    let start = view.now().work;
    assert!(start.can_guard);
    assert_eq!(start.settings, before);
    assert!(start.warning.is_none());
    assert_eq!(view.ask(settings(before, after)), None);
    let warned = other.till("memory warning", |s| s.work.warning.is_some());
    let warning = warned.work.warning.unwrap();
    assert!(
        warning.mib >= 6 && warning.name.starts_with("stand-in"),
        "{warning:?}"
    );
    assert_eq!(warning.chat, CHAT);
    assert!(
        !serde_json::to_string(&warning)
            .unwrap()
            .contains("--stand-in-allocate")
    );
    assert_eq!(other.ask(settings(before, before)), Some(Refusal::Over));
    let stop = |chat: &str, token: &str| Request::StopLarge {
        chat: chat.into(),
        token: token.into(),
    };
    assert_eq!(
        view.ask(stop("another", &warning.token)),
        Some(Refusal::Over)
    );
    assert_eq!(view.ask(stop(CHAT, "stale")), Some(Refusal::Over));
    assert!(alive(command));
    assert_eq!(view.ask(settings(after, before)), None);
    assert_eq!(view.ask(stop(CHAT, &warning.token)), Some(Refusal::Over));
    assert!(alive(command));
    assert_eq!(view.ask(settings(before, after)), None);
    let warned = view.till("a new confirmation", |s| {
        s.work
            .warning
            .as_ref()
            .is_some_and(|new| new.token != warning.token)
    });
    let token = warned.work.warning.unwrap().token;
    assert_eq!(other.ask(stop(CHAT, &token)), None);
    assert_eq!(view.ask(stop(CHAT, &token)), Some(Refusal::Over));
    until("only the chosen command stopped", || !alive(command));
    assert!(alive(agent) && alive(shell));
    fs::remove_file(gate).unwrap();
    view.answered("shell large-command hold-step");
    rig.crash();
    rig.again();
    let mut back = rig.view();
    let restored = back.till("saved setting", |s| s.work.settings == after);
    assert!(restored.work.warning.is_none());
    assert_eq!(back.ask(stop(CHAT, &token)), Some(Refusal::Over));
    assert_eq!(back.ask(settings(after, before)), None);
}

#[cfg(target_os = "macos")]
#[test]
fn the_mac_sleeps_during_a_question_and_at_idle_but_not_while_running_if_enabled() {
    let rig = Rig::new("work-awake", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "codex");
    let before = WorkSettings::default();
    let after = WorkSettings {
        keep_awake: true,
        ..before
    };
    let gate = rig.root.join("agent/hold-step");
    fs::write(&gate, "").unwrap();
    view.send("1", "hold-step question", true);
    let start = view.till("running", |s| s.head.status == Status::Working);
    assert!(start.work.can_keep_awake && !start.work.awake);
    assert_eq!(view.ask(settings(before, after)), None);
    view.till("assertion", |s| s.work.awake);
    assert_eq!(view.ask(settings(after, before)), None);
    view.till("released", |s| !s.work.awake);
    assert_eq!(view.ask(settings(before, after)), None);
    view.till("assertion restored", |s| s.work.awake);
    fs::remove_file(gate).unwrap();
    view.till("waiting for a person", |s| {
        s.head.status == Status::Blocked && !s.work.awake
    });
    view.stop();
    view.till("idle", |s| s.head.status == Status::Idle && !s.work.awake);
}

fn limit(rig: &Rig, text: &str) -> (View, Seen) {
    let mut view = rig.view();
    view.begin(rig, "codex");
    view.send("1", text, true);
    let broken = view.till("a usage limit", |s| {
        s.row().ended == Ended::Broken
            && matches!(s.problem().map(|p| &p.why), Some(Why::Limit { .. }))
    });
    (view, broken)
}

fn arm(s: &Seen, until: Option<Time>) -> Request {
    Request::ContinueAfterLimit {
        chat: CHAT.into(),
        expected: Box::new(s.row().interruption().unwrap()),
        until,
        russian: true,
    }
}

fn reset(s: &Seen) -> Time {
    s.items.last().and_then(limit_until).unwrap()
}

#[test]
fn opt_in_continues_one_limited_turn_once_at_the_known_reset_without_changing_permissions() {
    let rig = Rig::new("limit-continue", USUAL);
    let (mut view, broken) = limit(&rig, "limit reset 3");
    let at = reset(&broken);
    assert!(broken.work.resumes.is_empty());
    assert_eq!(view.ask(arm(&broken, Some(at + 1))), Some(Refusal::Over));
    assert_eq!(view.ask(arm(&broken, Some(at))), None);
    let another = rig.view();
    another.till("timer visible in another window", |s| {
        s.work.resumes.get(CHAT) == Some(&at)
    });
    assert_eq!(view.ask(arm(&broken, Some(at))), Some(Refusal::Over));
    drop(view);
    let mut current = rig.view();
    current.watch();
    let go = phrases::lang::using(true, || {
        phrases::lang::book::GO_ON_FROM_WHERE_YOU_STOPPED.get()
    });
    let done = current.answered(go);
    assert!(done.work.resumes.is_empty());
    assert_eq!(done.row().session, broken.row().session);
    assert_eq!(done.row().agent, broken.row().agent);
    assert_eq!(done.row().settings, broken.row().settings);
    let sent = done
        .items
        .iter()
        .filter(|i| matches!(i.body, Body::User(_)))
        .collect::<Vec<_>>();
    assert_eq!(sent.len(), 2);
    assert!(sent[1].at >= at);
    assert_eq!(current.ask(arm(&broken, Some(at))), Some(Refusal::Over));
}

#[test]
fn a_limit_without_a_reset_never_schedules_a_guess() {
    let rig = Rig::new("limit-unknown", USUAL);
    let (mut view, broken) = limit(&rig, "limit");
    assert_eq!(broken.items.last().and_then(limit_until), None);
    assert_eq!(
        view.ask(arm(&broken, Some(4_000_000_000_000))),
        Some(Refusal::Over)
    );
    assert!(view.now().work.resumes.is_empty());
}

#[test]
fn cancelling_a_limit_timer_or_sending_manually_removes_the_permission_in_every_window() {
    let rig = Rig::new("limit-cancel", USUAL);
    let (mut first, broken) = limit(&rig, "limit reset 60");
    let at = reset(&broken);
    let mut other = rig.view();
    assert_eq!(first.ask(arm(&broken, Some(at))), None);
    other.till("armed", |s| s.work.resumes.contains_key(CHAT));
    assert_eq!(other.ask(arm(&broken, None)), None);
    first.till("cancelled", |s| s.work.resumes.is_empty());
    assert_eq!(other.ask(arm(&broken, Some(at))), None);
    first.till("armed again", |s| s.work.resumes.contains_key(CHAT));
    first.send("2", "manual", true);
    first.answered("manual");
    other.till("manual message cancelled it", |s| s.work.resumes.is_empty());
    assert_eq!(other.ask(arm(&broken, Some(at))), Some(Refusal::Over));
}

#[test]
fn restarting_the_engine_cancels_the_limit_timer_even_when_the_agent_survives() {
    let mut rig = Rig::new("limit-engine-restart", USUAL);
    let (mut view, broken) = limit(&rig, "limit reset 2");
    let at = reset(&broken);
    assert_eq!(view.ask(arm(&broken, Some(at))), None);
    view.till("armed", |s| s.work.resumes.contains_key(CHAT));
    rig.crash();
    rig.again();
    let mut back = rig.view();
    back.watch();
    back.till("same session", |s| {
        s.problem().is_some() && s.work.resumes.is_empty()
    });
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    std::thread::sleep(Duration::from_millis(at + 200).saturating_sub(now));
    let after = back.now();
    assert_eq!(after.row().turn, broken.row().turn);
    assert!(after.work.resumes.is_empty());
    assert_eq!(
        after
            .items
            .iter()
            .filter(|i| matches!(i.body, Body::User(_)))
            .count(),
        1
    );
}

#[test]
fn changing_settings_or_closing_a_chat_cancels_the_confirmed_limit_turn() {
    let rig = Rig::new("limit-changes", USUAL);
    let (mut view, broken) = limit(&rig, "limit reset 60");
    let at = reset(&broken);
    assert_eq!(view.ask(arm(&broken, Some(at))), None);
    let mut settings = broken.row().settings.clone();
    settings.access = Some(Access::Ask);
    view.set(settings.clone());
    let changed = view.till("different permissions", |s| {
        s.row().settings == settings && s.work.resumes.is_empty()
    });
    assert_eq!(view.ask(arm(&broken, Some(at))), Some(Refusal::Over));
    assert_eq!(view.ask(arm(&changed, Some(at))), None);
    view.till("new choice", |s| s.work.resumes.contains_key(CHAT));
    assert_eq!(view.ask(Request::Close { chat: CHAT.into() }), None);
    view.till("cancelled on close", |s| s.work.resumes.is_empty());
    assert_eq!(view.ask(arm(&changed, Some(at))), Some(Refusal::Over));
    assert!(view.now().rows.iter().all(|row| row.chat != CHAT));
}
