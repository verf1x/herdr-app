//! Windows keys in a real Shell over GPUI's test window. The fixture has no
//! module store, external engine, desktop, clipboard or user profile.
use desk::{Host, Model, Shell, Tab};
use feed::look::Look;
use gpui::{
    AppContext, OperatingSystem, PlatformInfo, PlatformTarget, TestAppContext, VisualTestContext,
};
use serde_json::Value;
use std::{fs, path::PathBuf, rc::Rc};

struct Profile(PathBuf);
impl Host for Profile {
    fn keyboard(&self) -> Option<PathBuf> {
        Some(self.0.join("profile/keys.json"))
    }
}
impl Drop for Profile {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn press(cx: &mut VisualTestContext, keys: &str) -> Value {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        let tree = window.debug_a11y_tree_json().expect("activated adapter");
        assert!(!tree.contains('⌘'), "Mac hint on Windows");
        serde_json::from_str(&tree).unwrap()
    })
}

fn focus(tree: &Value) -> &str {
    let node = tree["gpui_focus"].as_str().expect("focused control");
    tree["nodes"][node]["aria"]["label"]
        .as_str()
        .expect("label")
}

#[gpui::test]
fn the_windows_window_dispatches_control_and_imported_file_shortcuts(cx: &mut TestAppContext) {
    // The same layout as scripts/test-native-windows.ps1. The profile paths
    // are explicit even when the caller has a real Herdr open.
    let path = crate::test_tmp().join(format!("shop keys {}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let host = Rc::new(Profile(path));
    let source = host.0.join("source");
    let shop = host.0.join("Shop tools");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&shop).unwrap();
    fs::write(source.join("shared.json"), b"{}").unwrap();
    fs::write(source.join("settings.json"), b"{}").unwrap();
    fs::write(
        source.join("keys.json"),
        br#"{"layout:kit":{"cmd-n":"kit.new","ctrl-shift-n":null,"f7":"kit.file"}}"#,
    )
    .unwrap();
    let profile = host.0.join("profile");
    desk::prepare_profile(&profile, Some(&source)).unwrap();
    let keys = super::read(&profile.join("keys.json"));
    assert!(keys["layout:kit"].get("cmd-n").is_none());
    assert_eq!(keys["layout:kit"].get("ctrl-shift-n"), Some(&Value::Null));

    cx.set_platform_info(PlatformInfo {
        os: OperatingSystem::Windows,
        target: PlatformTarget::Native,
    });
    cx.update(|cx| {
        host.init(cx);
        Look::light().install(cx);
    });
    let model = cx.new(|cx| Model::new(|_| 1, None, cx));
    model.update(cx, |m, _| {
        m.desk.kept.folder = shop.to_string_lossy().replace('\\', "/")
    });
    let window = cx.add_window(|w, cx| {
        let mut shell = Shell::new(model.clone(), w, cx);
        shell.watch_keys(profile.join("native-keys.json"), host.clone(), cx);
        shell
    });
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let handle = cx.update(|w, _| w.window_handle());
    assert!(cx.test_window(handle).simulate_accessibility(true));
    for look in [Look::light(), Look::dark()] {
        cx.update(|window, cx| {
            look.install(cx);
            window.refresh();
        });
        cx.run_until_parked();
        let palette = press(cx, "ctrl-shift-p");
        assert_eq!(focus(&palette), "Find a command");
        let files = press(cx, "escape ctrl-shift-e");
        assert_eq!(
            model.read_with(cx, |m, _| m.desk.kept.panel.tab),
            Some(Tab::Files)
        );
        assert!(files["nodes"].as_object().unwrap().values().any(|node| {
            node["aria"]["label"] == "Files" && node["aria"]["keyboard_shortcut"] == "Ctrl+Shift+E"
        }));
        press(cx, "ctrl-shift-e");
        assert_eq!(model.read_with(cx, |m, _| m.desk.kept.panel.tab), None);
        let finder = press(cx, "f7");
        assert_eq!(focus(&finder), "Find a file or text");
        press(cx, "ctrl-shift-e");
        assert_eq!(model.read_with(cx, |m, _| m.desk.kept.panel.tab), None);
    }
    assert!(cx.test_window(handle).simulate_accessibility(false));
}
