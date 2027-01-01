//! Used only when the window received no clipboard offer. WSLg may not
//! carry a Windows file drop or bitmap, even when text works normally.
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub(crate) enum Paste {
    Files(Vec<PathBuf>),
    Picture(Vec<u8>),
}

const LIMIT: u64 = 32 * 1024 * 1024;
pub(super) const WAIT: Duration = Duration::from_secs(3);

// No path or clipboard contents are interpolated into a command. File names
// are UTF-8 JSON. Pictures have their own binary PNG signature.
const HOST: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$c = [System.Windows.Forms.Clipboard]
if ($c::ContainsFileDropList()) {
  [Console]::Write((ConvertTo-Json -Compress -InputObject @($c::GetFileDropList())))
} elseif ($c::ContainsImage()) {
  $i = $c::GetImage()
  try { $i.Save([Console]::OpenStandardOutput(), [Drawing.Imaging.ImageFormat]::Png) }
  finally { $i.Dispose() }
}
"#;

pub(crate) fn take(wsl: bool, wayland: bool) -> Option<Paste> {
    let mut cmd = program(wsl, wayland);
    let bytes = read(&mut cmd, WAIT)?;
    decode(bytes, wsl)
}

fn program(wsl: bool, wayland: bool) -> Command {
    if wsl {
        let mut cmd = Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-STA", "-Command", HOST]);
        cmd
    } else if wayland {
        let mut cmd = Command::new("wl-paste");
        cmd.args(["--no-newline", "--type", "image/png"]);
        cmd
    } else {
        let mut cmd = Command::new("xclip");
        cmd.args(["-selection", "clipboard", "-t", "image/png", "-o"]);
        cmd
    }
}

fn decode(bytes: Vec<u8>, wsl: bool) -> Option<Paste> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(Paste::Picture(bytes));
    }
    if !wsl {
        return None;
    }
    let files: Vec<PathBuf> = serde_json::from_slice(&bytes).ok()?;
    if files.is_empty()
        || files
            .iter()
            .any(|f| f.as_os_str().is_empty() || f.to_string_lossy().contains('\0'))
    {
        return None;
    }
    Some(Paste::Files(files))
}

pub(super) fn read(command: &mut Command, limit: Duration) -> Option<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut pipe = child.stdout.take()?.take(LIMIT + 1);
    let (to, from) = std::sync::mpsc::sync_channel(1);
    let start = Instant::now();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let data = pipe.read_to_end(&mut bytes).ok().map(|_| bytes);
        let _ = to.send(data);
    });
    let bytes = from
        .recv_timeout(limit)
        .ok()
        .flatten()
        .filter(|v| v.len() as u64 <= LIMIT);
    loop {
        match child.try_wait() {
            Ok(Some(exit)) => return if exit.success() { bytes } else { None },
            Ok(None) if bytes.is_some() && start.elapsed() < limit => {
                std::thread::sleep(Duration::from_millis(5))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn host_drop_lists_are_data_and_only_png_can_be_a_bitmap() {
        let data =
            serde_json::to_vec(&[r"C:\Shop\Чай с мятой.png", r"\\wsl$\Site\work\shop"]).unwrap();
        assert!(decode(data.clone(), false).is_none());
        let Some(Paste::Files(paths)) = decode(data, true) else {
            panic!()
        };
        assert_eq!(paths[0], PathBuf::from(r"C:\Shop\Чай с мятой.png"));
        assert_eq!(paths.len(), 2);
        for bad in ["", "[]", r#"[""]"#, "invalid"] {
            assert!(decode(bad.as_bytes().to_vec(), true).is_none())
        }
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(4, 3)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        for wsl in [false, true] {
            let Some(Paste::Picture(bytes)) = decode(png.get_ref().clone(), wsl) else {
                panic!()
            };
            assert_eq!(bytes, *png.get_ref());
        }
    }
    #[test]
    fn the_clipboard_reader_is_bounded_and_never_uses_a_login_profile() {
        for (wsl, wl, tool, argument) in [
            (true, true, "powershell.exe", "-NoProfile"),
            (false, true, "wl-paste", "image/png"),
            (false, false, "xclip", "image/png"),
        ] {
            let cmd = program(wsl, wl);
            assert_eq!(cmd.get_program(), tool);
            assert!(cmd.get_args().any(|a| a == argument));
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_stalled_clipboard_reader_is_reaped_on_timeout() {
        let mut sh = Command::new("/bin/sh");
        sh.args(["-c", "printf '%s' '[\"shop\"]'"]);
        assert_eq!(read(&mut sh, WAIT).unwrap(), br#"["shop"]"#);
        let mut quiet = Command::new("/bin/sleep");
        quiet.arg("30");
        let before = Instant::now();
        assert!(read(&mut quiet, Duration::from_millis(20)).is_none());
        assert!(before.elapsed() < Duration::from_secs(2));
    }
}
