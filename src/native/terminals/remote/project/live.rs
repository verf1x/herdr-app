//! scripts/test-native-remote supplies three namespaced test Cores and a
//! replacement. All commands go through the normal hc connect/exec channel.
use super::*;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn rig() -> PathBuf {
    let path = PathBuf::from(std::env::var_os("HERDR_TEST_REMOTE").unwrap());
    assert_eq!(
        path.parent(),
        Some(std::fs::canonicalize("/tmp").unwrap().as_path())
    );
    assert!(
        path.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("hn-remote.")
    );
    let session = std::env::var("HC_SESSION").unwrap();
    assert!(session.starts_with("test-"));
    assert_eq!(
        std::fs::read_to_string(path.join("session")).unwrap(),
        session
    );
    assert_eq!(
        PathBuf::from(std::env::var_os("HOME").unwrap()),
        path.join("main")
    );
    path
}

fn replace(with: &str) {
    let root = rig();
    let before = connected("shop");
    let session = format!("{}-{with}", std::env::var("HC_SESSION").unwrap());
    let remove = crate::core_bin::command()
        .args(["machine", "rm", "shop"])
        .output()
        .unwrap();
    assert!(remove.status.success());
    let add = crate::core_bin::command()
        .args(["machine", "add", "--name", "shop", "--via"])
        .arg(root.join(format!("via-{with}")))
        .args(["--session", &session])
        .output()
        .unwrap();
    assert!(add.status.success());
    // machine.add can return while the tunnel is still dialing. Ensure
    // the reader only sees "connected", even when the id is unchanged.
    assert_eq!(connected("shop") == before, with == "shop");
}

fn connected(name: &str) -> String {
    let core = Core::connect().unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(id) = connections(&core).remove(name) {
            return id;
        }
        assert!(Instant::now() < deadline, "test peer did not connect");
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn interrupted(
    on: &str,
    program: &str,
    args: &[String],
    cwd: Option<String>,
) -> Result<(i32, Vec<u8>, Vec<u8>), String> {
    let reply = crate::mods::run_remote(on, program, args, cwd)?;
    if args.iter().any(|a| a == "now site") {
        assert!(reply.0 == 0 && !reply.1.is_empty());
        return Err("transport lost".into());
    }
    if args.iter().any(|a| a == "now shop") {
        assert!(reply.0 == 0 && !reply.1.is_empty());
        // The old answer has arrived, but the live machine is already back
        // on a new transport with the very same id, folder and session.
        replace("shop");
    }
    Ok(reply)
}

#[test]
#[ignore = "scripts/test-native-remote supplies only disposable local Core sessions"]
fn same_path_on_two_real_cores_and_a_reconnect_before_delivery() {
    let root = rig();
    let target = |name: &str| Target {
        machine: name.to_owned(),
        folder: root.join("visible").to_str().unwrap().to_owned(),
        terminal: format!("{name}/t1"),
    };
    for name in ["site", "shop"] {
        connected(name);
        let read = reader_with(interrupted);
        let target = target(name);
        let list = read(&target, None, &Query::Files).unwrap();
        let stamp = Some(list.connection.as_str());
        let Content::Entries(files) = list.content else {
            panic!()
        };
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "stock file");
        let file = Query::Read(files[0].clone());
        let Content::Text(text) = read(&target, stamp, &file).unwrap().content else {
            panic!()
        };
        assert_eq!(text, format!("now {name}\n"));
        let Content::Entries(hits) = read(&target, stamp, &Query::Search("now".into()))
            .unwrap()
            .content
        else {
            panic!()
        };
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].detail, format!("now {name}"));
        let Content::Entries(changes) = read(&target, stamp, &Query::Changes).unwrap().content
        else {
            panic!()
        };
        assert_eq!(changes.len(), 1);
        let diff = Query::Read(changes[0].clone());
        let Content::Text(text) = read(&target, stamp, &diff).unwrap().content else {
            panic!()
        };
        assert!(text.contains(&format!("-was {name}\n+now {name}\n")));

        if name == "site" {
            let failed = read(&target, stamp, &Query::Search("now site".into()));
            assert!(matches!(failed, Err(Problem::Unavailable)));
            assert!(matches!(
                read(&target, stamp, &file),
                Err(Problem::Unavailable)
            ));
            assert!(matches!(
                read(&target, None, &file),
                Err(Problem::Unavailable)
            ));
            assert!(read(&target, None, &Query::Files).is_ok());
            assert!(read(&target, stamp, &file).is_ok());
        } else {
            let stale = read(&target, stamp, &Query::Search("now shop".into()));
            assert!(matches!(stale, Err(Problem::Unavailable)));
            assert!(matches!(
                read(&target, stamp, &file),
                Err(Problem::Unavailable)
            ));
            let resumed = read(&target, None, &Query::Files).unwrap();
            assert_eq!(resumed.connection, list.connection);
            replace("replacement");
            assert!(matches!(
                read(&target, stamp, &diff),
                Err(Problem::Unavailable)
            ));
            let new = read(&target, None, &Query::Files).unwrap();
            assert_ne!(new.connection, list.connection);
            let Content::Text(text) = read(&target, Some(&new.connection), &file).unwrap().content
            else {
                panic!()
            };
            assert_eq!(text, "now replacement\n");
        }
    }
}
