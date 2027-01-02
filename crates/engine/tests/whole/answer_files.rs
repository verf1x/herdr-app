use super::*;
use talk::answer_files::{Target, WithFiles};

with_each! {
    the_checked_answer_is_bound_to_one_form_and_one_live_recipient(rig, view, USUAL) {
        let path=rig.root.join("shop notes.txt");
        std::fs::write(&path,"private content").unwrap();
        let name=::client::place::wire(&path);
        view.send("u1","question",true);
        let seen=view.till("question",|s| s.head.status==Status::Blocked && s.row().status==Status::Blocked);
        let expected=Target::new(seen.row(),&seen.head.asks[0]).expect("custom answer");
        let reply=WithFiles{
            expected, answers:BTreeMap::from([("0".into(),vec![])]),
            files:BTreeMap::from([("0".into(),vec![name.clone()])]),
        };
        let request=|reply|Request::AnswerFiles {chat:CHAT.into(),reply:Box::new(reply)};
        let mut changed=reply.clone();
        let AskWhat::Questions {questions}=&mut changed.expected.ask.what else {panic!()};
        questions[0].text="Changed".into();
        assert_eq!(view.ask(request(changed)),Some(Refusal::NotWaiting));
        let mut changed=reply.clone();
        changed.expected.turn+=1;
        assert_eq!(view.ask(request(changed)),Some(Refusal::NotWaiting));
        let mut changed=reply.clone();
        changed.expected.to.session=Some("other".into());
        assert_eq!(view.ask(request(changed)),Some(Refusal::NotWaiting));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(view.ask(request(reply.clone())),Some(Refusal::FolderUnavailable));
        assert_eq!(view.now().head.asks,seen.head.asks);
        std::fs::write(path,"still private").unwrap();
        assert_eq!(view.ask(request(reply.clone())),None);
        let answer=view.answered("question");
        assert!(answer.texts().iter().any(|text|text.contains("shop notes.txt")));
        assert!(!answer.texts().iter().any(|text|text.contains("still private")));
        assert_eq!(view.ask(request(reply)),Some(Refusal::Answered));
    }
}
