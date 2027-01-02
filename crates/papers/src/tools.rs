//! Programs that are not a part of this one: those of macOS and ffmpeg. Each may
//! be missing, take too long or fail, and then something else is tried or said.

use crate::preview::made;
use crate::{Film, Why};
use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

mod movie;
pub use movie::playable;

fn deadline(name: &str, args: &[&OsStr]) -> Duration {
    Duration::from_secs(match name {
        "afinfo" => 5,
        "ffprobe" => 10,
        "ffmpeg" if args.contains(&OsStr::new("-ss")) => 40,
        _ => 20,
    })
}

fn unsupported(why: Why) -> Why {
    if why == Why::Long { why } else { Why::Nothing }
}

/// An app that was not started from a terminal does not see where Homebrew puts them.
#[cfg(not(windows))]
pub(crate) fn tool(name: &str) -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let more = ["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from);
    let mut all = std::env::split_paths(&path).chain(more);
    let found = all.find_map(|f| Some(f.join(name)).filter(|p| p.is_file()));
    found.unwrap_or(name.into())
}

#[cfg(windows)]
pub(crate) fn tool(name: &str) -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    executable(std::env::split_paths(&path), name).unwrap_or_default()
}

#[cfg(windows)]
fn executable(mut folders: impl Iterator<Item = PathBuf>, name: &str) -> Option<PathBuf> {
    // A project may itself contain ffmpeg or a batch script with this name.
    // A media preview must never run a program from the working directory.
    let name = format!("{name}.exe");
    folders.find_map(|dir| {
        let path = dir.join(&name);
        (dir.is_absolute() && path.is_file()).then_some(path)
    })
}

/// Runs a program and hears it line by line.
pub fn lines(name: &str, args: &[&OsStr], hear: impl FnMut(&str)) -> Result<(), Why> {
    bounded(name, args, deadline(name, args), hear)
}

fn bounded(name: &str, args: &[&OsStr], wait: Duration, hear: impl FnMut(&str)) -> Result<(), Why> {
    with_input(name, args, wait, Stdio::null(), hear)
}

fn with_input(
    name: &str,
    args: &[&OsStr],
    wait: Duration,
    input: Stdio,
    mut hear: impl FnMut(&str),
) -> Result<(), Why> {
    let path = tool(name);
    if path.as_os_str().is_empty() {
        return Err(Why::Nothing);
    }
    let mut program = Command::new(path);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // A converter may run a helper that inherits the same output pipe.
        program.process_group(0);
    }
    program.args(args).stdin(input);
    program.stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    let child = client::job::spawn(&mut program);
    #[cfg(not(windows))]
    let child = program.spawn();
    let mut child = child.map_err(|e| match e.kind() {
        ErrorKind::NotFound => Why::Nothing,
        _ => e.into(),
    })?;
    let out = child.stdout.take();
    let child = Arc::new(Mutex::new(Some(child)));
    let (done, ends) = mpsc::channel::<()>();
    let late = std::thread::spawn({
        let child = child.clone();
        move || {
            if ends.recv_timeout(wait) != Err(mpsc::RecvTimeoutError::Timeout) {
                return false;
            }
            let mut slot = child.lock().expect("a program");
            let Some(process) = slot.as_mut() else {
                return false;
            };
            #[cfg(unix)]
            {
                // SAFETY: this is our own new process group. Its leader has
                // not been reaped while the worker holds this lock.
                let pid = process.id() as i32;
                if pid > 1 {
                    unsafe {
                        libc::kill(-pid, libc::SIGKILL);
                    }
                }
            }
            let _ = process.kill();
            true
        }
    });
    let mut out = BufReader::new(out.expect("piped"));
    let mut line = vec![];
    while let Ok(1..) = out.read_until(b'\n', &mut line) {
        hear(String::from_utf8_lossy(&line).trim_end_matches(['\n', '\r']));
        line.clear();
    }
    let ended = loop {
        // Not held while it is waited for: it may have to be ended.
        let mut slot = child.lock().expect("a program");
        if let Some(ended) = slot.as_mut().expect("our child").try_wait()? {
            *slot = None;
            break ended;
        }
        drop(slot);
        std::thread::sleep(Duration::from_millis(2));
    };
    drop(done);
    if late.join().unwrap_or(false) {
        return Err(Why::Long);
    }
    match ended.success() {
        true => Ok(()),
        false => Err(Why::Damaged),
    }
}

fn run(name: &str, args: &[&OsStr]) -> Result<String, Why> {
    let mut all = String::new();
    lines(name, args, |line| {
        all += line;
        all.push('\n');
    })?;
    Ok(all)
}

/// `.doc`, `.rtf` and `.odt` written anew as `.docx`: macOS knows how.
pub fn anew(path: &Path, parts: &Path) -> Result<PathBuf, Why> {
    fs::metadata(path)?;
    if !cfg!(target_os = "macos") {
        return Err(Why::OnlyMac);
    }
    made(parts.join("as.docx"), |to| {
        let convert = ["-convert", "docx", "-output"].map(OsStr::new);
        let args = [&convert[..], &[to.as_ref(), path.as_ref()]].concat();
        lines("textutil", &args, |_| ())
    })
}

/// A picture in a format the window does not know, made one it does.
pub fn familiar(path: &Path, parts: &Path) -> Result<PathBuf, Why> {
    fs::metadata(path)?;
    made(parts.join("as.png"), |to| {
        let format = ["-s", "format", "png"].map(OsStr::new);
        let args = [&format[..], &[path.as_ref(), "--out".as_ref(), to.as_ref()]].concat();
        // It says that all went well, too, when it wrote nothing.
        if cfg!(target_os = "macos") {
            match lines("sips", &args, |_| ()) {
                Ok(()) if to.is_file() => return Ok(()),
                Err(Why::Long) => return Err(Why::Long),
                _ => (),
            }
        }
        let from = ["-v", "error", "-i"].map(OsStr::new);
        let one = ["-frames:v", "1", "-y"].map(OsStr::new);
        let args = [&from[..], &[path.as_ref()], &one[..], &[to.as_ref()]].concat();
        lines("ffmpeg", &args, |_| ()).map_err(unsupported)?;
        if to.is_file() {
            Ok(())
        } else {
            Err(Why::Nothing)
        }
    })
}

/// What Quick Look of macOS shows of a file: its first page, or what is in it.
pub fn quick(path: &Path, parts: &Path) -> Result<PathBuf, Why> {
    fs::metadata(path)?;
    let to = parts.join("quick.png");
    if !cfg!(target_os = "macos") && !to.is_file() {
        return Err(Why::Nothing);
    }
    made(to, |part| {
        let look = ["-t", "-s", "1600", "-o"].map(OsStr::new);
        let folder = part.parent().ok_or(Why::Nothing)?;
        let args = [&look[..], &[folder.as_os_str(), path.as_os_str()]].concat();
        lines("qlmanage", &args, |_| ()).map_err(unsupported)?;
        // Quick Look uses the source name. Keep only a known cache name.
        let mut name = path.file_name().ok_or(Why::Nothing)?.to_owned();
        name.push(".png");
        let made = folder.join(name);
        if made != part && made.is_file() {
            fs::rename(made, part)?;
        }
        if part.is_file() {
            Ok(())
        } else {
            Err(Why::Nothing)
        }
    })
}

/// One original-size frame at the presentation timestamp of a press.
/// Seek as in KirillSachkov/herdr-kit@0fe9b6676509f299e2064c234807dfd3fac2f44e
/// (src/view.rs, MIT, see licenses/herdr-kit-MIT.txt). The destination is
/// private and single use. A second click cannot read an incomplete PNG.
pub fn frame(path: &Path, at: Duration) -> Result<Vec<u8>, Why> {
    if !path.is_absolute() || crate::kind(path) != Some(crate::Kind::Video) || !path.is_file() {
        return Err(Why::Gone);
    }
    let dir = tempfile::tempdir()?;
    let out = dir.path().join("frame.png");
    let instant = format!("{:.6}", at.as_secs_f64());
    let start = [
        "-nostdin",
        "-v",
        "error",
        // Preserve the keyframe and the negative timestamps leading
        // up to the press. Accurate seek discards the frame on screen
        // when a paused player reports a time between two frames.
        "-noaccurate_seek",
        "-ss",
        &instant,
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        movie::FORMATS,
        "-max_pixels",
        "24000000",
        "-i",
    ]
    .map(OsStr::new);
    let frame = [
        "-map",
        "0:v:0",
        // Output time zero takes the last presentation at or before it.
        // Clone the final frame once so the exact end still has pixels.
        "-vf",
        "tpad=stop_mode=clone:stop=1,fps=1:start_time=0:round=up:eof_action=pass",
        "-frames:v",
        "1",
        "-an",
        "-threads",
        "1",
        "-fs",
        "67108864",
    ]
    .map(OsStr::new);
    let args = [
        &start[..],
        &[path.as_os_str()],
        &frame[..],
        &[out.as_os_str()],
    ]
    .concat();
    lines("ffmpeg", &args, |_| {})?;
    if fs::metadata(&out).map_err(|_| Why::Damaged)?.len() > 64 << 20 {
        return Err(Why::Damaged);
    }
    let data = fs::read(out)?;
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") || !data.ends_with(b"IEND\xaeB`\x82") {
        return Err(Why::Damaged);
    }
    Ok(data)
}

/// Frames of a film, for where it can't be played.
pub fn film(path: &Path, parts: &Path) -> Result<Film, Why> {
    // No supported movie can contain a frame in fewer than eight bytes.
    // Quick Look can otherwise wait for its full timeout on a torn header.
    if fs::metadata(path)?.len() < 8 {
        return Err(Why::Nothing);
    }
    let seconds = seconds(path);
    // The first one may be black: a moment later there is something to see.
    let at = seconds.map_or(0., |s| (s * 0.1).min(3.));
    let large = Some((at, "scale='min(1600,iw)':-2".to_owned()));
    let sheet = seconds.filter(|s| *s >= 4.).map(|s| {
        let look = "scale=480:-2,tile=3x4:padding=6:color=black@0";
        (0., format!("fps={:.6},{look}", 12. / s))
    });
    let shot = |name: &str, how: Option<(f64, String)>| -> Result<Option<PathBuf>, Why> {
        let Some((at, look)) = how else {
            return Ok(None);
        };
        let made = made(parts.join(name), |to| {
            let at = format!("{at:.2}");
            let from = [
                "-nostdin",
                "-v",
                "error",
                "-ss",
                &at,
                "-protocol_whitelist",
                "file",
                "-format_whitelist",
                movie::FORMATS,
                "-max_pixels",
                "24000000",
                "-i",
            ]
            .map(OsStr::new);
            let one = ["-vf", &look, "-frames:v", "1", "-an", "-y"].map(OsStr::new);
            let args = [&from[..], &[path.as_ref()], &one[..], &[to.as_ref()]].concat();
            lines("ffmpeg", &args, |_| ())?;
            // It says that all went well, too, when there was no such frame.
            fs::metadata(to).map(|_| ()).map_err(|_| Why::Damaged)
        });
        match made {
            Err(Why::Long) => Err(Why::Long),
            other => Ok(other.ok()),
        }
    };
    let shots = [shot("film.png", large)?, shot("sheet.png", sheet)?];
    let mut shots: Vec<_> = shots.into_iter().flatten().collect();
    if shots.is_empty() {
        match quick(path, parts) {
            Err(Why::Long) => return Err(Why::Long),
            other => shots = other.into_iter().collect(),
        }
    }
    match shots.is_empty() {
        true => Err(Why::Nothing),
        false => Ok(Film { shots, seconds }),
    }
}

/// A page with nothing but a player for this film. It says by itself when the
/// browser can't show it.
pub fn player(path: &Path, parts: &Path) -> Result<PathBuf, Why> {
    use std::fmt::Write;
    fs::metadata(path)?;
    #[cfg(windows)]
    let path = client::place::wire(path);
    #[cfg(not(windows))]
    let path = path.to_string_lossy();
    let drive = cfg!(windows) && path.as_bytes().get(1..3).is_some_and(|rest| rest == b":/");
    let mut url = String::from(if drive {
        "file:///"
    } else if cfg!(windows) && path.starts_with("//") {
        "file:"
    } else {
        "file://"
    });
    for (index, byte) in path.bytes().enumerate() {
        match byte {
            b':' if drive && index == 1 => url.push(':'),
            b'/' | b'-' | b'.' | b'_' | b'~' | b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' => {
                url.push(byte as char);
            }
            _ => write!(url, "%{byte:02X}").expect("a string takes all"),
        }
    }
    made(parts.join("player.html"), |to| {
        let page = include_str!("player.html").replace("FILM", &url);
        fs::write(to, page)?;
        Ok(())
    })
}

/// How long a sound or a film is.
pub fn seconds(path: &Path) -> Option<f64> {
    let ask = [
        "-v",
        "error",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        if crate::kind(path) == Some(crate::Kind::Video) {
            movie::FORMATS
        } else {
            "mp3,wav,mov,mp4,m4a,3gp,3g2,mj2,aac,flac,ogg,aiff"
        },
        "-show_entries",
        "format=duration",
        "-of",
        "csv=p=0",
    ];
    let args = [&ask.map(OsStr::new)[..], &[path.as_ref()]].concat();
    let told = run("ffprobe", &args).ok();
    let long = told.and_then(|t| t.trim().parse().ok());
    let long = long.or_else(|| {
        let told = run("afinfo", &[path.as_ref()]).ok()?;
        let line = told
            .lines()
            .find_map(|l| l.trim().strip_prefix("estimated duration:"))?;
        line.trim().trim_end_matches("sec").trim().parse().ok()
    });
    long.filter(|s: &f64| s.is_finite() && *s >= 0.)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_commands_have_individual_time_limits() {
        let seconds = |name, args: &[&OsStr]| deadline(name, args).as_secs();
        assert_eq!(seconds("afinfo", &[]), 5);
        assert_eq!(seconds("ffprobe", &[]), 10);
        assert_eq!(seconds("ffmpeg", &[OsStr::new("-ss")]), 40);
        for name in ["tar", "sips", "textutil", "qlmanage", "ffmpeg"] {
            assert_eq!(seconds(name, &[]), 20);
        }
        assert_eq!(unsupported(Why::Long), Why::Long);
    }

    #[cfg(unix)]
    #[test]
    fn a_timeout_also_ends_a_helper_that_holds_the_pipe() {
        let command = ["-c", "echo ready; sleep 6; echo too-late"].map(OsStr::new);
        let began = std::time::Instant::now();
        let mut words = Vec::new();
        let result = bounded("/bin/sh", &command, Duration::from_millis(300), |line| {
            words.push(line.to_owned())
        });
        assert_eq!(result, Err(Why::Long));
        assert_eq!(words, ["ready"]);
        assert!(began.elapsed() < Duration::from_secs(4));
    }

    #[test]
    #[cfg(windows)]
    fn windows_converters_require_an_executable_in_an_absolute_folder() {
        let dir = tempfile::tempdir().unwrap();
        let files = dir.path().to_path_buf();
        let find = || {
            executable(
                [PathBuf::new(), ".".into(), files.clone()].into_iter(),
                "ffmpeg",
            )
        };
        fs::write(files.join("ffmpeg.cmd"), "exit").unwrap();
        fs::write(files.join("ffmpeg"), "exit").unwrap();
        assert_eq!(find(), None);
        fs::write(files.join("ffmpeg.exe"), "shop").unwrap();
        assert_eq!(find(), Some(files.join("ffmpeg.exe")));
    }

    #[test]
    fn a_program_that_is_missing_or_fails_says_so() {
        let words = |name: &str, args: &[&str]| {
            let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
            run(name, &args)
        };
        assert_eq!(words("no-such-program", &[]), Err(Why::Nothing));
        #[cfg(unix)]
        {
            assert_eq!(words("echo", &["a\nb"]), Ok("a\nb\n".into()));
            assert_eq!(words("false", &[]), Err(Why::Damaged));
        }
        #[cfg(windows)]
        {
            assert_eq!(
                words("cmd", &["/d", "/c", "echo", "shop"]),
                Ok("shop\n".into())
            );
            assert_eq!(
                words("cmd", &["/d", "/c", "exit", "/b", "1"]),
                Err(Why::Damaged)
            );
        }
    }

    #[test]
    fn half_of_a_file_is_never_taken_for_it() {
        let root = tempfile::tempdir().unwrap();
        let to = root.path().join("a.png");
        let fails = made(to.clone(), |part| {
            fs::write(part, "half")?;
            Err(Why::Long)
        });
        assert_eq!(fails, Err(Why::Long));
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
        let write = |part: &Path| Ok(fs::write(part, "whole")?);
        assert_eq!(made(to.clone(), write), Ok(to.clone()));
        // It is made once.
        assert_eq!(made(to.clone(), |_| Err(Why::Long)), Ok(to));
    }

    #[test]
    fn a_player_names_its_film_whatever_it_is_called() {
        let root = tempfile::tempdir().unwrap();
        // Double quotes are forbidden in Windows filenames.
        let (name, encoded) = if cfg!(windows) {
            ("tea 1 #ч.mp4", "/tea%201%20%23%D1%87.mp4#t")
        } else {
            ("tea \"1\" #ч.mp4", "/tea%20%221%22%20%23%D1%87.mp4#t")
        };
        let path = root.path().join(name);
        assert_eq!(player(&path, root.path()), Err(Why::Gone));
        fs::write(&path, "film").unwrap();
        let page = fs::read_to_string(player(&path, root.path()).unwrap()).unwrap();
        assert!(page.contains(encoded), "{page}");
        assert!(!page.contains("autoplay"));
    }

    #[test]
    fn a_frame_keeps_the_native_size_and_presentation_time() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("shop #1.mp4");
        let empty = Duration::ZERO;
        assert!(frame(&path, empty).is_err());
        let make = Command::new(tool("ffmpeg"))
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=2:size=320x180:rate=4",
                "-threads",
                "1",
                "-c:v",
                "mpeg4",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&path)
            .status();
        if make
            .as_ref()
            .is_err_and(|e| e.kind() == ErrorKind::NotFound)
        {
            return;
        }
        assert!(make.unwrap().success());
        let first = frame(&path, empty).unwrap();
        let at = frame(&path, Duration::from_secs(1)).unwrap();
        let last = frame(&path, Duration::from_millis(1750)).unwrap();
        assert_eq!(&at[16..24], &[0, 0, 1, 64, 0, 0, 0, 180]);
        assert_ne!(first, at);
        assert_ne!(last, at);
        assert_eq!(frame(&path, Duration::from_micros(1_000_100)).unwrap(), at);
        // A paused seek can fall between presentation timestamps. It
        // still displays the previous frame, including at the end.
        for (ms, expected) in [
            (125, &first),
            (1125, &at),
            (1249, &at),
            (1875, &last),
            (2000, &last),
        ] {
            let got = frame(&path, Duration::from_millis(ms)).unwrap();
            assert!(got == *expected, "wrong frame at {ms} ms");
        }
        assert!(frame(&path, Duration::from_millis(3000)).is_err());
        assert_eq!(home.path().read_dir().unwrap().count(), 1);
    }

    #[test]
    fn an_avif_becomes_a_png_or_explains_that_a_converter_is_missing() {
        let home = tempfile::tempdir().unwrap();
        let picture = home.path().join("tea.avif");
        // Some installations can read this format but lack the encoder.
        let generated = Command::new(tool("ffmpeg"))
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=yellow:s=200x142:d=1:r=1",
                "-threads",
                "1",
                "-frames:v",
                "1",
                "-c:v",
                "libaom-av1",
                "-still-picture",
                "1",
            ])
            .arg(&picture)
            .output();
        if generated.is_ok_and(|o| o.status.success()) {
            let png = familiar(&picture, home.path()).unwrap();
            let bytes = fs::read(png).unwrap();
            assert!(bytes.starts_with(b"\x89PNG"));
            assert_eq!(bytes[16..24], [0, 0, 0, 200, 0, 0, 0, 142]);
        }
        let torn = home.path().join("torn.heif");
        fs::write(&torn, b"wrong format").unwrap();
        assert_eq!(
            familiar(&torn, &home.path().join("other")),
            Err(Why::Nothing)
        );
    }

    #[test]
    fn a_film_is_told_in_frames() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("a.mkv");
        let source = "testsrc=duration=5:size=320x180:rate=8";
        let make = ["-v", "error", "-f", "lavfi", "-i", source].map(OsStr::new);
        // Not every computer has it, and then there are no frames either.
        match lines("ffmpeg", &[&make[..], &[path.as_ref()]].concat(), |_| ()) {
            Err(Why::Nothing) => return,
            result => result.unwrap(),
        }
        // Some installations ship ffmpeg alone. Check the probe independently:
        // a failure to read this valid movie with ffprobe must still fail the test.
        let missing_probe = match run("ffprobe", &[OsStr::new("-version")]) {
            Err(Why::Nothing) => true,
            Ok(_) => false,
            Err(why) => panic!("ffprobe -version failed: {why:?}"),
        };
        let film = film(&path, root.path()).unwrap();
        let shots = ["film.png", "sheet.png"].map(|n| root.path().join(n));
        let size = |path| fs::read(path).unwrap()[16..24].to_owned();
        assert_eq!(size(&shots[0]), [0, 0, 1, 64, 0, 0, 0, 180]);
        // afinfo may still report a duration without ffprobe on macOS.
        if missing_probe && film.seconds.is_none() {
            assert_eq!(film.shots, shots[..1]);
            assert!(!shots[1].exists());
        } else {
            assert!(film.seconds.is_some_and(|s| (4.9..5.2).contains(&s)));
            assert_eq!(film.shots, shots);
            // Three columns and four rows with six pixels between neighbours.
            let pixels = [1452u32.to_be_bytes(), 1098u32.to_be_bytes()].concat();
            assert_eq!(size(&shots[1]), pixels);
        }
        // A text playlist with a movie extension cannot borrow a nearby file.
        let playlist = root.path().join("list.mkv");
        fs::write(
            &playlist,
            "ffconcat version 1.0\nfile 'a.mkv'\nduration 5\n",
        )
        .unwrap();
        assert!(seconds(&playlist).is_none());
        assert!(frame(&playlist, Duration::ZERO).is_err());
        let broken = root.path().join("b.mkv");
        fs::write(&broken, "no film").unwrap();
        let other = root.path().join("other");
        fs::create_dir(&other).unwrap();
        assert_eq!(super::film(&broken, &other), Err(Why::Nothing));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn legacy_word_formats_name_the_system_that_can_convert_them() {
        let home = tempfile::tempdir().unwrap();
        for name in ["shop.doc", "shop.rtf", "shop.odt"] {
            let path = home.path().join(name);
            fs::write(&path, "shop").unwrap();
            assert_eq!(anew(&path, home.path()), Err(Why::OnlyMac));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn what_macos_knows_is_made_into_what_the_window_does() {
        let root = tempfile::tempdir().unwrap();
        let parts = root.path().join("parts");
        fs::create_dir(&parts).unwrap();
        let old = root.path().join("a.rtf");
        fs::write(&old, "{\\rtf1\\ansi Tea \\b hot\\b0 .}").unwrap();
        let path = anew(&old, &parts).unwrap();
        let told = crate::office::document(&path, &parts).unwrap();
        assert_eq!(told, "Tea **hot**.");
        for format in ["doc", "odt"] {
            let path = root.path().join(format!("old.{format}"));
            let convert = ["-convert", format, "-output"].map(OsStr::new);
            let args = [&convert[..], &[path.as_os_str(), old.as_os_str()]].concat();
            lines("textutil", &args, |_| ()).unwrap();
            let parts = root.path().join(format);
            fs::create_dir(&parts).unwrap();
            let next = anew(&path, &parts).unwrap();
            let text = crate::office::document(&next, &parts).unwrap();
            assert!(
                text.contains("Tea") && text.contains("hot"),
                "{format} {text}"
            );
        }

        let dot = resvg::tiny_skia::Pixmap::new(8, 6).unwrap();
        let png = root.path().join("a.png");
        dot.save_png(&png).unwrap();
        let cached = quick(&png, &parts).unwrap();
        assert_eq!(cached, parts.join("quick.png"));
        assert!(fs::read(cached).unwrap().starts_with(b"\x89PNG"));
        let photo = root.path().join("a.heic");
        let args = ["-s", "format", "heic"].map(OsStr::new);
        let args = [&args[..], &[png.as_ref(), "--out".as_ref(), photo.as_ref()]].concat();
        lines("sips", &args, |_| ()).unwrap();
        let shown = familiar(&photo, &parts).unwrap();
        assert!(fs::read(shown).unwrap().starts_with(b"\x89PNG"));
        let broken = root.path().join("b.heic");
        fs::write(&broken, "no").unwrap();
        let other = root.path().join("other");
        fs::create_dir(&other).unwrap();
        assert_eq!(familiar(&broken, &other), Err(Why::Nothing));
    }

    #[test]
    fn concurrent_windows_make_one_picture_and_never_see_a_half() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Barrier, mpsc};
        let all = tempfile::tempdir().unwrap();
        let to = all.path().join("as.png");
        let starts = AtomicUsize::new(0);
        let gate = Barrier::new(6);
        let (made_one, waiting) = mpsc::channel();
        let ready = || {
            let at = made(to.clone(), |part| {
                if starts.fetch_add(1, Ordering::SeqCst) == 0 {
                    fs::write(part, b"half")?;
                    made_one.send(()).unwrap();
                    gate.wait();
                    std::thread::sleep(Duration::from_millis(80));
                }
                fs::write(part, b"complete")?;
                Ok(())
            })?;
            Ok::<_, Why>(fs::read(at)?)
        };
        std::thread::scope(|s| {
            let first = s.spawn(ready);
            waiting.recv().unwrap();
            assert!(!to.exists());
            let rest = (0..4)
                .map(|_| {
                    s.spawn(|| {
                        gate.wait();
                        ready()
                    })
                })
                .collect::<Vec<_>>();
            gate.wait();
            for answer in rest.into_iter().chain([first]) {
                assert_eq!(answer.join().unwrap().unwrap(), b"complete");
            }
        });
        assert_eq!(starts.into_inner(), 1);
    }
}
