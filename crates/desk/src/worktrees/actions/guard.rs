//! Archiving is a single explicit operation. Keep its Git reservation until
//! both the terminal list and the engine agree that the checkout is idle.
use super::*;
use anyhow::{Result, bail, ensure};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::time::Duration;
use talk::wire::{Call, Maintenance, News, Request, VERSION};

/// Supplied only by an application with a local Core connection.
#[derive(Copy, Clone)]
pub(super) struct Terminals(fn(&Path) -> Result<()>);
impl gpui::Global for Terminals {}

pub fn install_worktree_guard(cx: &mut App, check: fn(&Path) -> Result<()>) {
    cx.set_global(Terminals(check))
}

pub(super) struct Guard {
    terminals: Terminals,
    elsewhere: BTreeSet<String>,
}

fn under(path: &str, tree: &str) -> bool {
    Path::new(path).starts_with(tree)
}

impl Guard {
    pub(super) fn take(model: &Model, tree: &Checkout, cx: &App) -> Result<Self> {
        let why = tr::CHECKOUT_IN_USE.get();
        let Some(&terminals) = cx.try_global::<Terminals>() else {
            bail!("{why}")
        };
        ensure!(!model.places.starting(), "{why}");
        let mut elsewhere = BTreeSet::new();
        for row in model.desk.rows() {
            if under(&row.folder, &tree.path) || under(&row.checkout, &tree.path) {
                ensure!(
                    row.status == talk::Status::Idle
                        && !row.reading
                        && row.live.is_none()
                        && row.terminal.is_none()
                        && row.going.is_none()
                        && row.background.is_none(),
                    "{why}"
                );
            } else {
                elsewhere.insert(row.chat.clone());
            }
        }
        Ok(Self {
            terminals,
            elsewhere,
        })
    }

    pub(super) fn check(&self, home: &Home, tree: &Checkout) -> Result<()> {
        let why = tr::CHECKOUT_IN_USE.get();
        (self.terminals.0)(Path::new(&tree.path))?;
        let report = maintenance(home)?;
        ensure!(quiet(&report, &self.elsewhere), "{why}");
        Ok(())
    }
}

fn quiet(report: &Maintenance, elsewhere: &BTreeSet<String>) -> bool {
    report.version == VERSION
        && !report.preparing
        && !report.leaving
        && report.busy.iter().all(|chat| {
            chat.split_once(" · ")
                .is_some_and(|(id, _)| elsewhere.contains(id))
        })
}

/// Like the update probe, this connection never sends Hello, registers a
/// window or asks for a transition. An unanswered probe stops the move.
fn maintenance(home: &Home) -> Result<Maintenance> {
    let stream = client::connect(home.engine()?)?;
    let timeout = Some(Duration::from_secs(3));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    let mut socket = BufReader::new(stream.take(4 << 20));
    let out = socket.get_mut().get_mut();
    let call = Call {
        id: 1,
        request: Request::Maintenance { transition: None },
    };
    serde_json::to_writer(&mut *out, &call)?;
    out.write_all(b"\n")?;
    let mut line = String::new();
    socket.read_line(&mut line)?;
    match serde_json::from_str(&line)? {
        News::Maintenance(report) => Ok(report),
        _ => bail!("{}", tr::CHECKOUT_IN_USE.get()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_known_unrelated_chat_can_be_busy() {
        let elsewhere = BTreeSet::from(["shop".to_owned()]);
        let mut report = Maintenance {
            version: VERSION,
            busy: vec!["shop · cart".into()],
            windows: 1,
            preparing: false,
            leaving: false,
        };
        assert!(quiet(&report, &elsewhere));
        report.preparing = true;
        assert!(!quiet(&report, &elsewhere));
        report.preparing = false;
        report.busy.push("shop-2 · site".into());
        assert!(!quiet(&report, &elsewhere));
        report.busy.clear();
        report.version += 1;
        assert!(!quiet(&report, &elsewhere));
        assert!(under("/shop/cart/src", "/shop/cart"));
        assert!(!under("/shop/cart-2", "/shop/cart"));
    }
}
