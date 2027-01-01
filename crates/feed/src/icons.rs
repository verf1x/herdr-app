//! The icons of the window, built into it. Lucide 1.96.0 (`icons/LICENSE`),
//! the marks of the agents from Herdr's `defaults/icons` (LobeHub, MIT),
//! thread status marks and the spinner from herdr-kit (MIT, see the SVG headers).

use gpui::{
    AssetSource, Hsla, IntoElement, Result, SharedString, Styled, Svg, TimedTransformation,
    Transformation, px, svg,
};
use std::borrow::Cow;
use std::time::Duration;

macro_rules! icons {
    ($($name:literal,)*) => {
        const ICONS: &[(&str, &[u8])] = &[
            ("codex-color.svg", include_bytes!("../../../defaults/icons/codex.svg")),
            ("dsh.svg", include_bytes!("../../../defaults/icons/dsh-tui.svg")),
            ("settings.svg", include_bytes!("../../../defaults/mods/workspace-chrome/settings.svg")),
            ("copilot.svg", include_bytes!("../../../defaults/icons/copilot.svg")),
            ("cursor.svg", include_bytes!("../../../defaults/icons/cursor.svg")),
            ("gemini.svg", include_bytes!("../../../defaults/icons/gemini.svg")),
            ("goose.svg", include_bytes!("../../../defaults/icons/goose.svg")),
            ("grok.svg", include_bytes!("../../../defaults/icons/grok.svg")),
            ("kimi.svg", include_bytes!("../../../defaults/icons/kimi.svg")),
            ("omp.svg", include_bytes!("../../../defaults/icons/omp.svg")),
            ("opencode.svg", include_bytes!("../../../defaults/icons/opencode.svg")),
            $((concat!($name, ".svg"), include_bytes!(concat!("../icons/", $name, ".svg")))),*
        ];
    };
}

icons![
    "arrow-down",
    "arrow-left",
    "arrow-right",
    "arrow-up",
    "bolt",
    "bot",
    "brain",
    "check",
    "chevron-down",
    "chevron-left",
    "chevron-right",
    "circle-help",
    "circle-stop",
    "claude",
    "clock",
    "code",
    "codex",
    "copy",
    "corner-down-right",
    "cpu",
    "download",
    "external-link",
    "file-text",
    "files",
    "fit",
    "folder",
    "folder-open",
    "folder-plus",
    "gauge",
    "git-branch",
    "git-compare",
    "globe",
    "image",
    "layers",
    "list",
    "list-todo",
    "list-tree",
    "map",
    "message-square",
    "message-square-plus",
    "minus",
    "phone",
    "more",
    "panel-left",
    "panel-right",
    "pencil",
    "is-blocked",
    "is-done",
    "is-failed",
    "is-waiting",
    "pin",
    "pin-off",
    "play",
    "plus",
    "save",
    "reload",
    "search",
    "shield",
    "sliders-horizontal",
    "sparkles",
    "spinner",
    "square",
    "square-pen",
    "table-2",
    "terminal",
    "trash-2",
    "triangle-alert",
    "undo-2",
    "worktree",
    "wrench",
    "x",
];

/// Gives GPUI the icons; the app is started with it.
pub struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let icon = ICONS.iter().find(|i| i.0 == path);
        Ok(icon.map(|i| Cow::Borrowed(i.1)))
    }

    fn list(&self, _: &str) -> Result<Vec<SharedString>> {
        Ok(ICONS.iter().map(|i| i.0.into()).collect())
    }
}

const LETTERS: [&str; 5] = ["qwen", "kilo", "droid", "auggie", "cline"];

pub fn agent_mark(id: &str) -> &'static str {
    if let Some(name) = LETTERS.into_iter().find(|name| *name == id) {
        return name;
    }
    ICONS
        .iter()
        .find_map(|(name, _)| name.strip_suffix(".svg").filter(|s| *s == id))
        .unwrap_or("cpu")
}

/// Agent marks in a conversation or mixed in with other menu glyphs.
/// Use the shipped colour artwork. A tinted SVG would flatten the gradient.
pub fn glyph(name: &str, size: f32, color: Hsla, look: crate::look::Look) -> gpui::AnyElement {
    use gpui::{FontWeight, ParentElement, div, img};
    if LETTERS.contains(&name) {
        return div()
            .size(px(size))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px((size / 3.5).round()))
            .bg(look.muted)
            .text_color(look.back)
            .text_size(px((size * 0.68).round()))
            .line_height(px(size))
            .font_weight(FontWeight::SEMIBOLD)
            .child(name[..1].to_ascii_uppercase())
            .into_any_element();
    }
    match name {
        "codex" => img("codex-color.svg")
            .size(px(size))
            .flex_none()
            .into_any_element(),
        "claude" => img("claude.svg")
            .size(px(size))
            .flex_none()
            .into_any_element(),
        _ => icon(name, size, color).into_any_element(),
    }
}

pub fn icon(name: &str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(SharedString::from(format!("{name}.svg")))
        .size(px(size))
        .flex_none()
        .text_color(color)
}

/// Turns in the scene that is already there: the window is not drawn anew for it.
pub fn spinner(size: f32, color: Hsla) -> impl IntoElement {
    let turn =
        TimedTransformation::rotation(Duration::from_millis(1300), Transformation::default())
            // Enough for the eye; at the full rate of the screen it costs more than the words.
            .with_max_fps(20.);
    icon("spinner", size, color).with_timed_transformation(turn)
}

#[test]
fn the_sixteen_agents_have_colour_artwork_masks_or_initials() {
    for name in [
        "claude", "codex", "opencode", "kimi", "dsh", "qwen", "gemini", "copilot", "cursor",
        "grok", "goose", "kilo", "omp", "droid", "auggie", "cline",
    ] {
        assert_eq!(agent_mark(name), name);
        for look in [crate::look::Look::light(), crate::look::Look::dark()] {
            let _ = glyph(name, 14., look.muted, look);
        }
        if matches!(name, "qwen" | "kilo" | "auggie" | "droid" | "cline") {
            assert!(LETTERS.contains(&name));
        } else {
            let key = if name == "codex" { "codex-color" } else { name };
            let svg = Icons.load(&format!("{key}.svg")).unwrap().unwrap();
            let svg = std::str::from_utf8(&svg).unwrap();
            assert!(svg.contains("<svg"));
            if name == "codex" {
                assert!(svg.contains("linearGradient"));
            }
            if name == "claude" {
                assert!(svg.contains("#D97757"));
            }
        }
    }
    assert_eq!(agent_mark("unknown"), "cpu");
}

#[test]
fn the_status_shapes_and_the_fading_tail_are_packed_with_the_app() {
    for name in [
        "is-blocked",
        "is-done",
        "is-failed",
        "is-waiting",
        "spinner",
    ] {
        let bytes = Icons.load(&format!("{name}.svg")).unwrap().unwrap();
        let svg = std::str::from_utf8(&bytes).unwrap();
        match name {
            "spinner" => assert!(svg.matches("stroke-opacity=").count() > 10),
            "is-waiting" => assert_eq!(svg.matches("<circle").count(), 2),
            _ => assert!(svg.contains("<path") && !svg.contains("<circle")),
        }
    }
}
