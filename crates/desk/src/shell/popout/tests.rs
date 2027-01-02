use super::*;
use feed::look::Look;
use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};
use std::cell::{Cell, RefCell};
use talk::{Head, Status, Title, wire::News};

mod alerts;
mod files;
mod submissions;

struct TestKeys {
    home: &'static str,
    close_window: &'static str,
    close_thread: &'static str,
}

const KEYS: TestKeys = if cfg!(target_os = "macos") {
    TestKeys {
        home: "cmd-up",
        close_window: "cmd-w",
        close_thread: "cmd-shift-backspace",
    }
} else {
    TestKeys {
        home: "ctrl-home",
        close_window: "ctrl-w",
        close_thread: "ctrl-shift-backspace",
    }
};

#[derive(Clone)]
struct Peer {
    commands: Rc<RefCell<Vec<Request>>>,
    tx: async_channel::Sender<Word>,
}

fn replies(selected: &str) -> Vec<Word> {
    let rows = ["a", "b", "c"].map(|chat| Row {
        agent: "claude".into(),
        chat: chat.into(),
        title: Title::Words(format!("Shop {chat}")),
        opened: 1,
        updated: 1,
        project: "/work/shop".into(),
        folder: "/work/shop".into(),
        session: Some(format!("shop-{chat}")),
        status: Status::Idle,
        ..Default::default()
    });
    vec![
        Word::Here,
        Word::News(News::Rows {
            revision: [0; 2],
            rows: rows.into(),
            gone: vec![],
        }),
        Word::News(News::Chat {
            chat: selected.into(),
            start: 0,
            items: vec![],
            head: Box::new(Head::default()),
        }),
    ]
}

fn respond(peer: &Peer, chat: &str, cx: &mut TestAppContext) {
    for word in replies(chat) {
        peer.tx.try_send(word).unwrap();
    }
    cx.run_until_parked();
    let calls = peer.commands.borrow();
    assert!(
        calls.iter().any(
            |r| matches!(r,Request::Watch{chat:id}|Request::WatchFrom{chat:id,..} if id==chat)
        )
    );
    assert!(
        !calls
            .iter()
            .any(|r| r.closing().is_some()
                || matches!(r, Request::New { .. } | Request::Send { .. }))
    );
}

fn theme() -> Look {
    if std::env::var_os("HERDR_TEST_DARK").is_some() {
        Look::dark()
    } else {
        Look::light()
    }
}

fn activate(handle: WindowHandle<Shell>, cx: &mut TestAppContext) {
    handle.update(cx, |_, w, _| w.activate_window()).unwrap();
    cx.run_until_parked();
}

fn click(view: &mut VisualTestContext, id: &'static str, button: MouseButton) {
    let at = view
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"))
        .center();
    view.simulate_mouse_down(at, button, Modifiers::default());
    view.simulate_mouse_up(at, button, Modifiers::default());
    view.run_until_parked();
}

fn show(view: &mut VisualTestContext, id: &'static str) {
    click(view, id, MouseButton::Right);
    click(view, "open-thread-window", MouseButton::Left);
}

fn write(view: &mut VisualTestContext, text: &str) {
    view.simulate_input(text);
    view.run_until_parked();
}

fn window(model: &Entity<Model>, chat: &str, cx: &mut TestAppContext) -> WindowHandle<Shell> {
    model.read_with(cx, |m, _| m.windows.children[chat].handle)
}

fn field(handle: WindowHandle<Shell>, cx: &mut TestAppContext) -> String {
    handle
        .update(cx, |s, _, cx| s.composer.read(cx).draft(cx).text)
        .unwrap()
}

fn main_model(
    look: Look,
    path: std::path::PathBuf,
    links: Rc<RefCell<Vec<Peer>>>,
    cx: &mut TestAppContext,
) -> Entity<Model> {
    recording_model(look, path, links, Rc::default(), cx)
}

fn recording_model(
    look: Look,
    path: std::path::PathBuf,
    links: Rc<RefCell<Vec<Peer>>>,
    calls: Rc<RefCell<Vec<Request>>>,
    cx: &mut TestAppContext,
) -> Entity<Model> {
    cx.update(|cx| {
        gpui_base::init(cx);
        crate::keys(None, cx);
        look.install(cx)
    });
    cx.new(|cx| {
        let id = Cell::new(0);
        let mut m = Model::with_transport(
            move |request, target| {
                assert_eq!(request.submission_target().is_some(), target.is_some());
                calls.borrow_mut().push(request);
                id.set(id.get() + 1);
                id.get()
            },
            Some(path),
            || Kept {
                open: Some("a".into()),
                ..Kept::default()
            },
            cx,
        );
        m.windows.connect = Some(Rc::new(move || {
            let (tx, words) = async_channel::unbounded();
            let commands = Rc::new(RefCell::new(Vec::new()));
            links.borrow_mut().push(Peer {
                commands: commands.clone(),
                tx,
            });
            Link {
                send: Box::new(move |r, target| {
                    assert_eq!(r.submission_target().is_some(), target.is_some());
                    let mut log = commands.borrow_mut();
                    log.push(r);
                    log.len() as u64
                }),
                words,
            }
        }));
        m
    })
}

#[gpui::test]
fn viewer_commands_have_a_saved_switch_shared_with_detached_chats(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("window.json");
    let peers = Rc::new(RefCell::new(Vec::new()));
    let parent = main_model(theme(), path.clone(), peers.clone(), cx);
    let main = cx.add_window(|w, cx| Shell::new(parent.clone(), w, cx));
    let mut top = VisualTestContext::from_window(main.into(), cx);
    parent.update(cx, |m, cx| m.hear(replies("a"), cx));
    cx.run_until_parked();
    let toggle = |view: &mut VisualTestContext| {
        click(view, "preferences", MouseButton::Left);
        click(view, "search-settings", MouseButton::Left);
        write(view, "editor commands");
        click(view, "settings-viewer-commands", MouseButton::Left);
        view.simulate_keystrokes("escape");
        view.run_until_parked();
    };
    let saved = || {
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap()
    };
    toggle(&mut top);
    parent.update(cx, |m, _| m.save_now());
    assert_eq!(saved()["ignore_viewer_commands"], true);
    assert!(saved().get("ignore_panel_files").is_none());

    show(&mut top, "row-b");
    let b = window(&parent, "b", cx);
    let peer = peers.borrow()[0].clone();
    respond(&peer, "b", cx);
    let detached = b.update(cx, |s, _, _| s.model.clone()).unwrap();
    let child_settings = |cx: &TestAppContext| {
        detached.read_with(cx, |m, _| serde_json::to_value(&m.desk.kept).unwrap())
    };
    assert_eq!(child_settings(cx)["ignore_viewer_commands"], true);
    activate(main, cx);
    toggle(&mut top);
    parent.update(cx, |m, _| m.save_now());
    assert!(saved().get("ignore_viewer_commands").is_none());
    assert!(child_settings(cx).get("ignore_viewer_commands").is_none());
}

fn separate_windows(look: Look, cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("window.json");
    let peers = Rc::new(RefCell::new(Vec::new()));
    let parent = main_model(look, path.clone(), peers.clone(), cx);
    let main = cx.add_window(|w, cx| Shell::new(parent.clone(), w, cx));
    let mut top = VisualTestContext::from_window(main.into(), cx);
    parent.update(cx, |m, cx| m.hear(replies("a"), cx));
    cx.run_until_parked();
    write(&mut top, "main text");
    show(&mut top, "row-b");
    let b = window(&parent, "b", cx);
    let p = peers.borrow()[0].clone();
    respond(&p, "b", cx);
    let mut first = VisualTestContext::from_window(b.into(), cx);
    assert!(first.debug_bounds("row-a").is_none());
    assert!(first.debug_bounds("show-list").is_none());
    assert!(first.debug_bounds("return-main").is_some());
    write(&mut first, "draft for b");
    for tab in ["files-tab", "changes-tab"] {
        click(&mut first, tab, MouseButton::Left);
        assert!(first.debug_bounds("panel-content").is_some());
        assert!(top.debug_bounds("panel-content").is_none());
        click(&mut first, tab, MouseButton::Left);
        assert!(first.debug_bounds("panel-content").is_none());
    }

    // Reopening the same row only activates that window.
    show(&mut top, "row-b");
    assert_eq!(window(&parent, "b", cx), b);
    assert_eq!(peers.borrow().len(), 1);
    show(&mut top, "row-c");
    let c = window(&parent, "c", cx);
    let q = peers.borrow()[1].clone();
    respond(&q, "c", cx);
    let mut second = VisualTestContext::from_window(c.into(), cx);
    write(&mut second, "draft for c");
    let detached = b.update(cx, |s, _, _| s.model.clone()).unwrap();
    let sibling = c.update(cx, |s, _, _| s.model.clone()).unwrap();
    detached.update(cx, |m, cx| {
        m.choose_window_theme(crate::launch::WindowTheme::AtomOneDark, cx);
        m.toggle_web_preview(cx);
    });
    cx.run_until_parked();
    for model in [&parent, &detached, &sibling] {
        assert!(model.read_with(cx, |m, _| m.desk.kept.disable_web_preview));
        assert_eq!(
            model.read_with(cx, |m, _| m.desk.kept.window_theme),
            crate::launch::WindowTheme::AtomOneDark
        );
    }
    parent.update(cx, |m, cx| m.toggle_web_preview(cx));
    cx.run_until_parked();
    for model in [&detached, &sibling] {
        assert!(!model.read_with(cx, |m, _| m.desk.kept.disable_web_preview));
    }
    parent.update(cx, |m, _| {
        m.desk.kept.list.share = 0.7;
        m.desk.kept.place = Some([17., 21., 1100., 700.]);
    });
    write(&mut first, " edited");
    assert_eq!(field(b, cx), "draft for b edited");
    assert_eq!(field(c, cx), "draft for c");
    assert_eq!(field(main, cx), "main text");
    parent.update(cx, |m, _| m.save_now());
    let saved: Kept = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved.open.as_deref(), Some("a"));
    assert_eq!(saved.list.share, 0.7);
    assert_eq!(saved.place, Some([17., 21., 1100., 700.]));
    assert_eq!(saved.drafts[0].1.text, "main text");
    assert_eq!(saved.window_drafts["b"].draft.text, "draft for b edited");
    assert_eq!(saved.window_drafts["c"].draft.text, "draft for c");

    // The usual close key releases just this connection, never the chat.
    first.simulate_keystrokes(KEYS.close_window);
    cx.run_until_parked();
    assert!(!parent.read_with(cx, |m, _| m.windows.children.contains_key("b")));
    assert!(p.tx.is_closed());
    assert!(!q.tx.is_closed());
    assert!(
        !p.commands
            .borrow()
            .iter()
            .any(|r| r.closing().is_some() || matches!(r, Request::Stop { .. }))
    );
    assert_eq!(field(main, cx), "main text");
    write(&mut top, " still here");
    assert_eq!(field(main, cx), "main text still here");
    show(&mut top, "row-b");
    let again = window(&parent, "b", cx);
    let r = peers.borrow()[2].clone();
    respond(&r, "b", cx);
    assert_eq!(field(again, cx), "draft for b edited");
    // Only the explicit return changes the primary conversation.
    click(&mut second, "return-main", MouseButton::Left);
    assert!(q.tx.is_closed());
    assert_eq!(
        parent.read_with(cx, |m, _| m.desk.page.clone()),
        Page::Chat("c".into())
    );
    assert_eq!(field(main, cx), "");
    assert!(parent.read_with(cx, |m, _| m.desk.kept.window_drafts.contains_key("c")));
    // A long-running action may still hold the old model after close.
    // Its response must not overwrite edits from a newly opened window.
    let stale = again
        .update(cx, |s, w, _| {
            w.remove_window();
            s.model.clone()
        })
        .unwrap();
    cx.run_until_parked();
    assert!(r.tx.is_closed());
    show(&mut top, "row-b");
    let live = window(&parent, "b", cx);
    let last = peers.borrow()[3].clone();
    respond(&last, "b", cx);
    let mut newest = VisualTestContext::from_window(live.into(), cx);
    write(&mut newest, " fresh");
    let current = field(live, cx);
    assert!(current.contains("fresh"));
    stale.update(cx, |m, cx| {
        m.desk.keep_draft(Draft::default());
        m.save(cx);
    });
    drop(stale);
    cx.run_until_parked();
    assert_eq!(
        parent.read_with(cx, |m, _| m.desk.kept.window_drafts["b"].draft.text.clone()),
        current
    );
    // App-level actions go to the main window, never replacing this chat.
    newest.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-n"
    } else {
        "ctrl-n"
    });
    cx.run_until_parked();
    assert_eq!(parent.read_with(cx, |m, _| m.desk.page.clone()), Page::New);
    assert_eq!(field(live, cx), current);

    // A receipt retires the retry. If the editor closes before a receipt,
    // the next owner must *choose* to edit the draft, without resending it.
    newest.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(field(live, cx), "");
    let to = last
        .commands
        .borrow()
        .iter()
        .position(|r| {
            matches!(
                r,Request::Send{chat,message,..} if chat=="b" && message.text==current
            )
        })
        .unwrap() as u64
        + 1;
    assert_eq!(
        parent.read_with(cx, |m, _| m.desk.kept.window_drafts["b"].unconfirmed.len()),
        1
    );
    last.tx
        .try_send(Word::News(News::Reply { to, error: None }))
        .unwrap();
    cx.run_until_parked();
    assert!(!parent.read_with(cx, |m, _| m.desk.kept.window_drafts.contains_key("b")));
    write(&mut newest, "unconfirmed");
    newest.simulate_keystrokes("enter");
    cx.run_until_parked();
    write(&mut newest, "new draft");
    live.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    assert!(last.tx.is_closed());
    show(&mut top, "row-b");
    let recovered = window(&parent, "b", cx);
    let back = peers.borrow()[4].clone();
    respond(&back, "b", cx);
    let mut retry = VisualTestContext::from_window(recovered.into(), cx);
    assert_eq!(field(recovered, cx), "new draft");
    // Let the recovery row slide into view before clicking its button.
    retry
        .executor()
        .advance_clock(std::time::Duration::from_millis(230));
    retry.update(|w, _| w.refresh());
    retry.run_until_parked();
    click(
        &mut retry,
        "notice: Delivery wasn't confirmed. Check this conversation before sending again.",
        MouseButton::Left,
    );
    click(&mut retry, "edit-draft", MouseButton::Left);
    assert_eq!(field(recovered, cx), "unconfirmed\n\nnew draft");
    assert!(
        !back
            .commands
            .borrow()
            .iter()
            .any(|r| matches!(r, Request::Send { .. }))
    );
    recovered
        .update(cx, |s, _, cx| {
            s.model.update(cx, |m, cx| m.copy("b", None, cx));
        })
        .unwrap();
    cx.run_until_parked();
    assert!(parent.read_with(cx, |m, _| m.desk.open().is_some_and(|r| r.copy)));
    assert_eq!(field(recovered, cx), "unconfirmed\n\nnew draft");
    assert!(
        !back
            .commands
            .borrow()
            .iter()
            .any(|r| matches!(r, Request::Copy { .. }))
    );
    main.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    assert!(back.tx.is_closed());
    assert!(cx.update(|cx| cx.windows().is_empty()));
}

#[test]
fn closing_the_window_keeps_only_unsent_comments_and_restores_their_editor() {
    let mut saved = Kept::default();
    let setup = |id: &str, sent| crate::notes::Note {
        id: id.into(),
        text: "Check stock".into(),
        root: "/work/shop".into(),
        path: "cart.rs".into(),
        sent,
        ..Default::default()
    };
    saved.notes.all = vec![setup("waiting", 0), setup("sent", 12), setup("editing", 13)];
    saved.notes.hold(7, &["waiting".into()]);
    saved.notes.begun.push(setup("editing", 0));
    let row = Row {
        chat: "b".into(),
        ..Default::default()
    };
    let slot = WindowDraft::capture(&saved, &row, VecDeque::new()).unwrap();
    saved.window_drafts.insert("b".into(), slot);
    let restored = WindowDraft::initial(&saved, &row, saved.window_drafts.get("b"));
    assert_eq!(restored.notes.all.len(), 2);
    assert_eq!(restored.notes.begun.len(), 1);
    assert_eq!(
        restored.notes.waiting("/work/shop").next().unwrap().id,
        "waiting"
    );
    saved.notes.begun.clear();
    saved.notes.finish(7, Some(14));
    assert!(WindowDraft::capture(&saved, &row, VecDeque::new()).is_none());
}

#[gpui::test]
fn a_reopened_window_cannot_give_an_old_answer_to_a_new_plan(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("window.json");
    let peers = Rc::new(RefCell::new(Vec::new()));
    let parent = main_model(theme(), path.clone(), peers.clone(), cx);
    let main = cx.add_window(|w, cx| Shell::new(parent.clone(), w, cx));
    let mut top = VisualTestContext::from_window(main.into(), cx);
    parent.update(cx, |m, cx| m.hear(replies("a"), cx));
    cx.run_until_parked();
    write(&mut top, "independent draft");
    let page = |id: &str| {
        Word::News(News::Chat {
            chat: "b".into(),
            start: 0,
            items: vec![],
            head: Box::new(Head {
                status: Status::Blocked,
                asks: vec![talk::Ask {
                    id: id.into(),
                    from: None,
                    what: talk::AskWhat::Plan {
                        text: "sensitive plan".into(),
                    },
                }],
                ..Head::default()
            }),
        })
    };
    show(&mut top, "row-b");
    let b = window(&parent, "b", cx);
    let first = peers.borrow()[0].clone();
    respond(&first, "b", cx);
    let mut child = VisualTestContext::from_window(b.into(), cx);
    first.tx.try_send(page("old")).unwrap();
    cx.run_until_parked();
    write(&mut child, "private explanation");
    child.simulate_keystrokes("enter");
    cx.run_until_parked();
    let to = first
        .commands
        .borrow()
        .iter()
        .position(|r| matches!(r, Request::Answer { ask, .. } if ask == "old"))
        .unwrap() as u64
        + 1;
    first
        .tx
        .try_send(Word::News(News::Reply {
            to,
            error: Some(talk::wire::Refusal::NotReceived),
        }))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(field(b, cx), "private explanation");
    b.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    parent.update(cx, |m, _| m.save_now());
    let data = std::fs::read_to_string(path).unwrap();
    assert!(!data.contains("sensitive plan"));
    assert_eq!(data.matches("private explanation").count(), 1);
    show(&mut top, "row-b");
    let again = window(&parent, "b", cx);
    let next = peers.borrow()[1].clone();
    respond(&next, "b", cx);
    next.tx.try_send(page("new")).unwrap();
    cx.run_until_parked();
    let mut child = VisualTestContext::from_window(again.into(), cx);
    assert_eq!(field(again, cx), "");
    child.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(
        !next
            .commands
            .borrow()
            .iter()
            .any(|r| matches!(r, Request::Answer { .. }))
    );
    next.tx.try_send(replies("b").pop().unwrap()).unwrap();
    child
        .executor()
        .advance_clock(std::time::Duration::from_millis(240));
    cx.run_until_parked();
    click(&mut child, "park-draft", MouseButton::Left);
    assert_eq!(field(again, cx), "private explanation");
    assert_eq!(field(main, cx), "independent draft");
    main.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    assert!(cx.update(|cx| cx.windows().is_empty()));
}

#[gpui::test]
fn secondary_windows_leave_the_main_window_in_place_light(cx: &mut TestAppContext) {
    separate_windows(Look::light(), cx);
}

#[gpui::test]
fn secondary_windows_leave_the_main_window_in_place_dark(cx: &mut TestAppContext) {
    separate_windows(Look::dark(), cx);
}

#[gpui::test]
fn a_missing_copy_never_turns_a_private_answer_or_note_into_an_ordinary_message(
    cx: &mut TestAppContext,
) {
    let copy = Row {
        chat: "shop".into(),
        folder: "/shop".into(),
        opened: 4,
        copy: true,
        agent: "claude".into(),
        ..Default::default()
    };
    let to = Parked::new(
        copy.chat.clone(),
        copy.folder.clone(),
        copy.agent.clone(),
        Draft::default(),
    )
    .recipient();
    let mut profile = Kept::default();
    profile.drafts.push((
        copy.chat.clone(),
        Draft {
            text: "private".into(),
            files: vec![],
        },
    ));
    profile.answer_for.insert(copy.chat.clone(), to);
    profile
        .draft_owners
        .insert(copy.chat.clone(), DraftOwner::new(&copy, None));
    profile.notes.begun.push(crate::notes::Note {
        text: "comment".into(),
        ..Default::default()
    });
    let slot = WindowDraft::capture(&profile, &copy, VecDeque::new()).unwrap();
    profile.window_drafts.insert(copy.chat.clone(), slot);
    profile.folder.clone_from(&copy.folder);
    profile.agent.clone_from(&copy.agent);
    let model = cx.new(|cx| Model::with_initial(|_| 1, None, || profile, cx));
    model.update(cx, |m, _| {
        m.desk.here();
        m.desk.rows_came(Vec::new(), &[]);
        assert!(m.desk.kept.drafts.is_empty());
        assert_eq!(m.desk.kept.parked.len(), 1);
        assert_eq!(m.desk.kept.window_drafts["shop"].notes.begun.len(), 1);
        assert!(m.park_label().is_none());
    });
}

/// Profiles from before owners were recorded name only the thread, and its
/// first opening may have moved on while no window was looking.
#[test]
fn a_draft_without_an_owner_returns_to_the_thread_it_names() {
    let row = Row {
        chat: "shop".into(),
        folder: "/shop".into(),
        opened: 4,
        ..Default::default()
    };
    let mut kept = serde_json::from_value::<Kept>(serde_json::json!({
        "selected_session":{"chat":"shop","created":3,"agent":"claude","folder":"/shop",
            "session":"tea","project":"/shop","title":"Tea","updated":3},
        "drafts":[["shop",{"text":"main text","files":[]}]],
        "window_drafts":{
            "shop":{"draft":{"text":"window text","files":["/shop/tea.md"]}},
            "site":{"unidentified":true,"draft":{"text":"another","files":[]}}
        }
    }))
    .unwrap();
    kept.check_draft_owner(&row);
    assert_eq!(kept.drafts[0].1.text, "main text");
    assert!(kept.parked.is_empty() && kept.draft_owners["shop"].owns(&row));
    let slot = kept.window_slot(&row).unwrap();
    assert_eq!(slot, "shop");
    assert_eq!(Windows::default().reserve(&kept, &row), "shop");
    let opened = WindowDraft::initial(&kept, &row, kept.window_drafts.get(slot));
    assert_eq!(opened.drafts[0].1.text, "window text");
    assert_eq!(opened.drafts[0].1.files, ["/shop/tea.md"]);
    let site = Row {
        chat: "site".into(),
        ..row.clone()
    };
    assert_eq!(kept.window_slot(&site).unwrap(), "site");
    // An owner on record still keeps its words from another thread.
    let other = Row {
        opened: 9,
        ..row.clone()
    };
    kept.window_drafts.get_mut("shop").unwrap().owner = Some(DraftOwner::new(&other, None));
    assert!(kept.window_slot(&row).is_none());
}

#[test]
fn at_capacity_the_existing_window_drafts_stay_reachable() {
    let mut saved = Kept::default();
    for i in 0..DRAFTS {
        saved.window_drafts.insert(
            format!("shop-{i}"),
            WindowDraft {
                draft: Draft {
                    text: "work".into(),
                    files: vec![],
                },
                ..Default::default()
            },
        );
    }
    let windows = Windows::default();
    assert!(!windows.room(&saved, "site"));
    assert!(windows.room(&saved, "shop-0"));
    let mut row = Row {
        chat: "shop-0".into(),
        opened: 1,
        ..Default::default()
    };
    saved.window_drafts.get_mut("shop-0").unwrap().owner = Some(DraftOwner::new(&row, None));
    assert!(windows.room(&saved, &windows.reserve(&saved, &row)));
    row.opened = 2;
    assert!(!windows.room(&saved, &windows.reserve(&saved, &row)));
    row.original = Some(1);
    assert!(windows.room(&saved, &windows.reserve(&saved, &row)));
    assert_eq!(saved.window_drafts.len(), DRAFTS);
    saved.window_drafts.remove("shop-0");
    assert!(windows.room(&saved, "site"));
}

#[gpui::test]
fn comparing_different_checkouts_opens_a_second_window(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let peers = Rc::new(RefCell::new(Vec::new()));
    let parent = main_model(theme(), temp.path().join("window.json"), peers.clone(), cx);
    let main = cx.add_window(|w, cx| Shell::new(parent.clone(), w, cx));
    let mut words = replies("a");
    for word in &mut words {
        if let Word::News(News::Rows { rows, .. }) = word {
            rows[1].checkout = "/work/linked".into();
        }
    }
    parent.update(cx, |m, cx| m.hear(words, cx));
    cx.run_until_parked();
    main.update(cx, |_, w, cx| {
        parent.update(cx, |m, cx| {
            m.inspect_chats("a".into(), Some("b".into()), w, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        parent.read_with(cx, |m, _| m.desk.page.clone()),
        Page::Chat("a".into())
    );
    assert_eq!(peers.borrow().len(), 1);
    let _ = window(&parent, "b", cx);
}

#[test]
fn detached_chat_respects_disabled_web_previews() {
    let saved = Kept {
        disable_web_preview: true,
        ..Default::default()
    };
    let child = WindowDraft::initial(&saved, &Row::default(), None);
    assert!(child.disable_web_preview);
}
