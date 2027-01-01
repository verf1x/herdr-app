//! These clients own different chats of the same engine.
use super::*;
use talk::wire::{TurnLimit, TurnUsage};

fn session(rig: &Rig, chat: &str, agent: &str) -> View {
    let mut view = rig.view();
    assert_eq!(
        view.ask(Request::New {
            chat: chat.into(),
            agent: agent.into(),
            folder: rig.root.join("work").display().to_string(),
            settings: Settings::default(),
        }),
        None
    );
    view.turn_to(chat);
    view
}

fn change(view: &mut View, turn_limit: Option<TurnLimit>) {
    let before = view.now().work.settings;
    let after = WorkSettings {
        turn_limit,
        ..before
    };
    assert_eq!(view.ask(settings(before, after)), None);
    view.till("the same cap for every client", |s| {
        s.work.settings == after
    });
}

fn counts(view: &View, limit: u16, active: usize, waiting: usize) {
    view.till("active and waiting counts", |s| {
        s.work.turns
            == Some(TurnUsage {
                limit,
                active,
                waiting,
            })
    });
}

fn question(view: &View) {
    view.till("a question during this turn", |s| {
        s.head.status == Status::Blocked && !s.head.asks.is_empty()
    });
}

fn blocked(view: &View, cap: u16, text: &str) -> Seen {
    view.till("an editable message waiting for its turn", |s| {
        s.head.waiting_slot == Some(cap)
            && s.head.status == Status::Idle
            && s.head
                .queue
                .first()
                .is_some_and(|m| !m.now && m.text == text)
    })
}

#[test]
fn an_answer_is_not_a_new_turn_and_pausing_never_stops_the_running_agent() {
    let rig = Rig::new("cap-answer", USUAL);
    let mut one = session(&rig, "shop", "claude");
    let mut two = session(&rig, "site", "codex");
    change(&mut one, Some(TurnLimit::Fixed(1)));
    one.send("a", "ask", true);
    question(&one);
    two.send("b", "next", true);
    let queued = blocked(&two, 1, "next");
    assert!(queued.items.is_empty() && queued.row().session.is_none());
    counts(&one, 1, 1, 1);
    change(&mut two, Some(TurnLimit::Fixed(0)));
    counts(&one, 0, 1, 1);
    one.answer(Answer::Allow);
    one.answered("ask");
    counts(&two, 0, 0, 1);
    blocked(&two, 0, "next");
    assert_eq!(
        two.ask(Request::EditQueue {
            chat: "site".into(),
            agent: "codex".into(),
            message: "b".into(),
            ticket: "edit".into()
        }),
        None
    );
    counts(&two, 0, 0, 0);
    two.send("c", "edited", true);
    blocked(&two, 0, "edited");
    change(&mut one, None);
    two.answered("edited");
    let clear = two.till("resume unlimited", |s| {
        s.work.turns.is_none() && s.head.waiting_slot.is_none()
    });
    assert_eq!(clear.texts(), ["Done: edited"]);
}

#[test]
fn a_paused_queue_resumes_in_request_order_even_after_a_restart() {
    let mut rig = Rig::new("cap-restart", USUAL);
    let mut one = session(&rig, "z-shop", "claude");
    let mut two = session(&rig, "a-site", "codex");
    change(&mut one, Some(TurnLimit::Fixed(0)));
    one.send("a", "ask", false);
    blocked(&one, 0, "ask");
    two.send("b", "site", true);
    blocked(&two, 0, "site");
    counts(&one, 0, 0, 2);
    rig.crash();
    rig.again();
    let mut one = rig.view();
    one.turn_to("z-shop");
    let mut two = rig.view();
    two.turn_to("a-site");
    blocked(&one, 0, "ask");
    blocked(&two, 0, "site");
    counts(&one, 0, 0, 2);
    change(&mut one, Some(TurnLimit::Fixed(1)));
    question(&one);
    counts(&two, 1, 1, 1);
    blocked(&two, 1, "site");
    one.answer(Answer::Allow);
    one.answered("ask");
    two.answered("site");
    counts(&one, 1, 0, 0);
}

#[test]
fn a_ready_host_must_wait_too_and_an_active_turn_can_still_be_stopped() {
    let rig = Rig::new("cap-warm", USUAL);
    let mut one = session(&rig, "shop", "claude");
    let mut two = session(&rig, "site", "codex");
    two.send("a", "first", true);
    two.answered("first");
    change(&mut two, Some(TurnLimit::Fixed(1)));
    one.send("ask", "ask", true);
    question(&one);
    two.send("b", "second", true);
    let warm = blocked(&two, 1, "second");
    assert_eq!(warm.texts(), ["Done: first"]);
    counts(&two, 1, 1, 1);
    one.stop();
    two.answered("second");
    counts(&one, 1, 0, 0);
    change(&mut one, Some(TurnLimit::Auto));
    let cores = one.now().work.processors;
    assert!(cores > 0);
    counts(&two, cores, 0, 0);
    assert_eq!(
        two.ask(settings(WorkSettings::default(), WorkSettings::default())),
        Some(Refusal::Over)
    );
}

#[test]
fn pausing_prevents_an_explicit_goal_from_starting_but_allows_reading_it() {
    use talk::goal::{Access, Action, Target};
    let rig = Rig::new("cap-goal", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "codex");
    view.send("1", "shop", true);
    view.answered("shop");
    let started = view.till("goal access", |s| {
        s.row().session.is_some() && s.head.goal_controls.is_some()
    });
    let request = |s: &Seen, action| Request::Goal {
        chat: CHAT.into(),
        expected: Box::new(Target::new(s.row(), s.head.goal.as_deref())),
        action,
    };
    change(&mut view, Some(TurnLimit::Fixed(0)));
    assert_eq!(view.ask(request(&started, Action::Read)), None);
    let ready = view.till("ready", |s| {
        s.head
            .goal_controls
            .is_some_and(|c| c.access == Access::Ready)
    });
    let set = request(
        &ready,
        Action::Set {
            objective: "check shop".into(),
            budget: Some(1200),
        },
    );
    assert_eq!(view.ask(set), Some(Refusal::PendingWork));
    counts(&view, 0, 0, 0);
    assert!(
        !fs::read_to_string(rig.root.join("agent/goal-calls"))
            .unwrap_or_default()
            .contains("thread/goal/set")
    );
}

#[test]
fn send_now_and_join_reorder_only_the_waiting_chat_without_taking_a_slot() {
    let rig = Rig::new("cap-queue", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    change(&mut view, Some(TurnLimit::Fixed(0)));
    view.send("1", "shop", true);
    blocked(&view, 0, "shop");
    view.send("2", "site", true);
    let queue = view.till("two waiting", |s| s.head.queue.len() == 2);
    assert_eq!(
        view.ask(Request::Deliver {
            chat: CHAT.into(),
            turn: queue.row().turn,
            message: "2".into(),
            target: None
        }),
        None
    );
    let promoted = blocked(&view, 0, "site");
    let join = |s: &Seen| Request::JoinQueue {
        chat: CHAT.into(),
        ticket: "joined".into(),
        to: Box::new(s.row().into()),
        turn: s.row().turn,
        expected: s.head.queue.clone(),
    };
    assert_eq!(view.ask(join(&queue)), Some(Refusal::PendingWork));
    assert_eq!(view.ask(join(&promoted)), None);
    let combined = blocked(&view, 0, "site\n\nshop");
    assert_eq!(combined.head.queue.len(), 1);
    counts(&view, 0, 0, 1);
    change(&mut view, None);
    let delivered = view.answered("site\n\nshop");
    assert!(delivered.said("joined").is_some() && delivered.said("1").is_none());
}

#[test]
fn a_scheduled_file_is_checked_after_the_last_slot_wait() {
    use talk::dispatch::{Paused, When};
    let rig = Rig::new("cap-files", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "codex");
    view.send("1", "shop", true);
    view.answered("shop");
    let seen = view.till("a resumable chat", |s| {
        s.row().session.is_some() && s.row().status == Status::Idle
    });
    let path = rig.root.join("work/cart.txt");
    fs::write(&path, "shop").unwrap();
    change(&mut view, Some(TurnLimit::Fixed(0)));
    let future = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as Time
        + 60_000;
    let message = Message {
        id: "later".into(),
        text: "check".into(),
        files: vec![path.display().to_string()],
        now: false,
    };
    assert_eq!(
        view.ask(Request::Schedule {
            chat: CHAT.into(),
            message,
            to: Box::new(seen.row().into()),
            when: When::At(future)
        }),
        None
    );
    assert_eq!(
        view.ask(Request::SendEarly {
            chat: CHAT.into(),
            message: "later".into()
        }),
        None
    );
    view.till("due but still in the tray", |s| {
        s.head
            .later
            .as_ref()
            .is_some_and(|p| p.at < future && p.paused.is_none())
    });
    fs::rename(&path, rig.root.join("original")).unwrap();
    fs::write(&path, "site").unwrap();
    change(&mut view, None);
    let held = view.till("replacement held for review", |s| {
        s.head
            .later
            .as_ref()
            .is_some_and(|p| p.paused == Some(Paused::Changed))
    });
    assert!(held.said("later").is_none() && held.head.queue.is_empty());
}

#[test]
fn closing_one_waiting_chat_and_reopening_another_does_not_leave_a_ticket() {
    let rig = Rig::new("cap-replace", USUAL);
    let mut shop = session(&rig, "shop", "claude");
    let mut site = session(&rig, "site", "codex");
    change(&mut shop, Some(TurnLimit::Fixed(0)));
    shop.send("a", "review", true);
    blocked(&shop, 0, "review");
    let stop = |chat: &str, turn| Request::StopAndClose {
        chat: chat.into(),
        turn,
    };
    let first = shop.till("first held turn", |s| s.row().turn == 1);
    assert_eq!(shop.ask(stop("shop", first.row().turn)), None);
    counts(&site, 0, 0, 0);
    site.send("b", "next", true);
    blocked(&site, 0, "next");
    let second = site.till("second held turn", |s| s.row().turn == 1);
    counts(&site, 0, 0, 1);
    for (id, request) in [
        (71, stop("site", second.row().turn)),
        (
            72,
            Request::Reopen {
                chat: "shop".into(),
            },
        ),
    ] {
        site.raw(serde_json::to_value(Call { id, request }).unwrap());
    }
    assert_eq!(site.reply(71), None);
    assert_eq!(site.reply(72), None);
    counts(&site, 0, 0, 0);
    site.turn_to("shop");
    let held = site.till("the previous draft now requires an explicit press", |s| {
        s.head.waiting_slot.is_none()
            && s.head.queue_paused
            && s.head.queue.first().is_some_and(|m| m.id == "a")
    });
    assert!(held.said("a").is_none());
    change(&mut site, Some(TurnLimit::Fixed(1)));
    site.send("c", "cart", true);
    site.answered("cart");
}
