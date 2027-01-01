use super::*;

#[test]
fn an_inline_review_is_its_own_turn_and_the_report_survives_replay() {
    for (command, target) in [
        ("/review".to_string(), json!({"type":"uncommittedChanges"})),
        (
            "/review --base main".into(),
            json!({"type":"baseBranch","branch":"main"}),
        ),
        (
            format!("/review --commit {}", "a".repeat(40)),
            json!({"type":"commit","sha":"a".repeat(40)}),
        ),
    ] {
        let mut c = Chat::open();
        let review = c.say("request one", &command);
        assert_eq!(methods(&review), ["review/start"]);
        assert_eq!(
            review[0]["params"],
            json!({"threadId":THREAD,"target":target,"delivery":"inline"})
        );
        let turn = json!({"id":"review-turn","status":"inProgress"});
        c.hear([
            done(&review[0], json!({"turn":turn,"reviewThreadId":THREAD})),
            started("review-turn"),
        ]);
        assert!(
            matches!(&c.talk.item("request one").unwrap().body, Body::User(s) if s.text == command)
        );
        c.bridge = Codex::load(c.bridge.save()).unwrap();
        assert!(c.say("after", "look again").is_empty());
        let report = json!({"type":"exitedReviewMode","id":"report","review":"check the cart"});
        c.hear([
            item(false, report.clone()),
            item(true, report),
            over(json!({"id":"review-turn","status":"completed"})),
        ]);
        assert!(
            matches!(&c.talk.item("report").unwrap().body, Body::Text{text} if text=="check the cart")
        );
        assert_eq!(methods(&c.go(&[], false)), ["turn/start"]);
    }
}

#[test]
fn an_earlier_turn_finishes_first_and_a_refusal_leaves_the_review_queued_once() {
    let mut c = Chat::begun();
    assert!(c.say("r", "/review").is_empty());
    c.hear([whole()]);
    let review = c.go(&[], false);
    assert_eq!(methods(&review), ["review/start"]);
    c.hear([refused(&review[0], "no review support")]);
    assert!(c.talk.idle());
    assert_eq!(c.talk.head().queue.len(), 1);
    assert_eq!(c.talk.head().queue[0].text, "/review");
    assert!(c.go(&[], false).is_empty());
}

#[test]
fn another_input_never_disappears_into_a_review_command() {
    let mut c = Chat::open();
    for (file, before, text) in [
        (Some("/w/shop/src/lib.rs"), None, "/review"),
        (None, Some("handoff"), "/review"),
        (None, None, "/review --base main\nextra"),
    ] {
        let message = Message {
            id: "m".into(),
            text: text.into(),
            files: file.map(String::from).into_iter().collect(),
            now: false,
        };
        let request = c.want(Want {
            message: Some(&message),
            before,
            ..Want::default()
        });
        assert_eq!(methods(&request), ["turn/start"]);
        assert!(
            request[0]["params"]["input"]
                .to_string()
                .contains(text.lines().next().unwrap())
        );
    }
    let review = c.say("review", "/review");
    c.hear([started("r")]);
    assert_eq!(methods(&c.go(&[], true)), ["turn/interrupt"]);
    c.hear([
        done(&review[0], json!({})),
        over(json!({"id":"r","status":"interrupted"})),
    ]);
    assert!(c.talk.idle());
}

#[test]
fn provider_history_reconstructs_a_review_even_without_a_user_item() {
    let events = super::super::read(&json!({"turns":[{
        "id":"tour","status":"completed","items":[
            {"type":"enteredReviewMode","id":"a","review":"branch main"},
            {"type":"exitedReviewMode","id":"b","review":"check the cart"}
        ]
    }]}));
    assert!(
        events
            .iter()
            .any(|(_, v)| matches!(v,Event::Sent(m) if m.text=="/review branch main"))
    );
    assert!(
        events
            .iter()
            .any(|(_, v)| matches!(v,Event::Said{text,..} if text=="check the cart"))
    );
}
