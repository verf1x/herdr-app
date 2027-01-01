//! One agent at the common root, with the same relative file name in two
//! independent worktrees. Nothing from the original indices is copied.
use super::*;
use ::client::place::worktree::group::Plan;
use std::fs;
use std::path::Path;

#[test]
fn one_session_finds_both_repositories_and_each_checkout_has_its_own_diff() {
    let rig = Rig::new("workspace", USUAL);
    let paths = ["api", "site"].map(|name| rig.root.join(name));
    for path in &paths {
        fs::create_dir(path).unwrap();
        changes::git(path, &["init", "-q", "-b", "main"]);
        fs::write(path.join("stock.txt"), "start\n").unwrap();
        changes::git(path, &["add", "stock.txt"]);
        changes::git(path, &["commit", "-qm", "Stock"]);
        fs::write(path.join("stock.txt"), "local\n").unwrap();
    }
    let profile = rig.home();
    let plan = Plan::new(profile.path(), "0123456789abcdef", &paths).unwrap();
    let roots = plan.create().unwrap();
    let mut view = rig.view();
    let folder = plan.root().to_owned();
    assert_eq!(
        view.ask(Request::New {
            chat: CHAT.into(),
            agent: "claude".into(),
            folder: folder.clone(),
            settings: Default::default()
        }),
        None
    );
    view.watch();
    view.send("1", "shop", true);
    view.answered("shop");
    // The last words can precede the row announcing the durable session.
    let before = view.till("saved session", |s| {
        s.rows
            .iter()
            .any(|r| r.chat == CHAT && r.session.is_some() && r.status == Status::Idle)
    });
    assert_eq!(before.row().folder, folder);
    assert_eq!(
        view.ask(Request::Commands {
            model: None,
            agent: "claude".into(),
            folder: folder.clone()
        }),
        None
    );
    let seen = view.till("commands from the common folder", |s| {
        !s.commands.is_empty()
    });
    assert!(
        seen.commands[0]
            .1
            .iter()
            .flatten()
            .any(|c| c.name == "for-chat-0123456789abcdef")
    );
    assert_eq!(
        view.ask(Request::Find {
            folder: folder.clone(),
            words: "stock".into()
        }),
        None
    );
    let found = view.till("both checkouts", |s| !s.found.is_empty());
    assert_eq!(found.found[0].1, ["api/stock.txt", "site/stock.txt"]);
    let mut none = rig.view();
    assert_eq!(none.ask(Request::Changes { folder }), None);
    none.till("no aggregate Git repository", |s| {
        s.changes == Some(Err(Trouble::NoRepository))
    });
    for (i, checkout) in roots.iter().enumerate() {
        let expected = format!("change {i}");
        let mut reader = rig.view();
        fs::write(
            Path::new(checkout).join("stock.txt"),
            format!("{expected}\n"),
        )
        .unwrap();
        assert_eq!(
            reader.ask(Request::Changes {
                folder: checkout.clone()
            }),
            None
        );
        let changes = reader
            .till("one worktree", |s| s.changes.is_some())
            .changes
            .unwrap()
            .unwrap();
        assert_eq!(changes.branch.as_deref(), Some(plan.branch()));
        assert_eq!(changes.work.len(), 1);
        let file = changes.work.into_iter().next().unwrap();
        assert_eq!(file.path, "stock.txt");
        assert_eq!(
            reader.ask(Request::Diffs {
                folder: checkout.clone(),
                scope: Scope::Work,
                files: vec![Wanted {
                    path: file.path,
                    new: false,
                    version: file.version
                }]
            }),
            None
        );
        let diff = reader.till("one diff", |s| !s.diffs.is_empty());
        assert!(
            diff.diffs[0]
                .2
                .lines
                .iter()
                .any(|line| line.text == expected)
        );
        assert_eq!(
            fs::read_to_string(paths[i].join("stock.txt")).unwrap(),
            "local\n"
        );
    }
    let retained = Path::new(plan.root()).join("retained");
    fs::rename(&roots[1], &retained).unwrap();
    std::os::unix::fs::symlink(&paths[1], &roots[1]).unwrap();
    let message = Message {
        id: "2".into(),
        text: "stop".into(),
        ..Default::default()
    };
    assert_eq!(
        view.ask(Request::Send {
            chat: CHAT.into(),
            message,
            now: true
        }),
        Some(Refusal::FolderUnavailable)
    );
    let after = view.now();
    assert_eq!(after.rows.len(), 1);
    assert_eq!(after.row().session, before.row().session);
    assert_eq!(after.texts(), ["Done: shop"]);
}
