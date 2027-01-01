//! Answer from the exact per-directory shelves. No process, provider call,
//! filesystem scan or freshness wait is on the path from the window.
use super::{Agent, BTreeMap, BTreeSet, Shelf};
use agents::{MAX_SERVERS, Servers};
use talk::tools::{Entry, Kind, List, Status, identifier};

const LIMIT: usize = 2048;
const COMMANDS: usize = 512;

#[derive(Default)]
pub(super) struct Known {
    names: BTreeMap<String, Status>,
    more: bool,
    live: bool,
}

impl Known {
    pub(super) fn live(&mut self, servers: Servers) {
        self.live = true;
        self.hear(servers);
    }

    // A disconnected inventory must not overwrite a conversation's answer,
    // including an authoritative empty list.
    pub(super) fn learn_catalogue(&mut self, report: Self) {
        if !self.live && !report.names.is_empty() {
            *self = report;
        }
    }

    pub(super) fn hear(&mut self, servers: Servers) {
        match servers {
            Servers::Replace(list) => {
                self.names.clear();
                self.more = false;
                for (name, status) in list {
                    self.record(name, status)
                }
            }
            Servers::Update(name, status) => self.record(name, status),
        }
    }

    fn record(&mut self, name: String, status: Status) {
        if !identifier(&name) {
            return;
        }
        if self.names.len() >= MAX_SERVERS && !self.names.contains_key(&name) {
            self.more = true;
            return;
        }
        self.names.insert(name, status);
    }
}

pub(super) fn list(all: &BTreeMap<(&'static str, String), Shelf>, folder: &str, tag: u64) -> List {
    let mut result = List {
        tag,
        rows: Vec::new(),
        more: false,
    };
    if folder.is_empty() || folder.len() > 4096 {
        return result;
    }
    let mut key = ("", folder.to_owned());
    for agent in Agent::ALL {
        key.0 = agent.id();
        let Some(shelf) = all.get(&key) else { continue };
        let commands = shelf.commands.as_deref().unwrap_or_default();
        result.more |= shelf.servers.more || commands.len() > COMMANDS;
        let mut names = BTreeSet::new();
        let items = commands.iter().take(COMMANDS).filter_map(|command| {
            let name = command.name.as_str();
            if !identifier(name) || !names.insert(name) {
                return None;
            }
            let kind = if agent == Agent::Codex {
                Kind::Skill
            } else {
                Kind::Command
            };
            Some((name, kind))
        });
        let servers = shelf
            .servers
            .names
            .iter()
            .map(|(name, state)| (name.as_str(), Kind::Server(*state)));
        for (name, kind) in servers.chain(items) {
            if result.rows.len() >= LIMIT {
                result.more = true;
                return result;
            }
            result.rows.push(Entry {
                agent: agent.id().into(),
                name: name.into(),
                kind,
            });
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use talk::Command;
    fn shelf(names: &[&str]) -> Shelf {
        Shelf {
            commands: Some(
                names
                    .iter()
                    .map(|s| Command {
                        name: s.to_string(),
                        about: "private description".into(),
                        first: false,
                    })
                    .collect(),
            ),
            ..Default::default()
        }
    }
    #[test]
    fn tools_use_only_the_chosen_folder_and_never_include_credentials_commands_or_errors() {
        let mut claude = shelf(&[
            "test",
            "/test",
            "name:password",
            "TOKEN=value",
            "/shop/files",
        ]);
        claude
            .servers
            .hear(Servers::Replace(vec![("old".into(), Status::Ready)]));
        claude.servers.hear(Servers::Replace(vec![
            ("cart".into(), Status::Failed),
            ("sk-example".into(), Status::Ready),
        ]));
        let mut codex = shelf(&["review", "https://site.test"]);
        codex
            .servers
            .hear(Servers::Update("tasks".into(), Status::Starting));
        codex
            .servers
            .hear(Servers::Update("tasks".into(), Status::Ready));
        let all = BTreeMap::from([
            (("claude", "/shop".into()), claude),
            (("codex", "/shop".into()), codex),
            (("codex", "/other/shop".into()), shelf(&["other"])),
            (("claude", "".into()), shelf(&["global"])),
        ]);
        let actual = list(&all, "/shop", 8);
        assert_eq!(actual.tag, 8);
        assert_eq!(actual.rows.len(), 4);
        for (agent, name, kind) in [
            ("codex", "tasks", Kind::Server(Status::Ready)),
            ("codex", "review", Kind::Skill),
            ("claude", "cart", Kind::Server(Status::Failed)),
            ("claude", "test", Kind::Command),
        ] {
            assert!(actual.rows.contains(&Entry {
                agent: agent.into(),
                name: name.into(),
                kind
            }));
        }
        assert!(!serde_json::to_string(&actual).unwrap().contains("private"));
        assert!(list(&all, "", 9).rows.is_empty());
        assert!(list(&all, "/shop/sub", 10).rows.is_empty());
    }
    #[test]
    fn a_late_helper_does_not_replace_an_active_or_intentionally_empty_report() {
        let helper = || {
            let mut list = Known::default();
            list.hear(Servers::Update("cart".into(), Status::Ready));
            list
        };
        let mut current = Known::default();
        current.learn_catalogue(helper());
        assert_eq!(current.names["cart"], Status::Ready);
        current.live(Servers::Update("cart".into(), Status::Login));
        current.learn_catalogue(helper());
        assert_eq!(current.names["cart"], Status::Login);
        current.live(Servers::Replace(vec![]));
        current.learn_catalogue(helper());
        assert!(current.names.is_empty());
    }

    #[test]
    fn a_large_report_is_bounded_even_while_an_agent_is_not_answering() {
        let mut one = shelf(&[]);
        one.asking = Some(vec![7]);
        for n in 0..=MAX_SERVERS {
            one.servers
                .hear(Servers::Update(format!("tool-{n}"), Status::Starting));
        }
        let all = BTreeMap::from([(("codex", "/shop".into()), one)]);
        let result = list(&all, "/shop", 5);
        assert_eq!(result.rows.len(), MAX_SERVERS);
        assert!(result.more);
    }
}
