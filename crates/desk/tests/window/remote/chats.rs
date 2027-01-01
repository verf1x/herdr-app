//! Exercise the real panel, pointer and focus. No SSH process runs here.
use super::super::*;
use client::peer::Event;
use desk::remote::chats;
use gpui::px;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;

struct Server {
    host: String,
    sender: async_channel::Sender<Event>,
    calls: Rc<RefCell<Vec<Value>>>,
}

type Connections = Rc<RefCell<Vec<Server>>>;

fn setup(scene: &mut Scene) -> Connections {
    scene.write("private local draft");
    scene.asked();
    let servers = Connections::default();
    let store = servers.clone();
    scene.cx.update(|_, cx| {
        chats::install(cx, move |host| {
            let (sender, recv) = async_channel::bounded(4);
            let calls = Rc::new(RefCell::new(Vec::new()));
            store.borrow_mut().push(Server {
                host: host.to_owned(),
                sender,
                calls: calls.clone(),
            });
            Some((
                Box::new(move |m| {
                    calls.borrow_mut().push(m.clone());
                    true
                }),
                recv,
            ))
        });
    });
    open(scene);
    assert!(servers.borrow().is_empty());
    servers
}

fn open(scene: &mut Scene) {
    scene.press("preferences");
    scene.press("search-settings");
    scene.write("SSH");
    scene.press("settings-remote-chats");
    assert!(scene.sees("ssh-host"));
}

fn info(name: &str, target: &str) -> Value {
    json!({"id":name,"agent":"claude","model":"small","title":"Shop orders","cwd":"/shop",
        "open":1,"updated":4,"target":target,"status":"idle","asks":[]})
}

fn connect(scene: &mut Scene, servers: &Connections, host: &str) -> Server {
    scene.press("ssh-host");
    scene.keys("cmd-a");
    scene.write(host);
    scene.press("ssh-connect");
    let server = servers.borrow_mut().pop().unwrap();
    assert_eq!(server.host, host);
    assert!(scene.sees("ssh-connecting"));
    server.push(scene, vec![json!({"id":0,"ok":true,"data":[info("a","")]})]);
    assert!(scene.sees("ssh-thread-0"));
    assert!(server.calls.borrow().is_empty());
    server
}

impl Server {
    fn push(&self, scene: &mut Scene, packets: Vec<Value>) {
        self.sender.try_send(Event::Packets(packets)).unwrap();
        scene.cx.run_until_parked();
    }

    fn call(&self, op: &str) -> Value {
        let calls = self.calls.take();
        assert_eq!(calls.len(), 1, "{op}: {calls:?}");
        assert_eq!(calls[0]["op"], op);
        calls.into_iter().next().unwrap()
    }

    fn watch(&self, scene: &mut Scene, state: Value) {
        let call = self.call("chat.open");
        let chat = &state["id"];
        assert_eq!(&call["chat"], chat);
        let snap =
            json!({"state":state,"older":true,"items":[{"kind":"text","id":"one","text":"old"}]});
        self.push(
            scene,
            vec![
                json!({"ev":format!("chat:{}",chat.as_str().unwrap()),"data":{"snapshot":snap}}),
                json!({"id":call["id"],"ok":true}),
            ],
        );
        assert!(
            scene.sees("ssh-message") || scene.sees("ssh-read-only") || scene.sees("ssh-verify")
        );
    }

    fn select(&self, scene: &mut Scene, target: &str) {
        scene.press("ssh-thread-0");
        self.watch(scene, info("a", target));
    }

    fn lose(&self, scene: &mut Scene) {
        self.sender.try_send(Event::Closed).unwrap();
        scene.cx.run_until_parked();
        assert!(scene.sees("ssh-alert") && scene.sees("ssh-host"));
        assert!(self.sender.is_closed());
    }
}

fn copy(scene: &mut Scene) -> String {
    scene.press("ssh-copy-0");
    scene
        .cx
        .read_from_clipboard()
        .and_then(|i| i.text())
        .unwrap()
}

#[gpui::test]
fn visiting_remote_chats_never_sends_or_retargets_a_local_draft(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let links = setup(&mut scene);
    scene.write("-F site");
    scene.press("ssh-connect");
    assert!(scene.sees("ssh-alert"));
    assert!(links.borrow().is_empty());
    let server = connect(&mut scene, &links, "shop");
    scene.write("missing");
    assert!(scene.sees("ssh-no-chats"));
    scene.keys("cmd-a");
    scene.write("small shop");
    server.select(&mut scene, "watch-a");
    scene.press("ssh-message");
    scene.write("remote one");
    scene.press("ssh-send");
    let call = server.call("chat.send");
    assert_eq!(call["chat"], "a");
    assert_eq!(call["target"], "watch-a");
    assert_eq!(call["text"], "remote one");
    scene.press("ssh-message");
    scene.write(" next");
    server.push(&mut scene, vec![json!({"id":call["id"],"ok":true})]);
    scene.press("ssh-send");
    let call = server.call("chat.send");
    assert_eq!(call["text"], "remote one next");
    server.push(&mut scene, vec![json!({"id":call["id"],"ok":false})]);
    assert!(scene.sees("ssh-alert") && scene.sees("ssh-send"));
    scene.press("ssh-send");
    let unconfirmed = server.call("chat.send");
    assert_eq!(unconfirmed["text"], "remote one next");
    server.lose(&mut scene);
    let other = connect(&mut scene, &links, "site");
    other.select(&mut scene, "watch-b");
    assert!(!scene.sees("ssh-verify") && !scene.sees("ssh-send"));
    scene.press("ssh-message");
    scene.keys("cmd-z");
    assert!(!scene.sees("ssh-send"));
    scene.press("ssh-disconnect");
    assert!(other.sender.is_closed());
    let same = connect(&mut scene, &links, "shop");
    same.select(&mut scene, "new-watch");
    assert!(scene.sees("ssh-unknown") && !scene.sees("ssh-send"));
    same.push(&mut scene, vec![json!({"id":unconfirmed["id"],"ok":true})]);
    assert!(same.calls.borrow().is_empty());
    scene.press("ssh-verify");
    scene.press("ssh-send");
    let explicit = same.call("chat.send");
    assert_eq!(explicit["text"], "remote one next");
    assert_eq!(explicit["target"], "new-watch");
    same.push(&mut scene, vec![json!({"id":explicit["id"],"ok":true})]);
    assert!(!scene.sees("ssh-send"));
    scene.press("ssh-close");
    assert!(same.sender.is_closed());
    assert_eq!(scene.field(), "private local draft");
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn a_history_page_does_not_replace_the_streaming_tail_or_open_remote_paths(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::three(cx);
    let links = setup(&mut scene);
    let server = connect(&mut scene, &links, "shop");
    server.select(&mut scene, "watch");
    assert_eq!(copy(&mut scene), "old");
    scene.press("ssh-earlier");
    let call = server.call("chat.history");
    assert_eq!(call["before"], "one");
    let page = json!({"chat":"a","before":"one","older":0,"items":[
        {"id":"zero","kind":"tool","tool":{"title":"cat","detail":"/shop","out":"one\n雪"}}]});
    server.push(
        &mut scene,
        vec![json!({"id":call["id"],"ok":true,"data":page})],
    );
    assert!(!scene.sees("ssh-message"));
    assert_eq!(copy(&mut scene), "cat\n/shop\none\n雪");
    server.push(
        &mut scene,
        vec![
            json!({"ev":"chat:a","data":{"item":{"kind":"text","id":"one","text":"new"}}}),
            json!({"ev":"chat:b","data":{"item":{"kind":"text","id":"one","text":"wrong"}}}),
        ],
    );
    assert_eq!(copy(&mut scene), "cat\n/shop\none\n雪");
    scene.press("ssh-last");
    assert_eq!(copy(&mut scene), "new");
    scene.press("ssh-create");
    let call = server.call("chat.new");
    assert_eq!(call["target"], "watch");
    assert!(call.get("cwd").is_none());
    server.push(
        &mut scene,
        vec![json!({"id":call["id"],"ok":true,"data":{"chat":"b"}})],
    );
    assert!(server.calls.borrow().is_empty());
    let next = info("b", "next");
    server.push(&mut scene, vec![json!({"ev":"chats","data":{"one":next}})]);
    server.watch(&mut scene, next);
    scene.press("ssh-back");
    let call = server.call("unsub");
    assert_eq!(call["chat"], "b");
    server.push(&mut scene, vec![json!({"id":call["id"],"ok":true})]);
    assert!(scene.sees("ssh-search"));
    scene.keys("escape");
    assert!(server.sender.is_closed());
    assert_eq!(scene.field(), "private local draft");
}

#[gpui::test]
fn a_changed_question_is_never_answered_by_the_previous_forms_click(cx: &mut TestAppContext) {
    let mut scene = Scene::three(cx);
    let links = setup(&mut scene);
    let server = connect(&mut scene, &links, "shop");
    server.select(&mut scene, "idle");
    let mut state = info("a", "first");
    state["status"] = json!("blocked");
    state["asks"] = json!([{"id":"one","title":"Run?","detail":"shop",
        "choices":[{"id":"allow","label":"Allow"},{"id":"deny","label":"Deny"}]}]);
    server.push(
        &mut scene,
        vec![json!({"ev":"chat:a","data":{"state":state}})],
    );
    scene.press("ssh-answer");
    scene.press("ssh-choice-0");
    assert!(server.calls.borrow().is_empty());
    state["target"] = json!("second");
    state["asks"][0]["id"] = json!("two");
    server.push(
        &mut scene,
        vec![json!({"ev":"chat:a","data":{"state":state}})],
    );
    assert!(!scene.sees("ssh-choice-0"));
    scene.press("ssh-answer");
    look_at_the_card();
    scene.press("ssh-choice-1");
    let call = server.call("chat.answer");
    assert_eq!(call["choice"], "deny");
    assert_eq!(call["ask"], "two");
    assert_eq!(call["target"], "second");
    state["target"] = json!("third");
    state["asks"] = json!([{"id":"three","kind":"question","questions":[
        {"id":"color","text":"Colours?","multi":true,"options":[{"label":"red"},{"label":"green"}]},
        {"id":"destination","text":"To?","options":[]}
    ]}]);
    server.push(
        &mut scene,
        vec![
            json!({"id":call["id"],"ok":true}),
            json!({"ev":"chat:a","data":{"state":state}}),
        ],
    );
    scene.press("ssh-answer");
    scene.press("ssh-option-0-0");
    scene.press("ssh-option-0-1");
    assert!(!scene.sees("ssh-submit"));
    scene.press("ssh-other-1");
    scene.write("Shop");
    scene.press("ssh-submit");
    let call = server.call("chat.answer");
    assert_eq!(call["target"], "third");
    assert_eq!(call["choice"], "allow");
    assert_eq!(
        call["answers"],
        json!({"color":["red","green"],"destination":["Shop"]})
    );
    state["target"] = json!("fourth");
    state["asks"] = json!([]);
    state["status"] = json!("working");
    server.push(
        &mut scene,
        vec![
            json!({"id":call["id"],"ok":true}),
            json!({"ev":"chat:a","data":{"state":state}}),
        ],
    );
    scene.press("ssh-stop");
    let call = server.call("chat.stop");
    assert_eq!(call["target"], "fourth");
    server.push(&mut scene, vec![json!({"id":call["id"],"ok":true})]);
    state["target"] = Value::Null;
    server.push(
        &mut scene,
        vec![json!({"ev":"chat:a","data":{"state":state}})],
    );
    assert!(scene.sees("ssh-read-only") && !scene.sees("ssh-stop") && !scene.sees("ssh-create"));
    server.push(
        &mut scene,
        vec![json!({"ev":"chats","data":{"one":{"id":"a","open":0}}})],
    );
    assert!(scene.sees("ssh-search") && scene.sees("ssh-no-chats"));
    assert!(scene.answers().is_empty());
}

#[gpui::test]
fn the_ssh_destination_is_visible_at_full_zoom_and_connect_requires_an_explicit_action(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::three(cx);
    let links = setup(&mut scene);
    scene.keys("escape");
    scene.cx.simulate_resize(gpui::size(px(560.), px(420.)));
    scene.cx.update(|w, cx| {
        cx.set_reduce_motion(true);
        w.set_content_zoom(3., cx);
    });
    scene.frame(60);
    scene.keys("cmd-shift-p");
    scene.write("ssh");
    scene.keys("enter");
    scene.frame(120);
    let on_screen = |scene: &mut Scene, name: &'static str| {
        let bounds = scene.cx.debug_bounds(name).expect(name);
        let room = scene.cx.update(|w, _| w.viewport_size());
        assert!(
            bounds.top() >= px(0.)
                && bounds.bottom() <= room.height
                && bounds.left() >= px(0.)
                && bounds.right() <= room.width,
            "{name}: {bounds:?} in {room:?}"
        );
    };
    on_screen(&mut scene, "ssh-host");
    scene.write("shop");
    assert!(links.borrow().is_empty());
    scene.keys("tab");
    scene.frame(120);
    on_screen(&mut scene, "ssh-connect");
    scene.activate("enter");
    let server = links.borrow_mut().pop().unwrap();
    assert_eq!(server.host, "shop");
    server.push(
        &mut scene,
        vec![json!({"id":0,"ok":true,"data":[info("a","")]})],
    );
    scene.frame(80);
    on_screen(&mut scene, "ssh-search");
    scene.keys("tab");
    scene.frame(120);
    on_screen(&mut scene, "ssh-thread-0");
    scene.activate("enter");
    server.watch(&mut scene, info("a", "fresh"));
    assert_eq!(scene.field(), "private local draft");
}
