//! The native window without a mod runtime.
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

fn main() {
    if let Err(e) = desk::launch(feed::icons::Icons, ()) {
        eprintln!("herdr-native: {e:#}");
        std::process::exit(1);
    }
}
