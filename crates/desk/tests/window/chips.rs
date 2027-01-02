//! Inline annotations remain ordinary words on the wire and the clipboard.
use super::*;

fn mention(scene: &mut Scene) {
    scene.write("@ca");
    scene.hear(vec![Word::News(News::Found {
        folder: "/w/shop".into(),
        words: "ca".into(),
        files: vec!["src/cart.rs".into()],
    })]);
    scene.press("hint-0");
    scene.frame(20);
}

#[gpui::test]
fn a_file_chip_moves_with_the_cursor_and_returns_with_its_own_draft(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.write("Смотри здесь");
    scene.keys("left left left left left");
    mention(&mut scene);
    assert_eq!(scene.field(), "Смотри @src/cart.rs здесь");
    assert!(scene.sees("inline: cart.rs"));
    scene.keys("backspace");
    assert_eq!(scene.field(), "Смотри здесь");
    scene.keys("cmd-z");
    assert_eq!(scene.field(), "Смотри @src/cart.rs здесь");
    assert!(scene.sees("inline: cart.rs"));
    scene.go(Page::Chat("b".into()));
    scene.tell("b", Head::default());
    scene.write("Смотри @src/cart.rs здесь");
    assert!(!scene.sees("inline: cart.rs"));
    scene.go(Page::Chat("a".into()));
    scene.frame(200);
    assert!(scene.sees("inline: cart.rs"));
    scene.keys("enter");
    assert_eq!(scene.sent(), [("Смотри @src/cart.rs здесь".into(), false)]);
}

#[gpui::test]
fn the_reference_picker_uses_the_thread_id_and_returns_to_the_cursor(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.write("Compare here");
    scene.keys("left left left left");
    scene.press("insert-reference");
    scene.write("thread b");
    scene.press("found-0");
    assert_eq!(scene.field(), "Compare thread b [thread b] here");
    assert!(scene.sees("inline: thread b"));
    scene.keys("cmd-z");
    assert_eq!(scene.field(), "Compare here");
    scene.press("insert-reference");
    scene.write("thread b");
    scene.keys("enter");
    scene.press("inline: thread b");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("b".into()));
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn a_replaced_thread_cannot_be_inserted_from_an_open_picker(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.write("Keep");
    scene.press("insert-reference");
    scene.write("thread b");
    scene.rows(vec![row("b", 9, Status::Idle)], &[]);
    scene.keys("enter");
    assert_eq!(scene.field(), "Keep");
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn referring_to_an_attachment_does_not_send_it_twice(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.press("attach");
    scene
        .cx
        .simulate_path_prompt_response(|_| Some(vec!["/w/shop/cart.rs".into()]));
    scene.cx.run_until_parked();
    scene.press("insert-reference");
    scene.write("cart.rs");
    scene.press("found-0");
    assert!(scene.sees("inline: cart.rs") && scene.sees("file: cart.rs"));
    scene.keys("enter");
    let sent = scene
        .asked()
        .into_iter()
        .find_map(|r| match r {
            Request::Send { message, .. } => Some(message),
            _ => None,
        })
        .unwrap();
    assert_eq!(sent.text, "@/w/shop/cart.rs");
    assert_eq!(sent.files, ["/w/shop/cart.rs"]);
}

#[gpui::test]
fn a_comment_reference_does_not_override_the_review_checkbox(cx: &mut TestAppContext) {
    let mut scene = Scene::beside(cx, Head::default());
    scene.comment("new-2", "better name");
    scene.press("insert-reference");
    scene.write("better name");
    scene.press("found-0");
    assert!(scene.sees("inline: a.rs:2"));
    scene.press("notes-off");
    scene.keys("cmd-l enter");
    assert_eq!(scene.sent(), [("@a.rs:2".into(), false)]);
}

fn quote(scene: &mut Scene, to: &desk::DraftTarget, text: &str) {
    let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene.cx.update(|_, cx| {
        model.update(cx, |m, cx| m.quote_terminal(to, text.to_owned(), cx));
    });
    scene.cx.run_until_parked();
}

#[gpui::test]
fn a_terminal_action_opened_before_a_swap_cannot_quote_into_another_draft(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    scene.write("One apple");
    let to = scene.model(|m| m.draft_target().unwrap());
    scene.press("park-draft");
    scene.write("Two pears");
    quote(&mut scene, &to, "private");
    assert_eq!(scene.field(), "Two pears");
    scene.press("park-draft");
    quote(&mut scene, &to, "private");
    assert_eq!(scene.field(), "One apple");
}

#[gpui::test]
fn the_terminal_selection_is_an_editable_quote_on_its_own_page(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let to = scene.model(|m| m.draft_target().unwrap());
    scene.write("aXYZb");
    scene.keys("left shift-left shift-left shift-left");
    quote(&mut scene, &to, "one\n\n  два");
    assert_eq!(scene.field(), "a\nTerminal:\n> one\n> \n>   два\n\nb");
    assert!(scene.sees("inline: Terminal"));
    scene.keys("cmd-z");
    assert_eq!(scene.field(), "aXYZb");
    scene.go(Page::Chat("b".into()));
    scene.tell("b", Head::default());
    quote(&mut scene, &to, "private");
    assert!(scene.field().is_empty());
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn a_long_terminal_quote_travels_with_its_file_through_undo_and_restart(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("window.json");
    let rows = vec![row("a", 1, Status::Idle), row("b", 2, Status::Idle)];
    let mut scene = Scene::new(cx, Some(path.clone()), rows.clone());
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    let to = scene.model(|m| m.draft_target().unwrap());
    let words = "ж".repeat(20_000);
    scene.write("debug");
    quote(&mut scene, &to, &words);
    assert!(scene.sees("inline: Terminal · .txt"));
    let draft = scene.desk(|d| d.draft());
    assert_eq!(draft.files.len(), 1);
    let file = &draft.files[0];
    assert_eq!(std::fs::read_to_string(file).unwrap(), words);
    assert_eq!(draft.text, format!("debug @{file} "));
    scene.keys("cmd-z");
    assert_eq!(scene.field(), "debug");
    assert!(scene.desk(|d| d.draft().files.is_empty()));
    scene.keys(if cfg!(target_os = "macos") {
        "cmd-shift-z"
    } else {
        "ctrl-y"
    });
    assert_eq!(scene.desk(|d| d.draft()), draft);
    scene.go(Page::Chat("b".into()));
    scene.tell("b", Head::default());
    assert!(scene.desk(|d| d.draft().files.is_empty()));
    scene.go(Page::Chat("a".into()));
    assert_eq!(scene.desk(|d| d.draft()), draft);
    assert!(scene.sees("inline: Terminal · .txt"));
    let saved = scene.desk(|d| serde_json::to_string(&d.kept).unwrap());
    assert!(!saved.contains(&words));
    assert!(scene.sent().is_empty());
    drop(scene);
    std::fs::write(&path, saved).unwrap();
    let mut again = Scene::new(cx, Some(path), rows);
    again.go(Page::Chat("a".into()));
    again.tell("a", Head::default());
    again.frame(250);
    assert_eq!(again.field(), draft.text);
    assert!(again.sees("inline: Terminal · .txt"));
    again.keys("cmd-l enter");
    let sent = again
        .asked()
        .into_iter()
        .find_map(|r| match r {
            Request::Send { message, .. } => Some(message),
            _ => None,
        })
        .unwrap();
    assert_eq!(sent.files, draft.files);
}

#[gpui::test]
fn a_long_paste_over_a_terminal_quote_stops_sending_its_file_after_restart(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let mut scene = Scene::saved_chat(cx, &root);
    scene.press("attach");
    scene.chose_file("/w/shop/catalogue.txt");
    let to = scene.model(|m| m.draft_target().unwrap());
    let terminal = "private stock\n".repeat(2_000);
    quote(&mut scene, &to, &terminal);
    let old = scene.desk(|d| d.draft().files[1].clone());
    let replacement = "new orders\n".repeat(2_000);
    scene
        .cx
        .write_to_clipboard(gpui::ClipboardItem::new_string(replacement.clone()));
    scene.keys("cmd-a cmd-v");
    assert!(scene.field().is_empty());
    scene.keys("cmd-z");
    assert!(scene.sees("inline: Terminal · .txt"));
    assert!(scene.desk(|d| d.draft().files.contains(&old)));
    scene.keys(if cfg!(target_os = "macos") {
        "cmd-shift-z"
    } else {
        "ctrl-y"
    });
    assert!(scene.field().is_empty() && !scene.sees("inline: Terminal · .txt"));
    scene.frame(600);
    drop(scene);
    let mut again = Scene::saved_chat(cx, &root);
    again.write("Compare purchase");
    again.keys("enter");
    let sent = again
        .asked()
        .into_iter()
        .find_map(|r| match r {
            Request::Send { message, .. } => Some(message),
            _ => None,
        })
        .unwrap();
    assert_eq!(sent.text, "Compare purchase");
    assert!(!sent.files.contains(&old), "{:?}", sent.files);
    assert_eq!(sent.files.len(), 2);
    assert_eq!(sent.files[0], "/w/shop/catalogue.txt");
    assert_eq!(
        std::fs::read_to_string(&sent.files[1]).unwrap(),
        replacement
    );
    assert_eq!(std::fs::read_to_string(old).unwrap(), terminal);
}

// An input method can commit an entire string in one edit.
fn commit_input(scene: &mut Scene, words: &str) {
    scene.cx.update(|window, cx| {
        let mut key = gpui::Keystroke::parse("x").unwrap();
        key.key_char = Some(words.to_owned());
        assert!(window.dispatch_keystroke(key, cx));
    });
    scene.cx.run_until_parked();
}

#[gpui::test]
fn a_direct_commit_at_the_limit_can_replace_a_whole_quote(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut scene = Scene::saved_chat(cx, &root);
    let to = scene.model(|m| m.draft_target().unwrap());
    quote(&mut scene, &to, &"stock\n".repeat(4_000));
    scene.keys("cmd-a");
    let words = "x".repeat(20_000);
    commit_input(&mut scene, &words);
    assert!(scene.field().is_empty());
    let files = scene.desk(|d| d.draft().files);
    assert_eq!(files.len(), 1);
    assert_eq!(std::fs::read_to_string(&files[0]).unwrap(), words);
    scene.keys("cmd-z");
    assert_eq!(scene.desk(|d| d.draft().files), files);
}

#[gpui::test]
fn a_long_insert_before_a_quote_and_model_keeps_their_targets(cx: &mut TestAppContext) {
    for clipboard in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let mut scene = Scene::saved_chat(cx, &root);
        let to = scene.model(|m| m.draft_target().unwrap());
        let prefix = "📦 Склад. ";
        scene.write(prefix);
        quote(&mut scene, &to, &"stock\n".repeat(4_000));
        let terminal = scene.desk(|d| d.draft().files[0].clone());
        scene.write("@big:codex");
        scene.keys("enter");
        scene.frame(220);
        scene.press("delegate-add");
        scene.frame(220);
        assert!(scene.sees("inline: @big:codex"));
        let expected = scene.field()[prefix.len()..].to_owned();
        scene.keys("cmd-up");
        scene.keys("shift-right ".repeat(prefix.chars().count()).trim_end());
        // The new selection can start with the exact words it replaces.
        let words = format!("{prefix}{}", "茶".repeat(20_000));
        if clipboard {
            scene
                .cx
                .write_to_clipboard(gpui::ClipboardItem::new_string(words.clone()));
            scene.keys("cmd-v");
        } else {
            commit_input(&mut scene, &words);
        }
        assert_eq!(scene.field(), expected);
        assert!(
            scene.sees("inline: Terminal · .txt"),
            "clipboard={clipboard}"
        );
        assert!(scene.sees("inline: @big:codex"));
        let files = scene.desk(|d| d.draft().files);
        assert_eq!(files.len(), 2);
        assert!(files.contains(&terminal));
        assert_eq!(std::fs::read_to_string(&files[0]).unwrap(), words);
        scene.frame(600);
        drop(scene);
        let mut again = Scene::saved_chat(cx, &root);
        assert!(again.sees("inline: Terminal · .txt") && again.sees("inline: @big:codex"));
        let mut changed = row("a", 1, Status::Idle);
        changed.settings.access = Some(Access::Full);
        again.rows(vec![changed], &[]);
        again.keys("cmd-l enter");
        assert!(again.sent().is_empty());
        assert_eq!(again.field(), expected);
    }
}

#[gpui::test]
fn pasting_the_exact_words_of_a_quote_does_not_restore_its_attachment(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut scene = Scene::new(
        cx,
        Some(root.path().join("window.json")),
        vec![row("a", 1, Status::Idle), row("b", 2, Status::Idle)],
    );
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    let to = scene.model(|m| m.draft_target().unwrap());
    quote(&mut scene, &to, &"stock\n".repeat(4_000));
    let words = scene.field();
    scene
        .cx
        .write_to_clipboard(gpui::ClipboardItem::new_string(words.clone()));
    scene.keys("cmd-a cmd-v");
    assert_eq!(scene.field(), words);
    assert!(!scene.sees("inline: Terminal · .txt"));
    scene.keys("cmd-z");
    assert!(scene.sees("inline: Terminal · .txt"));
    scene.keys(if cfg!(target_os = "macos") {
        "cmd-shift-z"
    } else {
        "ctrl-y"
    });
    assert!(!scene.sees("inline: Terminal · .txt"));
    scene.go(Page::Chat("b".into()));
    scene.tell("b", Head::default());
    scene.go(Page::Chat("a".into()));
    assert_eq!(scene.field(), words);
    assert!(!scene.sees("inline: Terminal · .txt"));
    scene.keys("cmd-l enter");
    assert!(
        scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Send { message, .. }
        if message.files.is_empty() && message.text == words.trim()))
    );
}
