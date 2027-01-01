//! The native window without a mod runtime.
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

fn main() {
    // The updater probes a staged binary before it can replace the active one.
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() == Some("--native".as_ref())
        && args.next().as_deref() == Some("--check".as_ref())
    {
        let wire = talk::wire::VERSION.to_string();
        if args.next().as_deref() != Some(wire.as_ref()) || args.next().is_some() {
            std::process::exit(1);
        }
        return;
    }
    if let Err(e) = desk::launch(feed::icons::Icons, ()) {
        eprintln!("herdr-native: {e:#}");
        std::process::exit(1);
    }
}
