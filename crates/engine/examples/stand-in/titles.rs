//! A title exchange must never count as a message in a regular chat.
use super::*;

pub(super) fn answer(line: &Value) -> bool {
    let id = &line["id"];
    let result = |value: Value| out(json!({"id":id,"result":value}));
    let p = &line["params"];
    match (line["method"].as_str(), id.as_str()) {
        (Some("config/read"), Some("config")) => {
            result(json!({"config":{"mcp_servers":{"shop":{"enabled":true,"args":["private"]}}}}));
        }
        (Some("thread/start"), Some("start")) if p["threadSource"] == "thread_title" => {
            assert!(
                p["ephemeral"] == true
                    && p["approvalPolicy"] == "never"
                    && p["permissions"] == ":read-only"
            );
            assert_eq!(p["dynamicTools"], json!([]));
            assert_eq!(p["environments"], json!([]));
            assert!(
                p["config"]["features.shell_tool"] == false
                    && p["config"]["features.hooks"] == false
            );
            assert_eq!(p["config"]["mcp_servers"]["shop"], json!({"enabled":false}));
            assert!(!p.to_string().contains("private"));
            add(&home().join("title-ready"), "ready");
            for _ in 0..400 {
                if !home().join("title-pause").exists() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            result(json!({
                "thread":{"id":"title-only","path":null,"threadSource":"thread_title","ephemeral":true},
                "sandbox":{"type":"readOnly","networkAccess":home().join("unsafe-title").exists()},
                "instructionSources":[],"approvalPolicy":"never","model":p["model"]
            }));
        }
        (Some("turn/start"), Some("title")) => {
            assert_eq!(p["threadId"], "title-only");
            assert_eq!(p["outputSchema"]["required"], json!(["title"]));
            let input = p["input"].as_array().unwrap();
            assert!(input.len() == 1 && input[0]["type"] == "text");
            add(&home().join("title-request"), &input[0]["text"].to_string());
            result(json!({"turn":{"id":"suggestion","status":"inProgress"}}));
            let text = if home().join("bad-title").exists() {
                "bad reply".into()
            } else {
                json!({"title":" “Cart\n\u{202e} layout”  "}).to_string()
            };
            for turn in ["foreign", "suggestion"] {
                let item = json!({"type":"agentMessage","id":"a","text":text});
                out(
                    json!({"method":"item/completed","params":{"threadId":"title-only","turnId":turn,"item":item}}),
                );
                out(
                    json!({"method":"turn/completed","params":{"threadId":"title-only","turn":{"id":turn,"status":"completed"}}}),
                );
            }
        }
        _ => return false,
    }
    true
}
