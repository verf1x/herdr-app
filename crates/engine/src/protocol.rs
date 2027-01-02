//! Opt-in bridge diagnostics for one engine invocation. No raw wire log,
//! stderr, host ID, project or session name is part of a recording.
mod replay;
mod save;
mod shape;

use crate::Home;
use anyhow::{Context, Result, bail, ensure};
pub(crate) use save::Recorder;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{self, Read, Write};
use std::path::PathBuf;

// Fixed slots bound retention across engine restarts as well as within a run.
const SLOTS: usize = 16;
const ROWS: usize = 128;
const MAX_FILE: usize = 1024 * 1024;
const HELP: &str = "HERDR_NATIVE_LOG=1 herdr-native-engine engine
  Enable filtered protocol samples for this engine only. Set the value to
  one agent ID instead of 1 to limit capture to that agent.
herdr-native-engine protocol list
herdr-native-engine protocol export <slot>     Write a filtered sample to stdout
herdr-native-engine protocol replay <slot|->  Replay a slot or stdin offline";

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    out: bool,
    packet: Value,
    events: Vec<replay::Kind>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Trace {
    version: u8,
    agent: String,
    partial: bool,
    frames: Vec<Frame>,
}

fn location(home: &Home, number: usize) -> PathBuf {
    home.path().join(format!("protocol-{number}.json"))
}

fn read(home: &Home, number: usize) -> Result<Trace> {
    let path = location(home, number);
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let file = std::fs::File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        let info = file.metadata()?;
        ensure!(
            info.is_file()
                && info.uid() == unsafe { libc::getuid() }
                && info.mode() & 0o077 == 0
                && info.nlink() == 1,
            "Not a private protocol file"
        );
        file
    };
    #[cfg(windows)]
    let file = client::private::open_read(&path)?;
    verified(file)
}

fn verified(reader: impl Read) -> Result<Trace> {
    let mut buffer = Vec::new();
    reader.take(MAX_FILE as u64 + 1).read_to_end(&mut buffer)?;
    ensure!(buffer.len() <= MAX_FILE, "Protocol sample is too large");
    // Parse errors may contain arbitrary text. Never quote them to a terminal.
    let mut trace: Trace =
        serde_json::from_slice(&buffer).map_err(|_| anyhow::anyhow!("Invalid protocol sample"))?;
    trace.filter(false)?;
    Ok(trace)
}

pub fn cli(args: &[&str]) -> Result<()> {
    let slot = |arg: &str| {
        arg.parse::<usize>()
            .ok()
            .filter(|n| (1..=SLOTS).contains(n))
            .context("Unknown protocol slot")
    };
    match args {
        [] | ["help" | "--help" | "-h"] => println!("{HELP}"),
        ["list"] => {
            let home = Home::find()?;
            for n in 1..=SLOTS {
                if location(&home, n).try_exists()? {
                    let Ok(data) = read(&home, n) else {
                        println!("{n}\tinvalid sample");
                        continue;
                    };
                    let mark = if data.partial { " (partial)" } else { "" };
                    println!("{n}\t{}\t{} lines{mark}", data.agent, data.frames.len());
                }
            }
        }
        ["export", id] => {
            let trace = read(&Home::find()?, slot(id)?)?;
            let mut out = io::stdout().lock();
            serde_json::to_writer(&mut out, &trace)?;
            writeln!(out)?;
        }
        ["replay", id] => {
            let mut trace = if *id == "-" {
                verified(io::stdin().lock())?
            } else {
                read(&Home::find()?, slot(id)?)?
            };
            trace.replay(false)?;
            println!(
                "{}: {} protocol lines matched",
                trace.agent,
                trace.frames.len()
            );
        }
        _ => bail!("{HELP}"),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
