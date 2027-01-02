//! The selected session can outlive a row in the engine's journal.
use super::*;

fn entry(name: &str) -> Row {
    Row {
        session: Some("session-shop".into()),
        ..row(name, 5, Status::Idle)
    }
}

fn elsewhere() -> Row {
    row("site", 2, Status::Idle)
}

fn reconnect(scene: &mut Scene, rows: Vec<Row>) {
    scene.hear(vec![
        Word::Here,
        Word::News(News::Rows {
            revision: [0, 0],
            rows,
            gone: vec![],
        }),
    ]);
}

fn draft(cx: &mut TestAppContext, path: Option<PathBuf>) -> Scene {
    let mut scene = Scene::new(cx, path, vec![entry("shop"), elsewhere()]);
    scene.press("row-shop");
    scene.tell("shop", Head::default());
    scene.write("add tea");
    scene.press("attach");
    scene
        .cx
        .simulate_path_prompt_response(|_| Some(vec!["/w/shop/tea.md".into()]));
    scene.cx.run_until_parked();
    scene.pass(450);
    scene.asked();
    scene
}

fn recovery(scene: &mut Scene) {
    let requests = scene.asked();
    let recover: Vec<_> = requests
        .iter()
        .filter_map(|r| match r {
            Request::Recover { past } => Some(&**past),
            _ => None,
        })
        .collect();
    assert_eq!(recover.len(), 1, "{requests:?}");
    let past = recover[0];
    assert_eq!(past.chat.as_deref(), Some("shop"));
    assert_eq!(past.session, "session-shop");
    assert_eq!(past.agent, "claude");
    assert_eq!(past.folder, "/w/shop");
    assert_eq!(past.title, "thread shop");
    assert_eq!(past.created, 5);
    assert!(
        !requests
            .iter()
            .any(|r| matches!(r, Request::New { .. } | Request::Send { .. }))
    );
    assert_eq!(scene.field(), "add tea");
}

fn restored(scene: &mut Scene) {
    scene.rows(vec![entry("found")], &[]);
    scene.hear(vec![Word::News(News::Is {
        asked: "shop".into(),
        chat: "found".into(),
    })]);
    scene.tell("found", Head::default());
    scene.frame(240);
    assert!(scene.desk(|d| d.row("shop").is_none()
        && d.row("found").is_some()
        && d.kept.drafts.iter().all(|(id, _)| id != "shop")));
}

#[gpui::test]
fn the_current_session_and_its_draft_return_without_a_journal_row(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("window.json");
    drop(draft(cx, Some(path.clone())));
    let mut scene = Scene::new(cx, Some(path), vec![elsewhere()]);
    recovery(&mut scene);
    restored(&mut scene);
    assert_eq!(scene.field(), "add tea");
    assert!(scene.sees("file: tea.md"));
    scene.press("row-site");
    assert!(scene.field().is_empty());
    scene.press("row-found");
    assert_eq!(scene.field(), "add tea");
    scene.press("send");
    let requests = scene.asked();
    assert!(
        requests
            .iter()
            .any(|r| matches!(r,Request::Send{chat,message,..}
        if chat=="found" && message.text=="add tea" && message.files==["/w/shop/tea.md"]))
    );
}

#[gpui::test]
fn the_draft_of_a_reopened_session_survives_recovery_and_moves_to_the_confirmed_owner(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("window.json");
    let mut reopened = entry("shop");
    reopened.original = Some(2);
    let mut scene = Scene::new(cx, Some(path.clone()), vec![reopened, elsewhere()]);
    scene.press("row-shop");
    scene.tell("shop", Head::default());
    scene.write("add tea");
    scene.pass(450);
    drop(scene);
    let mut scene = Scene::new(cx, Some(path), vec![elsewhere()]);
    assert_eq!(scene.field(), "add tea");
    restored(&mut scene);
    assert_eq!(scene.field(), "add tea");
    let mut replacement = entry("found");
    replacement.opened += 1;
    scene.rows(vec![replacement], &[]);
    assert_eq!(scene.field(), "");
}

#[gpui::test]
fn a_delayed_recovery_moves_only_its_draft_and_never_steals_focus(cx: &mut TestAppContext) {
    let mut scene = draft(cx, None);
    reconnect(&mut scene, vec![elsewhere()]);
    recovery(&mut scene);
    assert!(scene.sees("send-pending"));
    scene.keys("enter");
    scene.press("send");
    assert!(scene.sent().is_empty());
    assert_eq!(scene.field(), "add tea");
    scene.press("row-site");
    scene.tell("site", Head::default());
    scene.write("a different draft");
    restored(&mut scene);
    assert_eq!(scene.field(), "a different draft");
    assert!(!scene.sees("file: tea.md"));
    scene.press("row-found");
    assert_eq!(scene.field(), "add tea");
    assert!(scene.sees("file: tea.md"));
}

#[gpui::test]
fn a_known_session_reuses_its_row_but_explicit_closes_and_copies_stay_gone(
    cx: &mut TestAppContext,
) {
    let mut scene = draft(cx, None);
    reconnect(&mut scene, vec![entry("found"), elsewhere()]);
    recovery(&mut scene);
    restored(&mut scene);
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("found".into()));
    assert_eq!(scene.field(), "add tea");
    assert!(scene.sees("file: tea.md"));
    scene.rows(vec![], &["found"]);
    assert!(!scene.sees("row-found"));
    let mut copy = entry("copy");
    copy.copy = true;
    scene.go(Page::Chat("copy".into()));
    scene.rows(vec![copy], &[]);
    scene.tell("copy", Head::default());
    reconnect(&mut scene, vec![elsewhere()]);
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Recover { .. } | Request::Open { .. }))
    );
}

#[gpui::test]
fn the_engine_can_refuse_a_deliberate_close_even_with_a_similar_row(cx: &mut TestAppContext) {
    let mut scene = draft(cx, None);
    reconnect(&mut scene, vec![entry("found"), elsewhere()]);
    recovery(&mut scene);
    let to = scene.last.get();
    scene.press("row-site");
    scene.write("another");
    scene.hear(vec![Word::News(News::Reply {
        to,
        error: Some(Refusal::NoChat),
    })]);
    assert!(!scene.sees("row-shop"));
    assert_eq!(scene.field(), "another");
    scene.press("row-found");
    assert_eq!(scene.field(), "");
    assert!(!scene.sees("file: tea.md"));
    assert!(scene.desk(|d| {
        d.kept
            .drafts
            .iter()
            .any(|(c, d)| c == "shop" && d.text == "add tea")
    }));
}

#[gpui::test]
fn an_agent_can_report_its_session_after_the_window_was_saved(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("window.json");
    let mut scene = Scene::new(cx, Some(path.clone()), vec![row("shop", 5, Status::Idle)]);
    scene.press("row-shop");
    scene.tell("shop", Head::default());
    scene.pass(450);
    let saved = || {
        serde_json::from_slice::<desk::Kept>(&std::fs::read(&path).unwrap())
            .unwrap()
            .selected_session
    };
    assert_eq!(saved(), None);
    scene.rows(vec![entry("shop")], &[]);
    scene.pass(100);
    let mut renamed = entry("shop");
    renamed.title = Title::Words("New title".into());
    scene.rows(vec![renamed.clone()], &[]);
    scene.pass(450);
    let past = saved().expect("session on file");
    assert_eq!(past.title, "New title");
    assert_eq!(past.session, "session-shop");
    renamed.session = None;
    scene.rows(vec![renamed], &[]);
    scene.pass(450);
    assert_eq!(saved(), None);
}

#[gpui::test]
fn typing_in_the_found_chat_before_confirmation_preserves_both_messages(cx: &mut TestAppContext) {
    let mut scene = draft(cx, None);
    reconnect(&mut scene, vec![elsewhere()]);
    recovery(&mut scene);
    scene.rows(vec![entry("found")], &[]);
    scene.frame(240);
    scene.press("row-found");
    scene.tell("found", Head::default());
    scene.write("and coffee");
    restored(&mut scene);
    assert_eq!(scene.field(), "add tea\n\nand coffee");
    assert!(scene.sees("file: tea.md"));
    scene.press("send");
    assert_eq!(scene.sent(), [("add tea\n\nand coffee".into(), false)]);
}

#[gpui::test]
fn the_window_does_not_queue_a_send_before_its_first_connection(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("window.json");
    std::fs::write(&file, br#"{"folder":"/w/shop"}"#).unwrap();
    let mut scene = Scene::starting(cx, Some(file));
    scene.go(Page::New);
    scene.write("send once");
    assert!(scene.sees("send-pending"));
    scene.press("send");
    scene.keys("enter");
    let new = |r: &Request| matches!(r, Request::New { .. } | Request::Send { .. });
    assert!(!scene.asked().iter().any(new));
    assert_eq!(scene.field(), "send once");
    scene.hear(vec![
        Word::Here,
        Word::News(News::Agent(agent("claude"))),
        Word::News(News::Rows {
            revision: [1, 1],
            rows: vec![],
            gone: vec![],
        }),
    ]);
    assert!(!scene.sees("send-pending"));
    assert!(!scene.asked().iter().any(new));
    assert_eq!(scene.field(), "send once");
    scene.press("send");
    assert_eq!(scene.sent(), [("send once".into(), false)]);
}

#[gpui::test]
fn replacing_a_lost_journal_can_restart_the_list_counter(cx: &mut TestAppContext) {
    let mut scene = draft(cx, None);
    let list = |revision, rows| {
        Word::News(News::Rows {
            revision,
            rows,
            gone: vec![],
        })
    };
    scene.hear(vec![list([8, 17], vec![entry("shop"), elsewhere()])]);
    scene.hear(vec![
        Word::Away("offline".to_owned()),
        Word::Here,
        list([1, 1], vec![elsewhere()]),
    ]);
    recovery(&mut scene);
    scene.hear(vec![
        list([1, 2], vec![entry("found")]),
        Word::News(News::Is {
            asked: "shop".into(),
            chat: "found".into(),
        }),
    ]);
    scene.tell("found", Head::default());
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("found".into()));
    assert_eq!(scene.field(), "add tea");
    assert!(scene.sees("file: tea.md"));
}

#[gpui::test]
fn an_unconfirmed_send_returns_words_and_files_with_a_warning_even_offline(
    cx: &mut TestAppContext,
) {
    let mut scene = draft(cx, None);
    scene.press("send");
    let to = scene.last.get();
    assert_eq!(scene.sent(), [("add tea".into(), false)]);
    scene.hear(vec![
        Word::Away("offline".into()),
        Word::News(News::Reply {
            to,
            error: Some(Refusal::Unconfirmed),
        }),
    ]);
    assert_eq!(scene.field(), "add tea");
    assert!(scene.sees("file: tea.md"));
    assert!(scene.model(|m| {
        m.notice()
            .is_some_and(|n| n.body.contains("Check the thread before trying again"))
    }));
    reconnect(&mut scene, vec![entry("shop"), elsewhere()]);
    scene.tell("shop", Head::default());
    assert_eq!(scene.field(), "add tea");
    assert!(scene.sees("file: tea.md"));
    assert!(scene.sent().is_empty());
}

fn prepared_chat(scene: &mut Scene) -> String {
    scene.pass(400);
    let requests = scene.asked();
    assert!(
        !requests
            .iter()
            .any(|r| matches!(r, Request::New { .. } | Request::Send { .. }))
    );
    requests
        .into_iter()
        .find_map(|r| match r {
            Request::Ahead { chat, .. } => Some(chat),
            _ => None,
        })
        .expect("prepared agent")
}

#[gpui::test]
fn a_failed_first_message_never_travels_to_another_new_recipient(cx: &mut TestAppContext) {
    for recipient in ["folder", "agent", "same"] {
        let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
        let project = |scene: &mut Scene, path: &str| {
            let model = scene.shell.read_with(&scene.cx, |s, _| s.model.clone());
            scene
                .cx
                .update(|_, cx| model.update(cx, |m, cx| m.choose_project(path.into(), cx)));
            scene.cx.run_until_parked();
        };
        scene.go(Page::New);
        scene.write("cart");
        scene.press("attach");
        scene
            .cx
            .simulate_path_prompt_response(|_| Some(vec!["/w/shop/cart.md".into()]));
        scene.cx.run_until_parked();
        scene.keys("enter");
        let id = scene.last.get();
        assert_eq!(scene.sent(), [("cart".into(), false)]);
        scene.go(Page::New);
        if recipient == "folder" {
            project(&mut scene, "/w/site");
        } else if recipient == "agent" {
            scene.press("agent");
            scene.press("line-1");
        }
        scene.write("site");
        scene.hear(vec![
            Word::News(News::Reply {
                to: id - 1,
                error: Some(Refusal::NotReceived),
            }),
            Word::News(News::Reply {
                to: id,
                error: Some(Refusal::NoChat),
            }),
        ]);
        assert_eq!(scene.field(), "site");
        assert!(!scene.sees("file: cart.md"));
        assert!(scene.model(|m| {
            m.notice()
                .is_some_and(|n| n.body.contains("original project"))
        }));
        assert!(scene.sent().is_empty());
        if recipient != "same" {
            scene.keys("cmd-a backspace");
            assert!(!scene.sees("park-draft"));
        }
        if recipient == "folder" {
            project(&mut scene, "/w/shop");
        } else if recipient == "agent" {
            scene.press("agent");
            scene.press("line-0");
        }
        scene.press("park-draft");
        assert_eq!(scene.field(), "cart");
        assert!(scene.sees("file: cart.md"));
        if recipient == "same" {
            scene.press("park-draft");
            assert_eq!(scene.field(), "site");
            assert!(!scene.sees("file: cart.md"));
        }
    }
}

#[gpui::test]
fn compact_as_the_first_action_cannot_create_a_thread(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    scene.go(Page::New);
    scene.write("/compact dates");
    scene.keys("enter");
    assert_eq!(scene.field(), "/compact dates");
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::New { .. } | Request::Send { .. }))
    );
}

#[gpui::test]
fn a_rejected_agent_or_folder_returns_the_first_message_once_before_the_send_reply(
    cx: &mut TestAppContext,
) {
    for error in [
        Refusal::NoAgent,
        Refusal::MissingFolder,
        Refusal::FolderUnavailable,
    ] {
        let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
        scene.go(Page::New);
        scene.write("delivery");
        scene.keys("enter");
        let sent = scene.last.get();
        scene.hear(vec![refused(sent - 1, error)]);
        assert_eq!(scene.desk(|d| d.page.clone()), Page::New);
        assert_eq!(scene.field(), "delivery");
        scene.write("!");
        scene.hear(vec![refused(sent, Refusal::NoChat)]);
        assert_eq!(scene.field(), "delivery!");
        // The same button parks a nonempty field. Clear it to check
        // that the late refusal left no second copy to restore.
        scene.keys("cmd-a backspace");
        assert!(scene.field().is_empty());
        assert!(!scene.sees("park-draft"));
    }
}

#[gpui::test]
fn a_missing_first_send_is_editable_and_recreates_the_conversation_only_on_request(
    cx: &mut TestAppContext,
) {
    for (new_error, send_error, ahead) in [
        (Refusal::Unconfirmed, Refusal::Unconfirmed, false),
        (Refusal::Unconfirmed, Refusal::Unconfirmed, true),
        (Refusal::NotReceived, Refusal::NotReceived, true),
        (Refusal::MissingFolder, Refusal::NoChat, false),
    ] {
        for new_first in [true, false] {
            let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
            scene.go(Page::New);
            scene.write("tea");
            scene.press("attach");
            scene
                .cx
                .simulate_path_prompt_response(|_| Some(vec!["/w/shop/tea.md".into()]));
            scene.cx.run_until_parked();
            let prepared = ahead.then(|| prepared_chat(&mut scene));
            scene.keys("enter");
            let id = scene.last.get();
            let first = scene.desk(|d| d.page.chat().unwrap().to_owned());
            assert_eq!(scene.sent(), [("tea".into(), false)]);
            if let Some(prepared) = prepared {
                assert_eq!(first, prepared);
            }
            if ahead && new_first {
                scene.hear(vec![Word::Away("offline".into())]);
                reconnect(&mut scene, vec![]);
                // A prepared agent may answer Watch despite not having a row.
                scene.tell(&first, Head::default());
            }
            let creation = Word::News(News::Reply {
                to: id - 1,
                error: Some(new_error),
            });
            let send = Word::News(News::Reply {
                to: id,
                error: Some(send_error),
            });
            scene.hear(if new_first {
                vec![creation, send]
            } else {
                vec![send, creation]
            });
            if ahead && new_first {
                scene.tell(&first, Head::default());
            } else {
                scene.hear(vec![Word::Away("offline".into())]);
                reconnect(&mut scene, vec![]);
            }
            assert!(scene.sent().is_empty());
            assert_eq!(scene.desk(|d| d.page.clone()), Page::New);
            assert!(scene.desk(|d| d.row(&first).is_none()));
            assert_eq!(scene.field(), "tea");
            assert!(scene.sees("file: tea.md"));
            scene.write(" today");
            let retry = (ahead && !new_first).then(|| {
                let retry = prepared_chat(&mut scene);
                scene.hear(vec![Word::News(News::Reply {
                    to: scene.ahead.get(),
                    error: None,
                })]);
                assert!(
                    scene
                        .asked()
                        .iter()
                        .all(|r| !matches!(r, Request::New { .. } | Request::Send { .. }))
                );
                retry
            });
            scene.keys("enter");
            let requests = scene.asked();
            let mut new = requests.iter().filter_map(|r| match r {
                Request::New { chat, .. } => Some(chat),
                _ => None,
            });
            let chat = new.next().expect("a fresh creation request");
            assert!(new.next().is_none());
            assert_ne!(chat, &first);
            if let Some(retry) = retry {
                assert_eq!(chat, &retry);
            }
            assert!(
                requests
                    .iter()
                    .any(|r| matches!(r, Request::Send { chat: who, message, .. }
                if who == chat && message.text.contains("today") && message.files.len() == 1))
            );
        }
    }
}

#[gpui::test]
fn a_refused_creation_keeps_every_message_and_file_in_send_order(cx: &mut TestAppContext) {
    for second_first in [false, true] {
        let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
        let (first, second, created) = two_messages(&mut scene);
        scene.write("newer words");
        let next = refused(second, Refusal::NoChat);
        if second_first {
            scene.hear(vec![next.clone()]);
        }
        scene.hear(vec![
            refused(first - 1, Refusal::MissingFolder),
            refused(first, Refusal::NoChat),
        ]);
        if !second_first {
            scene.hear(vec![next]);
        }
        assert_eq!(scene.desk(|d| d.page.clone()), Page::New);
        assert!(scene.desk(|d| d.row(&created.chat).is_none()));
        assert_eq!(scene.field(), "cart\n\nshipping\n\nnewer words");
        assert!(scene.sees("file: cart.md") && scene.sees("file: shipping.md"));
        assert!(scene.sent().is_empty());
        scene.press("send");
        let requests = scene.asked();
        let new: Vec<_> = requests
            .iter()
            .filter_map(|r| match r {
                Request::New { chat, .. } => Some(chat),
                _ => None,
            })
            .collect();
        let [retry] = &new[..] else {
            panic!("{requests:?}")
        };
        assert_ne!(*retry, &created.chat);
        let sent: Vec<_> = requests
            .iter()
            .filter_map(|r| match r {
                Request::Send { chat, message, .. } if chat == *retry => Some(message),
                _ => None,
            })
            .collect();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].text, "cart\n\nshipping\n\nnewer words");
        assert_eq!(sent[0].files, ["/w/shop/cart.md", "/w/shop/shipping.md"]);
        scene.hear(vec![refused(second, Refusal::NoChat)]);
        assert!(scene.field().is_empty() && scene.sent().is_empty());
    }
}

fn refused(to: u64, why: Refusal) -> Word {
    Word::News(News::Reply {
        to,
        error: Some(why),
    })
}

fn two_messages(scene: &mut Scene) -> (u64, u64, Row) {
    scene.go(Page::New);
    let send = |scene: &mut Scene, text: &str| {
        scene.write(text);
        scene.press("attach");
        scene
            .cx
            .simulate_path_prompt_response(|_| Some(vec![format!("/w/shop/{text}.md").into()]));
        scene.cx.run_until_parked();
        let prepared = (text == "cart").then(|| prepared_chat(scene));
        scene.keys("enter");
        if let Some(chat) = prepared {
            assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat(chat));
        }
        scene.last.get()
    };
    let first = send(scene, "cart");
    let created = scene.desk(|d| d.open().unwrap().clone());
    let second = send(scene, "shipping");
    assert!(second > first);
    assert_eq!(
        scene.sent(),
        [("cart".into(), false), ("shipping".into(), false)]
    );
    (first, second, created)
}

#[gpui::test]
fn a_second_refusal_cannot_follow_the_user_into_a_different_project(cx: &mut TestAppContext) {
    let site = Row {
        folder: "/w/site".into(),
        project: "/w/site".into(),
        ..elsewhere()
    };
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle), site]);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", Head::default());
    let (first, second, _) = two_messages(&mut scene);
    scene.go(Page::Chat("site".into()));
    scene.tell("site", Head::default());
    scene.write("site draft");
    scene.hear(vec![
        refused(first - 1, Refusal::MissingFolder),
        refused(first, Refusal::NoChat),
    ]);
    scene.hear(vec![refused(second, Refusal::NoChat)]);
    assert_eq!(scene.field(), "site draft");
    assert!(!scene.sees("file: cart.md") && !scene.sees("file: shipping.md"));
    scene.go(Page::New);
    assert!(scene.field().is_empty() && !scene.sees("park-draft"));
    scene.go(Page::Chat("a".into()));
    scene.go(Page::New);
    scene.press("park-draft");
    assert_eq!(scene.field(), "cart\n\nshipping");
    assert!(scene.sees("file: cart.md") && scene.sees("file: shipping.md"));
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn a_new_recipient_cannot_split_or_take_the_other_agents_first_messages(cx: &mut TestAppContext) {
    for late in [true, false] {
        let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
        let (first, second, _) = two_messages(&mut scene);
        scene.frame(240);
        scene.press("agent");
        scene.press("line-1");
        assert!(scene.desk(|d| d.next_agent().is_some_and(|n| n.agent == "codex")));
        if late {
            scene.hear(vec![refused(second, Refusal::NoChat)]);
        }
        let mut replies = vec![
            refused(first - 1, Refusal::MissingFolder),
            refused(first, Refusal::NoChat),
        ];
        if !late {
            replies.push(refused(second, Refusal::NoChat));
        }
        scene.hear(replies);
        assert_eq!(scene.desk(|d| d.page.clone()), Page::New);
        assert_eq!(
            scene.desk(|d| d.agent_here().unwrap().agent.clone()),
            "claude"
        );
        assert!(scene.field().is_empty());
        scene.press("park-draft");
        assert_eq!(scene.field(), "cart\n\nshipping");
        assert!(scene.sees("file: cart.md") && scene.sees("file: shipping.md"));
        assert!(scene.sent().is_empty());
    }
}

#[gpui::test]
fn an_occupied_id_cannot_inherit_pending_messages_files_or_later_typing(cx: &mut TestAppContext) {
    for offline in [false, true] {
        let mut scene = Scene::new(cx, None, vec![elsewhere()]);
        let (a, b, mut other) = two_messages(&mut scene);
        scene.write("newer");
        other.original = Some(11);
        other.status = Status::Idle;
        other.opening = 33;
        if offline {
            scene.hear(vec![Word::Away("offline".into()), Word::Here]);
        }
        scene.hear(vec![Word::News(News::Rows {
            rows: vec![other.clone()],
            gone: vec![],
            revision: [4, 1],
        })]);
        let error = if offline {
            Refusal::NotReceived
        } else {
            Refusal::Over
        };
        scene.hear(vec![
            refused(a - 1, if offline { error } else { Refusal::Exists }),
            refused(a, error),
            refused(b, error),
        ]);
        assert!(scene.desk(|d| d.row(&other.chat).is_some_and(|r| r.opening == 33)));
        scene.go(Page::Chat(other.chat.clone()));
        scene.tell(&other.chat, Head::default());
        assert!(scene.field().is_empty() && !scene.sees("park-draft"));
        scene.keys("enter");
        assert!(scene.sent().is_empty());
        scene.go(Page::New);
        assert!(scene.field().is_empty());
        scene.press("park-draft");
        assert_eq!(scene.field(), "cart\n\nshipping\n\nnewer");
        assert!(scene.sees("file: cart.md") && scene.sees("file: shipping.md"));
        assert!(scene.sent().is_empty());
    }
}

#[gpui::test]
fn only_the_proven_thread_receives_first_refusals_and_later_edits(cx: &mut TestAppContext) {
    for proof_first in [false, true] {
        for replaced in [false, true] {
            let mut scene = Scene::new(cx, None, vec![elsewhere()]);
            let (a, b, mut row) = two_messages(&mut scene);
            scene.write("newer");
            row.original = Some(if replaced { 11 } else { 10 });
            row.status = Status::Idle;
            row.temporary = true;
            row.opening = if replaced { 33 } else { 32 };
            let proof = Word::News(News::Created {
                to: a - 1,
                original: 10,
                opening: talk::wire::Opening {
                    generation: 4,
                    opening: 32,
                    creating: None,
                },
            });
            let list = Word::News(News::Rows {
                rows: vec![row.clone()],
                gone: vec![],
                revision: [4, 1],
            });
            scene.hear(vec![Word::Away("offline".into()), Word::Here]);
            let order = if proof_first {
                [proof, list]
            } else {
                [list, proof]
            };
            for word in order {
                scene.hear(vec![word]);
            }
            scene.hear(vec![
                accepted(a - 1),
                accepted(a),
                refused(b, Refusal::NotReceived),
            ]);
            assert!(scene.desk(|d| d.row(&row.chat).is_some_and(|r| r.opening == row.opening)));
            if replaced {
                assert!(scene.field().is_empty() && !scene.sees("park-draft"));
                scene.go(Page::New);
                assert!(scene.field().is_empty());
                scene.press("park-draft");
                assert_eq!(scene.field(), "newer");
                scene.press("park-draft");
            }
            let expected = if replaced {
                "shipping"
            } else {
                "shipping\n\nnewer"
            };
            assert_eq!(scene.field(), expected);
            assert!(!scene.sees("file: cart.md") && scene.sees("file: shipping.md"));
            assert!(scene.sent().is_empty());
        }
    }
}

#[gpui::test]
fn a_recovered_positive_receipt_alone_never_proves_the_opening_after_a_crash(
    cx: &mut TestAppContext,
) {
    for restart_window in [false, true] {
        for listed in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let file = root.path().join("window.json");
            let mut scene = Scene::new(cx, Some(file.clone()), vec![elsewhere()]);
            let (a, b, mut row) = two_messages(&mut scene);
            scene.write("newer");
            row.opening = 33;
            row.status = Status::Idle;
            row.temporary = true;
            let mut rows = vec![elsewhere()];
            if listed {
                rows.push(row.clone());
            }
            if restart_window {
                scene.hear(vec![accepted(a)]);
                scene.pass(450);
                drop(scene);
                scene = Scene::starting(cx, Some(file));
            } else {
                scene.hear(vec![Word::Away("offline".into())]);
            }
            scene.hear(vec![
                Word::Here,
                Word::News(News::Agent(agent("claude"))),
                Word::News(News::Agent(agent("codex"))),
                Word::News(News::Rows {
                    revision: [9, 1],
                    rows,
                    gone: vec![],
                }),
            ]);
            if !restart_window {
                scene.hear(vec![accepted(a - 1)]);
                scene.hear(vec![accepted(a), refused(b, Refusal::Unconfirmed)]);
            }
            if listed {
                scene.go(Page::Chat(row.chat.clone()));
                scene.tell(&row.chat, Head::default());
                assert!(scene.field().is_empty() && !scene.sees("park-draft"));
            } else {
                assert!(scene.desk(|d| d.row(&row.chat).is_none()));
            }
            scene.go(Page::New);
            assert!(scene.field().is_empty());
            scene.press("park-draft");
            assert_eq!(scene.field(), "shipping\n\nnewer");
            assert!(!scene.sees("file: cart.md") && scene.sees("file: shipping.md"));
            assert!(scene.sent().is_empty());
        }
    }
}

#[gpui::test]
fn a_first_refusal_after_replacing_a_row_waits_for_the_original_thread(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![elsewhere()]);
    let (a, b, mut original) = two_messages(&mut scene);
    original.opened = 50;
    original.original = Some(10);
    original.status = Status::Idle;
    scene.hear(vec![accepted(a - 1)]);
    scene.rows(vec![original.clone()], &[]);
    scene.hear(vec![refused(a, Refusal::NotReceived)]);
    let other = Row {
        original: Some(11),
        ..original.clone()
    };
    scene.rows(vec![other], &[]);
    scene.hear(vec![refused(b, Refusal::Unconfirmed)]);
    assert!(scene.field().is_empty() && !scene.sees("park-draft"));
    assert!(!scene.sees("file: cart.md") && !scene.sees("file: shipping.md"));
    scene.keys("enter");
    assert!(scene.sent().is_empty());
    let reopened = Row {
        opened: 60,
        ..original
    };
    scene.rows(vec![reopened], &[]);
    if scene.field().is_empty() {
        scene.press("park-draft");
    }
    assert_eq!(scene.field(), "cart\n\nshipping");
    assert!(scene.sees("file: cart.md") && scene.sees("file: shipping.md"));
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn a_parked_first_message_remembers_the_original_even_after_restart(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("window.json");
    let mut scene = Scene::new(cx, Some(file.clone()), vec![elsewhere()]);
    let (a, b, mut original) = two_messages(&mut scene);
    original.original = Some(10);
    original.status = Status::Idle;
    scene.hear(vec![accepted(a - 1)]);
    scene.rows(vec![original.clone()], &[]);
    scene.press("agent");
    scene.press("line-1");
    scene.hear(vec![
        refused(b, Refusal::NotReceived),
        refused(a, Refusal::NotReceived),
    ]);
    assert!(scene.field().is_empty() && !scene.sees("park-draft"));
    scene.pass(450);
    drop(scene);
    let other = Row {
        original: Some(11),
        ..original.clone()
    };
    let mut next = Scene::new(cx, Some(file), vec![other]);
    next.tell(&original.chat, Head::default());
    next.press("agent");
    next.press("line-0");
    assert!(next.field().is_empty() && !next.sees("park-draft"));
    next.rows(vec![original], &[]);
    next.press("park-draft");
    assert_eq!(next.field(), "cart\n\nshipping");
    assert!(next.sees("file: cart.md") && next.sees("file: shipping.md"));
    assert!(next.sent().is_empty());
}

#[gpui::test]
fn a_late_ordinary_refusal_cannot_reach_a_replacement_with_the_same_name(cx: &mut TestAppContext) {
    let mut scene = draft(cx, None);
    scene.keys("enter");
    let id = scene.last.get();
    assert_eq!(scene.sent(), [("add tea".into(), false)]);
    scene.rows(
        vec![Row {
            original: Some(4),
            ..entry("shop")
        }],
        &[],
    );
    scene.hear(vec![refused(id, Refusal::NotReceived)]);
    assert!(scene.field().is_empty() && !scene.sees("park-draft"));
    assert!(!scene.sees("file: tea.md"));
    scene.rows(
        vec![Row {
            opened: 8,
            original: Some(5),
            ..entry("shop")
        }],
        &[],
    );
    if scene.field().is_empty() {
        scene.press("park-draft");
    }
    assert_eq!(scene.field(), "add tea");
    assert!(scene.sees("file: tea.md"));
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn returned_first_messages_stay_with_their_recipient_while_creation_is_pending(
    cx: &mut TestAppContext,
) {
    #[derive(PartialEq)]
    enum Creation {
        Refused,
        Accepted,
        Listed,
    }
    for (second_first, creation) in [
        (true, Creation::Refused),
        (false, Creation::Accepted),
        (true, Creation::Listed),
    ] {
        let mut scene = Scene::new(cx, None, vec![elsewhere()]);
        let (first, second, created) = two_messages(&mut scene);
        scene.write("newer");
        let order = if second_first {
            [second, first]
        } else {
            [first, second]
        };
        for id in order {
            scene.hear(vec![refused(id, Refusal::NotReceived)]);
        }
        assert_eq!(scene.field(), "cart\n\nshipping\n\nnewer");
        scene.write(" words");
        scene.frame(240);
        scene.press("agent");
        scene.press("line-1");
        assert!(scene.field().is_empty() && !scene.sees("park-draft"));
        assert!(!scene.sees("file: cart.md") && !scene.sees("file: shipping.md"));
        if creation == Creation::Refused {
            scene.hear(vec![refused(first - 1, Refusal::MissingFolder)]);
            assert_eq!(scene.desk(|d| d.page.clone()), Page::New);
        } else {
            if creation == Creation::Accepted {
                scene.hear(vec![accepted(first - 1)]);
            }
            scene.rows(vec![created.clone()], &[]);
            scene.tell(&created.chat, Head::default());
            assert_eq!(
                scene.desk(|d| d.page.clone()),
                Page::Chat(created.chat.clone())
            );
            assert!(scene.field().is_empty() && !scene.sees("park-draft"));
            scene.press("agent");
            scene.press("line-0");
        }
        assert_eq!(
            scene.desk(|d| d.agent_here().unwrap().agent.clone()),
            "claude"
        );
        scene.press("park-draft");
        assert_eq!(scene.field(), "cart\n\nshipping\n\nnewer words");
        assert!(scene.sees("file: cart.md") && scene.sees("file: shipping.md"));
        if creation == Creation::Listed {
            scene.hear(vec![refused(first - 1, Refusal::Unconfirmed)]);
        }
        assert!(!scene.asked().iter().any(|r| matches!(
            r,
            Request::New { .. } | Request::Send { .. } | Request::Pass { .. }
        )));
        scene.keys("enter");
        let requests = scene.asked();
        assert_eq!(
            requests.iter().any(|r| matches!(r, Request::New { .. })),
            creation == Creation::Refused
        );
        assert!(
            requests
                .iter()
                .any(|r| matches!(r, Request::Send { chat, message, .. }
            if (chat == &created.chat) == (creation != Creation::Refused)
                && message.text == "cart\n\nshipping\n\nnewer words"
                && message.files == ["/w/shop/cart.md", "/w/shop/shipping.md"]))
        );
    }
}

#[gpui::test]
fn each_first_draft_notice_follows_its_own_thread_in_both_languages(cx: &mut TestAppContext) {
    let park = |scene: &mut Scene, text: &str| {
        scene.go(Page::New);
        scene.write(text);
        scene.keys("enter");
        let send = scene.last.get();
        scene.hear(vec![refused(send, Refusal::NotReceived)]);
        assert_eq!(scene.field(), text);
        scene.frame(240);
        scene.press("agent");
        scene.press("line-1");
        assert!(scene.field().is_empty() && !scene.sees("park-draft"));
        send - 1
    };
    let shows = |scene: &mut Scene, words: &str| {
        scene.tree().iter().any(|node| {
            ["label", "description"].iter().any(|key| {
                node["aria"][key]
                    .as_str()
                    .is_some_and(|s| s.contains(words))
            })
        })
    };
    for (russian, original, new) in [
        (
            false,
            "original thread",
            "new thread with the original project and agent",
        ),
        (
            true,
            "исходном треде",
            "новый тред с исходным проектом и агентом",
        ),
    ] {
        feed::lang::using(russian, || {
            let mut scene = Scene::new(cx, None, vec![elsewhere()]);
            scene.adapter(true);
            let cart = park(&mut scene, "cart");
            let shipping = park(&mut scene, "shipping");
            assert!(shows(&mut scene, original) && !shows(&mut scene, new));
            // Only the first chat disappeared. Both routes are now valid.
            scene.hear(vec![refused(cart, Refusal::MissingFolder)]);
            assert!(shows(&mut scene, original) && shows(&mut scene, new));
            scene.hear(vec![refused(shipping, Refusal::MissingFolder)]);
            assert!(!shows(&mut scene, original) && shows(&mut scene, new));
            assert_eq!(scene.desk(|d| d.page.clone()), Page::New);
            scene.press("park-draft");
            assert_eq!(scene.field(), "cart");
            scene.press("park-draft");
            assert_eq!(scene.field(), "shipping");
        });
    }
}

#[gpui::test]
fn confirming_creation_between_two_pending_sends_cannot_split_their_return(
    cx: &mut TestAppContext,
) {
    for row_first in [false, true] {
        let mut scene = Scene::new(cx, None, vec![elsewhere()]);
        scene.go(Page::New);
        scene.write("cart");
        scene.keys("enter");
        let first = scene.last.get();
        let created = scene.desk(|d| d.open().unwrap().clone());
        if row_first {
            scene.rows(vec![created], &[]);
        } else {
            scene.hear(vec![accepted(first - 1)]);
        }
        scene.write("shipping");
        scene.keys("enter");
        let second = scene.last.get();
        assert_eq!(
            scene.sent(),
            [("cart".into(), false), ("shipping".into(), false)]
        );
        scene.frame(240);
        scene.press("agent");
        scene.press("line-1");
        scene.hear(vec![refused(first, Refusal::NotReceived)]);
        scene.hear(vec![refused(second, Refusal::NotReceived)]);
        assert!(scene.field().is_empty() && !scene.sees("park-draft"));
        assert!(scene.model(|m| {
            m.notice()
                .is_some_and(|n| n.body.contains("original thread"))
        }));
        scene.press("agent");
        scene.press("line-0");
        scene.press("park-draft");
        assert_eq!(scene.field(), "cart\n\nshipping");
        assert!(scene.sent().is_empty());
    }
}

#[gpui::test]
fn returned_first_messages_outlive_an_empty_chat_after_every_receipt(cx: &mut TestAppContext) {
    #[derive(PartialEq)]
    enum Action {
        Leave,
        Park,
        Switch,
    }
    for action in [Action::Leave, Action::Park, Action::Switch] {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("window.json");
        let mut scene = Scene::new(cx, Some(file.clone()), vec![elsewhere()]);
        let (first, second, created) = two_messages(&mut scene);
        scene.hear(vec![accepted(first - 1)]);
        scene.rows(vec![created], &[]);
        scene.hear(vec![refused(first, Refusal::NotReceived)]);
        scene.hear(vec![refused(second, Refusal::NotReceived)]);
        assert_eq!(scene.field(), "cart\n\nshipping");
        scene.write(" today");
        match action {
            Action::Park => scene.press("park-draft"),
            Action::Switch => {
                scene.press("agent");
                scene.press("line-1");
            }
            Action::Leave => {}
        }
        scene.pass(450);
        drop(scene);

        let mut next = Scene::new(cx, Some(file), vec![elsewhere()]);
        assert_eq!(next.desk(|d| d.page.clone()), Page::New);
        if action != Action::Leave {
            assert!(next.field().is_empty());
            assert!(next.model(|m| m.notice().is_some_and(|n| {
                n.body
                    .contains("new thread with the original project and agent")
            })));
            next.press("park-draft");
        }
        assert_eq!(next.field(), "cart\n\nshipping today");
        assert!(next.sees("file: cart.md") && next.sees("file: shipping.md"));
        next.press("agent");
        next.press("line-1");
        assert!(next.field().is_empty() && !next.sees("park-draft"));
        next.press("agent");
        next.press("line-0");
        next.press("park-draft");
        assert_eq!(next.field(), "cart\n\nshipping today");
        assert!(next.sent().is_empty());
    }
}

#[gpui::test]
fn retrying_a_returned_first_message_keeps_its_edits_until_a_send_is_accepted(
    cx: &mut TestAppContext,
) {
    #[derive(PartialEq)]
    enum Outcome {
        Refused,
        Pending,
        Accepted,
    }
    for outcome in [Outcome::Refused, Outcome::Pending, Outcome::Accepted] {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("window.json");
        let mut scene = Scene::new(cx, Some(file.clone()), vec![elsewhere()]);
        let (first, second, created) = two_messages(&mut scene);
        scene.hear(vec![accepted(first - 1)]);
        scene.rows(vec![created.clone()], &[]);
        scene.hear(vec![
            refused(first, Refusal::NotReceived),
            refused(second, Refusal::NotReceived),
        ]);
        scene.write(" today");
        scene.keys("enter");
        let retry = scene.last.get();
        let requests = scene.asked();
        assert!(!requests.iter().any(|r| matches!(r, Request::New { .. })));
        assert!(requests.iter().any(|r| matches!(r, Request::Send { chat, message, .. }
            if chat == &created.chat && message.text == "cart\n\nshipping today" && message.files.len() == 2)));
        match outcome {
            Outcome::Refused => {
                scene.hear(vec![refused(retry, Refusal::NotReceived)]);
                assert_eq!(scene.field(), "cart\n\nshipping today");
            }
            Outcome::Accepted => scene.hear(vec![accepted(retry)]),
            Outcome::Pending => {}
        }
        scene.pass(450);
        drop(scene);

        let mut rows = vec![elsewhere()];
        if outcome == Outcome::Accepted {
            rows.push(created);
        }
        let mut next = Scene::new(cx, Some(file), rows);
        if outcome == Outcome::Accepted {
            assert!(next.field().is_empty() && !next.sees("park-draft"));
        } else {
            assert_eq!(next.desk(|d| d.page.clone()), Page::New);
            assert_eq!(next.field(), "cart\n\nshipping today");
            assert!(next.sees("file: cart.md") && next.sees("file: shipping.md"));
        }
        assert!(next.sent().is_empty());
    }
}

#[gpui::test]
fn restarting_only_the_engine_can_hide_a_confirmed_but_empty_chat(cx: &mut TestAppContext) {
    for previously_listed in [false, true] {
        let mut scene = Scene::new(cx, None, vec![elsewhere()]);
        let (first, second, created) = two_messages(&mut scene);
        scene.hear(vec![accepted(first - 1)]);
        if previously_listed {
            scene.rows(vec![created.clone()], &[]);
        }
        scene.hear(vec![Word::Away("offline".into()), Word::Here]);
        scene.tell(&created.chat, Head::default());
        assert_eq!(
            scene.desk(|d| d.page.clone()),
            Page::Chat(created.chat.clone())
        );
        scene.rows(vec![elsewhere()], &[]);
        scene.hear(vec![refused(first, Refusal::NotReceived)]);
        scene.hear(vec![refused(second, Refusal::Unconfirmed)]);
        assert_eq!(scene.desk(|d| d.page.clone()), Page::New);
        assert_eq!(scene.field(), "cart\n\nshipping");
        assert!(scene.sees("file: cart.md") && scene.sees("file: shipping.md"));
        assert!(scene.sent().is_empty());
    }
}

#[gpui::test]
fn closing_a_chat_keeps_returned_messages_out_of_the_new_thread_field(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("window.json");
    let mut scene = Scene::new(cx, Some(file.clone()), vec![elsewhere()]);
    let (first, second, created) = two_messages(&mut scene);
    scene.hear(vec![accepted(first - 1)]);
    scene.rows(vec![created.clone()], &[]);
    scene.hear(vec![
        refused(first, Refusal::NotReceived),
        refused(second, Refusal::NotReceived),
    ]);
    assert_eq!(scene.field(), "cart\n\nshipping");
    scene.rows(vec![], &[&created.chat]);
    scene.pass(450);
    drop(scene);

    let mut next = Scene::new(cx, Some(file), vec![elsewhere()]);
    next.go(Page::New);
    assert!(next.field().is_empty() && !next.sees("park-draft"));
    next.rows(vec![created.clone()], &[]);
    next.go(Page::Chat(created.chat.clone()));
    next.tell(&created.chat, Head::default());
    assert_eq!(next.field(), "cart\n\nshipping");
    assert!(next.sees("file: cart.md") && next.sees("file: shipping.md"));
}

#[gpui::test]
fn a_confirmed_message_never_returns_with_an_uncertain_neighbour(cx: &mut TestAppContext) {
    for accepted in ["cart", "shipping"] {
        let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
        let (first, second, created) = two_messages(&mut scene);
        let (sent, failed, words) = if accepted == "cart" {
            (first, second, "shipping")
        } else {
            (second, first, "cart")
        };
        scene.hear(vec![
            Word::Away("offline".into()),
            refused(first - 1, Refusal::Unconfirmed),
            refused(failed, Refusal::Unconfirmed),
        ]);
        reconnect(&mut scene, vec![created.clone()]);
        scene.hear(vec![Word::News(News::Reply {
            to: sent,
            error: None,
        })]);
        scene.tell(&created.chat, Head::default());
        assert_eq!(scene.field(), words);
        assert_eq!(scene.sees("file: cart.md"), words == "cart");
        assert_eq!(scene.sees("file: shipping.md"), words == "shipping");
        assert!(scene.sent().is_empty());
        scene.press("send");
        let requests = scene.asked();
        assert!(!requests.iter().any(|r| matches!(r, Request::New { .. })));
        assert!(
            requests
                .iter()
                .any(|r| matches!(r, Request::Send {chat, message, ..}
            if chat == &created.chat && message.text == words && message.files.len() == 1))
        );
    }
}

#[gpui::test]
fn provisional_drafts_follow_the_first_list_after_restarting_offline(cx: &mut TestAppContext) {
    for confirmed in [true, false] {
        for receipts in 0..=2 {
            let root = tempfile::tempdir().unwrap();
            let file = root.path().join("window.json");
            let mut scene = Scene::new(cx, Some(file.clone()), vec![row("a", 1, Status::Idle)]);
            let (first, second, created) = two_messages(&mut scene);
            // Ahead can answer a watch even if New never reached the engine.
            scene.tell(&created.chat, Head::default());
            if receipts > 0 {
                scene.hear(vec![
                    Word::Away("offline".into()),
                    refused(first, Refusal::Unconfirmed),
                    refused(first - 1, Refusal::Unconfirmed),
                ]);
            }
            if receipts == 2 {
                scene.hear(vec![refused(second, Refusal::Unconfirmed)]);
            }
            scene.pass(450);
            drop(scene);
            let mut rows = vec![row("a", 1, Status::Idle)];
            if confirmed {
                rows.push(created.clone());
            }
            let mut next = Scene::new(cx, Some(file), rows);
            next.tell(&created.chat, Head::default());
            let expected = if confirmed {
                Page::Chat(created.chat.clone())
            } else {
                Page::New
            };
            assert_eq!(next.desk(|d| d.page.clone()), expected);
            assert_eq!(next.field(), "cart\n\nshipping");
            assert!(next.sees("file: cart.md") && next.sees("file: shipping.md"));
            assert!(
                !next
                    .asked()
                    .iter()
                    .any(|r| matches!(r, Request::New { .. } | Request::Send { .. }))
            );
            next.keys("enter");
            let requests = next.asked();
            assert_eq!(
                requests.iter().any(|r| matches!(r, Request::New { .. })),
                !confirmed
            );
            assert!(requests.iter().any(|r| matches!(r, Request::Send {chat, message, ..}
                if (chat == &created.chat) == confirmed && message.text == "cart\n\nshipping" && message.files.len() == 2)));
        }
    }
}

#[gpui::test]
fn a_creation_receipt_before_restart_cannot_replace_the_first_list(cx: &mut TestAppContext) {
    for (listed, accepted_first) in [(false, false), (true, false), (true, true)] {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("window.json");
        let mut scene = Scene::new(cx, Some(file.clone()), vec![elsewhere()]);
        let (first, _, created) = two_messages(&mut scene);
        scene.hear(vec![accepted(first - 1)]);
        if accepted_first {
            scene.hear(vec![accepted(first)]);
        }
        scene.pass(450);
        drop(scene);

        let mut next = Scene::starting(cx, Some(file));
        next.hear(vec![Word::Here]);
        // Even an empty chat hidden by the restarted engine can answer Watch.
        next.tell(&created.chat, Head::default());
        let original = Page::Chat(created.chat.clone());
        assert_eq!(next.desk(|d| d.page.clone()), original);
        assert!(next.field().is_empty());
        let mut rows = vec![elsewhere()];
        if listed {
            rows.push(created.clone());
        }
        next.rows(rows, &[]);
        let page = if listed { original } else { Page::New };
        assert_eq!(next.desk(|d| d.page.clone()), page);
        let text = if accepted_first {
            "shipping"
        } else {
            "cart\n\nshipping"
        };
        assert_eq!(next.field(), text);
        next.go(Page::Chat("site".into()));
        next.tell("site", Head::default());
        assert!(next.field().is_empty() && !next.sees("file: shipping.md"));
        next.go(page);
        assert_eq!(next.field(), text);
        assert_eq!(next.sees("file: cart.md"), !accepted_first);
        assert!(next.sees("file: shipping.md"));
        assert!(!next.asked().iter().any(|r| matches!(
            r,
            Request::New { .. } | Request::Send { .. } | Request::Pass { .. }
        )));
        next.keys("enter");
        let requests = next.asked();
        assert_eq!(
            requests.iter().any(|r| matches!(r, Request::New { .. })),
            !listed
        );
        assert!(
            requests
                .iter()
                .any(|r| matches!(r, Request::Send { chat, message, .. }
            if (chat == &created.chat) == listed && message.text == text))
        );
    }
}

fn accepted(to: u64) -> Word {
    Word::News(News::Reply { to, error: None })
}

#[gpui::test]
fn a_first_send_that_times_out_offline_follows_the_first_list_after_reconnecting(
    cx: &mut TestAppContext,
) {
    for confirmed in [true, false] {
        let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
        scene.go(Page::New);
        scene.write("tea");
        scene.keys("enter");
        let id = scene.last.get();
        let created = scene.desk(|d| d.open().unwrap().clone());
        assert_eq!(scene.sent(), [("tea".into(), false)]);
        scene.hear(vec![
            Word::Away("offline".into()),
            Word::News(News::Reply {
                to: id,
                error: Some(Refusal::Unconfirmed),
            }),
            Word::News(News::Reply {
                to: id - 1,
                error: Some(Refusal::Unconfirmed),
            }),
        ]);
        assert_eq!(scene.field(), "tea");
        scene.write(" today");
        reconnect(
            &mut scene,
            confirmed.then(|| created.clone()).into_iter().collect(),
        );
        scene.tell(&created.chat, Head::default());
        assert_eq!(
            scene.desk(|d| d.page.clone()),
            if confirmed {
                Page::Chat(created.chat.clone())
            } else {
                Page::New
            }
        );
        assert!(scene.field().contains("today"));
        assert!(scene.sent().is_empty());
        scene.press("send");
        let requests = scene.asked();
        assert_eq!(
            requests.iter().any(|r| matches!(r, Request::New { .. })),
            !confirmed
        );
        assert!(
            requests
                .iter()
                .any(|r| matches!(r, Request::Send { chat, message, .. }
            if (chat == &created.chat) == confirmed && message.text.contains("today")))
        );
    }
}

#[gpui::test]
fn a_late_creation_receipt_preserves_the_original_first_message_target(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    scene.go(Page::New);
    scene.write("tea");
    scene.keys("enter");
    let id = scene.last.get();
    let created = scene.desk(|d| d.open().unwrap().clone());
    assert_eq!(scene.sent(), [("tea".into(), false)]);
    scene.hear(vec![
        Word::News(News::Reply {
            to: id,
            error: Some(Refusal::Unconfirmed),
        }),
        Word::News(News::Reply {
            to: id - 1,
            error: None,
        }),
    ]);
    scene.rows(vec![created.clone()], &[]);
    scene.tell(&created.chat, Head::default());
    assert_eq!(scene.field(), "tea");
    assert!(scene.sent().is_empty());
    scene.press("send");
    let requests = scene.asked();
    assert!(!requests.iter().any(|r| matches!(r, Request::New { .. })));
    assert!(
        requests
            .iter()
            .any(|r| matches!(r, Request::Send { chat, .. } if chat == &created.chat))
    );
}

#[gpui::test]
fn a_confirmed_row_keeps_a_failed_first_message_in_the_original_thread(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
    scene.go(Page::New);
    scene.write("tea");
    let prepared = prepared_chat(&mut scene);
    scene.keys("enter");
    let id = scene.last.get();
    let created = scene.desk(|d| d.open().unwrap().clone());
    assert_eq!(created.chat, prepared);
    assert_eq!(scene.sent(), [("tea".into(), false)]);
    scene.hear(vec![Word::Away("offline".into())]);
    reconnect(&mut scene, vec![created.clone()]);
    scene.tell(&created.chat, Head::default());
    scene.hear(vec![
        Word::News(News::Reply {
            to: id,
            error: Some(Refusal::Unconfirmed),
        }),
        Word::News(News::Reply {
            to: id - 1,
            error: Some(Refusal::Unconfirmed),
        }),
    ]);
    assert_eq!(scene.field(), "tea");
    assert!(scene.sent().is_empty());
    scene.press("send");
    let requests = scene.asked();
    assert!(!requests.iter().any(|r| matches!(r, Request::New { .. })));
    assert!(
        requests
            .iter()
            .any(|r| matches!(r, Request::Send { chat, message, .. }
        if chat == &created.chat && message.text == "tea"))
    );
}

#[gpui::test]
fn the_first_send_resolves_a_missing_creation_reply_in_either_order(cx: &mut TestAppContext) {
    for new_first in [true, false] {
        for sent in [true, false] {
            let mut scene = Scene::new(cx, None, vec![row("a", 1, Status::Idle)]);
            scene.go(Page::New);
            scene.write("tea");
            scene.keys("enter");
            let id = scene.last.get();
            let page = scene.desk(|d| d.page.clone());
            assert!(matches!(page, Page::Chat(_)));
            assert_eq!(scene.sent(), [("tea".into(), false)]);
            let creation = Word::News(News::Reply {
                to: id - 1,
                error: Some(Refusal::Unconfirmed),
            });
            let send = Word::News(News::Reply {
                to: id,
                error: (!sent).then_some(Refusal::Unconfirmed),
            });
            scene.hear(if new_first {
                vec![creation, send]
            } else {
                vec![send, creation]
            });
            assert!(scene.sent().is_empty());
            if sent {
                assert_eq!(scene.desk(|d| d.page.clone()), page);
                assert!(scene.field().is_empty());
                assert!(!scene.sees("field-issue"));
                assert!(scene.model(|m| m.notice().is_none()));
            } else {
                assert_eq!(scene.field(), "tea");
                assert!(scene.sees("field-issue"));
            }
        }
    }
}

#[gpui::test]
fn a_file_chosen_before_a_remote_recipient_change_stays_out_of_the_draft(cx: &mut TestAppContext) {
    let mut scene = draft(cx, None);
    for changed in [
        Row {
            agent: "codex".into(),
            ..entry("shop")
        },
        Row {
            session: Some("other-session".into()),
            ..entry("shop")
        },
    ] {
        scene.press("attach");
        scene.rows(vec![changed], &[]);
        scene.rows(vec![entry("shop")], &[]);
        scene.chose_file("/w/shop/cart.txt");
        assert_eq!(scene.field(), "add tea");
        assert_eq!(scene.desk(|d| d.draft().files), ["/w/shop/tea.md"]);
    }
    // Receiving the first session id is ordinary progress in the same draft.
    let mut scene = Scene::with(cx, Head::default());
    scene.press("attach");
    scene.rows(
        vec![Row {
            session: Some("new-session".into()),
            ..row("a", 1, Status::Working)
        }],
        &[],
    );
    scene.chose_file("/w/shop/cart.txt");
    assert_eq!(scene.desk(|d| d.draft().files), ["/w/shop/cart.txt"]);
}

#[gpui::test]
fn a_file_chosen_before_a_refusal_cannot_join_a_restored_draft(cx: &mut TestAppContext) {
    let mut scene = draft(cx, None);
    scene.keys("enter");
    let id = scene.last.get();
    assert_eq!(scene.sent(), [("add tea".into(), false)]);
    scene.press("attach");
    scene.hear(vec![refused(id, Refusal::NotReceived)]);
    scene.chose_file("/w/shop/cart.txt");
    assert_eq!(scene.field(), "add tea");
    assert_eq!(scene.desk(|d| d.draft().files), ["/w/shop/tea.md"]);
}

#[gpui::test]
fn a_file_chosen_before_restoring_a_first_submission_stays_out_of_the_return(
    cx: &mut TestAppContext,
) {
    let mut scene = Scene::new(cx, None, vec![elsewhere()]);
    let (first, second, _) = two_messages(&mut scene);
    scene.press("attach");
    scene.hear(vec![
        refused(first, Refusal::NotReceived),
        refused(second, Refusal::NotReceived),
    ]);
    scene.chose_file("/w/shop/cart.txt");
    assert_eq!(scene.field(), "cart\n\nshipping");
    assert_eq!(
        scene.desk(|d| d.draft().files),
        ["/w/shop/cart.md", "/w/shop/shipping.md"]
    );
}

#[gpui::test]
fn a_file_chosen_before_replacement_does_not_attach_to_the_new_thread(cx: &mut TestAppContext) {
    let mut scene = Scene::new(cx, None, vec![entry("shop")]);
    scene.go(Page::Chat("shop".into()));
    scene.tell("shop", Head::default());
    scene.press("attach");
    scene.rows(
        vec![Row {
            original: Some(4),
            ..entry("shop")
        }],
        &[],
    );
    scene
        .cx
        .simulate_path_prompt_response(|_| Some(vec!["/w/shop/cart.md".into()]));
    scene.cx.run_until_parked();
    assert!(!scene.sees("file: cart.md"));
    assert!(scene.desk(|d| d.draft().is_empty()));
}

#[gpui::test]
fn an_old_first_submission_without_creation_evidence_requires_a_deliberate_choice_in_new(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("window.json");
    let mut scene = Scene::new(cx, Some(file.clone()), vec![elsewhere()]);
    let (_a, _b, created) = two_messages(&mut scene);
    scene.pass(450);
    drop(scene);
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let group = saved["first_drafts"][&created.chat]
        .as_object_mut()
        .unwrap();
    group.remove("owner");
    group.remove("provisional");
    std::fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();
    let mut next = Scene::new(cx, Some(file), vec![created.clone()]);
    next.tell(&created.chat, Head::default());
    assert!(next.field().is_empty() && !next.sees("park-draft"));
    next.go(Page::New);
    assert!(next.field().is_empty());
    next.press("park-draft");
    assert_eq!(next.field(), "cart\n\nshipping");
    assert!(next.sees("file: cart.md") && next.sees("file: shipping.md"));
    assert!(next.sent().is_empty());
}
