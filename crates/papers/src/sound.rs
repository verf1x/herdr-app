//! A sound that is played by a program of the computer. One at a time: another
//! one, or the last word of whoever plays it, ends it.

use crate::Why;
use crate::tools::tool;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

/// The one that is heard, and its number.
static HEARD: Mutex<(u64, Option<Player>)> = Mutex::new((0, None));

pub struct Sound(u64);

struct Player {
    child: Child,
    #[cfg(windows)]
    _job: Option<client::job::Job>,
    quiet: Option<std::thread::JoinHandle<bool>>,
}

impl Player {
    /// ffplay can exit successfully after reporting a decoding error. Drain
    /// its error stream as it plays, retaining only whether it was empty.
    fn play(program: &mut Command) -> Result<Self, Why> {
        #[cfg(windows)]
        let (mut child, job) = client::job::spawn(program)
            .map_err(|_| Why::Mute)?
            .into_parts();
        #[cfg(not(windows))]
        let mut child = program.spawn().map_err(|_| Why::Mute)?;
        let quiet = if let Some(mut errors) = child.stderr.take() {
            let drain = std::thread::Builder::new()
                .name("player errors".into())
                .spawn(move || matches!(std::io::copy(&mut errors, &mut std::io::sink()), Ok(0)));
            match drain {
                Ok(thread) => Some(thread),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(e.into());
                }
            }
        } else {
            None
        };
        Ok(Self {
            child,
            #[cfg(windows)]
            _job: Some(job),
            quiet,
        })
    }
}

/// Ends a player and waits for its end: no dead process stays behind.
fn hush(player: Option<Player>) {
    if let Some(Player { mut child, .. }) = player {
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Sound {
    /// Reserve playback at the press, then look for the file and start the
    /// player off the window thread. A stopped request cannot displace one
    /// made later, even if opening its file took longer.
    pub fn prepare(path: PathBuf) -> (Self, impl FnOnce() -> Result<(), Why> + Send) {
        let sound = Self::reserve(None);
        let id = sound.0;
        (sound, move || Self::start(id, &path, tool))
    }

    fn start(id: u64, path: &Path, find: impl Fn(&str) -> PathBuf) -> Result<(), Why> {
        if !std::fs::metadata(path)?.is_file() {
            return Err(Why::Nothing);
        }
        let end = path.extension().unwrap_or_default().to_string_lossy();
        let common = ["mp3", "wav", "m4a", "aac", "flac", "aif", "aiff"];
        let own = cfg!(target_os = "macos") && common.contains(&&*end.to_lowercase());
        let start = |name: &str, args: &[&str]| {
            let program = find(name);
            if HEARD.lock().expect("the sound").0 != id {
                return Ok(());
            }
            let mut player = Command::new(program);
            player.args(args).arg(path);
            player.stdin(Stdio::null()).stdout(Stdio::null());
            let errors = if name == "ffplay" {
                Stdio::piped()
            } else {
                Stdio::null()
            };
            let player = Player::play(player.stderr(errors))?;
            // Stop can also arrive during spawn itself.
            let mut heard = HEARD.lock().expect("the sound");
            if heard.0 == id {
                heard.1 = Some(player);
            } else {
                drop(heard);
                hush(Some(player));
            }
            Ok(())
        };
        if own && start("afplay", &[]).is_ok() {
            return Ok(());
        }
        start(
            "ffplay",
            &["-v", "error", "-nostats", "-nodisp", "-autoexit"],
        )
    }

    /// By a player that is started already.
    pub fn by(player: Child) -> Self {
        Self::reserve(Some(Player {
            child: player,
            #[cfg(windows)]
            _job: None,
            quiet: None,
        }))
    }

    fn reserve(player: Option<Player>) -> Self {
        let (id, previous) = {
            let mut heard = HEARD.lock().expect("the sound");
            heard.0 += 1;
            (heard.0, std::mem::replace(&mut heard.1, player))
        };
        hush(previous);
        Self(id)
    }

    /// None while it is heard. Then whether it was played to its end; one that
    /// gave way to another has ended well, too.
    pub fn end(&self) -> Option<Result<(), Why>> {
        let mut heard = HEARD.lock().expect("the sound");
        if heard.0 != self.0 {
            return Some(Ok(()));
        }
        let Some(player) = &mut heard.1 else {
            return Some(Ok(()));
        };
        let ended = match player.child.try_wait() {
            Ok(ended) => ended?,
            Err(e) => return Some(Err(e.into())),
        };
        if player
            .quiet
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
        {
            return None;
        }
        let quiet = player
            .quiet
            .take()
            .is_none_or(|thread| thread.join().unwrap_or(false));
        heard.1 = None;
        Some((quiet && ended.success()).then_some(()).ok_or(Why::Damaged))
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        let mut heard = HEARD.lock().expect("the sound");
        if heard.0 == self.0 {
            heard.0 += 1;
            let old = heard.1.take();
            drop(heard);
            hush(old);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn player(program: &str, args: &[&str]) -> Sound {
        Sound::by(Command::new(program).args(args).spawn().unwrap())
    }

    fn end(sound: &Sound) -> Result<(), Why> {
        let till = Instant::now() + Duration::from_secs(8);
        loop {
            if let Some(end) = sound.end() {
                return end;
            }
            assert!(Instant::now() < till);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[cfg(unix)]
    #[test]
    fn one_sound_is_heard_at_a_time_and_none_after_it_is_left() {
        let pid = || {
            HEARD
                .lock()
                .unwrap()
                .1
                .as_ref()
                .map(|p| p.child.id() as i32)
        };
        let alive = |pid| unsafe { libc::kill(pid, 0) } == 0;
        let first = player("sleep", &["60"]);
        assert_eq!(first.end(), None);
        let one = pid().unwrap();
        let second = player("sleep", &["60"]);
        let two = pid().unwrap();
        assert!(!alive(one) && alive(two));
        assert_eq!(first.end(), Some(Ok(())));
        // The one that has given way leaves the other alone.
        drop(first);
        assert!(alive(two));
        drop(second);
        assert!(!alive(two) && pid().is_none());

        assert_eq!(end(&player("true", &[])), Ok(()));
        assert_eq!(end(&player("false", &[])), Err(Why::Damaged));
        let (_sound, start) = Sound::prepare("/no/a.mp3".into());
        assert_eq!(start(), Err(Why::Gone));

        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("shop.opus");
        std::fs::write(&path, "torn").unwrap();
        let (sound, _) = Sound::prepare(path.clone());
        let none = |name: &str| home.path().join(name);
        assert_eq!(Sound::start(sound.0, &path, none), Err(Why::Mute));
        assert_eq!(Sound::start(sound.0, home.path(), none), Err(Why::Nothing));

        // Exit status alone cannot distinguish a bad recording. More than
        // a pipe's worth of diagnostics must not hold up the child either.
        // Another process writes it: Linux runs no file that a program a
        // parallel test is starting still holds open for writing.
        let fake = home.path().join("player");
        let body = "#!/bin/sh\ndd if=/dev/zero bs=1024 count=512 >&2 2>/dev/null\nexit 0\n";
        let write = "printf %s \"$2\" > \"$1\" && chmod 700 \"$1\"";
        let mut writer = Command::new("/bin/sh");
        writer.args(["-c", write, "sh"]).arg(&fake).arg(body);
        assert!(writer.status().unwrap().success());
        Sound::start(sound.0, &path, |_| fake.clone()).unwrap();
        assert_eq!(end(&sound), Err(Why::Damaged));
        Sound::start(sound.0, &path, |_| "/usr/bin/true".into()).unwrap();
        assert_eq!(end(&sound), Ok(()));

        // A stop while the player is still being looked up.
        let id = sound.0;
        drop(sound);
        Sound::start(id, &path, none).unwrap();
        assert!(pid().is_none());

        // A second press finishes first. The late one cannot take over.
        let (slow, start) = Sound::prepare(path);
        let now = player("sleep", &["60"]);
        let live = pid().unwrap();
        start().unwrap();
        drop(slow);
        assert_eq!(pid(), Some(live));
        drop(now);
        assert!(!alive(live));
    }

    #[cfg(windows)]
    #[test]
    fn windows_reports_a_player_exit_and_does_not_run_a_missing_tool() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("shop.opus");
        std::fs::write(&path, "shop").unwrap();
        let (sound, _) = Sound::prepare(path.clone());
        assert_eq!(
            Sound::start(sound.0, &path, |_| root.path().join("missing.exe")),
            Err(Why::Mute)
        );
        drop(sound);
        assert_eq!(
            end(&player("cmd", &["/d", "/c", "exit", "/b", "0"])),
            Ok(())
        );
        assert_eq!(
            end(&player("cmd", &["/d", "/c", "exit", "/b", "1"])),
            Err(Why::Damaged)
        );
    }
}
