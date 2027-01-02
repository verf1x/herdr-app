//! Windows services cannot display GPUI windows. Run the same Shell in
//! GPUI's test renderer and forward the platform callbacks and each frame
//! unmodified to AccessKit on a hidden Win32 control in this process.
use super::Reader;
use crate::probe::Layout;
use accesskit::{ActionHandler, ActionRequest, ActivationHandler, TreeUpdate};
use accesskit_windows::SubclassingAdapter;
use anyhow::{Context, Result, ensure};
use gpui::{AsyncApp, TestAppContext};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, WS_OVERLAPPEDWINDOW,
};
use windows::core::w;

struct Host(HWND);
impl Drop for Host {
    fn drop(&mut self) {
        // SAFETY: this thread owns the hidden window. The adapter has
        // already removed its subclass before this guard runs.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

struct Activate(Box<dyn Fn() -> Option<TreeUpdate> + Send>);
impl ActivationHandler for Activate {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        (self.0)()
    }
}

struct Invoke(Box<dyn Fn(ActionRequest) + Send>);
impl ActionHandler for Invoke {
    fn do_action(&mut self, request: ActionRequest) {
        (self.0)(request)
    }
}

pub(crate) async fn offscreen(dark: bool, layout: Layout, cx: &mut AsyncApp) -> Result<()> {
    let mut scene = TestAppContext::single();
    let view = scene.update(|cx| crate::probe::open(cx, dark, layout, |_| 0))?;
    view.update(&mut scene, |_, window, cx| layout.prepare(window, cx))??;
    let frames = Rc::new(RefCell::new(Vec::new()));
    let output = frames.clone();
    let callbacks = scene
        .test_window(view)
        .connect_accessibility(move |frame| output.borrow_mut().push(frame))
        .context("GPUI accessibility callbacks")?;
    // SAFETY: built-in system class and static strings. No WS_VISIBLE,
    // message input, user profile, or modifications to the window station.
    let host = Host(unsafe {
        CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            w!("Shop"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            f32::from(layout.size().width) as i32,
            f32::from(layout.size().height) as i32,
            None,
            None,
            None,
            None,
        )?
    });
    let mut adapter = SubclassingAdapter::new(
        accesskit_windows::HWND(host.0.0),
        Activate(callbacks.activation),
        Invoke(callbacks.action),
    );
    let mut reader = Reader::start(host.0.0 as isize, layout);
    let start = Instant::now();
    while !reader.ready().with_context(|| {
        view.update(&mut scene, |_, window, _| super::tree_summary(window))
            .unwrap_or_else(|_| "GPUI test window was dropped".into())
    })? {
        ensure!(
            start.elapsed() < Duration::from_secs(10),
            "no reply from the hidden HWND"
        );
        let tick = Duration::from_millis(40);
        scene.background_executor.advance_clock(tick);
        scene.run_until_parked();
        view.update(&mut scene, |_, window, cx| window.draw(cx).clear(cx))?;
        for frame in frames.take() {
            if let Some(events) = adapter.update_if_active(|| frame) {
                events.raise();
            }
        }
        // Return control to the real platform's message loop between frames.
        cx.background_executor().timer(tick).await;
    }
    Ok(())
}
