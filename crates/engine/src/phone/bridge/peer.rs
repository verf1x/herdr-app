//! A desktop logged in over SSH can use the same local projection as a phone.
//! No relay, device registration, file transfer or provider configuration.
use super::{Row, View, run};
use anyhow::{Result, ensure};
use client::{
    Home,
    peer::{HEADER, MAX_CALL, line},
};
use serde_json::{Value, json};
use std::io::{self, IsTerminal, Write};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

#[derive(Default)]
pub(super) struct Desk {
    stamp: Option<String>,
}

impl Desk {
    pub fn refresh(&mut self) {
        self.stamp = Some(Uuid::new_v4().to_string());
    }

    pub fn changed(&mut self, old: &Row, next: &Row) -> bool {
        if self.stamp.is_none()
            || (old.turn == next.turn
                && old.agent == next.agent
                && old.settings == next.settings
                && old.folder == next.folder
                && old.session == next.session
                && old.live == next.live)
        {
            return false;
        }
        self.refresh();
        true
    }

    pub fn describe(&self, data: &mut Value, row: &Row) {
        if row.live.is_none() {
            data["target"] = json!(self.stamp);
        }
    }

    /// The operation must belong to this watch of this turn. An old Stop
    /// must never acquire a new turn number from the server's latest row.
    pub fn check(&mut self, current: &str, row: &Row, m: &Value) -> Result<()> {
        ensure!(
            row.terminal.is_none() && m.get("upload").is_none(),
            "not a text chat"
        );
        match m["op"].as_str() {
            Some("chat.open") => self.stamp = None,
            Some("unsub") if row.chat == current => self.stamp = None,
            Some("chat.history") if row.chat == current => (),
            Some("chat.send" | "chat.answer" | "chat.stop" | "chat.new") => {
                ensure!(
                    row.chat == current
                        && row.live.is_none()
                        && self.stamp.as_deref().is_some_and(|id| m["target"] == id),
                    "stale remote chat"
                );
            }
            _ => anyhow::bail!("unsupported desktop action"),
        }
        Ok(())
    }
}

impl View {
    pub(super) fn peer_change(&mut self, row: &Row) -> bool {
        self.chat == row.chat
            && self.desk.as_mut().is_some_and(|desk| {
                self.rows
                    .get(&row.chat)
                    .is_some_and(|old| desk.changed(old, row))
            })
    }
}

/// The lifetime of this command is the lifetime of the two SSH pipes.
pub fn serve(home: &Home) -> Result<()> {
    ensure!(
        !io::stdin().is_terminal() && !io::stdout().is_terminal(),
        "expected SSH pipes"
    );
    let mut input = io::stdin().lock();
    ensure!(
        line(&mut input, HEADER.len())? == HEADER,
        "incompatible remote window"
    );
    drop(input);
    let mut output = io::stdout().lock();
    writeln!(output, "{HEADER}")?;
    output.flush()?;
    let (to_engine, input) = mpsc::channel(4);
    let (from_engine, mut batches) = mpsc::channel(2);
    let (_language, locale) = watch::channel(None);
    std::thread::Builder::new()
        .name("read desktop".into())
        .spawn(move || {
            let mut reader = io::stdin().lock();
            while let Ok(command) = line(&mut reader, MAX_CALL) {
                if to_engine.blocking_send(command).is_err() {
                    break;
                }
            }
        })?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(async {
        let connection = run(
            home,
            String::new(),
            &from_engine,
            input,
            locale,
            true,
        );
        tokio::pin!(connection);
        loop {
            tokio::select! {
                result = &mut connection => break result,
                Some(data) = batches.recv() => {
                    writeln!(output, "{data}")?;
                    output.flush()?;
                }
            }
        }
    });
    runtime.shutdown_background();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use talk::wire::News;

    #[test]
    fn only_a_current_remote_watch_can_stop_the_displayed_turn() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = Home::at(tmp.path().join("engine"))?;
        let mut view = View {
            desk: Some(Desk::default()),
            ..Default::default()
        };
        let mut row = Row {
            chat: "a".into(),
            agent: "claude".into(),
            turn: 7,
            opened: 3,
            ..Default::default()
        };
        let rows = |row: &Row| News::Rows {
            revision: [1, 1],
            rows: vec![row.clone()],
            gone: vec![],
        };
        let watch = || News::Chat {
            chat: "a".into(),
            start: 0,
            items: vec![],
            head: Box::default(),
        };
        view.news("", rows(&row));
        let open = json!({"op":"chat.open","chat":"a"});
        view.receive(&home, 1, &open)?;
        let stop = |token: Value| json!({"op":"chat.stop","chat":"a","target":token});
        assert!(view.receive(&home, 2, &stop(Value::Null)).is_err());
        view.news("", watch());
        let target = view.state(&row)["target"].clone();
        assert!(target.is_string());
        for cmd in [
            "chat.model",
            "chat.access",
            "picture.part",
            "upload.part",
            "upload.send",
            "language",
            "kit",
        ] {
            let req = json!({"op":cmd,"chat":"a","target":target});
            assert!(view.receive(&home, 2, &req).is_err());
        }
        let upload = json!({"op":"chat.send","chat":"a","text":"read","target":target,"upload":{}});
        assert!(view.receive(&home, 2, &upload).is_err());
        row.turn += 1;
        view.news("", rows(&row));
        assert!(view.receive(&home, 2, &stop(target)).is_err());
        let target = view.state(&row)["target"].clone();
        row.folder = "/shop".into();
        view.news("", rows(&row));
        assert!(view.receive(&home, 2, &stop(target)).is_err());
        let target = view.state(&row)["target"].clone();
        view.receive(&home, 3, &open)?;
        assert!(view.receive(&home, 4, &stop(target)).is_err());
        view.news("", watch());
        view.receive(&home, 4, &stop(view.state(&row)["target"].clone()))?;
        assert!(matches!(
            view.calls.last().map(|c| &c.request),
            Some(talk::wire::Request::PhoneDo {
                action: talk::wire::PhoneAction::Stop(8),
                ..
            })
        ));
        Ok(())
    }
}
