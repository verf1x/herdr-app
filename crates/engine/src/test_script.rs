//! Scripts the tests run.
use std::path::Path;
use std::process::Command;

/// A child writes it. A program that a parallel test is starting would keep
/// our own handle open, and Linux runs no file that is open for writing.
pub fn write(path: &Path, body: &str) {
    let write = "printf %s \"$2\" > \"$1\" && chmod 700 \"$1\"";
    let mut writer = Command::new("/bin/sh");
    writer.args(["-c", write, "sh"]).arg(path).arg(body);
    assert!(writer.status().unwrap().success());
}
