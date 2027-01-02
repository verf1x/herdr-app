//! The program `herdr-native`: the main window and single-thread windows over one engine.

mod locale;
pub(crate) use locale::{in_wsl, speak};

use crate::{DRAWN, Model, Quit, Shell};
use client::{Client, Home, start_engine};

use feed::look::{Look, fonts};
use gpui::{
    AppContext, Bounds, TitlebarOptions, WindowAppearance, WindowBounds, WindowDecorations,
    WindowOptions, point, px, size,
};

/// Its own, so that no system mixes it up with Herdr.
const ID: &str = "dev.herdr-desktop.desk";

/// Herdr supplies its assets, themes and optional panel runtime. The standalone
/// window uses the same native widgets without starting the runtime.
pub trait Host: 'static {
    fn init(&self, cx: &mut gpui::App) {
        gpui_base::init(cx);
    }
    fn initial(&self) -> crate::Kept {
        crate::Kept::default()
    }
    fn keyboard(&self) -> Option<std::path::PathBuf> {
        None
    }
    fn bind_panels(
        &self,
        _: &[crate::Guest],
        _: &serde_json::Value,
        _: &mut gpui::App,
    ) -> crate::PanelKeys {
        crate::PanelKeys::default()
    }
    fn theme(&self, appearance: WindowAppearance) -> Look {
        look(appearance)
    }
    fn mount(&self, _: &mut Shell, _: &mut gpui::Window, _: &mut gpui::Context<Shell>) {}
}
impl Host for () {}

// All chat windows share one palette. Keep the latest host colours even
// while an explicit window theme covers them.
struct DesktopLook(Look);
impl gpui::Global for DesktopLook {}

pub(crate) fn desktop_look(appearance: WindowAppearance, cx: &gpui::App) -> Look {
    cx.try_global::<DesktopLook>()
        .map_or_else(|| look(appearance), |desktop| desktop.0)
}

// GPUI starts each window opaque. Only Windows paints the Stillglass
// frame with alpha, and changing the native backdrop on every draw is costly.
fn backdrop_change(applied: &mut bool, look: Look) -> Option<gpui::WindowBackgroundAppearance> {
    use gpui::WindowBackgroundAppearance::{Blurred, Opaque};

    let blur = cfg!(windows) && look.stillglass;
    if *applied == blur {
        return None;
    }
    *applied = blur;
    Some(if blur { Blurred } else { Opaque })
}

impl Shell {
    pub(crate) fn apply_window_blur(&mut self, window: &gpui::Window, look: Look) {
        if let Some(background) = backdrop_change(&mut self.blur_applied, look) {
            window.set_background_appearance(background);
        }
    }

    /// Install once on the main window. Secondary thread windows share
    /// this appearance.
    pub fn follow_desktop(
        &self,
        host: std::rc::Rc<dyn Host>,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.apply_desktop_theme(Look::of(cx), cx);
        cx.observe_window_appearance(window, move |shell, window, cx| {
            shell.apply_desktop_theme(host.theme(window.appearance()), cx);
        })
        .detach();
    }

    /// The host can also change its palette without an OS appearance event.
    pub fn apply_desktop_theme(&self, desktop: Look, cx: &mut gpui::App) {
        cx.set_global(DesktopLook(desktop));
        let theme = self.model.read(cx).desk.kept.window_theme;
        theme.resolve(desktop).install(cx);
        cx.refresh_windows();
    }
}

pub(crate) fn window_options(bounds: Bounds<gpui::Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(560.), px(420.))),
        titlebar: Some(TitlebarOptions {
            title: Some("Herdr Desktop".into()),
            appears_transparent: true,
            traffic_light_position: cfg!(target_os = "macos").then(|| point(px(16.), px(15.))),
        }),
        app_owns_titlebar_drag: cfg!(target_os = "macos"),
        window_decorations: Some(WindowDecorations::Server),
        app_id: Some(ID.into()),
        ..Default::default()
    }
}

/// Open the engine shipped beside this window, including for agent terminals.
pub fn engine_path() -> std::io::Result<std::path::PathBuf> {
    let exe = std::env::current_exe()?;
    Ok(exe.with_file_name(format!(
        "herdr-native-engine{}",
        std::env::consts::EXE_SUFFIX
    )))
}

impl Model {
    /// The main desktop profile owns the window settings, file drafts and
    /// the connections of separate thread windows.
    pub fn desktop(
        client: Client,
        home: &Home,
        initial: impl FnOnce() -> crate::Kept,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        let file = Some(home.path().join("window.json"));
        let mut model = Self::with_transport(
            move |request, target| client.ask_at(request, target),
            file,
            initial,
            cx,
        );
        model.windows.enable(home.clone());
        model
    }
}

pub fn launch(assets: impl gpui::AssetSource, host: impl Host) -> anyhow::Result<()> {
    let host = std::rc::Rc::new(host);
    let home = Home::find()?;
    client::wsl::activate(&home, &[])?;
    let engine = engine_path()?;
    let (heard, words) = async_channel::unbounded();
    let start = {
        let home = home.clone();
        let installed = refresh::Layout::for_window();
        move || match &installed {
            Some(layout) => layout.start_engine(&home),
            None => start_engine(&engine, &home),
        }
    };
    // Before the window: the engine answers while the window is made.
    let client = Client::window(home.clone(), start, move |word| {
        let _ = heard.send_blocking(word);
    });
    speak(None);
    let trace = std::env::var_os("HERDR_NATIVE_DRAWN").is_some();
    if trace {
        std::thread::spawn(|| {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                eprintln!("drawn {}", DRAWN.load(std::sync::atomic::Ordering::Relaxed));
            }
        });
    }
    let app = gpui_platform::application().with_assets(assets);
    app.run(move |cx| {
        host.init(cx);
        if std::env::var_os("HERDR_NATIVE_PERF").is_some_and(|s| s == "1") {
            feed::perf::toggle(cx);
        }
        cx.set_global(crate::menu::links::Desktop);
        fonts(cx);
        host.theme(cx.window_appearance()).install(cx);
        if trace {
            eprintln!(
                "native theme {}",
                if Look::of(cx).dark { "dark" } else { "light" }
            );
        }
        let model = cx.new(|cx| {
            let mut model = Model::desktop(client, &home, || host.initial(), cx);
            crate::updates::watch(&mut model, cx);
            model
        });
        speak(model.read(cx).desk.kept.language.as_deref());
        locale::watch_host(&model, cx);
        let hears = model.clone();
        cx.spawn(async move |cx| {
            while let Ok(first) = words.recv().await {
                // Whatever came together is drawn together.
                let rest = std::iter::from_fn(|| words.try_recv().ok()).take(1_000);
                let all: Vec<_> = std::iter::once(first).chain(rest).collect();
                hears.update(cx, |model, cx| {
                    let connected = all.iter().any(|w| matches!(w, client::Word::Here));
                    model.hear(all, cx);
                    if connected {
                        if trace {
                            eprintln!("native engine connected");
                        }
                    }
                });
            }
        })
        .detach();
        let quits = model.clone();
        cx.on_action(move |_: &Quit, cx| cx.quit());
        cx.on_app_quit(move |cx| {
            quits.update(cx, |model, cx| {
                model.save_now();
                model.flush_writers(cx)
            })
        })
        .detach();
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let place = model.read(cx).desk.kept.place;
        let bounds = match place {
            Some([x, y, w, h]) => Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
            None => Bounds::centered(None, size(px(1180.), px(780.)), cx),
        };
        let opened = cx.open_window(window_options(bounds), |window, cx| {
            cx.new(|cx| {
                cx.observe_window_bounds(window, |shell: &mut Shell, window, cx| {
                    let WindowBounds::Windowed(b) = window.window_bounds() else {
                        return;
                    };
                    let place =
                        [b.origin.x, b.origin.y, b.size.width, b.size.height].map(f32::from);
                    shell.model.update(cx, |model, cx| {
                        model.desk.kept.place = Some(place);
                        model.save(cx);
                    });
                })
                .detach();
                let mut shell = Shell::new(model, window, cx);
                shell.follow_desktop(host.clone(), window, cx);
                host.mount(&mut shell, window, cx);
                shell.watch_keys(home.path().join("keys.json"), host.clone(), cx);
                shell
            })
        });
        if let Err(e) = opened {
            eprintln!("herdr-native: {e:#}");
            return cx.quit();
        }
        // A window under test must not take the keyboard from the person here.
        if std::env::var_os("HERDR_NATIVE_BACKGROUND").is_none() {
            cx.activate(true);
        }
    });
    // GPUI allows quit observers only 200 ms. A preview may still be
    // closing its browser and removing its private profile.
    #[cfg(not(target_os = "macos"))]
    web::chromium::shutdown();
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum WindowTheme {
    Light,
    Dark,
    Stillglass,
    #[serde(rename = "atom-one-dark")]
    AtomOneDark,
    Win98,
    #[default]
    #[serde(other)]
    System,
}

impl WindowTheme {
    pub(crate) fn system(&self) -> bool {
        *self == Self::System
    }

    pub(crate) fn resolve(self, desktop: Look) -> Look {
        match self {
            Self::System => desktop,
            Self::Light => Look::light(),
            Self::Dark => Look::dark(),
            Self::Stillglass | Self::AtomOneDark | Self::Win98 => {
                let source = match self {
                    Self::AtomOneDark => {
                        include_str!("../../../defaults/themes/atom-one-dark.json")
                    }
                    Self::Win98 => include_str!("../../../defaults/themes/win98.json"),
                    _ => include_str!("../../../defaults/themes/stillglass.json"),
                };
                let theme: serde_json::Value = serde_json::from_str(source).expect("shipped theme");
                let color = |key: &str| {
                    let hex = theme["colors"][key]
                        .as_str()
                        .or_else(|| theme[key].as_str())
                        .expect("theme color");
                    gpui::Hsla::from(gpui::rgb(
                        u32::from_str_radix(hex.trim_start_matches('#'), 16).expect("hex color"),
                    ))
                };
                if self == Self::AtomOneDark {
                    // Atom supplies a terminal palette without named panel colours.
                    let ansi = |index: usize| {
                        let hex = theme["ansi"][index].as_str().expect("ANSI colour");
                        gpui::Hsla::from(gpui::rgb(
                            u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap(),
                        ))
                    };
                    return Look {
                        back: color("background"),
                        side: color("selection"),
                        raised: color("selection"),
                        over: color("background"),
                        text: color("foreground"),
                        selected: ansi(0),
                        muted: color("foreground"),
                        dim: ansi(8),
                        works: ansi(4),
                        focus: ansi(4),
                        good: ansi(2),
                        bad: ansi(1),
                        asks: ansi(3),
                        ..Look::dark()
                    };
                }
                if self == Self::Win98 {
                    return Look {
                        back: color("input"),
                        side: color("surface"),
                        raised: color("raised"),
                        over: color("popover"),
                        hover: color("hover"),
                        selected: color("raised"),
                        border: color("border"),
                        focus: color("accent"),
                        text: color("foreground"),
                        muted: color("muted"),
                        dim: color("dim"),
                        works: color("accent"),
                        bad: color("blocked"),
                        good: color("done"),
                        ..Look::light()
                    };
                }
                Look {
                    stillglass: true,
                    back: color("canvas"),
                    side: color("chrome"),
                    raised: color("raised"),
                    over: color("popover"),
                    hover: color("hover"),
                    selected: color("selected"),
                    border: color("border"),
                    focus: color("accent"),
                    text: color("foreground"),
                    muted: color("muted"),
                    dim: color("dim"),
                    works: color("working"),
                    bad: color("blocked"),
                    good: color("done"),
                    ..Look::dark()
                }
            }
        }
    }
}

pub(crate) fn look(appearance: WindowAppearance) -> Look {
    let own = std::env::var("HERDR_NATIVE_THEME").ok();
    let dark = match own.as_deref() {
        Some("dark") => true,
        Some("light") => false,
        _ => matches!(
            appearance,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
    };
    if dark { Look::dark() } else { Look::light() }
}

#[test]
fn stillglass_changes_the_windows_backdrop_once_per_window_and_theme() {
    use gpui::WindowBackgroundAppearance::{Blurred, Opaque};

    let glass = WindowTheme::Stillglass.resolve(Look::light());
    let plain = WindowTheme::Dark.resolve(glass);
    let mut main = false;
    let mut popout = false;
    assert_eq!(backdrop_change(&mut main, plain), None);
    if cfg!(windows) {
        assert_eq!(backdrop_change(&mut main, glass), Some(Blurred));
        assert_eq!(backdrop_change(&mut main, glass), None);
        assert_eq!(backdrop_change(&mut popout, glass), Some(Blurred));
        assert_eq!(backdrop_change(&mut main, plain), Some(Opaque));
        assert_eq!(backdrop_change(&mut main, plain), None);
        assert_eq!(backdrop_change(&mut popout, plain), Some(Opaque));
    } else {
        assert_eq!(backdrop_change(&mut main, glass), None);
        assert_eq!(backdrop_change(&mut main, plain), None);
    }
}

#[test]
fn standalone_theme_survives_restart_and_desktop_changes() {
    let old: crate::Kept = serde_json::from_str("{}").unwrap();
    assert_eq!(old.window_theme, WindowTheme::System);
    let saved = crate::Kept {
        window_theme: WindowTheme::Stillglass,
        ..old
    };
    let restored: crate::Kept =
        serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
    let glass = restored.window_theme.resolve(Look::light());
    assert!(glass.stillglass);
    assert!(!WindowTheme::Dark.resolve(glass).stillglass);
    assert_eq!(glass.back, gpui::Hsla::from(gpui::rgb(0)));
    assert_eq!(glass.text, gpui::Hsla::from(gpui::rgb(0xebebef)));
    assert_eq!(WindowTheme::Light.resolve(glass), Look::light());
    assert_eq!(WindowTheme::Dark.resolve(Look::light()), Look::dark());
    assert_eq!(WindowTheme::System.resolve(Look::light()), Look::light());
}

#[test]
fn shipped_palettes_survive_storage_and_keep_their_own_contrast() {
    for (name, back, text) in [
        ("atom-one-dark", 0x21252b, 0xabb2bf),
        ("win98", 0xffffff, 0x000000),
    ] {
        let saved = serde_json::json!({"window_theme": name});
        let kept: crate::Kept = serde_json::from_value(saved).unwrap();
        let look = kept.window_theme.resolve(Look::dark());
        assert!(!look.stillglass);
        assert_eq!(look.back, gpui::Hsla::from(gpui::rgb(back)));
        assert_eq!(look.text, gpui::Hsla::from(gpui::rgb(text)));
        assert_eq!(serde_json::to_value(kept).unwrap()["window_theme"], name);
    }
}
