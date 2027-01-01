use super::*;

fn message(id: &str) -> Message {
    Message {
        id: id.into(),
        text: format!("words of {id}"),
        ..Message::default()
    }
}

/// Events one after another, a millisecond each.
fn hear(talk: &mut Talk, events: impl IntoIterator<Item = Event>) {
    for event in events {
        let at = talk.items.len() as u64 + talk.head.since + 1;
        talk.hear(event, at);
    }
}

fn begun() -> Talk {
    let mut talk = Talk::default();
    hear(&mut talk, [Event::Sent(message("u")), taken("u")]);
    talk
}

fn taken(id: &str) -> Event {
    Event::Taken {
        id: id.into(),
        turn: None,
    }
}

fn run(id: &str) -> Event {
    Event::Step {
        id: id.into(),
        act: Act::Run {
            command: id.into(),
            about: String::new(),
        },
        edits: vec![],
    }
}

fn ended(id: &str, out: &str) -> Event {
    Event::StepEnded {
        id: id.into(),
        state: StepState::Done,
        out: out.into(),
        edits: None,
        pictures: vec![],
        answers: vec![],
    }
}

fn grew(id: &str, more: &str) -> Event {
    Event::Grew {
        id: id.into(),
        thought: false,
        more: more.into(),
    }
}

fn job(id: &str, item: &str, back: bool) -> Event {
    Event::Job(Job {
        id: id.into(),
        item: item.into(),
        agent: true,
        title: id.into(),
        now: String::new(),
        since: 0,
        back,
        tokens: None,
        log: None,
    })
}

fn job_ended(id: &str, state: StepState, out: &str) -> Event {
    Event::JobEnded {
        id: id.into(),
        item: String::new(),
        state,
        out: out.into(),
        log: None,
    }
}

fn asked(id: &str, from: Option<&str>) -> Event {
    Event::Asked(Ask {
        id: id.into(),
        from: from.map(Into::into),
        what: AskWhat::Plan { text: id.into() },
    })
}

fn unasked(id: &str) -> Event {
    Event::Unasked { id: id.into() }
}

fn broken(text: &str) -> Event {
    Event::Ended(End::Broken(Problem {
        why: Why::Other,
        text: text.into(),
    }))
}

fn step<'a>(talk: &'a Talk, id: &str) -> &'a Step {
    match &talk.item(id).expect("the step").body {
        Body::Step(step) => step,
        other => panic!("{id} is {other:?}"),
    }
}

fn ids(talk: &Talk) -> Vec<&str> {
    talk.items.iter().map(|i| i.id.as_str()).collect()
}

#[test]
fn a_turn_from_the_message_to_its_end() {
    let mut t = begun();
    hear(
        &mut t,
        [
            grew("x", "при"),
            grew("x", "вет"),
            run("r"),
            Event::Sent(message("u2")),
        ],
    );
    assert_eq!((t.turns(), t.head.status), (1, Status::Working));
    assert!(
        matches!(&t.item("u2").unwrap().body, Body::User(s) if s.mid && s.reached == Reached::Sent)
    );
    hear(&mut t, [taken("u2"), broken("беда")]);
    assert_eq!(step(&t, "r").state, StepState::Stopped);
    assert!(matches!(&t.item("x").unwrap().body, Body::Text { text } if text == "привет"));
    let last = t.items.last().unwrap();
    assert!(matches!(&last.body, Body::Error(_)) && last.end.is_some() && last.over && t.quiet());
}

#[test]
fn a_history_prefix_does_not_change_the_live_turn_or_reuse_an_item_id() {
    let mut previous = begun();
    hear(
        &mut previous,
        [run("n1"), ended("n1", "ready"), Event::Ended(End::Done)],
    );
    let mut current = begun();
    hear(&mut current, [run("r"), grew("x", "deliv")]);
    let index = current.turns();
    let head = current.head().clone();
    let latest = current.latest().to_vec();
    current.update();
    assert_eq!(current.prepend(previous), 2);
    assert_eq!(current.head(), &head);
    assert_eq!(current.turns(), index);
    assert_eq!(current.latest(), latest);
    assert!(current.update().is_empty());
    assert_eq!(ids(&current), ["n2", "n1", "u", "r", "x"]);
    hear(&mut current, [ended("r", "done"), grew("x", "ery")]);
    let update = current.update();
    assert_eq!(update.items[0].0, 3);
    assert_eq!(update.grown[0].place, 4);
    assert!(matches!(&current.item("x").unwrap().body, Body::Text { text } if text == "delivery"));
    assert_eq!(step(&current, "n1").out, "ready");
    assert_eq!(step(&current, "r").out, "done");
}

#[test]
fn the_queue_goes_after_a_whole_turn_and_waits_after_a_stopped_or_broken_one() {
    for (end, goes) in [
        (Event::Ended(End::Done), true),
        (Event::Ended(End::Stopped), false),
        (broken("x"), false),
    ] {
        let mut t = begun();
        t.queue(message("q"), false);
        assert_eq!(t.due(), None);
        assert!(!t.queue_paused());
        let rests = matches!(end, Event::Ended(End::Done)).then_some(Event::Rests);
        hear(&mut t, std::iter::once(end).chain(rests));
        assert_eq!((t.idle(), t.due().is_some()), (true, goes));
        assert_eq!(t.queue_paused(), !goes);
        // The person's next message goes at once, and the queue after its turn.
        if !goes {
            t.queue(message("new"), false);
            assert_eq!(t.due().unwrap().id, "new");
            assert!(!t.queue_paused());
            hear(&mut t, [Event::Sent(message("new")), taken("new")]);
            assert_eq!(t.due(), None);
            hear(&mut t, [Event::Ended(End::Done), Event::Rests]);
            assert_eq!(t.due().unwrap().id, "q");
        }
    }
}

#[test]
fn an_interrupted_child_waits_through_the_parents_last_answer_until_a_manual_send() {
    let mut talk = begun();
    talk.wait_in_queue(message("reply/p/one"));
    talk.hold_reports("reply/p/one".into());
    talk.wait_in_queue(message("reply/p/two"));
    talk.reorder("reply/p/one", 1);
    hear(&mut talk, [Event::Ended(End::Done), Event::Rests]);
    assert!(talk.due().is_none() && talk.queue_paused());
    let saved = serde_json::to_value(&talk).unwrap();
    let mut back: Talk = serde_json::from_value(saved).unwrap();
    assert!(back.due().is_none() && back.queue_paused());

    let mut remove = back.clone();
    remove.unqueue("reply/p/one");
    assert_eq!(remove.due().unwrap().id, "reply/p/two");
    let report = back.unqueue("reply/p/two").unwrap();
    back.queue(report, true);
    assert_eq!(back.due().unwrap().id, "reply/p/two");
    assert!(!back.queue_paused());
    hear(
        &mut back,
        [
            Event::Sent(message("reply/p/two")),
            taken("reply/p/two"),
            Event::Ended(End::Done),
            Event::Rests,
        ],
    );
    assert_eq!(back.due().unwrap().id, "reply/p/one");
}

#[test]
fn a_pause_is_optional_for_older_windows_and_journals() {
    #[derive(Serialize, Deserialize)]
    struct OldHead {
        status: Status,
        since: Time,
        queue: Vec<Message>,
    }

    let before = OldHead {
        status: Status::Idle,
        since: 2,
        queue: vec![message("q")],
    };
    let old = serde_json::to_value(&before).unwrap();
    let mut head: Head = serde_json::from_value(old.clone()).unwrap();
    assert!(!head.queue_paused);
    assert_eq!(serde_json::to_value(&head).unwrap(), old);
    head.queue_paused = true;
    let new = serde_json::to_value(&head).unwrap();
    assert_eq!(serde_json::from_value::<Head>(new.clone()).unwrap(), head);
    assert_eq!(
        serde_json::from_value::<OldHead>(new).unwrap().queue,
        before.queue
    );

    let mut talk: Talk = serde_json::from_value(serde_json::json!({
        "status": "idle", "since": 2, "queue": before.queue, "waits": true,
    }))
    .unwrap();
    assert!(talk.queue_paused());
    talk.hear(Event::Rests, 3);
    assert!(!talk.queue_paused());
    assert!(talk.update().head.is_some());
    talk.hold();
    talk.unqueue("q");
    assert!(!talk.queue_paused());
}

#[test]
fn the_queue_can_be_put_in_another_order() {
    let mut t = begun();
    for id in ["a", "b", "c"] {
        t.queue(message(id), false);
    }
    t.reorder("c", 0);
    t.reorder("a", 9);
    t.queue(message("d"), true);
    let order = |t: &Talk| {
        t.head
            .queue
            .iter()
            .map(|m| m.id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        (order(&t), t.due().unwrap().id.as_str()),
        (vec!["d".into(), "c".into(), "b".into(), "a".into()], "d")
    );
    hear(&mut t, [Event::Sent(message("d"))]);
    assert_eq!(
        (t.due().cloned(), t.unqueue("b").is_some(), order(&t)),
        (None, true, vec!["c".into(), "a".into()])
    );
}

#[test]
fn a_message_on_its_way_keeps_the_queue() {
    let mut t = begun();
    t.queue(message("q"), false);
    hear(
        &mut t,
        [
            Event::Sent(message("way")),
            Event::Ended(End::Done),
            Event::Rests,
        ],
    );
    // It gets a turn of its own.
    assert_eq!((t.idle(), t.due()), (true, None));
    hear(
        &mut t,
        [
            taken("way"),
            Event::Began,
            Event::Ended(End::Done),
            Event::Rests,
        ],
    );
    assert_eq!(t.due().unwrap().id, "q");
    // Written before the agent said that the last turn is over.
    hear(&mut t, [Event::Sent(message("q")), Event::Rests]);
    assert!(!t.idle());
}

#[test]
fn work_that_outlives_its_turn_is_the_same_in_its_row_and_in_the_list() {
    let mut t = begun();
    hear(
        &mut t,
        [
            run("a"),
            job("ja", "a", false),
            run("b"),
            job("jb", "b", false),
            Event::JobBack { id: "ja".into() },
        ],
    );
    // It answers at once and works on.
    hear(
        &mut t,
        [
            ended("a", "launched"),
            Event::Ended(End::Done),
            Event::Rests,
        ],
    );
    assert_eq!(
        (t.head.jobs.len(), step(&t, "a").state, step(&t, "b").state),
        (1, StepState::Runs, StepState::Stopped)
    );
    assert!(!t.quiet());
    hear(&mut t, [job_ended("ja", StepState::Done, "всё")]);
    assert_eq!(
        (t.quiet(), step(&t, "a").state, step(&t, "a").out.as_str()),
        (true, StepState::Done, "всё")
    );
}

#[test]
fn a_step_of_this_turn_is_told_by_its_own_result() {
    let mut t = begun();
    hear(
        &mut t,
        [
            run("a"),
            job("ja", "a", false),
            job_ended("ja", StepState::Failed, "summary"),
            ended("a", "a.rs"),
        ],
    );
    assert_eq!(
        (step(&t, "a").state, step(&t, "a").out.as_str()),
        (StepState::Done, "a.rs")
    );
}

#[test]
fn questions_hold_the_turn_until_the_last_one() {
    let mut t = begun();
    hear(
        &mut t,
        [
            asked("1", None),
            asked("2", None),
            unasked("1"),
            Event::Began,
        ],
    );
    assert_eq!(t.head.status, Status::Blocked);
    hear(&mut t, [unasked("2")]);
    assert_eq!(t.head.status, Status::Working);
    hear(
        &mut t,
        [asked("3", None), Event::Ended(End::Done), unasked("3")],
    );
    assert_eq!((t.idle(), t.head.asks.len()), (true, 0));
}

#[test]
fn a_sub_agent_that_asks_after_the_turn_leaves_the_chat_at_rest() {
    let mut t = begun();
    hear(
        &mut t,
        [
            run("a"),
            job("s", "a", true),
            asked("1", Some("s")),
            Event::Ended(End::Done),
            Event::Rests,
        ],
    );
    assert_eq!((t.head.status, t.head.asks.len()), (Status::Blocked, 1));
    t.queue(message("q"), false);
    assert_eq!(t.due(), None);
    hear(&mut t, [unasked("1")]);
    assert_eq!((t.idle(), t.due().is_some()), (true, true));
    // One that asks in between and is gone waits for nothing.
    hear(&mut t, [asked("2", Some("s"))]);
    assert_eq!(t.head.status, Status::Blocked);
    hear(&mut t, [job_ended("s", StepState::Done, "")]);
    assert_eq!((t.idle(), t.head.asks.len()), (true, 0));
    // A message meanwhile begins a turn of its own.
    hear(
        &mut t,
        [asked("3", None), Event::Sent(message("v")), unasked("3")],
    );
    assert!(
        matches!(&t.item("v").unwrap().body, Body::User(s) if !s.mid)
            && t.head.status == Status::Working
    );
}

#[test]
fn a_message_the_agent_did_not_take_waits_and_goes_when_the_agent_rests() {
    let mut t = begun();
    hear(
        &mut t,
        [
            run("r"),
            Event::Sent(message("a")),
            Event::Unsent { id: "a".into() },
        ],
    );
    assert_eq!(
        (ids(&t), t.head.status, t.due()),
        (vec!["u", "r"], Status::Working, None)
    );
    hear(&mut t, [Event::Ended(End::Done), Event::Rests]);
    assert_eq!(t.due().unwrap().id, "a");
    // The turn was over before the refusal came.
    let mut t = begun();
    hear(
        &mut t,
        [
            Event::Sent(message("a")),
            Event::Ended(End::Done),
            Event::Rests,
        ],
    );
    assert_eq!(t.due(), None);
    hear(&mut t, [Event::Unsent { id: "a".into() }]);
    assert_eq!((t.due().unwrap().id.as_str(), ids(&t)), ("a", vec!["u"]));
    // The first of a turn: with it the turn is gone.
    let mut t = Talk::default();
    hear(
        &mut t,
        [Event::Sent(message("a")), Event::Unsent { id: "a".into() }],
    );
    assert_eq!((ids(&t).len(), t.idle(), t.due()), (0, true, None));
}

#[test]
fn a_second_message_does_not_overtake_the_one_that_begins_the_turn() {
    let mut t = Talk::default();
    t.queue(message("a"), false);
    t.queue(message("b"), false);
    let now = |t: &Talk| t.head.queue.iter().map(|m| m.now).collect::<Vec<_>>();
    assert_eq!(now(&t), [true, false]);
    t.reorder("b", 0);
    assert_eq!(t.due().unwrap().id, "a");
    // Sent once more, it is the same one.
    t.queue(message("a"), false);
    assert_eq!(
        (now(&t), t.due().unwrap().id.as_str()),
        (vec![true, false], "a")
    );
}

#[test]
fn a_message_sent_as_the_turn_ends_waits_behind_the_queue() {
    let mut talk = Talk::default();
    talk.queue(message("1"), false);
    talk.hear(Event::Sent(message("1")), 0);
    let taken = Event::Taken {
        id: "1".into(),
        turn: None,
    };
    talk.hear(taken, 0);
    talk.queue(message("2"), false);
    talk.hear(Event::Ended(End::Done), 1);
    talk.hear(Event::Rests, 1);
    // The second is on its way to the agent: the third gets a turn of its own.
    talk.queue(message("3"), false);
    assert_eq!(talk.due().unwrap().id, "2");
    talk.hear(Event::Sent(message("2")), 2);
    assert!(talk.due().is_none());
    assert_eq!(talk.head().queue[0].id, "3");
}

#[test]
fn an_agent_that_cannot_begin_leaves_the_message_in_the_queue() {
    let mut t = Talk::default();
    t.queue(message("a"), false);
    assert!(t.due().is_some());
    hear(
        &mut t,
        [Event::Refused(Problem {
            why: Why::InTerminal,
            text: String::new(),
        })],
    );
    assert_eq!(
        (t.idle(), t.due(), t.head.queue.len(), ids(&t)),
        (true, None, 1, vec!["n1"])
    );
}

#[test]
fn a_message_the_agent_never_took_goes_back_to_the_queue() {
    let mut t = begun();
    let with_file = Message {
        files: vec!["/x.rs".into()],
        ..message("b")
    };
    hear(
        &mut t,
        [
            Event::Sent(message("a")),
            run("r"),
            Event::Sent(with_file.clone()),
            taken("a"),
        ],
    );
    t.queue(message("q"), false);
    hear(&mut t, [Event::Ended(End::Stopped)]);
    assert_eq!(ids(&t), ["u", "a", "r", "n1"]);
    assert_eq!(
        (t.head.queue.clone(), t.due()),
        (vec![with_file, message("q")], None)
    );
}

#[test]
fn an_agent_that_is_gone_leaves_nothing_at_work_and_says_what_is_not_known() {
    let mut t = Talk::default();
    hear(
        &mut t,
        [
            Event::Sent(message("u")),
            run("a"),
            job("j", "a", true),
            asked("1", None),
            Event::Gone(Problem {
                why: Why::Gone,
                text: "killed".into(),
            }),
        ],
    );
    assert!(matches!(&t.item("u").unwrap().body, Body::User(s) if s.reached == Reached::Unsure));
    assert!(
        matches!(&t.items.last().unwrap().body, Body::Error(p) if p.why == Why::Gone && p.text == "killed")
    );
    assert_eq!(
        (t.idle(), t.quiet(), step(&t, "a").state, step(&t, "a").back),
        (true, true, StepState::Stopped, false)
    );
    // At rest it is no trouble.
    let had = t.items.len();
    hear(
        &mut t,
        [Event::Gone(Problem {
            why: Why::Gone,
            text: String::new(),
        })],
    );
    assert_eq!(t.items.len(), had);
}

#[test]
fn a_line_for_the_list_says_what_matters_now() {
    let mut t = begun();
    hear(&mut t, [grew("x", "\n## **Done:** `a.rs`\nmore")]);
    assert_eq!(t.line(), "");
    hear(&mut t, [Event::Ended(End::Done)]);
    assert_eq!(t.line(), "Done: a.rs …");
    assert_eq!(
        first_words("Build shop\r\nnow").as_deref(),
        Some("Build shop …")
    );
    assert_eq!(first_words("  Continue?\n").as_deref(), Some("Continue?"));
    assert_eq!(one_line("run shop  \nthen site"), "run shop …");
    hear(
        &mut t,
        [Event::Sent(message("v")), Event::Ended(End::Stopped)],
    );
    assert_eq!(t.line(), "");
    hear(&mut t, [Event::Sent(message("w")), broken("Limit")]);
    assert_eq!(t.line(), "Limit");
}

#[test]
fn list_summaries_take_the_first_words_and_limit_questions_and_answers_by_characters() {
    let mut t = begun();
    let long = "ы".repeat(145);
    let preview = "ы".repeat(140) + "…";
    let question = format!("---\n\n> **{long}**\r\nnext");
    hear(&mut t, [asked(&question, None)]);
    assert_eq!(t.asks(), preview);
    hear(
        &mut t,
        [unasked(&question), grew("a", &format!("#\n> **{long}**"))],
    );
    assert_eq!(t.line(), "");
    hear(&mut t, [Event::Ended(End::Done)]);
    assert_eq!(t.line(), preview);
}

#[test]
fn a_sub_agent_keeps_its_last_steps() {
    let mut t = begun();
    hear(&mut t, [run("a")]);
    let inner = |id: String, what| Event::Inner {
        item: "a".into(),
        inner: Inner {
            id,
            what,
            state: StepState::Runs,
        },
    };
    hear(
        &mut t,
        (0..120).map(|n| {
            inner(
                n.to_string(),
                InnerWhat::Does(Act::Read {
                    path: n.to_string(),
                }),
            )
        }),
    );
    hear(
        &mut t,
        [
            inner("119".into(), InnerWhat::Does(Act::Tasks)),
            inner(
                "s".into(),
                InnerWhat::Says {
                    text: "words".into(),
                },
            ),
            Event::InnerEnded {
                item: "a".into(),
                id: "119".into(),
                state: StepState::Done,
            },
        ],
    );
    let s = step(&t, "a");
    assert_eq!(
        (s.inner.len(), s.count, s.inner[98].state, &s.inner[98].what),
        (100, 120, StepState::Done, &InnerWhat::Does(Act::Tasks))
    );
}

#[test]
fn going_back_forgets_the_rest() {
    let mut t = begun();
    hear(
        &mut t,
        [
            grew("x", "one"),
            Event::Ended(End::Done),
            Event::Sent(message("v")),
            grew("y", "two"),
            Event::Ended(End::Done),
        ],
    );
    t.forget("v");
    assert_eq!((ids(&t), t.item("y")), (vec!["u", "x"], None));
    hear(&mut t, [Event::Sent(message("w"))]);
    assert_eq!((ids(&t), t.latest().len()), (vec!["u", "x", "w"], 0));
}

/// Any events in any order: the views have what the talk has, and one written
/// down and read back in the middle goes on as if nothing had happened.
#[test]
fn views_and_a_talk_read_back_have_the_same_conversation() {
    for seed in 1..400u64 {
        let mut dice = seed;
        let mut roll = |n: u64| {
            dice = dice
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (dice >> 33) % n
        };
        let (mut talk, mut items, mut head) = (Talk::default(), vec![], Head::default());
        for at in 0..120 {
            let id = roll(5).to_string();
            let text = format!("t{}", roll(3));
            let step = format!("s{}", roll(4));
            let event = match roll(26) {
                0 => Event::Began,
                1 => Event::Ended(End::Done),
                2 => Event::Ended(End::Stopped),
                3 => broken("x"),
                4 | 5 => Event::Rests,
                6 | 7 => Event::Sent(message(&format!("m{at}"))),
                8 => Event::Taken {
                    id: format!("m{}", at.max(1) - 1),
                    turn: None,
                },
                9..=12 => grew(&text, "слово "),
                13 => run(&step),
                14 => ended(&step, "out"),
                15 => job(&id, &step, roll(2) == 0),
                16 => job_ended(&id, StepState::Done, ""),
                17 => asked(&id, Some(&id).filter(|_| roll(2) == 0).map(|s| s.as_str())),
                18 => unasked(&id),
                19 => Event::Gone(Problem {
                    why: Why::Gone,
                    text: String::new(),
                }),
                20 => Event::Prints {
                    id: step,
                    more: "line\n".into(),
                },
                21 => Event::Cleared,
                23 => Event::Unsent {
                    id: format!("m{}", at.max(1) - 1),
                },
                24 => Event::Refused(Problem {
                    why: Why::Other,
                    text: "no".into(),
                }),
                22 => {
                    talk.queue(message(&format!("q{at}")), roll(2) == 0);
                    Event::Answered
                }
                _ => {
                    if let Some(id) = talk.items.get(roll(9) as usize).map(|i| i.id.clone()) {
                        talk.forget(&id);
                    }
                    Event::Freed
                }
            };
            talk.hear(event, at);
            assert!(
                talk.items
                    .iter()
                    .enumerate()
                    .all(|(n, i)| talk.places[&i.id] == n)
                    && talk.places.len() == talk.items.len()
            );
            if roll(3) == 0 {
                let update: Update =
                    serde_json::from_str(&serde_json::to_string(&talk.update()).unwrap()).unwrap();
                update.apply(&mut items, &mut head);
                assert_eq!(
                    (&items, &head),
                    (&talk.items, &talk.head),
                    "seed {seed}, step {at}"
                );
                assert!(talk.update().is_empty());
            }
            if roll(10) == 0 {
                let kept = (
                    serde_json::to_string(&talk).unwrap(),
                    talk.items.clone(),
                    talk.due().cloned(),
                );
                talk = serde_json::from_str(&kept.0).unwrap();
                talk.load(kept.1);
                assert_eq!(
                    (serde_json::to_string(&talk).unwrap(), talk.due().cloned()),
                    (kept.0, kept.2)
                );
            }
        }
    }
}

#[test]
fn a_list_of_done_tasks_goes_with_the_next_message() {
    let task = |id: &str, state| Task {
        id: id.into(),
        text: id.into(),
        state,
    };
    let after = |last| {
        let mut talk = begun();
        let tasks = vec![task("1", TaskState::Done), task("2", last)];
        hear(
            &mut talk,
            [Event::Tasks(tasks), Event::Ended(End::Done), Event::Rests],
        );
        assert_eq!(talk.head().tasks.len(), 2);
        hear(&mut talk, [Event::Sent(message("v"))]);
        talk.head().tasks.len()
    };
    assert_eq!((after(TaskState::Done), after(TaskState::Todo)), (0, 2));
}

#[test]
fn a_command_that_runs_shows_the_end_of_its_output() {
    let mut talk = begun();
    let prints = |more: String| Event::Prints {
        id: "r".into(),
        more,
    };
    hear(
        &mut talk,
        [
            run("r"),
            prints("first ".into()),
            prints("x".repeat(PRINTED)),
            prints("last".into()),
        ],
    );
    let out = |talk: &Talk| match &talk.item("r").unwrap().body {
        Body::Step(step) => step.out.clone(),
        body => panic!("{body:?}"),
    };
    assert!(out(&talk).len() == PRINTED && out(&talk).ends_with("last"));
    hear(&mut talk, [ended("r", "first and last")]);
    assert_eq!(out(&talk), "first and last");
}

#[test]
fn a_step_told_of_again_keeps_the_time_it_ended() {
    let mut talk = begun();
    talk.hear(run("r"), 10);
    talk.hear(ended("r", "ok"), 20);
    talk.update();
    talk.hear(ended("r", "ok"), 90);
    assert_eq!(talk.item("r").unwrap().end, Some(20));
    assert!(talk.update().is_empty());
}

#[test]
fn compaction_and_a_message_sent_during_it_each_get_a_turn() {
    let mut talk = begun();
    let compact = Message {
        text: COMPACT.into(),
        ..message("c")
    };
    talk.queue(compact.clone(), true);
    assert!(talk.due().is_none());
    hear(&mut talk, [Event::Ended(End::Done), Event::Rests]);
    assert_eq!(talk.due().unwrap().id, "c");
    hear(&mut talk, [Event::Sent(compact)]);
    talk.queue(message("before"), true);
    assert!(talk.due().is_none());
    hear(&mut talk, [taken("c"), Event::Held(Hold::Compact)]);
    talk.queue(message("during"), true);
    hear(&mut talk, [Event::Freed]);
    talk.queue(message("after"), true);
    assert!(talk.due().is_none());
    hear(&mut talk, [Event::Ended(End::Done), Event::Rests]);
    for id in ["before", "during", "after"] {
        assert_eq!(talk.due().unwrap().id, id);
        hear(
            &mut talk,
            [
                Event::Sent(message(id)),
                taken(id),
                Event::Ended(End::Done),
                Event::Rests,
            ],
        );
    }
    assert!(talk.head.queue.is_empty());
}

#[test]
fn automatic_compaction_keeps_a_message_until_the_turn_ends() {
    let mut talk = begun();
    hear(&mut talk, [Event::Held(Hold::Compact)]);
    talk.queue(message("during"), true);
    assert!(talk.due().is_none());
    hear(&mut talk, [Event::Freed]);
    assert!(talk.due().is_none());
    hear(&mut talk, [Event::Ended(End::Done), Event::Rests]);
    assert_eq!(talk.due().unwrap().id, "during");
}

#[test]
fn a_message_queued_before_compaction_starts_cannot_interrupt_it() {
    let mut talk = begun();
    hear(&mut talk, [Event::Ended(End::Done), Event::Rests]);
    let compact = Message {
        text: COMPACT.into(),
        ..message("c")
    };
    talk.queue(compact.clone(), true);
    talk.queue(message("next"), true);
    hear(&mut talk, [Event::Sent(compact), taken("c")]);
    assert!(talk.due().is_none());
    hear(&mut talk, [Event::Ended(End::Done), Event::Rests]);
    assert_eq!(talk.due().unwrap().id, "next");
}

#[test]
fn a_steering_write_after_the_last_answer_keeps_the_turn_and_waits_for_a_receipt() {
    let mut t = begun();
    t.queue(message("later"), false);
    t.queue(message("hurry"), true);
    hear(
        &mut t,
        [
            Event::Ended(End::Done),
            Event::Rests,
            Event::Steered(message("hurry")),
        ],
    );
    assert!(t.idle());
    assert_eq!(t.turns(), 1);
    assert_eq!(t.due(), None);
    hear(&mut t, [Event::Unsent { id: "hurry".into() }]);
    assert_eq!(t.due(), None);
    hear(&mut t, [Event::Rests]);
    assert_eq!(t.due().unwrap().id, "hurry");
    assert_eq!(t.head().queue[1].id, "later");
}

#[test]
fn a_second_urgent_message_cannot_open_another_turn_after_failure_or_stop() {
    for end in [Event::Ended(End::Stopped), broken("refused")] {
        let mut t = begun();
        t.queue(message("hurry"), true);
        assert!(t.due().is_some());
        hear(&mut t, [end]);
        assert!(t.idle());
        assert_eq!(t.due(), None);
        assert_eq!(t.head().queue, [message("hurry")]);
    }
}
