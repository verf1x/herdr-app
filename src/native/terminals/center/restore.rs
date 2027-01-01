//! A remote page is absent while Core is dialing. Only a list bracketed
//! by observations of the same connection can retire one of its panes.
use super::*;
use crate::layout::Node;
use serde_json::Value;
use std::collections::BTreeSet;

type Pages = BTreeMap<String, Option<String>>;

struct Restored {
    shells: Vec<Started>,
    stale: Pages,
    groups: BTreeMap<String, (Node, String)>,
    waiting: BTreeSet<String>,
}

fn restore_from(
    core: &Arc<Core>,
    mut expected: Pages,
    saved: &BTreeMap<String, Value>,
) -> anyhow::Result<Restored> {
    let remote = expected.keys().any(|key| remote::machine(key).is_some());
    let watch = remote.then(|| remote::Watch::start(core).ok()).flatten();
    let before = remote.then(|| remote::connections(core));
    let rows = core.call("terminal.list", json!({}))?;
    anyhow::ensure!(rows["terminals"].is_array(), "Missing list of terminals");
    let mut waiting = BTreeSet::new();
    if let Some(before) = before {
        let after = remote::connections(core);
        let unchanged = watch.as_ref().is_some_and(remote::Watch::continuous);
        expected.retain(|key, _| {
            let Some(name) = remote::machine(key) else {
                return true;
            };
            if !remote::valid_address(key) {
                return true;
            }
            if unchanged
                && before
                    .get(name)
                    .is_some_and(|id| Some(id) == after.get(name))
            {
                return true;
            }
            waiting.insert(name.to_owned());
            false
        });
    }
    let mut groups = splits::restore(saved, &mut expected);
    let shells = restored(&rows, &mut expected);
    splits::prune(&mut groups, &mut expected);
    // Keep the GPUI geometry of the split tree on its own thread.
    let groups = groups
        .into_iter()
        .map(|(k, g)| (k, g.persisted()))
        .collect();
    Ok(Restored {
        shells,
        stale: expected,
        groups,
        waiting,
    })
}

impl Terminals {
    pub(super) fn restore(&mut self, model: &Entity<Model>, cx: &mut Context<Self>) {
        let expected = model.read(cx).desk.kept.consoles.clone();
        self.restore_pages(None, model, expected, cx);
    }

    /// The existing event stream and the machine chooser announce new
    /// connections. Retire a name while its reply is in flight.
    pub(in crate::native::terminals) fn retry_remote<'a>(
        &mut self,
        core: Arc<Core>,
        names: impl Iterator<Item = &'a str>,
        cx: &mut Context<Self>,
    ) {
        if self.waiting.is_empty() {
            return;
        }
        let Some(model) = self.model.as_ref().and_then(gpui::WeakEntity::upgrade) else {
            return;
        };
        let retry: BTreeSet<_> = names.filter(|name| self.waiting.remove(*name)).collect();
        if retry.is_empty() {
            return;
        }
        let mut expected = model.read(cx).desk.kept.consoles.clone();
        expected.retain(|key, _| {
            remote::machine(key).is_some_and(|name| retry.contains(name))
                && !self.groups.contains_key(key)
        });
        if !expected.is_empty() {
            self.restore_pages(Some(core), &model, expected, cx);
        }
    }

    fn restore_pages(
        &mut self,
        core: Option<Arc<Core>>,
        model: &Entity<Model>,
        expected: Pages,
        cx: &mut Context<Self>,
    ) {
        let remotes: BTreeSet<_> = expected
            .keys()
            .filter_map(|s| remote::machine(s).map(str::to_owned))
            .collect();
        let saved = model.read(cx).desk.kept.console_layouts.clone();
        let model = model.clone();
        let list = cx.background_executor().spawn(async move {
            let core = match core {
                Some(core) => core,
                None => Core::connect()?,
            };
            let restored = restore_from(&core, expected, &saved)?;
            anyhow::Ok((core, restored))
        });
        cx.spawn(async move |owner, cx| {
            let result = list.await;
            let _ = owner.update(cx, |p, cx| match result {
                Ok((core, pages)) => {
                    if !pages.waiting.is_empty() {
                        p.waiting.extend(pages.waiting);
                        p.main_core = Some(core.clone());
                        p.watch(core.clone(), cx);
                    }
                    for (key, group) in pages.groups {
                        if model.read(cx).desk.kept.consoles.contains_key(&key) {
                            p.groups.insert(key, splits::Group::from(group));
                        }
                    }
                    for key in pages.stale.keys() {
                        if !p.groups.contains_key(key) {
                            model.update(cx, |m, cx| m.console_ended(key, cx));
                        }
                    }
                    for started in pages.shells {
                        let key = p.group_key(&started.address);
                        if !model.read(cx).desk.kept.consoles.contains_key(&key)
                            || p.main.contains_key(&started.address)
                        {
                            continue;
                        }
                        let show = model.read(cx).desk.kept.visible_console.as_ref() == Some(&key);
                        p.attach_main(core.clone(), started, &model, show, true, cx);
                    }
                }
                Err(e) => {
                    p.waiting.extend(remotes);
                    model.update(cx, |m, cx| m.failure(format!("{e:#}"), cx));
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hc::with_test_rpc, layout::Axis};
    use gpui::AppContext as _;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn group() -> Value {
        let mut group = splits::Group::new("shop/one");
        assert!(group.split("shop/one", "shop/two", Axis::Row));
        json!(&group)
    }

    fn shell(key: &str) -> Value {
        json!({"address":key,"cwd":"/work/site","labels":{"native":"main","native_machine":"shop","native_project":"/work/site"},"state":"live"})
    }

    fn machines(instance: usize) -> Value {
        json!({"machines":[{"state":if instance==0 {"dialing"} else {"connected"},"id":format!("dev-{instance}"),"name":"shop","target":"shop"}]})
    }

    #[test]
    fn a_disconnected_machine_keeps_all_panes_until_one_complete_list() {
        let expected = Pages::from([
            ("shop/one".into(), Some("chat".into())),
            ("local".into(), None),
        ]);
        let saved = BTreeMap::from([("shop/one".into(), group())]);
        for (first, last, wait) in [
            (0, 0, true),
            (0, 1, true),
            (1, 0, true),
            (1, 2, true),
            (2, 2, false),
        ] {
            let mut replies = [first, last].into_iter();
            let core = with_test_rpc(move |request| {
                Some(Ok(match request["method"].as_str().unwrap() {
                    "events.subscribe" => json!({"channel":3,"terminals":[]}),
                    "machine.list" => machines(replies.next().unwrap()),
                    "terminal.list" => json!({"terminals":[shell("shop/two")]}),
                    method => panic!("{method}"),
                }))
            });
            let pages = restore_from(&core, expected.clone(), &saved).unwrap();
            assert_eq!(pages.stale.keys().collect::<Vec<_>>(), ["local"]);
            assert_eq!(pages.waiting.contains("shop"), wait);
            if wait {
                assert!(pages.groups.is_empty() && pages.shells.is_empty());
            } else {
                assert_eq!(pages.shells.len(), 1);
                assert_eq!(pages.shells[0].address, "shop/two");
                assert_eq!(pages.shells[0].from.as_deref(), Some("chat"));
                assert_eq!(pages.groups["shop/one"].1, "shop/two");
            }
        }
    }

    #[test]
    fn an_ambiguous_connection_cannot_retire_a_remote_split() {
        let connected = machines(5)["machines"][0].clone();
        let mut duplicate = connected.clone();
        duplicate["id"] = json!("other");
        let mut lists = vec![json!({"machines":[connected, duplicate]})];
        for (field, invalid) in [
            ("id", json!(null)),
            ("id", json!("  ")),
            ("id", json!({})),
            ("target", json!(null)),
            ("target", json!(" ")),
            ("session", json!(1)),
            ("session", json!("")),
        ] {
            let mut list = machines(5);
            list["machines"][0][field] = invalid;
            lists.push(list);
        }
        for list in lists {
            let core = with_test_rpc(move |request| {
                Some(Ok(match request["method"].as_str().unwrap() {
                    "events.subscribe" => json!({"channel":3,"terminals":[]}),
                    "machine.list" => list.clone(),
                    "terminal.list" => json!({"terminals":[]}),
                    method => panic!("{method}"),
                }))
            });
            let expected = Pages::from([("shop/one".into(), None)]);
            let saved = BTreeMap::from([("shop/one".into(), group())]);
            let pages = restore_from(&core, expected, &saved).unwrap();
            assert!(pages.waiting.contains("shop"));
            assert!(pages.stale.is_empty() && pages.groups.is_empty());
        }
    }

    #[test]
    fn an_incomplete_reply_is_not_proof_of_exit() {
        let local = Pages::from([("one".to_owned(), None)]);
        let core = with_test_rpc(|r| {
            assert_eq!(r["method"], "terminal.list");
            Some(Ok(json!({})))
        });
        assert!(restore_from(&core, local, &BTreeMap::new()).is_err());
        for reply in [json!({"channel":3}), json!({})] {
            let core = with_test_rpc(move |request| {
                Some(Ok(match request["method"].as_str().unwrap() {
                    "events.subscribe" => reply.clone(),
                    "machine.list" => machines(1),
                    "terminal.list" => json!({"terminals":[]}),
                    method => panic!("{method}"),
                }))
            });
            let expected = Pages::from([("shop/one".into(), None)]);
            let pages = restore_from(&core, expected, &BTreeMap::new()).unwrap();
            assert!(pages.waiting.contains("shop"));
            assert!(pages.stale.is_empty());
        }
    }

    #[gpui::test]
    fn a_late_connection_restores_one_split_without_changing_the_selected_page(
        cx: &mut gpui::TestAppContext,
    ) {
        let phase = Arc::new(AtomicUsize::new(0));
        let current = phase.clone();
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let core = with_test_rpc(move |request| {
            let n = current.load(Ordering::SeqCst);
            let result = match request["method"].as_str().unwrap() {
                "machine.list" => machines(n),
                "terminal.list" => {
                    count.fetch_add(1, Ordering::SeqCst);
                    if n == 0 {
                        json!({"terminals":[]})
                    } else {
                        json!({"terminals":[shell("shop/one"),shell("shop/two"),shell("site/one")]})
                    }
                }
                "events.subscribe" => json!({"channel":3,"terminals":[]}),
                method => panic!("unexpected Core request {method}"),
            };
            Some(Ok(result))
        });
        let model = cx.new(|cx| Model::new(|_| 1, None, cx));
        let expected = Pages::from([("shop/one".into(), Some("old".into()))]);
        model.update(cx, |m, _| {
            m.desk.kept.consoles = expected.clone();
            m.desk
                .kept
                .console_layouts
                .insert("shop/one".into(), group());
            m.desk.kept.visible_console = Some("shop/one".into());
        });
        let owner = cx.new(|cx| Terminals::new(&model, cx));
        owner.update(cx, |p, cx| {
            p.restore_pages(Some(core.clone()), &model, expected, cx)
        });
        cx.run_until_parked();
        owner.read_with(cx, |p, _| {
            assert!(p.waiting.contains("shop") && p.main.is_empty())
        });
        model.update(cx, |m, _| {
            assert!(m.desk.kept.consoles.contains_key("shop/one"));
            assert_eq!(m.desk.kept.console_layouts["shop/one"], group());
            let mut rows = m.desk.rows().to_vec();
            rows.push(Default::default());
            rows[0].chat = "other".into();
            rows[0].folder = "/w/site".into();
            m.desk.rows_came(rows, &[]);
            m.desk.go(desk::Page::Chat("other".into()));
            assert!(m.desk.row("other").is_some());
        });
        phase.store(1, Ordering::SeqCst);
        owner.update(cx, |p, cx| {
            let mut offered = BTreeSet::new();
            p.recover(
                &core,
                &json!({"terminals":[shell("site/one")]}),
                false,
                &mut offered,
                cx,
            );
            assert!(p.waiting.contains("shop"));
            let rows = json!({"terminals":[shell("shop/one"),shell("shop/two")]});
            for _ in 0..4 {
                p.recover(&core, &rows, false, &mut offered, cx);
            }
            p.retry_remote(core.clone(), ["shop"].into_iter(), cx);
        });
        cx.run_until_parked();
        owner.update(cx, |p, cx| {
            let mut unrelated = shell("shop/one");
            unrelated["labels"]["native_machine"] = json!("site");
            unrelated["cwd"] = json!("/w/other");
            p.apply_live(&json!({"terminals":[unrelated]}), cx);
            assert_eq!(
                p.main["shop/one"].view.read(cx).cwd.as_deref(),
                Some(std::path::Path::new("/work/site"))
            );
        });
        owner.read_with(cx, |p, _| {
            assert!(p.waiting.is_empty());
            assert_eq!(p.main.len(), 2);
            assert_eq!(p.groups.len(), 1);
            assert_eq!(p.groups["shop/one"].active, "shop/two");
        });
        model.read_with(cx, |m, _| {
            assert_eq!(m.desk.page, desk::Page::Chat("other".into()));
            assert_eq!(m.desk.kept.consoles["shop/one"].as_deref(), Some("old"));
        });
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}
