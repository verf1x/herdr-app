//! Remote paths stay scoped to the current terminal and its connection.
mod chats;
use super::*;
use desk::remote::{self, Content, Entry, Kind, Problem, Query, Reply};
use std::sync::{Arc, Mutex};

fn terminal(scene: &mut Scene, machine: &str) {
    let m = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
    scene.cx.update(|_, cx| {
        m.update(cx, |m, cx| {
            let console =
                desk::Console::remote(format!("{machine}/t1"), "/w/shop".into(), 42).unwrap();
            m.attach_console(console, None, true, cx);
            assert_eq!(m.root(), None);
            assert_eq!(m.remote_machine(), Some(machine));
        })
    });
    scene.frame(240);
}

#[gpui::test]
fn remote_files_search_and_diffs_stay_on_the_selected_machine(cx: &mut TestAppContext) {
    let mut scene = Scene::with(cx, Head::default());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let log = requests.clone();
    let readers = Arc::new(Mutex::new(Vec::new()));
    let opened = readers.clone();
    scene.cx.update(|_, cx| {
        let reader: Arc<remote::Read> = Arc::new(move |target, stamp, query| {
            assert_eq!(target.folder, "/w/shop");
            assert_eq!(target.terminal, format!("{}/t1", target.machine));
            let connection = format!("{}-one", target.machine);
            if let Some(id) = stamp {
                assert_eq!(id, connection);
            }
            log.lock()
                .unwrap()
                .push((target.machine.clone(), query.clone()));
            let row = |kind, line| {
                Content::Entries(vec![Entry {
                    name: "stock.csv".into(),
                    detail: "order".into(),
                    kind,
                    line,
                }])
            };
            let content = match query {
                Query::Files => row(Kind::File, None),
                Query::Changes => row(Kind::Change, None),
                Query::Search(text) => {
                    assert_eq!(text, "order");
                    row(Kind::File, Some(2))
                }
                Query::Read(entry) => {
                    assert!(stamp.is_some());
                    assert_eq!(entry.name, "stock.csv");
                    if entry.kind == Kind::Change {
                        if target.machine == "site" {
                            return Err(Problem::Unavailable);
                        }
                        Content::Text("-old\n+order\n".into())
                    } else {
                        Content::Text("stock\norder\n".into())
                    }
                }
            };
            Ok(Reply {
                connection,
                content,
            })
        });
        remote::install(cx, move || {
            let read = reader.clone();
            let scoped: Arc<remote::Read> = Arc::new(move |t, id, q| read(t, id, q));
            opened.lock().unwrap().push(Arc::downgrade(&scoped));
            scoped
        });
    });
    terminal(&mut scene, "shop");
    scene.asked();
    scene.press("files-tab");
    scene.frame(240);
    assert!(scene.sees("remote-entry-0"));
    scene.press("remote-search");
    scene.write("order");
    scene.frame(300);
    assert!(
        scene.sees("remote-entry-0"),
        "{:?}",
        requests.lock().unwrap()
    );
    scene.press("remote-entry-0");
    assert!(scene.sees("remote-line-1"));
    scene.keys("cmd-s");
    scene.press("remote-back");
    scene.frame(300);
    scene.press("changes-tab");
    scene.frame(200);
    scene.press("remote-entry-0");
    assert!(scene.sees("remote-line-1"));
    terminal(&mut scene, "site");
    assert!(!scene.sees("remote-line-1"));
    scene.press("remote-entry-0");
    assert!(scene.sees("remote-state") && !scene.sees("remote-line-0"));
    scene.press("remote-refresh");
    scene.press("files-tab");
    scene.frame(240);
    scene.press("remote-entry-0");
    assert!(scene.sees("remote-line-1"));
    scene.press("remote-back");
    scene.press("remote-search");
    scene.write("order");
    scene.go(Page::New);
    scene.go(Page::Terminal("site/t1".into()));
    scene.frame(500);
    assert!(scene.sees("remote-entry-0") && !scene.sees("remote-line-1"));
    // Files, Changes, a different terminal, Files, and a return from local.
    // The global factory cannot keep a Core subscription alive on its own.
    let active = || {
        readers
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.upgrade().is_some())
            .count()
    };
    assert!(readers.lock().unwrap().len() >= 5);
    assert_eq!(active(), 1);
    scene.go(Page::New);
    scene.frame(240);
    assert_eq!(active(), 0);
    assert!(scene.asked().iter().all(|r| !matches!(
        r,
        Request::Find { .. } | Request::Grep { .. } | Request::Watch { .. }
    )));
    let calls = requests.lock().unwrap();
    assert!(
        !calls
            .iter()
            .any(|(m, query)| m == "site" && matches!(query, Query::Search(_)))
    );
    for (name, kind, line) in [
        ("shop", Kind::File, Some(2)),
        ("shop", Kind::Change, None),
        ("site", Kind::Change, None),
        ("site", Kind::File, None),
    ] {
        assert!(
            calls.iter().any(|(m, query)| m == name
                && matches!(query, Query::Read(r) if r.kind == kind && r.line == line)),
            "{calls:?}"
        );
    }
}
