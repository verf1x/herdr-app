//! A single preference shared by windows and the command line.
use crate::{Home, journal::Journal};
use anyhow::{Result, bail, ensure};
use std::io::{BufRead, BufReader, Write};
use talk::wire::{Call, Language, News, Request, VERSION};

/// Only the engine lock holder writes. Tell other views after the write succeeds.
pub(crate) fn apply(
    journal: &Journal,
    choice: Option<Language>,
    initial: bool,
) -> Result<(Language, bool)> {
    let saved: Option<Language> = journal.fact("language")?;
    if let Some(next) = choice
        && saved != choice
        && (!initial || saved.is_none())
    {
        journal.learn("language", &next)?;
        return Ok((next, true));
    }
    Ok((saved.unwrap_or_default(), false))
}

pub fn run(args: &[&str]) -> Result<()> {
    let choice = match args {
        [] => None,
        [word] => {
            Some(Language::parse(word).ok_or_else(|| anyhow::anyhow!("Expected auto, en or ru"))?)
        }
        _ => bail!("herdr-native-engine lang [auto|en|ru]"),
    };
    let home = Home::find()?;
    let lock = home.open_lock()?;
    let answer = match lock.try_lock() {
        Ok(()) => apply(&Journal::open(&home.journal())?, choice, false)?.0,
        Err(std::fs::TryLockError::WouldBlock) => ask(&home, choice)?,
        Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
    };
    println!("{}", answer.code());
    Ok(())
}

fn ask(home: &Home, choice: Option<Language>) -> Result<Language> {
    let mut socket = client::connect(home.engine()?)?;
    let timeout = Some(std::time::Duration::from_secs(5));
    socket.set_read_timeout(timeout)?;
    socket.set_write_timeout(timeout)?;
    let call = Call {
        id: 1,
        request: Request::Language {
            version: VERSION,
            choice,
            initial: false,
        },
    };
    writeln!(socket, "{}", serde_json::to_string(&call)?)?;
    let mut line = String::new();
    ensure!(
        BufReader::new(socket).read_line(&mut line)? > 0,
        "No answer from engine"
    );
    match serde_json::from_str::<News>(&line)? {
        News::Language { choice } => Ok(choice),
        News::Reply {
            error: Some(reason),
            ..
        } => bail!("Language request failed: {reason:?}"),
        _ => bail!("Unexpected reply to language request"),
    }
}
