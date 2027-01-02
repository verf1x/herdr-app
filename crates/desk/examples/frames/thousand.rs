//! Sidebar work with every project expanded. The tree contains the
//! entire sample, even though GPUI only paints the visible range.
use super::*;

pub(super) fn run(b: &mut Bench) {
    const COUNT: usize = 1_000;
    const PROJECTS: usize = 20;
    let folder = |n: usize| format!("/w/shop-{}", n % PROJECTS);
    let at = feed::now();
    let chats = |n: usize| {
        let mut r = row(n, at - n as u64);
        r.project = folder(n);
        r.folder.clone_from(&r.project);
        r.session = Some(format!("s{n}"));
        r.opened = r.updated;
        r
    };
    b.frame(|s, cx| {
        s.model.update(cx, |m, cx| {
            let list = &mut m.desk.kept.list;
            list.shape = desk::ready()
                .into_iter()
                .find(|r| r.id == "tree")
                .unwrap()
                .of(Default::default());
            list.shape.few = 0;
            list.shape.one = false;
            list.shape.mine = false;
            for i in 0..PROJECTS {
                list.unfold(&folder(i), true, false);
            }
            cx.notify();
        })
    });
    let replace = || News::Rows {
        revision: [0; 2],
        rows: (0..COUNT).map(chats).collect(),
        gone: vec![],
    };
    b.hear(vec![replace()]);
    b.go(1);
    b.hear(vec![news(1)]);
    b.frame(|s, cx| {
        let list = s.model.read(cx).desk.list();
        assert_eq!(list.projects.len(), PROJECTS);
        assert_eq!(list.order().len(), COUNT);
    });
    let all = (0..60).map(|_| b.hear(vec![replace()])).collect();
    b.tell("refresh 1,000 threads in 20 projects", all, 16.);
    let all = (0..240)
        .map(|n| b.hear(vec![Bench::say(1, &stream(n))]))
        .collect();
    b.tell("1,000 threads, an answer streams", all, 8.);
    let head = |n: u64| News::Update {
        chat: "c1".into(),
        update: Box::new(Update {
            head: Some(Head {
                status: Status::Working,
                context: Some((n + 20_000, 100_000)),
                ..Default::default()
            }),
            ..Default::default()
        }),
    };
    let all = (0..240).map(|n| b.hear(vec![head(n)])).collect();
    b.tell("1,000 threads, context changes", all, 8.);
    let all = (0..300)
        .map(|n| {
            let mut updated = chats(1);
            updated.line = format!("review {n}");
            b.hear(vec![News::Rows {
                revision: [0; 2],
                rows: vec![updated],
                gone: vec![],
            }])
        })
        .collect();
    b.tell("1,000 threads, hidden progress changes", all, 8.);
    let all = (0..300)
        .map(|n| {
            let mut updated = chats(1);
            updated.title = Title::Words(format!("Review {n}"));
            b.hear(vec![News::Rows {
                revision: [0; 2],
                rows: vec![updated],
                gone: vec![],
            }])
        })
        .collect();
    b.tell("1,000 threads, visible title changes", all, 8.);
    b.see("1,000 threads", "begin");
    let all = (0..600)
        .map(|n| {
            if n == 300 {
                b.see("1,000 threads", "bottom");
            }
            b.timed(|_, window, cx| {
                let delta = if n < 300 { -83. } else { 83. };
                let event = ScrollEvent {
                    position: point(px(100.), px(330.)),
                    delta: ScrollDelta::Pixels(point(px(0.), px(delta))),
                    ..Default::default()
                };
                window.dispatch_event(event.to_platform_input(), cx);
            })
        })
        .collect();
    b.tell("1,000 threads, scrolling down and back", all, 8.);
    b.see("1,000 threads", "end");
}
