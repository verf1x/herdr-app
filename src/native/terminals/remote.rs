//! An existing Core connection owns the machine names. No local lookup of
//! paths, shell programs or credentials belongs on the remote path.
pub(super) mod project;
mod watch;
use super::*;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
pub(super) use watch::Watch;

pub(super) fn connections(core: &Core) -> BTreeMap<String, String> {
    let list = core.call("machine.list", json!({})).unwrap_or_default();
    let mut connections = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for (name, machine) in ready(&list) {
        // Two missing fields also compare equal. Neither an incomplete row
        // nor two connections with the same name can certify a read or a pane's exit.
        if !seen.insert(name) {
            connections.remove(name);
            continue;
        }
        // Core's since_ms is the start of an outage, absent on a healthy
        // connection. Its permanent id and selected session identify the
        // destination. Watch observes interruptions even if that id returns.
        let Some(id) = machine["id"].as_str().filter(|s| valid(s)) else {
            continue;
        };
        let session = &machine["session"];
        if !(session.is_null() || session.as_str().is_some_and(valid))
            || !machine["target"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty())
        {
            continue;
        }
        // Do not copy the command or its arguments into the window.
        connections.insert(name.to_owned(), json!([name, id, session]).to_string());
    }
    connections
}

pub(super) fn machine(address: &str) -> Option<&str> {
    address.split_once('/').map(|(name, _)| name)
}

fn valid(name: &str) -> bool {
    !name.trim().is_empty() && !name.contains('/') && !name.chars().any(char::is_control)
}

pub(super) fn valid_address(address: &str) -> bool {
    address
        .split_once('/')
        .is_some_and(|(machine, id)| valid(machine) && valid(id))
}

pub(super) fn ready(list: &Value) -> impl Iterator<Item = (&str, &Value)> {
    list["machines"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["temporary"] != true && m["state"] == "connected")
        .filter_map(|m| {
            m["name"]
                .as_str()
                .filter(|s| valid(s))
                .map(|name| (name, m))
        })
}

fn connected(list: &Value) -> Vec<String> {
    let mut names: Vec<_> = ready(list).map(|(name, _)| name.to_owned()).collect();
    names.sort();
    names.dedup();
    names
}

impl Terminals {
    pub(in crate::native) fn list_machines(
        &mut self,
        model: Entity<Model>,
        cx: &mut Context<Self>,
    ) {
        if self.discovering.is_some() {
            return;
        }
        let core = self.main_core.clone().or_else(|| self.core.clone());
        let reply = cx.background_executor().spawn(async move {
            let Some(core) = core.or_else(|| Core::connect().ok()) else {
                return (None, Vec::new());
            };
            let names = core
                .call("machine.list", json!({}))
                .map(|list| connected(&list))
                .unwrap_or_default();
            (Some(core), names)
        });
        self.discovering = Some(cx.spawn(async move |owner, cx| {
            let (core, names) = reply.await;
            let _ = owner.update(cx, |p, cx| {
                p.discovering = None;
                if let Some(core) = core {
                    p.retry_remote(core, names.iter().map(String::as_str), cx);
                }
                model.update(cx, |m, cx| m.connected_machines(names, cx));
            });
        }));
    }
}

pub(super) fn run(
    core: &Core,
    on: &str,
    directory: Option<String>,
    display: Value,
) -> anyhow::Result<(String, String)> {
    anyhow::ensure!(valid(on), "Invalid machine");
    let (address, folder) = crate::window::run_following_folder(
        directory.unwrap_or_default(),
        true,
        Some(on),
        |cwd| {
            let labels = json!({"native":"main","native_machine":on,"herdr.seen":"0"});
            core.run(
                Vec::new(),
                cwd,
                labels,
                Some(on),
                Some((80, 24)),
                display.clone(),
            )
        },
    )?;
    anyhow::ensure!(
        valid_address(&address) && machine(&address) == Some(on),
        "Unexpected terminal machine"
    );
    Ok((address, folder))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hc::with_test_rpc;

    #[test]
    fn only_ready_named_machines_are_offered() {
        let list = json!({"machines":[
            {"state":"connected","name":"shop"},
            {"state":"connected","name":"site","temporary":true},
            {"state":"needs_login","name":"dev"},
            {"state":"connected","name":""},
            {"state":"connected","name":"shop"},
            {"state":"connected","name":"dev/box"}
        ]});
        assert_eq!(connected(&list), ["shop"]);
    }

    #[test]
    fn a_missing_remote_folder_falls_back_to_the_same_machine_home() {
        let mut count = 0;
        let core = with_test_rpc(move |request| {
            assert_eq!(request["method"], "terminal.run");
            let p = &request["params"];
            assert_eq!(p["on"], "shop");
            assert_eq!(p["argv"], json!([]));
            assert_eq!(p["labels"]["native_machine"], "shop");
            count += 1;
            if count == 1 {
                assert_eq!(p["cwd"], "/work/site");
                Some(Err(
                    json!({"data":{"kind":"spawn_failed"},"message":"No such directory"}),
                ))
            } else {
                assert!(p["cwd"].is_null());
                Some(Ok(json!({"address":"shop/t2"})))
            }
        });
        assert_eq!(
            run(&core, "shop", Some("/work/site".into()), Value::Null).unwrap(),
            ("shop/t2".into(), String::new())
        );
    }

    #[test]
    fn disconnected_or_ambiguous_remote_spawns_have_no_local_retry() {
        for (kind, message) in [
            ("unavailable", "offline"),
            ("spawn_failed", "the holder did not answer"),
        ] {
            let (send, recv) = std::sync::mpsc::channel();
            let core = with_test_rpc(move |request| {
                send.send(request["params"]["on"].clone()).unwrap();
                Some(Err(json!({"data":{"kind":kind},"message":message})))
            });
            assert!(run(&core, "shop", Some("/work/site".into()), Value::Null).is_err());
            assert!(run(&core, "", None, Value::Null).is_err());
            assert_eq!(recv.try_iter().collect::<Vec<_>>(), [json!("shop")]);
        }
    }
}
