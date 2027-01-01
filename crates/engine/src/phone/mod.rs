//! Projection shared by remote desktop sessions over SSH.
mod bridge;
pub use bridge::peer::serve as serve_desktop;
mod map;
mod pictures;
#[cfg(test)]
mod tests;
mod upload;

use crate::Home;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;
use talk::wire::{Call, News, Request, VERSION};
use uuid::Uuid;
