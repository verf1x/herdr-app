use super::*;
use std::fs;
use talk::naming::{Outcome, Proposal, Target};

fn open(rig: &Rig) -> (View, Proposal) {
    let mut view = rig.view();
    view.begin(rig, "codex");
    view.send("1", "private text", true);
    view.answered("private text");
    let ready = view.till("the thread and the chosen model", |s| {
        s.row().status == Status::Idle
            && s.agents
                .iter()
                .any(|a| a.agent == "codex" && a.models.iter().any(|m| m.id == "big"))
    });
    assert!(!rig.root.join("agent/title-ready").exists());
    let proposal = Proposal {
        target: Target::new(ready.row()).unwrap(),
        model: "big".into(),
        subject: "Shop checkout".into(),
        style: "Short".into(),
    };
    (view, proposal)
}

fn ask(view: &mut View, ticket: u64, proposal: &Proposal) {
    assert_eq!(
        view.ask(Request::SuggestTitle {
            ticket,
            proposal: Box::new(proposal.clone())
        }),
        None
    );
}

fn outcome(view: &View, ticket: u64) -> Outcome {
    let response = view.till("a title proposal", |s| {
        s.title_suggestions.iter().any(|(id, _)| *id == ticket)
    });
    response
        .title_suggestions
        .into_iter()
        .find(|(id, _)| *id == ticket)
        .unwrap()
        .1
}

fn apply(view: &mut View, expected: &Target, name: &str) -> Option<Refusal> {
    view.ask(Request::RenameIf {
        expected: Box::new(expected.clone()),
        name: name.into(),
    })
}

fn rename(view: &mut View, name: &str) {
    assert_eq!(
        view.ask(Request::Rename {
            chat: CHAT.into(),
            name: name.into()
        }),
        None
    );
    view.till("renamed", |s| s.row().title == Title::Words(name.into()));
}

#[test]
fn one_confirmed_title_does_not_add_a_turn_and_survives_restart() {
    let mut rig = Rig::new("one-title", USUAL);
    let (mut view, proposal) = open(&rig);
    let before = view.now();
    ask(&mut view, 1, &proposal);
    assert_eq!(outcome(&view, 1), Outcome::Suggested("Cart layout".into()));
    assert_eq!(view.now().items, before.items);
    assert_eq!(view.now().row().title, before.row().title);
    let line = fs::read_to_string(rig.root.join("agent/title-request")).unwrap();
    assert_eq!(
        serde_json::from_str::<String>(line.trim()).unwrap(),
        proposal.prompt().unwrap()
    );
    assert_eq!(apply(&mut view, &proposal.target, "Cart layout"), None);
    let saved = view.till("confirmed title", |s| {
        s.row().title == Title::Words("Cart layout".into())
    });
    assert!(saved.row().name_revision > proposal.target.revision);
    assert_eq!(saved.items, before.items);
    assert_eq!(saved.row().turn, before.row().turn);
    assert_eq!(
        apply(&mut view, &proposal.target, "Override"),
        Some(Refusal::Over)
    );
    rig.crash();
    rig.again();
    let again = rig.view();
    let restored = again.till("confirmed title after restart", |s| {
        s.rows.iter().any(|r| r.chat == CHAT)
    });
    assert_eq!(restored.row().name_revision, saved.row().name_revision);
    assert_eq!(restored.row().title, saved.row().title);
}

#[test]
fn an_unsafe_title_thread_a_missing_model_and_an_invalid_reply_leave_the_name_untouched() {
    let rig = Rig::new("safe-title", USUAL);
    let (mut view, proposal) = open(&rig);
    let mut missing = proposal.clone();
    missing.model = "missing".into();
    ask(&mut view, 1, &missing);
    assert_eq!(outcome(&view, 1), Outcome::Unavailable);
    assert!(!rig.root.join("agent/title-ready").exists());
    let unsafe_mode = rig.root.join("agent/unsafe-title");
    fs::write(&unsafe_mode, "").unwrap();
    ask(&mut view, 2, &proposal);
    assert_eq!(outcome(&view, 2), Outcome::Unavailable);
    assert!(!rig.root.join("agent/title-request").exists());
    fs::remove_file(unsafe_mode).unwrap();
    fs::write(rig.root.join("agent/bad-title"), "").unwrap();
    ask(&mut view, 3, &proposal);
    assert_eq!(outcome(&view, 3), Outcome::Unavailable);
    assert_eq!(view.now().row().title, proposal.target.title);
}

#[test]
fn a_new_name_blocks_the_old_prompt_even_when_another_window_puts_it_back() {
    let rig = Rig::new("race-title", USUAL);
    let (mut view, proposal) = open(&rig);
    let mut other = rig.view();
    let Title::Words(original) = &proposal.target.title else {
        panic!()
    };
    let gate = rig.root.join("agent/title-pause");
    fs::write(&gate, "").unwrap();
    ask(&mut view, 1, &proposal);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !rig.root.join("agent/title-ready").exists() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    ask(&mut other, 2, &proposal);
    assert_eq!(outcome(&other, 2), Outcome::Busy);
    rename(&mut other, "Manual name");
    rename(&mut other, original);
    fs::remove_file(gate).unwrap();
    assert_eq!(outcome(&view, 1), Outcome::Changed);
    assert!(!rig.root.join("agent/title-request").exists());
    assert_eq!(
        apply(&mut view, &proposal.target, "Override"),
        Some(Refusal::Over)
    );
    ask(&mut view, 3, &proposal);
    assert_eq!(outcome(&view, 3), Outcome::Changed);
    assert_eq!(view.now().row().title, proposal.target.title);
    assert!(view.now().row().name_revision > proposal.target.revision);
}

#[test]
fn a_paused_engine_does_not_start_a_title_job() {
    let rig = Rig::new("paused-title", USUAL);
    let (mut view, proposal) = open(&rig);
    let before = view.now().work.settings;
    let after = WorkSettings {
        turn_limit: Some(TurnLimit::Fixed(0)),
        ..before
    };
    assert_eq!(view.ask(Request::WorkSettings { before, after }), None);
    view.till("paused", |s| s.work.settings == after);
    ask(&mut view, 1, &proposal);
    assert_eq!(outcome(&view, 1), Outcome::Busy);
    assert!(!rig.root.join("agent/title-ready").exists());
}
