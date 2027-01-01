//! A read-only view of names already announced by agents. No provider
//! configuration, transport address, tool arguments or error text.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Starting,
    Ready,
    Login,
    Failed,
    Disabled,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Skill,
    Command,
    Server(Status),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub agent: String,
    pub name: String,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct List {
    pub tag: u64,
    pub rows: Vec<Entry>,
    pub more: bool,
}

/// Identifiers only. In particular do not display a URL, a filesystem
/// location or a line of configuration passed as a server name.
pub fn identifier(name: &str) -> bool {
    if name.len() > 96
        || !name.starts_with(char::is_alphanumeric)
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return false;
    }
    if !name.chars().any(char::is_alphabetic) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    // Providers sometimes prepend the project name to an address or key.
    // Reject the whole identifier instead of showing a reduced secret.
    let parts = lower.split(['-', '_', '.']);
    let mut previous = "";
    for part in parts {
        if part.len() > 32
            || matches!(
                part,
                "secret"
                    | "token"
                    | "apikey"
                    | "password"
                    | "bearer"
                    | "credential"
                    | "passwd"
                    | "sk"
                    | "ghp"
                    | "gho"
                    | "ghu"
                    | "ghs"
                    | "ghr"
                    | "glpat"
                    | "xoxb"
                    | "xoxp"
                    | "xoxa"
                    | "xoxs"
                    | "hf"
            )
            || matches!(
                (previous, part),
                ("api" | "private" | "access", "key") | ("github", "pat")
            )
            || ["akia", "asia", "aiza", "eyj"]
                .iter()
                .any(|p| part.starts_with(p) && part.len() >= 12)
            || part.len() >= 20 && part.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return false;
        }
        previous = part;
    }
    true
}

#[test]
fn the_tools_panel_accepts_identifiers_in_either_language_but_not_paths_or_configuration() {
    for name in ["review", "shop.task", "работа_1", "shop-stock"] {
        assert!(identifier(name));
    }
    for name in [
        "",
        "..",
        "/shop/files",
        "https://example.test",
        "SHOP=key",
        "a\nb",
        "C:\\shop",
        "shop?key=1",
        "name:password",
        "sk-project-stub",
        "ghp_example",
        "shop-token-123",
        "shop_secret",
        "shop-sk-example",
        "shop-private-key",
        "shop-api-key-stub",
        "shop-ASIA1234567890123456",
        "shop-0123456789abcdef0123",
        "127.0.0.1",
        &"a".repeat(33),
    ] {
        assert!(!identifier(name), "{name}");
    }
}
