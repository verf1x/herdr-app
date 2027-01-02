//! A pair of Herdr themes, chosen independently for light and dark windows.
use super::*;
use feed::lang::book as tr;
use gpui::{IntoElement, Render, div, px};
use settings::Appearance;

pub(super) mod live;

pub(super) use settings::install_themes;

pub(super) fn resolve(layout: &Value, appearance: WindowAppearance) -> Look {
    let dark = matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    );
    let style: layout::Look = std::fs::read(mods::app_dir().join("layouts/kit.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .or_else(|| serde_json::from_value(layout.clone()).ok())
        .unwrap_or_default();
    let person = settings::load_person().unwrap_or_default();
    // The entire window is scaled once by GPUI, including the terminal and mods.
    let mut resolved = settings::Settings::compose(&person, &style, dark);
    resolved.zoom = 1.0;
    settings::set(resolved);
    let dark = !settings::theme_is_light(&settings::get().theme);
    super::fonts::apply();
    colours(dark)
}

fn colours(dark: bool) -> Look {
    let c = settings::color;
    // Win98 uses black for both terminal background and panel text.
    let win98 = settings::get().theme == "win98";
    let stillglass = settings::get().theme == "stillglass";
    let (back, side) = if win98 {
        ("input", "surface")
    } else if dark && !stillglass {
        ("chrome", "background")
    } else {
        ("background", "chrome")
    };
    Look {
        dark,
        stillglass,
        back: c(back),
        side: c(side),
        raised: c("raised"),
        over: c("popover"),
        hover: c("hover"),
        selected: c(if win98 { "raised" } else { "selected" }),
        border: c("border"),
        focus: c(if stillglass { "accent" } else { "ring" }),
        text: c("foreground"),
        muted: c("muted"),
        dim: c("dim"),
        works: c("accent"),
        background_job: c("ansi3"),
        asks: c("working"),
        bad: c("blocked"),
        good: c("ansi2"),
    }
}

#[test]
fn kit_import_matches_the_original_terminal_in_both_themes_and_allows_the_next_choice() {
    use settings::{Person, Settings};
    use std::{fs, path::PathBuf};

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let path = crate::test_tmp().join(format!("shop style {}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let source = Scratch(path);
    let target = source.0.join("native");
    fs::create_dir(source.0.join("layouts")).unwrap();
    fs::write(source.0.join("shared.json"), b"{}").unwrap();
    let personal = json!({
        "appearance":"system","theme":"graphite","colors":{"accent":"#121212","cursor":"#abcdef"},
        "font":"Shop Mono","font_size":15,"font_weight_bold":650,"zoom":1.4,
        "terminal_line_height":1.2,"terminal_scroll_speed":1.5,"minimum_contrast":4.5,
        "terminal_rtl":true,"font_ligatures":true,"copy_on_select":false,"clipboard_write":false,
        "option_as_alt":"left","pane_scrollbars":false,"sounds":{"enabled":false}
    });
    let root = json!({
        "theme":{"light":"paper","dark":"graphite"},"colors":{"accent":"#345678"},
        "font_size":18,"font_weight":600,"ui_font":"Shop Sans","terminal_cell_width":1.1,
        "terminal_scroll_speed":2.5,"terminal_padding":[6,18],"terminal_opacity":0.95
    });
    fs::write(source.0.join("settings.json"), personal.to_string()).unwrap();
    fs::write(source.0.join("layouts/kit.json"), root.to_string()).unwrap();
    desk::prepare_profile(&target, Some(&source.0)).unwrap();
    let before: Person = serde_json::from_value(personal).unwrap();
    let old: layout::Look = serde_json::from_value(root).unwrap();
    let mut after: Person =
        serde_json::from_slice(&fs::read(target.join("settings.json")).unwrap()).unwrap();
    let panel: layout::Look =
        serde_json::from_slice(&fs::read(target.join("layouts/kit.json")).unwrap()).unwrap();
    for dark in [false, true] {
        let current = Settings::compose(&after, &panel, dark);
        assert_eq!(current, Settings::compose(&before, &old, dark));
        assert!(!current.clipboard_write);
    }
    after.theme = Some(layout::ThemeChoice::One("paper".into()));
    assert_eq!(Settings::compose(&after, &panel, true).theme, "paper");
}

#[test]
fn incomplete_palette_edits_never_replace_the_last_colours_or_change_other_settings() {
    use settings::NativeTheme;
    let old = (*settings::get()).clone();
    let style = layout::Look::default();
    let saved = r##"{"theme":"paper","colors":{"accent":"#5dcaa2"},"zoom":1.5,"font_size":44}"##;
    let selected = NativeTheme::read(saved, &style, false).unwrap();
    assert_eq!(selected.install(), Some(false));
    let theme = settings::theme();
    assert_eq!(theme["accent"], "#5dcaa2");
    assert_eq!(settings::get().font_size, old.font_size);
    assert_eq!(settings::get().zoom, old.zoom);
    assert_eq!(
        NativeTheme::read(saved, &style, false).unwrap().install(),
        None
    );
    for bad in ["{", r##"{"colors":{"accent":"#0"}}"##, r#"{"zoom":-1}"#] {
        assert!(NativeTheme::read(bad, &style, false).is_none());
    }
    assert_eq!(settings::theme(), theme);
    settings::set(old);
}

#[test]
fn shipped_native_themes_survive_restart_and_keep_profile_keys() {
    const TEST: &str =
        "native::appearance::shipped_native_themes_survive_restart_and_keep_profile_keys";
    if std::env::var("HERDR_THEME_TEST").as_deref() != Ok(TEST) {
        let root = crate::test_tmp().join(format!("native-theme-picker-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST])
            .env("HERDR_APP_HOME", &root)
            .env("HERDR_THEME_TEST", TEST)
            .status();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(status.unwrap().success());
        return;
    }
    let root = mods::app_dir();
    std::fs::write(root.join("keys.json"), b"custom keys").unwrap();
    let path = root.join("settings.json");
    std::fs::write(&path, r#"{"zoom":1.5,"future_setting":42}"#).unwrap();
    install_themes();
    let list = settings::themes();
    for (name, light) in [
        ("paper", true),
        ("win98", true),
        ("atom-one-dark", false),
        ("stillglass", false),
    ] {
        assert!(list.iter().any(|(choice, _)| choice == name));
        assert_eq!(settings::theme_is_light(name), light);
        let mode = if light {
            Appearance::Light
        } else {
            Appearance::Dark
        };
        let choice = layout::ThemeChoice::One(name.into());
        settings::remember_native_theme(mode, &choice).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        let raw: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(raw["future_setting"], 42);
        assert_eq!(raw["zoom"], 1.5);
        assert_eq!(
            std::fs::read(root.join("keys.json")).unwrap(),
            b"custom keys"
        );
        let theme = settings::NativeTheme::read(&saved, &Default::default(), light).unwrap();
        theme.install();
        assert_eq!(settings::get().theme, name);
        let look = colours(!light);
        if name == "paper" {
            assert_eq!(look.back, Look::light().back);
            assert_eq!(look.side, settings::color("chrome"));
        } else if name == "stillglass" {
            assert_eq!(look.back, settings::color("background"));
            assert_eq!(look.side, settings::color("chrome"));
        } else if !light {
            assert_eq!(look.back, settings::color("chrome"));
            assert_eq!(look.side, settings::color("background"));
        } else {
            assert_ne!(look.side, look.text);
            assert_ne!(look.selected, look.text);
        }
    }
}

struct Choice {
    name: String,
    dark: bool,
    swatches: Vec<gpui::Hsla>,
}
struct Themes {
    layout: Value,
    controls: over::Controls,
    mode: Appearance,
    light: String,
    dark: String,
    choices: Vec<Choice>,
    error: Option<String>,
}

pub(super) fn open(model: &Entity<desk::Model>, layout: Value, window: &mut Window, cx: &mut App) {
    let person = match settings::load_person() {
        Ok(p) => p,
        Err(e) => return model.update(cx, |m, cx| m.failure(e, cx)),
    };
    let current = settings::get();
    let mut light = current.theme_light.clone();
    let mut dark = current.theme_dark.clone();
    if settings::theme_is_light(&dark) {
        dark = settings::DEFAULT_DARK.into();
    }
    if !settings::theme_is_light(&light) {
        light = settings::DEFAULT_LIGHT.into();
    }
    let choices = settings::themes()
        .into_iter()
        .map(|(name, colors)| {
            let swatches = ["background", "foreground", "accent", "working", "blocked"]
                .iter()
                .filter_map(|key| colors.get(*key).and_then(|v| settings::parse_hex(v)))
                .collect();
            Choice {
                dark: !settings::theme_is_light(&name),
                name,
                swatches,
            }
        })
        .collect();
    over::open(
        model,
        "themes",
        over::Place::Center,
        window,
        cx,
        move |_, _| Themes {
            layout,
            controls: Default::default(),
            mode: person.appearance,
            light,
            dark,
            choices,
            error: None,
        },
    );
}
impl Themes {
    fn choose(
        &mut self,
        mode: Appearance,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (mut light, mut dark) = (self.light.clone(), self.dark.clone());
        if let Some(choice) = index.and_then(|i| self.choices.get(i)) {
            if choice.dark {
                dark = choice.name.clone();
            } else {
                light = choice.name.clone();
            }
        }
        let theme = layout::ThemeChoice::Pair {
            light: light.clone(),
            dark: dark.clone(),
        };
        if let Err(e) = settings::remember_native_theme(mode, &theme) {
            self.error = Some(e.to_string());
            cx.notify();
            return;
        }
        self.mode = mode;
        self.light = light;
        self.dark = dark;
        self.error = None;
        resolve(&self.layout, window.appearance()).install(cx);
        cx.refresh_windows();
        cx.notify();
    }
}

impl Render for Themes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let mode = [
            ("system", tr::SYSTEM.get(), Appearance::System),
            ("light", tr::LIGHT_THEME.get(), Appearance::Light),
            ("dark", tr::DARK_THEME.get(), Appearance::Dark),
        ];
        let room = window.viewport_size();
        let mut body = div()
            .id("theme-options")
            .flex()
            .flex_col()
            .p(px(14.))
            .gap(px(5.))
            .w(px((f32::from(room.width) - 32.).clamp(120., 380.)))
            .max_h(px((f32::from(room.height) - 48.).max(100.)))
            .overflow_y_scroll()
            .track_scroll(&self.controls.scroll)
            .text_size(px(13.))
            .text_color(look.text)
            .child(div().pb(px(6.)).child(tr::WINDOW_THEME.get()))
            .child(div().flex().flex_none().gap(px(4.)).children(mode.map(
                |(key, label, value)| {
                    self.controls
                        .item(key, look, cx)
                        .debug_selector(move || format!("appearance-{key}"))
                        .role(gpui::Role::RadioButton)
                        .aria_label(label)
                        .aria_toggled((self.mode == value).into())
                        .flex()
                        .flex_1()
                        .justify_center()
                        .rounded(px(7.))
                        .py(px(6.))
                        .when(self.mode == value, |d| d.bg(look.selected))
                        .cursor_pointer()
                        .hover(|s| s.bg(look.hover))
                        .child(label)
                        .on_click(
                            cx.listener(move |this, _, w, cx| this.choose(value, None, w, cx)),
                        )
                },
            )))
            .children(
                self.error
                    .as_ref()
                    .map(|e| div().text_color(look.bad).child(e.clone())),
            );
        for dark in [false, true] {
            let title = if dark {
                tr::DARK_THEMES.get()
            } else {
                tr::LIGHT_THEMES.get()
            };
            body = body.child(
                div()
                    .flex_none()
                    .pt(px(8.))
                    .text_color(look.muted)
                    .child(title),
            );
            for (index, choice) in self
                .choices
                .iter()
                .enumerate()
                .filter(|(_, c)| c.dark == dark)
            {
                let selected = if dark { &self.dark } else { &self.light };
                let on = &choice.name == selected;
                let id = format!("theme-{}", choice.name);
                body = body.child(
                    self.controls
                        .item(("theme", index), look, cx)
                        .debug_selector(move || id)
                        .role(gpui::Role::RadioButton)
                        .aria_label(choice.name.clone())
                        .aria_description(title)
                        .aria_toggled(on.into())
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(px(32.))
                        .gap(px(5.))
                        .px(px(6.))
                        .rounded(px(6.))
                        .hover(|s| s.bg(look.hover))
                        .cursor_pointer()
                        .child(div().flex_1().truncate().child(choice.name.clone()))
                        .children(choice.swatches.iter().map(|c| {
                            div()
                                .size(px(14.))
                                .rounded_full()
                                .border_1()
                                .border_color(look.border)
                                .bg(*c)
                        }))
                        .child(
                            div()
                                .w(px(17.))
                                .when(on, |d| d.child(feed::icons::icon("check", 13., look.works))),
                        )
                        .on_click(cx.listener(move |this, _, w, cx| {
                            let mode = if dark {
                                Appearance::Dark
                            } else {
                                Appearance::Light
                            };
                            this.choose(mode, Some(index), w, cx)
                        })),
                );
            }
        }
        body
    }
}
