//! A page of this disk that lives inside the window: it can be scrolled, pressed
//! and typed into. The browser engine of the system draws it in a process of its
//! own; the window only gives it a place. It knows nothing of the window's look:
//! what it has to say or to ask goes out as an [`Event`].
//!
//! WebKit provides a view on macOS. The other desktops receive frames.

pub mod frames;

#[cfg(target_os = "macos")]
mod webkit;

#[cfg(any(not(target_os = "macos"), feature = "chromium"))]
pub mod chromium;

use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::rc::Rc;

/// What is to be opened.
#[derive(Clone, Debug)]
pub struct Want {
    pub path: PathBuf,
    /// Just the query and fragment of an HTML link. Never part of the authority or path.
    pub suffix: String,
    /// The page may read what lies in this folder, and nothing else of the disk.
    pub root: PathBuf,
    /// Its colours, when it has them for both.
    pub dark: bool,
    pub downloads: PathBuf,
    /// What it writes down for itself is there the next time.
    pub keeps: bool,
    /// It is a player this app wrote, and says when it can't play.
    pub plays: bool,
}

/// A native context click. Offsets are fractions of the view at the press.
/// Separate the address of a loaded image from the link that surrounds it.
#[derive(Clone, Debug, Default)]
pub struct Hit {
    pub position: [f32; 2],
    pub selected: String,
    pub link: String,
    pub media: String,
    pub image: bool,
    pub frame: Option<std::time::Duration>,
    /// Base64 of PNG pixels from the current page. Decode only on demand.
    pub pixels: Option<std::sync::Arc<str>>,
}

#[derive(Debug)]
pub enum Event {
    Menu(Rc<Hit>),
    /// A page's own copy button, after a user gesture in its main frame.
    Copy(String),
    Movie(u32, u32),
    /// There is something to see.
    Shown,
    Title(String),
    Loading(bool),
    /// The person pressed what leads out of the page.
    Link(String),
    Asks(Question),
    /// A field for files was pressed. Without an answer nothing is chosen.
    Chooses {
        many: bool,
        folders: bool,
        answer: Answer<Vec<PathBuf>>,
    },
    /// The person chose an explicit download link to a file on disk.
    Download {
        path: PathBuf,
        suggested: String,
    },
    Saved(PathBuf),
    NotSaved(String),
    Fails(Fail),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fail {
    NoBrowser,
    Gone,
    Other(String),
    /// Its process ended, and once more right after it was started anew.
    Closed,
    /// The film is not one the browser can play.
    Mute,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    Alert,
    Confirm,
    /// With the words that stand in the field at first.
    Prompt(String),
}

/// The page stands still until it is answered.
#[derive(Debug)]
pub struct Question {
    pub kind: Asked,
    pub words: String,
    pub answer: Answer<String>,
}

/// It is given once; one that is let go says no.
pub struct Answer<T>(Option<Box<dyn FnOnce(Option<T>)>>);

impl<T> Answer<T> {
    pub fn new(take: impl FnOnce(Option<T>) + 'static) -> Self {
        Self(Some(Box::new(take)))
    }

    pub fn give(mut self, what: T) {
        if let Some(take) = self.0.take() {
            take(Some(what));
        }
    }
}

impl<T> Drop for Answer<T> {
    fn drop(&mut self) {
        if let Some(take) = self.0.take() {
            take(None);
        }
    }
}

impl<T> std::fmt::Debug for Answer<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Answer")
    }
}

pub enum View {
    Native(NonNull<c_void>),
    Frames(frames::Frames),
}

/// Lives as long as it is held. Everything of it belongs to the main thread.
pub trait Page {
    /// Let go of the view before dropping the page.
    fn view(&self) -> View;
    /// Loads it from the disk once more; it stays where it was scrolled to.
    fn reload(&self);
    fn dress(&self, dark: bool);
    /// The app draws a logical point at this many system points.
    fn zoom(&self, factor: f32);
    /// What plays in it stands still.
    fn pause(&self);
}

/// Native views call `tell` on the main thread. Frame views deliver events via `Frames::next`.
/// None: this system has nothing to draw a page with.
pub fn open(want: Want, tell: Rc<dyn Fn(Event)>) -> Option<Box<dyn Page>> {
    // Navigation always starts with a local, resolved file. A URL may
    // contribute a query or a fragment, never a new base or read grant.
    if !want.path.is_absolute() || !want.root.is_absolute() {
        return None;
    }
    #[cfg(target_os = "macos")]
    return webkit::open(want, tell);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = tell;
        chromium::open(want)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn a_question_is_answered_once_and_no_is_the_answer_of_silence() {
        let heard = Rc::new(RefCell::new(vec![]));
        let answer = || {
            let heard = heard.clone();
            Answer::new(move |said: Option<&str>| heard.borrow_mut().push(said))
        };
        answer().give("tea");
        drop(answer());
        assert_eq!(*heard.borrow(), [Some("tea"), None]);
    }
}
