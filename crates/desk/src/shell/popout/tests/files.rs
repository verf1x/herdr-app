//! Real editors in a main and a thread window on one checkout.
use super::*;
use std::fs;
use std::path::Path;

struct Desktop {
    model: Entity<Model>,
    main: WindowHandle<Shell>,
    top: VisualTestContext,
    peers: Rc<RefCell<Vec<Peer>>>,
    calls: Rc<RefCell<Vec<Request>>>,
    root: String,
    opened: u64,
    original: Option<u64>,
}

fn data(root: &str, opened: u64, original: Option<u64>) -> Vec<Word> {
    let mut batch = replies("a");
    for word in &mut batch {
        if let Word::News(News::Rows { rows, .. }) = word {
            for row in rows {
                row.folder = root.into();
                row.project = root.into();
                row.checkout = root.into();
                row.opened = opened;
                row.original = original;
            }
        }
    }
    batch
}

impl Desktop {
    fn new(home: &Path, root: &Path, opened: u64, cx: &mut TestAppContext) -> Self {
        Self::start(home, root, opened, None, cx)
    }

    fn start(
        home: &Path,
        root: &Path,
        opened: u64,
        original: Option<u64>,
        cx: &mut TestAppContext,
    ) -> Self {
        let peers = Rc::new(RefCell::new(Vec::new()));
        let calls = Rc::new(RefCell::new(Vec::new()));
        let model = recording_model(
            theme(),
            home.join("window.json"),
            peers.clone(),
            calls.clone(),
            cx,
        );
        let main = cx.add_window(|w, cx| Shell::new(model.clone(), w, cx));
        let top = VisualTestContext::from_window(main.into(), cx);
        top.simulate_resize(size(px(1350.), px(900.)));
        activate(main, cx);
        let root = client::place::wire(root);
        model.update(cx, |m, cx| m.hear(data(&root, opened, original), cx));
        cx.run_until_parked();
        Self {
            model,
            main,
            top,
            peers,
            calls,
            root,
            opened,
            original,
        }
    }

    fn separate(&mut self, cx: &mut TestAppContext) -> VisualTestContext {
        show(&mut self.top, "row-a");
        let child = window(&self.model, "a", cx);
        let peer = self.peers.borrow().last().unwrap().clone();
        for word in data(&self.root, self.opened, self.original) {
            peer.tx.try_send(word).unwrap();
        }
        activate(child, cx);
        let other = VisualTestContext::from_window(child.into(), cx);
        other.simulate_resize(size(px(1350.), px(900.)));
        cx.run_until_parked();
        other
    }

    fn lose_chat(&mut self, cx: &mut TestAppContext) {
        let gone = || {
            Word::News(News::Rows {
                revision: [0; 2],
                rows: vec![],
                gone: vec!["a".into()],
            })
        };
        self.peers
            .borrow()
            .last()
            .unwrap()
            .tx
            .try_send(gone())
            .unwrap();
        self.model.update(cx, |m, cx| m.hear([gone()], cx));
        cx.run_until_parked();
        activate(self.main, cx);
        assert!(
            self.model
                .read_with(cx, |m, _| !m.windows.children.contains_key("a"))
        );
    }

    fn close(self, cx: &mut TestAppContext) {
        self.model.update(cx, |m, _| m.save_now());
        self.main.update(cx, |_, w, _| w.remove_window()).unwrap();
        drop(self);
        cx.run_until_parked();
        assert!(cx.update(|cx| cx.windows().is_empty()));
    }
}

fn press(view: &mut VisualTestContext, id: &'static str) {
    click(view, id, MouseButton::Left);
}

fn cart(view: &mut VisualTestContext) {
    if view.debug_bounds("files").is_none() {
        press(view, "files-tab");
    }
    press(view, "leaf-0");
    assert!(view.debug_bounds("paper-body").is_some());
}

fn type_into(view: &mut VisualTestContext, text: &str) {
    press(view, "paper-body");
    view.simulate_keystrokes(KEYS.home);
    write(view, text);
    assert!(view.debug_bounds("paper-save").is_some());
}

#[gpui::test]
fn a_deleted_empty_copy_offers_both_messages_only_on_a_matching_new_page(cx: &mut TestAppContext) {
    deleted_copy(false, cx);
}

#[gpui::test]
fn exchanging_a_nonempty_new_field_cycles_through_all_three_messages(cx: &mut TestAppContext) {
    deleted_copy(true, cx);
}

fn copy(model: &Entity<Model>, cx: &mut TestAppContext) {
    model.update(cx, |m, cx| {
        let mut row = m.desk.row("a").unwrap().clone();
        row.copy = true;
        row.session = None;
        m.hear(
            [Word::News(News::Rows {
                revision: [0; 2],
                rows: vec![row],
                gone: vec![],
            })],
            cx,
        );
    });
    cx.run_until_parked();
}

fn switch_from_copy(desk: &mut Desktop, cx: &mut TestAppContext) {
    activate(desk.main, cx);
    press(&mut desk.top, "row-b");
    assert_eq!(
        desk.model.read_with(cx, |m, _| m.desk.page.clone()),
        Page::Chat("b".into())
    );
}

#[gpui::test]
fn navigation_reclaims_an_empty_copy_after_the_last_window_is_closed(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    copy(&desk.model, cx);
    let mut other = desk.separate(cx);
    let child = window(&desk.model, "a", cx);
    copy(&child.update(cx, |s, _, _| s.model.clone()).unwrap(), cx);
    other.simulate_keystrokes(KEYS.close_window);
    cx.run_until_parked();
    assert!(desk.peers.borrow()[0].tx.is_closed());
    switch_from_copy(&mut desk, cx);
    assert!(desk.top.debug_bounds("row-a").is_none());
    assert!(desk.calls.borrow().iter().any(|r| matches!(r,Request::CloseIf {chat,copy:true,mode: talk::wire::CloseMode::Sweep,..} if chat == "a")));
    desk.close(cx);
}

#[gpui::test]
fn navigation_keeps_an_empty_copy_while_another_window_is_open(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    copy(&desk.model, cx);
    let mut other = desk.separate(cx);
    let child = window(&desk.model, "a", cx);
    copy(&child.update(cx, |s, _, _| s.model.clone()).unwrap(), cx);
    switch_from_copy(&mut desk, cx);
    assert!(desk.top.debug_bounds("row-a").is_some());
    assert!(!desk.calls.borrow().iter().any(|r| r.closing() == Some("a")));
    assert!(!desk.peers.borrow()[0].tx.is_closed());
    activate(child, cx);
    other.simulate_keystrokes(KEYS.close_window);
    cx.run_until_parked();
    activate(desk.main, cx);
    press(&mut desk.top, "row-a");
    switch_from_copy(&mut desk, cx);
    assert!(desk.top.debug_bounds("row-a").is_none());
    assert_eq!(
        desk.calls
            .borrow()
            .iter()
            .filter(|r| r.closing() == Some("a"))
            .count(),
        1
    );
    desk.close(cx);
}

#[gpui::test]
fn navigation_respects_the_closed_windows_own_copy_draft(cx: &mut TestAppContext) {
    for parked in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let shop = tempfile::tempdir().unwrap();
        let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
        copy(&desk.model, cx);
        let mut other = desk.separate(cx);
        let child = window(&desk.model, "a", cx);
        copy(&child.update(cx, |s, _, _| s.model.clone()).unwrap(), cx);
        write(&mut other, "cart");
        if parked {
            press(&mut other, "park-draft");
        }
        other.simulate_keystrokes(KEYS.close_window);
        cx.run_until_parked();
        assert!(desk.peers.borrow()[0].tx.is_closed());
        switch_from_copy(&mut desk, cx);
        assert!(desk.top.debug_bounds("row-a").is_some());
        assert!(!desk.calls.borrow().iter().any(|r| r.closing() == Some("a")));
        assert_eq!(field(desk.main, cx), "");
        let mut other = desk.separate(cx);
        if parked {
            press(&mut other, "park-draft");
        }
        assert_eq!(field(window(&desk.model, "a", cx), cx), "cart");
        desk.close(cx);
    }
}

#[gpui::test]
fn closing_a_copy_in_main_keeps_the_other_windows_message_and_file(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let path = shop.path().join("cart.txt");
    fs::write(&path, "order").unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    copy(&desk.model, cx);
    write(&mut desk.top, "main request");
    let mut other = desk.separate(cx);
    let child = window(&desk.model, "a", cx);
    copy(&child.update(cx, |s, _, _| s.model.clone()).unwrap(), cx);
    write(&mut other, "second request");
    cart(&mut other);
    type_into(&mut other, "extra ");
    activate(desk.main, cx);
    desk.top.simulate_keystrokes(KEYS.close_window);
    let to = desk
        .calls
        .borrow()
        .iter()
        .position(|r| r.closing() == Some("a"))
        .unwrap() as u64
        + 1;
    desk.lose_chat(cx);
    drop(other);
    desk.model.update(cx, |m, cx| {
        m.hear([Word::News(News::Reply { to, error: None })], cx);
        m.go(Page::New, cx);
    });
    cx.run_until_parked();
    press(&mut desk.top, "park-draft");
    assert_eq!(field(desk.main, cx), "second request");
    press(&mut desk.top, "park-draft");
    assert_eq!(field(desk.main, cx), "");
    cart(&mut desk.top);
    press(&mut desk.top, "recover-file-draft");
    press(&mut desk.top, "paper-save");
    assert_eq!(fs::read_to_string(path).unwrap(), "extra order");
    desk.close(cx);
}

#[gpui::test]
fn closing_the_window_keeps_its_field_but_closing_the_copy_discards_only_its_own(
    cx: &mut TestAppContext,
) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    copy(&desk.model, cx);
    write(&mut desk.top, "main request");
    let mut other = desk.separate(cx);
    let child = window(&desk.model, "a", cx);
    copy(&child.update(cx, |s, _, _| s.model.clone()).unwrap(), cx);
    write(&mut other, "second request");
    other.simulate_keystrokes(KEYS.close_window);
    cx.run_until_parked();
    let closed = |r: &Request| r.closing() == Some("a");
    assert!(!desk.peers.borrow()[0].commands.borrow().iter().any(closed));
    assert!(desk.peers.borrow()[0].tx.is_closed());
    activate(desk.main, cx);
    let mut other = desk.separate(cx);
    let child = window(&desk.model, "a", cx);
    copy(&child.update(cx, |s, _, _| s.model.clone()).unwrap(), cx);
    assert_eq!(field(child, cx), "second request");
    other.simulate_keystrokes(KEYS.close_thread);
    cx.run_until_parked();
    let child = desk.peers.borrow()[1].clone();
    let to = desk.calls.borrow().iter().position(closed);
    assert!(
        to.is_some(),
        "child sent Close = {}, child already disconnected = {}",
        child.commands.borrow().iter().any(closed),
        child.tx.is_closed()
    );
    assert!(!child.commands.borrow().iter().any(closed));
    desk.model.update(cx, |m, cx| {
        m.hear(
            [
                Word::News(News::Rows {
                    revision: [0; 2],
                    rows: vec![],
                    gone: vec!["a".into()],
                }),
                Word::News(News::Reply {
                    to: to.unwrap() as u64 + 1,
                    error: None,
                }),
            ],
            cx,
        );
        m.go(Page::New, cx);
    });
    activate(desk.main, cx);
    press(&mut desk.top, "park-draft");
    assert_eq!(field(desk.main, cx), "main request");
    press(&mut desk.top, "park-draft");
    assert_eq!(field(desk.main, cx), "");
    desk.close(cx);
}

fn deleted_copy(nonempty: bool, cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    copy(&desk.model, cx);
    write(&mut desk.top, "main request");
    let mut other = desk.separate(cx);
    let child = window(&desk.model, "a", cx);
    let extra = child.update(cx, |s, _, _| s.model.clone()).unwrap();
    copy(&extra, cx);
    if !nonempty {
        write(&mut other, "set aside");
        press(&mut other, "park-draft");
    }
    write(&mut other, "second request");
    desk.lose_chat(cx);
    drop(other);
    drop(extra);
    desk.close(cx);
    let mut desk = Desktop::new(home.path(), shop.path(), 2, cx);
    desk.model
        .update(cx, |m, cx| m.go(Page::Chat("a".into()), cx));
    cx.run_until_parked();
    assert_eq!(field(desk.main, cx), "");
    assert!(desk.top.debug_bounds("park-draft").is_none());
    desk.model.update(cx, |m, cx| {
        m.desk.kept.agent = "codex".into();
        m.go(Page::New, cx);
    });
    cx.run_until_parked();
    assert!(desk.top.debug_bounds("park-draft").is_none());
    desk.model.update(cx, |m, cx| {
        m.desk.kept.agent = "claude".into();
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(field(desk.main, cx), "");
    if nonempty {
        write(&mut desk.top, "Third");
    }
    press(&mut desk.top, "park-draft");
    assert_eq!(field(desk.main, cx), "main request");
    press(&mut desk.top, "park-draft");
    assert_eq!(field(desk.main, cx), "second request");
    press(&mut desk.top, "park-draft");
    assert_eq!(
        field(desk.main, cx),
        if nonempty { "Third" } else { "set aside" }
    );
    press(&mut desk.top, "park-draft");
    assert_eq!(field(desk.main, cx), "main request");
    desk.close(cx);
}

#[gpui::test]
fn the_first_message_makes_all_earlier_drafts_wait_for_a_real_reopen(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    copy(&desk.model, cx);
    write(&mut desk.top, "main request");
    press(&mut desk.top, "park-draft");
    let mut other = desk.separate(cx);
    let child = window(&desk.model, "a", cx);
    copy(&child.update(cx, |s, _, _| s.model.clone()).unwrap(), cx);
    write(&mut other, "second request");
    // A different client sent a first message. The main window hears
    // about it before either editor learns that the thread was closed.
    desk.model
        .update(cx, |m, cx| m.hear(data(&desk.root, 1, None), cx));
    desk.lose_chat(cx);
    drop(other);
    desk.model.update(cx, |m, cx| {
        m.desk.kept.agent = "claude".into();
        m.go(Page::New, cx);
        assert_eq!(m.desk.kept.folder, desk.root);
    });
    cx.run_until_parked();
    assert!(desk.top.debug_bounds("park-draft").is_none());
    desk.close(cx);
    let mut desk = Desktop::start(home.path(), shop.path(), 3, Some(1), cx);
    desk.model.update(cx, |m, cx| {
        m.go(Page::Chat("a".into()), cx);
        m.hear([replies("a").pop().unwrap()], cx);
        assert!(m.can_insert());
    });
    cx.run_until_parked();
    press(&mut desk.top, "park-draft");
    assert_eq!(field(desk.main, cx), "main request");
    let _other = desk.separate(cx);
    assert_eq!(field(window(&desk.model, "a", cx), cx), "second request");
    desk.close(cx);
}

#[gpui::test]
fn a_close_from_another_client_and_reopen_restores_both_editors(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let path = shop.path().join("cart.txt");
    fs::write(&path, "order").unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    let mut other = desk.separate(cx);
    write(&mut other, "one new receipt");
    cart(&mut other);
    type_into(&mut other, "second ");
    desk.lose_chat(cx);
    drop(other);
    desk.close(cx);
    let mut desk = Desktop::start(home.path(), shop.path(), 3, Some(1), cx);
    desk.model
        .update(cx, |m, cx| m.go(Page::Chat("a".into()), cx));
    cx.run_until_parked();
    cart(&mut desk.top);
    assert!(desk.top.debug_bounds("recover-file-draft").is_none());
    let mut other = desk.separate(cx);
    assert_eq!(field(window(&desk.model, "a", cx), cx), "one new receipt");
    cart(&mut other);
    press(&mut other, "paper-save");
    assert_eq!(fs::read_to_string(&path).unwrap(), "second order");
    desk.close(cx);
}

#[gpui::test]
fn a_terminal_with_the_same_time_in_another_folder_does_not_inherit_the_window(
    cx: &mut TestAppContext,
) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let site = tempfile::tempdir().unwrap();
    fs::write(shop.path().join("cart.txt"), "order").unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    let mut other = desk.separate(cx);
    write(&mut other, "second request");
    cart(&mut other);
    type_into(&mut other, "second ");
    drop(other);
    desk.close(cx);
    let mut desk = Desktop::new(home.path(), site.path(), 1, cx);
    let line = desk
        .model
        .read_with(cx, |m, _| m.window_choice("a").unwrap());
    assert_eq!(
        line,
        crate::menu::Line::pick(
            tr::OPEN_WINDOW.get(),
            false,
            crate::menu::Do::ThreadWindow("a".into())
        )
        .with("external-link")
    );
    let _other = desk.separate(cx);
    assert_eq!(field(window(&desk.model, "a", cx), cx), "");
    desk.close(cx);
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    let mut other = desk.separate(cx);
    assert_eq!(field(window(&desk.model, "a", cx), cx), "second request");
    cart(&mut other);
    assert!(other.debug_bounds("paper-save").is_some());
    desk.close(cx);
}

#[gpui::test]
fn a_reused_thread_name_never_inherits_a_separate_message(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    let mut other = desk.separate(cx);
    write(&mut other, "one new receipt");
    drop(other);
    desk.close(cx);
    let mut desk = Desktop::new(home.path(), shop.path(), 2, cx);
    let mut other = desk.separate(cx);
    assert_eq!(field(window(&desk.model, "a", cx), cx), "");
    write(&mut other, "another order");
    drop(other);
    desk.close(cx);
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    let _other = desk.separate(cx);
    assert_eq!(field(window(&desk.model, "a", cx), cx), "one new receipt");
    desk.close(cx);
}

#[gpui::test]
fn a_pending_transfer_stops_on_navigation_and_when_its_owner_returns(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let path = shop.path().join("cart.txt");
    fs::write(&path, "order").unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    let mut other = desk.separate(cx);
    cart(&mut other);
    type_into(&mut other, "second ");
    drop(other);
    desk.close(cx);
    let mut desk = Desktop::new(home.path(), shop.path(), 2, cx);
    cart(&mut desk.top);
    let begin = |desk: &mut Desktop, cx: &mut TestAppContext| {
        let position = desk
            .top
            .debug_bounds("recover-file-draft")
            .unwrap()
            .center();
        desk.top
            .simulate_mouse_down(position, MouseButton::Left, Modifiers::default());
        // Dispatch the press, but let the other window get in before I/O
        // can finish and the UI executor can accept the transfer.
        cx.test_window(desk.main.into())
            .simulate_input(gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                position,
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: 1,
            }));
    };
    begin(&mut desk, cx);
    desk.top.deactivate_window();
    cx.run_until_parked();
    activate(desk.main, cx);
    assert!(desk.top.debug_bounds("paper-save").is_none());
    begin(&mut desk, cx);
    desk.model
        .update(cx, |m, cx| m.go(Page::Chat("b".into()), cx));
    cx.run_until_parked();
    desk.model
        .update(cx, |m, cx| m.go(Page::Chat("a".into()), cx));
    cx.run_until_parked();
    assert!(desk.top.debug_bounds("paper-save").is_none());
    begin(&mut desk, cx);
    desk.opened = 3;
    desk.original = Some(1);
    desk.model.update(cx, |m, cx| {
        m.hear(data(&desk.root, desk.opened, desk.original), cx)
    });
    cx.run_until_parked();
    assert!(desk.top.debug_bounds("recover-file-draft").is_none());
    assert!(desk.top.debug_bounds("paper-save").is_none());
    let mut other = desk.separate(cx);
    cart(&mut other);
    press(&mut other, "paper-save");
    assert_eq!(fs::read_to_string(&path).unwrap(), "second order");
    desk.close(cx);
}

#[gpui::test]
fn a_lost_windows_file_is_available_only_by_an_explicit_local_action(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let path = shop.path().join("cart.txt");
    fs::write(&path, "order").unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    let mut other = desk.separate(cx);
    cart(&mut other);
    type_into(&mut other, "second ");
    drop(other);
    desk.close(cx);
    let mut desk = Desktop::new(home.path(), shop.path(), 2, cx);
    let mut other = desk.separate(cx);
    cart(&mut other);
    assert!(other.debug_bounds("recover-file-draft").is_none());
    assert!(other.debug_bounds("paper-save").is_none());
    press(&mut other, "return-main");
    drop(other);
    activate(desk.main, cx);
    cart(&mut desk.top);
    assert!(desk.top.debug_bounds("paper-save").is_none());
    press(&mut desk.top, "recover-file-draft");
    assert!(desk.top.debug_bounds("paper-save").is_some());
    assert_eq!(fs::read_to_string(&path).unwrap(), "order");
    desk.close(cx);
    let mut desk = Desktop::new(home.path(), shop.path(), 2, cx);
    cart(&mut desk.top);
    press(&mut desk.top, "paper-save");
    assert_eq!(fs::read_to_string(&path).unwrap(), "second order");
    assert!(!blocked(&desk, "cart.txt", cx));
    desk.close(cx);
}

#[gpui::test]
fn a_failed_transfer_keeps_the_only_copy_and_does_not_advance_the_base(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let path = shop.path().join("cart.txt");
    fs::write(&path, "order").unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    let mut other = desk.separate(cx);
    cart(&mut other);
    type_into(&mut other, "second ");
    drop(other);
    desk.close(cx);
    let mut desk = Desktop::new(home.path(), shop.path(), 2, cx);
    cart(&mut desk.top);
    let folder = home.path().join("edits");
    let spare = home.path().join("aside");
    fs::rename(&folder, &spare).unwrap();
    fs::write(&folder, "not a directory").unwrap();
    press(&mut desk.top, "recover-file-draft");
    assert!(desk.top.debug_bounds("paper-save").is_none());
    assert!(desk.top.debug_bounds("recover-file-draft").is_some());
    fs::remove_file(&folder).unwrap();
    fs::rename(&spare, &folder).unwrap();
    desk.close(cx);
    let mut desk = Desktop::new(home.path(), shop.path(), 2, cx);
    cart(&mut desk.top);
    fs::write(&path, "changed by a colleague").unwrap();
    press(&mut desk.top, "recover-file-draft");
    assert_eq!(fs::read_to_string(&path).unwrap(), "changed by a colleague");
    assert!(desk.top.debug_bounds("keep-mine").is_some());
    desk.close(cx);
    let mut desk = Desktop::new(home.path(), shop.path(), 2, cx);
    cart(&mut desk.top);
    press(&mut desk.top, "keep-mine");
    assert_eq!(fs::read_to_string(&path).unwrap(), "second order");
    assert!(!blocked(&desk, "cart.txt", cx));
    desk.close(cx);
}

#[gpui::test]
fn returning_to_main_keeps_a_separate_edit_and_its_original_version(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let path = shop.path().join("cart.txt");
    fs::write(&path, "order").unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    cart(&mut desk.top);
    type_into(&mut desk.top, "main ");
    let mut other = desk.separate(cx);
    cart(&mut other);
    type_into(&mut other, "second ");
    // Close before the 700 ms timer. Saving the first copy must never
    // remove the second or silently advance its base version.
    press(&mut other, "return-main");
    drop(other);
    activate(desk.main, cx);
    assert_eq!(fs::read_to_string(&path).unwrap(), "order");
    press(&mut desk.top, "paper-save");
    assert_eq!(fs::read_to_string(&path).unwrap(), "main order");
    desk.close(cx);
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    let mut other = desk.separate(cx);
    cart(&mut other);
    assert!(other.debug_bounds("take-theirs").is_some());
    press(&mut other, "keep-mine");
    assert_eq!(fs::read_to_string(&path).unwrap(), "second order");
    desk.close(cx);
}

fn blocked(desk: &Desktop, path: &str, cx: &mut TestAppContext) -> bool {
    let file = talk::Changed {
        path: path.into(),
        how: talk::How::Changed,
        added: 1,
        removed: 1,
        version: "1".into(),
    };
    let reason = desk.model.read_with(cx, |m, cx| {
        crate::files::FilesView::review_conflict(&m.desk, &desk.root, &[file], cx)
    });
    if let Some(warning) = reason {
        assert!(
            warning.contains("Shop a") && warning.contains(path),
            "{warning}"
        );
        true
    } else {
        false
    }
}

#[gpui::test]
fn a_closed_edit_still_protects_its_file_from_restore_and_rewind(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let path = shop.path().join("cart.txt");
    fs::write(&path, "order").unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    let mut other = desk.separate(cx);
    cart(&mut other);
    type_into(&mut other, "second ");
    assert!(blocked(&desk, "cart.txt", cx));
    press(&mut other, "return-main");
    drop(other);
    activate(desk.main, cx);
    assert!(!blocked(&desk, "other.txt", cx));
    assert!(blocked(&desk, "cart.txt", cx), "closed window");
    desk.close(cx);
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    assert!(blocked(&desk, "cart.txt", cx), "after restart");
    let mut other = desk.separate(cx);
    cart(&mut other);
    press(&mut other, "paper-save");
    assert_eq!(fs::read_to_string(&path).unwrap(), "second order");
    assert!(!blocked(&desk, "cart.txt", cx));
    desk.close(cx);
}

#[gpui::test]
fn a_successful_save_after_close_retires_only_the_submitted_draft(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let path = shop.path().join("cart.txt");
    fs::write(&path, "order").unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    let mut other = desk.separate(cx);
    cart(&mut other);
    type_into(&mut other, "second ");
    let child = window(&desk.model, "a", cx);
    child
        .update(cx, |s, w, cx| {
            s.files.update(cx, |files, cx| files.save(w, cx));
            w.remove_window();
        })
        .unwrap();
    drop(other);
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&path).unwrap(), "second order");
    assert!(!blocked(&desk, "cart.txt", cx), "save finished after close");
    desk.close(cx);
    let desk = Desktop::new(home.path(), shop.path(), 1, cx);
    assert!(!blocked(&desk, "cart.txt", cx), "stale draft after restart");
    desk.close(cx);
}

#[gpui::test]
fn both_editors_survive_disconnect_and_quit_without_giving_a_reused_id_the_old_text(
    cx: &mut TestAppContext,
) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let path = shop.path().join("cart.txt");
    fs::write(&path, "order").unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    cart(&mut desk.top);
    type_into(&mut desk.top, "main ");
    let mut other = desk.separate(cx);
    cart(&mut other);
    type_into(&mut other, "extra ");
    let peer = desk.peers.borrow().last().unwrap().clone();
    peer.tx.try_send(Word::Away("offline".into())).unwrap();
    cx.run_until_parked();
    for word in data(&desk.root, 1, None) {
        peer.tx.try_send(word).unwrap();
    }
    cx.run_until_parked();
    assert!(other.debug_bounds("paper-save").is_some());
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(750));
    cx.run_until_parked();
    drop(other);
    desk.close(cx);
    let mut desk = Desktop::new(home.path(), shop.path(), 2, cx);
    let mut other = desk.separate(cx);
    cart(&mut other);
    assert!(other.debug_bounds("paper-save").is_none());
    drop(other);
    desk.close(cx);
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    let mut other = desk.separate(cx);
    cart(&mut other);
    press(&mut other, "paper-save");
    assert_eq!(fs::read_to_string(&path).unwrap(), "extra order");
    activate(desk.main, cx);
    cart(&mut desk.top);
    assert!(desk.top.debug_bounds("take-theirs").is_some());
    press(&mut desk.top, "keep-mine");
    assert_eq!(fs::read_to_string(&path).unwrap(), "main order");
    desk.close(cx);
}

#[path = "../../../../tests/support/repositories.rs"]
mod repositories;

#[gpui::test]
fn files_and_changes_in_a_thread_window_validate_their_own_member(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let home = client::Home::at(temp.path().join("profile")).unwrap();
    let paths = repositories::pair(&home);
    let plan =
        client::place::worktree::group::Plan::new(home.path(), "0123456789abcdef", &paths).unwrap();
    let root = Path::new(plan.root());
    let members = plan.create().unwrap();
    let (api, site) = (&members[0], &members[1]);
    let state = home.path().join("window.json");
    for _ in 0..2 {
        let mut desk = Desktop::new(home.path(), root, 1, cx);
        if desk.top.debug_bounds("files").is_none() {
            press(&mut desk.top, "files-tab");
        }
        assert_eq!(
            desk.model.read_with(cx, |m, _| m.root()).as_ref(),
            Some(api)
        );
        let mut other = desk.separate(cx);
        let child = window(&desk.model, "a", cx);
        let model = child.update(cx, |s, _, _| s.model.clone()).unwrap();
        assert!(model.read_with(cx, |m, _| m.home_folder().is_none()));
        desk.model.update(cx, |m, _| m.save_now());
        let before = fs::read(&state).unwrap();
        press(&mut other, "changes-tab");
        let peer = desk.peers.borrow().last().unwrap().clone();
        peer.tx
            .try_send(Word::News(News::Changes {
                folder: api.clone(),
                changes: Ok(Box::new(talk::Changes {
                    work: vec![talk::Changed {
                        path: "stock.txt".into(),
                        how: talk::How::Changed,
                        added: 1,
                        removed: 1,
                        version: "1".into(),
                    }],
                    ..Default::default()
                })),
            }))
            .unwrap();
        cx.run_until_parked();
        assert!(other.debug_bounds("file-0").is_some());
        assert!(other.debug_bounds("agent-review").is_none());
        press(&mut other, "files-tab");
        assert!(other.debug_bounds("tree-name").is_some(), "member selector");
        press(&mut other, "tree-name");
        press(&mut other, "member-site");
        assert_eq!(model.read_with(cx, |m, _| m.root()).as_ref(), Some(site));
        press(&mut other, "changes-tab");
        assert!(
            peer.commands
                .borrow()
                .iter()
                .any(|r| matches!(r,Request::Changes{folder} if folder==site))
        );
        peer.tx
            .try_send(Word::News(News::Changes {
                folder: site.clone(),
                changes: Ok(Box::new(talk::Changes::default())),
            }))
            .unwrap();
        cx.run_until_parked();
        press(&mut other, "tree");
        assert!(other.debug_bounds("member-api").is_some());
        model.update(cx, |m, _| m.save_now());
        assert_eq!(fs::read(&state).unwrap(), before);
        activate(desk.main, cx);
        assert_eq!(
            desk.model.read_with(cx, |m, _| m.root()).as_ref(),
            Some(api)
        );
        desk.close(cx);
    }
    fs::rename(site, root.join("moved")).unwrap();
    fs::create_dir(site).unwrap();
    let mut desk = Desktop::new(home.path(), root, 1, cx);
    let mut other = desk.separate(cx);
    press(&mut other, "files-tab");
    assert!(other.debug_bounds("leaf-0").is_none());
    press(&mut other, "changes-tab");
    let child = window(&desk.model, "a", cx);
    assert!(
        child
            .update(cx, |s, _, cx| s.model.read(cx).root())
            .unwrap()
            .is_none()
    );
    let peer = desk.peers.borrow().last().unwrap().clone();
    assert!(
        !peer
            .commands
            .borrow()
            .iter()
            .any(|r| matches!(r, Request::Changes { .. }))
    );
    desk.close(cx);
}

#[derive(Clone, Copy)]
enum Replacement {
    Missing,
    Binary,
    Folder,
}

fn conflict(desk: &Desktop, path: &str, cx: &mut TestAppContext) -> Option<String> {
    let file = talk::Changed {
        path: path.into(),
        how: talk::How::Changed,
        added: 1,
        removed: 1,
        version: "1".into(),
    };
    desk.model.read_with(cx, |m, cx| {
        crate::files::FilesView::review_conflict(&m.desk, &desk.root, &[file], cx)
    })
}

fn recover_without_text(replacement: Replacement, cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let path = shop.path().join("cart.txt");
    fs::write(&path, "order").unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    let mut other = desk.separate(cx);
    cart(&mut other);
    type_into(&mut other, "extra ");
    drop(other);
    desk.close(cx);
    fs::remove_file(&path).unwrap();
    match replacement {
        Replacement::Binary => fs::write(&path, [0, 255, 2, 3, 4]).unwrap(),
        Replacement::Missing => {}
        Replacement::Folder => fs::create_dir(&path).unwrap(),
    }
    let unchanged = || match replacement {
        Replacement::Binary => assert_eq!(fs::read(&path).unwrap(), [0, 255, 2, 3, 4]),
        Replacement::Missing => assert!(!path.exists()),
        Replacement::Folder => assert!(fs::read_dir(&path).unwrap().next().is_none()),
    };
    let mut desk = Desktop::new(home.path(), shop.path(), 2, cx);
    let reason = conflict(&desk, "cart.txt", cx).unwrap();
    assert!(reason.contains("cart.txt"));
    cx.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("kept".into())));
    press(&mut desk.top, "files-tab");
    press(&mut desk.top, "closed-window-drafts");
    press(&mut desk.top, "closed-window-draft-0");
    assert!(desk.top.debug_bounds("recover-file-draft").is_none());
    assert!(desk.top.debug_bounds("paper-save").is_none());
    let clipboard = |cx: &mut TestAppContext| {
        cx.update(|cx| cx.read_from_clipboard().and_then(|i| i.text()).unwrap())
    };
    assert_eq!(clipboard(cx), "kept");
    press(&mut desk.top, "copy-window-draft");
    assert_eq!(clipboard(cx), "extra order");
    assert!(conflict(&desk, "cart.txt", cx).is_some());
    unchanged();
    press(&mut desk.top, "discard-window-draft");
    press(&mut desk.top, "cancel-discard-window-draft");
    assert!(conflict(&desk, "cart.txt", cx).is_some());
    desk.close(cx);
    let mut desk = Desktop::new(home.path(), shop.path(), 2, cx);
    if desk.top.debug_bounds("files").is_none() {
        press(&mut desk.top, "files-tab");
    }
    press(&mut desk.top, "closed-window-drafts");
    press(&mut desk.top, "closed-window-draft-0");
    press(&mut desk.top, "discard-window-draft");
    press(&mut desk.top, "confirm-discard-window-draft");
    assert!(conflict(&desk, "cart.txt", cx).is_none());
    assert!(desk.top.debug_bounds("copy-window-draft").is_none());
    if desk.top.debug_bounds("paper-back").is_some() {
        press(&mut desk.top, "paper-back");
    }
    assert!(desk.top.debug_bounds("closed-window-drafts").is_none());
    unchanged();
    desk.close(cx);
    let desk = Desktop::new(home.path(), shop.path(), 2, cx);
    assert!(conflict(&desk, "cart.txt", cx).is_none());
    assert_eq!(clipboard(cx), "extra order");
    unchanged();
    desk.close(cx);
}

#[gpui::test]
fn a_deleted_path_still_offers_an_explicit_copy_of_the_windows_edits(cx: &mut TestAppContext) {
    recover_without_text(Replacement::Missing, cx);
}

#[gpui::test]
fn a_binary_replacement_is_untouched_when_the_user_rescues_a_draft(cx: &mut TestAppContext) {
    recover_without_text(Replacement::Binary, cx);
}

#[gpui::test]
fn a_folder_replacement_is_untouched_when_the_user_rescues_a_draft(cx: &mut TestAppContext) {
    recover_without_text(Replacement::Folder, cx);
}

#[gpui::test]
fn keyboard_and_spoken_actions_reach_the_last_copy_in_a_short_window(cx: &mut TestAppContext) {
    rescue_by_keyboard(1., cx);
}

#[gpui::test]
fn closed_window_controls_fit_at_maximum_zoom_in_both_languages(cx: &mut TestAppContext) {
    for russian in [false, true] {
        feed::lang::using(russian, || rescue_by_keyboard(3., cx));
    }
}

fn rescue_by_keyboard(zoom: f32, cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let path = shop.path().join("cart.txt");
    fs::write(&path, "order").unwrap();
    for opened in 1..=6 {
        let mut desk = Desktop::new(home.path(), shop.path(), opened, cx);
        let mut other = desk.separate(cx);
        cart(&mut other);
        type_into(&mut other, &format!("copy {opened} "));
        drop(other);
        desk.close(cx);
    }
    let mut desk = Desktop::new(home.path(), shop.path(), 7, cx);
    let top = &mut desk.top;
    top.simulate_resize(size(px(560.), px(420.)));
    top.update(|w, cx| {
        cx.set_reduce_motion(true);
        w.set_content_zoom(zoom, cx);
    });
    let visible = |top: &mut VisualTestContext, id: &'static str| {
        let bounds = top
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        let room = top.update(|w, _| w.viewport_size());
        assert!(
            bounds.top() >= px(0.)
                && bounds.left() >= px(0.)
                && bounds.right() <= room.width
                && bounds.bottom() <= room.height
                && bounds.size.height > px(0.),
            "{id}: {bounds:?} in {room:?}"
        );
    };
    let handle = top.update(|w, _| w.window_handle());
    assert!(top.test_window(handle).simulate_accessibility(true));
    find_files(top);
    keyboard(top, "tab");
    visible(top, "closed-window-drafts");
    assert_eq!(
        focused_action(top)["aria"]["label"],
        tr::CLOSED_WINDOW_DRAFTS.get()
    );
    keyboard(top, "enter");
    let first = focused_action(top);
    assert!(
        first["aria"]["label"]
            .as_str()
            .unwrap()
            .contains("cart.txt")
    );
    keyboard(top, "end");
    let last = focused_action(top);
    assert_ne!(first["aria"]["label"], last["aria"]["label"]);
    assert!(last["aria"]["label"].as_str().unwrap().contains("cart.txt"));
    visible(top, "closed-window-draft-5");
    keyboard(top, "enter");
    for id in [
        "recover-file-draft",
        "copy-window-draft",
        "discard-window-draft",
    ] {
        visible(top, id);
    }
    assert_eq!(focused_action(top)["aria"]["label"], tr::RESTORE.get());
    keyboard(top, "escape");
    assert_eq!(last["aria"]["label"], focused_action(top)["aria"]["label"]);
    keyboard(top, "up down enter");
    keyboard(top, "tab");
    let copy = focused_action(top);
    assert_eq!(copy["aria"]["label"], tr::COPY_WINDOW_DRAFT.get());
    top.test_window(handle)
        .simulate_accessible_click(copy["accesskit_id"].as_str().unwrap().parse().unwrap());
    cx.run_until_parked();
    assert_eq!(
        cx.update(|cx| cx.read_from_clipboard().and_then(|i| i.text()))
            .as_deref(),
        Some("copy 6 order")
    );
    assert_eq!(
        focused_action(top)["aria"]["label"],
        tr::COPY_WINDOW_DRAFT.get()
    );
    keyboard(top, "tab");
    assert_eq!(
        focused_action(top)["aria"]["label"],
        tr::DISCARD_WINDOW_DRAFT.get()
    );
    keyboard(top, "enter");
    assert_eq!(focused_action(top)["aria"]["label"], tr::CANCEL.get());
    for id in [
        "cancel-discard-window-draft",
        "confirm-discard-window-draft",
    ] {
        visible(top, id);
    }
    keyboard(top, "enter");
    assert_eq!(
        focused_action(top)["aria"]["label"],
        tr::DISCARD_WINDOW_DRAFT.get()
    );
    keyboard(top, "space escape");
    assert_eq!(
        focused_action(top)["aria"]["label"],
        tr::DISCARD_WINDOW_DRAFT.get()
    );
    keyboard(top, "enter tab space");
    assert_eq!(fs::read_to_string(&path).unwrap(), "order");
    find_files(top);
    keyboard(top, "tab enter end");
    assert_ne!(last["aria"]["label"], focused_action(top)["aria"]["label"]);
    keyboard(top, "enter tab enter");
    assert_eq!(
        cx.update(|cx| cx.read_from_clipboard().and_then(|i| i.text()))
            .as_deref(),
        Some("copy 5 order")
    );
    keyboard(top, "shift-tab enter");
    assert!(top.debug_bounds("paper-save").is_some());
    assert_eq!(fs::read_to_string(&path).unwrap(), "order");
    desk.close(cx);
}

fn keyboard(top: &mut VisualTestContext, keys: &str) {
    for key in keys.split_whitespace() {
        top.simulate_keystrokes(key);
        // GPUI activates focused buttons on release. The test input
        // helper above only dispatches the down event.
        top.update(|w, cx| {
            let keystroke = gpui::Keystroke::parse_with_os(key, cx.platform_info().os).unwrap();
            w.dispatch_event(
                gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                cx,
            );
        });
        top.run_until_parked();
    }
}

fn find_files(top: &mut VisualTestContext) {
    keyboard(
        top,
        if cfg!(target_os = "macos") {
            "cmd-p"
        } else {
            "ctrl-p"
        },
    );
}

#[track_caller]
fn focused_action(top: &mut VisualTestContext) -> serde_json::Value {
    let tree: serde_json::Value = top.update(|w, cx| {
        w.draw(cx).clear(cx);
        serde_json::from_str(&w.debug_a11y_tree_json().unwrap()).unwrap()
    });
    let focus = tree["gpui_focus"].as_str().expect("a focused control");
    let action = &tree["nodes"][focus];
    let aria = &action["aria"];
    assert_eq!(aria["role"], "Button", "{aria}");
    assert!(
        aria["on_action"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a == "Click")
    );
    action.clone()
}

#[gpui::test]
fn a_failed_file_draft_scan_can_be_retried_without_a_mouse(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let edits = home.path().join("edits");
    fs::write(&edits, "busy").unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    let handle = desk.top.update(|w, _| w.window_handle());
    assert!(desk.top.test_window(handle).simulate_accessibility(true));
    find_files(&mut desk.top);
    assert_eq!(
        focused_action(&mut desk.top)["aria"]["label"],
        tr::TRY_AGAIN.get()
    );
    fs::remove_file(edits).unwrap();
    keyboard(&mut desk.top, "enter");
    assert!(desk.top.debug_bounds("files-search").is_some());
    desk.close(cx);
}

#[gpui::test]
fn choosing_one_of_two_closed_windows_with_the_same_path_only_changes_that_draft(
    cx: &mut TestAppContext,
) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let path = shop.path().join("cart.txt");
    fs::write(&path, "order").unwrap();
    for (opened, text) in [(1, "early "), (2, "late ")] {
        let mut desk = Desktop::new(home.path(), shop.path(), opened, cx);
        let mut other = desk.separate(cx);
        cart(&mut other);
        type_into(&mut other, text);
        drop(other);
        desk.close(cx);
    }
    let mut desk = Desktop::new(home.path(), shop.path(), 3, cx);
    if desk.top.debug_bounds("files").is_none() {
        press(&mut desk.top, "files-tab");
    }
    press(&mut desk.top, "closed-window-drafts");
    press(&mut desk.top, "closed-window-draft-1");
    press(&mut desk.top, "copy-window-draft");
    let clipboard = |cx: &mut TestAppContext| {
        cx.update(|cx| cx.read_from_clipboard().and_then(|i| i.text()).unwrap())
    };
    assert_eq!(clipboard(cx), "late order");
    press(&mut desk.top, "discard-window-draft");
    press(&mut desk.top, "confirm-discard-window-draft");
    assert!(conflict(&desk, "cart.txt", cx).is_some());
    if desk.top.debug_bounds("paper-back").is_some() {
        press(&mut desk.top, "paper-back");
    }
    press(&mut desk.top, "closed-window-drafts");
    assert!(desk.top.debug_bounds("closed-window-draft-1").is_none());
    press(&mut desk.top, "closed-window-draft-0");
    press(&mut desk.top, "copy-window-draft");
    assert_eq!(clipboard(cx), "early order");
    desk.close(cx);
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    let mut other = desk.separate(cx);
    cart(&mut other);
    assert!(other.debug_bounds("paper-save").is_some());
    assert_eq!(fs::read_to_string(path).unwrap(), "order");
    desk.close(cx);
}

#[gpui::test]
fn restore_waits_while_the_first_file_draft_scan_is_pending(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let root = client::place::wire(shop.path());
    let model = main_model(theme(), home.path().join("window.json"), Rc::default(), cx);
    let main = cx.add_window(|w, cx| Shell::new(model.clone(), w, cx));
    model.update(cx, |m, cx| m.hear(data(&root, 1, None), cx));
    let blocked = |cx: &mut TestAppContext| {
        model.read_with(cx, |m, cx| {
            let file = talk::Changed {
                path: "cart.txt".into(),
                how: talk::How::Changed,
                added: 1,
                removed: 1,
                version: "1".into(),
            };
            crate::files::FilesView::review_conflict(&m.desk, &root, &[file], cx).is_some()
        })
    };
    assert!(blocked(cx));
    cx.run_until_parked();
    assert!(!blocked(cx));
    main.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

#[gpui::test]
fn a_failed_file_draft_scan_explains_the_block_and_can_be_retried(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let edits = home.path().join("edits");
    fs::write(&edits, "busy").unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    assert!(conflict(&desk, "cart.txt", cx).is_some());
    press(&mut desk.top, "files-tab");
    fs::remove_file(edits).unwrap();
    press(&mut desk.top, "retry-file-drafts");
    assert!(conflict(&desk, "cart.txt", cx).is_none());
    assert!(desk.top.debug_bounds("files-search").is_some());
    desk.close(cx);
}

#[gpui::test]
fn the_latest_file_link_waits_for_drafts_only_on_its_original_page(cx: &mut TestAppContext) {
    for leave in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let shop = tempfile::tempdir().unwrap();
        fs::write(shop.path().join("cart.txt"), "order").unwrap();
        let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
        cart(&mut desk.top);
        type_into(&mut desk.top, "extra ");
        desk.close(cx);
        let root = client::place::wire(shop.path());
        let model = main_model(theme(), home.path().join("window.json"), Rc::default(), cx);
        let main = cx.add_window(|w, cx| Shell::new(model.clone(), w, cx));
        model.update(cx, |m, cx| {
            assert!(!m.file_edits.borrow().ready());
            m.hear(data(&root, 1, None), cx);
            m.show_panel(crate::panel::Tab::Files, cx);
            for path in ["other.txt", "cart.txt"] {
                cx.emit(crate::model::Happened::File(crate::files::Ask {
                    place: feed::places::Place::file(path.into(), None),
                    from: None,
                    source: Some("a".into()),
                }));
            }
        });
        if leave {
            model.update(cx, |m, cx| m.go(Page::Chat("b".into()), cx));
        }
        let mut top = VisualTestContext::from_window(main.into(), cx);
        activate(main, cx);
        assert!(model.read_with(cx, |m, _| m.file_edits.borrow().ready()));
        assert_eq!(top.debug_bounds("paper-save").is_some(), !leave);
        assert_eq!(top.debug_bounds("paper-body").is_some(), !leave);
        assert_eq!(
            fs::read_to_string(shop.path().join("cart.txt")).unwrap(),
            "order"
        );
        main.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
fn the_same_words_in_a_newer_separate_field_survive_an_earlier_close(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    copy(&desk.model, cx);
    let mut other = desk.separate(cx);
    let child = window(&desk.model, "a", cx)
        .update(cx, |s, _, _| s.model.clone())
        .unwrap();
    copy(&child, cx);
    write(&mut other, "cart");
    let field = desk.model.update(cx, |m, _| {
        let row = m.desk.open().unwrap().clone();
        let slot = m.desk.kept.window_slot(&row).unwrap().clone();
        m.desk.kept.closing_field(&row, Some(slot)).unwrap()
    });
    child.update(cx, |m, cx| {
        m.desk.keep_draft(m.desk.draft());
        m.save(cx);
    });
    desk.model.update(cx, |m, _| {
        field.accepted("a", &mut m.desk.kept);
        assert!(
            m.desk
                .kept
                .window_drafts
                .values()
                .any(|slot| slot.draft.text == "cart")
        );
    });
    desk.close(cx);
}

#[gpui::test]
fn an_unselected_copy_with_only_a_separate_file_draft_stays_listed_after_restart(
    cx: &mut TestAppContext,
) {
    for order in [Startup::Files, Startup::List] {
        unselected_copy(order, cx);
    }
}

#[gpui::test]
fn an_unselected_copy_closed_before_the_file_scan_ends_does_not_return(cx: &mut TestAppContext) {
    unselected_copy(Startup::Closed, cx);
}

#[derive(Clone, Copy, PartialEq)]
enum Startup {
    Files,
    List,
    Closed,
}

fn unselected_copy(order: Startup, cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    fs::write(shop.path().join("cart.txt"), "order").unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    copy(&desk.model, cx);
    let mut other = desk.separate(cx);
    let child = window(&desk.model, "a", cx)
        .update(cx, |s, _, _| s.model.clone())
        .unwrap();
    copy(&child, cx);
    cart(&mut other);
    type_into(&mut other, "extra ");
    other.simulate_keystrokes(KEYS.close_window);
    cx.run_until_parked();
    drop(other);
    drop(child);
    switch_from_copy(&mut desk, cx);
    assert!(desk.top.debug_bounds("row-a").is_some());
    desk.close(cx);
    let model = main_model(theme(), home.path().join("window.json"), Rc::default(), cx);
    let main = cx.add_window(|w, cx| Shell::new(model.clone(), w, cx));
    if order == Startup::Files {
        activate(main, cx);
    }
    let mut batch = data(&client::place::wire(shop.path()), 1, None);
    for word in &mut batch {
        if let Word::News(News::Rows { rows, .. }) = word {
            for i in [0, 2] {
                rows[i].copy = true;
                rows[i].session = None;
            }
        }
    }
    model.update(cx, |m, cx| {
        assert_eq!(m.file_edits.borrow().ready(), order == Startup::Files);
        m.hear(batch, cx);
        if order == Startup::Closed {
            m.hear(
                [Word::News(News::Rows {
                    revision: [0; 2],
                    rows: vec![],
                    gone: vec!["a".into()],
                })],
                cx,
            );
        }
    });
    cx.run_until_parked();
    model.read_with(cx, |m, _| {
        assert_eq!(m.desk.page, Page::Chat("b".into()));
        assert_eq!(m.desk.row("a").is_some(), order != Startup::Closed);
        assert!(m.desk.row("c").is_none());
    });
    main.update(cx, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
}

fn product_picture() -> gpui::Image {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(8, 6)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes.into_inner())
}

#[gpui::test]
fn pictures_and_long_text_in_a_thread_window_follow_only_its_draft(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    write(&mut desk.top, "Main order");
    let mut other = desk.separate(cx);
    let paste = if cfg!(target_os = "macos") {
        "cmd-v"
    } else {
        "ctrl-v"
    };
    write(&mut other, "First parcel");
    let png = product_picture();
    // Close during the read and reopen the same thread.
    other.write_to_clipboard(gpui::ClipboardItem::new_image(&png));
    other.update(|window, cx| {
        for key in [paste, KEYS.close_window] {
            assert!(window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx));
        }
    });
    drop(other);
    cx.run_until_parked();
    let folder = home.path().join("pasted");
    assert!(!folder.exists() || fs::read_dir(&folder).unwrap().next().is_none());
    activate(desk.main, cx);
    let mut other = desk.separate(cx);
    let child = window(&desk.model, "a", cx);
    assert_eq!(field(child, cx), "First parcel");
    other.write_to_clipboard(gpui::ClipboardItem::new_image(&png));
    other.simulate_keystrokes(paste);
    let words = "stock\n".repeat(4_000);
    other.write_to_clipboard(gpui::ClipboardItem::new_string(words.clone()));
    other.simulate_keystrokes(paste);
    let draft = child
        .update(cx, |s, _, cx| {
            assert!(s.model.read(cx).home_folder().is_none());
            s.composer.read(cx).draft(cx)
        })
        .unwrap();
    assert_eq!(draft.files.len(), 2);
    assert_eq!(draft.text, "First parcel");
    assert!(other.debug_bounds("pick-window").is_some());
    press(&mut other, "mark-picture-0");
    assert!(other.debug_bounds("picture-paper").is_some());
    press(&mut other, "picture-cancel");
    assert!(
        draft
            .files
            .iter()
            .all(|p| Path::new(p).parent() == Some(&folder))
    );
    assert_eq!(fs::read(&draft.files[0]).unwrap(), png.bytes);
    assert_eq!(fs::read_to_string(&draft.files[1]).unwrap(), words);
    other.simulate_keystrokes(KEYS.close_window);
    drop(other);
    desk.close(cx);
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    assert_eq!(field(desk.main, cx), "Main order");
    assert!(
        desk.model
            .read_with(cx, |m, _| m.desk.draft().files.is_empty())
    );
    let mut other = desk.separate(cx);
    other.simulate_keystrokes("enter");
    let peer = desk.peers.borrow().last().unwrap().clone();
    assert!(
        peer.commands
            .borrow()
            .iter()
            .any(|r| matches!(r, Request::Send { chat, message, .. }
        if chat == "a" && message.text == draft.text && message.files == draft.files))
    );
    desk.close(cx);
}

#[gpui::test]
fn pasting_an_answer_in_a_thread_window_keeps_it_with_the_question(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let shop = tempfile::tempdir().unwrap();
    let mut desk = Desktop::new(home.path(), shop.path(), 1, cx);
    let mut other = desk.separate(cx);
    let peer = desk.peers.borrow().last().unwrap().clone();
    let question = talk::Question {
        id: "stock".into(),
        header: String::new(),
        text: "Which box?".into(),
        many: false,
        attachments: true,
        options: vec![],
    };
    peer.tx
        .try_send(Word::News(News::Chat {
            chat: "a".into(),
            start: 0,
            items: vec![],
            head: Box::new(Head {
                status: Status::Blocked,
                asks: vec![talk::Ask {
                    id: "q".into(),
                    from: None,
                    what: talk::AskWhat::Questions {
                        questions: vec![question],
                    },
                }],
                ..Head::default()
            }),
        }))
        .unwrap();
    cx.run_until_parked();
    let frame = |other: &mut VisualTestContext| {
        other
            .executor()
            .advance_clock(std::time::Duration::from_millis(240));
        other.run_until_parked();
        other.update(|window, _| window.refresh());
        other.run_until_parked();
    };
    frame(&mut other);
    other.write_to_clipboard(gpui::ClipboardItem::new_image(&product_picture()));
    press(&mut other, "answer-paste");
    frame(&mut other);
    let folder = home.path().join("pasted");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    assert!(other.debug_bounds("answer-file-0").is_some());
    let child = window(&desk.model, "a", cx);
    assert!(
        child
            .update(cx, |s, _, cx| s
                .composer
                .read(cx)
                .draft(cx)
                .files
                .is_empty())
            .unwrap()
    );
    assert!(
        desk.model
            .read_with(cx, |m, _| m.desk.draft().files.is_empty())
    );
    press(&mut other, "answer-file-0");
    assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
    desk.close(cx);
}

#[cfg(target_os = "linux")]
#[test]
fn disabling_interception_leaves_the_selected_external_editor_available() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = tempfile::tempdir().unwrap();
    let bin = fixture.path().join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    for name in ["code", "zed"] {
        let path = bin.join(name);
        fs::write(
            &path,
            "#!/bin/sh\nprintf '%s\\n' \"$#\" \"$1\" > \"$HOME/${0##*/}.args\"\n",
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .env("HOME", fixture.path())
        .env("HERDR_EDITOR_ACCEPTANCE_HOME", fixture.path())
        .args([
            "--exact",
            "shell::popout::tests::files::selected_editor_with_interception_disabled",
            "--ignored",
            "--nocapture",
        ])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(target_os = "linux")]
#[gpui::test]
#[ignore = "private child with an isolated home and two test editors"]
fn selected_editor_with_interception_disabled(cx: &mut TestAppContext) {
    use std::time::{Duration, Instant};

    let home = std::path::PathBuf::from(std::env::var_os("HERDR_EDITOR_ACCEPTANCE_HOME").unwrap());
    assert_eq!(std::env::home_dir().as_deref(), Some(home.as_path()));
    assert!(home.join(".local/bin/zed").is_file() && home.join(".local/bin/code").is_file());

    let shop = tempfile::tempdir_in(&home).unwrap();
    let target = shop.path().join("order details.md");
    fs::write(&target, "# Order").unwrap();
    let mut desk = Desktop::new(&home, shop.path(), 1, cx);
    cx.update(|cx| cx.set_global(crate::menu::links::Desktop));
    let view = &mut desk.top;

    press(view, "preferences");
    press(view, "search-settings");
    write(view, "editor commands");
    press(view, "settings-viewer-commands");
    view.simulate_keystrokes("escape");
    view.run_until_parked();

    press(view, "preferences");
    press(view, "search-settings");
    write(view, "external editor");
    press(view, "editor-zed");
    view.simulate_keystrokes("escape");
    view.run_until_parked();
    // Editor selection uses the usual debounced window save.
    view.executor().advance_clock(Duration::from_millis(500));
    view.run_until_parked();
    let settings: serde_json::Value =
        serde_json::from_slice(&fs::read(home.join("window.json")).unwrap()).unwrap();
    assert_eq!(settings["ignore_viewer_commands"], true);
    assert_eq!(settings["editor"], "zed");

    let zed = home.join("zed.args");
    let code = home.join("code.args");
    assert!(!zed.exists() && !code.exists());
    press(view, "files-tab");
    click(view, "leaf-0", MouseButton::Right);
    assert!(view.debug_bounds("asset-editor-code").is_none());
    press(view, "asset-editor-zed");

    let wanted = format!("1\n{}\n", target.display());
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if fs::read_to_string(&zed).is_ok_and(|args| args == wanted) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "editor arguments: {:?}",
            fs::read(&zed)
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!code.exists());
}
