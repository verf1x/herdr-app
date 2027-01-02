//! The same presses must work with a cold or late catalogue and a pending question.
use super::*;

fn field(cx: &mut TestAppContext, id: &str, head: Head) -> Scene {
    let mut current = row("a", 1, head.status);
    current.agent = id.into();
    current.session = Some("old".into());
    current.settings.model = Some("big".into());
    current.settings.effort = Some("high".into());
    let mut scene = Scene::new(cx, None, vec![current]);
    let mut provider = agent(id);
    provider.can.compact = true;
    provider.can.mark = if id == "codex" { '$' } else { '/' };
    scene.hear(vec![Word::News(News::Agent(provider))]);
    scene.go(Page::Chat("a".into()));
    scene.tell("a", head);
    scene.frame(240);
    scene.asked();
    scene
}

fn requests(s: &mut Scene) -> Vec<Request> {
    s.asked()
        .into_iter()
        .filter(|r| !matches!(r, Request::Commands { .. }))
        .collect()
}

fn attach(s: &mut Scene) {
    s.press("attach");
    s.cx.simulate_path_prompt_response(|_| Some(vec!["/shop/plan.md".into()]));
    s.cx.run_until_parked();
    assert!(s.sees("file: plan.md"));
}

#[gpui::test]
fn clicking_a_hint_or_pressing_tab_can_only_complete_a_partial_clear(cx: &mut TestAppContext) {
    let mut s = field(cx, "codex", Head::default());
    attach(&mut s);
    s.write("/cl");
    s.press("hint-0");
    assert_eq!(s.field(), "/clear ");
    assert!(requests(&mut s).is_empty());
    assert!(s.sees("file: plan.md"));
    s.keys("enter");
    let to = s.last.get();
    assert!(
        matches!(requests(&mut s).as_slice(),[Request::Clear {chat,turn:7,session:Some(session),ticket}] if chat=="a" && session=="old" && !ticket.is_empty())
    );
    assert_eq!(s.field(), "");
    s.hear(vec![Word::News(News::Reply {
        to,
        error: Some(Refusal::PendingWork),
    })]);
    assert!(s.sees("field-issue"));
    assert_eq!(s.field(), "/clear");
    assert!(s.sees("file: plan.md"));
    s.keys("cmd-a backspace");
    s.write("/new");
    s.keys("tab");
    assert_eq!(s.field(), "/new ");
    assert!(requests(&mut s).is_empty());
    s.keys("enter");
    assert!(matches!(
        requests(&mut s).as_slice(),
        [Request::Clear { .. }]
    ));
}

#[gpui::test]
fn a_command_neither_answers_the_question_nor_appends_files_to_the_summary(
    cx: &mut TestAppContext,
) {
    let mut s = field(
        cx,
        "claude",
        Head {
            asks: vec![cards::question("q", &["Which?"])],
            status: Status::Blocked,
            earlier: true,
            ..Default::default()
        },
    );
    s.write("/rename shop");
    s.keys("enter");
    assert!(
        matches!(requests(&mut s).as_slice(),[Request::Rename{chat,name}] if chat=="a" && name=="shop")
    );
    assert_eq!(s.field(), "");
    assert!(s.model(|m| m.here().unwrap().head.asks.len() == 1));
    s.write("/clear");
    s.keys("enter");
    assert!(s.sees("field-issue"));
    assert_eq!(s.field().trim(), "/clear");
    assert!(requests(&mut s).is_empty());
    s.keys("cmd-a backspace");
    attach(&mut s);
    s.write("/compact keep dates");
    s.keys("cmd-enter");
    assert!(
        matches!(requests(&mut s).as_slice(),[Request::Send{now:false,message,..}] if message.text=="/compact keep dates" && message.files.is_empty())
    );
    assert!(s.sees("file: plan.md"));
    assert_eq!(s.field(), "");
}

#[gpui::test]
fn the_model_menu_and_typed_settings_share_the_same_limits(cx: &mut TestAppContext) {
    let mut s = field(cx, "codex", Head::default());
    s.write("/mod");
    s.press("hint-0");
    assert!(s.model(|m| m.menu.as_ref().is_some_and(|menu| menu.of == "model")));
    assert_eq!(s.field(), "");
    s.keys("escape");
    s.write("/effort low");
    s.keys("enter");
    assert!(
        matches!(requests(&mut s).as_slice(),[Request::Set{settings,..}] if settings.effort.as_deref()==Some("low"))
    );
    s.write("/model small");
    s.keys("enter");
    assert!(
        matches!(requests(&mut s).as_slice(),[Request::Set{settings,..}] if settings.model.as_deref()==Some("small") && settings.effort.is_none())
    );
    for text in [
        "/effort high",
        "/model missing",
        "/compact details",
        "/clear extra",
    ] {
        s.write(text);
        s.keys("enter");
        assert_eq!(s.field(), text);
        assert!(s.sees("field-issue"));
        assert!(requests(&mut s).is_empty());
        s.keys("cmd-a backspace");
    }
}

#[gpui::test]
fn the_skill_named_compact_can_only_send_a_dollar_prompt(cx: &mut TestAppContext) {
    let mut s = field(
        cx,
        "codex",
        Head {
            earlier: true,
            ..Default::default()
        },
    );
    s.write("/compact");
    assert!(s.sees("hint-0"));
    assert!(!s.sees("hint-1"));
    let mut all = vec![Command {
        name: "compact".into(),
        ..Default::default()
    }];
    all.extend((0..80).map(|i| Command {
        name: format!("tool-{i}"),
        ..Default::default()
    }));
    s.hear(vec![Word::News(News::Commands {
        agent: "codex".into(),
        folder: "/w/shop".into(),
        commands: Some(all),
    })]);
    s.press("hint-1");
    assert_eq!(s.field(), "$compact ");
    assert!(requests(&mut s).is_empty());
    s.keys("enter");
    assert_eq!(s.sent(), [("$compact".to_owned(), false)]);
    s.write("/tool-");
    assert!(!s.sees("hint-79"));
    s.keys("up");
    s.frame(100);
    s.press("hint-79");
    assert_eq!(s.field(), "$tool-79 ");
    s.keys("cmd-a backspace");
    s.write("/comp");
    s.press("hint-0");
    assert_eq!(s.sent(), [("/compact".to_owned(), false)]);
    assert_eq!(s.field(), "");
}

#[gpui::test]
fn side_questions_wait_for_the_copy_and_leave_its_source_draft_alone(cx: &mut TestAppContext) {
    let mut s = field(cx, "claude", Head::default());
    attach(&mut s);
    s.write("/btw");
    s.keys("enter");
    assert_eq!(s.field(), "/btw ");
    assert!(requests(&mut s).is_empty());
    s.write("What changed?");
    s.keys("enter");
    let to = s.last.get();
    let calls = requests(&mut s);
    let Some(Request::Copy { of, chat, .. }) = calls.first() else {
        panic!("{calls:?}")
    };
    assert_eq!(of, "a");
    assert!(!calls.iter().any(|r| matches!(r, Request::Send { .. })));
    assert_eq!(s.desk(|d| d.page.clone()), Page::Chat(chat.clone()));
    s.hear(vec![Word::News(News::Reply { to, error: None })]);
    let after = s.asked();
    assert!(after.iter().any(|r|matches!(r,Request::Send{chat:id,message,..} if id==chat && message.text=="What changed?" && message.files.is_empty())));
    s.go(Page::Chat("a".into()));
    assert_eq!(s.field(), "");
    assert!(s.sees("file: plan.md"));
}

#[gpui::test]
fn local_shortcuts_reach_the_same_pickers_and_the_changes_tab_before_the_catalogue_arrives(
    cx: &mut TestAppContext,
) {
    let mut s = field(
        cx,
        "claude",
        Head {
            context: Some((15000, 100000)),
            ..Default::default()
        },
    );
    for (name, menu) in [
        ("/context", "context"),
        ("/permi", "access"),
        ("/effor", "model"),
    ] {
        s.write(name);
        s.press("hint-0");
        assert!(
            s.model(|m| m.menu.as_ref().is_some_and(|v| v.of == menu)),
            "{name}"
        );
        assert_eq!(s.field(), "");
        s.keys("escape");
    }
    for (name, dialog) in [
        ("/usage", "limits"),
        ("/rename", "rename"),
        ("/resume", "find"),
    ] {
        s.write(name);
        s.press("hint-0");
        assert!(
            s.model(|m| m.over.as_ref().is_some_and(|v| v.of == dialog)),
            "{name}"
        );
        s.keys("escape");
        s.frame(230);
    }
    s.write("/diff");
    s.press("hint-0");
    assert_eq!(s.desk(|d| d.kept.panel.tab), Some(desk::Tab::Changes));
    assert!(s.sent().is_empty());
}

#[gpui::test]
fn access_aliases_forks_and_goal_do_not_share_dispatch(cx: &mut TestAppContext) {
    let mut s = field(cx, "codex", Head::default());
    for (cmd, access) in [("/plan", Access::Plan), ("/default", Access::Ask)] {
        s.write(cmd);
        s.keys("enter");
        assert!(
            matches!(requests(&mut s).as_slice(),[Request::Set{settings,..}] if settings.access==Some(access))
        );
    }
    s.write("/goal");
    s.press("hint-0");
    assert_eq!(s.field(), "/goal ");
    s.write("finish shop");
    s.keys("enter");
    assert_eq!(s.sent(), [("/goal finish shop".into(), false)]);
    s.write("/fork");
    s.press("hint-0");
    assert!(
        s.asked()
            .iter()
            .any(|r| matches!(r,Request::Copy{of,before:None,..} if of=="a"))
    );
    assert!(s.desk(|d| d.open().unwrap().copy));
}

#[gpui::test]
fn an_unavailable_action_does_not_send_text_to_the_outgoing_agent(cx: &mut TestAppContext) {
    let mut s = field(cx, "claude", Head::default());
    s.write("/context");
    s.keys("enter");
    assert!(s.sees("field-issue"));
    assert_eq!(s.field().trim(), "/context");
    s.keys("cmd-a backspace");
    s.press("agent");
    s.press("line-1");
    assert!(s.desk(|d| d.next_agent().is_some()));
    s.asked();
    for cmd in ["/context", "/clear", "/compact"] {
        s.write(cmd);
        s.keys("cmd-enter");
        assert!(s.sees("field-issue"), "{cmd}");
        assert_eq!(s.field().trim(), cmd);
        assert!(requests(&mut s).is_empty());
        s.keys("cmd-a backspace");
    }
}

#[gpui::test]
fn a_new_thread_can_pick_a_setting_without_an_agent_command_list_or_project(
    cx: &mut TestAppContext,
) {
    let mut s = Scene::new(cx, None, vec![]);
    s.go(Page::New);
    s.asked();
    s.write("/model");
    s.press("hint-0");
    assert!(s.model(|m| m.menu.as_ref().is_some_and(|menu| menu.of == "model")));
    s.keys("escape");
    s.write("/rename shop");
    s.keys("enter");
    assert!(s.sees("field-issue"));
    assert_eq!(s.field(), "/rename shop");
    assert!(s.sent().is_empty());
}

#[gpui::test]
fn a_failed_copy_does_not_send_anything_in_the_source_chat(cx: &mut TestAppContext) {
    let mut s = field(cx, "claude", Head::default());
    s.write("/side explain");
    s.press("send");
    let to = s.last.get();
    assert!(s.asked().iter().any(|r| matches!(r, Request::Copy { .. })));
    s.hear(vec![Word::News(News::Reply {
        to,
        error: Some(Refusal::NoReturn),
    })]);
    s.frame(240);
    assert_eq!(s.desk(|d| d.page.clone()), Page::Chat("a".into()));
    assert_eq!(s.field(), "/side explain");
    assert!(s.sent().is_empty());
}

#[gpui::test]
fn late_commands_keep_the_highlight_on_the_same_action(cx: &mut TestAppContext) {
    let mut s = field(
        cx,
        "codex",
        Head {
            context: Some((3000, 100000)),
            earlier: true,
            ..Default::default()
        },
    );
    s.write("/co");
    s.keys("down");
    s.hear(vec![Word::News(News::Commands {
        agent: "codex".into(),
        folder: "/w/shop".into(),
        commands: Some(vec![Command {
            name: "co".into(),
            ..Default::default()
        }]),
    })]);
    s.keys("enter");
    assert!(s.model(|m| m.menu.as_ref().is_some_and(|v| v.of == "context")));
    assert!(requests(&mut s).is_empty());
}

#[gpui::test]
fn a_refused_command_returns_to_an_empty_field_in_its_original_chat(cx: &mut TestAppContext) {
    let mut s = field(
        cx,
        "claude",
        Head {
            earlier: true,
            ..Default::default()
        },
    );
    attach(&mut s);
    for cmd in ["/rename shop", "/clear", "/compact dates"] {
        s.write(cmd);
        s.press("send");
        let to = s.last.get();
        assert_eq!(s.field(), "");
        s.go(Page::New);
        s.write("site");
        s.hear(vec![Word::News(News::Reply {
            to,
            error: Some(Refusal::NotReceived),
        })]);
        assert_eq!(s.field(), "site");
        s.keys("cmd-a backspace");
        s.go(Page::Chat("a".into()));
        assert_eq!(s.field(), cmd);
        assert!(s.sees("file: plan.md"));
        s.keys("cmd-a backspace");
    }
}

#[gpui::test]
fn returning_before_a_refusal_keeps_the_command_separate_from_comments(cx: &mut TestAppContext) {
    let mut s = Scene::beside(cx, Head::default());
    s.comment("new-2", "check this");
    s.keys("cmd-l");
    s.write("/rename shop");
    s.frame(220);
    s.press("send");
    let to = s.last.get();
    assert!(
        s.asked()
            .iter()
            .any(|r| matches!(r, Request::Rename { name, .. } if name == "shop"))
    );
    s.go(Page::New);
    s.go(Page::Chat("a".into()));
    assert_eq!(s.field(), "");
    s.hear(vec![Word::News(News::Reply {
        to,
        error: Some(Refusal::NotReceived),
    })]);
    assert_eq!(s.field(), "/rename shop");
    assert!(s.sees("notes-chip"));
    assert!(s.sees("field-issue"));
    assert!(s.sent().is_empty());
}

#[gpui::test]
fn a_refused_command_never_enters_an_edit_or_its_underlying_draft(cx: &mut TestAppContext) {
    let mut s = back::scene(cx);
    s.write("/rename shop");
    s.press("send");
    let to = s.last.get();
    s.rewrite("said-u2", "rewrite-u2");
    s.go(Page::New);
    s.hear(vec![Word::News(News::Reply {
        to,
        error: Some(Refusal::NotReceived),
    })]);
    s.go(Page::Chat("a".into()));
    assert_eq!(s.field(), "two");
    s.press("end-edit");
    assert_eq!(s.field(), "");
}

#[gpui::test]
fn a_deleted_chat_cannot_leave_its_pending_command_or_answer_to_another(cx: &mut TestAppContext) {
    for words in ["/rename shop", "red"] {
        let head = Head {
            asks: vec![cards::question("q", &["Which?"])],
            status: Status::Blocked,
            ..Default::default()
        };
        let mut s = field(cx, "claude", head.clone());
        s.write(words);
        s.press("send");
        let to = s.last.get();
        assert_eq!(s.field(), "");
        s.go(Page::New);
        s.rows(vec![], &["a"]);
        s.rows(vec![row("a", 5, Status::Blocked)], &[]);
        s.go(Page::Chat("a".into()));
        s.tell("a", head);
        s.hear(vec![Word::News(News::Reply {
            to,
            error: Some(Refusal::NotReceived),
        })]);
        assert_eq!(s.field(), "");
        assert!(!s.sees("park-draft") && !s.sees("field-issue"));
    }
}

#[gpui::test]
fn a_newer_send_keeps_the_old_command_out_even_after_leaving(cx: &mut TestAppContext) {
    let mut s = field(cx, "claude", Head::default());
    s.write("/rename shop");
    s.press("send");
    let to = s.last.get();
    s.go(Page::New);
    s.go(Page::Chat("a".into()));
    s.write("A later message");
    s.press("send");
    assert_eq!(s.sent(), [("A later message".into(), false)]);
    s.go(Page::New);
    s.hear(vec![
        Word::News(News::Reply {
            to: s.last.get(),
            error: None,
        }),
        Word::News(News::Reply {
            to,
            error: Some(Refusal::NotReceived),
        }),
    ]);
    s.go(Page::Chat("a".into()));
    assert_eq!(s.field(), "");
}

#[gpui::test]
fn a_refused_action_cannot_turn_a_later_draft_into_a_command(cx: &mut TestAppContext) {
    let mut s = field(
        cx,
        "claude",
        Head {
            earlier: true,
            ..Default::default()
        },
    );
    attach(&mut s);
    for cmd in ["/clear", "/rename shop", "/compact dates"] {
        s.write(cmd);
        s.press("send");
        let to = s.last.get();
        assert_eq!(s.field(), "");
        s.write("What changed?");
        s.hear(vec![Word::News(News::Reply {
            to,
            error: Some(Refusal::InUse),
        })]);
        assert_eq!(s.field(), "What changed?");
        assert!(s.sees("file: plan.md"));
        assert!(
            s.sees("field-issue"),
            "the refusal of {cmd} must still be visible"
        );
        s.keys("cmd-a backspace");
    }
}

#[gpui::test]
fn the_unselected_project_uses_global_skills_and_updates_on_next_open(cx: &mut TestAppContext) {
    let mut s = Scene::new(cx, None, vec![]);
    s.go(Page::New);
    s.asked();
    s.write("/gl");
    assert!(
        matches!(s.asked().as_slice(),[Request::Commands{agent,folder,..}] if agent=="claude" && folder.is_empty())
    );
    assert!(s.sees("hint-status"));
    s.hear(commands("", Some(&["global-review"])));
    s.press("hint-0");
    assert_eq!(s.field(), "/global-review ");
    s.write("/gl");
    assert!(s.sees("hint-0"));
    assert!(matches!(s.asked().as_slice(),[Request::Commands{folder,..}] if folder.is_empty()));
    s.hear(commands("", Some(&["global-review", "glossary"])));
    s.press("hint-1");
    assert_eq!(s.field(), "/global-review /glossary ");
    s.write("/zz");
    assert!(!s.sees("hints"));
    s.write(" /gl");
    assert!(s.sees("hints"));
    let outside = s.cx.debug_bounds("field: lit").unwrap().center();
    s.cx.simulate_click(outside, Modifiers::default());
    s.cx.run_until_parked();
    assert!(!s.sees("hints"));
    assert!(s.field().ends_with("/gl"));
}

#[gpui::test]
fn files_stop_at_forty_and_ignore_addresses_and_repeat_results(cx: &mut TestAppContext) {
    let mut s = field(cx, "claude", Head::default());
    s.write("one@shop.example https://shop.example/shop /tmp/name note(@co");
    let mut files: Vec<_> = (0..60).map(|id| format!("shop/cost-{id}.rs")).collect();
    files.insert(1, files[0].clone());
    s.hear(vec![Word::News(News::Found {
        folder: "/w/shop".into(),
        words: "co".into(),
        files,
    })]);
    s.keys("up");
    s.frame(100);
    assert!(!s.sees("hint-40"));
    s.press("hint-39");
    assert!(s.field().ends_with("note(@shop/cost-39.rs "));
    assert!(s.sent().is_empty());
}

#[gpui::test]
fn a_moved_caret_cannot_apply_a_stale_erase_action(cx: &mut TestAppContext) {
    let mut s = field(cx, "claude", Head::default());
    s.write("/clear");
    s.keys("left");
    if s.sees("hint-0") {
        s.press("hint-0");
    }
    assert_eq!(s.field(), "/clear");
    assert!(requests(&mut s).is_empty());
}

fn side(scene: &mut Scene) -> (String, u64) {
    scene.write("/side Which file?");
    scene.keys("enter");
    let chat = scene.desk(|d| d.page.chat().unwrap().to_owned());
    assert!(
        requests(scene)
            .iter()
            .any(|r| matches!(r, Request::Copy { chat: id, of, .. } if id == &chat && of == "a"))
    );
    assert!(!scene.sees("return-side-answer"));
    (chat, scene.last.get())
}

#[gpui::test]
fn a_proven_side_copy_must_still_be_current_when_the_success_arrives(cx: &mut TestAppContext) {
    for changed in [false, true] {
        let mut scene = field(cx, "claude", Head::default());
        let (chat, to) = side(&mut scene);
        let first = Row {
            opening: 22,
            original: Some(11),
            status: Status::Idle,
            ..scene.desk(|d| d.open().unwrap().clone())
        };
        scene.hear(vec![
            Word::News(News::Created {
                to,
                opening: talk::wire::Opening {
                    generation: 4,
                    opening: 22,
                    creating: None,
                },
                original: 11,
            }),
            Word::News(News::Rows {
                revision: [4, 1],
                rows: vec![first.clone()],
                gone: vec![],
            }),
        ]);
        if changed {
            let other = Row {
                opening: 23,
                original: Some(12),
                ..first
            };
            scene.hear(vec![Word::News(News::Rows {
                revision: [4, 2],
                rows: vec![other],
                gone: vec![],
            })]);
        }
        scene.hear(vec![Word::News(News::Reply { to, error: None })]);
        let calls = scene.asked();
        assert_eq!(
            calls
                .iter()
                .any(|r| matches!(r, Request::Rename {chat:id,..} if id==&chat)),
            !changed
        );
        assert_eq!(
            calls
                .iter()
                .any(|r| matches!(r, Request::Send {chat:id,..} if id==&chat)),
            !changed
        );
        if changed {
            scene.go(Page::Chat("a".into()));
            assert_eq!(scene.field(), "/side Which file?");
        }
    }
}

#[gpui::test]
fn an_unproved_side_copy_cannot_rename_or_send_to_another_clients_chat(cx: &mut TestAppContext) {
    let mut scene = field(cx, "claude", Head::default());
    let (chat, to) = side(&mut scene);
    let other = Row {
        opening: 22,
        original: Some(11),
        ..row(&chat, 2, Status::Idle)
    };
    scene.hear(vec![
        Word::Away("offline".into()),
        Word::Here,
        Word::News(News::Rows {
            rows: vec![row("a", 1, Status::Idle), other],
            gone: vec![],
            revision: [4, 1],
        }),
    ]);
    scene.hear(vec![Word::News(News::Reply { to, error: None })]);
    assert!(
        !scene
            .asked()
            .iter()
            .any(|r| matches!(r, Request::Rename { .. } | Request::Send { .. }))
    );
    scene.go(Page::Chat(chat.clone()));
    scene.tell(&chat, Head::default());
    assert!(scene.field().is_empty() && !scene.sees("park-draft"));
    scene.go(Page::Chat("a".into()));
    assert_eq!(scene.field(), "/side Which file?");
}

fn send_side(scene: &mut Scene, chat: &str, to: u64) -> Item {
    scene.hear(vec![Word::News(News::Reply { to, error: None })]);
    let question = requests(scene)
        .into_iter()
        .find_map(|r| match r {
            Request::Send {
                chat: id, message, ..
            } if id == chat => Some(message),
            _ => None,
        })
        .unwrap();
    assert_eq!(question.text, "Which file?");
    Item {
        id: question.id,
        at: 5,
        end: None,
        over: false,
        body: Body::User(Said {
            text: question.text,
            files: vec![],
            mid: false,
            reached: Reached::Taken,
            turn: Some("side".into()),
            transition: None,
        }),
    }
}

fn side_chat(scene: &mut Scene, chat: &str, items: Vec<Item>) {
    scene.hear(vec![Word::News(News::Chat {
        chat: chat.into(),
        start: 0,
        items,
        head: Box::default(),
    })]);
    scene.frame(240);
}

#[gpui::test]
fn a_side_answer_returns_as_a_quote_only_after_its_own_question(cx: &mut TestAppContext) {
    let mut scene = field(cx, "claude", Head::default());
    attach(&mut scene);
    let (chat, to) = side(&mut scene);
    // Keep working in the original before the copy exists in the engine.
    scene.go(Page::Chat("a".into()));
    assert!(!requests(&mut scene).iter().any(|r| r.closing().is_some()));
    scene.write("private draft");
    let question = send_side(&mut scene, &chat, to);
    scene.rows(
        vec![Row {
            ended: Ended::Done,
            ..row(&chat, 3, Status::Idle)
        }],
        &[],
    );
    scene.go(Page::Chat(chat.clone()));
    let prefix = back::text("prefix", "An answer in the copied transcript.");
    side_chat(&mut scene, &chat, vec![prefix.clone()]);
    assert!(!scene.sees("return-side-answer"));
    let mut progress = back::text("answer", "Still writing");
    progress.over = false;
    side_chat(
        &mut scene,
        &chat,
        vec![prefix.clone(), question.clone(), progress],
    );
    assert!(!scene.sees("return-side-answer"));
    let thought = Item {
        body: Body::Thought {
            text: "private reasoning".into(),
        },
        over: false,
        ..back::text("thought", "")
    };
    side_chat(
        &mut scene,
        &chat,
        vec![
            prefix,
            question,
            thought,
            back::text("answer", "src/cart.rs"),
        ],
    );
    scene.write("own draft");
    scene.press("return-side-answer");
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
    assert_eq!(scene.field(), "private draft\n\n> src/cart.rs\n\n");
    assert!(scene.sees("file: plan.md"));
    assert!(scene.sent().is_empty());
    scene.go(Page::Chat(chat));
    assert_eq!(scene.field(), "own draft");
    assert!(!scene.sees("return-side-answer"));
}

#[gpui::test]
fn the_side_reply_cannot_reach_a_replaced_or_closed_session(cx: &mut TestAppContext) {
    let mut scene = field(cx, "claude", Head::default());
    let (chat, to) = side(&mut scene);
    let question = send_side(&mut scene, &chat, to);
    scene.rows(
        vec![Row {
            ended: Ended::Done,
            ..row(&chat, 3, Status::Idle)
        }],
        &[],
    );
    side_chat(
        &mut scene,
        &chat,
        vec![question, back::text("reply", "src/cart.rs")],
    );
    assert!(scene.sees("return-side-answer"));
    scene.rows(
        vec![Row {
            session: Some("other".into()),
            ..row("a", 1, Status::Idle)
        }],
        &[],
    );
    assert!(!scene.sees("return-side-answer"));
    scene.rows(vec![], &["a"]);
    scene.rows(
        vec![Row {
            session: Some("old".into()),
            ..row("a", 1, Status::Idle)
        }],
        &[],
    );
    assert!(!scene.sees("return-side-answer"));
    assert!(scene.sent().is_empty());
}

#[gpui::test]
fn closing_the_side_copy_before_confirmation_never_sends_the_question(cx: &mut TestAppContext) {
    let mut scene = field(cx, "claude", Head::default());
    let (chat, to) = side(&mut scene);
    scene.rows(vec![], &[&chat]);
    scene.hear(vec![Word::News(News::Reply { to, error: None })]);
    assert!(scene.sent().is_empty());
    assert_eq!(scene.desk(|d| d.page.clone()), Page::Chat("a".into()));
}
