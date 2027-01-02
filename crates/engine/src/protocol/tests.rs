use super::*;
use agents::Agent;
use serde_json::json;
use shape::Shape;
use std::fs;

fn setup() -> (tempfile::TempDir, Home) {
    let temp = tempfile::tempdir().unwrap();
    let home = Home::at(temp.path().join("engine")).unwrap();
    (temp, home)
}

#[test]
fn the_projection_has_no_user_strings_paths_or_arbitrary_numbers() {
    let mut shape = Shape::default();
    let secret = "token-for-shop";
    let raw = json!({
        "method":"turn/start",
        "params":{
            "threadId":secret, "clientUserMessageId":secret, "terminal_reason":secret,
            "cwd":"/private/shop","env":{"SHOP_TOKEN":secret},
            "input":[{"type":"text","text":secret},{"type":"image","url":"file:///shop/private"}],
            "id":123456789, "status":secret,"name":"ShopTool","type":secret,
            "index":654321,"output":{"authorization":secret,"arguments":"hidden","unknown":secret},
            "command":"curl secret","summary":[{"text":secret}],
            "nested":{"method":"initialize","type":"assistant"},
            "model":secret,"config":{"api_key":secret}
        },
        "accessToken":secret, "id":123456789,
        "error":{"message":"Bearer not-a-real-token","data":{"path":"/private/shop"}}
    });
    let packet = shape.packet(&raw).unwrap();
    assert!(packet["params"].get("terminal_reason").is_none());
    assert_eq!(
        packet["params"]["threadId"],
        packet["params"]["clientUserMessageId"]
    );
    assert_eq!(packet["params"]["id"], packet["id"]);
    assert_eq!(packet["params"]["input"][0]["text"], "sample");
    assert_eq!(packet["error"]["message"], "sample");
    let clean = packet.to_string();
    for forbidden in [
        secret,
        "private",
        "curl",
        "123456789",
        "654321",
        "ShopTool",
        "authorization",
        "Bearer",
        "hidden",
        "initialize",
        "nested",
        "image",
        "api_key",
    ] {
        assert!(!clean.contains(forbidden), "{forbidden}");
    }
    assert_eq!(shape.packet(&json!({"method":secret,"id":1})), None);
    assert_eq!(shape.packet(&json!({"type":secret,"result":{}})), None);
    assert_eq!(shape.packet(&json!({"params":{"text":secret}})), None);
    assert_eq!(Shape::default().packet(&packet), Some(packet));
}

#[test]
fn filtered_replay_checks_each_event_and_refuses_extra_data() {
    let (_temp, home) = setup();
    let mut recorder = Recorder::start(&home, Some(Agent::Claude)).unwrap();
    let line=json!({"type":"user","uuid":"hidden-1","message":{"content":[{"type":"text","text":"secret phrase"}]}}).to_string();
    recorder.push("ignored", Agent::Codex, true, line.as_bytes());
    recorder.push("private-host", Agent::Claude, true, line.as_bytes());
    recorder.push(
        "private-host",
        Agent::Claude,
        false,
        br#"{"type":"result","subtype":"success","result":"hidden-2"}"#,
    );
    drop(recorder);
    let sample = read(&home, 1).unwrap();
    assert_eq!(sample.agent, "claude");
    assert_eq!(sample.frames.len(), 2);
    assert_eq!(sample.frames[0].events, [replay::Kind::Sent]);
    assert!(sample.frames[1].events.contains(&replay::Kind::Done));
    assert!(!location(&home, 2).exists());
    let bytes = fs::read(location(&home, 1)).unwrap();
    let data = std::str::from_utf8(&bytes).unwrap();
    for forbidden in ["private-host", "hidden", "secret phrase"] {
        assert!(!data.contains(forbidden));
    }
    for (key, value) in [
        ("events", json!(["edited"])),
        ("packet", json!({"type":"assistant","text":"hidden-1"})),
        ("ignored", json!("hidden-2")),
    ] {
        let mut bad: Value = serde_json::from_slice(&bytes).unwrap();
        bad["frames"][0][key] = value;
        let bad = bad.to_string();
        let err = verified(bad.as_bytes()).err().expect("tamper");
        assert!(!err.to_string().contains("hidden"));
    }
    assert!(verified(vec![b' '; MAX_FILE + 1].as_slice()).is_err());
}

#[test]
fn an_oversize_or_unknown_line_is_not_written_or_replayed() {
    let (_temp, home) = setup();
    let mut recorder = Recorder::start(&home, None).unwrap();
    let large = json!({"type":"assistant","text":"T".repeat(200_000)}).to_string();
    recorder.push("one", Agent::Claude, false, large.as_bytes());
    recorder.push("one", Agent::Claude, false, b"diagnostic: private");
    recorder.push(
        "one",
        Agent::Claude,
        true,
        br#"{"type":"not-supported","id":"secret"}"#,
    );
    recorder.push(
        "one",
        Agent::Claude,
        true,
        br#"{"type":"user","uuid":"fake"}"#,
    );
    drop(recorder);
    let sample = read(&home, 1).unwrap();
    assert_eq!(sample.frames.len(), 1);
    assert!(sample.partial);
    assert_eq!(sample.frames[0].packet["type"], "user");
}

#[cfg(unix)]
#[test]
fn private_exports_refuse_symlink_hardlink_and_public_files() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let (temp, home) = setup();
    let mut recorder = Recorder::start(&home, None).unwrap();
    recorder.push(
        "one",
        Agent::Claude,
        true,
        br#"{"type":"user","uuid":"private"}"#,
    );
    drop(recorder);
    let path = location(&home, 1);
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
    let moved = temp.path().join("archive");
    fs::rename(&path, &moved).unwrap();
    symlink(&moved, &path).unwrap();
    assert!(read(&home, 1).is_err());
    fs::remove_file(&path).unwrap();
    fs::hard_link(&moved, &path).unwrap();
    assert!(read(&home, 1).is_err());
    fs::remove_file(&moved).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(read(&home, 1).is_err());
}

#[test]
fn old_identities_expire_without_hiding_new_calls() {
    let mut shape = Shape::default();
    let mut previous = Value::Null;
    for n in 0..4096 {
        let header = json!({"id":format!("fake-id-{n}"),"method":"turn/start"});
        let id = shape.packet(&header).unwrap()["id"].clone();
        assert_ne!(id, previous);
        let reply = json!({"id":header["id"],"result":{}});
        assert_eq!(shape.packet(&reply).unwrap()["id"], id);
        previous = id;
    }
}
