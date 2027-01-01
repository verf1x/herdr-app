use super::*;
use Act::*;
use talk::{Note, Reached, Said};

fn item(id: &str, body: Body) -> Item {
    let at = id.bytes().map(u64::from).sum::<u64>() * 1000;
    Item {
        id: id.into(),
        at,
        end: None,
        over: false,
        body,
    }
}

fn user(id: &str) -> Item {
    message(id, "Fix the login")
}

fn message(id: &str, text: &str) -> Item {
    let said = Said {
        transition: None,
        text: text.into(),
        files: vec![],
        mid: false,
        reached: Reached::Taken,
        turn: None,
    };
    item(id, Body::User(said))
}

fn text(id: &str, text: &str) -> Item {
    item(id, Body::Text { text: text.into() })
}

#[test]
fn reconnect_changes_only_the_different_items_and_cuts_a_shorter_tail() {
    let a = vec![
        user("a"),
        over(text("b", "first")),
        user("c"),
        text("d", "second"),
    ];
    let mut rows = Rows::new(40, a.clone(), &Head::default());
    assert!(rows.difference(rows.start(), a.clone()).is_empty());
    let first = rows.get(1);
    let mut more = a.clone();
    more[3] = text("d", "second part");
    let update = rows.difference(rows.start(), more);
    assert_eq!(update.items.len(), 1);
    assert_eq!(update.items[0].0, 43);
    rows.hear(update);
    assert_eq!(rows.get(1), first);
    assert_eq!(rows.words(43).unwrap().all(), "second part");
    let update = rows.difference(rows.start(), a[..2].to_vec());
    assert_eq!(update.cut, Some(42));
    assert!(update.items.is_empty());
    rows.hear(update);
    assert!(rows.item(42).is_none());
    assert_eq!(rows.get(1), first);
}

fn over(item: Item) -> Item {
    Item { over: true, ..item }
}

fn thought(id: &str) -> Item {
    let text = "Let me see".into();
    item(id, Body::Thought { text })
}

fn act(id: &str, act: Act) -> Item {
    let mut step = Step::new(act);
    step.state = StepState::Done;
    item(id, Body::Step(step))
}

fn run(id: &str) -> Item {
    let command = "npm test".into();
    let about = String::new();
    act(id, Run { command, about })
}

fn head(works: bool) -> Head {
    let status = if works { Status::Working } else { Status::Idle };
    Head {
        status,
        ..Head::default()
    }
}

/// The rows in short: the id of the item and what is shown of it.
fn seen(rows: &Rows) -> Vec<String> {
    let all = rows.rows.iter().map(|r| {
        let id = rows.item(r.place).map_or("–", |i| &i.id);
        let part = match r.part {
            Part::Message { whole: None } => "message".into(),
            Part::Message { whole: Some(whole) } => format!("long {whole}"),
            Part::Worked { open } => format!("worked {open}"),
            Part::Group { count, open } => format!("group of {count} {open}"),
            Part::Words { piece, thought } => {
                let what = if thought { "thinks" } else { "says" };
                format!("{what} {}", rows.words(r.place).unwrap().text(piece))
            }
            Part::Step { open } => format!("step{}", if open { " open" } else { "" }),
            Part::Files { count, all } => format!("files {count} {all}"),
            other => format!("{other:?}").to_lowercase(),
        };
        format!("{id} {part}")
    });
    all.collect()
}

fn idle(items: Vec<Item>) -> Rows {
    Rows::new(0, items, &head(false))
}

#[test]
fn a_finished_turn_shows_its_answer_and_folds_the_way_to_it() {
    let items = vec![
        user("u"),
        text("a", "I look."),
        run("r"),
        thought("t"),
        over(text("b", "Done.\n\nAll of it.")),
    ];
    let mut rows = idle(items);
    let folded = [
        "u message",
        "u worked false",
        "b says Done.",
        "b says All of it.",
        "u foot",
    ];
    assert_eq!(seen(&rows), folded);
    rows.flip(1);
    let open = [
        "u message",
        "u worked true",
        "a says I look.",
        "r group of 2 false",
        "b says Done.",
    ];
    assert_eq!(seen(&rows)[..5], open);
    rows.flip(3);
    let thinks = rows.flip(5);
    assert_eq!((thinks.old, thinks.new), (5..6, 2));
    assert_eq!(seen(&rows)[5..7], ["t step open", "t thinks Let me see"]);
    rows.flip(1);
    assert_eq!(seen(&rows), folded);
}

#[test]
fn a_turn_that_goes_on_or_has_no_answer_shows_every_step() {
    let items = || vec![user("u"), text("a", "I look."), run("r")];
    let live = Rows::new(0, items(), &head(true));
    assert_eq!(
        seen(&live),
        ["u message", "a says I look.", "r step", "– working"]
    );
    // Words after a step may be on the way to the next one.
    let mut said = items();
    said.push(text("b", "And"));
    let live = Rows::new(0, said, &head(true));
    assert_eq!(seen(&live)[2..], ["r step", "b says And", "– working"]);
    let mut stopped = items();
    stopped.push(over(item("s", Body::Note(Note::Stopped))));
    assert_eq!(
        seen(&idle(stopped)),
        ["u message", "a says I look.", "r step", "s note"]
    );
}

#[test]
fn one_step_opens_directly_and_two_or_more_share_one_header() {
    let steps = |n: usize| (0..n).map(|n| run(&format!("r{n}"))).collect::<Vec<_>>();
    assert_eq!(seen(&idle(steps(1))), ["r0 step"]);
    assert_eq!(seen(&idle(steps(2))), ["r0 group of 2 false"]);
    let mut many = idle(steps(6));
    assert_eq!(seen(&many), ["r0 group of 6 false"]);
    many.flip(0);
    assert_eq!(seen(&many).len(), 7);
    // The run stays a single line even while it grows.
    let live = Rows::new(0, steps(6), &head(true));
    assert_eq!(seen(&live), ["r0 group of 6 false", "– working"]);
    // A sub-agent and a plan stand by themselves and part the rest.
    let mut parted = steps(3);
    let (about, prompt) = ("Look".to_owned(), String::new());
    parted.push(act("s", Agent { about, prompt }));
    parted.extend(["x", "y", "z"].map(run));
    assert_eq!(
        seen(&idle(parted)),
        ["r0 group of 3 false", "s step", "x group of 3 false"]
    );
}

#[test]
fn what_the_agent_does_by_itself_after_its_answer_is_another_turn() {
    let mut items = vec![user("u"), run("r"), over(text("a", "Done."))];
    items.push(item("n", Body::Note(Note::Cleared)));
    let mut rows = idle(items.clone());
    assert_eq!(
        seen(&rows)[1..],
        ["u worked false", "a says Done.", "n note", "u foot"]
    );
    // At work again: the answer stays an answer before anything new is there.
    let update = Update {
        head: Some(head(true)),
        ..Update::default()
    };
    rows.hear(update);
    assert_eq!(
        seen(&rows)[2..],
        ["a says Done.", "n note", "u foot", "– working"]
    );
    items.extend([run("q"), over(text("b", "The tests pass."))]);
    assert_eq!(
        seen(&idle(items))[5..],
        ["q worked false", "b says The tests pass.", "q foot"]
    );
}

#[test]
fn a_long_message_shows_its_beginning() {
    let lines = "line\n".repeat(15);
    assert_eq!(beginning(&lines).lines().count(), 12);
    assert_eq!(beginning(&"ж".repeat(901)).chars().count(), 800);
    assert_eq!(
        beginning(&format!("{}\n{}", "x\n".repeat(11), "y".repeat(810)))
            .lines()
            .count(),
        11
    );
    for (text, whole) in [
        ("short", None),
        (&*lines, Some(false)),
        (&"ж".repeat(901), Some(false)),
        (&"ж".repeat(900), None),
    ] {
        let rows = idle(vec![message("u", text)]);
        assert_eq!(rows.get(0).part, Part::Message { whole });
    }
}

#[test]
fn changed_files_and_pictures_stay_in_sight() {
    let edit = |id: &str, path: &str, state| {
        let path = path.to_owned();
        let mut item = act(id, Act::Edit { path: path.clone() });
        if let Body::Step(step) = &mut item.body {
            step.edits = vec![talk::Edit::of(&path, "a\n", "b\nc\n")];
            step.state = state;
        }
        item
    };
    let mut picture = act("p", Picture { prompt: "x".into() });
    if let Body::Step(step) = &mut picture.body {
        step.pictures = vec!["/p.png".into()];
    }
    let items = vec![
        user("u"),
        edit("a", "a.js", StepState::Done),
        edit("b", "b.js", StepState::Failed),
        picture,
        edit("c", "a.js", StepState::Done),
        over(text("e", "Done.")),
    ];
    let rows = idle(items.clone());
    assert_eq!(
        seen(&rows)[2..],
        ["p pictures", "e says Done.", "u files 1 false", "u foot"]
    );
    assert_eq!(changed(items.iter()), [("a.js", 4, 2)]);
}

#[test]
fn a_list_of_tasks_is_no_step() {
    let rows = idle(vec![user("u"), act("t", Tasks), over(text("a", "Done."))]);
    assert_eq!(seen(&rows), ["u message", "a says Done.", "u foot"]);
}

/// Dice that fall the same way every time.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % sides
    }
}

/// Whatever happens, and however it was folded, the rows are those of the whole
/// conversation laid out at once, and the list that hears of the changes has the same.
#[test]
fn a_change_told_is_the_change_made() {
    for seed in 1..400 {
        let (mut dice, mut all, mut works) = (Dice(seed), Vec::<Item>::new(), false);
        let mut rows = Rows::new(0, vec![], &head(false));
        let mut list: Vec<Row> = vec![];
        for n in 0..60 {
            let id = format!("i{n}");
            let change = match dice.roll(12) {
                0 if !rows.is_empty() => rows.flip(dice.roll(rows.len())),
                1 => {
                    works = !works;
                    rows.hear(Update {
                        head: Some(head(works)),
                        ..Update::default()
                    })
                }
                2 if !all.is_empty() => {
                    let cut = dice.roll(all.len());
                    all.truncate(cut);
                    rows.hear(Update {
                        cut: Some(cut),
                        ..Update::default()
                    })
                }
                3 | 4 if !all.is_empty() => {
                    // Something of before changes: a step ends, an answer turns out to be one.
                    let place = dice.roll(all.len());
                    match &mut all[place].body {
                        Body::Step(step) => step.out.push('x'),
                        Body::Text { .. } => all[place].over = true,
                        _ => {}
                    }
                    let items = vec![(place, all[place].clone())];
                    rows.hear(Update {
                        items,
                        ..Update::default()
                    })
                }
                5..=7 if all.iter().any(|i| matches!(i.body, Body::Text { .. })) => {
                    let texts = all.iter().enumerate();
                    let texts = texts.filter(|i| matches!(i.1.body, Body::Text { .. }));
                    let place = texts.map(|i| i.0).max().unwrap();
                    let more = ["\n\nMore", " words", "\n```\ncode", "\n```\n"][dice.roll(4)];
                    let Body::Text { text } = &mut all[place].body else {
                        unreachable!()
                    };
                    text.push_str(more);
                    let more = more.to_owned();
                    rows.hear(Update {
                        grown: vec![talk::Grown { place, more }],
                        ..Update::default()
                    })
                }
                kind => {
                    let new = match kind {
                        8 => user(&id),
                        9 => text(&id, "Hello."),
                        10 => thought(&id),
                        _ => run(&id),
                    };
                    all.push(new.clone());
                    rows.hear(Update {
                        items: vec![(all.len() - 1, new)],
                        ..Update::default()
                    })
                }
            };
            let at = change.old.start;
            list.splice(change.old, rows.rows[at..at + change.new].iter().copied());
            assert_eq!(list, rows.rows, "the list, seed {seed}, step {n}");
            let mut whole = Rows::new(0, all.clone(), &head(works));
            whole.flipped = rows.flipped.clone();
            whole.lay(0);
            assert_eq!(seen(&rows), seen(&whole), "seed {seed}, step {n}");
            let first = |r: &Rows| r.turns.iter().map(|t| (t.first, t.row)).collect::<Vec<_>>();
            assert_eq!(first(&rows), first(&whole));
        }
    }
}

#[test]
fn a_changed_step_is_another_row_and_a_grown_text_only_its_last_one() {
    let mut rows = Rows::new(
        0,
        vec![user("u"), run("r"), text("a", "One.\n\nTwo")],
        &head(true),
    );
    rows.flip(1);
    let ended = Update {
        items: vec![(1, run("r"))],
        ..Update::default()
    };
    // The line of a step is as high as before, what is unfolded may not be.
    assert_eq!(rows.hear(ended), Change { old: 2..3, new: 1 });
    let grown = vec![talk::Grown {
        place: 2,
        more: " more".into(),
    }];
    let grown = Update {
        grown,
        ..Update::default()
    };
    assert_eq!(rows.hear(grown), Change { old: 4..5, new: 1 });
}

#[test]
fn earlier_items_come_above_and_keep_what_was_unfolded() {
    let all = [
        user("a"),
        run("b"),
        over(text("c", "One.")),
        user("d"),
        run("e"),
        over(text("f", "Two.")),
    ];
    let mut rows = Rows::new(3, all[3..].to_vec(), &head(false));
    rows.flip(1);
    let below = seen(&rows);
    let late = Update {
        items: vec![(1, run("b"))],
        ..Update::default()
    };
    assert_eq!(rows.hear(late), Change { old: 0..0, new: 0 });
    // Not the ones that end where these begin: the conversation was cut meanwhile.
    assert_eq!(rows.older(0, all[..2].to_vec()).new, 0);
    let change = rows.older(0, all[..3].to_vec());
    assert_eq!((change.old, change.new, rows.start()), (0..0, 4, 0));
    assert_eq!(seen(&rows)[4..], below);
    assert_eq!(
        rows.turn(3).map(|i| &*i.id).collect::<Vec<_>>(),
        ["d", "e", "f"]
    );
}

#[test]
fn a_cut_above_what_is_here_leaves_an_empty_conversation() {
    let mut rows = Rows::new(5, vec![user("a")], &head(false));
    let update = Update {
        cut: Some(2),
        items: vec![(2, user("b"))],
        ..Update::default()
    };
    rows.hear(update);
    assert_eq!((rows.start(), seen(&rows)), (2, vec!["b message".into()]));
}

#[test]
fn only_a_whole_thread_envelope_folds_as_a_card() {
    let line = r#"<thread kind="task" id="a" agent="claude" title="Review" project="shop">
Check totals
<note>Internal</note>
</thread>"#;
    for kind in ["task", "start", "handoff", "report", "reply", "message"] {
        let s = line.replace("task", kind);
        let letter = talk::kit::Letter::parse(&s).unwrap();
        assert_eq!(letter.text, "Check totals");
        let initial = matches!(kind, "task" | "start" | "handoff");
        let mut rows = idle(vec![message("u", &s)]);
        assert!(
            rows.said().next().is_none(),
            "a thread card is not a typed message"
        );
        assert_eq!(
            rows.get(0).part,
            Part::Message {
                whole: Some(initial)
            }
        );
        rows.flip(0);
        assert_eq!(
            rows.get(0).part,
            Part::Message {
                whole: Some(!initial)
            }
        );
    }
    for s in [
        format!("before {line}"),
        format!("{line} after"),
        line.replace("task", "unknown"),
    ] {
        assert!(talk::kit::Letter::parse(&s).is_none());
    }
}

#[test]
fn long_turns_and_groups_are_continuous_and_search_reveals_any_item() {
    let chunks: Vec<_> = (0..123)
        .map(|i| text(&i.to_string(), "paragraph"))
        .collect();
    let rows = idle(chunks);
    for place in 0..123 {
        assert_eq!(rows.get(place).place, place);
    }
    let mut steps: Vec<_> = (0..125).map(|i| run(&i.to_string())).collect();
    steps.push(text("last", "Done"));
    let mut rows = idle(steps);
    rows.flip(0);
    rows.flip(1);
    for place in 0..125 {
        assert_eq!(rows.get(2 + place).place, place);
    }
    let (_, hit) = rows.reveal(2, None);
    assert_eq!(rows.get(hit.unwrap()).place, 2);
    assert!(matches!(
        rows.get(hit.unwrap()).part,
        Part::Step { open: true }
    ));
}

#[test]
fn joining_the_live_tail_keeps_the_latest_text_and_explicit_folds() {
    let mut rows = idle(vec![
        user("u"),
        run("a"),
        text("b", "old"),
        user("q"),
        text("r", "outdated"),
    ]);
    rows.flip(1);
    rows.flip(2);
    let mut tail = Rows::new(3, vec![user("q"), text("r", "current")], &head(true));
    tail.hear(Update {
        grown: vec![talk::Grown {
            place: 4,
            more: "!".into(),
        }],
        ..Default::default()
    });
    rows.join(tail);
    assert_eq!(rows.end(), 5);
    assert_eq!(rows.words(4).unwrap().all(), "current!");
    assert_eq!(rows.get(1).part, Part::Worked { open: true });
    assert_eq!(rows.get(2).part, Part::Step { open: true });
    assert!(matches!(rows.get(rows.len() - 1).part, Part::Working));
    rows.hear(Update {
        cut: Some(3),
        ..Default::default()
    });
    assert_eq!(rows.end(), 3);
    assert_eq!(rows.get(0).place, 0);
}

#[test]
fn earlier_pages_can_change_the_turn_of_the_visible_paragraph() {
    let mut rows = Rows::new(250, vec![text("b", "First.\n\nSecond.")], &head(false));
    let old = rows.get(1);
    assert!(matches!(old.part, Part::Words { .. }));
    rows.older(248, vec![user("q"), run("a")]);
    let (changes, at) = rows.anchor(old);
    assert!(changes.is_empty());
    assert_eq!(rows.get(at.unwrap()), old);
    assert_eq!(at, Some(3));
}

#[test]
fn explicit_step_inspection_survives_the_final_answer() {
    for clicks in 0..=2 {
        let mut rows = Rows::new(0, vec![user("u"), run("cmd")], &head(true));
        for _ in 0..clicks {
            rows.flip(1);
        }
        rows.hear(Update {
            items: vec![(2, text("done", "Done"))],
            head: Some(head(false)),
            ..Default::default()
        });
        assert_eq!(rows.get(1).part, Part::Worked { open: clicks == 1 });
    }
}

#[test]
fn a_run_summarises_actions_and_follows_only_the_last_foreground_step() {
    let calls = |back: bool| {
        let mut items = vec![
            act(
                "lost",
                Read {
                    path: "lost.rs".into(),
                },
            ),
            run("first"),
            act(
                "edit",
                Edit {
                    path: "cart.rs".into(),
                },
            ),
            run("second"),
            run("service"),
        ];
        for (i, item) in items.iter_mut().enumerate() {
            let Body::Step(step) = &mut item.body else {
                unreachable!()
            };
            step.state = match i {
                0 => StepState::Failed,
                2 => StepState::Done,
                _ => StepState::Runs,
            };
            step.back = back || i == 4;
        }
        let rows = idle(items);
        rows.activity(rows.get(0))
    };
    let info = calls(false);
    assert_eq!(info.label, "1 edit, 3 commands, 1 file read");
    assert_eq!(
        (info.count, info.running, info.background),
        (5, Some(3), true)
    );
    let background = calls(true);
    assert_eq!(background.label, info.label);
    assert!(background.background && background.running.is_none());
}

#[test]
fn streaming_text_reuses_five_thousand_actions_until_the_running_step_changes() {
    let mut items: Vec<_> = (0..5_000).map(|i| run(&i.to_string())).collect();
    let read = |state| {
        let mut step = Step::new(Read {
            path: "lost.rs".into(),
        });
        step.state = state;
        item("3", Body::Step(step))
    };
    items[3] = read(StepState::Runs);
    let mut rows = Rows::new(12, items, &head(true));
    let header = rows.get(0);
    let info = rows.activity(header);
    assert_eq!((info.count, info.running), (5_000, Some(15)));
    let same = |rows: &Rows| {
        assert_eq!(rows.get(0), header);
        assert!(std::sync::Arc::ptr_eq(&info, &rows.activity(header)));
    };
    rows.hear(Update {
        items: vec![(5_012, text("end", "First"))],
        ..Default::default()
    });
    same(&rows);
    for _ in 0..50 {
        let change = rows.hear(Update {
            grown: vec![talk::Grown {
                place: 5_012,
                more: " word".into(),
            }],
            ..Default::default()
        });
        assert_eq!(change.old, 1..2);
        same(&rows);
    }
    rows.hear(Update {
        items: vec![(15, read(StepState::Failed))],
        ..Default::default()
    });
    let updated = rows.activity(header);
    assert_eq!((updated.count, updated.running), (5_000, None));
    assert!(!std::sync::Arc::ptr_eq(&info, &updated));
}

#[test]
fn the_single_open_step_stays_open_when_other_calls_join_it_across_pages() {
    let mut rows = Rows::new(10, vec![run("ten")], &head(true));
    rows.flip(0);
    rows.hear(Update {
        items: vec![(11, act("todo", Tasks)), (12, run("twelve"))],
        ..Default::default()
    });
    let info = rows.activity(rows.get(0));
    assert_eq!(info.count, 2);
    assert_eq!(rows.get(1).part, Part::Step { open: true });
    rows.inspecting();
    rows.older(8, vec![user("eight"), run("nine")]);
    rows.hear(Update {
        items: vec![(13, over(text("reply", "Here.")))],
        ..Default::default()
    });
    let groups = rows
        .rows
        .iter()
        .filter(|r| matches!(r.part, Part::Group { .. }))
        .count();
    assert_eq!(groups, 1);
    assert_eq!(
        rows.get(1).part,
        Part::Group {
            count: 4,
            open: true
        }
    );
    assert_eq!(rows.activity(rows.get(1)).count, 3);
    assert_eq!(rows.get(3).part, Part::Step { open: true });
    assert_eq!(rows.get(7).part, Part::Worked { open: true });
    rows.flip(7);
    assert_eq!(rows.get(1).part, Part::Worked { open: false });
}
