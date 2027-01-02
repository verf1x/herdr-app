use super::*;
use gpui::{AppContext, Modifiers, TestAppContext, VisualTestContext};

#[gpui::test]
fn approval_in_kit_lists_a_view_without_running_it(cx: &mut TestAppContext) {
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
        "throw new Error('opened without a click');",
    )
    .unwrap();

    cx.update(|cx| {
        gpui_base::init(cx);
        Look::light().install(cx);
    });
    let model = cx.new(|cx| Model::new(|_| 1, None, cx));
    model.update(cx, |model, _| {
        model.desk.kept.folder = checkout.to_string_lossy().into_owned();
    });
    let window = cx.add_window(|window, cx| Panel::new(model, home.clone(), window, cx));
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
}
