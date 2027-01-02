//! The window. [`Desk`] is all it knows, without a pixel; [`Model`] keeps it in
//! step with the engine; the rest draws it.

mod agent_profile;
mod card;
mod changes;
mod choices;
mod commands;
mod composer;
mod desk;
mod diffs;
mod files;
mod find;
mod give;
mod guest;
mod hints;
mod launch;
pub use client::wsl::current as wsl;

#[cfg(windows)]
pub fn window_control(profile: &std::path::Path, kit: bool) -> anyhow::Result<std::path::PathBuf> {
    client::Home::window_control(profile, kit)
}
pub use guest::{AgentTerminal, Console, Guest, Launch, Mount, PanelKeys, Visit, guests};
pub use launch::{Host, engine_path, launch};
mod jot;
mod keys;
mod limits;
mod list;
pub mod menu;
mod model;
mod notes;
mod notices;
pub use notices::Notice;
mod offer;
pub mod over;
mod panel;
mod pasted;
mod pill;
mod ports;
mod profile;
mod projects;
pub use profile::{preferences, prepare_profile, prepare_with_projects};
pub mod remote;
mod rename;
mod seek;
mod shape;
mod sheet;
mod shell;
mod side;
mod start;
mod storage;
mod transfer;
mod tray;
mod tune;
mod updates;
pub use updates::UpdateReply;
mod walk;
mod words;
mod worktrees;
pub use worktrees::actions::install_worktree_guard;

pub use composer::Composer;
pub use desk::*;
pub use files::{Browser, preview_slots, time_file_work};
pub use keys::{claimed as window_key, install as keys, tab_key};
pub use list::{Keep, Line, Part};
pub use model::{ChatAlert, DraftTarget, Happened, Model, Open, ReturnConsole, TerminalAgent};
pub use notes::{Note, Notes};
pub use panel::{Panel, Tab};
pub use shape::{Shape, ready};
pub use shell::{ConsoleKey, DRAWN, NextThread, PreviousThread, Quit, Shell, SplitPane};
pub use talk::wire::VERSION as WIRE;
pub use talk::{Status as AgentStatus, TerminalProbe};
