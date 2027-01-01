//! A private executable passed to Machine::probe. All arguments are data,
//! including the script that would normally run in Linux.
#[cfg(windows)]
mod console;

use std::io::{Read, Write};

fn main() {
    #[cfg(windows)]
    console::assert_hidden();

    assert_eq!(std::env::var("WSL_UTF8").as_deref(), Ok("1"));
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert_eq!(
        &args[..7],
        [
            "--distribution",
            "Shop Чай",
            "--cd",
            "/",
            "--exec",
            "/bin/sh",
            "-c"
        ]
    );
    assert_eq!(args[8], "herdr-native");
    // The test says how many calls wsl.exe refuses, or that Linux fails.
    let beside = |name| std::env::current_exe().unwrap().with_file_name(name);
    if let Ok(plan) = std::fs::read_to_string(beside("plan")) {
        let calls = std::fs::read(beside("calls")).unwrap_or_default().len() + 1;
        std::fs::write(beside("calls"), vec![b'.'; calls]).unwrap();
        if plan == "failed" {
            std::process::exit(1);
        }
        if calls <= plan.parse().unwrap() {
            println!("Element not found.");
            std::process::exit(-1);
        }
    }
    if args[9] == "codex" {
        assert_eq!(args.len(), 10);
        assert!(std::env::var("WSLENV").unwrap_or_default().is_empty());
        std::io::stdout().write_all(
            "Shop Чай\0/home/shop\0/bin/sh\0/usr/bin:/bin\0[automount]\nroot=/vol\0codex\0/usr/bin/codex\0".as_bytes(),
        ).unwrap();
        return;
    }
    assert_eq!(std::env::var("WSLENV").as_deref(), Ok("SHOP_MODE"));
    assert_eq!(std::env::var("SHOP_MODE").as_deref(), Ok("tea shop"));
    assert_eq!(
        &args[9..],
        [
            "Shop Чай",
            "/vol/d/Shop tools/Чай",
            "/usr/bin:/bin",
            "D:/Shop tools/Чай",
            "-",
            "/usr/bin/codex",
            "app-server",
            "a & b \"Shop\" $HOME",
            "C:\\a b\\"
        ]
    );
    let mut data = String::new();
    std::io::stdin().read_to_string(&mut data).unwrap();
    assert_eq!(data, "shop\n");
    std::io::stdout().write_all("Чай\n".as_bytes()).unwrap();
}
