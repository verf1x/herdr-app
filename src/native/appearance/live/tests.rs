use super::*;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

struct Profile(PathBuf);

impl Drop for Profile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn save(path: &Path, text: &str) {
    let next = path.with_extension("tmp");
    fs::write(&next, text).unwrap();
    fs::rename(next, path).unwrap();
}

#[test]
fn the_next_palette_arrives_after_replacing_settings_and_the_layout_directory() {
    let old = (*settings::get()).clone();
    let dir = std::env::temp_dir().join(format!("shop theme {}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let profile = Profile(dir);
    let root = profile.0.canonicalize().unwrap();
    let prefs = root.join("settings.json");
    let layouts = root.join("layouts");
    let style = layouts.join("kit.json");
    fs::create_dir(&layouts).unwrap();
    save(&prefs, r#"{"appearance":"system"}"#);
    save(&style, "{}");
    let mut changes = listen(&root).unwrap();

    // A real directory watcher, with the same settle time as a live window.
    let mut edit = |action: &dyn Fn(), dark, expected: Option<&str>| {
        let start = Instant::now();
        action();
        loop {
            assert!(
                start.elapsed() < Duration::from_secs(2),
                "missed palette edit"
            );
            if changes.wake.try_recv().is_err() {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            std::thread::sleep(SETTLE);
            changes.settle(&root);
            let mode = if dark {
                WindowAppearance::Dark
            } else {
                WindowAppearance::Light
            };
            let next = read(&root, mode);
            if !changes.wake.is_empty() {
                continue;
            }
            if let Some(accent) = expected {
                assert_eq!(next.unwrap().install(), Some(dark));
                assert_eq!(settings::theme()["accent"], accent);
            } else {
                assert!(next.is_none());
            }
            let elapsed = start.elapsed();
            assert!(elapsed < Duration::from_secs(2));
            eprintln!("native palette edit {} ms", elapsed.as_millis());
            break;
        }
    };
    edit(
        &|| {
            save(
                &prefs,
                r##"{"appearance":"system","colors":{"accent":"#105ea2"}}"##,
            )
        },
        false,
        Some("#105ea2"),
    );
    edit(&|| save(&prefs, "{"), false, None);
    assert_eq!(settings::theme()["accent"], "#105ea2");
    edit(
        &|| {
            save(
                &prefs,
                r##"{"appearance":"system","colors":{"accent":"#5dcaa2"}}"##,
            )
        },
        true,
        Some("#5dcaa2"),
    );
    edit(
        &|| {
            fs::rename(&layouts, root.join("previous")).unwrap();
            fs::create_dir(&layouts).unwrap();
            save(&style, r##"{"colors":{"accent":"#5c715a"}}"##);
        },
        true,
        Some("#5c715a"),
    );
    edit(
        &|| save(&style, r##"{"colors":{"accent":"#6c63ff"}}"##),
        false,
        Some("#6c63ff"),
    );
    settings::set(old);
}
