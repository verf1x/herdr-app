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
            let Some(loaded) = weak.upgrade() else { return false };
            if !selected(&mods::app_dir()) {
                return false;
            }
            let id = format!("model-picker-{}", NEXT.fetch_add(1, Ordering::Relaxed));
            let token = props["token"].take();
            props["overlay"] = json!(id);
            let mut active = loaded.borrow_mut();
            let next = match active.load("orbit", props, window, cx) {
                Ok(view) => view,
                Err(error) => {
                    eprintln!("herdr-app: model picker unavailable: {error:#}");
                    return false;
                }
            };
            let view = next.root.clone();
            active.dialog = Some((id.clone(), next));
            active.picker = Some((id, token));
            active.shown();
            drop(active);
            over::open(model, "guest-dialog", over::Place::Center, window, cx, |_, _| Dialog {
                width: 650.,
                height: 480.,
                view,
            });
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
