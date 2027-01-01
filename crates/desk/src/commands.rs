//! Native commands shared by completion and dispatch. Follows the MIT
//! Herdr Kit commands.js and tests/commands.test.ts at
//! 4be42fd47fbb947aa0384ec85e7130b2439e54d1 (see THIRD-PARTY-NOTICES).
use crate::desk::Desk;
use feed::lang::book as tr;
use talk::{Access, Model};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Action {
    Compact,
    Clear,
    Model,
    Effort,
    Access(Access),
    Permissions,
    Usage,
    Resume,
    Fork,
    Side,
    Context,
    Diff,
    Rename,
    Prompt,
}

impl Action {
    /// Tab and completion inside a sentence can only insert text. A press
    /// on a partial /clear or /new must never erase the conversation.
    pub fn run_on_pick(self, query: &str, name: &str, tab: bool, at_end: bool) -> bool {
        !tab && at_end
            && !matches!(self, Self::Prompt | Self::Side)
            && (self != Self::Clear || name == query)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Options {
    pub dollar: bool,
    pub compact: bool,
    pub instructions: bool,
    pub plan: bool,
    pub ask: bool,
}

impl Options {
    pub fn here(desk: &Desk) -> Self {
        let agent = desk.agent_here();
        let allows = |mode| {
            agent
                .and_then(|a| a.acp.as_ref())
                .is_none_or(|a| a.modes.contains(&mode))
                && (desk.next_agent().is_none()
                    || desk.open().is_none_or(|r| mode <= r.settings.allows()))
        };
        Self {
            dollar: agent.is_some_and(|a| a.can.mark == '$'),
            compact: agent.is_some_and(|a| a.can.compact),
            instructions: agent.is_some_and(|a| a.can.compact_instructions),
            plan: allows(Access::Plan),
            ask: allows(Access::Ask),
        }
    }

    pub fn actions(self) -> Vec<(&'static str, &'static str, Action)> {
        let mut rows = Vec::with_capacity(17);
        if self.compact {
            rows.push(("compact", tr::COMPACT_CONTEXT.get(), Action::Compact));
        }
        rows.push(("clear", tr::START_OVER_THREAD.get(), Action::Clear));
        if self.dollar {
            rows.push(("new", tr::START_OVER_THREAD.get(), Action::Clear));
        }
        rows.push(("model", tr::CHOOSE_A_MODEL.get(), Action::Model));
        rows.push(("effort", tr::CHOOSE_REASONING.get(), Action::Effort));
        if self.plan {
            rows.push(("plan", tr::PLAN_ONLY.get(), Action::Access(Access::Plan)));
        }
        if self.ask {
            rows.push(("default", tr::ASK_FIRST.get(), Action::Access(Access::Ask)));
        }
        rows.extend([
            (
                "permissions",
                tr::CHOOSE_THE_ACCESS.get(),
                Action::Permissions,
            ),
            ("usage", tr::SHOW_LIMITS.get(), Action::Usage),
            ("resume", tr::FIND_PREVIOUS_CHAT.get(), Action::Resume),
            ("fork", tr::CONTINUE_IN_COPY.get(), Action::Fork),
            ("side", tr::ASK_IN_COPY.get(), Action::Side),
            ("btw", tr::ASK_IN_COPY.get(), Action::Side),
            ("context", tr::SHOW_CONTEXT.get(), Action::Context),
            ("diff", tr::SHOW_CHANGES.get(), Action::Diff),
            ("rename", tr::RENAME_THREAD.get(), Action::Rename),
        ]);
        if self.dollar {
            rows.push(("goal", tr::AGENT_GOAL.get(), Action::Prompt));
        }
        rows
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct Choice {
    pub action: Action,
    pub value: String,
}

/// None is an ordinary message or a command the agent handles itself.
pub(crate) fn parse(
    text: &str,
    options: Options,
    models: &[Model],
    current: Option<&Model>,
) -> Option<Result<Choice, String>> {
    let line = text.strip_prefix('/')?;
    let (name, arg) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let name = name.to_ascii_lowercase();
    if name == "compact" && !options.compact {
        return Some(Err(tr::AGENT_CANNOT_COMPACT.get().into()));
    }
    let (_, _, mut action) = options.actions().into_iter().find(|r| r.0 == name)?;
    let value = arg.trim();
    let value = match action {
        Action::Prompt => return None,
        Action::Side if value.is_empty() => {
            action = Action::Fork;
            ""
        }
        Action::Side | Action::Rename => value,
        _ if value.is_empty() => "",
        Action::Compact if options.instructions => value,
        Action::Model => {
            let Some(model) = models.iter().find(|m| m.id == value || m.name == value) else {
                return Some(Err(tr::AVAILABLE_MODEL.get().into()));
            };
            &model.id
        }
        Action::Effort if current.is_some_and(|m| m.efforts.iter().any(|e| e == value)) => value,
        Action::Effort => return Some(Err(tr::AVAILABLE_EFFORT.get().into())),
        _ => return Some(Err(tr::NO_COMMAND_ARGS.with(&name))),
    };
    Some(Ok(Choice {
        action,
        value: value.to_owned(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hints::{offered, wanted};
    use talk::Command;

    fn codex() -> Options {
        Options {
            dollar: true,
            compact: true,
            instructions: false,
            plan: true,
            ask: true,
        }
    }
    fn tokens(options: Options, all: &[Command], text: &str) -> Vec<String> {
        let w = wanted(text, text.len(), if options.dollar { '$' } else { '/' }).unwrap();
        offered(all, &w, options)
            .iter()
            .map(|h| format!("{}{}", h.sign, h.name))
            .collect()
    }
    fn command(name: &str, first: bool) -> Command {
        Command {
            name: name.into(),
            first,
            ..Default::default()
        }
    }

    #[test]
    fn exact_names_win_and_the_complete_list_keeps_both_prefixes() {
        let mut skills = vec![command("compact", false), command("co", false)];
        skills.extend((0..60).map(|i| command(&format!("tool-{i}"), false)));
        assert_eq!(tokens(codex(), &[], "/comp"), ["/compact"]);
        assert_eq!(
            tokens(codex(), &skills, "/compact"),
            ["/compact", "$compact"]
        );
        assert_eq!(tokens(codex(), &skills, "/co")[0], "$co");
        assert_eq!(tokens(codex(), &skills, "$comp"), ["$compact"]);
        assert_eq!(tokens(codex(), &skills, "read /comp"), ["$compact"]);
        assert_eq!(tokens(codex(), &skills, "/").last().unwrap(), "$tool-59");
        assert!(!wanted("$comp", 5, '$').unwrap().first);
    }

    #[test]
    fn the_agent_contributes_a_command_once_and_only_skills_inside_prose() {
        let list = [
            command("compact", true),
            command("init", true),
            command("review", false),
            command("init", true),
        ];
        let options = Options {
            dollar: false,
            ..codex()
        };
        assert_eq!(tokens(options, &list, "/compact"), ["/compact"]);
        assert_eq!(tokens(options, &list, "do /"), ["/review"]);
        let limited = Options::default();
        let all = tokens(limited, &list, "/");
        assert_eq!(
            all.iter()
                .filter(|x| ["/compact", "/plan", "/default", "/init"].contains(&x.as_str()))
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["/init"]
        );
        assert!(parse("/compact", limited, &[], None).unwrap().is_err());
        for text in [
            "$compact",
            "/review src",
            "/usr/local/bin",
            "/new/branch",
            "/goal finish",
            "fix /diff",
        ] {
            assert!(parse(text, codex(), &[], None).is_none());
        }
    }

    #[test]
    fn only_a_complete_clear_command_can_run_and_tab_only_completes() {
        use Action::*;
        assert!(Compact.run_on_pick("co", "compact", false, true));
        assert!(!Compact.run_on_pick("co", "compact", true, true));
        assert!(!Compact.run_on_pick("co", "compact", false, false));
        assert!(!Side.run_on_pick("side", "side", false, true));
        for name in ["new", "clear"] {
            assert!(!Clear.run_on_pick(&name[..2], name, false, true));
            assert!(Clear.run_on_pick(name, name, false, true));
        }
        let take = |text| parse(text, codex(), &[], None).unwrap();
        assert_eq!(take("/new").unwrap().action, Clear);
        assert!(take("/clear more").is_err());
        assert!(take("/compact keep dates").is_err());
        let claude = Options {
            dollar: false,
            instructions: true,
            ..codex()
        };
        assert_eq!(
            parse("/compact keep dates", claude, &[], None)
                .unwrap()
                .unwrap(),
            Choice {
                action: Compact,
                value: "keep dates".into()
            }
        );
        assert_eq!(
            take("/btw what changed?").unwrap(),
            Choice {
                action: Side,
                value: "what changed?".into()
            }
        );
        assert_eq!(take("/side").unwrap().action, Fork);
    }

    #[test]
    fn typed_model_and_effort_must_exist_in_the_current_catalogue() {
        let known = Model {
            id: "small".into(),
            name: "Small model".into(),
            efforts: vec!["low".into()],
            ..Default::default()
        };
        let take = |text| parse(text, codex(), std::slice::from_ref(&known), Some(&known)).unwrap();
        assert_eq!(take("/model").unwrap().value, "");
        assert_eq!(take("/model Small model").unwrap().value, "small");
        assert!(take("/model missing").is_err());
        assert_eq!(take("/effort low").unwrap().value, "low");
        assert!(take("/effort high").is_err());
        assert_eq!(take("/RENAME two words").unwrap().value, "two words");
    }
}
