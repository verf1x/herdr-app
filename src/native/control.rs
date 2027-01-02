use crate::mods::Request;
use desk::Shell;
use gpui::{AnyWindowHandle, App, Window};
use serde_json::{Value, json};

pub(super) fn listen(window: &Window, cx: &mut App) {
    if cfg!(test) {
        return;
    }
    // Panel reloads and popouts must not compete for the control receiver.
    let main = window.window_handle();
    let (tx, rx) = async_channel::unbounded();
    crate::control::activated(crate::settings::Interface::Kit);
    crate::control::listen(tx, crate::settings::Interface::Kit);
    cx.spawn(async move |cx| {
        while let Ok(Request::Control { cmd, reply }) = rx.recv().await {
            let result = cx.update(|cx| dispatch(main, cmd, cx));
            let _ = reply.send(result);
        }
    })
    .detach();
}

fn dispatch(main: AnyWindowHandle, cmd: Value, cx: &mut App) -> Value {
    let target = cx
        .active_window()
        .filter(|handle| handle.downcast::<Shell>().is_some())
        .unwrap_or(main);
    if let Some(path) = cmd.get("shot").and_then(Value::as_str) {
        crate::terminal::flush_output_clock(cx);
        return match crate::control::save_shot(target, cx, std::path::Path::new(path)) {
            Ok(()) => json!({ "path": path }),
            Err(error) => json!({ "error": format!("cannot save screenshot: {error:#}") }),
        };
    }
    if cmd.get("raise").is_some() {
        cx.activate(true);
        return match target.update(cx, |_, window, _| window.activate_window()) {
            Ok(_) => json!({ "ok": true }),
            Err(error) => json!({ "error": error.to_string() }),
        };
    }
    if cmd.get("status").is_some() {
        let Some(handle) = target.downcast::<Shell>() else {
            return json!({ "error": "no Kit window" });
        };
        return match handle.read(cx) {
            Ok(shell) => {
                let mut status = shell.model.read(cx).on_screen();
                status["layout"] = json!("kit");
                status["popout"] = json!(target != main);
                status
            }
            Err(error) => json!({ "error": error.to_string() }),
        };
    }
    json!({ "error": "unsupported request in Kit (available: raise, status, shot)" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn classic_requests_fail_explicitly(cx: &mut gpui::TestAppContext) {
        let handle = cx.open_window(gpui::size(gpui::px(100.), gpui::px(100.)), |_, _| {
            gpui::Empty
        });
        cx.update(|cx| {
            for cmd in [json!({"ls": true}), json!({"do": "space.new"})] {
                let result = dispatch(handle.into(), cmd, cx);
                assert!(result["error"].as_str().unwrap().contains("Kit"));
            }
        });
    }
}
