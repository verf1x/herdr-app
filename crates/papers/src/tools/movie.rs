//! A single fallback for a local film the installed player could not decode.
use super::{made, with_input};
use crate::{Kind, Stamp, Why, disk};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const INPUT: u64 = 256 << 20;
const OUTPUT: u64 = 96 << 20;
pub(super) const FORMATS: &str =
    "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,mpeg,mpegvideo,mpegts,ogg,asf,flv";

/// Keep the original file and its timestamps for copy, open and frame export.
/// Only the playback URL can point here. The caller holds a preview slot.
pub fn playable(path: &Path, all: &Path, expected: Option<Stamp>) -> Result<PathBuf, Why> {
    if !path.is_absolute() || crate::kind(path) != Some(Kind::Video) {
        return Err(Why::NotSuch);
    }
    let input = disk::open_regular(path)?;
    let original = input.metadata()?;
    let stamp = Stamp::from(&original);
    if expected.is_some_and(|known| known != stamp) {
        return Err(Why::Gone);
    }
    if original.len() > INPUT {
        return Err(Why::TooLarge);
    }
    if original.len() < 8 {
        return Err(Why::Damaged);
    }
    let parts = crate::parts(all, path, stamp)?.join("playback");
    // The headless Linux build can lack the optional H.264 decoder.
    let mac = cfg!(target_os = "macos");
    let name = if mac { "preview.mp4" } else { "preview.webm" };
    let result = made(parts.join(name), |output| {
        let limit = OUTPUT.to_string();
        let common = [
            "-nostdin",
            "-v",
            "error",
            "-xerror",
            "-max_alloc",
            "67108864",
            "-threads",
            "1",
            "-filter_threads",
            "1",
            // Pass only the already opened file. Neither a playlist nor a
            // movie reference may fetch another file or a network resource.
            "-protocol_whitelist",
            "pipe",
            "-format_whitelist",
            FORMATS,
            "-i",
            "pipe:0",
            "-map",
            "0:v:0",
            "-map",
            "0:a:0?",
            "-sn",
            "-dn",
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
            "-vf",
            "scale=w='min(iw,1280)':h='min(ih,720)':force_original_aspect_ratio=decrease:force_divisible_by=2",
            "-fpsmax",
            "30",
            "-pix_fmt",
            "yuv420p",
            "-threads",
            "1",
            "-ac",
            "2",
            "-b:a",
            "128k",
            "-fs",
            &limit,
        ];
        let codecs: &[&str] = if mac {
            &[
                "-c:v", "libx264", "-preset", "veryfast", "-crf", "24", "-c:a", "aac",
            ]
        } else {
            &[
                "-c:v",
                "libvpx",
                "-deadline",
                "realtime",
                "-cpu-used",
                "6",
                "-b:v",
                "1600k",
                "-c:a",
                "libopus",
            ]
        };
        let mut args: Vec<_> = common.iter().chain(codecs).map(OsStr::new).collect();
        args.push(output.as_os_str());
        with_input(
            "ffmpeg",
            &args,
            Duration::from_secs(30),
            input.into(),
            |_| {},
        )?;
        let size = output.metadata()?.len();
        if size == 0 || size >= OUTPUT {
            return Err(Why::TooLarge);
        }
        if Stamp::from(&fs::metadata(path)?) != stamp {
            return Err(Why::Gone);
        }
        Ok(())
    })?;
    if Stamp::from(&fs::metadata(path)?) != stamp || !result.symlink_metadata()?.is_file() {
        return Err(Why::Gone);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn only_a_current_regular_movie_can_be_converted() {
        let home = tempfile::tempdir().unwrap();
        let all = home.path().join("view");
        let p = home.path().join("shop.avi");
        fs::write(&p, b"gone").unwrap();
        assert_eq!(playable(&p, &all, None), Err(Why::Damaged));
        let stamp = Stamp::from(&p.metadata().unwrap());
        fs::write(&p, b"changed!").unwrap();
        assert_eq!(playable(&p, &all, Some(stamp)), Err(Why::Gone));
        fs::File::create(&p).unwrap().set_len(INPUT + 1).unwrap();
        assert_eq!(playable(&p, &all, None), Err(Why::TooLarge));
        assert_eq!(
            playable(&home.path().join("shop.m3u8"), &all, None),
            Err(Why::NotSuch)
        );
        assert!(!all.exists());
    }

    #[test]
    #[ignore = "requires local FFmpeg encoders for the complete format matrix"]
    fn every_movie_container_can_be_replayed_without_replacing_the_original() {
        let home = tempfile::tempdir().unwrap();
        let all = home.path().join("view");
        let tool = super::super::tool("ffmpeg");
        for (ext, codec) in [
            ("mp4", "mpeg4"),
            ("m4v", "mpeg4"),
            ("mov", "mpeg4"),
            ("webm", "libvpx"),
            ("mkv", "mpeg4"),
            ("avi", "mpeg4"),
            ("mpeg", "mpeg2video"),
            ("mpg", "mpeg2video"),
            ("ogv", "libvpx"),
            ("wmv", "wmv2"),
            ("flv", "flv"),
            ("3gp", "mpeg4"),
        ] {
            let path = home.path().join(format!("чай #1.{ext}"));
            let make = Command::new(&tool)
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=128x80:rate=25",
                    "-frames:v",
                    "8",
                    "-threads",
                    "1",
                    "-c:v",
                    codec,
                ])
                .arg(&path)
                .status()
                .unwrap();
            assert!(make.success(), "{ext}");
            let before = fs::read(&path).unwrap();
            let stamp = Stamp::from(&path.metadata().unwrap());
            let clip =
                playable(&path, &all, Some(stamp)).unwrap_or_else(|e| panic!("{ext}: {e:?}"));
            assert!(clip.starts_with(&all));
            let original_copy = Stamp::from(&clip.metadata().unwrap());
            let again = playable(&path, &all, Some(stamp)).unwrap();
            assert_eq!(again, clip);
            assert_eq!(original_copy, Stamp::from(&clip.metadata().unwrap()));
            let frames = Command::new(&tool)
                .args(["-nostdin", "-v", "error", "-xerror", "-threads", "1", "-i"])
                .arg(&clip)
                .args(["-map", "0:v:0", "-f", "framemd5", "-threads", "1", "-"])
                .output()
                .unwrap();
            assert!(frames.status.success(), "{ext}");
            assert_eq!(
                String::from_utf8_lossy(&frames.stdout)
                    .lines()
                    .filter(|s| !s.starts_with('#'))
                    .count(),
                8,
                "{ext}"
            );
            assert_eq!(fs::read(path).unwrap(), before);
        }

        // Even a well-formed list of available local videos isn't an allowed container.
        let bogus = home.path().join("list.mkv");
        fs::write(&bogus, b"ffconcat version 1.0\nfile 'shop.mp4'\n").unwrap();
        assert!(playable(&bogus, &all, None).is_err());
    }
}
