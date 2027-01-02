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
           import {setShared} from 'herdr';
           export default class Probe extends View {
             init() { setShared("approved-probe", true); }
             render() { return div().child("Approved project view"); }
           }"#,
    )
    .unwrap();

    cx.update(|cx| {
        use desk::Host;
        super::super::Panels {
            core_available: false,
            layout: Value::Null,
            requests: Default::default(),
        }
        .init(cx);
        Look::light().install(cx);
    });
    let model = cx.new(|cx| Model::new(|_| 1, None, cx));
    model.update(cx, |model, _| {
        model.desk.kept.folder = checkout.to_string_lossy().into_owned();
    });
    let window = cx.add_window(|window, cx| Panel::new(model.clone(), home.clone(), window, cx));
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let redraw = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
    };
    redraw(cx);
    let button = cx
        .debug_bounds("project-mod-approve")
        .expect("trust prompt");
    assert!(cx.debug_bounds("project-mod-open-probe").is_none());
    cx.simulate_click(button.center(), Modifiers::default());
    redraw(cx);
    assert!(cx.debug_bounds("project-mod-open-probe").is_some());
    assert!(cx.debug_bounds("project-mod-loaded").is_none());
    assert!(cx.debug_bounds("project-mod-error").is_none());
    assert_eq!(mods::shared("approved-probe"), None);
    let open = cx.debug_bounds("project-mod-open-probe").unwrap();
    cx.simulate_click(open.center(), Modifiers::default());
    redraw(cx);
    assert!(cx.debug_bounds("project-mod-loaded").is_some());
    assert_eq!(mods::shared("approved-probe"), Some(json!(true)));
    model.update(cx, |m, cx| {
        m.desk.kept.folder.clear();
        cx.notify();
    });
    redraw(cx);
    assert!(cx.debug_bounds("project-mod-loaded").is_none());
}
