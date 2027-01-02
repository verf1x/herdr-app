use super::*;
use gpui::{AppContext, Modifiers, TestAppContext, VisualTestContext};

#[gpui::test]
fn approval_in_kit_lists_a_view_without_running_it(cx: &mut TestAppContext) {
    // The JS host stores its profile and module registry process-wide.
    const CHILD: &str = "HERDR_PROJECT_PANEL_TEST_PID";
    if std::env::var_os(CHILD).is_none() {
        let profile = crate::test_tmp().join(format!("kit-project-host-{}", std::process::id()));
        std::fs::create_dir(&profile).unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "native::project_panels::tests::approval_in_kit_lists_a_view_without_running_it",
                "--nocapture",
            ])
            .env(CHILD, std::process::id().to_string())
            .env("HERDR_APP_HOME", profile.join("app"))
            .env("HERDR_NATIVE_HOME", profile.join("native"))
            .env("HC_SESSION", format!("test-project-{}", std::process::id()))
            .status()
            .unwrap();
        std::fs::remove_dir_all(&profile).unwrap();
        assert!(status.success());
        return;
    }
    let parent = std::env::var(CHILD).unwrap().parse::<u32>().unwrap();
    assert_eq!(
        mods::app_dir(),
        crate::test_tmp().join(format!("kit-project-host-{parent}/app"))
    );
    std::fs::create_dir_all(mods::app_dir()).unwrap();
    let home = crate::test_tmp().join(format!("herdr-kit-project-panel-{}", std::process::id()));
    std::fs::create_dir(&home).unwrap();
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _scratch = Scratch(home.clone());
    let checkout = home.join("repo");
    let source = checkout.join(".herdr/mods/probe");
    std::fs::create_dir_all(&source).unwrap();
    assert!(
        crate::spawn::command("git")
            .arg("init")
            .arg(&checkout)
            .output()
            .unwrap()
            .status
            .success()
    );
    std::fs::write(
        source.join("main.js"),
        r#"import {View, div} from 'gpui-kit';
           import {setShared, shared, run} from 'herdr';
           export default class Probe extends View {
             init(_props, cx) {
               setShared("approved-probe", (shared("approved-probe") ?? 0) + 1);
               const at = shared("probe-stamp") ?? Date.now() + 2000;
               if (shared("probe-stamp")) {
                 setShared("kit.do", {what:"words",row:{text:"reopened message"},at});
                 run("kit.do");
                 run("kit.do");
                 return;
               }
               setShared("probe-stamp", at);
               setShared("kit.do", {what:"words",row:{text:"first project message"},at});
               run("kit.do");
               setShared("kit.do", {what:"words",row:{text:"second project message"},at:at+1});
               run("kit.do");
               cx.timer.after(400, () => {
                 setShared("kit.do", {what:"words",row:{text:"mailbox changed without run"},at:at+2});
               });
             }
             render() {
               setShared("probe-result", shared("probe-input") ?? "initial");
               setShared("probe-mailbox-rendered", shared("kit.do")?.row?.text ?? null);
               return div().child("Approved project view");
             }
           }"#,
    )
    .unwrap();

    use desk::{Host, Shell};
    let host = super::super::Panels {
        core_available: true,
        layout: Value::Null,
        requests: Default::default(),
    };
    cx.update(|cx| {
        host.init(cx);
        Look::light().install(cx);
    });
    let model = cx.new(|cx| Model::new(|_| 1, None, cx));
    model.update(cx, |model, _| {
        model.desk.kept.folder.clear();
    });
    let window = cx.add_window(|w, cx| {
        let mut shell = Shell::new(model.clone(), w, cx);
        host.mount(&mut shell, w, cx);
        shell
    });
    let shell = window.root(cx).unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let redraw = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
    };
    redraw(cx);
    let tab = "guest-@project-mods";
    assert!(cx.debug_bounds(tab).is_none(), "no project on welcome screen");
    model.update(cx, |m, cx| {
        m.desk.kept.folder = checkout.to_string_lossy().into_owned();
        cx.notify();
    });
    redraw(cx);
    let project_button = cx.debug_bounds(tab).expect("local project button");
    cx.simulate_click(
        project_button.center().map(|p| p * crate::settings::zoom()),
        Modifiers::default(),
    );
    for _ in 0..20 {
        cx.executor().advance_clock(Duration::from_millis(25));
        redraw(cx);
    }
    let button = cx
        .debug_bounds("project-mod-approve")
        .expect("trust prompt");
    assert!(cx.debug_bounds("project-mod-open-probe").is_none());
    let point = button.center().map(|p| p * crate::settings::zoom());
    cx.simulate_click(point, Modifiers::default());
    redraw(cx);
    assert!(
        cx.debug_bounds("project-mod-open-probe").is_some(),
        "approve={button:?}, panel={:?}, still pending={}, error={}, approved={}",
        cx.debug_bounds("project-mods-panel"),
        cx.debug_bounds("project-mod-approve").is_some(),
        cx.debug_bounds("project-mod-error").is_some(),
        project::records(&mods::app_dir()).unwrap().len(),
    );
    assert!(cx.debug_bounds("project-mod-loaded").is_none());
    assert!(cx.debug_bounds("project-mod-error").is_none());
    assert_eq!(mods::shared("approved-probe"), None);
    let profile_message = json!({"what":"words","row":{"text":"profile message"},"at":feed::now()});
    mods::set_shared("kit.do".into(), profile_message.clone());
    let open = cx.debug_bounds("project-mod-open-probe").unwrap();
    let point = open.center().map(|p| p * crate::settings::zoom());
    cx.simulate_click(point, Modifiers::default());
    redraw(cx);
    assert!(cx.debug_bounds("project-mod-loaded").is_some());
    let draft =
        |cx: &VisualTestContext| shell.read_with(cx, |s, cx| s.composer.read(cx).draft(cx).text);
    let both = draft(cx);
    let first = both
        .find("first project message")
        .expect("first queued request");
    let second = both
        .find("second project message")
        .expect("second queued request");
    assert!(
        first < second && !both.contains("profile message"),
        "{both}"
    );
    assert_eq!(mods::shared("kit.do"), Some(profile_message.clone()));
    assert_eq!(mods::shared("probe-mailbox-rendered"), Some(json!("second project message")));
    cx.executor().advance_clock(Duration::from_millis(400));
    redraw(cx);
    assert_eq!(
        mods::shared("probe-mailbox-rendered"),
        Some(json!("mailbox changed without run"))
    );
    assert_eq!(mods::shared("kit.do"), Some(profile_message));
    assert_eq!(draft(cx), both);
    mods::set_shared("probe-input".into(), json!("updated"));
    redraw(cx);
    assert_eq!(mods::shared("probe-result"), Some(json!("updated")));
    assert_eq!(mods::shared("approved-probe"), Some(json!(1)));
    mods::set_shared(
        "kit.do".into(),
        json!({"what":"words","row":{"text":"stale"},"at":feed::now()+1}),
    );
    mods::request(mods::Request::FromProject {
        owner: "not-the-visible-copy".into(),
        generation: String::new(),
        request: Box::new(mods::Request::Run {
            name: "kit.do".into(),
            args: Value::Null,
        }),
    });
    redraw(cx);
    assert_eq!(draft(cx), both);
    model.update(cx, |m, cx| {
        m.desk.kept.folder.clear();
        cx.notify();
    });
    redraw(cx);
    assert!(cx.debug_bounds("project-mod-loaded").is_none());

    model.update(cx, |m, cx| {
        m.desk.kept.folder = checkout.to_string_lossy().into_owned();
        cx.notify();
    });
    redraw(cx);
    assert_eq!(mods::shared("approved-probe"), Some(json!(1)));
    let open = cx.debug_bounds("project-mod-open-probe").unwrap();
    let point = open.center().map(|p| p * crate::settings::zoom());
    cx.simulate_click(point, Modifiers::default());
    redraw(cx);
    assert!(cx.debug_bounds("project-mod-loaded").is_some());
    // A fresh copy can reuse the previous stamp, but only once.
    assert_eq!(draft(cx).matches("reopened message").count(), 1);
    // Returning to another chat in the same folder must retire the old JS owner.
    model.update(cx, |m, cx| {
        m.desk.page = desk::Page::Chat("another".into());
        cx.notify();
    });
    redraw(cx);
    assert!(cx.debug_bounds("project-mod-loaded").is_none());

    model.update(cx, |m, cx| {
        m.desk.page = desk::Page::New;
        cx.notify();
    });
    redraw(cx);
    let open = cx.debug_bounds("project-mod-open-probe").unwrap();
    cx.simulate_click(
        open.center().map(|p| p * crate::settings::zoom()),
        Modifiers::default(),
    );
    redraw(cx);
    assert!(cx.debug_bounds("project-mod-loaded").is_some());
    // The path string stays the same, but the folder is no longer the
    // checkout that owned this copy. Refresh must discard it without init.
    std::fs::rename(checkout.join(".git"), checkout.join("old-git")).unwrap();
    mods::request(mods::Request::Refresh);
    redraw(cx);
    assert!(cx.debug_bounds("project-mod-loaded").is_none());
    assert_eq!(mods::shared("approved-probe"), Some(json!(3)));
    std::fs::rename(checkout.join("old-git"), checkout.join(".git")).unwrap();
}
