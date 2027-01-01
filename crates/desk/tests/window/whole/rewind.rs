//! GPUI, a private real engine, an isolated Git checkout and a stand-in.
use super::*;
use std::fs;
use talk::review::Report;

fn wait_for(reader: &mut Real, id: &'static str) {
    let end = Instant::now() + Duration::from_secs(30);
    while !reader.scene.sees(id) {
        assert!(
            !reader.scene.sees("rewind-warning")
                && !reader.scene.sees("review-warning")
                && Instant::now() < end,
            "waiting for {id}"
        );
        let word = reader
            .words
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|why| panic!("{id}: {why}"));
        reader.scene.hear(vec![word]);
    }
}

#[gpui::test]
fn a_message_restores_the_shared_checkout_and_opens_only_the_earlier_copy(cx: &mut TestAppContext) {
    let rig = Rig::new("window-rewind", USUAL);
    let work = rig.root.join("work");
    let file = work.join("cart");
    let git = |args: &[&str]| {
        let result = std::process::Command::new("git")
            .current_dir(&work)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["-c", "user.name=Kim", "-c", "user.email=kim@shop.test"])
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        result.stdout
    };
    git(&["init", "-q", "-b", "main"]);
    fs::write(&file, "in index\n").unwrap();
    git(&["add", "cart"]);
    git(&["commit", "-qm", "Cart"]);
    fs::write(&file, "unsent edits\n").unwrap();
    let mut observer = rig.view();
    observer.begin(&rig, "claude");
    let wait = |view: &rig::View, n: usize| {
        view.till("saved turn", |s| {
            s.reviews
                .iter()
                .filter(|(id, tag, answer)| {
                    id == CHAT && *tag == 0 && matches!(answer, Ok(Report::Refresh))
                })
                .count()
                >= n
        });
    };
    observer.send("first", "first", true);
    observer.answered("first");
    wait(&observer, 1);
    observer.send("second", "hold stream", true);
    observer.till("working", |s| s.texts().contains(&"Working"));
    fs::write(&file, "during second answer\n").unwrap();
    fs::write(rig.root.join("agent/retry-go"), "go").unwrap();
    observer.answered("hold stream");
    wait(&observer, 2);

    let mut reader = open(cx, &rig);
    reader.done("claude", "hold stream");
    let source = reader.current();
    let original = reader.texts();
    reader.scene.press_right("said-second");
    reader.scene.press("rewind-from-message");
    wait_for(&mut reader, "rewind-apply");
    assert!(reader.scene.sees("rewind-path-0"));
    assert_eq!(fs::read_to_string(&file).unwrap(), "during second answer\n");
    reader.scene.press("rewind-apply");
    reader.till("earlier copy", |m, answer| {
        m.desk.open().is_some_and(|r| r.chat != CHAT) && answer == "Done: first"
    });
    assert_eq!(reader.texts(), ["Done: first"]);
    assert_eq!(fs::read_to_string(&file).unwrap(), "unsent edits\n");
    assert_eq!(git(&["show", ":cart"]), b"in index\n");
    reader.scene.press("row-c1");
    reader.done("claude", "hold stream");
    assert_eq!(reader.current().session, source.session);
    assert_eq!(reader.current().turn, source.turn);
    assert_eq!(fs::read_to_string(&file).unwrap(), "unsent edits\n");
    // The rewind is a separate, reversible file operation on the original.
    reader.scene.adapter(true);
    reader.scene.keys("cmd-shift-g");
    reader.scene.frame(250);
    wait_for(&mut reader, "by-turn");
    reader.scene.press("by-turn");
    wait_for(&mut reader, "restore-turn");
    assert_eq!(
        reader.scene.control("Rewind · turn 2")["aria"]["role"],
        "Button"
    );
    assert_eq!(
        reader.scene.control("Undo file rewind")["aria"]["role"],
        "Button"
    );
    reader.scene.press("restore-turn");
    wait_for(&mut reader, "confirm-restore");
    assert_eq!(fs::read_to_string(&file).unwrap(), "unsent edits\n");
    reader.scene.press("confirm-restore");
    wait_for(&mut reader, "restore-turn");
    assert_eq!(
        reader.scene.control("Redo file rewind")["aria"]["role"],
        "Button"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "during second answer\n");
    assert_eq!(git(&["show", ":cart"]), b"in index\n");
    assert_eq!(reader.current().session, source.session);
    assert_eq!(reader.texts(), original);
}
