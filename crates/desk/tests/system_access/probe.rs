use crate::platform::Reader;
use anyhow::{Context, Result, bail, ensure};
use client::Word;
use desk::{Model, Shell};
use feed::look::Look;
use gpui::{
    AnyWindowHandle, App, AppContext, AsyncApp, Bounds, WindowBounds, WindowOptions, point, px,
    size,
};
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use talk::wire::{Language, News};

const PASSED: &str = "confirmed the hidden window";
pub(super) const DRAFT: &str = "shop\ncart";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Layout {
    #[default]
    Wide,
    Narrow,
}

impl Layout {
    pub fn size(self) -> gpui::Size<gpui::Pixels> {
        match self {
            Self::Wide => size(px(1120.), px(780.)),
            Self::Narrow => size(px(560.), px(420.)),
        }
    }

    pub fn prepare(self, window: &mut gpui::Window, cx: &mut App) -> Result<()> {
        let zoom = match self {
            Self::Wide => 1.,
            Self::Narrow => 2.5,
        };
        window.set_content_zoom(zoom, cx);
        let view = window.viewport_size();
        eprintln!("{self:?} viewport {view:?}, zoom {zoom}");
        ensure!(
            view.height >= px(140.)
                && view.width >= px(180.)
                && (view.width < px(360.)) == (self == Self::Narrow),
            "unexpected viewport for the {self:?} layout"
        );
        Ok(())
    }
}

/// Require the same controls through both platform APIs. A narrow window
/// starts with its list closed. A wide one must expose Settings immediately.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Step {
    #[default]
    Composer,
    ListOpened,
    Invoked,
}

pub(super) enum Action {
    Wait,
    List,
    Settings,
    Done,
}

impl Step {
    pub fn advance(
        &mut self,
        layout: Layout,
        message: bool,
        list: bool,
        settings: bool,
        search: bool,
    ) -> Result<Action> {
        if *self == Self::Invoked {
            return Ok(if search { Action::Done } else { Action::Wait });
        }
        ensure!(!search, "Settings search appeared before invoking Settings");
        if *self == Self::Composer {
            if !message {
                return Ok(Action::Wait);
            }
            if layout == Layout::Narrow {
                ensure!(!settings, "Settings exposed in the closed drawer");
                if list {
                    *self = Self::ListOpened;
                    return Ok(Action::List);
                }
                return Ok(Action::Wait);
            }
        }
        if !settings {
            return Ok(Action::Wait);
        }
        ensure!(!list, "Show the list exposed beside Settings");
        *self = Self::Invoked;
        Ok(Action::Settings)
    }
}

pub fn run() -> Result<()> {
    if let Ok(theme) = std::env::var("HERDR_NATIVE_AX_PROBE") {
        ensure!(
            matches!(theme.as_str(), "light" | "dark"),
            "unknown appearance"
        );
        let root = std::env::current_dir()?.canonicalize()?;
        ensure!(
            std::env::var_os("HOME")
                .is_some_and(|p| std::fs::canonicalize(p).ok() == Some(root.clone()))
                && root
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("native-ax-")),
            "expected a private home"
        );
        let layout = if std::env::var_os("HERDR_NATIVE_AX_NARROW").is_some() {
            Layout::Narrow
        } else {
            Layout::Wide
        };
        return own_window(theme == "dark", layout);
    }
    // CI leaves the dark theme out when drawing has not changed.
    let themes = std::env::var("HERDR_NATIVE_AX_THEMES").unwrap_or("light dark".into());
    let themes: Vec<&str> = themes.split_whitespace().collect();
    ensure!(!themes.is_empty(), "name a theme to test");
    for (theme, layout) in themes
        .into_iter()
        .flat_map(|theme| [Layout::Wide, Layout::Narrow].map(|layout| (theme, layout)))
    {
        // AppKit runs once per process. Isolate *all* application paths
        // before any GPUI or OS service has a chance to cache them.
        let temp = tempfile::Builder::new().prefix("native-ax-").tempdir()?;
        let root = temp.path();
        let mut command = Command::new(std::env::current_exe()?);
        command
            .current_dir(root)
            .env_clear()
            .env("HERDR_NATIVE_AX_PROBE", theme)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .env("HERDR_NATIVE_AX_TEST", "1")
            .env("HOME", root)
            .env("USERPROFILE", root)
            .env("CFFIXED_USER_HOME", root)
            .env("TMPDIR", root)
            .env("TMP", root)
            .env("TEMP", root)
            .env("HERDR_APP_HOME", root.join("app"))
            .env("HERDR_NATIVE_HOME", root.join("state"))
            .env(
                "HC_SESSION",
                format!("test-ax-{}-{theme}-{layout:?}", std::process::id()),
            );
        for key in [
            "SystemRoot",
            "WINDIR",
            "PATH",
            "GITHUB_ACTIONS",
            "RUNNER_ENVIRONMENT",
            "RUNNER_OS",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        if layout == Layout::Narrow {
            command.env("HERDR_NATIVE_AX_NARROW", "1");
        }
        #[cfg(windows)]
        command
            .env("APPDATA", root)
            .env("LOCALAPPDATA", root)
            .env("GPUI_DISABLE_DIRECT_COMPOSITION", "1");
        let mut child = command.spawn()?;
        let start = Instant::now();
        loop {
            if let Some(status) = child.try_wait()? {
                ensure!(
                    status.success(),
                    "{theme} {layout:?} probe failed: {status}"
                );
                break;
            }
            if start.elapsed() > Duration::from_secs(30) {
                let _ = child.kill();
                child.wait()?;
                bail!("{theme} {layout:?} probe timed out")
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        // NSApplication.terminate may exit with status 0 even after
        // failure. Require an explicit success signal before quitting.
        let mut output = String::new();
        child.stdout.take().unwrap().read_to_string(&mut output)?;
        ensure!(
            output.lines().any(|v| v == PASSED),
            "{theme} {layout:?} probe did not finish"
        );
        println!("{theme} {layout:?} – read Message, invoked Settings and read Search settings");
    }
    Ok(())
}

fn own_window(dark: bool, layout: Layout) -> Result<()> {
    let platform = gpui_platform::current_platform(false);
    #[cfg(target_os = "macos")]
    platform.set_activation_policy(gpui::ActivationPolicy::Prohibited);
    gpui::Application::with_platform(platform)
        .with_assets(feed::icons::Icons)
        .run(move |cx| {
            cx.spawn(async move |cx| {
                match inspect(dark, layout, cx).await {
                    Err(error) => eprintln!("Own-window accessibility check failed: {error:#}"),
                    Ok(()) => println!("{PASSED}"),
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    Ok(())
}

pub(super) fn open(
    cx: &mut App,
    dark: bool,
    layout: Layout,
    ask: impl Fn(talk::wire::Request) -> u64 + 'static,
) -> Result<AnyWindowHandle> {
    gpui_base::init(cx);
    desk::keys(None, cx);
    if dark { Look::dark() } else { Look::light() }.install(cx);
    // No disk profile and no engine connection.
    let model = cx.new(|cx| {
        let mut model = Model::new(ask, None, cx);
        model.desk.keep_draft(desk::Draft {
            text: DRAFT.into(),
            files: vec![],
        });
        model
    });
    let handle = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.), px(0.)),
                layout.size(),
            ))),
            show: false,
            focus: false,
            ..Default::default()
        },
        |window, cx| cx.new(|cx| Shell::new(model.clone(), window, cx)),
    )?;
    model.update(cx, |model, cx| {
        model.hear(
            [
                Word::Here,
                Word::News(News::Language {
                    choice: Language::En,
                }),
                Word::News(News::Rows {
                    revision: [0; 2],
                    rows: vec![],
                    gone: vec![],
                }),
            ],
            cx,
        )
    });
    Ok(handle.into())
}

async fn inspect(dark: bool, layout: Layout, cx: &mut AsyncApp) -> Result<()> {
    #[cfg(windows)]
    if cx.update(|cx| cx.graphical_environment().is_none()) {
        eprintln!(
            "Non-interactive session – GPUI test renderer, real HWND, AccessKit and UI Automation"
        );
        return crate::platform::offscreen(dark, layout, cx).await;
    }
    eprintln!("Native GPUI renderer and system accessibility on a hidden window");
    let mut reader = Reader::new(layout);
    #[cfg(target_os = "macos")]
    let ask = reader.record_palettes();
    #[cfg(windows)]
    let ask = |_| 0;
    let handle = cx
        .update(|cx| open(cx, dark, layout, ask))
        .context("create window")?;
    #[cfg(windows)]
    crate::platform::size_hidden(handle, layout, cx)?;
    handle.update(cx, |_, window, cx| layout.prepare(window, cx))??;
    let start = Instant::now();
    loop {
        // Hidden windows need explicit frames. Pump the real OS loop
        // between frames for adapter activation and action dispatch.
        let passed = handle.update(cx, |_, window, cx| {
            window.draw(cx).clear(cx);
            reader.step(window)
        })??;
        if passed {
            #[cfg(target_os = "macos")]
            reader.measure_appearance(handle, cx).await?;
            return Ok(());
        }
        ensure!(
            start.elapsed() < Duration::from_secs(10),
            "no reply while {}",
            reader.waiting()
        );
        cx.background_executor()
            .timer(Duration::from_millis(50))
            .await;
    }
}
