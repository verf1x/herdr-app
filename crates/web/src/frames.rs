//! The non-native view. No browser object, file read or image decoder runs
//! on the window thread. Only this end may construct a main-thread Event.

use crate::{Event, Page, View};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Button {
    #[default]
    None,
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Gesture {
    Press(u32),
    Release(u32),
    Move,
    Wheel([f32; 2]),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Resize {
        width: u32,
        height: u32,
        scale: f32,
    },
    Mouse {
        at: [f32; 2],
        gesture: Gesture,
        button: Button,
        modifiers: u8,
    },
    Key {
        key: String,
        typed: Option<String>,
        modifiers: u8,
        repeat: bool,
    },
    Paste(String),
    Reload,
    Dark(bool),
    Pause,
    Dialog(u64, Option<String>),
    Files(u64, Option<Vec<PathBuf>>),
}

pub const ALT: u8 = 1;
pub const CTRL: u8 = 2;
pub const CMD: u8 = 4;
pub const SHIFT: u8 = 8;

pub enum Update {
    Page(Event),
    /// Pixels are in the order GPUI uploads to the atlas, blue first.
    Picture(image::RgbaImage),
    Cursor(String),
    Copy(String),
}

pub type Delivery = Box<dyn FnOnce() -> Update + Send>;

#[derive(Clone)]
pub struct Frames {
    pub(crate) changes: async_channel::Receiver<Delivery>,
    pub(crate) send: Arc<dyn Fn(Input) + Send + Sync>,
}

impl Frames {
    /// A frame producer may also be a test double.
    pub fn new(
        changes: async_channel::Receiver<Delivery>,
        send: impl Fn(Input) + Send + Sync + 'static,
    ) -> Self {
        Self {
            changes,
            send: Arc::new(send),
        }
    }

    pub fn input(&self, input: Input) {
        (self.send)(input);
    }

    pub async fn next(&self) -> Option<Update> {
        self.changes.recv().await.ok().map(|read| read())
    }
}

impl Page for Frames {
    fn view(&self) -> View {
        View::Frames(self.clone())
    }

    fn reload(&self) {
        self.input(Input::Reload)
    }

    fn dress(&self, dark: bool) {
        self.input(Input::Dark(dark))
    }

    // Resize includes the screen density and the logical zoom together.
    fn zoom(&self, _: f32) {}

    fn pause(&self) {
        self.input(Input::Pause)
    }
}
