use refresh::{Build, Change, Channel, Offer, Problem, REPOSITORY, Settings, State, Target};
use serde_json::{Value, json};

fn release(name: &str, pre: bool, draft: bool) -> Value {
    json!({
        "tag_name":name, "draft":draft, "prerelease":pre,
        "body": "В".repeat(4_000),
        "assets":[
            {"name":"herdr-desktop-linux-x64.zip","digest": format!("sha256:{}", "a".repeat(64))},
            {"name":"herdr-desktop-macos-arm64.zip","digest": format!("sha256:{}", "b".repeat(64))}
        ]
    })
}

fn choose(channel: Channel, rows: &Value) -> Result<Offer, Problem> {
    channel.choose(
        &serde_json::to_vec(rows).unwrap(),
        Target::new("linux", "x86_64")?,
        None,
    )
}
fn custom(branch: &str) -> Channel {
    Channel::Custom {
        repo: "shop/site".into(),
        branch: branch.into(),
    }
}

#[test]
fn each_channel_sees_its_own_published_builds_and_plain_text_notes() {
    let a = "a".repeat(40);
    let b = "b".repeat(40);
    let rows = json!([
        release("v9.0.0", false, true),
        release(&format!("build-master-{b}"), true, true),
        release("build-master-short", true, false),
        release(&format!("build-site-new-{b}"), true, false),
        release(&format!("build-site-{b}"), true, false),
        release(&format!("build-master-{a}"), true, false),
        release("v1.1.1-alpha.1", true, false),
        release("v1.1.0", false, false)
    ]);
    for (channel, tag) in [
        (Channel::Release, "v1.1.0".to_owned()),
        (Channel::Off, "v1.1.0".to_owned()),
    ] {
        let offer = choose(channel.clone(), &rows).unwrap();
        assert_eq!(offer.build.repo, channel.repo());
        assert_eq!(offer.build.tag, tag);
        assert_eq!(offer.build.digest, "a".repeat(64));
        assert_eq!(offer.notes.chars().count(), 3500);
    }
    assert_eq!(choose(custom("other"), &rows), Err(Problem::Source));
    assert_eq!(
        choose(Channel::Release, &release("v1.0.0", false, false))
            .unwrap()
            .build
            .tag,
        "v1.0.0"
    );
    assert_eq!(
        choose(Channel::Release, &release("v1.0.0-dev", false, false)),
        Err(Problem::NoBuild)
    );
}

#[test]
fn only_safe_addresses_and_tags_reach_a_request() {
    assert_eq!(
        custom("shop").endpoint(None),
        Err(Problem::Source)
    );
    for repo in [
        "",
        "a",
        "/",
        "/site",
        "shop/",
        "shop/../site",
        "shop/site/",
        "shop/site;rm",
        "shop/@site",
        "shop//site",
        "shop/..",
        "shop/ site",
    ] {
        assert_eq!(
            Channel::Custom {
                repo: repo.into(),
                branch: "site".into()
            }
            .endpoint(None),
            Err(Problem::Source)
        );
    }
    for branch in [
        "",
        "..",
        ".shop",
        "shop..site",
        "-site",
        "s\nt",
        "a/b",
        "a?token",
        "123#1",
        "shop.lock",
        "shop.",
        "site&",
        "я",
    ] {
        assert_eq!(custom(branch).validate(), Err(Problem::Source));
    }
    assert_eq!(
        Channel::Release.endpoint(Some("v1.0.3")).unwrap(),
        format!("https://api.github.com/repos/{REPOSITORY}/releases/tags/v1.0.3")
    );
    for tag in ["v2.0.0?token", "0.2.1", "v2.0.0/../x", "v1.0"] {
        assert_eq!(Channel::Release.endpoint(Some(tag)), Err(Problem::Source));
    }
    let old = serde_json::to_vec(&release("v1.0.1", false, false)).unwrap();
    assert_eq!(
        Channel::Release.choose(
            &old,
            Target::new("linux", "x86_64").unwrap(),
            Some("v1.0.3")
        ),
        Err(Problem::NoBuild)
    );
}

#[test]
fn the_platform_and_github_digest_must_match() {
    for os in ["linux", "macos", "windows"] {
        for (cpu, label) in [("aarch64", "arm64"), ("x86_64", "x64")] {
            assert_eq!(
                Target::new(os, cpu).unwrap().file(),
                format!("herdr-desktop-{os}-{label}.zip")
            );
        }
    }
    assert_eq!(Target::new("linux", "sparc"), Err(Problem::Platform));
    assert_eq!(Target::new("other", "aarch64"), Err(Problem::Platform));
    let mut row = release("v1.0.0", false, false);
    let rows = serde_json::to_vec(&row).unwrap();
    assert_eq!(
        Channel::Release
            .choose(&rows, Target::new("macos", "aarch64").unwrap(), None)
            .unwrap()
            .build
            .digest,
        "b".repeat(64)
    );
    assert_eq!(
        Channel::Release.choose(&rows, Target::new("macos", "x86_64").unwrap(), None),
        Err(Problem::Platform)
    );
    for digest in [
        Value::Null,
        json!(""),
        json!("sha256:abc"),
        json!(format!("sha256:{}", "g".repeat(64))),
    ] {
        row["assets"][0]["digest"] = digest;
        assert_eq!(choose(Channel::Release, &row), Err(Problem::Checksum));
    }
}

fn offer(n: u32) -> Offer {
    Offer {
        build: Build {
            repo: REPOSITORY.into(),
            tag: format!("v1.{n}.0"),
            digest: format!("{n:064x}"),
        },
        notes: "Shop fixes".into(),
    }
}

#[test]
fn the_clock_honours_the_interval_and_manual_checks_still_work_when_off() {
    let mut state = State::default();
    assert_eq!(state.settings.hours, 6);
    assert!(state.settings.notify && !state.settings.prefetch && state.due(0));
    for hours in [1, 6, 12, 24] {
        state
            .configure(Settings {
                hours,
                ..Default::default()
            })
            .unwrap();
        state.found(offer(2), 10).unwrap();
        let due = 10 + u64::from(hours) * 3600;
        assert!(!state.due(due - 1) && state.due(due));
    }
    for hours in [0, 2, 7, 23, 25] {
        assert_eq!(
            state.configure(Settings {
                hours,
                ..Default::default()
            }),
            Err(Problem::Interval)
        );
    }
    state
        .configure(Settings {
            channel: Channel::Off,
            ..Default::default()
        })
        .unwrap();
    assert!(!state.due(u64::MAX));
    state.found(offer(3), 20).unwrap();
    assert!(state.available.is_some());
    assert!(state.announce(20).is_none());
    assert!(Channel::Off.endpoint(None).unwrap().ends_with("/latest"));
}

#[test]
fn later_skip_and_opt_out_act_on_one_build_at_a_time() {
    let mut state = State::default();
    state.found(offer(2), 0).unwrap();
    assert_eq!(state.announce(1), Some(offer(2).build));
    assert_eq!(state.announce(2), None);
    state.later(&offer(2).build, 3).unwrap();
    state.found(offer(2), 10).unwrap();
    assert_eq!(state.announce(86_402), None);
    assert_eq!(state.announce(86_403), Some(offer(2).build));
    state.skip(&offer(2).build).unwrap();
    assert!(!state.visible(u64::MAX));
    state.found(offer(3), 90_000).unwrap();
    state
        .configure(Settings {
            notify: false,
            prefetch: true,
            ..Default::default()
        })
        .unwrap();
    assert!(state.visible(90_001) && state.announce(90_001).is_none());
    state.configure(Settings::default()).unwrap();
    assert_eq!(state.announce(90_002), Some(offer(3).build));
}

#[test]
fn a_new_source_resets_every_choice_and_an_old_confirmation_cannot_follow() {
    let mut state = State::default();
    state.found(offer(1), 0).unwrap();
    let first = offer(1).build;
    state.later(&first, 1).unwrap();
    state.skip(&first).unwrap();
    state.queue(&first).unwrap();
    state.cached = Some(first.clone());
    state
        .configure(Settings {
            channel: Channel::Off,
            ..Default::default()
        })
        .unwrap();
    assert!(
        state.checked.is_none()
            && state.available.is_none()
            && state.cached.is_none()
            && state.pending.is_none()
    );
    assert_eq!(state.confirm(&first), Err(Problem::Changed));
    state.found(offer(1), 2).unwrap();
    assert_eq!(state.announce(2), None);
    state.configure(Settings::default()).unwrap();
    state.found(offer(1), 2).unwrap();
    assert_eq!(state.announce(2), Some(first.clone()));
    state.queue(&first).unwrap();
    let mut other = offer(1);
    other.build.digest = "d".repeat(64);
    state.found(other.clone(), 3).unwrap();
    assert_eq!(state.confirm(&first), Err(Problem::Changed));
    assert!(state.pending.is_none());
    state.queue(&other.build).unwrap();
    assert_eq!(state.cancel(&first), Err(Problem::Changed));
    assert_eq!(state.pending, Some(other.build.clone()));
    state.cancel(&other.build).unwrap();
    assert!(state.pending.is_none());
}

#[test]
fn the_installed_release_is_a_floor_but_a_branch_can_return_to_a_release() {
    let mut state = State::default();
    state.record(Change::Installed, offer(10).build, 1);
    for n in [2, 10] {
        state.found(offer(n), 2).unwrap();
        assert!(state.offer().is_none());
    }
    state.found(offer(11), 3).unwrap();
    assert!(state.offer().is_some());
    let mut build = offer(30).build;
    build.tag = format!("build-master-{}", "e".repeat(40));
    state.record(Change::Installed, build, 4);
    state.found(offer(2), 5).unwrap();
    assert_eq!(state.offer(), Some(&offer(2).build));
}

#[test]
fn three_previous_builds_and_thirty_dated_actions_survive_a_round_trip() {
    let mut state = State::default();
    for n in 1..=35 {
        state.record(Change::Installed, offer(n).build, 10 + u64::from(n));
    }
    state.record(Change::Restored, offer(34).build, 48);
    state.record(Change::Reverted, offer(36).build, 49);
    let saved: State = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    assert_eq!(saved.installed, Some(offer(34).build));
    assert_eq!(saved.history.len(), 30);
    assert_eq!(saved.history[0].at, 49);
    assert_eq!(saved.history[1].change, Change::Restored);
    assert_eq!(saved.history.last().unwrap().at, 18);
    assert_eq!(
        saved.backups,
        [offer(35).build, offer(33).build, offer(32).build]
    );
}

#[test]
fn only_the_forks_stable_releases_can_be_requested() {
    assert_eq!(REPOSITORY, "verf1x/herdr-app");
    for channel in [Channel::Preview, Channel::Main, custom("site")] {
        assert_eq!(channel.endpoint(None), Err(Problem::Source));
    }
    for channel in [Channel::Release, Channel::Off] {
        assert_eq!(channel.endpoint(Some("v1.0.0-rc.1")), Err(Problem::Source));
        assert_eq!(choose(channel, &release("v1.0.0", true, false)), Err(Problem::NoBuild));
    }
}
