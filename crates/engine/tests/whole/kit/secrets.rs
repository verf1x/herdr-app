//! Only form metadata crosses a real private kit connection.
use super::*;
use std::process::{Child, Stdio};
use talk::secrets::{Notice, Step};

const ASK: &[&str] = &[
    "secret",
    "request",
    "SHOP_KEY",
    "SITE_ID",
    "--purpose",
    "Test the shop",
];

fn watching(view: &mut View, yes: bool) {
    assert_eq!(
        view.ask(Request::Viewing {
            chat: yes.then(|| CHAT.into())
        }),
        None
    );
}
fn busy() -> (Rig, View) {
    let rig = Rig::new("private-form", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("1", "hold stream", true);
    view.till("the live agent", |s| s.texts().contains(&"Working"));
    (rig, view)
}
fn request(rig: &Rig) -> Child {
    command(rig, CHAT)
        .args(ASK)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}
fn ticket(view: &View, after: usize) -> String {
    let sent = view.till("a private card", |s| s.secrets.len() > after);
    let Notice::Open(card) = &sent.secrets[after] else {
        panic!("expected a form")
    };
    assert_eq!(card.form.names, ["SHOP_KEY", "SITE_ID"]);
    assert_eq!(card.form.purpose, "Test the shop");
    assert_eq!(card.chat, CHAT);
    assert_eq!(card.agent, "claude");
    assert_eq!(card.turn, 1);
    card.ticket.clone()
}
fn closed(view: &View, ticket: &str) {
    view.till("the card closes", |s| {
        s.secrets.contains(&Notice::Closed {
            ticket: ticket.to_owned(),
        })
    });
}
fn reply(view: &mut View, ticket: &str, step: Step) -> Option<Refusal> {
    view.ask(Request::Secret {
        ticket: ticket.to_owned(),
        step,
    })
}

#[test]
fn one_window_claims_a_private_form_and_only_names_return_to_the_caller() {
    let (rig, mut left) = busy();
    let mut right = rig.view();
    let mut later = rig.view();
    watching(&mut left, true);
    watching(&mut right, true);
    let child = request(&rig);
    let id = ticket(&left, 0);
    assert_eq!(ticket(&right, 0), id);
    assert!(run(&rig, CHAT, ASK).unwrap_err().contains("already open"));
    watching(&mut later, true);
    assert!(later.now().secrets.is_empty());
    assert_eq!(reply(&mut later, &id, Step::Claim), Some(Refusal::Over));
    assert_eq!(reply(&mut right, &id, Step::Saved), Some(Refusal::Over));
    assert_eq!(reply(&mut left, &id, Step::Claim), None);
    closed(&right, &id);
    for step in [Step::Decline, Step::Claim, Step::Saved] {
        assert_eq!(reply(&mut right, &id, step), Some(Refusal::Over));
    }
    assert_eq!(reply(&mut left, &id, Step::Claim), Some(Refusal::Over));
    assert_eq!(reply(&mut left, &id, Step::Saved), None);
    closed(&left, &id);
    assert_eq!(reply(&mut left, &id, Step::Saved), Some(Refusal::Over));
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        "Saved names: SHOP_KEY, SITE_ID. Do not read the file or print the values."
    );
    assert!(
        !run(&rig, CHAT, &["read", CHAT, "--all"])
            .unwrap()
            .contains("SHOP_KEY")
    );
    assert!(left.now().head.asks.is_empty());
    assert!(later.now().secrets.is_empty());
}

#[test]
fn changing_pages_dropping_the_client_and_ending_the_turn_retire_private_forms() {
    let (rig, mut window) = busy();
    assert!(run(&rig, CHAT, ASK).unwrap_err().contains("desktop window"));
    watching(&mut window, true);
    assert!(run(&rig, "", ASK).unwrap_err().contains("active thread"));
    let first = request(&rig);
    let old = ticket(&window, 0);
    watching(&mut window, false);
    closed(&window, &old);
    assert!(!first.wait_with_output().unwrap().status.success());
    watching(&mut window, true);
    let mut second = request(&rig);
    let next = ticket(&window, 2);
    assert_eq!(reply(&mut window, &old, Step::Decline), Some(Refusal::Over));
    second.kill().unwrap();
    second.wait().unwrap();
    closed(&window, &next);
    let last = request(&rig);
    let ticket = ticket(&window, 4);
    std::fs::write(rig.root.join("agent/retry-go"), "go").unwrap();
    window.answered("hold stream");
    closed(&window, &ticket);
    assert_eq!(
        reply(&mut window, &ticket, Step::Claim),
        Some(Refusal::Over)
    );
    assert!(!last.wait_with_output().unwrap().status.success());
    assert!(
        run(&rig, CHAT, ASK)
            .unwrap_err()
            .contains("active agent turn")
    );
}

#[test]
fn a_private_request_does_not_follow_the_agent_across_an_engine_restart() {
    let (mut rig, mut window) = busy();
    watching(&mut window, true);
    let child = request(&rig);
    let old = ticket(&window, 0);
    assert_eq!(reply(&mut window, &old, Step::Claim), None);
    rig.crash();
    assert!(!child.wait_with_output().unwrap().status.success());
    rig.again();
    let mut new = rig.view();
    new.watch();
    watching(&mut new, true);
    assert!(new.now().secrets.is_empty());
    assert_eq!(reply(&mut new, &old, Step::Saved), Some(Refusal::Over));
    std::fs::write(rig.root.join("agent/retry-go"), "go").unwrap();
    new.answered("hold stream");
}

#[test]
fn keys_and_purpose_are_validated_without_repeating_invalid_values_in_diagnostics() {
    let rig = Rig::new("form-args", USUAL);
    for input in [
        &["secret", "request", "SHOP_KEY=sample-value"][..],
        &["secret", "request", "SHOP_KEY", "shop_key"],
        &["secret", "request", "KEY", "--purpose", "one\ntwo"],
        &[
            "secret",
            "request",
            "KEY",
            "--purpose",
            "one",
            "--purpose",
            "two",
        ],
        &["secret", "request", "KEY", "--write-env", "file"],
    ] {
        let why = run(&rig, CHAT, input).unwrap_err();
        assert!(!why.contains("sample-value"));
    }
}
