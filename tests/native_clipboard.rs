//! Use the same GPUI clipboard reader as the composer. AppKit requires the
//! main thread. A normal test run must never even open the user's pasteboard.
use gpui::ClipboardEntry;
use std::env;
use std::fs;
#[cfg(not(target_os = "macos"))]
use std::path::Path;
use std::path::PathBuf;

#[cfg(windows)]
#[path = "native_clipboard/transfer.rs"]
mod transfer;

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn main() {
    let Ok(suite) = env::var("HERDR_NATIVE_CLIPBOARD") else {
        return;
    };
    #[cfg(any(windows, target_os = "macos"))]
    {
        assert_eq!(suite, "github-hosted");
        assert_eq!(env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
        assert_eq!(
            env::var("RUNNER_ENVIRONMENT").as_deref(),
            Ok("github-hosted")
        );
        assert_eq!(
            env::var("RUNNER_OS").as_deref(),
            Ok(if cfg!(windows) { "Windows" } else { "macOS" })
        );
    }
    #[cfg(target_os = "linux")]
    {
        assert!(matches!(suite.as_str(), "xvfb" | "wayland"));
        assert!(Path::new("/.dockerenv").is_file());
        assert_eq!(env::current_exe().unwrap(), Path::new("/native/clipboard"));
        assert_eq!(env::var("DISPLAY").as_deref(), Ok(":93"));
        if suite == "wayland" {
            assert_eq!(env::var("WAYLAND_DISPLAY").as_deref(), Ok("wayland-native"));
            assert_eq!(env::var("XDG_RUNTIME_DIR").as_deref(), Ok("/tmp/session"));
        } else {
            assert!(env::var_os("WAYLAND_DISPLAY").is_none());
        }
    }
    assert!(env::var("HC_SESSION").is_ok_and(|s| s.starts_with("test-clipboard-")));
    #[cfg(windows)]
    let transfer = transfer::directory().unwrap();
    #[cfg(not(windows))]
    let transfer: Option<PathBuf> = None;
    let root = transfer
        .clone()
        .unwrap_or_else(|| env::temp_dir().join(format!("shop clipboard {}", std::process::id())));
    // create_dir fails if even an empty directory or a link exists. In the
    // WSL job the enclosing scratch owner removes it after the second test.
    fs::create_dir(&root).unwrap();
    let _scratch = transfer.is_none().then(|| Scratch(root.clone()));
    let list = [root.join("Shop tools.txt"), root.join("Чай с мятой.png")];
    fs::write(&list[0], b"shop").unwrap();
    let pixel = image::Rgb([17u8, 193, 81]);
    image::RgbImage::from_pixel(4, 3, pixel)
        .save(&list[1])
        .unwrap();
    let platform = gpui_platform::current_platform(!cfg!(target_os = "linux"));
    #[cfg(target_os = "linux")]
    {
        if suite == "wayland" {
            return wayland(platform, list, pixel);
        }
        // The Linux platform attaches the display at the start of run.
        // Queue quit on its first dispatch, after the loop resets its signal.
        let current = platform.clone();
        platform.run(Box::new(move || {
            check(&*current, &list, pixel);
            current
                .foreground_executor()
                .spawn(async move { current.quit() })
                .detach();
        }));
    }
    #[cfg(not(target_os = "linux"))]
    check(&*platform, &list, pixel);
}

fn check(platform: &dyn gpui::Platform, list: &[PathBuf; 2], pixel: image::Rgb<u8>) {
    let appearance = platform.window_appearance();
    for picture in [false, true] {
        publish(list, picture);
        let item = platform.read_from_clipboard().expect(if picture {
            "native clipboard returned no bitmap"
        } else {
            "native clipboard returned no file list"
        });
        verify(item, list, picture, pixel);
    }
    assert_eq!(appearance, platform.window_appearance());
    println!("Native system appearance, Unicode file list and clipboard bitmap passed");
}

fn verify(item: gpui::ClipboardItem, list: &[PathBuf; 2], picture: bool, pixel: image::Rgb<u8>) {
    // On failure report only the kind. Never print pasteboard contents.
    if picture {
        let image = item
            .entries
            .iter()
            .find_map(|e| match e {
                ClipboardEntry::Image(i) => image::load_from_memory(&i.bytes).ok(),
                _ => None,
            })
            .expect("missing or undecodable clipboard bitmap")
            .into_rgb8();
        assert!(
            image.dimensions() == (4, 3) && *image.get_pixel(1, 1) == pixel,
            "unexpected clipboard image"
        );
        #[cfg(windows)]
        if let Some(dir) = transfer::directory().unwrap() {
            assert!(transfer::originals(&dir) == *list && image.pixels().all(|p| *p == pixel));
            let mut file = fs::File::create_new(dir.join(transfer::BITMAP)).unwrap();
            image.write_to(&mut file, image::ImageFormat::Png).unwrap();
        }
    } else {
        let paths = item.entries.iter().find_map(|e| match e {
            ClipboardEntry::ExternalPaths(p) if p.paths() == list => Some(p.paths()),
            _ => None,
        });
        assert!(paths.is_some(), "expected both file paths unchanged");
        #[cfg(windows)]
        if let Some(dir) = transfer::directory().unwrap() {
            assert!(transfer::originals(&dir) == *list);
            let file = fs::File::create_new(dir.join(transfer::LIST)).unwrap();
            serde_json::to_writer(file, &(transfer::distribution().unwrap(), paths.unwrap()))
                .unwrap();
        }
    }
}

// Wayland sends the offered MIME types to the focused surface only. Give it
// a real window and let GPUI dispatch the offers while the publisher runs.
#[cfg(target_os = "linux")]
fn wayland(platform: std::rc::Rc<dyn gpui::Platform>, list: [PathBuf; 2], pixel: image::Rgb<u8>) {
    use gpui::prelude::*;
    use std::{
        cell::Cell,
        rc::Rc,
        time::{Duration, Instant},
    };

    struct View;
    impl Render for View {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            gpui::div().size_full()
        }
    }
    let done = Rc::new(Cell::new(false));
    let ok = done.clone();
    gpui::Application::with_platform(platform).run(move |cx| {
        assert_eq!(cx.compositor_name(), "Wayland");
        cx.open_window(gpui::WindowOptions::default(), |_, cx| cx.new(|_| View))
            .expect("test window");
        cx.spawn(async move |cx| {
            for picture in [false, true] {
                let ready = Instant::now();
                while cx.update(|cx| cx.active_window().is_none()) {
                    assert!(
                        ready.elapsed() < Duration::from_secs(5),
                        "no keyboard focus"
                    );
                    cx.background_executor()
                        .timer(Duration::from_millis(25))
                        .await;
                }
                let paths = list.clone();
                cx.background_executor()
                    .spawn(async move { publish(&paths, picture) })
                    .await;
                let start = Instant::now();
                loop {
                    if let Some(item) = cx.update(|cx| cx.read_from_clipboard())
                        && item.entries.iter().any(|e| {
                            matches!(
                                (e, picture),
                                (ClipboardEntry::ExternalPaths(_), false)
                                    | (ClipboardEntry::Image(_), true)
                            )
                        })
                    {
                        verify(item, &list, picture, pixel);
                        break;
                    }
                    assert!(
                        start.elapsed() < Duration::from_secs(5),
                        "missing Wayland offer"
                    );
                    cx.background_executor()
                        .timer(Duration::from_millis(25))
                        .await;
                }
            }
            ok.set(true);
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    assert!(done.get());
    println!("Wayland Unicode file list and clipboard bitmap passed");
}

#[cfg(windows)]
fn publish(list: &[PathBuf; 2], picture: bool) {
    use std::process::Command;
    // Use the system's STA PowerShell without interpolating paths or
    // launching a login shell. Read the resulting CF_HDROP and DIB via GPUI.
    let shell = Path::new(&env::var_os("SystemRoot").unwrap())
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let script = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
if ($env:CLIP_KIND -eq 'picture') {
    $bmp = [Drawing.Bitmap]::FromFile($env:CLIP_PICTURE)
    try { [Windows.Forms.Clipboard]::SetImage($bmp) }
    finally { $bmp.Dispose() }
} else {
    $files = [Collections.Specialized.StringCollection]::new()
    $files.AddRange([string[]]@($env:CLIP_FILE, $env:CLIP_PICTURE))
    [Windows.Forms.Clipboard]::SetFileDropList($files)
}
"#;
    let output = Command::new(shell)
        .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", script])
        .env("CLIP_FILE", &list[0])
        .env("CLIP_PICTURE", &list[1])
        .env("CLIP_KIND", if picture { "picture" } else { "files" })
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "clipboard publisher exited {}",
        output.status
    );
}

#[cfg(target_os = "macos")]
fn publish(list: &[PathBuf; 2], picture: bool) {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypePNG};
    use objc2_foundation::{NSArray, NSData, NSString};
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    if picture {
        let png = NSData::with_bytes(&fs::read(&list[1]).unwrap());
        // SAFETY: the OS exports this pasteboard type constant.
        assert!(board.setData_forType(Some(&png), unsafe { NSPasteboardTypePNG }));
    } else {
        let names = list
            .each_ref()
            .map(|p| NSString::from_str(p.to_str().unwrap()));
        let files = NSArray::from_retained_slice(&names);
        // SAFETY: an array of absolute file name strings is the property
        // list for AppKit's filenames type, also used by GPUI's reader.
        #[allow(deprecated)]
        let ok =
            unsafe { board.setPropertyList_forType(&files, objc2_app_kit::NSFilenamesPboardType) };
        assert!(ok);
    }
}

#[cfg(target_os = "linux")]
fn publish(list: &[PathBuf; 2], picture: bool) {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let (kind, data) = if picture {
        ("image/png", fs::read(&list[1]).unwrap())
    } else {
        use std::fmt::Write as _;
        let mut lines = String::new();
        for path in list {
            lines.push_str("file://");
            for &byte in path.as_os_str().as_encoded_bytes() {
                if byte == b'/' {
                    lines.push('/');
                } else {
                    write!(&mut lines, "%{byte:02X}").unwrap();
                }
            }
            lines.push_str("\r\n");
        }
        ("text/uri-list", lines.into_bytes())
    };
    let mut publisher = if env::var_os("WAYLAND_DISPLAY").is_some() {
        let mut cmd = Command::new("wl-copy");
        cmd.args(["--type", kind]);
        cmd
    } else {
        let mut cmd = Command::new("xclip");
        cmd.args(["-selection", "clipboard", "-i", "-target", kind]);
        cmd
    };
    let mut child = publisher
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&data).unwrap();
    assert!(child.wait().unwrap().success());
}
