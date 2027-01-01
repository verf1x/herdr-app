//! The agents of this computer, once: `cargo test -p engine --test whole real --
//! --ignored --nocapture`. It costs a few cheap answers of the person's plan.
//! Live checks always run with protocol recording disabled.

use crate::rig::*;
use std::time::Duration;
use talk::*;

fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn over(view: &View, what: &str, from: &str) -> Seen {
    view.within(90, what, |s| {
        s.said(from).is_some()
            && s.head.status == Status::Idle
            && !matches!(s.items.last().map(|i| &i.body), Some(Body::User(_)))
    })
}

fn goes_through(agent: &str, settings: Settings) {
    let mut rig = Rig::real(&format!("real-{agent}"), "5000,3000,600000");
    println!("{agent}: {}", rig.root.display());
    let mut view = rig.view();
    view.begin(&rig, agent);
    view.set(settings);

    // The engine crashes in the middle of an answer.
    let (count, began) = (id(), std::time::Instant::now());
    view.send(
        &count,
        "Without any tools write the numbers from 1 to 120, separated by spaces, and nothing else.",
        true,
    );
    view.within(60, "words", |s| {
        s.texts().last().is_some_and(|t| t.len() > 40)
    });
    println!("{agent}: the first words after {:?}", began.elapsed());
    rig.crash();
    std::thread::sleep(Duration::from_millis(300));
    rig.again();
    view = rig.view();
    view.watch();
    let seen = over(&view, "the numbers", &count);
    let numbers: Vec<u32> = seen
        .texts()
        .join(" ")
        .split_whitespace()
        .filter_map(|n| n.parse().ok())
        .collect();
    assert_eq!(numbers, (1..=120).collect::<Vec<_>>());

    // It asks before it changes anything.
    let touch = id();
    view.send(
        &touch,
        "Run the command `touch made.txt` and say “ready”.",
        true,
    );
    let seen = view.within(60, "a question", |s| !s.head.asks.is_empty());
    println!("{agent}: asks {:?}", seen.head.asks[0].what);
    assert!(!rig.root.join("work/made.txt").exists());
    view.answer(Answer::Allow);
    over(&view, "the file", &touch);
    assert!(rig.root.join("work/made.txt").exists());

    // Nothing to do for three seconds: its program ends, the conversation goes on.
    until("the agent ends", || rig.hosts() == 0);
    let remember = id();
    view.send(
        &remember,
        "Up to which number did you count? Answer with the number only.",
        true,
    );
    let seen = over(&view, "the memory", &remember);
    assert!(
        seen.texts().last().unwrap().contains("120"),
        "{:?}",
        seen.texts()
    );

    // A stop, with a message in the queue.
    let slow = id();
    view.set(Settings {
        access: Some(Access::Full),
        ..view.now().row().settings.clone()
    });
    view.send(&slow, "Run the command `sleep 45` and wait for it.", true);
    view.within(60, "the command", |s| {
        s.steps().last().is_some_and(|s| {
            s.state == StepState::Runs
                && matches!(&s.act, Act::Run { command, .. } if command.contains("sleep 45"))
        })
    });
    let after = id();
    view.send(&after, "Answer with the word “papaya”.", false);
    view.stop();
    let seen = view.within(10, "the stop", |s| s.head.status == Status::Idle);
    assert!(matches!(
        seen.items.last().unwrap().body,
        Body::Note(Note::Stopped)
    ));
    assert_eq!(seen.head.queue.len(), 1);
    let more = id();
    view.send(&more, "Answer with the word “mango”.", true);
    let seen = view.within(90, "the queue", |s| {
        s.head.status == Status::Idle && s.texts().last().is_some_and(|t| t.contains("apaya"))
    });
    assert!(
        seen.texts()
            .iter()
            .any(|t| t.to_lowercase().contains("mango"))
    );
    assert!(seen.problem().is_none(), "{:?}", seen.problem());
    let row = view.agents(agent);
    println!(
        "{agent}: {} models, context {:?}",
        row.models.len(),
        seen.head.context
    );
    assert!(!row.models.is_empty());
}

/// Back to a message, a copy up to one, and back within the copy.
fn goes_back(agent: &str, settings: Settings) {
    let rig = Rig::real(&format!("real-back-{agent}"), "5000,3000,600000");
    println!("{agent}: {}", rig.root.display());
    let mut view = rig.view();
    view.begin(&rig, agent);
    view.set(settings);
    let word =
        |w: &str| format!("Remember the word “{w}”. Answer with “ok” only, without any tools.");
    let ask = "Which words did I ask you to remember? List them all, separated by spaces, and nothing else. No tools.";
    let recalls = |view: &mut View| {
        let id = id();
        view.send(&id, ask, true);
        let seen = over(view, "what it remembers", &id);
        assert!(seen.problem().is_none(), "{:?}", seen.problem());
        let said = seen.texts().last().unwrap().to_lowercase();
        println!("{agent}: {} {said}", seen.of);
        ["kiwi", "papaya", "mango", "lemon", "plum"].map(|w| said.contains(w))
    };
    let ids: [String; 3] = std::array::from_fn(|_| id());
    for (id, w) in ids.iter().zip(["kiwi", "papaya", "mango"]) {
        view.send(id, &word(w), true);
        over(&view, w, id);
    }
    // A copy that ends before the third, and back to the second within it,
    // once it has a conversation of its own.
    assert_eq!(view.copy("c2", Some(&ids[2])), None);
    let lemon = id();
    assert_eq!(view.rewrite(&ids[1], &lemon, &word("lemon")), None);
    over(&view, "lemon", &lemon);
    assert_eq!(recalls(&mut view), [true, false, false, true, false]);
    view.turn_to("c2");
    assert_eq!(recalls(&mut view), [true, true, false, false, false]);
    let plum = id();
    assert_eq!(view.rewrite(&ids[1], &plum, &word("plum")), None);
    over(&view, "plum", &plum);
    assert_eq!(recalls(&mut view), [true, false, false, false, true]);
}

#[test]
#[ignore = "the real agent, on the person's plan"]
fn claude_back() {
    let settings = Settings {
        model: Some("haiku".into()),
        ..Settings::default()
    };
    goes_back("claude", settings);
}

#[test]
#[ignore = "the real agent, on the person's plan"]
fn codex_back() {
    let settings = Settings {
        effort: Some("low".into()),
        ..Settings::default()
    };
    goes_back("codex", settings);
}

#[test]
#[ignore = "the real agent, on the person's plan"]
fn claude() {
    goes_through(
        "claude",
        Settings {
            model: Some("haiku".into()),
            access: Some(Access::Ask),
            ..Settings::default()
        },
    );
}

#[test]
#[ignore = "the real agent, on the person's plan"]
fn codex() {
    goes_through(
        "codex",
        Settings {
            effort: Some("low".into()),
            access: Some(Access::Ask),
            ..Settings::default()
        },
    );
}

#[test]
#[ignore = "the real agent, on the person's plan"]
fn claude_asks_a_question_of_its_own() {
    let rig = Rig::real("real-question", "5000,600000,600000");
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.set(Settings {
        model: Some("haiku".into()),
        ..Settings::default()
    });
    let ask = id();
    view.send(
        &ask,
        "Ask me with the AskUserQuestion tool which number I like, 17 or 42. Then name my answer.",
        true,
    );
    let seen = view.within(60, "a question", |s| !s.head.asks.is_empty());
    let AskWhat::Questions { questions } = &seen.head.asks[0].what else {
        panic!("{:?}", seen.head.asks)
    };
    // It may ask in the person's language, so the choice is told by its number.
    let number = questions[0].options.iter().find(|o| o.label.contains("42"));
    let chosen = [(questions[0].id.clone(), vec![number.unwrap().label.clone()])];
    view.answer(Answer::Chosen(chosen.into()));
    let seen = over(&view, "the answer", &ask);
    assert!(seen.texts().last().unwrap().contains("42"));
}

/// Costs nothing: no message is sent.
#[test]
#[ignore = "the real agents"]
fn commands_of_a_folder() {
    let rig = Rig::real("real-commands", USUAL);
    let mut view = rig.view();
    let folder = rig.root.join("work").to_string_lossy().into_owned();
    for (n, agent) in ["claude", "codex"].into_iter().enumerate() {
        let request = talk::wire::Request::Commands {
            model: None,
            agent: agent.into(),
            folder: folder.clone(),
        };
        let from = std::time::Instant::now();
        assert_eq!(view.ask(request), None);
        let seen = view.within(25, "the commands", |s| s.commands.len() > n);
        let commands = seen.commands[n].1.as_ref().expect("it could tell");
        let own = commands.iter().filter(|c| c.first).count();
        let models = view.agents(agent).models.len();
        println!(
            "{agent}: {} commands, {own} of its own, {models} models, {:?}",
            commands.len(),
            from.elapsed()
        );
        assert!(!commands.is_empty() && models > 0);
    }
}

/// Costs nothing: no message is sent. The records are only read.
#[test]
#[ignore = "the real agents"]
fn plans_and_tokens_of_a_week() {
    let rig = Rig::real("real-plans", USUAL);
    let mut view = rig.view();
    let from = std::time::Instant::now();
    assert_eq!(view.ask(talk::wire::Request::Plans), None);
    let seen = view.within(25, "the plans", |s| s.plans.len() == 2 && !s.asks_plans);
    for (agent, plan) in &seen.plans {
        let known = plan
            .limits
            .iter()
            .all(|l| !l.vague && l.span != Stretch::Unknown);
        println!(
            "{agent}: {} limits, {:?}",
            plan.limits.len(),
            from.elapsed()
        );
        assert!(
            known && plan.error.is_none() && plan.left().is_some(),
            "{plan:?}"
        );
    }
    let from = std::time::Instant::now();
    let week = |n: u64| super::millis() - (7 - n) * 86_400_000;
    let days = (0..8).map(week).collect();
    assert_eq!(view.ask(talk::wire::Request::Tokens { days }), None);
    let used = view
        .within(60, "the tokens", |s| !s.tokens.is_empty())
        .tokens;
    let days: Vec<usize> = used
        .iter()
        .map(|u| u.1.iter().filter(|n| **n > 0).count())
        .collect();
    println!(
        "tokens of a week: {:?}, days with some: {days:?}",
        from.elapsed()
    );
}

/// All conversations of this computer, only read: how long the first look takes,
/// how long the next, and how long the largest one takes to open.
#[test]
#[ignore = "reads the conversations of whoever runs it"]
fn past_conversations_of_this_computer() {
    let rig = Rig::real("past-real", "300,600000,600000,0,0");
    let mut view = rig.view();
    let mut look = |words: &str| {
        let (from, words) = (std::time::Instant::now(), words.to_owned());
        let ask = talk::wire::Request::Past {
            words: words.clone(),
        };
        assert_eq!(view.ask(ask), None);
        let seen = view.within(60, "all of them", |s| {
            s.sought == Some((words.clone(), false))
        });
        (from.elapsed(), seen)
    };
    let (first, seen) = look("");
    let (next, _) = look("");
    let (word, _) = look("the");
    let size = |file: &std::path::Path| file.metadata().map_or(0, |m| m.len());
    println!("the first look {first:?}, the next {next:?}, by a word {word:?}");
    println!(
        "kept in {} KB, {} projects",
        size(&rig.root.join("state/past.json")) >> 10,
        seen.projects.used.len()
    );
    let agent = agents::Agent::Claude;
    let sized = |p: &&Past| agent.record(&p.session).map_or(0, |f| size(&f));
    let of_claude = seen.past.iter().filter(|p| p.agent == "claude");
    let largest = of_claude.max_by_key(sized).unwrap();
    let from = std::time::Instant::now();
    let open = talk::wire::Request::Open {
        terminal_opened: None,
        chat: CHAT.into(),
        agent: "claude".into(),
        session: largest.session.clone(),
        folder: largest.folder.clone(),
        title: largest.title.clone(),
    };
    assert_eq!(view.ask(open), None);
    view.watch();
    let seen = view.within(60, "the conversation", |s| !s.items.is_empty());
    println!(
        "{} MB opened in {:?}: {} items and {} before them",
        sized(&largest) >> 20,
        from.elapsed(),
        seen.items.len(),
        seen.start
    );
}
