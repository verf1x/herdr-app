//! Silence belongs to one chat, independent of unread state or a pending question.
use super::*;

const MUTE: &str = "Mute notifications for this thread";
const UNMUTE: &str = "Unmute notifications for this thread";

fn waiting() -> Vec<Row> {
    vec![
        row("a", 1, Status::Idle),
        Row {
            unread: true,
            ..row("b", 2, Status::Blocked)
        },
    ]
}

#[gpui::test]
fn muting_a_thread_keeps_its_inbox_entry_question_and_unread_mark(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("window.json");
    let mut scene = Scene::new(cx, Some(path.clone()), waiting());
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.write("keep this");
    scene.adapter(true);
    assert_eq!(scene.desk(Desk::badge_count), 1);
    scene.asked();
    scene.press_right("row-b");
    scene.spoken_click(MUTE);
    assert_eq!(scene.desk(Desk::badge_count), 0);
    assert!(scene.asked().is_empty());
    scene.press("inbox");
    scene.frame(240);
    assert!(scene.sees("row-b"));
    assert!(scene.desk(|d| {
        d.row("b")
            .is_some_and(|r| r.unread && r.status == Status::Blocked)
    }));
    assert_eq!(scene.field(), "keep this");
    scene.press("inbox");
    scene.pass(600);
    drop(scene);

    let mut scene = Scene::new(cx, Some(path), waiting());
    scene.adapter(true);
    assert_eq!(scene.desk(Desk::badge_count), 0);
    scene.press_right("row-b");
    scene.spoken_click(UNMUTE);
    assert_eq!(scene.desk(Desk::badge_count), 1);
    scene.press_right("row-b");
    scene.spoken_click(MUTE);
    scene.rows(vec![row("b", 7, Status::Blocked)], &[]);
    assert_eq!(scene.desk(Desk::badge_count), 1);
    scene.press_right("row-b");
    scene.control(MUTE);
    scene.keys("escape");
}

#[gpui::test]
fn notification_preferences_toggle_and_survive_the_next_window(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("window.json");
    let mut scene = Scene::new(cx, Some(path.clone()), waiting());
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    scene.adapter(true);
    scene.press("preferences");
    let system = "Use system notifications";
    assert!(!scene.model(Model::system_notifications));
    assert_eq!(scene.control(system)["aria"]["toggled"], "False");
    scene.press("settings-notifications");
    assert_eq!(scene.control(system)["aria"]["toggled"], "True");
    if cfg!(target_os = "macos") {
        scene.press("settings-badge");
        assert_eq!(
            scene.control("Inbox count on the Dock icon")["aria"]["toggled"],
            "False"
        );
        assert_eq!(scene.desk(Desk::badge_count), 0);
    } else {
        assert!(!scene.sees("settings-badge"));
    }
    scene.keys("escape");
    scene.pass(600);
    drop(scene);

    let mut scene = Scene::new(cx, Some(path), waiting());
    assert!(scene.model(Model::system_notifications));
    assert_eq!(
        scene.desk(Desk::badge_count),
        usize::from(!cfg!(target_os = "macos"))
    );
    scene.press("preferences");
    if cfg!(target_os = "macos") {
        scene.press("settings-badge");
        assert_eq!(scene.desk(Desk::badge_count), 1);
    }
    scene.press("settings-notifications");
    assert!(!scene.model(Model::system_notifications));
    scene.keys("escape");
}
