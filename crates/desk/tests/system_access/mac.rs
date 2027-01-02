//! Use NSAccessibility directly on this process's content view. This
//! requires no cross-process AX trust, VoiceOver or foreground activation.
use crate::probe::{Action, Layout, Step};
use anyhow::{Context, Result, bail, ensure};
use gpui::{AnyWindowHandle, AsyncApp, Window, WindowAppearance};
use objc2::{
    msg_send,
    rc::Retained,
    runtime::{AnyObject, Bool},
};
use objc2_app_kit::{NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua};
use objc2_foundation::{NSArray, NSString};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};
use talk::wire::{PhonePalette, Request};

#[derive(Default)]
pub(super) struct Reader {
    layout: Layout,
    stage: Step,
    palettes: Rc<RefCell<Vec<(Instant, PhonePalette)>>>,
}

impl Reader {
    pub fn new(layout: Layout) -> Self {
        Self {
            layout,
            ..Default::default()
        }
    }

    pub fn waiting(&self) -> &'static str {
        match self.stage {
            Step::Composer => "reading the composer and list controls",
            Step::ListOpened => "looking for Settings in the open list",
            Step::Invoked => "waiting for the Settings search field",
        }
    }
    pub fn record_palettes(&self) -> impl Fn(Request) -> u64 + use<> {
        let output = self.palettes.clone();
        move |request| {
            if let Request::PhoneTheme { palette } = request {
                output.borrow_mut().push((Instant::now(), palette));
            }
            0
        }
    }

    pub async fn measure_appearance(
        &self,
        handle: AnyWindowHandle,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let shell = handle.downcast::<desk::Shell>().context("main shell")?;
        let (owner, was_dark) = shell.update(cx, |shell, window, cx| {
            shell.follow_desktop(Rc::new(()), window, cx);
            (
                Self::owner(window),
                matches!(
                    window.appearance(),
                    WindowAppearance::Dark | WindowAppearance::VibrantDark
                ),
            )
        })?;
        let owner = owner?;
        let deadline = Duration::from_secs(2);
        for dark in [!was_dark, was_dark] {
            // SAFETY: apply a temporary override to our own retained hidden
            // NSWindow only, on its main thread outside GPUI app borrows.
            let name = unsafe {
                if dark {
                    NSAppearanceNameDarkAqua
                } else {
                    NSAppearanceNameAqua
                }
            };
            let appearance = NSAppearance::appearanceNamed(name).context("system appearance")?;
            self.palettes.borrow_mut().clear();
            let start = Instant::now();
            unsafe {
                let _: () = msg_send![&*owner,setAppearance:&*appearance];
            }
            loop {
                let next = self.palettes.borrow_mut().pop();
                if let Some((at, palette)) = next {
                    let elapsed = at.saturating_duration_since(start);
                    ensure!(
                        elapsed < deadline && palette.dark == dark,
                        "wrong or delayed phone appearance"
                    );
                    handle.update(cx, |_, window, cx| {
                        Self::owner(window)?;
                        let look = feed::look::Look::of(cx);
                        let color = look.side.to_rgb();
                        let side = u32::from_be_bytes(
                            [color.r, color.g, color.b, color.a].map(|v| (v * 255.).round() as u8),
                        );
                        ensure!(
                            look.dark == dark && side == palette.colors[0],
                            "phone palette differs from desktop"
                        );
                        Ok::<_, anyhow::Error>(())
                    })??;
                    eprintln!(
                        "AppKit appearance to PhoneTheme in {} ms",
                        elapsed.as_millis()
                    );
                    break;
                }
                ensure!(
                    start.elapsed() < deadline,
                    "no phone palette after window appearance changed"
                );
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
            }
        }
        Ok(())
    }

    fn owner(window: &Window) -> Result<Retained<AnyObject>> {
        let RawWindowHandle::AppKit(raw) = HasWindowHandle::window_handle(window)
            .ok()
            .context("own window handle")?
            .as_raw()
        else {
            bail!("expected an AppKit window")
        };
        // SAFETY: GPUI keeps the NSView and its NSWindow alive for this
        // main-thread call.
        unsafe {
            let view = raw.ns_view.as_ptr().cast::<AnyObject>();
            let owner: Option<Retained<AnyObject>> = msg_send![view, window];
            let owner = owner.context("no NSWindow")?;
            let visible: Bool = msg_send![&*owner, isVisible];
            let key: Bool = msg_send![&*owner, isKeyWindow];
            ensure!(
                !visible.as_bool() && !key.as_bool(),
                "window was not hidden"
            );
            Ok(owner)
        }
    }
    pub fn step(&mut self, window: &Window) -> Result<bool> {
        let owner = Self::owner(window)?;
        // SAFETY: AccessKit's view returns its own retained
        // NSAccessibility elements, which implement these getters.
        unsafe {
            let root: Option<Retained<AnyObject>> = msg_send![&*owner, contentView];
            let mut queue = vec![root.context("content view")?];
            let mut remaining = 1024;
            let mut message = false;
            let mut search = false;
            let mut list = None;
            let mut settings = None;
            while let Some(node) = queue.pop() {
                let children: Option<Retained<NSArray<AnyObject>>> =
                    msg_send![&*node, accessibilityChildren];
                if let Some(children) = children {
                    ensure!(
                        children.count() <= remaining,
                        "unexpectedly large accessibility tree"
                    );
                    remaining -= children.count();
                    for i in 0..children.count() {
                        let element = children.objectAtIndex(i);
                        let title: Option<Retained<NSString>> =
                            msg_send![&*element, accessibilityTitle];
                        let role: Option<Retained<NSString>> =
                            msg_send![&*element, accessibilityRole];
                        if let (Some(title), Some(role)) = (title, role) {
                            match (title.to_string().as_str(), role.to_string().as_str()) {
                                ("Message", "AXTextArea") => {
                                    let value: Option<Retained<NSString>> =
                                        msg_send![&*element, accessibilityValue];
                                    message = value.is_some_and(|text| {
                                        text.to_string() == crate::probe::DRAFT
                                    });
                                }
                                ("Show the list", "AXButton") => list = Some(element.clone()),
                                ("Settings", "AXButton") => settings = Some(element.clone()),
                                ("Search settings", "AXTextField") => {
                                    let subrole: Option<Retained<NSString>> =
                                        msg_send![&*element, accessibilitySubrole];
                                    search =
                                        subrole.is_some_and(|s| s.to_string() == "AXSearchField");
                                }
                                _ => {}
                            }
                        }
                        queue.push(element);
                    }
                }
            }
            let button = match self.stage.advance(
                self.layout,
                message,
                list.is_some(),
                settings.is_some(),
                search,
            )? {
                Action::Wait => return Ok(false),
                Action::Done => return Ok(true),
                Action::List => list.context("Show the list")?,
                Action::Settings => settings.context("Settings")?,
            };
            let pressed: Bool = msg_send![&*button, accessibilityPerformPress];
            ensure!(pressed.as_bool(), "NSAccessibility press refused");
        }
        Ok(false)
    }
}
