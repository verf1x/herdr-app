//! Explicit search through messages the person has sent in this engine.
//! Searching never starts an agent or reopens the source conversation.

use crate::Time;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Query {
    Search(String),
    Read(Key),
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub chat: String,
    pub place: usize,
    pub id: String,
    pub at: Time,
    /// The visible prefix may stay the same after an edit.
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hit {
    pub key: Key,
    pub preview: String,
    pub title: String,
    pub folder: String,
    pub agent: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Hits(Vec<Hit>),
    /// The exact words of one selected message, without files.
    Text(String),
    Unavailable,
}
