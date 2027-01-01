//! Browser input adapted from KirillSachkov/herdr-kit
//! ee91d78220cf5ca15662f83687308ade901e33b2, src/web.rs (MIT, see
//! licenses/herdr-kit-MIT.txt). Preserve the order of discrete actions.

use crate::frames::{Button, CMD, CTRL, Gesture, Input, SHIFT};
use serde_json::{Value, json};
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Queue {
    pending: VecDeque<Input>,
    bytes: usize,
    pub(super) overflow: bool,
}

// Two full-size pastes can be in flight while a page answers an earlier
// input. A count alone would allow hundreds of such pastes to accumulate.
const MAX_BYTES: usize = 16 << 20;

fn payload(input: &Input) -> usize {
    match input {
        Input::Paste(text) | Input::Dialog(_, Some(text)) => text.len(),
        Input::Key { key, typed, .. } => key.len() + typed.as_ref().map_or(0, String::len),
        Input::Files(_, Some(files)) => files.iter().map(|f| f.as_os_str().len()).sum(),
        _ => 0,
    }
}

impl Queue {
    pub(super) fn empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub(super) fn take(&mut self, busy: bool, modal: bool) -> Option<Input> {
        // A dialog can block the very mouse event that opened it. Only
        // its answer or hiding the tab can break that wait. Keep Pause
        // behind ordinary input so that an old Resize cannot wake a tab.
        let index = if modal || busy {
            self.pending.iter().position(|v| {
                matches!(v, Input::Dialog(..) | Input::Files(..))
                    || modal && matches!(v, Input::Pause)
            })?
        } else {
            0
        };
        let input = self.pending.remove(index)?;
        self.bytes -= payload(&input);
        if index > 0 && matches!(input, Input::Pause) {
            // These gestures belonged to a blocked page behind the dialog.
            for old in self.pending.drain(..index) {
                self.bytes -= payload(&old);
            }
        }
        Some(input)
    }

    pub(super) fn push(&mut self, next: Input) {
        use Input::*;
        if self.overflow {
            return;
        }
        match (self.pending.back_mut(), &next) {
            (
                Some(Mouse {
                    at,
                    gesture: Gesture::Move,
                    button,
                    modifiers,
                }),
                Mouse {
                    at: to,
                    gesture: Gesture::Move,
                    button: b,
                    modifiers: m,
                },
            ) if button == b && modifiers == m => {
                *at = *to;
                return;
            }
            (
                Some(Mouse {
                    at,
                    gesture: Gesture::Wheel(delta),
                    modifiers,
                    ..
                }),
                Mouse {
                    at: to,
                    gesture: Gesture::Wheel(more),
                    modifiers: m,
                    ..
                },
            ) if modifiers == m => {
                *at = *to;
                delta[0] += more[0];
                delta[1] += more[1];
                return;
            }
            (Some(Resize { .. }), Resize { .. }) | (Some(Dark(_)), Dark(_)) => {
                self.pending.pop_back();
            }
            _ => {}
        }
        // Never omit a press or a key silently on a stuck connection.
        let bytes = payload(&next);
        if self.pending.len() >= 512 || bytes > MAX_BYTES - self.bytes {
            self.overflow = true;
        } else {
            self.bytes += bytes;
            self.pending.push_back(next)
        }
    }
}

pub(super) fn mouse(at: [f32; 2], gesture: Gesture, button: Button, modifiers: u8) -> Value {
    let (name, bits) = match button {
        Button::None => ("none", 0),
        Button::Left => ("left", 1),
        Button::Right => ("right", 2),
        Button::Middle => ("middle", 4),
    };
    let (event, count) = match gesture {
        Gesture::Press(n) => ("mousePressed", n),
        Gesture::Release(n) => ("mouseReleased", n),
        Gesture::Move => ("mouseMoved", 0),
        Gesture::Wheel(_) => ("mouseWheel", 0),
    };
    let mut params = json!({"type":event,"button":name,"buttons":if matches!(gesture,Gesture::Release(_)){0}else{bits},
        "x": at[0], "y":at[1], "clickCount":count,"modifiers":modifiers});
    if let Gesture::Wheel([x, y]) = gesture {
        params["deltaX"] = x.into();
        params["deltaY"] = y.into();
    }
    params
}

pub(super) fn key(name: &str, typed: Option<&str>, mods: u8, repeat: bool) -> Option<[Value; 2]> {
    let plain = mods & (CTRL | CMD) == 0;
    let (key, code, vk, text) = match name {
        "enter" | "return" => (
            "Enter".into(),
            "Enter".into(),
            13,
            plain.then(|| "\r".into()),
        ),
        "space" | " " => (" ".into(), "Space".into(), 32, plain.then(|| " ".into())),
        _ => {
            let special = match name {
                "backspace" => Some(("Backspace", 8)),
                "tab" => Some(("Tab", 9)),
                "escape" => Some(("Escape", 27)),
                "delete" => Some(("Delete", 46)),
                "left" => Some(("ArrowLeft", 37)),
                "up" => Some(("ArrowUp", 38)),
                "right" => Some(("ArrowRight", 39)),
                "down" => Some(("ArrowDown", 40)),
                "home" => Some(("Home", 36)),
                "end" => Some(("End", 35)),
                "pageup" => Some(("PageUp", 33)),
                "pagedown" => Some(("PageDown", 34)),
                _ => None,
            };
            if let Some((key, n)) = special {
                (key.into(), key.into(), n, None)
            } else if let Some(n) = name
                .strip_prefix('f')
                .and_then(|v| v.parse::<i32>().ok())
                .filter(|v| (1..=12).contains(v))
            {
                (format!("F{n}"), format!("F{n}"), 111 + n, None)
            } else {
                let c = name.chars().next().filter(|_| name.chars().count() == 1);
                let actual = typed
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned)
                    .or_else(|| {
                        c.map(|c| {
                            if mods & SHIFT != 0 {
                                c.to_uppercase().collect()
                            } else {
                                c.to_string()
                            }
                        })
                    })?;
                let (code, vk) = match c {
                    Some(c) if c.is_ascii_alphabetic() => (
                        format!("Key{}", c.to_ascii_uppercase()),
                        c.to_ascii_uppercase() as i32,
                    ),
                    Some(c) if c.is_ascii_digit() => (format!("Digit{c}"), c as i32),
                    _ => (String::new(), 0),
                };
                (
                    if plain {
                        actual.clone()
                    } else {
                        name.to_string()
                    },
                    code,
                    vk,
                    plain.then_some(actual),
                )
            }
        }
    };
    let mut down = json!({"type": if text.is_some() {"keyDown"} else {"rawKeyDown"},
        "key":key,"code":code,"windowsVirtualKeyCode":vk,"modifiers":mods,"autoRepeat":repeat});
    let up =
        json!({"type":"keyUp","key":key,"code":code,"windowsVirtualKeyCode":vk,"modifiers":mods});
    if let Some(text) = text {
        down["text"] = text.into();
    }
    if mods & !SHIFT == CTRL || mods & !SHIFT == CMD {
        let command = match name {
            "a" => Some("selectAll"),
            "c" => Some("copy"),
            "x" => Some("cut"),
            "z" if mods & SHIFT != 0 => Some("redo"),
            "z" => Some("undo"),
            "y" => Some("redo"),
            _ => None,
        };
        if let Some(command) = command {
            down["commands"] = json!([command]);
        }
    }
    Some([down, up])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adjacent_moves_and_wheels_are_combined_only_up_to_the_next_key_or_click() {
        let mut queue = Queue::default();
        let pointer = |x: f32, gesture| Input::Mouse {
            at: [x, 2.],
            gesture,
            button: Button::Left,
            modifiers: 0,
        };
        for n in 0..10_000 {
            queue.push(pointer(n as f32, Gesture::Move));
        }
        queue.push(pointer(8., Gesture::Press(2)));
        queue.push(pointer(9., Gesture::Wheel([0., 2.])));
        queue.push(pointer(10., Gesture::Wheel([-1., 3.])));
        queue.push(Input::Key {
            key: "enter".into(),
            typed: None,
            modifiers: 0,
            repeat: false,
        });
        queue.push(pointer(11., Gesture::Wheel([1., 2.])));
        queue.push(pointer(12., Gesture::Release(2)));
        assert_eq!(queue.pending.len(), 6);
        assert_eq!(queue.pending[0], pointer(9999., Gesture::Move));
        assert_eq!(queue.pending[1], pointer(8., Gesture::Press(2)));
        assert_eq!(queue.pending[2], pointer(10., Gesture::Wheel([-1., 5.])));
        assert!(matches!(queue.pending[3], Input::Key { .. }));
        assert_eq!(queue.pending[4], pointer(11., Gesture::Wheel([1., 2.])));
        assert!(!queue.overflow);
    }

    #[test]
    fn a_stalled_tab_has_a_byte_limit_and_an_older_resize_cannot_unpark_it() {
        let mut queue = Queue::default();
        let paste = || Input::Paste("x".repeat(MAX_BYTES / 2));
        queue.push(paste());
        queue.push(Input::Resize {
            width: 40,
            height: 20,
            scale: 1.,
        });
        queue.push(Input::Pause);
        assert!(queue.take(true, false).is_none());
        assert_eq!(queue.take(true, true), Some(Input::Pause));
        assert!(queue.empty());
        assert_eq!(queue.bytes, 0);
        queue.push(paste());
        queue.push(paste());
        assert!(!queue.overflow);
        drop(queue.take(false, false));
        queue.push(paste());
        queue.push(Input::Paste("!".into()));
        assert!(queue.overflow);
        assert_eq!(queue.pending.len(), 2);
    }

    #[test]
    fn keyboard_keeps_typed_text_and_physical_shortcuts_separate() {
        let [down, up] = key("a", Some("Ф"), SHIFT, false).unwrap();
        assert_eq!(down["text"], "Ф");
        assert_eq!(up["code"], "KeyA");
        let [down, _] = key("c", Some("с"), CTRL, false).unwrap();
        assert!(down.get("text").is_none());
        assert_eq!(down["commands"], json!(["copy"]));
        assert_eq!(
            key("f12", None, 0, false).unwrap()[0]["windowsVirtualKeyCode"],
            123
        );
        assert_eq!(
            mouse([20., 30.], Gesture::Release(2), Button::Right, 0)["buttons"],
            0
        );
    }
}
