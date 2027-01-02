//! Model pickers use the existing mod runtime and commands. No script is
//! loaded unless the user and the installed mod both opt in.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

fn selected(root: &Path) -> bool {
    if read(&root.join("settings.json"))["model_picker"] != "orbit" {
        return false;
    }
    let dir = root.join("mods/orbit");
    dir.join("main.js").is_file() && read(&dir.join("mod.json"))["modelPicker"] == "codex"
}

pub(super) fn install(model: &Entity<desk::Model>, loaded: &Rc<RefCell<Loaded>>, cx: &mut App) {
    if !selected(&mods::app_dir()) {
        return;
    }
    let weak = Rc::downgrade(loaded);
    model.update(cx, |m, _| {
        m.set_model_picker(move |model, mut props, window, cx| {
            let Some(loaded) = weak.upgrade() else {
                return false;
            };
            if !selected(&mods::app_dir()) {
                return false;
            }
            let id = format!("model-picker-{}", NEXT.fetch_add(1, Ordering::Relaxed));
            let token = props["token"].take();
            props["overlay"] = json!(id);
            let mut active = loaded.borrow_mut();
            let previous = window.focused(cx);
            let next = match active.load("orbit", props, window, cx) {
                Ok(view) => view,
                Err(error) => {
                    eprintln!("herdr-app: model picker unavailable: {error:#}");
                    return false;
                }
            };
            // The plugin can request focus in init(). Let the overlay record
            // the composer as the return target before restoring plugin focus.
            let requested = window.focused(cx).filter(|f| Some(f) != previous.as_ref());
            if let Some(back) = previous {
                back.focus(window, cx);
            }
            let view = next.root.clone();
            active.dialog = Some((id.clone(), next));
            active.picker = Some((id, token));
            active.shown();
            drop(active);
            over::open(
                model,
                "guest-dialog",
                over::Place::Center,
                window,
                cx,
                |_, _| Dialog {
                    width: 650.,
                    height: 480.,
                    view,
                },
            );
            if let Some(focus) = requested {
                focus.focus(window, cx);
            }
            true
        });
    });
}

pub(super) fn choice(active: &Loaded, args: &Value) -> Option<Value> {
    let (id, token) = active.picker.as_ref()?;
    if args["picker"].as_str()? != id || active.dialog.as_ref()?.0 != *id {
        return None;
    }
    let mut patch = args["patch"].as_object()?.clone();
    patch.insert("token".into(), token.clone());
    Some(Value::Object(patch))
}

#[test]
fn the_profile_and_the_installed_picker_must_both_opt_in() {
    let root = crate::test_tmp().join(format!("herdr-picker-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let dir = root.join("mods/orbit");
    std::fs::create_dir_all(&dir).unwrap();
    let settings = root.join("settings.json");
    std::fs::write(&settings, r#"{"model_picker":"orbit"}"#).unwrap();
    assert!(!selected(&root));
    std::fs::write(dir.join("main.js"), "").unwrap();
    assert!(!selected(&root));
    std::fs::write(dir.join("mod.json"), r#"{"modelPicker":"codex"}"#).unwrap();
    assert!(selected(&root));
    for config in ["{}", r#"{"model_picker":"../orbit"}"#, "broken"] {
        std::fs::write(&settings, config).unwrap();
        assert!(!selected(&root));
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui::test]
fn the_codex_picker_routes_choices_and_falls_back_when_removed(cx: &mut gpui::TestAppContext) {
    use desk::{Host, Model};
    use gpui::AppContext;
    use std::{fs, process::Command};

    // Isolate JS policy, keyboard bindings and shared state in a child.
    if std::env::var_os("HERDR_PICKER_FIXTURE").is_none() {
        let home = crate::test_tmp().join(format!("herdr-picker-window-{}", std::process::id()));
        fs::create_dir(&home).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "native::picker::the_codex_picker_routes_choices_and_falls_back_when_removed",
                "--nocapture",
            ])
            .env("HERDR_PICKER_FIXTURE", "1")
            .env("HERDR_APP_HOME", home.join("app"))
            .env("HERDR_NATIVE_HOME", home.join("engine"))
            .status();
        fs::remove_dir_all(home).unwrap();
        assert!(status.unwrap().success());
        return;
    }
    let dir = mods::mods_dir().join("orbit");
    fs::create_dir_all(&dir).unwrap();
    fs::write(settings::path(), r#"{"model_picker":"orbit"}"#).unwrap();
    fs::write(
        dir.join("mod.json"),
        r#"{"modelPicker":"codex","title":"Orbit","place":"none"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("main.js"),
        r#"
        import {View, div} from "gpui-kit";
        import {props, run} from "herdr";
        export default class Picker extends View {
            init() {
                const {catalog,overlay} = props();
                run("kit.do", {picker:overlay, patch:{model:catalog.models[1].id}});
            }
            render() { return div().child("Test picker"); }
        }
    "#,
    )
    .unwrap();
    // An optional external checkout exercises the actual plugin without
    // shipping any of its implementation in the application.
    let plugin = std::env::var_os("HERDR_TEST_ORBIT");
    if let Some(path) = plugin.as_ref() {
        for entry in fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                fs::copy(entry.path(), dir.join(entry.file_name())).unwrap();
            }
        }
    }
    let host = Panels {
        core_available: true,
        layout: Value::Null,
        requests: RefCell::default(),
    };
    cx.update(|cx| {
        host.init(cx);
        host.theme(WindowAppearance::Light).install(cx);
    });
    let model = cx.new(|cx| Model::new(|_| 1, None, cx));
    model.update(cx, |m, _| {
        m.desk.agents = vec![
            serde_json::from_value(json!({
                "agent":"codex","name":"Codex","installed":true,"usual":{"model":"mars"},
                "can":{"mark":"/","steer":true,"pictures":true,"stop_job":false,
                       "go_back":true,"compact":false,"hear_why":true,"speed_costs":false},
                "models":[{"id":"mars","name":"Mars","efforts":[],"speeds":[],"about":""},
                          {"id":"earth","name":"Earth","efforts":[],"speeds":[],"about":""}]
            }))
            .unwrap(),
        ];
        m.desk.select_agent("codex".into());
    });
    let window = cx.add_window(|w, cx| {
        let mut shell = Shell::new(model.clone(), w, cx);
        host.mount(&mut shell, w, cx);
        shell
    });
    let cx = &mut gpui::VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    let click = |cx: &mut gpui::VisualTestContext| {
        let at = cx.debug_bounds("model").expect("model selector").center();
        cx.simulate_click(at, Default::default());
        cx.run_until_parked();
    };
    click(cx);
    if plugin.is_some() {
        cx.simulate_keystrokes("right");
        cx.run_until_parked();
    }
    assert_eq!(
        model
            .read_with(cx, |m, _| m.desk.settings().model)
            .as_deref(),
        Some("earth")
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    fs::remove_file(dir.join("main.js")).unwrap();
    click(cx);
    assert!(cx.debug_bounds("pick-model-mars").is_some());
    assert_eq!(
        model
            .read_with(cx, |m, _| m.desk.settings().model)
            .as_deref(),
        Some("earth")
    );
}
