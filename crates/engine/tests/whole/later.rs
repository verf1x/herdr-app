mod after;

use super::*;
use std::time::{SystemTime, UNIX_EPOCH};
use talk::dispatch::{Destination, Paused, When};

fn wall() -> Time {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as Time
}

fn schedule(seen: &Seen, when: When, files: Vec<String>) -> Request {
    Request::Schedule {
        chat: CHAT.into(),
        message: Message {
            id: "later".into(),
            text: "compare site".into(),
            files,
            now: false,
        },
        to: Box::new(Destination::from(seen.row())),
        when,
    }
}

fn early() -> Request {
    Request::SendEarly {
        chat: CHAT.into(),
        message: "later".into(),
    }
}

fn join(seen: &Seen) -> Request {
    Request::JoinQueue {
        chat: CHAT.into(),
        ticket: "joined".into(),
        to: Box::new(Destination::from(seen.row())),
        turn: seen.row().turn,
        expected: seen.head.queue.clone(),
    }
}

fn paused(seen: &Seen, why: Paused) -> bool {
    seen.head
        .later
        .as_ref()
        .is_some_and(|p| p.paused == Some(why))
}

fn ready(view: &mut View) -> Seen {
    view.send("first", "shop", false);
    view.answered("shop");
    view.till("saved session", |s| {
        s.row().status == Status::Idle && s.row().session.is_some()
    })
}

#[test]
fn a_recovered_timer_holds_the_draft_when_the_encoded_pictures_together_exceed_32_mib() {
    let mut rig = Rig::new("picture-limit", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    let start = ready(&mut view);
    // Each padded PNG fits the original-picture path. Their combined raw
    // size is just over 24 MiB, their combined base64 size over 32 MiB.
    let files: Vec<_> = (0..8)
        .map(|n| {
            let path = rig.root.join(format!("work/picture-{n}.png"));
            image::RgbImage::new(1, 1).save(&path).unwrap();
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_len((3 << 20) + 1)
                .unwrap();
            ::client::place::wire(&path)
        })
        .collect();
    assert_eq!(
        view.ask(schedule(&start, When::At(wall() + 60_000), files.clone())),
        None
    );
    rig.crash();
    rig.again();
    view = rig.view();
    view.watch();
    view.till("saved pictures", |s| s.head.later.is_some());
    assert_eq!(view.ask(early()), None);
    let held = view.till("held draft", |s| {
        paused(s, Paused::Unavailable) || s.said("later").is_some()
    });
    assert!(held.said("later").is_none() && held.head.queue.is_empty());
    let draft = &held.head.later.as_ref().unwrap().message;
    assert_eq!(draft.text, "compare site");
    assert_eq!(draft.files, files);
    assert_eq!(
        view.ask(Request::EditQueue {
            chat: CHAT.into(),
            message: "later".into(),
            agent: "claude".into(),
            ticket: "shrink-selection".into(),
        }),
        None
    );
    view.till("editable", |s| {
        s.head.later.is_none() && s.said("later").is_none()
    });
}

#[test]
fn a_recovered_timer_inlines_only_the_selected_pictures_after_acp_setup() {
    use ::client::agent_profile::Profile;
    use base64::prelude::{BASE64_STANDARD, Engine as _};
    use std::fs;

    let mut rig = Rig::new("scheduled-pictures", USUAL);
    let row = agents::Agent::find("cursor").unwrap().acp().unwrap();
    rig.install_acp(
        row.dirs.iter().find_map(|s| s.strip_prefix("~/")).unwrap(),
        row.bin,
    );
    Profile::from_fields("", "", "", "shop/review")
        .unwrap()
        .save(rig.home().path(), row.id, &Profile::default())
        .unwrap();
    let mut view = rig.view();
    assert_eq!(view.ask(Request::Agents), None);
    view.begin(&rig, row.id);
    let selected = rig.root.join("work/photos");
    let saved = rig.root.join("saved");
    let other = rig.root.join("other");
    for (folder, pixel) in [(&selected, [250, 0, 0]), (&other, [0, 0, 250])] {
        fs::create_dir(folder).unwrap();
        let photo = image::RgbImage::from_pixel(8, 8, image::Rgb(pixel));
        photo.save(folder.join("small.png")).unwrap();
        let large = folder.join("large.png");
        photo.save(&large).unwrap();
        // A valid small PNG with padding exercises the large-image path cheaply.
        fs::File::options()
            .write(true)
            .open(large)
            .unwrap()
            .set_len(3_600_000)
            .unwrap();
    }
    let files = ["large.png", "small.png"].map(|name| selected.join(name).display().to_string());
    let mut request = schedule(&view.now(), When::At(wall() + 60_000), files.to_vec());
    if let Request::Schedule { message, .. } = &mut request {
        message.text = "show tea".into();
    }
    let block = rig.root.join("agent/block-setup");
    fs::write(&block, "session/new").unwrap();
    assert_eq!(view.ask(request), None);
    assert_eq!(view.ask(early()), None);
    rig.pid("blocked-pid");
    rig.crash();
    // Both names point at a different image during host recovery. Moving
    // the parent leaves the original files' handles and timestamps intact.
    fs::rename(&selected, &saved).unwrap();
    fs::rename(&other, &selected).unwrap();
    rig.again();
    view = rig.view();
    view.watch();
    view.till("recovered timer", |s| {
        s.head.queued_schedule.as_deref() == Some("later")
    });
    assert_eq!(view.ask(Request::Agents), None);
    fs::rename(&selected, &other).unwrap();
    fs::rename(saved, &selected).unwrap();
    fs::remove_file(block).unwrap();
    let sent = view.till("one prompt with both files", |s| {
        s.head.status == Status::Idle
            && s.said("later").is_some_and(|m| m.reached == Reached::Taken)
    });
    assert_eq!(sent.said("later").unwrap().files, files);
    let input: Vec<serde_json::Value> =
        serde_json::from_slice(&fs::read(rig.root.join("agent/attachments.json")).unwrap())
            .unwrap();
    let pictures: Vec<_> = input
        .iter()
        .filter(|part| part["type"] == "image")
        .collect();
    assert_eq!(pictures.len(), 2);
    assert_eq!(pictures[0]["mimeType"], "image/jpeg");
    assert_eq!(pictures[1]["mimeType"], "image/png");
    for picture in pictures {
        let data = BASE64_STANDARD
            .decode(picture["data"].as_str().unwrap())
            .unwrap();
        let rgb = image::load_from_memory(&data).unwrap().to_rgb8();
        let pixel = rgb.get_pixel(0, 0);
        assert!(pixel[0] > 230 && pixel[2] < 20, "unexpected {pixel:?}");
    }
}

with_each! {
    joining_a_queue_checks_every_draft_before_steering_one_message(rig, view, USUAL) {
        view.send("first", "count 240 every 5", true);
        view.till("the stream", |s| !s.texts().is_empty());
        view.send("a", "first note", false);
        view.send("b", "second note", false);
        let before = view.till("two drafts", |s| s.head.queue.len()==2);
        assert_eq!(view.ask(Request::Reorder { chat: CHAT.into(), message: "b".into(), place: 0 }), None);
        let moved = view.till("the new order", |s| s.head.queue[0].id=="b");
        assert_eq!(view.ask(join(&before)), Some(Refusal::PendingWork));
        let mut edited = join(&moved);
        if let Request::JoinQueue { expected, .. } = &mut edited {
            expected[0].text = "a change".into();
        }
        assert_eq!(view.ask(edited), Some(Refusal::PendingWork));
        assert_eq!(view.ask(join(&moved)), None);
        let accepted = view.till("a single receipt", |s| s.said("joined").is_some_and(|m| m.reached == Reached::Taken));
        let said = accepted.said("joined").unwrap();
        assert_eq!(said.text, "second note\n\nfirst note");
        assert!(said.mid && accepted.head.queue.is_empty());
        assert!(accepted.said("a").is_none() && accepted.said("b").is_none());
        assert!(view.ask(join(&moved)).is_some());
        view.answered("count 240 every 5");
    }

    undo_is_exclusive_across_windows_and_a_crash(rig, view, USUAL) {
        let start = ready(&mut view);
        let mut other = rig.view();
        other.watch();
        assert_eq!(view.ask(schedule(&start,When::Undo(wall()-60_000),vec![])),Some(Refusal::Over));
        let before = wall();
        let request = schedule(&start, When::Undo(wall()), vec![]);
        assert_eq!(view.ask(request.clone()), None);
        let saved = other.till("held draft", |s| s.head.later.is_some());
        let draft = saved.head.later.as_ref().unwrap();
        assert!(draft.undo && draft.at >= before + When::GRACE);
        assert_eq!(view.ask(request.clone()), None);
        assert_eq!(view.now().head.later.as_ref().unwrap().at, draft.at);
        let edit = |ticket:&str| Request::EditQueue {
            chat: CHAT.into(), message: "later".into(), agent: start.row().agent.clone(), ticket: ticket.into(),
        };
        assert_eq!(other.ask(edit("right")), None);
        assert_eq!(view.ask(edit("left")), Some(Refusal::Sent));
        assert_eq!(view.ask(early()), Some(Refusal::Sent));
        rig.crash();
        rig.again();
        view = rig.view();
        view.watch();
        assert_eq!(view.ask(edit("right")), None);
        assert_eq!(view.ask(request), None);
        let seen = view.now();
        assert!(seen.head.later.is_none() && seen.said("later").is_none());
    }

    a_future_draft_keeps_its_file_and_is_delivered_once_after_restart(rig, view, USUAL) {
        let start = ready(&mut view);
        let path = rig.root.join("work").join("sale 文.txt");
        std::fs::write(&path, "shop").unwrap();
        let files = vec![path.to_string_lossy().into_owned()];
        assert_eq!(view.ask(schedule(&start, When::At(wall()-1), files.clone())), Some(Refusal::Over));
        let at = wall() + 2300;
        let request = schedule(&start, When::At(at), files.clone());
        assert_eq!(view.ask(request.clone()), None);
        rig.crash();
        rig.again();
        view = rig.view();
        view.watch();
        let held = view.till("scheduled after restart", |s| s.head.later.is_some());
        assert_eq!(held.head.later.unwrap().message.files, files);
        let seen = view.till("one new turn", |s| s.head.status == Status::Idle && s.said("later").is_some_and(|m| m.reached == Reached::Taken));
        assert!(wall() >= at);
        assert!(seen.head.later.is_none() && seen.head.queue.is_empty());
        assert_eq!(seen.said("later").unwrap().files, files);
        assert_eq!(view.ask(request), None);
        assert!(view.now().head.later.is_none());
        assert_eq!(view.ask(early()), Some(Refusal::Sent));
    }

    a_missed_deadline_and_a_missing_file_stay_visible_for_confirmation(rig, view, USUAL) {
        let start = ready(&mut view);
        let assets=rig.root.join("work/assets");
        let removed=rig.root.join("offline");
        std::fs::create_dir(&assets).unwrap();
        let path = assets.join("list.txt");
        std::fs::write(&path, "cart").unwrap();
        let files = vec![path.to_string_lossy().into_owned()];
        assert_eq!(view.ask(schedule(&start, When::At(wall()+60_000), files.clone())), None);
        rig.crash();
        std::fs::rename(&assets,&removed).unwrap();
        // Advance the deadline on disk instead of depending on how quickly the machine boots.
        let db=rusqlite::Connection::open(rig.home().journal()).unwrap();
        let saved:String=db.query_row("SELECT data FROM chats WHERE id=?1",[CHAT],|row|row.get(0)).unwrap();
        let mut kept:serde_json::Value=serde_json::from_str(&saved).unwrap();
        kept["appointment"]["draft"]["at"]=json!(1);
        db.execute("UPDATE chats SET data=?1 WHERE id=?2", [kept.to_string(), CHAT.into()]).unwrap();
        drop(db);
        rig.again();
        view=rig.view();
        view.watch();
        let missed=view.till("missed", |s| paused(s, Paused::Missed));
        assert!(missed.said("later").is_none());
        assert_eq!(view.ask(early()), None);
        let absent=view.till("missing attachment", |s| paused(s, Paused::Unavailable));
        assert!(absent.said("later").is_none());
        // A temporary disconnect may recover. This must be the same file.
        std::fs::rename(&removed,&assets).unwrap();
        view.set(Settings {model:Some("different".into()), ..start.row().settings.clone()});
        assert_eq!(view.ask(early()), Some(Refusal::Over));
        view.set(start.row().settings.clone());
        assert_eq!(view.ask(early()), None);
        let sent=view.till("confirmed", |s| s.said("later").is_some_and(|m| m.reached == Reached::Taken));
        assert_eq!(sent.said("later").unwrap().files, files);
    }

    the_deadline_never_answers_a_question_or_restarts_a_stopped_chat(rig, view, USUAL) {
        let start = ready(&mut view);
        assert_eq!(view.ask(schedule(&start, When::At(wall()+1500), vec![])), None);
        view.send("q", "ask", false);
        view.till("one question", |s| !s.head.asks.is_empty());
        assert_eq!(view.ask(early()), Some(Refusal::PendingWork));
        let held = view.till("held while waiting", |s| paused(s, Paused::Interrupted));
        assert!(held.said("later").is_none() && held.head.asks.len()==1);
        view.answer(Answer::Allow);
        let answer = view.answered("ask");
        assert!(paused(&answer, Paused::Interrupted));
        view.send("working", "count 300 every 5", false);
        view.till("another turn", |s| s.head.status == Status::Working);
        assert_eq!(view.ask(early()), None);
        let waiting = view.till("behind the turn", |s| s.head.queue.iter().any(|m| m.id=="later"));
        assert!(waiting.head.later.is_none());
        view.stop();
        let stopped = view.till("the queue waits", |s| s.head.queue_paused);
        assert!(stopped.said("later").is_none());
    }
}

with_each! {
    the_first_delayed_message_keeps_the_engine_not_the_agent_awake(rig,view,"300,600000,500") {
        let start = view.till("a fresh chat", |s| s.rows.iter().any(|r| r.chat==CHAT));
        let before = wall();
        assert_eq!(view.ask(schedule(&start,When::Undo(wall()),vec![])),None);
        drop(view);
        // No connection keeps the engine alive. Starting the provider before
        // the undo period ends would make this first message irrevocable.
        let _ = rig.agent();
        assert!(wall() >= before+When::GRACE);
        let mut view=rig.view();
        view.watch();
        let sent=view.answered("compare site");
        assert!(sent.head.later.is_none());
        assert_eq!(sent.said("later").unwrap().reached,Reached::Taken);
    }

    a_prepared_new_chat_accepts_its_first_draft_before_the_window_knows_the_session(rig,view,USUAL) {
        let agent=view.now().row().agent.clone();
        let folder=rig.root.join("work").to_string_lossy().into_owned();
        assert_eq!(view.ask(Request::Ahead{chat:"next".into(),agent:agent.clone(),folder:folder.clone(),settings:Settings::default()}),None);
        let pid=rig.agent();
        assert_eq!(view.ask(Request::New{chat:"next".into(),agent:agent.clone(),folder:folder.clone(),settings:Settings::default()}),None);
        view.turn_to("next");
        view.till("ready", |s| s.rows.iter().any(|r|r.chat=="next" && r.idle_host && (agent!="codex" || r.session.is_some())));
        let to=Destination{agent, folder, settings:Settings::default(), session:None};
        let message=Message{id:"first".into(),text:"hello".into(),..Default::default()};
        assert_eq!(view.ask(Request::Schedule{chat:"next".into(),to:Box::new(to),message,when:When::Undo(wall())}),None);
        assert_eq!(view.ask(Request::SendEarly{chat:"next".into(),message:"first".into()}),None);
        view.answered("hello");
        assert_eq!(pid,rig.agent());
    }

    closing_a_chat_with_a_future_draft_requires_confirmation_on_reopen(rig,view,USUAL) {
        let start=ready(&mut view);
        assert_eq!(view.ask(schedule(&start,When::At(wall()+60_000),vec![])),None);
        assert_eq!(view.ask(Request::Close{chat:CHAT.into()}),None);
        assert_eq!(view.ask(Request::Reopen{chat:CHAT.into()}),None);
        view.watch();
        assert!(paused(&view.now(),Paused::Interrupted));
        assert_eq!(view.ask(early()),None);
        view.answered("compare site");
    }
}

with_each! {
    the_same_name_and_contents_do_not_authorize_another_file_after_restart(rig,view,USUAL) {
        let start=ready(&mut view);
        let path=rig.root.join("work/cart.txt");
        std::fs::write(&path,"shop").unwrap();
        let names=vec![path.to_string_lossy().to_string()];
        let request=schedule(&start,When::At(wall()+60_000),names.clone());
        assert_eq!(view.ask(request.clone()),None);
        rig.crash();
        std::fs::rename(&path,rig.root.join("original")).unwrap();
        std::fs::write(&path,"shop").unwrap();
        rig.again();
        view=rig.view();
        view.watch();
        view.till("saved identity", |s|s.head.later.as_ref().is_some_and(|p|p.paused.is_none()));
        // A replay of the original request must not bless the replacement.
        assert_eq!(view.ask(request),None);
        assert_eq!(view.ask(early()),None);
        let changed=view.till("different file",|s|paused(s,Paused::Changed));
        assert!(changed.said("later").is_none() && changed.head.queue.is_empty());
        assert_eq!(changed.head.later.unwrap().message.files,names);
        assert_eq!(view.ask(Request::EditQueue{chat:CHAT.into(),agent:start.row().agent.clone(),message:"later".into(),ticket:"recheck".into()}),None);
        let returned=view.till("taken back",|s|s.head.later.is_none());
        assert!(returned.said("later").is_none());
    }

    a_file_changed_during_a_turn_stays_in_the_tray_until_review(rig,view,USUAL) {
        let start=ready(&mut view);
        let path=rig.root.join("work/cart.txt");
        std::fs::write(&path,"shop").unwrap();
        let names=vec![path.to_string_lossy().to_string()];
        view.send("working","count 210 every 5",true);
        view.till("live turn",|s|s.head.status==Status::Working);
        assert_eq!(view.ask(schedule(&start,When::At(wall()+60_000),names)),None);
        assert_eq!(view.ask(early()),None);
        let held=view.till("wait behind the turn",|s|s.head.later.as_ref().is_some_and(|p|p.at<=wall() && p.paused.is_none()));
        assert!(held.head.queue.is_empty() && held.head.status==Status::Working);
        std::fs::write(&path,"new details").unwrap();
        let changed=view.till("check again after the turn",|s|paused(s,Paused::Changed));
        assert!(changed.head.queue.is_empty() && changed.said("later").is_none());
        view.send("manual","site",false);
        assert!(view.answered("site").said("later").is_none());
    }

    a_link_is_not_a_file_selection_at_either_boundary(rig,view,USUAL) {
        use std::os::unix::fs::symlink;
        let start=ready(&mut view);
        let path=rig.root.join("work/cart.txt");
        let target=rig.root.join("another.txt");
        std::fs::write(&path,"shop").unwrap();
        std::fs::write(&target,"other").unwrap();
        let files=vec![path.to_string_lossy().to_string()];
        assert_eq!(view.ask(schedule(&start,When::At(wall()+60_000),files.clone())),None);
        std::fs::remove_file(&path).unwrap();
        symlink(&target,&path).unwrap();
        assert_eq!(view.ask(early()),None);
        let changed=view.till("link at delivery",|s|paused(s,Paused::Unavailable));
        assert!(changed.said("later").is_none());
        assert_eq!(view.ask(Request::EditQueue {chat:CHAT.into(),agent:start.row().agent.clone(),message:"later".into(),ticket:"reject".into()}),None);
        let mut request=schedule(&start,When::At(wall()+60_000),files);
        if let Request::Schedule{message,..}=&mut request {message.id="again".into();}
        assert_eq!(view.ask(request),None);
        let changed=view.till("link at scheduling",|s|paused(s,Paused::Changed));
        assert!(changed.said("again").is_none());
        assert_eq!(changed.head.later.as_ref().unwrap().message.id,"again");
    }
}

#[test]
fn an_old_file_draft_without_metadata_returns_for_manual_review() {
    let mut rig = Rig::new("legacy-later", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "codex");
    let start = ready(&mut view);
    let path = rig.root.join("work/order.txt");
    std::fs::write(&path, "shop").unwrap();
    let files = vec![path.to_string_lossy().to_string()];
    assert_eq!(
        view.ask(schedule(&start, When::At(wall() + 60_000), files)),
        None
    );
    rig.reopen_without(&["appointment"], "stamps");
    view = rig.view();
    view.watch();
    let changed = view.till("return an unverifiable draft", |s| {
        paused(s, Paused::Changed)
    });
    assert!(changed.said("later").is_none());
    assert_eq!(view.ask(early()), Some(Refusal::Over));
}

fn take_timer(view: &mut View, target: &Seen, at: Time, id: &str) -> Option<Refusal> {
    let mut request = schedule(target, When::At(at), vec![]);
    if let Request::Schedule { message, .. } = &mut request {
        message.id = id.into();
    }
    if let Some(why) = view.ask(request) {
        return Some(why);
    }
    assert_eq!(
        view.ask(Request::EditQueue {
            chat: CHAT.into(),
            message: id.into(),
            agent: target.row().agent.clone(),
            ticket: format!("edit-{id}"),
        }),
        None
    );
    None
}

#[test]
fn editing_a_timer_from_an_old_journal_prevents_replay_until_its_deadline() {
    let mut rig = Rig::new("old-timer", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "codex");
    let target = ready(&mut view);
    let tomorrow = wall() + 86_400_000;
    let first = schedule(&target, When::At(tomorrow), vec![]);
    assert_eq!(view.ask(first.clone()), None);
    rig.reopen_without(&[], "accepted_timers");
    view = rig.view();
    view.watch();
    view.till("original timer", |s| s.head.later.is_some());
    assert_eq!(
        view.ask(Request::EditQueue {
            chat: CHAT.into(),
            message: "later".into(),
            agent: target.row().agent.clone(),
            ticket: "edit-first".into(),
        }),
        None
    );
    for n in 0..35 {
        assert_eq!(
            take_timer(&mut view, &target, tomorrow, &format!("note-{n}")),
            None
        );
    }
    rig.crash();
    rig.again();
    view = rig.view();
    view.watch();
    assert_eq!(view.ask(first), None);
    assert_eq!(view.ask(early()), Some(Refusal::Sent));
    assert!(view.now().head.later.is_none());
}

#[test]
fn a_cancelled_timer_stays_cancelled_after_many_other_edits_and_a_restart() {
    let mut rig = Rig::new("cancelled-timer", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "codex");
    let target = ready(&mut view);
    let before = target.work.settings;
    let cap = WorkSettings {
        turn_limit: Some(TurnLimit::Fixed(0)),
        ..before
    };
    assert_eq!(view.ask(Request::WorkSettings { before, after: cap }), None);
    let tomorrow = wall() + 86_400_000;
    let first = schedule(&target, When::At(tomorrow), vec![]);
    assert_eq!(view.ask(first.clone()), None);
    assert_eq!(view.ask(early()), None);
    view.till("saved in order", |s| {
        s.head.waiting_slot == Some(0) && s.head.queue.len() == 1
    });
    let mut other = rig.view();
    other.watch();
    assert_eq!(
        other.ask(Request::Unqueue {
            chat: CHAT.into(),
            message: "later".into()
        }),
        None
    );
    for n in 0..35 {
        assert_eq!(
            take_timer(&mut other, &target, tomorrow, &format!("note-{n}")),
            None
        );
    }
    rig.crash();
    rig.again();
    view = rig.view();
    view.watch();
    // The first window lost the acknowledgement of its original Schedule.
    assert_eq!(view.ask(first), None);
    let seen = view.now();
    assert!(seen.head.later.is_none() && seen.head.queue.is_empty());
    assert_eq!(view.ask(early()), Some(Refusal::Sent));
}

#[test]
fn a_full_timer_history_keeps_live_receipts_until_their_original_deadline() {
    let rig = Rig::new("timer-bound", USUAL);
    let mut view = rig.view();
    view.begin(&rig, "claude");
    let target = ready(&mut view);
    let tomorrow = wall() + 86_400_000;
    for n in 0..127 {
        assert_eq!(
            take_timer(&mut view, &target, tomorrow, &format!("note-{n}")),
            None
        );
    }
    let soon = wall() + 1_500;
    assert_eq!(take_timer(&mut view, &target, soon, "last"), None);
    assert_eq!(
        take_timer(&mut view, &target, tomorrow, "overflow"),
        Some(Refusal::PendingWork)
    );
    let mut first = schedule(&target, When::At(tomorrow), vec![]);
    if let Request::Schedule { message, .. } = &mut first {
        message.id = "note-0".into();
    }
    assert_eq!(view.ask(first), None);
    assert!(view.now().head.later.is_none());
    until("original deadline", || wall() >= soon);
    assert_eq!(take_timer(&mut view, &target, tomorrow, "overflow"), None);
}

with_each! {
    a_protected_queue_can_be_reordered_or_cancelled_but_not_merged_or_replaced(rig, view, USUAL) {
        let target = ready(&mut view);
        let before = target.work.settings;
        let cap = WorkSettings { turn_limit: Some(TurnLimit::Fixed(0)), ..before };
        assert_eq!(view.ask(Request::WorkSettings { before, after: cap }), None);
        let first = schedule(&target, When::At(wall() + 60_000), vec![]);
        assert_eq!(view.ask(first.clone()), None);
        assert_eq!(view.ask(early()), None);
        let protected = |s: &Seen| s.head.queued_schedule.as_deref() == Some("later")
            && s.head.waiting_slot == Some(0) && s.head.later.is_none();
        view.till("saved queue receipt", protected);
        let mut next = first.clone();
        if let Request::Schedule { message, .. } = &mut next {
            message.id = "next".into();
            message.text = "reviewed".into();
        }
        let mut second = rig.view();
        second.watch();
        assert_eq!(second.ask(next.clone()), Some(Refusal::PendingWork));
        view.send("plain", "manual", false);
        let queue = view.till("still first in line", |s| protected(s) && s.head.queue.len() == 2);
        assert_eq!(queue.head.queue[0].id, "later");
        assert_eq!(second.ask(join(&queue)), Some(Refusal::PendingWork));
        assert_eq!(second.ask(Request::Deliver {
            chat: CHAT.into(), message: "plain".into(), turn: queue.row().turn, target: None,
        }), None);
        let reordered = view.till("the other prompt goes first", |s| {
            protected(s) && s.head.queue.first().is_some_and(|q| q.id == "plain")
        });
        assert_eq!(reordered.head.queue[1].id, "later");
        assert_eq!(view.ask(join(&reordered)), Some(Refusal::PendingWork));
        assert_eq!(second.ask(Request::Unqueue { chat: CHAT.into(), message: "later".into() }), None);
        let remaining = view.till("only the ordinary prompt", |s| {
            s.head.queue.len() == 1 && s.head.queued_schedule.is_none()
        });
        assert_eq!(remaining.head.queue[0].id, "plain");
        rig.crash();
        rig.again();
        view = rig.view();
        view.watch();
        assert_eq!(view.ask(first), None);
        assert!(view.now().head.later.is_none() && view.now().head.queued_schedule.is_none());
        assert_eq!(view.ask(next), None);
        assert_eq!(view.ask(Request::SendEarly { chat: CHAT.into(), message: "next".into() }), None);
        let both = view.till("new receipt", |s| s.head.queued_schedule.as_deref() == Some("next"));
        assert_eq!(both.head.queue[0].id, "plain");
        assert_eq!(both.head.queue[1].id, "next");
        assert_eq!(view.ask(Request::WorkSettings { before: cap, after: before }), None);
        let sent = view.answered("reviewed");
        assert_eq!(sent.texts(), ["Done: shop", "Done: manual", "Done: reviewed"]);
        assert!(sent.head.later.is_none() && sent.head.queued_schedule.is_none());
    }

    a_timed_text_waiting_for_a_slot_keeps_its_original_profile(rig, view, USUAL) {
        use ::client::agent_profile::Profile;
        let target = ready(&mut view);
        let before = target.work.settings;
        let cap = WorkSettings { turn_limit: Some(TurnLimit::Fixed(0)), ..before };
        assert_eq!(view.ask(Request::WorkSettings { before, after: cap }), None);
        let request = schedule(&target, When::At(wall() + 60_000), vec![]);
        assert_eq!(view.ask(request.clone()), None);
        assert_eq!(view.ask(early()), None);
        view.till("saved in order", |s| s.head.waiting_slot == Some(0) && s.head.queue.len() == 1);
        let mut other = rig.view();
        let profile = Profile::from_fields("", "", "", "shop/review").unwrap();
        profile.save(rig.home().path(), &target.row().agent, &Profile::default()).unwrap();
        // A window can disappear between saving the profile and asking for a reload.
        assert_eq!(other.ask(Request::WorkSettings { before: cap, after: before }), None);
        let seen = view.till("changed profile before dispatch", |s| {
            paused(s, Paused::Changed) || s.said("later").is_some()
        });
        assert!(seen.head.queue.is_empty() && seen.said("later").is_none());
        assert_eq!(seen.head.later.as_ref().unwrap().message.text, "compare site");
        assert_eq!(view.ask(request), None);
        assert_eq!(other.ask(Request::Agents), None);
        Profile::default().save(rig.home().path(), &target.row().agent, &profile).unwrap();
        // Restoring just the saved file cannot authorize the other active profile either.
        assert_eq!(view.ask(early()), Some(Refusal::Over));
    }

    an_idle_host_cannot_receive_a_queued_text_after_its_folder_disappears(rig, view, USUAL) {
        let target = ready(&mut view);
        let host = rig.agent();
        let before = target.work.settings;
        let cap = WorkSettings { turn_limit: Some(TurnLimit::Fixed(0)), ..before };
        assert_eq!(view.ask(Request::WorkSettings { before, after: cap }), None);
        assert_eq!(view.ask(schedule(&target, When::Undo(wall()), vec![])), None);
        assert_eq!(view.ask(early()), None);
        view.till("saved in order", |s| s.head.waiting_slot == Some(0) && s.head.queue.len() == 1);
        let work = rig.root.join("work");
        let moved = rig.root.join("moved");
        std::fs::rename(&work, &moved).unwrap();
        assert_eq!(view.ask(Request::WorkSettings { before: cap, after: before }), None);
        let seen = view.till("missing folder before dispatch", |s| {
            paused(s, Paused::Unavailable) || s.said("later").is_some()
        });
        assert!(seen.head.queue.is_empty() && seen.said("later").is_none());
        assert_eq!(seen.head.later.as_ref().unwrap().message.text, "compare site");
        assert_eq!(host, rig.agent());
        std::fs::rename(moved, work).unwrap();
        assert_eq!(view.ask(early()), None);
        assert_eq!(view.answered("compare site").texts(), ["Done: shop", "Done: compare site"]);
    }

    taking_a_grace_period_message_out_of_the_slot_queue_releases_its_guard(rig, view, USUAL) {
        let target = ready(&mut view);
        let before = target.work.settings;
        let cap = WorkSettings { turn_limit: Some(TurnLimit::Fixed(0)), ..before };
        assert_eq!(view.ask(Request::WorkSettings { before, after: cap }), None);
        let first = schedule(&target, When::Undo(wall()), vec![]);
        assert_eq!(view.ask(first.clone()), None);
        assert_eq!(view.ask(early()), None);
        view.till("waiting without a slot", |s| s.head.waiting_slot == Some(0) && s.head.queue.len() == 1);
        assert_eq!(view.ask(Request::EditQueue {
            chat: CHAT.into(),
            message: "later".into(),
            agent: target.row().agent.clone(),
            ticket: "return".into(),
        }), None);
        assert_eq!(view.ask(first), None);
        assert!(view.now().head.later.is_none());
        let mut second = schedule(&target, When::Undo(wall()), vec![]);
        if let Request::Schedule {message, ..} = &mut second {
            message.id = "second".into();
            message.text = "reviewed".into();
        }
        assert_eq!(view.ask(second), None);
        assert_eq!(view.ask(Request::SendEarly { chat: CHAT.into(), message: "second".into() }), None);
        assert_eq!(view.ask(Request::WorkSettings { before: cap, after: before }), None);
        let sent = view.answered("reviewed");
        assert!(sent.said("later").is_none());
        assert_eq!(sent.said("second").unwrap().reached, Reached::Taken);
    }
}
