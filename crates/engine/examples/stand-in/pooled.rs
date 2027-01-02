//! Exercise the app-server Unix transport. Deliberately reuse RPC ids and
//! send a foreign thread's notices to clients which are still opening.
use super::{home, started};
use serde_json::{Value, json};
use std::os::unix::net::{UnixListener, UnixStream};
use tungstenite::{Message, WebSocket};

fn add(path: &std::path::Path, text: &str) {
    // Independent connections can append to the same probe.
    static RECORDER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = RECORDER.lock().unwrap();
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    writeln!(file, "{text}").unwrap();
}

pub(super) fn run(address: &str) {
    assert!(std::env::var_os("HERDR_NATIVE_CHAT").is_none());
    assert!(std::env::var_os("CODEX_THREAD_ID").is_none());
    let listener = UnixListener::bind(address).unwrap();
    add(&home().join("servers"), &std::process::id().to_string());
    started();
    for (n, socket) in listener.incoming().flatten().enumerate() {
        std::thread::spawn(move || {
            if let Ok(ws) = tungstenite::accept(socket) {
                let _ = serve(ws, &format!("shop-{n}"));
            }
        });
    }
}
type Socket = WebSocket<UnixStream>;
fn send(ws: &mut Socket, line: Value) -> anyhow::Result<()> {
    ws.send(Message::text(line.to_string()))?;
    Ok(())
}
fn serve(mut ws: Socket, name: &str) -> anyhow::Result<()> {
    let mut id = name.to_owned();
    let mut prompt = String::new();
    let mut turn = 0;
    while let Ok(message) = ws.read() {
        let Message::Text(input) = message else {
            continue;
        };
        let line: Value = serde_json::from_str(&input)?;
        let params = &line["params"];
        let reply = |result: Value| json!({"id":line["id"],"result":result});
        let method = line["method"].as_str().unwrap_or("decision");
        if let Some(thread) = params["threadId"].as_str()
            && method != "thread/resume"
        {
            assert_eq!(thread, id);
        }
        let here = |method: &str, mut params: Value| {
            params["threadId"] = id.clone().into();
            json!({"method":method,"params":params})
        };
        let current = |state: &str| {
            here(
                "turn/completed",
                json!({"turn":{"id":format!("turn-{turn}"),"status":state}}),
            )
        };
        add(
            &home().join("requests"),
            &format!("{} {name} {method}", std::process::id()),
        );
        match method {
            "initialized" => (),
            "thread/start" | "thread/resume" => {
                if let Some(known) = params["threadId"].as_str() {
                    id = known.to_owned();
                }
                send(
                    &mut ws,
                    json!({"method":"thread/started","params":{"thread":{"id":"foreign"}}}),
                )?;
                send(
                    &mut ws,
                    json!({"method":"item/agentMessage/delta","params":{"itemId":"outside","threadId":"foreign","delta":"Never display this"}}),
                )?;
                send(&mut ws, reply(json!({"thread":{"id":id},"model":"big"})))?;
            }
            "account/rateLimits/read" => send(
                &mut ws,
                reply(
                    json!({"rateLimits":{"primary":{"usedPercent":7,"windowDurationMins":10080}}}),
                ),
            )?,
            "thread/list" | "model/list" | "skills/list" => {
                send(&mut ws, reply(json!({"data":[]})))?
            }
            "turn/start" => {
                prompt = params["input"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|v| v["text"].as_str())
                    .next_back()
                    .unwrap()
                    .into();
                if prompt == "exit-for-test" {
                    std::process::exit(1);
                }
                turn += 1;
                let active = json!({"turn":{"id":format!("turn-{turn}")}});
                send(&mut ws, reply(active.clone()))?;
                send(&mut ws, here("turn/started", active))?;
                send(
                    &mut ws,
                    here(
                        "item/started",
                        json!({"item":{"type":"userMessage","id":"start","clientId":params["clientUserMessageId"],"content":[]}}),
                    ),
                )?;
                let mut question = here(
                    "item/commandExecution/requestApproval",
                    json!({"command":prompt}),
                );
                question["id"] = json!("same");
                let mut foreign = question.clone();
                foreign["params"]["threadId"] = "foreign".into();
                foreign["params"]["command"] = "unrelated".into();
                send(&mut ws, foreign)?;
                send(&mut ws, question)?;
                send(
                    &mut ws,
                    json!({"method":"serverRequest/resolved","params":{"requestId":"same","threadId":"foreign"}}),
                )?;
            }
            "decision" => {
                assert_eq!(line["id"], "same");
                assert!(line.get("error").is_none(), "answered another thread");
                if prompt == "exit-on-answer" {
                    std::process::exit(1);
                }
                let decision = if line["result"]["decision"] == "accept" {
                    "yes"
                } else {
                    "no"
                };
                let text = format!("{decision}: {prompt}");
                send(
                    &mut ws,
                    here(
                        "item/agentMessage/delta",
                        json!({"itemId":"answer","delta":text}),
                    ),
                )?;
                send(
                    &mut ws,
                    here(
                        "item/completed",
                        json!({"item":{"type":"agentMessage","id":"answer","text":text}}),
                    ),
                )?;
                send(&mut ws, current("completed"))?;
            }
            "turn/interrupt" => {
                send(&mut ws, reply(json!({})))?;
                send(&mut ws, current("interrupted"))?;
            }
            "thread/unsubscribe" => {
                add(&home().join("unsubscribed"), &id);
                send(&mut ws, reply(json!({"status":"unsubscribed"})))?;
                break;
            }
            _ => send(&mut ws, reply(json!({})))?,
        }
    }
    Ok(())
}
