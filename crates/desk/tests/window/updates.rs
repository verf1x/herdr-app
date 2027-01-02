//! The native updater is a controllable host. A mouse press may leave the
//! answer in flight, replace the offer or change the source on the next tick.
use super::*;
use desk::UpdateReply;
use refresh::{Action, Build, Change, Channel, Notice, Offer, Phase, Problem, Report, State};
use std::collections::VecDeque;

type Calls = Rc<RefCell<VecDeque<(Action, UpdateReply)>>>;
fn build(n: u64) -> Build {
    Build {
        repo: refresh::REPOSITORY.into(),
        tag: format!("v1.{n}.0"),
        digest: format!("{n:064x}"),
    }
}
fn offer(n: u64) -> Offer {
    Offer {
        build: build(n),
        notes: "Improved file preview\nKeeps the current work tree".into(),
    }
}
fn start() -> State {
    let mut state = State::default();
    state.record(Change::Installed, build(1), 100);
    state.record(Change::Installed, build(2), 200);
    state.found(offer(3), 300).unwrap();
    state
}
fn service(scene: &mut Scene, state: State) -> Calls {
    let calls = Calls::default();
    let inbox = calls.clone();
    scene.shell.update(&mut scene.cx, |s, cx| {
        s.model.update(cx, |m, cx| {
            m.watch_updates(
                state,
                move |a, _, r| inbox.borrow_mut().push_back((a, r)),
                cx,
            )
        })
    });
    scene.cx.run_until_parked();
    calls
}
fn take(calls: &Calls) -> (Action, UpdateReply) {
    assert_eq!(calls.borrow().len(), 1);
    calls.borrow_mut().pop_front().unwrap()
}
fn answer(s: &mut Scene, reply: UpdateReply, state: &State) {
    reply.finish(Ok(Report {
        state: state.clone(),
        notice: None,
    }));
    s.cx.run_until_parked();
}
fn set(s: &mut Scene, calls: &Calls, state: &mut State) {
    let (a, r) = take(calls);
    let Action::Preferences(settings) = a else {
        panic!("{a:?}")
    };
    state.configure(settings).unwrap();
    answer(s, r, state);
}

#[gpui::test]
fn the_arrow_opens_notes_and_installation_needs_the_same_confirmation_twice(
    cx: &mut TestAppContext,
) {
    let mut s = Scene::with(cx, Head::default());
    let mut state = start();
    let calls = service(&mut s, state.clone());
    s.write("draft");
    assert!(s.sees("update-dot"));
    s.press("updates");
    for id in [
        "upd-current",
        "upd-last",
        "upd-offer",
        "upd-history",
        "upd-notes",
        "upd-install",
        "upd-fetch",
    ] {
        assert!(s.sees(id), "{id}");
    }
    s.press("upd-install");
    assert!(calls.borrow().is_empty());
    s.press("upd-install");
    let (a, r) = take(&calls);
    assert!(matches!(a,Action::Install(ref b) if b==&build(3)));
    for (phase, id) in [
        (Phase::Fetching, "upd-downloading"),
        (Phase::Verifying, "upd-verifying"),
        (Phase::Installing, "upd-installing"),
    ] {
        r.progress(phase);
        s.cx.run_until_parked();
        assert!(s.sees(id));
        s.press("upd-check");
        s.press("upd-install");
        assert!(calls.borrow().is_empty());
    }
    s.press("upd-close");
    s.press("updates");
    assert!(s.sees("upd-installing"));
    state.record(Change::Installed, build(3), 400);
    answer(&mut s, r, &state);
    assert!(!s.sees("update-dot") && !s.sees("upd-install"));
    s.press("upd-rollback");
    assert!(calls.borrow().is_empty());
    s.press("upd-rollback");
    let (a, r) = take(&calls);
    assert!(matches!(a,Action::Restore(ref b) if b==&build(2)));
    state.record(Change::Restored, build(2), 500);
    answer(&mut s, r, &state);
    s.keys("escape");
    s.write("!");
    assert_eq!(s.field(), "draft!");
}

#[gpui::test]
fn only_stable_and_manual_checks_are_available(
    cx: &mut TestAppContext,
) {
    let mut s = Scene::with(cx, Head::default());
    let mut state = start();
    let calls = service(&mut s, state.clone());
    s.press("updates");
    for id in ["upd-custom", "upd-preview", "upd-main"] {
        assert!(!s.sees(id));
    }
    for (id, ch) in [
        ("upd-off", Channel::Off),
        ("upd-release", Channel::Release),
    ] {
        s.press(id);
        set(&mut s, &calls, &mut state);
        assert_eq!(state.settings.channel, ch);
        assert!(!s.sees("upd-trust"));
    }
    for (id, h) in [
        ("upd-h1", 1),
        ("upd-h6", 6),
        ("upd-h12", 12),
        ("upd-h24", 24),
    ] {
        s.press(id);
        set(&mut s, &calls, &mut state);
        assert_eq!(state.settings.hours, h);
    }
    s.press("upd-notify");
    set(&mut s, &calls, &mut state);
    assert!(!state.settings.notify && !state.settings.prefetch);
    s.press("upd-prefetch");
    set(&mut s, &calls, &mut state);
    assert!(!state.settings.notify && state.settings.prefetch);
    s.press("upd-check");
    let (a, r) = take(&calls);
    assert!(matches!(a, Action::Check));
    state.checked = Some(500);
    answer(&mut s, r, &state);
    assert!(s.sees("upd-latest"));
}

#[gpui::test]
fn fetch_queue_cancel_later_and_skip_keep_the_identity_of_the_offer(cx: &mut TestAppContext) {
    let mut s = Scene::with(cx, Head::default());
    let mut state = start();
    let calls = service(&mut s, state.clone());
    s.press("updates");
    s.press("upd-fetch");
    let (a, r) = take(&calls);
    assert!(matches!(a,Action::Fetch(ref b) if b==&build(3)));
    state.cached = Some(build(3));
    answer(&mut s, r, &state);
    assert!(s.sees("upd-cached"));
    s.press("upd-queue");
    assert!(calls.borrow().is_empty());
    s.press("upd-queue");
    let (a, r) = take(&calls);
    assert!(matches!(a,Action::Queue(ref b) if b==&build(3)));
    state.queue(&build(3)).unwrap();
    answer(&mut s, r, &state);
    assert!(!s.sees("upd-install"));
    s.press("upd-cancel");
    let (a, r) = take(&calls);
    assert!(matches!(a,Action::Cancel(ref b) if b==&build(3)));
    state.cancel(&build(3)).unwrap();
    answer(&mut s, r, &state);
    s.press("upd-later");
    let (a, r) = take(&calls);
    assert!(matches!(a,Action::Later(ref b) if b==&build(3)));
    state.later(&build(3), feed::now() / 1000).unwrap();
    answer(&mut s, r, &state);
    assert!(!s.sees("update-dot"));
    s.press("upd-skip");
    let (a, r) = take(&calls);
    assert!(matches!(a,Action::Skip(ref b) if b==&build(3)));
    state.skip(&build(3)).unwrap();
    answer(&mut s, r, &state);
    assert!(!s.sees("update-dot"));
}

#[gpui::test]
fn a_new_build_dismisses_confirmation_and_ticks_are_quiet_offline(cx: &mut TestAppContext) {
    let mut s = Scene::with(cx, Head::default());
    let mut state = start();
    let calls = service(&mut s, state.clone());
    s.press("updates");
    s.press("upd-install");
    s.pass(11_999);
    assert!(calls.borrow().is_empty());
    s.pass(1);
    let (a, r) = take(&calls);
    assert!(matches!(a, Action::Tick));
    state.found(offer(4), 500).unwrap();
    r.finish(Ok(Report {
        state: state.clone(),
        notice: Some(Notice::Available(build(4))),
    }));
    s.cx.run_until_parked();
    assert!(s.model(|m| m.notice().unwrap().body.contains("v1.4.0")));
    s.press("upd-install");
    assert!(calls.borrow().is_empty());
    s.pass(899_999);
    assert!(calls.borrow().is_empty());
    s.pass(1);
    let (a, r) = take(&calls);
    assert!(matches!(a, Action::Tick));
    r.finish(Err(Problem::Download));
    s.cx.run_until_parked();
    assert!(!s.sees("upd-error") && s.model(|m| m.notice().is_none()));
}

#[gpui::test]
fn trial_does_not_contact_releases_and_manual_failures_can_be_retried(cx: &mut TestAppContext) {
    let mut s = Scene::with(cx, Head::default());
    s.press("updates");
    assert!(s.sees("upd-trial") && !s.sees("upd-install") && !s.sees("upd-check"));
    s.press("upd-close");
    let state = start();
    let calls = service(&mut s, state.clone());
    s.press("updates");
    for error in [
        Problem::NoBuild,
        Problem::Busy("shop".into()),
        Problem::MissingGh,
        Problem::Locked,
        Problem::Proof,
        Problem::Changed,
    ] {
        s.press("upd-check");
        let (a, r) = take(&calls);
        assert!(matches!(a, Action::Check));
        r.finish(Err(error));
        s.cx.run_until_parked();
        assert!(s.sees("upd-error"));
    }
    s.press("upd-check");
    let (_, r) = take(&calls);
    answer(&mut s, r, &state);
    assert!(!s.sees("upd-error"));
}

#[gpui::test]
fn the_scheduled_version_reports_failure_or_reopens_its_history(cx: &mut TestAppContext) {
    let mut s = Scene::with(cx, Head::default());
    let mut state = start();
    state.queue(&build(3)).unwrap();
    let calls = service(&mut s, state.clone());
    s.pass(12_000);
    let (a, r) = take(&calls);
    assert!(matches!(a, Action::Tick));
    state.cancel(&build(3)).unwrap();
    r.finish(Ok(Report {
        state: state.clone(),
        notice: Some(Notice::Failed(build(3), Problem::Startup)),
    }));
    s.cx.run_until_parked();
    assert!(s.model(|m| m.notice().unwrap().body.contains("v1.3.0")));
    s.press("notice: Update failed");
    s.press("updates");
    s.press("upd-queue");
    s.press("upd-queue");
    let (a, r) = take(&calls);
    assert!(matches!(a,Action::Queue(ref b) if b == &build(3)));
    state.queue(&build(3)).unwrap();
    answer(&mut s, r, &state);
    s.press("upd-close");
    s.pass(900_000);
    let (a, r) = take(&calls);
    assert!(matches!(a, Action::Tick));
    state.record(Change::Installed, build(3), 500);
    r.finish(Ok(Report {
        state,
        notice: Some(Notice::Installed(build(3))),
    }));
    s.cx.run_until_parked();
    assert!(s.model(|m| m.notice().unwrap().body.contains("v1.3.0")));
    s.press("notice: Herdr Native updated");
    assert!(s.sees("upd-rollback") && !s.sees("upd-install"));
}
