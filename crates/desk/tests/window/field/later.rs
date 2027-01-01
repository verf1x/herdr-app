use super::*;
use talk::dispatch::{Destination, Later, Paused, When};
mod after;

fn armed(undo: bool) -> Head {
    let mut draft = message("hold", "review cart");
    draft.files.push("/w/shop/cart.rs".into());
    Head {
        later: Some(Box::new(Later {
            message: draft,
            to: Destination::from(&row("a", 1, Status::Idle)),
            at: feed::now() + if undo { 5000 } else { 60_000 },
            undo,
            after: None,
            paused: None,
        })),
        ..Default::default()
    }
}

fn enable_undo(scene: &mut Scene) {
    scene.press("preferences");
    scene.press("settings-undo-send");
    scene.keys("escape");
    assert!(scene.desk(|d| d.kept.undo_send));
    scene.asked();
}

fn attach(scene: &mut Scene) {
    scene.press("attach");
    scene
        .cx
        .simulate_path_prompt_response(|_| Some(vec!["/w/shop/cart.rs".into()]));
    scene.cx.run_until_parked();
    scene.keys("cmd-l");
}

#[gpui::test]
fn the_clock_preserves_text_and_files_and_checks_the_chosen_time(cx: &mut TestAppContext) {
    let mut s = Scene::with(cx, Head::default());
    attach(&mut s);
    s.write("review cart");
    s.press("send-later");
    s.frame(230);
    assert!(s.sees("later-picker"));
    s.keys("cmd-a");
    s.write("2001-01-01 09:00");
    s.press("later-confirm");
    assert!(s.sees("later-picker"));
    assert_eq!(s.field(), "review cart");
    assert!(
        s.asked()
            .iter()
            .all(|r| !matches!(r, Request::Schedule { .. } | Request::Send { .. }))
    );
    s.frame(230);
    let before = feed::now();
    s.press("later-5");
    let after = feed::now();
    let requests = s.asked();
    let (to, draft, at) = requests
        .iter()
        .find_map(|r| match r {
            Request::Schedule {
                chat,
                to,
                message,
                when: When::At(at),
            } if chat == "a" => Some((to, message, *at)),
            _ => None,
        })
        .expect("one delayed request");
    assert_eq!(to.agent, "claude");
    assert_eq!(to.folder, "/w/shop");
    assert_eq!(draft.text, "review cart");
    assert_eq!(draft.files, ["/w/shop/cart.rs"]);
    assert!((before + 300_000..=after + 300_000).contains(&at));
    assert!(s.field().is_empty() && files(&s).is_empty() && !s.sees("later-picker"));
    let to = s.last.get();
    s.hear(vec![Word::News(News::Reply {
        to,
        error: Some(Refusal::Over),
    })]);
    assert_eq!(s.field(), "review cart");
    assert_eq!(files(&s), ["cart.rs"]);
}

#[gpui::test]
fn turn_on_the_undo_window_for_enter_without_holding_answers(cx: &mut TestAppContext) {
    let mut s = Scene::with(cx, Head::default());
    assert!(!s.desk(|d| d.kept.undo_send));
    enable_undo(&mut s);
    s.write("review cart");
    s.keys("enter");
    let to = s.last.get();
    assert!(
        matches!(s.asked().as_slice(), [Request::Schedule {chat, message, when:When::Undo(_),..}] if chat=="a" && message.text=="review cart")
    );
    s.hear(vec![Word::News(News::Reply { to, error: None })]);
    head(&mut s, armed(true));
    assert!(s.sees("scheduled-draft"));
    s.keys("cmd-enter");
    assert_eq!(
        s.asked(),
        [Request::SendEarly {
            chat: "a".into(),
            message: "hold".into()
        }]
    );
    head(
        &mut s,
        Head {
            status: Status::Blocked,
            asks: vec![leave("run")],
            ..Head::default()
        },
    );
    assert!(!s.sees("send-later"));
    s.frame(230);
    look_at_the_card();
    s.press("allow");
    assert!(
        s.asked()
            .iter()
            .any(|r| matches!(r,Request::Answer {ask,..} if ask=="run"))
    );
}

#[gpui::test]
fn one_ack_returns_the_held_file_next_to_new_words(cx: &mut TestAppContext) {
    let mut s = Scene::with(cx, armed(false));
    s.write("other words");
    s.press("later-return");
    let to = s.last.get();
    assert!(
        matches!(s.asked().as_slice(),[Request::EditQueue { chat, message, agent, ticket }] if chat=="a" && message=="hold" && agent=="claude" && !ticket.is_empty())
    );
    assert_eq!(s.field(), "other words");
    head(&mut s, Head::default());
    s.hear(vec![Word::News(News::Reply { to, error: None })]);
    assert!(s.field().contains("other words") && s.field().contains("review cart"));
    assert_eq!(files(&s), ["cart.rs"]);
}

#[gpui::test]
fn a_missed_time_offers_confirmation_and_a_changed_recipient_only_a_return(
    cx: &mut TestAppContext,
) {
    let mut draft = armed(false);
    draft.later.as_mut().unwrap().paused = Some(Paused::Missed);
    let mut s = Scene::with(cx, draft.clone());
    s.press("later-send-now");
    assert_eq!(
        s.asked(),
        [Request::SendEarly {
            chat: "a".into(),
            message: "hold".into()
        }]
    );
    draft.later.as_mut().unwrap().paused = Some(Paused::Changed);
    head(&mut s, draft);
    assert!(!s.sees("later-send-now") && s.sees("later-return"));
}

#[gpui::test]
fn one_click_joins_only_the_two_ordinary_prompts_on_screen(cx: &mut TestAppContext) {
    let mut waiting = Head {
        status: Status::Working,
        queue: vec![message("a1", "red"), message("a2", "blue")],
        ..Head::default()
    };
    waiting.queue[0].files.push("/w/shop/cart.rs".into());
    let mut s = Scene::with(cx, waiting.clone());
    s.press("combine-queue");
    assert!(
        matches!(s.asked().as_slice(),[Request::JoinQueue{chat,turn:7,expected,to,ticket}] if chat=="a" && *expected==waiting.queue && to.agent=="claude" && !ticket.is_empty())
    );
    waiting.queue[0].text = "/compact".into();
    head(&mut s, waiting.clone());
    assert!(!s.sees("combine-queue"));
    waiting.queue[0].text = "red".into();
    waiting.asks.push(leave("run"));
    head(&mut s, waiting);
    assert!(!s.sees("combine-queue"));
}

#[gpui::test]
fn undo_only_takes_a_held_send_in_an_empty_composer(cx: &mut TestAppContext) {
    let mut s = Scene::with(cx, armed(true));
    s.write("new text");
    s.keys("cmd-z");
    assert!(
        s.asked()
            .iter()
            .all(|r| !matches!(r, Request::EditQueue { .. }))
    );
    s.keys("cmd-a backspace");
    assert!(s.field().is_empty());
    s.keys("cmd-z");
    assert!(
        s.asked()
            .iter()
            .any(|r| matches!(r,Request::EditQueue{message,..} if message=="hold"))
    );
}

#[gpui::test]
fn the_first_scheduled_message_belongs_to_the_new_chat(cx: &mut TestAppContext) {
    let mut s = Scene::with(cx, Head::default());
    s.go(Page::New);
    s.write("first review");
    s.press("send-later");
    s.frame(230);
    let before = feed::now();
    s.press("later-hour");
    let requests = s.asked();
    let (chat, agent, folder) = requests
        .iter()
        .find_map(|request| match request {
            Request::New {
                chat,
                agent,
                folder,
                ..
            } => Some((chat, agent, folder)),
            _ => None,
        })
        .expect("new thread");
    assert_ne!(chat, "a");
    assert!(requests.iter().any(|request| matches!(request,
        Request::Schedule {chat:id,to,message,when:When::At(at)} if chat==id && &to.agent==agent && &to.folder==folder && message.text=="first review" && *at>=before+3_600_000)));
    assert!(
        requests
            .iter()
            .all(|request| !matches!(request, Request::Send { .. }))
    );
}

#[gpui::test]
fn the_file_draft_explains_a_wait_for_capacity_without_leaving_the_tray(cx: &mut TestAppContext) {
    let mut draft = armed(false);
    draft.later.as_mut().unwrap().at = feed::now().saturating_sub(1000);
    let mut scene = Scene::with(cx, draft);
    scene.adapter(true);
    let work = Work {
        turns: Some(TurnUsage {
            limit: 0,
            active: 0,
            waiting: 0,
        }),
        ..Work::default()
    };
    scene.hear(vec![Word::News(News::Work(Box::new(work)))]);
    scene.frame(210);
    let _ = scene.control("New turns paused in Limits · review cart");
}

fn guarded() -> Head {
    Head {
        waiting_slot: Some(0),
        queue: vec![
            message("hold", "review cart"),
            message("next", "test basket"),
        ],
        queued_schedule: Some("hold".into()),
        ..Head::default()
    }
}

#[gpui::test]
fn a_scheduled_prompt_in_the_queue_keeps_its_own_recipient_until_the_write(
    cx: &mut TestAppContext,
) {
    let mut s = Scene::with(cx, Head::default());
    enable_undo(&mut s);
    s.write("new words");
    s.press("send-later");
    s.frame(230);
    assert!(s.sees("later-picker"));
    // The other window armed a message first. It reached its deadline
    // but no agent can take it yet.
    head(&mut s, guarded());
    s.frame(230);
    assert!(s.sees("queued-schedule-0"));
    assert!(!s.sees("queued-schedule-1"));
    assert!(!s.sees("combine-queue"));
    assert!(!s.sees("send-later") && !s.sees("later-picker"));
    s.asked();
    s.press("send");
    assert_eq!(s.field(), "new words");
    assert!(s.model(|m| {
        m.notice()
            .is_some_and(|n| n.body == "Send or take back the scheduled draft first")
    }));
    assert!(s.asked().iter().all(|request| !matches!(
        request,
        Request::Schedule { .. } | Request::Send { .. } | Request::JoinQueue { .. }
    )));
    s.press("edit-0");
    assert!(
        s.asked()
            .iter()
            .any(|r| matches!(r, Request::EditQueue{message,..} if message == "hold"))
    );
    let to = s.last.get();
    head(&mut s, Head::default());
    s.hear(vec![Word::News(News::Reply { to, error: None })]);
    assert!(s.field().contains("review cart") && s.field().contains("new words"));
    assert!(s.sees("send-later"));
}

#[gpui::test]
fn a_late_refusal_preserves_the_second_schedule_and_newer_words(cx: &mut TestAppContext) {
    let mut s = Scene::with(cx, Head::default());
    attach(&mut s);
    s.write("check shop");
    s.press("send-later");
    s.frame(230);
    s.press("later-5");
    let to = s.last.get();
    assert!(
        s.asked()
            .iter()
            .any(|r| matches!(r, Request::Schedule{message,..}
        if message.text=="check shop" && message.files==["/w/shop/cart.rs"]))
    );
    s.keys("cmd-l");
    s.write("new line");
    head(&mut s, guarded());
    s.hear(vec![Word::News(News::Reply {
        to,
        error: Some(Refusal::PendingWork),
    })]);
    assert_eq!(s.field(), "check shop\n\nnew line");
    assert_eq!(files(&s), ["cart.rs"]);
    assert!(!s.sees("send-later"));
    let mut normal = guarded();
    normal.queued_schedule = None;
    head(&mut s, normal);
    assert!(s.sees("combine-queue") && s.sees("send-later"));
    assert!(
        s.asked()
            .iter()
            .all(|r| !matches!(r, Request::Schedule { .. } | Request::Send { .. }))
    );
}
