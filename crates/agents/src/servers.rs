//! Only the name and a known state cross the agent boundary. A Claude
//! initialization replaces its list. Codex reports changes one by one.
use serde_json::Value;
use talk::tools::{Status, identifier};

#[derive(Debug)]
pub enum Servers {
    Replace(Vec<(String, Status)>),
    Update(String, Status),
}

pub const MAX_SERVERS: usize = 128;

fn status(row: &Value) -> Option<(String, Status)> {
    let name = row["name"].as_str()?;
    if !identifier(name) {
        return None;
    }
    let state = match row["status"].as_str().unwrap_or_default() {
        "ready" | "connected" => Status::Ready,
        "pending" | "starting" => Status::Starting,
        "needs-auth" | "needs_auth" | "requires_auth" => Status::Login,
        "failed" | "cancelled" => Status::Failed,
        "disabled" => Status::Disabled,
        _ => Status::Unknown,
    };
    Some((name.to_owned(), state))
}

impl Servers {
    pub(crate) fn label(name: &str) -> &str {
        if identifier(name) { name } else { "MCP" }
    }
    pub(crate) fn claude(rows: &Value) -> Option<Self> {
        let rows = rows
            .as_array()?
            .iter()
            .filter_map(status)
            .take(MAX_SERVERS + 1)
            .collect();
        Some(Self::Replace(rows))
    }
    pub(crate) fn codex(row: &Value) -> Option<Self> {
        let (name, state) = status(row)?;
        Some(Self::Update(name, state))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_announced_names_and_states_survive_without_configuration_or_error_details() {
        let update = json!({"name":"cart","status":"failed","error":"private detail","env":{"SHOP":"secret"}});
        let servers = Servers::claude(&json!([
            update,{"name":"shop","status":"connected","url":"https://shop.test"},
            {"name":"/shop/secret","status":"ready"},{"name":"stock","status":"secret"}
        ]))
        .unwrap();
        let Servers::Replace(rows) = servers else {
            panic!()
        };
        assert_eq!(
            rows,
            [
                ("cart".into(), Status::Failed),
                ("shop".into(), Status::Ready),
                ("stock".into(), Status::Unknown)
            ]
        );
        assert!(
            matches!(Servers::codex(&update),Some(Servers::Update(name,Status::Failed)) if name=="cart")
        );
        assert!(Servers::codex(&json!({"name":"https://shop.test","status":"ready"})).is_none());
        assert!(Servers::claude(&Value::Null).is_none());
    }
}
