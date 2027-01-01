//! A separate app-server connection, never a turn on the person's thread.
//! Protocol reference: openai/codex 8eb11e410dab255ba2cb9ab4545b73e4805a3e1a
//! (Apache-2.0), codex-rs/tui/src/temporary_structured_request.rs.
use crate::aside::Aside;
use agents::Agent;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use talk::naming;

const TIME: Duration = Duration::from_secs(30);

/// We only need the list of server names from the effective configuration.
/// Never log it or copy a server definition to the title request.
fn restrictions(config: &Value) -> Result<Value> {
    ensure!(config.is_object());
    let mut servers = serde_json::Map::new();
    if let Some(set) = config.get("mcp_servers").filter(|s| !s.is_null()) {
        for name in set.as_object().context("invalid MCP config")?.keys() {
            servers.insert(name.clone(), json!({"enabled":false}));
        }
    }
    let mut safe = json!({
        "mcp_servers":servers, "web_search":"disabled", "project_doc_max_bytes":0,
        "tools.notes.recent":"none","developer_instructions":""
    });
    for key in [
        "tools.update_plan.enabled",
        "tools.notes.enabled",
        "tools.history",
        "tools.experimental_request_user_input.enabled",
        "skills.include_instructions",
        "cloud.skills.enabled",
    ] {
        safe[key] = false.into();
    }
    for feature in [
        "shell_tool",
        "shell_snapshot",
        "unified_exec",
        "code_mode",
        "code_mode_only",
        "request_permissions_tool",
        "deferred_executor",
        "image_generation",
        "view_image",
        "hooks",
        "multi_agent",
        "multi_agent_v2",
        "enable_fanout",
        "memories",
        "apps",
        "plugins",
        "goals",
        "context_management",
        "tool_suggest",
        "standalone_web_search",
        "current_time_reminder",
        "token_budget",
    ] {
        safe[format!("features.{feature}")] = false.into();
    }
    Ok(safe)
}

fn rpc(server: &mut Aside, request: Value) -> Result<Value> {
    server.say(&request)?;
    loop {
        let line = server.hear()?;
        // Never answer a request for permission or run a tool.
        if line.get("method").is_some() {
            ensure!(line.get("id").is_none());
        } else if line["id"] == request["id"] {
            ensure!(line.get("error").is_none() && line["result"].is_object());
            return Ok(line["result"].clone());
        }
    }
}

fn open(server: &mut Aside, cwd: &str, model: &str) -> Result<String> {
    let settings = rpc(
        server,
        json!({"id":"config","method":"config/read",
        "params":{"cwd":cwd,"includeLayers":false,"excludeOrigins":true}}),
    )?;
    let config = restrictions(&settings["config"])?;
    let opened = rpc(
        server,
        json!({"id":"start","method":"thread/start","params":{
            "cwd":cwd,"model":model,"threadSource":"thread_title","ephemeral":true,
            "permissions":":read-only","approvalPolicy":"never","serviceTier":null,
            "environments":[],"runtimeWorkspaceRoots":[],"selectedCapabilityRoots":[],
            "dynamicTools":[],"config":config
        }}),
    )?;
    let thread = &opened["thread"];
    // An older server that ignores a required restriction must never see
    // the subject, and must never receive a billable turn.
    ensure!(
        thread["ephemeral"] == true
            && thread["path"].is_null()
            && thread["threadSource"] == "thread_title"
            && opened["model"] == model
            && opened["approvalPolicy"] == "never"
            && opened["sandbox"]["type"] == "readOnly"
            && opened["sandbox"]["networkAccess"] == false
            && opened["instructionSources"]
                .as_array()
                .is_none_or(|a| a.is_empty())
    );
    let id = thread["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("no thread id")?;
    Ok(id.into())
}

fn ask(server: &mut Aside, id: &str, prompt: &str) -> Result<String> {
    let result = rpc(
        server,
        json!({"id":"title","method":"turn/start","params":{
            "threadId":id, "input":[{"type":"text","text":prompt}],
            "outputSchema":{"type":"object","properties":{"title":{"type":"string"}},
                "required":["title"], "additionalProperties":false}
        }}),
    )?;
    let turn = result["turn"]["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("no turn id")?;
    let mut suggestion = None;
    loop {
        let line = server.hear()?;
        ensure!(line.get("id").is_none());
        let p = &line["params"];
        if p["threadId"] != id {
            continue;
        }
        match line["method"].as_str() {
            Some("item/completed") if p["turnId"] == turn => {
                let item = &p["item"];
                match item["type"].as_str() {
                    Some("reasoning" | "userMessage") => {}
                    Some("agentMessage") if item["phase"] == "commentary" => {}
                    Some("agentMessage") => {
                        let text = item["text"]
                            .as_str()
                            .filter(|s| s.len() <= 4096)
                            .context("invalid title output")?;
                        let value: Value = serde_json::from_str(text)?;
                        ensure!(
                            value.as_object().is_some_and(|o| o.len() == 1) && suggestion.is_none()
                        );
                        suggestion = value["title"].as_str().and_then(naming::clean);
                    }
                    _ => bail!("unexpected action"),
                }
            }
            Some("turn/completed") if p["turn"]["id"] == turn => {
                ensure!(p["turn"]["status"] == "completed" && p["turn"]["error"].is_null());
                return suggestion.context("no title");
            }
            Some("error") => bail!("unable to get a title"),
            _ => {}
        }
    }
}

/// No provider errors, prompts or raw output leave this worker.
pub(super) fn generate(
    model: &str,
    prompt: &str,
    still_current: impl FnOnce() -> bool,
) -> Option<String> {
    let dir = tempfile::Builder::new()
        .prefix("native-title-")
        .tempdir()
        .ok()?;
    let cwd = dir.path().to_str()?;
    let mut asks = Agent::Codex.asks_limits();
    let mut server = Aside::start(asks.program, cwd).ok()?;
    server.until(Instant::now() + TIME);
    let mut hello = asks.lines.remove(0);
    hello["params"]["capabilities"] = json!({"experimentalApi":true});
    rpc(&mut server, hello).ok()?;
    server.say(&asks.lines[0]).ok()?;
    let id = open(&mut server, cwd, model).ok()?;
    if !still_current() {
        return None;
    }
    ask(&mut server, &id, prompt).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_effective_config_only_supplies_names_of_servers_to_disable() {
        let config =
            json!({"auth":"secret","mcp_servers":{"shop":{"args":["secret"],"enabled":true}}});
        let safe = restrictions(&config).unwrap();
        assert_eq!(safe["mcp_servers"]["shop"], json!({"enabled":false}));
        assert_eq!(safe["features.hooks"], false);
        assert_eq!(safe["features.shell_tool"], false);
        assert!(!safe.to_string().contains("secret"));
        assert!(restrictions(&json!({"mcp_servers":[{}]})).is_err());
    }
}
