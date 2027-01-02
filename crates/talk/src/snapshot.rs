//! A local, read-only view. No live session keys travel with it.

use crate::{Time, wire::Row};
use serde::{Deserialize, Serialize};

pub const DIR: &str = "kit-view";
/// A missing copy must never turn a local search into a provider request.
pub const MARKER: &str = "kit-view-imported";
pub const INDEX: &str = "index.json";
pub const PREFIX: &str = "kit-view-";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Index {
    pub at: Time,
    pub selected: Option<String>,
    /// An opening time of zero means visible only in history.
    pub rows: Vec<Row>,
}

pub fn is_view(chat: &str) -> bool {
    chat.strip_prefix(PREFIX)
        .is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}
