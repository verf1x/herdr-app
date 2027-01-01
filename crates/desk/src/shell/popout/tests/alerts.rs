//! GPUI window activation, real row transitions and a silent notification sink.
use super::*;
use crate::{ChatAlert, Guest, Happened};

struct AppWindows {
    _temp: tempfile::TempDir,
    model: Entity<Model>,
    main: WindowHandle<Shell>,
    top: VisualTestContext,
    peers: Rc<RefCell<Vec<Peer>>>,
    alerts: Rc<RefCell<Vec<(&'static str, ChatAlert)>>>,
}

impl AppWindows {
    fn new(cx: &mut TestAppContext) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let peers = Rc::new(RefCell::new(Vec::new()));
        let model = main_model(theme(), temp.path().join("window.json"), peers.clone(), cx);
        let main = cx.add_window(|w, cx| {
            let mut s = Shell::new(model.clone(), w, cx);
            s.install_guests(
                vec![Guest {
                    id: "terminal".into(),
                    name: "terminal".into(),
                    title: "Terminal".into(),
                    icon: None,
                    width: 400.,
                    props: serde_json::Value::Null,
                }],
                Box::new(|_, _, _| Err("no terminal in this test".into())),
                cx,
            );
            s
        });
        let alerts = Rc::new(RefCell::new(Vec::new()));
        let sink = alerts.clone();
        cx.update(|cx| {
            cx.subscribe(&model, move |m, e, cx| {
                if let Happened::Attention(sound, chat) = e {
                    let (title, body) = chat.words(m.read(cx)).unwrap();
                    m.update(cx, |m, cx| {
                        m.attention_for(Some(chat.clone()), title, body, |_, _| {}, cx)
                    });
                    sink.borrow_mut().push((*sound, chat.clone()));
                }
            })
            .detach();
        });
        let top = VisualTestContext::from_window(main.into(), cx);
        top.simulate_resize(size(px(1350.), px(1100.)));
        activate(main, cx);
        model.update(cx, |m, cx| m.hear(replies("a"), cx));
        cx.run_until_parked();
        Self {
            _temp: temp,
            model,
            main,
            top,
            peers,
            alerts,
        }
    }

    fn tell(&self, chat: &str, status: Status, cx: &mut TestAppContext) {
        self.model.update(cx, |m, cx| {
            let mut row = m.desk.row(chat).unwrap().clone();
            row.status = status;
            if chat == "c" {
                row.parent = Some("b".into());
            }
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

    fn finish(&self, chat: &str, cx: &mut TestAppContext) {
        self.tell(chat, Status::Working, cx);
        self.tell(chat, Status::Idle, cx);
    }

    fn take(&self, sound: &str, chat: &str) -> ChatAlert {
        let got = self.alerts.take();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!((got[0].0, got[0].1.chat()), (sound, chat));
        got.into_iter().next().unwrap().1
    }
}

#[gpui::test]
fn narrow_columns_alert_and_widening_retires_the_notice(cx: &mut TestAppContext) {
    let mut app = AppWindows::new(cx);
    click(&mut app.top, "row-b", MouseButton::Right);
    click(&mut app.top, "open-beside", MouseButton::Left);
    app.model
        .update(cx, |m, cx| m.hear(replies("b").into_iter().skip(2), cx));
    cx.run_until_parked();
    assert!(app.top.debug_bounds("other-thread").is_some());
    app.finish("a", cx);
    assert!(app.alerts.take().is_empty());
    app.top.simulate_resize(size(px(560.), px(420.)));
    cx.run_until_parked();
    assert!(app.top.debug_bounds("other-thread").is_none());
    app.model
        .update(cx, |m, cx| m.say("Other notice".into(), cx));
    app.finish("a", cx);
    let notice = app.take("done", "a");
    let text = |cx: &TestAppContext| {
        app.model
            .read_with(cx, |m, _| m.notice().unwrap().body.clone())
    };
    assert_eq!(text(cx), "Shop a");
    app.top.simulate_resize(size(px(1350.), px(1100.)));
    cx.run_until_parked();
    assert!(!app.model.read_with(cx, |m, _| notice.current(m)));
    assert_eq!(text(cx), "Other notice");
    app.finish("a", cx);
    assert!(app.alerts.take().is_empty());
}

#[gpui::test]
fn only_the_focused_window_silences_a_chat_and_its_child(cx: &mut TestAppContext) {
    let mut app = AppWindows::new(cx);
    click(&mut app.top, "row-b", MouseButton::Right);
    let position = app.top.debug_bounds("open-beside").unwrap().center();
    app.top.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-420.))),
        ..Default::default()
    });
    app.top.run_until_parked();
    click(&mut app.top, "open-thread-window", MouseButton::Left);
    let extra = window(&app.model, "b", cx);
    respond(&app.peers.borrow()[0], "b", cx);
    activate(extra, cx);
    app.finish("b", cx);
    app.tell("c", Status::Blocked, cx);
    assert!(app.alerts.take().is_empty());
    app.finish("a", cx);
    app.take("done", "a");
    activate(app.main, cx);
    app.finish("b", cx);
    app.take("done", "b");
    app.finish("c", cx);
    app.tell("c", Status::Blocked, cx);
    let question = app.take("blocked", "c");
    activate(extra, cx);
    assert!(!app.model.read_with(cx, |m, _| question.current(m)));
    assert!(app.model.read_with(cx, |m, _| m.notice().is_none()));
    extra.update(cx, |_, w, _| w.remove_window()).unwrap();
    activate(app.main, cx);
    app.finish("b", cx);
    app.take("done", "b");
    app.finish("a", cx);
    assert!(app.alerts.take().is_empty());
}
