//! Font families and OFL files from herdr-kit 2566b4ce7b71f0618f932f6798fbb02423a8b470.
//! The terminal keeps its own face. Only code follows it, until a choice is made.
use super::*;
use feed::lang::book as tr;
use gpui::{FontWeight, div, px};

const UI: &[&str] = &["Geist", ".SystemUIFont", "Inter", "IBM Plex Sans"];
const CODE: &[&str] = &[
    "JetBrains Mono",
    "Geist Mono",
    "IBM Plex Mono",
    "Menlo",
    "SF Mono",
    "Fira Code",
    "FiraCode Nerd Font",
];

thread_local! {
    static EXTRA: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

macro_rules! faces {
    ($($file:literal),+ $(,)?) => {
        &[$(($file, include_bytes!(concat!("../../assets/native-fonts/", $file, ".ttf")).as_slice())),+]
    };
}
const FACES: &[(&str, &[u8])] = faces!(
    "Geist-Regular",
    "Geist-Medium",
    "Geist-SemiBold",
    "Geist-Bold",
    "Geist-Italic",
    "GeistMono-Regular",
    "GeistMono-Italic",
    "GeistMono-Bold",
    "Inter-Regular",
    "Inter-Medium",
    "Inter-SemiBold",
    "Inter-Bold",
    "Inter-Italic",
    "IBMPlexSans-Regular",
    "IBMPlexSans-Medium",
    "IBMPlexSans-SemiBold",
    "IBMPlexSans-Bold",
    "IBMPlexSans-Italic",
    "IBMPlexMono-Regular",
    "IBMPlexMono-Italic",
    "IBMPlexMono-Bold",
);

pub(super) fn load(cx: &mut App) {
    // Replace the single regular Geist and the variable Geist Mono with the
    // distributed static weights, without registering competing faces.
    let mut files: Vec<_> = settings::BUNDLED_FONTS
        .iter()
        .filter(|f| {
            ![
                include_bytes!("../../assets/fonts/Geist.ttf").as_slice(),
                include_bytes!("../../assets/fonts/GeistMono-Variable.ttf").as_slice(),
                include_bytes!("../../assets/fonts/GeistMono-Italic-Variable.ttf").as_slice(),
            ]
            .contains(f)
        })
        .map(|f| Cow::Borrowed(*f))
        .collect();
    files.extend(FACES.iter().map(|(_, data)| Cow::Borrowed(*data)));
    if let Err(e) = cx.text_system().add_fonts(files) {
        eprintln!("fonts: {e}");
    }
    settings::load_home_fonts(cx);
    let known = cx.text_system().all_font_names();
    EXTRA.with_borrow_mut(|extra| *extra = known.clone());
    settings::note_fonts(known);
    mods::note_fonts(cx);
}
fn available(face: &str) -> bool {
    CODE[..3].contains(&face)
        || EXTRA.with_borrow(|names| names.iter().any(|name| name.eq_ignore_ascii_case(face)))
}
fn choices() -> (&'static str, Option<&'static str>) {
    let v = mods::shared("kit.font").unwrap_or(Value::Null);
    let ui = UI
        .iter()
        .copied()
        .find(|f| v["ui"].as_str() == Some(*f))
        .unwrap_or("Geist");
    let code = CODE
        .iter()
        .copied()
        .find(|f| v["code"].as_str() == Some(*f) && available(f));
    (ui, code)
}
pub(super) fn apply() {
    let (ui, code) = choices();
    feed::look::use_fonts(
        ui.into(),
        code.map_or_else(settings::terminal_font, String::from),
        settings::get().font_size,
    );
}

pub(super) struct Fonts {
    dialog: Option<Entity<desk::Model>>,
    controls: over::Controls,
}

pub(super) fn options(cx: &mut App) -> gpui::AnyView {
    cx.new(|_| Fonts {
        dialog: None,
        controls: Default::default(),
    })
    .into()
}
pub(super) fn open(model: &Entity<desk::Model>, window: &mut Window, cx: &mut App) {
    over::open(model, "fonts", over::Place::Center, window, cx, |_, _| {
        Fonts {
            dialog: Some(model.clone()),
            controls: Default::default(),
        }
    });
}
impl Render for Fonts {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let room = w.viewport_size();
        let (ui, code) = choices();
        let mut menu = div()
            .id("font-list")
            .flex()
            .flex_col()
            .flex_none()
            .overflow_y_scroll()
            .track_scroll(&self.controls.scroll)
            .when(self.dialog.is_none(), |d| {
                d.max_h(px((f32::from(room.height) - 168.).max(1.)))
            })
            .when_some(self.dialog.clone(), |d, model| {
                d.p(px(12.))
                    .w(px((f32::from(room.width) - 30.).clamp(1., 380.)))
                    .max_h(px((f32::from(room.height) - 50.).max(1.)))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(16.))
                                    .child(tr::FONTS.get()),
                            )
                            .child(
                                self.controls
                                    .item("close-fonts", look, cx)
                                    .debug_selector(|| "close-fonts".into())
                                    .role(gpui::Role::Button)
                                    .aria_label(tr::DONE.get())
                                    .cursor_pointer()
                                    .p(px(5.))
                                    .text_color(look.works)
                                    .child(tr::DONE.get())
                                    .on_click(move |_, w, cx| over::close(&model, w, cx)),
                            ),
                    )
            });
        for (is_ui, title, faces) in [
            (true, tr::INTERFACE_AND_ANSWERS.get(), UI),
            (false, tr::CODE.get(), CODE),
        ] {
            menu = menu.child(
                div()
                    .flex_none()
                    .pt(px(10.))
                    .pb(px(5.))
                    .text_size(px(12.))
                    .text_color(look.dim)
                    .child(title),
            );
            let default = (!is_ui).then_some(None);
            for (i, face) in default
                .into_iter()
                .chain(faces.iter().copied().map(Some))
                .enumerate()
            {
                if !is_ui && face.is_some_and(|f| !available(f)) {
                    continue;
                }
                let name = match face {
                    None => format!(
                        "{} · {}",
                        tr::SAME_AS_TERMINAL.get(),
                        settings::terminal_font()
                    ),
                    Some(".SystemUIFont") => tr::SYSTEM_FONT.get().into(),
                    Some(f) => f.into(),
                };
                let selected = face == if is_ui { Some(ui) } else { code };
                let key = if is_ui { "ui" } else { "code" };
                let id = format!("font-{key}-{i}");
                menu = menu.child(
                    self.controls
                        .item(SharedString::from(id.clone()), look, cx)
                        .debug_selector(move || id.into())
                        .role(gpui::Role::RadioButton)
                        .aria_label(name.clone())
                        .aria_description(title)
                        .aria_toggled(selected.into())
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(px(32.))
                        .px(px(9.))
                        .cursor_pointer()
                        .rounded(px(6.))
                        .when(selected, |d| d.bg(look.selected))
                        .hover(|s| s.bg(look.hover))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(
                                    face.map_or_else(settings::terminal_font, String::from),
                                )
                                .child(name),
                        )
                        .when(selected, |d| {
                            d.child(div().text_color(look.works).child("✓"))
                        })
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let mut v = mods::shared("kit.font")
                                .filter(Value::is_object)
                                .unwrap_or_else(|| json!({}));
                            v[key] = json!(face);
                            mods::set_shared("kit.font".into(), v);
                            apply();
                            Look::of(cx).install(cx);
                            cx.refresh_windows();
                            cx.notify();
                        })),
                );
            }
        }
        menu
    }
}

#[test]
fn bundled_faces_cover_russian_in_each_weight() {
    use std::collections::BTreeSet;
    let mut have = BTreeSet::new();
    for &(name, data) in FACES {
        let font = ttf_parser::Face::parse(data, 0).unwrap();
        for ch in ('А'..='я').chain(['Ё', 'ё', 'A', 'a', '0']) {
            assert!(font.glyph_index(ch).is_some(), "{name} lacks {ch}");
        }
        let (family, style) = name.split_once('-').unwrap();
        assert_eq!(font.is_italic(), style == "Italic", "{name}");
        let weight = match style {
            "Medium" => 500,
            "SemiBold" => 600,
            "Bold" => 700,
            _ => 400,
        };
        assert_eq!(font.weight().to_number(), weight, "{name}");
        assert!(have.insert((family, style)));
    }
    for family in ["Geist", "Inter", "IBMPlexSans", "GeistMono", "IBMPlexMono"] {
        for style in ["Regular", "Bold", "Italic"] {
            assert!(have.contains(&(family, style)));
        }
        if !family.ends_with("Mono") {
            assert!(have.contains(&(family, "Medium")) && have.contains(&(family, "SemiBold")));
        }
    }
}
