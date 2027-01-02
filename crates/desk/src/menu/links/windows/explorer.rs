//! Shared with the hosted WSL probe, which also checks the Shell selection.
use std::process::Command;

/// Two arguments. WSL quotes an argument with a space as a whole, and Explorer
/// answers `"/select,C:\a b.txt"` with the Documents folder.
pub(super) fn selection(path: &str) -> Command {
    let mut command = Command::new("explorer.exe");
    command.args(["/select,", path]);
    command
}

/// Explorer can return 1 when it hands the selection to the existing shell.
/// Only this command uses that convention.
pub(super) fn dispatched(code: Option<i32>) -> bool {
    matches!(code, Some(0 | 1))
}
