//! Use UI Automation from its own MTA: the window thread must remain
//! available for WM_GETOBJECT, arbitrary provider calls and GPUI actions.
#[path = "host.rs"]
mod host;
use crate::probe::{Action, Layout, Step};
use anyhow::{Context, Result, bail, ensure};
use gpui::{AnyWindowHandle, AsyncApp, Window};
pub(super) use host::offscreen;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::{HWND, RECT},
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    },
    UI::{
        Accessibility::*,
        WindowsAndMessaging::{
            GetClientRect, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetWindowPos,
        },
    },
};

fn native_handle(window: &Window) -> Result<isize> {
    let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(window)
        .ok()
        .context("own window handle")?
        .as_raw()
    else {
        bail!("expected a Win32 window")
    };
    Ok(raw.hwnd.get())
}

fn hidden(hwnd: HWND) -> Result<u32> {
    let mut pid = 0;
    // SAFETY: check ownership and visibility before using any native control.
    unsafe {
        ensure!(
            GetWindowThreadProcessId(hwnd, Some(&mut pid)) != 0
                && pid == std::process::id()
                && !IsWindowVisible(hwnd).as_bool(),
            "expected our hidden window"
        );
    }
    Ok(pid)
}

pub(super) fn size_hidden(
    handle: AnyWindowHandle,
    layout: Layout,
    cx: &mut AsyncApp,
) -> Result<()> {
    // Windows GPUI keeps the requested placement until first show. A hidden
    // window still has CW_USEDEFAULT dimensions. Apply the client size without
    // showing or activating it. WM_SIZE re-enters GPUI, so release its borrow.
    let (raw, size) = handle.update(cx, |_, window, _| {
        eprintln!("Initial hidden viewport {:?}", window.viewport_size());
        (
            native_handle(window),
            layout.size().to_device_pixels(window.scale_factor()),
        )
    })?;
    let hwnd = HWND(raw? as _);
    hidden(hwnd)?;
    let mut outer = RECT::default();
    let mut client = RECT::default();
    // SAFETY: our GPUI window is alive on its main thread.
    unsafe {
        GetWindowRect(hwnd, &mut outer)?;
        GetClientRect(hwnd, &mut client)?;
        SetWindowPos(
            hwnd,
            None,
            0,
            0,
            size.width.0 + (outer.right - outer.left) - client.right,
            size.height.0 + (outer.bottom - outer.top) - client.bottom,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER,
        )?;
    }
    hidden(hwnd)?;
    Ok(())
}

pub(super) struct Reader {
    task: Option<JoinHandle<Result<()>>>,
    layout: Layout,
}

impl Reader {
    pub fn new(layout: Layout) -> Self {
        Self { task: None, layout }
    }

    pub fn waiting(&self) -> &'static str {
        "waiting for UI Automation"
    }
    pub fn step(&mut self, window: &Window) -> Result<bool> {
        if self.task.is_none() {
            *self = Self::start(native_handle(window)?, self.layout);
        }
        self.ready().with_context(|| tree_summary(window))
    }

    fn start(hwnd: isize, layout: Layout) -> Self {
        Self {
            task: Some(thread::spawn(move || probe(HWND(hwnd as _), layout))),
            layout,
        }
    }

    fn ready(&mut self) -> Result<bool> {
        if self.task.as_ref().is_some_and(JoinHandle::is_finished) {
            self.task
                .take()
                .unwrap()
                .join()
                .map_err(|_| anyhow::anyhow!("UIA reader exited"))??;
            return Ok(true);
        }
        Ok(false)
    }
}

// On failure, distinguish a missing GPUI action from a stale UIA fragment.
// Neither the full tree nor text values belong in the runner log.
fn tree_summary(window: &Window) -> String {
    let tree: Option<serde_json::Value> = window
        .debug_a11y_tree_json()
        .and_then(|json| serde_json::from_str(&json).ok());
    let Some(nodes) = tree.as_ref().and_then(|tree| tree["nodes"].as_object()) else {
        return "GPUI has no accessibility tree".into();
    };
    let has = |label: &str| nodes.values().any(|node| node["aria"]["label"] == label);
    format!(
        "GPUI nodes={}, Show the list={}, Settings={}, Search settings={}",
        nodes.len(),
        has("Show the list"),
        has("Settings"),
        has("Search settings")
    )
}

fn probe(hwnd: HWND, layout: Layout) -> Result<()> {
    // SAFETY: this new thread owns the COM apartment and all interfaces
    // created in it. The GPUI thread keeps its own hidden HWND alive.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? }
    let result = inspect(hwnd, layout);
    unsafe { CoUninitialize() }
    result
}

fn inspect(hwnd: HWND, layout: Layout) -> Result<()> {
    // SAFETY: accessed only on the initialized MTA. Only query children
    // of the verified handle. Never use the desktop root or global focus.
    unsafe {
        let client: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let all = client.CreateTrueCondition()?;
        let mut stage = Step::Composer;
        let mut frames = 0;
        let mut previous = None;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(8) {
            let pid = hidden(hwnd)?;
            let root = client.ElementFromHandle(hwnd)?;
            ensure!(root.CurrentProcessId()? as u32 == pid, "wrong UIA provider");
            let elements = root.FindAll(TreeScope_Descendants, &all)?;
            let count = elements.Length()?;
            ensure!(
                (0..=1024).contains(&count),
                "unexpectedly large accessibility tree"
            );
            let mut message = false;
            let mut list = None;
            let mut settings = None;
            let mut search = false;
            let mut edits = 0;
            let mut buttons = 0;
            for index in 0..count {
                let element = elements.GetElement(index)?;
                let kind = element.CurrentControlType()?;
                if kind != UIA_ButtonControlTypeId && kind != UIA_EditControlTypeId {
                    continue;
                }
                edits += i32::from(kind == UIA_EditControlTypeId);
                buttons += i32::from(kind == UIA_ButtonControlTypeId);
                let name = element.CurrentName()?.to_string();
                if kind == UIA_EditControlTypeId && name == "Message" {
                    let value: IUIAutomationValuePattern =
                        element.GetCurrentPatternAs(UIA_ValuePatternId)?;
                    message = value.CurrentValue()?.to_string().replace("\r\n", "\n")
                        == crate::probe::DRAFT;
                } else if kind == UIA_ButtonControlTypeId && name == "Show the list" {
                    list = Some(element);
                } else if kind == UIA_ButtonControlTypeId && name == "Settings" {
                    settings = Some(element);
                } else if kind == UIA_EditControlTypeId && name == "Search settings" {
                    search = true;
                }
            }
            frames += 1;
            let state = (
                stage,
                message,
                list.is_some(),
                settings.is_some(),
                search,
                count,
                edits,
                buttons,
            );
            if previous != Some(state) && frames <= 12 {
                eprintln!(
                    "UIA at {} ms: nodes={count} edits={edits} buttons={buttons} Message={message} Show the list={} Settings={} stage={stage:?} Search settings={search}",
                    start.elapsed().as_millis(),
                    list.is_some(),
                    settings.is_some()
                );
                previous = Some(state);
            }
            let button =
                match stage.advance(layout, message, list.is_some(), settings.is_some(), search)? {
                    Action::Wait => None,
                    Action::Done => return Ok(()),
                    Action::List => Some(list.context("Show the list")?),
                    Action::Settings => Some(settings.context("Settings")?),
                };
            if let Some(button) = button {
                let invoke: IUIAutomationInvokePattern =
                    button.GetCurrentPatternAs(UIA_InvokePatternId)?;
                invoke.Invoke()?;
            }
            thread::sleep(Duration::from_millis(80));
        }
        bail!("UIA did not reach Settings search: {stage:?} after {frames} frames")
    }
}
