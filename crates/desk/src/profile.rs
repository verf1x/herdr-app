//! Project lists cross profiles only on request. Sessions, permissions,
//! local storage and executable mods stay in the profile that owns them.
use crate::{Kept, Shape};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

pub(crate) mod source;

fn read(path: &Path) -> Result<Value> {
    match source::read(path, 64 * 1024 * 1024) {
        Ok(b) => serde_json::from_slice(&b).with_context(|| path.display().to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(e.into()),
    }
}

fn save(path: &Path, value: &Value) -> Result<()> {
    client::create_private(path, &serde_json::to_vec_pretty(value)?)?;
    Ok(())
}

fn only(value: &Value, keys: &[&str]) -> Value {
    let mut map = json!({});
    for key in keys {
        if let Some(v) = value.get(*key) {
            map[*key] = v.clone();
        }
    }
    map
}

// Names are looked up under the new profile's themes directory. A theme
// reference must never turn into a path supplied by the old profile.
fn name(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        !matches!(s.trim(), "" | "." | "..")
            && s.len() <= 255
            && !s.contains(['/', '\\', ':'])
            && !s.contains(char::is_control)
    })
}

fn hex(value: &Value, alpha: bool) -> bool {
    value.as_str().is_some_and(|s| {
        let digits = s.trim().trim_start_matches('#');
        (digits.len() == 6 || (alpha && digits.len() == 8))
            && digits.bytes().all(|b| b.is_ascii_hexdigit())
    })
}

fn colors(out: &mut Value, data: &Value) {
    // Same palette roles as settings::resolve, including ANSI slots 0..15.
    for (key, color) in data["colors"].as_object().into_iter().flatten() {
        let role = matches!(
            key.as_str(),
            "background"
                | "terminal_foreground"
                | "foreground"
                | "surface"
                | "canvas"
                | "chrome"
                | "popover"
                | "raised"
                | "hover"
                | "selected"
                | "border"
                | "input"
                | "muted"
                | "dim"
                | "accent"
                | "accent_foreground"
                | "solid"
                | "solid_foreground"
                | "ring"
                | "selection"
                | "cursor"
                | "working"
                | "blocked"
                | "done"
                | "idle"
                | "unknown"
        ) || key
            .strip_prefix("ansi")
            .is_some_and(|n| matches!(n.as_bytes(), [b'0'..=b'9'] | [b'1', b'0'..=b'5']));
        if role && hex(color, true) {
            out["colors"][key] = color.clone();
        }
    }
}

fn theme_file(data: &Value) -> Value {
    let mut out = json!({});
    for key in ["background", "foreground", "selection", "cursor"] {
        if hex(&data[key], false) {
            out[key] = data[key].clone();
        }
    }
    if let Some(ansi) = data["ansi"].as_array()
        && ansi.len() == 16
        && ansi.iter().all(|v| hex(v, false))
    {
        out["ansi"] = data["ansi"].clone();
    }
    colors(&mut out, data);
    out
}

fn number(value: &Value, limits: std::ops::RangeInclusive<f64>) -> bool {
    value.as_f64().is_some_and(|v| limits.contains(&v))
}

fn look(out: &mut Value, data: &Value) {
    let theme = &data["theme"];
    if let Some(choice) = name(theme) {
        out["theme"] = json!(choice);
    } else if let (Some(light), Some(dark)) = (name(&theme["light"]), name(&theme["dark"])) {
        out["theme"] = json!({"light": light, "dark": dark});
    }
    colors(out, data);
    for key in ["font", "ui_font"] {
        if let Some(font) = name(&data[key]) {
            out[key] = json!(font);
        }
    }
    for key in ["font_weight", "font_weight_bold"] {
        if data[key].as_u64().is_some_and(|n| (100..=900).contains(&n)) {
            out[key] = data[key].clone();
        }
    }
    for (key, limits) in [
        ("font_size", 6.0..=72.0),
        ("terminal_line_height", 0.8..=2.0),
        ("terminal_cell_width", 0.8..=2.0),
        ("terminal_scroll_speed", 0.1..=5.0),
    ] {
        if number(&data[key], limits) {
            out[key] = data[key].clone();
        }
    }
}

// Keep the effective appearance, with the Kit root's overrides as in
// Settings::compose. The native picker edits settings.json, so a saved layout
// must not pin the old theme above the next choice.
fn settings(data: &Value, root: &Value, layout: &mut Value) -> Value {
    let mut out = json!({});
    look(&mut out, data);
    look(&mut out, root);
    if number(&root["terminal_opacity"], 0.0..=1.0) {
        layout["terminal_opacity"] = root["terminal_opacity"].clone();
    }
    if let Some(padding) = root["terminal_padding"].as_array()
        && padding.len() == 2
        && padding.iter().all(|v| number(v, 0.0..=1024.0))
    {
        layout["terminal_padding"] = root["terminal_padding"].clone();
    }
    for (key, limits) in [("zoom", 0.5..=3.0), ("minimum_contrast", 1.0..=21.0)] {
        if number(&data[key], limits) {
            out[key] = data[key].clone();
        }
    }
    if matches!(
        data["appearance"].as_str(),
        Some("light" | "dark" | "system")
    ) {
        out["appearance"] = data["appearance"].clone();
    }
    if matches!(
        data["option_as_alt"].as_str(),
        Some("auto" | "on" | "off" | "left" | "right")
    ) {
        out["option_as_alt"] = data["option_as_alt"].clone();
    }
    for key in [
        "font_ligatures",
        "terminal_rtl",
        "copy_on_select",
        "pane_scrollbars",
    ] {
        if data[key].is_boolean() {
            out[key] = data[key].clone();
        }
    }
    // Respect an opt-out even if another field was malformed. No grants cross.
    if data["clipboard_write"] == false {
        out["clipboard_write"] = json!(false);
    }
    let sounds = &data["sounds"];
    if let Some(enabled) = sounds["enabled"].as_bool() {
        out["sounds"]["enabled"] = json!(enabled);
    }
    for key in ["done", "blocked"] {
        if let Some(file) = sounds[key].as_str()
            && !file.contains(char::is_control)
            && !file.contains('"')
            && !file.starts_with("//")
            && !file.starts_with("\\\\")
            && !file.contains("://")
            && Path::new(file)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("mp3"))
        {
            out["sounds"][key] = json!(file);
        }
    }
    out
}

fn shape(v: &Value) -> Shape {
    let mut prefs = serde_json::to_value(Shape::default()).unwrap();
    for field in [
        "list", "group", "row", "branch", "mark", "under", "few", "count", "mine",
    ] {
        if let Some(value) = v.get(field) {
            let mut next = prefs.clone();
            next[field] = value.clone();
            if serde_json::from_value::<Shape>(next.clone()).is_ok() {
                prefs = next;
            }
        }
    }
    if let Some(icon) = v.get("icon") {
        let mut next = prefs.clone();
        next["sign"] = if icon == "project" {
            json!("folder")
        } else {
            icon.clone()
        };
        if serde_json::from_value::<Shape>(next.clone()).is_ok() {
            prefs = next;
        }
    }
    let mut s: Shape = serde_json::from_value(prefs).unwrap();
    s.threads_first = v["first"] == "threads";
    s.all_threads = v["lower"] == "all";
    s.calm_line = v["calm"] == "line";
    s.words = v["step"] != false;
    s.nest_two = v["nest"] == "two";
    s.one = v["unfold"] == "one";
    s.high = (100. * v["high"].as_f64().unwrap_or(1.))
        .round()
        .clamp(70., 170.) as u32;
    s.scale = (100. * v["scale"].as_f64().unwrap_or(1.))
        .round()
        .clamp(85., 130.) as u32;
    s.few = s.few.min(1000);
    s.sound()
}

fn identifier(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn shared_preferences(shared: &Value) -> Value {
    let mut prefs = json!({});
    if let Some(agent) = shared["kit.agent"].as_str().filter(|id| identifier(id)) {
        prefs["kit.agent"] = json!(agent);
    }
    // The Kit store uses the ungrouped view for settings saved before v2.
    let list = &shared["kit.look"];
    if list.is_object() {
        let s = shape(list);
        let current = list["v"] == 2;
        prefs["kit.look"] = json!({
            "v":2,"list":s.list,"first":if s.threads_first { "threads" } else { "projects" },
            "lower":if s.all_threads { "all" } else { "live" },"row":s.row,
            "group":if current { s.group } else { crate::shape::Group::None },
            "calm":if current && s.calm_line { "line" } else { "same" },
            "step":s.words,"icon":s.sign,"branch":s.branch,"mark":s.mark,"under":s.under,
            "nest":if s.nest_two { "two" } else { "line" },"few":s.few,
            "unfold":if s.one { "one" } else { "many" },"count":s.count,"mine":s.mine,
            "high":f64::from(s.high) / 100.,"scale":f64::from(s.scale) / 100.
        });
    }
    for key in ["kit.share", "kit.split", r#"["sidebar.width","kit"]"#] {
        if shared[key].is_number() {
            prefs[key] = shared[key].clone();
        }
    }
    // Per-folder trees, scope, files and review notes stay in the old profile.
    for key in ["sidebar.collapsed", "kit.tree", "kit.all", "kit.preview"] {
        if shared[key].is_boolean() {
            prefs[key] = shared[key].clone();
        }
    }
    for (tab, width) in shared["kit.widths"].as_object().into_iter().flatten() {
        if identifier(tab) && width.is_number() {
            prefs["kit.widths"][tab] = width.clone();
        }
    }
    let font = &shared["kit.font"];
    if matches!(
        font["ui"].as_str(),
        Some("Geist" | ".SystemUIFont" | "Inter" | "IBM Plex Sans")
    ) {
        prefs["kit.font"]["ui"] = font["ui"].clone();
    }
    if matches!(
        font["code"].as_str(),
        Some(
            "JetBrains Mono"
                | "Geist Mono"
                | "IBM Plex Mono"
                | "Menlo"
                | "SF Mono"
                | "Fira Code"
                | "FiraCode Nerd Font"
        )
    ) || font.get("code").is_some_and(Value::is_null)
    {
        prefs["kit.font"]["code"] = font["code"].clone();
    }
    for (agent, taste) in shared["kit.taste"].as_object().into_iter().flatten() {
        if identifier(agent) {
            for key in ["model", "effort", "speed"] {
                if let Some(s) = taste[key]
                    .as_str()
                    .filter(|s| s.len() <= 256 && !s.contains(char::is_control))
                {
                    prefs["kit.taste"][agent][key] = json!(s);
                }
            }
        }
    }
    prefs
}

// Native dispatches named actions. A source profile may also contain command
// objects with arguments or arbitrary terminal input, including a return key.
// Only the six editing sequences in Herdr's shipped Mac bindings may cross.
fn shortcuts(keys: &Value) -> Value {
    let mut out = json!({});
    let commands = crate::keys::commands();
    for section in [
        "layout:kit",
        "mod:kit",
        "terminal",
        "global",
        "mod:task-kit",
        "mod:skill-library",
        "mod:wiki-kit",
    ] {
        let Some(bindings) = keys[section].as_object() else {
            continue;
        };
        // An explicitly empty terminal section turns off its defaults.
        out[section] = json!({});
        for (key, value) in bindings {
            if key.trim().is_empty() || key.len() > 128 || key.contains(char::is_control) {
                continue;
            }
            let allowed = value.as_str().is_some_and(|action| match section {
                "global" => matches!(
                    action,
                    "app.zoom_in"
                        | "app.zoom_out"
                        | "app.zoom_reset"
                        | "app.settings"
                        | "app.palette"
                        | "pane.split:right"
                        | "pane.split:down"
                        | "pane.close"
                        | "pane.zoom"
                        | "pane.go:left"
                        | "pane.go:right"
                        | "pane.go:up"
                        | "pane.go:down"
                ),
                "terminal" => matches!(
                    action,
                    "terminal"
                        | "terminal.select_all"
                        | "terminal.search"
                        | "terminal.copy"
                        | "terminal.paste"
                        | "terminal.paste_image"
                        | "send:\x1bb"
                        | "send:\x1bf"
                        | "send:\x17"
                        | "send:\x01"
                        | "send:\x05"
                        | "send:\x15"
                ),
                "layout:kit" | "mod:kit" => {
                    action == "terminal"
                        || action.strip_prefix("kit.").is_some_and(|id| {
                            commands.iter().any(|c| c.id == id)
                                || matches!(
                                    id,
                                    "end-tab"
                                        | "archive"
                                        | "next"
                                        | "search"
                                        | "mode"
                                        | "write"
                                        | "sidebar"
                                        | "tab-task-kit"
                                        | "tab-skill-library"
                                        | "tab-wiki-kit"
                                        | "tab-terminal"
                                )
                        })
                }
                "mod:task-kit" => matches!(action, "task-kit.close" | "task-kit.find"),
                "mod:skill-library" => action == "skill-library.close",
                "mod:wiki-kit" => matches!(action, "wiki-kit.close" | "wiki-kit.find"),
                _ => false,
            });
            if allowed || value.is_null() {
                out[section][key] = value.clone();
            }
        }
    }
    out
}

fn project(s: &str, windows: bool) -> Option<std::borrow::Cow<'_, str>> {
    if s.contains('\0') {
        return None;
    }
    if windows {
        #[cfg(windows)]
        let path = std::borrow::Cow::Owned(client::place::wire(Path::new(s)));
        #[cfg(not(windows))]
        let path = feed::places::slash(s);
        feed::places::windows_path(&path).then_some(path)
    } else {
        s.starts_with('/').then_some(std::borrow::Cow::Borrowed(s))
    }
}

fn projects(shared: &Value, prefs: &mut Value, windows: bool) -> talk::wire::Projects {
    use talk::wire::{Projects, Turn};
    let mut list = Projects::default();
    for (key, turn) in [
        ("kit.projects", Turn::Add),
        ("kit.pins.projects", Turn::Pin),
        ("kit.projects.gone", Turn::Hide),
    ] {
        for p in shared[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|s| project(s, windows))
        {
            if turn == Turn::Pin {
                list.turn(&p, Turn::Add);
            }
            list.turn(&p, turn);
        }
    }
    let visible = |p: &str| !list.hidden.iter().any(|h| h == p);
    for key in ["kit.project", "kit.focus", "kit.one"] {
        if key == "kit.one" && shared[key] == "" {
            prefs[key] = json!("");
        } else if let Some(p) = shared[key]
            .as_str()
            .and_then(|s| project(s, windows))
            .filter(|s| visible(s))
        {
            prefs[key] = json!(p);
        }
    }
    for (p, state) in shared["kit.folds"].as_object().into_iter().flatten() {
        if state.is_boolean()
            && let Some(p) = project(p, windows).filter(|s| visible(s))
        {
            prefs["kit.folds"][p.as_ref()] = state.clone();
        }
    }
    list
}

pub fn preferences(shared: &Value) -> Kept {
    let mut kept = Kept::default();
    if let Some(id) = shared["kit.agent"].as_str().filter(|id| identifier(id)) {
        kept.agent = id.to_owned();
    }
    kept.language = shared["native.language"]
        .as_str()
        .filter(|s| matches!(*s, "en" | "ru"))
        .map(String::from);
    kept.list.shape = shape(&shared["kit.look"]);
    let path = |key: &str| {
        shared[key]
            .as_str()
            .and_then(|s| project(s, cfg!(windows)))
            .map(|s| s.into_owned())
    };
    kept.folder = path("kit.project").unwrap_or_default();
    kept.list.only = path("kit.focus");
    kept.list.one = if shared["kit.one"] == "" {
        Some(String::new())
    } else {
        path("kit.one")
    };
    for (p, state) in shared["kit.folds"].as_object().into_iter().flatten() {
        if let Some(p) = project(p, cfg!(windows))
            && let Some(open) = state.as_bool()
        {
            kept.list.fold(&p, open);
        }
    }
    if let Some(share) = shared["kit.share"].as_f64() {
        kept.list.share = share.clamp(0.15, 0.85) as f32
    }
    kept.list_hidden = shared["sidebar.collapsed"] == true;
    kept.panel.tree = shared["kit.tree"] == true;
    kept.panel.row = shared["kit.all"] == true;
    kept.panel.source = shared["kit.preview"] == false;
    if let Some(px) = shared["kit.split"].as_f64().filter(|n| *n > 0.) {
        kept.panel.split = px.clamp(48., 4096.) as f32;
    }
    if let Some(w) = shared[r#"["sidebar.width","kit"]"#].as_f64() {
        kept.sidebar = Some(w.clamp(180., 600.) as f32);
    }
    for (name, width) in shared["kit.widths"].as_object().into_iter().flatten() {
        if let Some(n) = width.as_f64() {
            let width = n.clamp(180., 1800.) as f32;
            match name.as_str() {
                "list" => kept.panel.names = width,
                "code" => kept.panel.code = width,
                _ => {
                    kept.panel.widths.insert(name.clone(), width);
                }
            }
        }
    }
    for (agent, choice) in shared["kit.taste"].as_object().into_iter().flatten() {
        if let Ok(settings) = serde_json::from_value(only(choice, &["model", "effort", "speed"])) {
            kept.choices.insert(agent.clone(), settings);
        }
    }
    kept
}

/// Create a fresh Herdr profile with an empty panel slot for the installers.
/// Never merge a live shared store into another instance.
pub fn prepare_profile(target: &Path, from: Option<&Path>) -> Result<()> {
    prepare(target, from, None)
}

/// Import a profile together with the project list into two fresh homes.
pub fn prepare_with_projects(target: &Path, from: &Path, state: &Path) -> Result<()> {
    ensure!(
        !state.try_exists()? || (source::directory(state) && fs::read_dir(state)?.next().is_none()),
        "choose an empty engine home for import"
    );
    let home = client::Home::at(state.to_owned())?;
    ensure!(
        fs::read_dir(home.path())?.next().is_none(),
        "choose an empty engine home for import"
    );
    let lock = home.open_lock()?;
    lock.try_lock().context("engine already running")?;
    ensure!(!home.journal().try_exists()?, "engine already started");
    prepare(target, Some(from), Some(&home))
}

fn prepare(target: &Path, from: Option<&Path>, home: Option<&client::Home>) -> Result<()> {
    let layout = target.join("layouts/kit.json");
    if from.is_none() && layout.exists() {
        return Ok(());
    }
    let mut panel = json!({"id":"kit","type":"row","children":[{"id":"panel-body","type":"column","children":[]}]});
    if let Some(source) = from {
        ensure!(
            source::directory(source) && source.join("shared.json").is_file(),
            "missing Herdr profile"
        );
        ensure!(
            !target.try_exists()?
                || (source::directory(target) && fs::read_dir(target)?.next().is_none()),
            "choose an empty destination for import"
        );
        let s = read(&source.join("settings.json"))?;
        let shared = read(&source.join("shared.json"))?;
        let mut keys = read(&source.join("keys.json"))?;
        crate::keys::platform_keys(&mut keys, cfg!(target_os = "macos"));
        let layouts = source.join("layouts");
        let kit = layouts.join("kit.json");
        let root = if source::directory(&layouts)
            && kit
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= 2 * 1024 * 1024)
        {
            read(&kit)?
        } else {
            Value::Null
        };
        let settings = settings(&s, &root, &mut panel);
        let mut prefs = shared_preferences(&shared);
        if let Some(home) = home {
            let list = projects(&shared, &mut prefs, cfg!(windows));
            save(&home.first_projects(), &json!(list))?;
        }
        // Read only the generated literal. No source code enters the profile.
        let locale = source.join("mods/kit/locale.js");
        if source::directory(&source.join("mods"))
            && let Ok(bytes) = source::read(&locale, 4096)
            && let Ok(text) = std::str::from_utf8(&bytes)
            && let Some(language) = text.lines().find_map(|line| match line.trim() {
                r#"export const locale = "ru";"# => Some("ru"),
                r#"export const locale = "en";"# => Some("en"),
                _ => None,
            })
        {
            prefs["native.language"] = json!(language);
        }
        fs::create_dir_all(target.join("themes"))?;
        save(&target.join("settings.json"), &settings)?;
        save(&target.join("shared.json"), &prefs)?;
        save(&target.join("keys.json"), &shortcuts(&keys))?;
        let themes = source.join("themes");
        if source::directory(&themes) {
            for file in fs::read_dir(themes)? {
                let file = file?;
                if file.file_type()?.is_file()
                    && file.path().extension().is_some_and(|ext| ext == "json")
                {
                    let theme = theme_file(&read(&file.path())?);
                    if theme != json!({}) {
                        save(&target.join("themes").join(file.file_name()), &theme)?;
                    }
                }
            }
        }
    }
    fs::create_dir_all(target.join("layouts"))?;
    save(&layout, &panel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn substituted_sources_and_output_directories_cannot_redirect_an_import() -> Result<()> {
        use std::os::unix::fs::symlink;
        let home = tempfile::tempdir()?;
        let source = home.path().join("profile");
        let target = home.path().join("trial");
        let other = home.path().join("another");
        let foreign = home.path().join("outside.json");
        fs::create_dir(&source)?;
        fs::create_dir(&other)?;
        let secret =
            br#"{"kit.agent":"unrelated","theme":"unrelated","terminal":{"f9":"terminal.search"}}"#;
        fs::write(&foreign, secret)?;
        for name in ["shared.json", "settings.json", "keys.json"] {
            let path = source.join(name);
            symlink(&foreign, &path)?;
            assert!(prepare_profile(&target, Some(&source)).is_err());
            assert!(!target.exists());
            fs::remove_file(&path)?;
            fs::hard_link(&foreign, &path)?;
            assert!(prepare_profile(&target, Some(&source)).is_err());
            assert!(!target.exists());
            fs::remove_file(&path)?;
            fs::write(&path, "{}")?;
        }
        let huge = source.join("keys.json");
        fs::File::create(&huge)?.set_len(64 * 1024 * 1024 + 1)?;
        assert!(prepare_profile(&target, Some(&source)).is_err());
        assert!(!target.exists());
        fs::write(&huge, "{}")?;
        symlink(&other, &target)?;
        assert!(prepare_profile(&target, Some(&source)).is_err());
        assert!(fs::read_dir(&other)?.next().is_none());
        assert_eq!(fs::read(&foreign)?, secret);
        Ok(())
    }

    #[test]
    fn windows_project_aliases_share_visibility_selection_and_folding() {
        let shared = json!({
            "kit.projects": [r"D:\Чай с мятой\shop", "D:/Чай с мятой/shop", r"\\server\share\site",
                             r"C:relative", "/unix", "C:/bad\0path", r"\\.\pipe\shop"],
            "kit.pins.projects": [r"D:\Чай с мятой\shop", "//server/share/site"],
            "kit.projects.gone": [r"\\server\share\site"],
            "kit.project": r"D:\Чай с мятой\shop",
            "kit.focus": "//server/share/site",
            "kit.folds": {r"D:\Чай с мятой\shop":true, "//server/share/site":false}
        });
        let mut prefs = json!({});
        let list = projects(&shared, &mut prefs, true);
        assert_eq!(list.added, ["D:/Чай с мятой/shop"]);
        assert_eq!(list.pinned, list.added);
        assert_eq!(list.hidden, ["//server/share/site"]);
        assert_eq!(
            prefs,
            json!({
                "kit.project": "D:/Чай с мятой/shop",
                "kit.folds":{"D:/Чай с мятой/shop":true}
            })
        );
    }
    #[test]
    fn project_import_is_explicit_and_respects_hidden_folders() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let from = temp.path();
        let other = from.join("plain");
        let target = from.join("trial");
        let state = from.join("engine");
        let prefix = if cfg!(windows) { "C:/w" } else { "/w" };
        let shop = format!("{prefix}/shop");
        let site = format!("{prefix}/site");
        let hidden = format!("{prefix}/hidden");
        save(
            &from.join("shared.json"),
            &json!({
                "kit.project":shop, "kit.focus":site, "kit.one":"",
                "kit.projects":[site,site,"relative",hidden,false],
                "kit.projects.gone":[hidden],
                "kit.pins.projects":[shop,hidden,site],
                "kit.folds":{(shop.clone()):false,(site.clone()):true,(hidden.clone()):true,"kids-chat":true,(format!("{prefix}/bad")):7},
                "kit.pins.threads":["chat"], "kit.draft":"draft", "kit.here":{"cwd":"private"}
            }),
        )?;
        prepare_profile(&other, Some(from))?;
        assert!(!fs::read_to_string(other.join("shared.json"))?.contains("/w/"));
        prepare_with_projects(&target, from, &state)?;
        let shared = read(&target.join("shared.json"))?;
        let kept = preferences(&shared);
        assert_eq!(kept.folder, shop);
        assert_eq!(kept.list.only.as_deref(), Some(site.as_str()));
        assert_eq!(kept.list.one.as_deref(), Some(""));
        assert_eq!(kept.list.folds.len(), 2);
        assert!(!kept.list.folds[&shop] && kept.list.folds[&site]);
        for k in ["kit.projects", "kit.pins.threads", "kit.draft", "kit.here"] {
            assert!(shared.get(k).is_none());
        }
        let file = client::Home::at(state.clone())?.first_projects();
        let list: talk::wire::Projects = serde_json::from_slice(&fs::read(&file)?)?;
        assert_eq!(list.added, [site.as_str(), shop.as_str()]);
        assert_eq!(list.pinned, [shop, site]);
        assert_eq!(list.hidden, [hidden]);
        assert!(list.used.is_empty());
        assert!(prepare_with_projects(&from.join("retry"), from, &state).is_err());
        assert!(!from.join("retry").exists());
        assert_eq!(json!(list), read(&file)?);
        Ok(())
    }

    #[test]
    fn panel_preferences_travel_without_project_state() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("second");
        save(
            &dir.path().join("shared.json"),
            &json!({
                "kit.tree":true, "kit.all":true, "kit.preview":false, "kit.split":280,
                "kit.trees":{"/w/shop":"/w/site"}, "kit.view":{"root":"/w/shop"},
                "kit.notes":["private"], "kit.file": {"path":"shop.rs"}
            }),
        )
        .unwrap();
        prepare_profile(&other, Some(dir.path())).unwrap();
        let imported = read(&other.join("shared.json")).unwrap();
        let panel = preferences(&imported).panel;
        assert!(panel.tree && panel.row && panel.source);
        assert_eq!(panel.split, 280.);
        for key in ["kit.trees", "kit.view", "kit.notes", "kit.file"] {
            assert!(imported.get(key).is_none());
        }
        let defaults =
            preferences(&json!({"kit.tree":"yes","kit.all":1,"kit.preview":0,"kit.split":-23}));
        assert_eq!(defaults.panel, crate::panel::Panel::default());
        assert_eq!(preferences(&json!({"kit.split":1e90})).panel.split, 4096.);
    }

    #[test]
    fn key_order_and_disables_cross_once_without_touching_either_map() {
        let home = tempfile::tempdir().unwrap();
        let target = home.path().join("other");
        let from = home.path().join("from");
        fs::create_dir(&from).unwrap();
        save(&from.join("shared.json"), &json!({})).unwrap();
        let original = r#"{
            "layout:kit": {"f9":"kit.new","f7":"kit.new","cmd-n":null},
            "mod:kit": {"cmd-w":"kit.close"},
            "mod:task-kit":{"ctrl-j":"task-kit.find"},
            "mod:wiki-kit":{"ctrl-k":null},
            "mod:skill-library":{"ctrl-l":"skill-library.close"},
            "mod:unknown":{"ctrl-k":"unknown.open"}
        }"#;
        fs::write(from.join("keys.json"), original).unwrap();
        prepare_profile(&target, Some(&from)).unwrap();
        let file = target.join("keys.json");
        let keys = read(&file).unwrap();
        let order: Vec<_> = keys["layout:kit"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(order, ["f9", "f7", "cmd-n"]);
        assert!(keys["layout:kit"]["cmd-n"].is_null());
        for section in ["mod:task-kit", "mod:wiki-kit", "mod:skill-library"] {
            assert_eq!(
                keys[section],
                read(&from.join("keys.json")).unwrap()[section]
            );
        }
        assert!(keys.get("mod:unknown").is_none());
        let before = fs::read(&file).unwrap();
        prepare_profile(&target, None).unwrap();
        assert_eq!(fs::read(&file).unwrap(), before);
        assert_eq!(
            fs::read_to_string(from.join("keys.json")).unwrap(),
            original
        );
    }

    #[test]
    fn both_shipped_terminal_keymaps_survive_the_input_filter() {
        for defaults in [
            include_str!("../../../defaults/keys.macos.json"),
            include_str!("../../../defaults/keys.json"),
        ] {
            let original: Value = serde_json::from_str(defaults).unwrap();
            assert_eq!(shortcuts(&original)["terminal"], original["terminal"]);
        }
        assert_eq!(shortcuts(&json!({"terminal":{}})), json!({"terminal":{}}));
    }

    #[test]
    fn profile_import_keeps_installed_panel_keys_and_editing_without_private_payloads() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path();
        let target = source.join("other");
        let keys = json!({
            "layout:kit": {"f7":"kit.file","f8":"kit.tab-wiki-kit","f9":"kit.tab-other","f2":"kit.unknown"},
            "mod:kit": {"ctrl-k":"kit.search","ctrl-j":"kit.archive","ctrl-n":null},
            "mod:task-kit":{"ctrl-j":"task-kit.find","ctrl-x":"task-kit.run:secret","ctrl-f":"wiki-kit.find"},
            "mod:wiki-kit":{"ctrl-k":"wiki-kit.find","ctrl-l":"wiki-kit.close"},
            "mod:skill-library":{"ctrl-m":"skill-library.close","ctrl-a":"skill-library.run"},
            "terminal":{"ctrl-left":"send:\x1bb","alt-backspace":"send:\x17","ctrl-v":"terminal.paste_image",
                "ctrl-x":"send:secret\r","ctrl-y":"terminal.open","ctrl-z":{"command":"terminal.open","args":{"argv":["secret"]}}},
            "global":{"ctrl-t":"pane.split:right","ctrl-+":"app.zoom_in","ctrl-k":null,"ctrl-m":"app.private",
                "ctrl-p":{"command":"app.palette","args":{"token":"secret"}}}
        });
        let shared = json!({
            "kit.look":{"v":2,"list":"split","icon":"project","group":"time","calm":"line","token":"secret"},
            "kit.font":{"ui":"Inter","code":"Fira Code","extra":"secret"},
            "kit.taste":{"codex":{"model":"shop/test","effort":"high","speed":"fast","access":"full","usual":"full"},"../secret":{"model":"hidden"}},
            "kit.share":{"token":"secret"},"sidebar.collapsed":"secret",
            "kit.widths":{"list":220,"task-kit":460,"now":"secret","token":{}}
        });
        save(&source.join("keys.json"), &keys).unwrap();
        save(&source.join("shared.json"), &shared).unwrap();
        prepare_profile(&target, Some(source)).unwrap();
        assert_eq!(
            read(&target.join("keys.json")).unwrap(),
            json!({
                "layout:kit":{"f7":"kit.file","f8":"kit.tab-wiki-kit"},
                "mod:kit":{"ctrl-k":"kit.search","ctrl-j":"kit.archive","ctrl-n":null},
                "mod:task-kit":{"ctrl-j":"task-kit.find"},
                "mod:wiki-kit":{"ctrl-k":"wiki-kit.find","ctrl-l":"wiki-kit.close"},
                "mod:skill-library":{"ctrl-m":"skill-library.close"},
                "terminal":{"ctrl-left":"send:\x1bb","alt-backspace":"send:\x17","ctrl-v":"terminal.paste_image"},
                "global":{"ctrl-t":"pane.split:right","ctrl-+":"app.zoom_in","ctrl-k":null}
            })
        );
        let imported = read(&target.join("shared.json")).unwrap();
        assert!(!imported.to_string().contains("secret"));
        assert_eq!(
            imported["kit.font"],
            json!({"ui":"Inter","code":"Fira Code"})
        );
        assert_eq!(imported["kit.widths"], json!({"list":220,"task-kit":460}));
        assert_eq!(
            imported["kit.taste"],
            json!({"codex":{"model":"shop/test","effort":"high","speed":"fast"}})
        );
        let look = preferences(&imported).list.shape;
        assert_eq!(look.sign, crate::shape::Sign::Folder);
        assert_eq!(look.group, crate::shape::Group::Time);
        assert!(look.calm_line);
        let legacy = json!({"kit.look":{"group":"status","calm":"line"}});
        let look = preferences(&shared_preferences(&legacy)).list.shape;
        assert_eq!(look.group, crate::shape::Group::None);
        assert!(!look.calm_line);
        assert_eq!(read(&source.join("keys.json")).unwrap(), keys);
        assert_eq!(read(&source.join("shared.json")).unwrap(), shared);
    }

    #[test]
    fn kit_style_keeps_terminal_privacy_and_drops_layout_content_and_unknown_fields() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path();
        let target = source.join("other");
        fs::create_dir(source.join("layouts")).unwrap();
        fs::create_dir(source.join("themes")).unwrap();
        save(&source.join("shared.json"), &json!({})).unwrap();
        save(&source.join("settings.json"), &json!({
            "theme":"paper","colors":{"accent":"#123456","cursor":"#000000"},
            "zoom":-1,"font_size":14,"terminal_rtl":true,
            "copy_on_select":false,"pane_scrollbars":false,"font_ligatures":true,
            "option_as_alt":"right","sounds":{"enabled":false,"done":"shop.mp3","blocked":{},"token":"hidden"},
            "clipboard_write":false,"core":"tool","wsl":"shop","telemetry":true,"notifications":"system",
        })).unwrap();
        let original = json!({
            "id":"old","type":"stack","children":[{"terminal":"do not launch"}],
            "link_handlers":["shop"],"on_launch":"tool","options":{"token":"hidden"},
            "theme":{"light":"paper","dark":"night","token":"hidden"},
            "colors":{"accent":"#987654","selection":"#12345678","cursor":"oops","token":"#887766","ansi15":"#abcdef","ansi16":"#abcdef"},
            "font":"Shop Mono","font_size":{"token":"hidden"},"ui_font":"../secret",
            "terminal_padding":[6,18],"terminal_opacity":0.8,"terminal_cell_width":1.2,
            "copy_on_select":true,"clipboard_write":true,"appearance":"dark"
        });
        save(&source.join("layouts/kit.json"), &original).unwrap();
        save(&source.join("themes/night.json"),&json!({
            "background":"#181818","token":"hidden","ansi":[1],"colors":{"ring":"#223344","token":{}}
        })).unwrap();
        prepare_profile(&target, Some(source)).unwrap();
        assert_eq!(
            read(&target.join("settings.json")).unwrap(),
            json!({
                "theme":{"light":"paper","dark":"night"},
                "colors":{"accent":"#987654","cursor":"#000000","selection":"#12345678","ansi15":"#abcdef"},
                "font":"Shop Mono","font_size":14,"terminal_cell_width":1.2,"terminal_rtl":true,
                "clipboard_write":false,"copy_on_select":false,"pane_scrollbars":false,
                "option_as_alt":"right","font_ligatures":true,"sounds":{"enabled":false,"done":"shop.mp3"},
            })
        );
        assert_eq!(
            read(&target.join("layouts/kit.json")).unwrap(),
            json!({
                "id":"kit","type":"row","children":[{"id":"panel-body","type":"column","children":[]}],
                "terminal_padding":[6,18],"terminal_opacity":0.8
            })
        );
        assert_eq!(
            read(&target.join("themes/night.json")).unwrap(),
            json!({
                "background":"#181818","colors":{"ring":"#223344"}
            })
        );
        assert_eq!(read(&source.join("layouts/kit.json")).unwrap(), original);
    }

    #[test]
    fn malformed_fields_and_clipboard_grants_do_not_reach_the_new_profile() {
        let mut layout = json!({});
        let data = json!({
            "clipboard_write":true,"appearance":"wat","option_as_alt":1,
            "terminal_rtl":null,"copy_on_select":"yes","pane_scrollbars":0,
            "sounds":{"done":"https://shop.invalid/sound.mp3","blocked":"\\\\server\\share\\sound.mp3"},
            "font_weight":2.5,"theme":"paper","terminal_scroll_speed":{}
        });
        for theme in [
            json!("../../outside"),
            json!(r"C:\outside"),
            json!({"light":"paper","dark":"/outside"}),
            json!(false),
        ] {
            let root = json!({
                "theme":theme,"terminal_padding":[6,-1],"terminal_opacity":"half",
                "terminal_line_height":{},"colors":{"ansi0":["#000000"]}
            });
            assert_eq!(
                settings(&data, &root, &mut layout),
                json!({"theme":"paper"})
            );
            assert_eq!(layout, json!({}));
        }
    }

    #[test]
    fn only_preferences_cross_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let target = dir.path().join("other");
        fs::create_dir_all(source.join("themes")).unwrap();
        fs::create_dir_all(source.join("mods/kit")).unwrap();
        fs::write(
            source.join("mods/kit/locale.js"),
            "// generated\nexport const locale = \"ru\";\n",
        )
        .unwrap();
        let shared = json!({"kit.agent":"codex","kit.look":{"list":"split","row":"line","icon":"letters","group":"status","lower":"all","unfold":"many","v":2},"kit.taste":{"agent":{"model":"a","access":"full","effort":"high"}},"kit.here":{"cwd":"private"},"kit.draft":"draft","kit.widths":{"notes":504},"[\"sidebar.width\",\"kit\"]":373});
        save(&source.join("shared.json"), &shared).unwrap();
        save(
            &source.join("settings.json"),
            &json!({"zoom":1.5,"theme":"night","token":"secret"}),
        )
        .unwrap();
        save(
            &source.join("themes/night.json"),
            &json!({"background":"#181818"}),
        )
        .unwrap();
        prepare_profile(&target, Some(&source)).unwrap();
        let v = read(&target.join("shared.json")).unwrap();
        let kept = preferences(&v);
        assert!(v.get("kit.here").is_none() && v.get("kit.draft").is_none());
        assert_eq!(kept.agent, "codex");
        assert_eq!(kept.language.as_deref(), Some("ru"));
        assert!(!target.join("mods").exists());
        assert_eq!(kept.sidebar, Some(373.));
        assert_eq!(kept.panel.widths["notes"], 504.);
        assert_eq!(kept.choices["agent"].model.as_deref(), Some("a"));
        assert_eq!(kept.choices["agent"].access, None);
        assert!(kept.list.shape.all_threads);
        assert_eq!(kept.list.shape.list, crate::shape::List::Split);
        assert_eq!(
            read(&target.join("settings.json")).unwrap(),
            json!({"zoom":1.5,"theme":"night"})
        );
        assert!(target.join("themes/night.json").is_file());
        assert!(prepare_profile(&target, Some(&source)).is_err());
        assert_eq!(read(&source.join("shared.json")).unwrap(), shared);
        prepare_profile(&target, None).unwrap();
    }
}
