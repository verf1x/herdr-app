use super::*;

fn queue() -> Head {
    Head {
        status: Status::Working,
        queue: vec![message("q1", "review"), message("q2", "check")],
        ..Head::default()
    }
}

fn reason(scene: &mut Scene, why: &str) {
    scene.frame(240);
    assert!(scene.sees("queue-reason"));
    assert_eq!(scene.control("Up next: review")["aria"]["description"], why);
    assert_eq!(
        scene.control("Then: check")["aria"]["description"],
        "After the previous message"
    );
}

#[gpui::test]
fn the_queue_explains_the_current_blocker_without_disturbing_the_draft(cx: &mut TestAppContext) {
    let mut head = queue();
    let mut scene = Scene::with(cx, head.clone());
    scene.adapter(true);
    scene.write("another draft");
    reason(&mut scene, "After the current turn");
    head.status = Status::Blocked;
    head.asks.push(leave("grant"));
    scene.tell("a", head.clone());
    reason(&mut scene, "Waiting for your permission");
    head.asks[0] = Ask {
        id: "plan".into(),
        from: None,
        what: AskWhat::Plan {
            text: "Check the cart".into(),
        },
    };
    scene.tell("a", head.clone());
    reason(&mut scene, "Waiting for your review of the plan");
    head.asks[0] = cards::question("colour", &["Which colour?"]);
    scene.tell("a", head.clone());
    reason(&mut scene, "Waiting for your answer");
    head.asks.clear();
    head.status = Status::Working;
    for (hold, why) in [
        (Hold::Compact, "Compacting the context"),
        (Hold::Silent, "Waiting for a response from the agent"),
        (
            Hold::Retry {
                why: RetryWhy::Offline,
                detail: None,
                count: Some(1),
                max: Some(3),
                until: None,
            },
            "Waiting for the agent to retry",
        ),
    ] {
        head.hold = Some(hold);
        scene.tell("a", head.clone());
        reason(&mut scene, why);
    }
    scene.hear(vec![Word::Away("offline".into())]);
    reason(&mut scene, "Reconnecting…");
    scene.press("now-0");
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Deliver { .. }))
    );
    assert_eq!(scene.field(), "another draft");
}

#[gpui::test]
fn a_terminal_can_finish_but_only_a_deliberate_press_resumes_a_held_send(cx: &mut TestAppContext) {
    let mut head = queue();
    head.status = Status::Idle;
    head.queue_paused = true;
    let mut scene = Scene::with(cx, head);
    scene.adapter(true);
    let mut current = row("a", 1, Status::Idle);
    current.reading = true;
    scene.rows(vec![current.clone()], &[]);
    reason(&mut scene, "Reading the conversation…");
    current.reading = false;
    current.terminal = Some("shell".into());
    scene.rows(vec![current.clone()], &[]);
    reason(&mut scene, "This conversation is open elsewhere");
    current.terminal = None;
    current.ended = Ended::Done;
    current.turn += 1;
    scene.rows(vec![current], &[]);
    reason(&mut scene, "Paused. Choose “Send now” to continue");
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Deliver { .. }))
    );
    scene.press("now-0");
    assert_eq!(
        scene.asked(),
        [Request::Deliver {
            chat: "a".into(),
            message: "q1".into(),
            turn: 8,
            target: None,
        }]
    );
}

#[gpui::test]
fn background_work_only_delays_a_change_of_agent(cx: &mut TestAppContext) {
    let mut head = queue();
    head.status = Status::Idle;
    head.jobs.push(field::job("job", true));
    let mut scene = Scene::with(cx, head);
    scene.adapter(true);
    scene.frame(240);
    assert!(!scene.sees("queue-reason"));
    let mut current = row("a", 1, Status::Idle);
    current.recipients.insert(
        "q1".into(),
        NextAgent {
            agent: "codex".into(),
            ..NextAgent::default()
        },
    );
    scene.rows(vec![current], &[]);
    scene.frame(240);
    assert!(scene.sees("queue-reason"));
    assert_eq!(
        scene.control("Up next for codex: review")["aria"]["description"],
        "Waiting for background work before switching agents"
    );
    scene.asked();
    scene.press("now-0");
    assert_eq!(
        scene.asked(),
        [Request::Deliver {
            chat: "a".into(),
            message: "q1".into(),
            turn: 7,
            target: Some("codex".into()),
        }]
    );
}

#[gpui::test]
fn a_slot_wait_keeps_edit_and_cancel_without_offering_to_skip_the_cap(cx: &mut TestAppContext) {
    let mut head = queue();
    head.status = Status::Idle;
    head.waiting_slot = Some(1);
    let mut scene = Scene::with(cx, head.clone());
    scene.adapter(true);
    reason(&mut scene, "Waiting for an agent slot in Limits");
    assert!(scene.sees("edit-0") && scene.sees("drop-0"));
    assert!(!scene.sees("now-0") && scene.sees("now-1"));
    head.waiting_slot = Some(0);
    scene.tell("a", head.clone());
    reason(&mut scene, "New turns paused in Limits");
    head.waiting_slot = None;
    head.queue_paused = true;
    scene.tell("a", head);
    reason(&mut scene, "Paused. Choose “Send now” to continue");
    assert!(scene.sees("now-0"));
}
