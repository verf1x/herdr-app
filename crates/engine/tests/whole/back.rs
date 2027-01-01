//! Going back to a message, and copies.

use crate::*;

/// What the agent says it was told before.
fn recalls(view: &mut View, id: &str) -> String {
    view.send(id, "recall", true);
    let seen = view.till("what it recalls", |s| {
        s.said(id).is_some_and(|m| m.reached == Reached::Taken)
            && s.head.status == Status::Idle
            && s.items.last().is_some_and(|i| i.id != id)
    });
    let after = seen.items.iter().skip_while(|i| i.id != id);
    let mut words = after.filter_map(|i| match &i.body {
        Body::Text { text } => Some(text.clone()),
        _ => None,
    });
    let said = words.next().unwrap();
    // It says nothing when there was nothing.
    if said == "Done: recall" {
        String::new()
    } else {
        said
    }
}

fn ids(seen: &Seen) -> Vec<&str> {
    let mine = seen.items.iter();
    mine.filter(|i| matches!(i.body, Body::User(_)))
        .map(|i| i.id.as_str())
        .collect()
}

with_each! {
    reopening_a_rewritten_session_keeps_each_item_and_no_discarded_turn(rig, view, USUAL) {
        view.send("1", "steps shop", true);
        let original = view.answered("steps shop");
        assert_eq!(original.steps().len(),3);
        view.send("2", "steps discarded", true);
        view.answered("steps discarded");
        assert_eq!(view.rewrite("2","3","steps site"),None);
        let revised = view.answered("steps site");
        assert_eq!(ids(&revised), ["1","3"]);
        assert_eq!(&revised.items[..original.items.len()],original.items.as_slice());
        assert_eq!(revised.steps().len(),6);
        let session = view.till("revised row", |s| s.row().line=="Done: steps site" && s.row().session.is_some()).row().session.clone();
        assert_eq!(view.ask(Request::Close {chat:CHAT.into()}),None);
        rig.crash();
        rig.again();
        view = rig.view();
        assert_eq!(view.ask(Request::Reopen{chat:CHAT.into()}),None);
        view.watch();
        let reopened = view.answered("steps site");
        assert_eq!(reopened.items, revised.items);
        assert_eq!(reopened.row().session,session);
        assert_eq!(recalls(&mut view, "4"), "steps shop|steps site");
    }

    going_back_forgets_what_came_after(rig, view, USUAL) {
        view.send("u1", "one", true);
        view.answered("one");
        view.send("u2", "two", true);
        view.answered("two");
        // A turn that goes on is stopped first.
        view.send("u3", "count 5000 every 10", true);
        view.till("words", |s| s.texts().len() > 2);
        assert_eq!(view.rewrite("u2", "u4", "zwei"), None);
        let seen = view.answered("zwei");
        assert_eq!(ids(&seen), ["u1", "u4"]);
        assert_eq!(seen.texts(), ["Done: one", "Done: zwei"]);
        assert_eq!(recalls(&mut view, "u5"), "one|zwei");
        // Those that wait go after the new words, and a crash changes nothing.
        view.send("u6", "count 5000 every 10", true);
        view.send("u7", "later", false);
        view.till("words", |s| s.head.queue.len() == 1 && s.said("u6").is_some());
        assert_eq!(view.rewrite("u5", "u8", "count 40 every 2"), None);
        rig.crash();
        rig.again();
        let mut view = rig.view();
        view.watch();
        let seen = view.answered("later");
        assert_eq!(ids(&seen), ["u1", "u4", "u8", "u7"]);
        assert_eq!(recalls(&mut view, "u9"), "one|zwei|count 40 every 2|later");
        // The very first one: nothing is left of the conversation.
        assert_eq!(view.rewrite("u1", "a1", "eins"), None);
        let seen = view.answered("eins");
        assert_eq!(ids(&seen), ["a1"]);
        assert_eq!(recalls(&mut view, "a2"), "eins");
    }

    where_there_is_no_way_back_nothing_changes(rig, view, USUAL) {
        view.send("u1", "one", true);
        view.answered("one");
        view.send("u2", "count 100 every 10", true);
        view.till("a turn", |s| s.head.status == Status::Working && s.texts().len() > 1);
        view.send("u3", "on the way", true);
        let seen = view.answered("count 100 every 10");
        assert!(seen.said("u3").is_some_and(|m| m.mid));
        assert_eq!(view.rewrite("u3", "u4", "x"), Some(Refusal::Midway));
        assert_eq!(view.rewrite("u9", "u4", "x"), Some(Refusal::NoMessage));
        assert_eq!(view.copy("c2", Some("u3")), Some(Refusal::Midway));
        assert_eq!(view.now().items, seen.items);
        assert_eq!(recalls(&mut view, "u5"), "one|count 100 every 10|on the way");
    }

    a_copy_knows_its_part_and_the_first_one_goes_on(rig, view, USUAL) {
        view.send("u1", "one", true);
        view.answered("one");
        view.send("u2", "two", true);
        view.answered("two");
        assert_eq!(view.copy("c2", Some("u2")), None);
        assert_eq!(view.copy("c3", None), None);
        assert_eq!(view.copy("c3", None), Some(Refusal::Exists));
        view.turn_to("c2");
        let seen = view.till("the copy", |s| s.rows.len() == 3);
        assert_eq!((ids(&seen), seen.texts()), (vec!["u1"], vec!["Done: one"]));
        assert!(seen.row().copy && seen.row().title.words() == Some("one"));
        // It waits for its first words however long.
        rig.crash();
        rig.again();
        let mut view = rig.view();
        view.turn_to("c2");
        assert_eq!(recalls(&mut view, "b1"), "one");
        assert!(!view.till("a thread", |s| !s.row().copy).row().copy);
        // It has a conversation of its own, whatever happens to its program.
        view.set(Settings { model: Some("bad".into()), ..Settings::default() });
        assert_eq!(recalls(&mut view, "b2"), "one|recall");
        view.turn_to("c3");
        assert_eq!(recalls(&mut view, "d1"), "one|two");
        view.turn_to(CHAT);
        assert_eq!(recalls(&mut view, "u3"), "one|two");
    }

    a_copy_without_a_word_is_shortened_or_leaves_nothing(rig, view, USUAL) {
        for (id, text) in [("u1", "one"), ("u2", "two"), ("u3", "three")] {
            view.send(id, text, true);
            view.answered(text);
        }
        assert_eq!(view.copy("c2", None), None);
        assert_eq!(view.copy("c3", None), None);
        view.turn_to("c2");
        assert_eq!(view.rewrite("u3", "b1", "drei"), None);
        assert_eq!(ids(&view.answered("drei")), ["u1", "u2", "b1"]);
        assert_eq!(recalls(&mut view, "b2"), "one|two|drei");
        assert_eq!(view.ask(Request::Close { chat: "c3".into() }), None);
        assert_eq!(view.ask(Request::Reopen { chat: "c3".into() }), Some(Refusal::NoChat));
        view.turn_to(CHAT);
        assert_eq!(recalls(&mut view, "u4"), "one|two|three");
    }

    a_copy_not_begun_keeps_its_part_whatever_happens_to_the_first_one(rig, view, USUAL) {
        for (id, text) in [("u1", "one"), ("u2", "two")] {
            view.send(id, text, true);
            view.answered(text);
        }
        assert_eq!(view.copy("whole", None), None);
        assert_eq!(view.copy("part", Some("u2")), None);
        view.send("u3", "three", true);
        view.answered("three");
        assert_eq!(view.rewrite("u1", "u4", "eins"), None);
        view.answered("eins");
        view.send("u5", "zwei", true);
        view.answered("zwei");
        assert_eq!(view.copy("late", None), None);
        assert_eq!(view.rewrite("u5", "u6", "drei"), None);
        view.answered("drei");
        assert_eq!(recalls(&mut view, "u7"), "eins|drei");
        for (chat, part) in [("whole", "one|two"), ("part", "one"), ("late", "eins|zwei")] {
            view.turn_to(chat);
            assert_eq!(recalls(&mut view, &format!("{chat}-1")), part, "{chat}");
        }
    }

    a_copy_of_one_at_work_ends_before_its_turn(rig, view, USUAL) {
        view.send("u1", "one", true);
        view.answered("one");
        view.send("u2", "count 5000 every 10", true);
        view.till("words", |s| s.texts().len() > 1);
        assert_eq!(view.copy("c2", None), None);
        assert_eq!(view.now().head.status, Status::Working);
        view.turn_to("c2");
        assert_eq!(ids(&view.now()), ["u1"]);
        assert_eq!(recalls(&mut view, "b1"), "one");
    }
}

#[test]
fn a_thread_of_codex_that_cannot_be_cut_goes_on_in_a_copy() {
    let rig = Rig::new("back-old", USUAL);
    std::fs::write(rig.root.join("agent/old-codex"), "").unwrap();
    let mut view = rig.view();
    view.begin(&rig, "codex");
    view.send("u1", "one", true);
    view.answered("one");
    view.send("u2", "two", true);
    view.answered("two");
    assert_eq!(view.rewrite("u2", "u3", "zwei"), None);
    view.answered("zwei");
    assert_eq!(recalls(&mut view, "u4"), "one|zwei");
}

#[test]
fn without_its_record_claude_does_not_go_back() {
    let rig = Rig::new("back-gone", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    view.send("u1", "one", true);
    view.answered("one");
    view.send("u2", "two", true);
    let seen = view.answered("two");
    std::fs::remove_dir_all(rig.root.join("home/.claude/projects")).unwrap();
    assert_eq!(view.rewrite("u2", "u3", "zwei"), Some(Refusal::NoReturn));
    assert_eq!(view.now().items, seen.items);
}
