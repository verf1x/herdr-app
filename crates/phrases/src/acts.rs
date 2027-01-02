//! What an agent did, in words of the person.

use crate::lang::{book as tr, tokens};
use talk::*;

pub fn letter_kind(kind: &str) -> &'static str {
    match kind {
        "task" => tr::TASK_FROM.get(),
        "start" => tr::CREATED_FROM.get(),
        "handoff" => tr::HANDED_OVER_FROM.get(),
        "reports" => tr::REPLIES_FROM.get(),
        "report" | "reply" => tr::REPLY_FROM.get(),
        _ => tr::MESSAGE_FROM.get(),
    }
}

fn span(span: Stretch) -> String {
    match span {
        Stretch::Hours(n) => format!("{n}{}", tr::HOUR_ABBR.get()),
        Stretch::Days(n) => format!("{n}{}", tr::DAY_ABBR.get()),
        Stretch::Week => tr::WEEK.get().into(),
        Stretch::Unknown => tr::LIMIT.get().into(),
    }
}

pub fn limit_name(limit: &Limit) -> String {
    match &limit.model {
        Some(model) => format!("{model} · {}", span(limit.span)),
        None => span(limit.span),
    }
}

/// Characters of a command that stand in the line of its step.
const TITLE: usize = 120;

/// The icon and the line of a step. `folder`: where the chat is, its paths are told from there.
pub fn title(act: &Act, folder: &str) -> (&'static str, String) {
    let path = |path: &str| short(path, folder);
    match act {
        Act::Run { command, about } => {
            let words = if about.is_empty() { command } else { about };
            let words = if words.is_empty() {
                tr::COMMAND.get()
            } else {
                words
            };
            ("terminal", line(words, TITLE))
        }
        Act::Read { path: p } => ("file-text", format!("{} {}", tr::READ.get(), path(p))),
        Act::Edit { path: p } => ("pencil", format!("{} {}", tr::EDIT_NOUN.get(), path(p))),
        Act::Write { path: p } => ("pencil", format!("{} {}", tr::WRITE.get(), path(p))),
        Act::Search { what, place } => {
            let what = line(what, TITLE);
            let words = if place.is_empty() || place == folder {
                format!("{}: {what}", tr::SEARCH.get())
            } else {
                let place = path(place);
                format!("{}: {what} – {place}", tr::SEARCH.get())
            };
            ("search", words)
        }
        Act::Web { what } => {
            let is_page = what.starts_with("http://") || what.starts_with("https://");
            let words = match is_page {
                true => line(what, TITLE),
                false => format!("{}: {}", tr::WEB_SEARCH.get(), line(what, TITLE)),
            };
            ("globe", words)
        }
        Act::Agent { about, .. } => ("bot", line(about, TITLE)),
        Act::Tell { about, .. } => (
            "bot",
            format!("{} {}", tr::TO_SUBAGENT.get(), line(about, TITLE)),
        ),
        Act::Ask { questions, .. } => {
            let title = match questions.as_slice() {
                [] => tr::QUESTION.get().to_owned(),
                [one] => line(&format!("{}: {one}", tr::QUESTION.get()), 160),
                all => format!("{}: {}", tr::QUESTIONS.get(), all.len()),
            };
            ("circle-help", title)
        }
        Act::Plan { .. } => ("map", tr::PLAN.get().to_owned()),
        Act::Tasks => ("list-todo", tr::TASKS.get().to_owned()),
        Act::Skill { name } => ("sparkles", format!("{} {name}", tr::SKILL.get())),
        Act::Picture { .. } => ("image", tr::PICTURE.get().to_owned()),
        Act::Other { name, .. } if name == "TaskStop" => {
            let words = tr::STOP_BACKGROUND_TASK.get();
            ("wrench", words.to_owned())
        }
        Act::Other { name, .. } => ("wrench", line(name, TITLE)),
    }
}

/// The first line of a text, not longer than this.
pub fn line(text: &str, max: usize) -> String {
    let text = text.trim();
    let first = text.lines().next().unwrap_or("");
    let cut: String = first.chars().take(max).collect();
    if cut.len() < text.len() {
        return cut + "…";
    }
    cut
}

/// The last lines of a text.
pub fn tail(text: &str, lines: usize) -> &str {
    let text = text.trim_end();
    let mut ends = text.rmatch_indices('\n');
    ends.nth(lines - 1).map_or(text, |(at, _)| &text[at + 1..])
}

/// A path from the folder of the chat, or from the home folder.
pub fn short(path: &str, folder: &str) -> String {
    let inside = |root: &str| {
        let rest = path.strip_prefix(root.trim_end_matches('/'))?;
        rest.strip_prefix('/').filter(|r| !r.is_empty())
    };
    if let Some(rest) = inside(folder) {
        return rest.to_owned();
    }
    let home = std::env::var("HOME").unwrap_or_default();
    match inside(&home).filter(|_| home.len() > 1) {
        Some(rest) => format!("~/{rest}"),
        None => path.to_owned(),
    }
}

pub fn name(path: &str) -> &str {
    let name = path.trim_end_matches('/').rsplit('/').next();
    name.filter(|n| !n.is_empty()).unwrap_or(path)
}

/// “3 edits, 2 commands, 1 file read”.
pub fn summary<'a>(items: impl Iterator<Item = &'a Item>) -> String {
    let mut count = [0u64; 6];
    for item in items {
        let Body::Step(step) = &item.body else {
            continue;
        };
        count[match step.act {
            Act::Edit { .. } | Act::Write { .. } => 0,
            Act::Run { .. } => 1,
            Act::Read { .. } => 2,
            Act::Search { .. } | Act::Web { .. } => 3,
            Act::Agent { .. } => 4,
            Act::Tasks if step.state != StepState::Failed => continue,
            _ => 5,
        }] += 1;
    }
    let words = [
        tr::EDITS_COUNT,
        tr::COMMANDS_COUNT,
        tr::FILES_READ_COUNT,
        tr::SEARCHES_COUNT,
        tr::SUBAGENTS_COUNT,
        tr::ACTIONS_COUNT,
    ];
    let all = count.iter().zip(words).filter(|(c, _)| **c > 0);
    let all: Vec<String> = all.map(|(c, word)| word.show(*c)).collect();
    match all.is_empty() {
        true => tr::THINKING.get().to_owned(),
        false => all.join(", "),
    }
}

/// What a note of the app says.
pub fn note(note: &Note) -> String {
    match note {
        Note::Stopped => tr::STOPPED.get().into(),
        Note::Compacted { from, to } => {
            let words = tr::CONTEXT_COMPACTED.get();
            match (from, to) {
                (Some(a), Some(b)) => format!("{words}: {} → {}", tokens(*a), tokens(*b)),
                _ => words.into(),
            }
        }
        Note::CompactFailed { why } => {
            let words = tr::COULDNT_COMPACT_CONTEXT.get();
            joined(words, why)
        }
        Note::SessionUnavailable { agent, missing } => {
            let words = if *missing {
                tr::SESSION_MISSING_ON_DISK.get()
            } else {
                tr::SESSION_UNREADABLE.get()
            };
            format!("{agent} – {words}")
        }
        Note::ServerFailed { name } => {
            format!("{} {name}", tr::DIDNT_START_MCP_SERVER.get())
        }
        Note::Model { from, to } => format!(
            "{}: {} → {}",
            tr::MODEL_HAS_CHANGED.get(),
            model(from),
            model(to)
        ),
        Note::FastOff { why } => {
            let words = tr::FAST_MODE_IS_OFF.get();
            joined(
                words,
                match why {
                    FastOff::Cooldown => tr::CURRENT_LIMIT_REACHED.get(),
                    FastOff::NoCredits => tr::USAGE_CREDITS_DISABLED.get(),
                    FastOff::Other(why) => why,
                },
            )
        }
        Note::TerminalHistory { agent } => {
            format!("{agent} {}", tr::NO_TERMINAL_HISTORY.get())
        }
        Note::AnswerLimit => tr::ANSWER_LENGTH_LIMIT.get().into(),
        Note::StepLimit => tr::STEP_LIMIT.get().into(),
        Note::Cleared => tr::FRESH_CONVERSATION.get().into(),
        Note::Warning { text } => line(text, 600),
    }
}

fn joined(words: &str, why: &str) -> String {
    match why.is_empty() {
        true => words.to_owned(),
        false => format!("{words}: {why}"),
    }
}

/// Why an answer broke off. A reset that has passed no longer asks
/// someone to wait. Both dates are in the same local time zone.
pub fn problem(problem: &Problem, agent: &str, now: Time) -> String {
    explain(problem, agent, now, false).0
}

/// A provider's unrecognised diagnostics belong in the detail, never in the
/// place of a localised summary. Only a desktop card offers the raw reason.
pub fn problem_card(
    problem: &Problem,
    agent: &str,
    now: Time,
    starting: bool,
) -> (String, Option<String>) {
    let (words, why) = explain(problem, agent, now, starting);
    let Some(why) = why else { return (words, None) };
    let words = tr::HOVER_FOR_DETAILS.with(words.trim_end_matches('.'));
    (words, Some(detail(why)))
}

/// Desktop diagnostics share the same bounds as provider failures.
pub fn detail(why: &str) -> String {
    // Keep a long log from filling the screen or the accessibility tree.
    let sample = why
        .char_indices()
        .nth(800)
        .map_or(why, |(at, _)| &why[..at]);
    let mut detail = sample.lines().take(8).collect::<Vec<_>>().join("\n");
    if detail.len() < why.len() {
        detail.push('…');
    }
    detail
}

/// Keep raw agent diagnostics and any installation command in the details.
/// Accept both the current update reason and the one in older journals.
fn acp_action(words: &str) -> Option<String> {
    let minimum = words
        .split_once(" is too old, at least ")
        .and_then(|(_, tail)| tail.split_once(" is needed."))
        .or_else(|| {
            words
                .split_once(" requires an update to ")
                .and_then(|(_, tail)| tail.split_once(" or later."))
        });
    if let Some((version, _)) = minimum
        && version.len() <= 32
        && version
            .split('.')
            .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    {
        return Some(tr::AGENT_UPDATE_REQUIRED.with(version));
    }
    let (label, value) = if let Some((_, model)) = words
        .strip_suffix(". Choose another one.")
        .and_then(|s| s.split_once(" doesn't know the model "))
    {
        (&tr::AGENT_UNKNOWN_MODEL, model)
    } else {
        (
            &tr::AGENT_UNKNOWN_MODE,
            words.split_once(" has no mode ")?.1,
        )
    };
    (!value.is_empty() && value.len() <= 120 && !value.contains(char::is_control))
        .then(|| label.with(value))
}

fn explain<'a>(
    problem: &'a Problem,
    agent: &str,
    now: Time,
    starting: bool,
) -> (String, Option<&'a str>) {
    let details = |words| {
        let why = problem.text.trim();
        (words, (!why.is_empty()).then_some(why))
    };
    let words = match &problem.why {
        Why::SignIn {
            agent,
            name,
            command,
            interactive,
        } => {
            let built_in = talk::wire::builtin_login(agent);
            let start = if built_in.is_some() {
                tr::HAS_LOGGED_OUT.get()
            } else {
                tr::SIGN_IN_REQUIRED.get()
            };
            let run = tr::RUN_IN_TERMINAL.get();
            let prompt = if *interactive && built_in.is_none() {
                tr::SIGN_IN_PROMPT_HINT.get()
            } else {
                ""
            };
            let command = built_in.map_or_else(|| command.clone(), |args| args.join(" "));
            format!("{name} {start}. {run} {command}{prompt}")
        }
        Why::LoggedOut => format!("{agent} {}", tr::HAS_LOGGED_OUT_SIGN_IN_AGAIN.get()),
        Why::Limit { until } => {
            let words = tr::AGENT_LIMIT.with(agent);
            let local = |at: Time| {
                let t = jiff::Timestamp::from_millisecond(at.try_into().ok()?).ok()?;
                Some(jiff::ZonedDateTime::new(t, jiff::tz::TimeZone::system()))
            };
            match until.filter(|n| *n > now).and_then(local).zip(local(now)) {
                Some((at, today)) => {
                    let resets = if at.date() == today.date() {
                        tr::IT_RESETS_AT.get().to_owned()
                    } else {
                        tr::IT_RESETS_ON.with(&crate::lang::day(at.date()))
                    };
                    format!("{words} {resets} {}.", at.strftime("%H:%M"))
                }
                None if until.is_none() => return details(words),
                None => words,
            }
        }
        Why::Restarted => tr::INTERRUPTED_BY_RESTART.get().into(),
        Why::Gone => {
            let label = format!("{agent} {}", tr::HAS_EXITED.get());
            let reason = problem.text.trim();
            if reason.chars().nth(140).is_some() || reason.contains(char::is_control) {
                return details(label);
            }
            if reason.is_empty() {
                label
            } else {
                format!("{label} – {reason}")
            }
        }
        Why::InTerminal => tr::OPEN_IN_TERMINAL_HINT.get().into(),
        Why::NotInstalled => match problem.text.split_once(" isn't installed. To install: ") {
            Some((name, command)) => {
                format!("{name} {} {command}", tr::ISNT_INSTALLED_TO_INSTALL.get())
            }
            None => return details(format!("{agent} {}", tr::NOT_INSTALLED_HERE.get())),
        },
        Why::NoFolder => format!("{} {}", tr::FOLDER_IS_GONE_LABEL.get(), problem.text),
        Why::NoReturn => format!("{agent} {}", tr::HISTORY_UNAVAILABLE.get()),
        Why::Other => match problem.text.as_str() {
            "Codex didn't answer" => tr::CODEX_DIDNT_ANSWER.get().into(),
            "The agent didn't answer" => tr::AGENT_DIDNT_ANSWER.get().into(),
            "Unsupported ACP protocol" => tr::AGENT_PROTOCOL_UNSUPPORTED.get().into(),
            text if text.starts_with("Cannot open the folder ") => {
                return details(tr::FOLDER_UNAVAILABLE.get().into());
            }
            "The model refused to answer" => tr::MODEL_REFUSED_TO_ANSWER.get().into(),
            "The answer was cut off because it reached the model's length limit" => {
                tr::ANSWER_LENGTH_LIMIT.get().into()
            }
            "The agent reached the step limit for this turn" => tr::STEP_LIMIT.get().into(),
            words
                if words
                    .ends_with(" cannot ask before every change. Choose another access mode.") =>
            {
                tr::AGENT_CANNOT_ASK.with(agent)
            }
            words => {
                if let Some(action) = acp_action(words) {
                    return details(action);
                }
                return details(if starting {
                    tr::COULD_NOT_START_AGENT.with(agent)
                } else {
                    tr::TURN_ENDED_WITH_ERROR.with(agent)
                });
            }
        },
    };
    (words, None)
}

/// What the agent said about a retry, for the tooltip.
pub fn retry_reason(why: &RetryWhy) -> &str {
    match why {
        RetryWhy::Offline => tr::NO_CONNECTION.get(),
        RetryWhy::TooMany => tr::TOO_MANY_REQUESTS.get(),
        RetryWhy::Overloaded => tr::SERVER_IS_OVERLOADED.get(),
        RetryWhy::Failed => tr::REQUEST_FAILED.get(),
        RetryWhy::Words(words) => words,
    }
}

/// What keeps the agent from going on, with a countdown where possible.
pub fn hold(hold: &Hold, now: Time) -> String {
    let (why, count, max, until) = match hold {
        Hold::Compact => return tr::COMPACTING_CONTEXT.get().into(),
        Hold::Silent => {
            return tr::AGENT_SILENT.get().into();
        }
        Hold::Retry {
            why,
            count,
            max,
            until,
            ..
        } => (why, count, max, until),
    };
    // Even a numbered retry can contain a multiline provider diagnostic.
    // Keep that in the tooltip so the status stays on one line.
    let mut words = match why {
        RetryWhy::Words(_) if count.is_none() => retry_reason(&RetryWhy::Offline),
        RetryWhy::Words(_) => retry_reason(&RetryWhy::Failed),
        _ => retry_reason(why),
    }
    .to_owned();
    words += ". ";
    words += &match (count, max) {
        (Some(n), Some(max)) => format!("{} {n} {} {max}", tr::ATTEMPT.get(), tr::OF.get()),
        _ => tr::TRYING_AGAIN.get().to_owned(),
    };
    if let Some(left) = until.and_then(|u| u.checked_sub(now)).filter(|l| *l > 0) {
        words += &format!(
            " {} {}",
            tr::IN_TIME.get(),
            crate::lang::running(left.saturating_add(999))
        );
    }
    words
}

/// Short aliases follow the name in this CLI's current catalogue.
pub fn model_label(entry: &talk::Model) -> String {
    let name = entry.name.trim();
    model(if name.is_empty() { &entry.id } else { name })
}

/// “claude-opus-5-6[1m]” and a dated name are “Opus 5.6”.
pub fn model(id: &str) -> String {
    let bare = id.split('[').next().unwrap_or(id);
    let Some(rest) = bare.strip_prefix("claude-") else {
        return bare
            .trim_start_matches("GPT-")
            .trim_start_matches("gpt-")
            .to_owned();
    };
    let mut parts = rest.split('-');
    let family = parts.next().unwrap_or("");
    let numbers: Vec<&str> = parts
        .take_while(|p| p.len() < 3 && p.parse::<u32>().is_ok())
        .collect();
    let mut letters = family.chars();
    let family: String = letters
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .chain(letters)
        .collect();
    match numbers.is_empty() {
        true => family,
        false => format!("{family} {}", numbers.join(".")),
    }
}

pub fn access(access: Access) -> (&'static str, &'static str) {
    match access {
        Access::Ask => (tr::ASK_FIRST.get(), tr::ASK_BEFORE_EDITS_AND_COMMANDS.get()),
        Access::Edits => (
            tr::EDIT_FREELY.get(),
            tr::EDITS_FILES_BY_ITSELF_ASKS_ABOUT.get(),
        ),
        Access::Plan => (tr::PLAN_ONLY.get(), tr::READ_ONLY_ACCESS_HINT.get()),
        Access::Full => (tr::FULL_ACCESS.get(), tr::WORKS_WITHOUT_ASKING.get()),
    }
}

/// The scope of a persistent grant belongs in the choice itself.
pub fn always(grants: &[Grant]) -> &'static str {
    if grants.iter().all(|g| g.span == Span::Session) {
        tr::FOR_WHOLE_SESSION.get()
    } else {
        tr::ALWAYS.get()
    }
}

pub fn right(right: &Right) -> String {
    match right {
        Right::Network => tr::NETWORK.get().into(),
        Right::Host(host) => format!("{} {host}", tr::NETWORK_LABEL.get()),
        Right::Read(path) => format!("{} {path}", tr::READ_LABEL.get()),
        Right::Write(path) => format!("{} {path}", tr::WRITE_LABEL.get()),
        Right::Other(words) => words.clone(),
    }
}

/// What “always” would allow, and for how long.
pub fn always_words(grants: &[Grant]) -> impl Iterator<Item = String> {
    grants.iter().map(|grant| {
        let what = match &grant.what {
            Granted::Rule(rule) => rule.clone(),
            Granted::Tool(tool) => format!("{} {tool}", tr::ANY_CALL_OF.get()),
            Granted::Folder(folder) => format!("{} {folder}", tr::THE_FOLDER.get()),
            Granted::Access(access) => self::access(*access).0.to_owned(),
            Granted::Same => tr::SAME_RIGHTS.get().to_owned(),
        };
        let span = match grant.span {
            Span::Session => tr::UNTIL_SESSION_ENDS.get(),
            Span::Project => tr::IN_THIS_PROJECT.get(),
            Span::ProjectForAll => tr::IN_THIS_PROJECT_FOR_EVERYONE.get(),
            Span::Everywhere => tr::IN_ALL_PROJECTS.get(),
        };
        format!("{} {what}, {span}", tr::ALWAYS_LABEL.get())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_is_told_in_one_line() {
        let run = |command: &str, about: &str| Act::Run {
            command: command.into(),
            about: about.into(),
        };
        let title = |act: Act| title(&act, "/w/shop").1;
        assert_eq!(title(run("npm test\nnpm run x", "")), "npm test…");
        assert_eq!(title(run("npm test", "Run the tests")), "Run the tests");
        assert_eq!(title(run("", "")), "Command");
        let question = |qs: Vec<&str>| {
            title(Act::Ask {
                questions: qs.into_iter().map(str::to_owned).collect(),
                answers: vec![],
            })
        };
        assert_eq!(question(vec![]), "Question");
        assert_eq!(question(vec!["Which?"]), "Question: Which?");
        assert_eq!(question(vec!["Which?", "Size?"]), "Questions: 2");
        let path = "/w/shop/src/a.js".to_owned();
        assert_eq!(title(Act::Read { path }), "Read src/a.js");
        let path = "/w/shopping/a.js".to_owned();
        assert_eq!(title(Act::Edit { path }), "Edit /w/shopping/a.js");
        let search = |place: &str| Act::Search {
            what: "login".into(),
            place: place.into(),
        };
        assert_eq!(title(search("/w/shop")), "Search: login");
        assert_eq!(title(search("/w/shop/src")), "Search: login – src");
        assert_eq!(line(&"ж".repeat(130), 120).chars().count(), 121);
        let web = |what: &str| title(Act::Web { what: what.into() });
        assert_eq!(web("https://site.org/a"), "https://site.org/a");
        assert_eq!(web("rust lists"), "Web search: rust lists");
        let name = "review".to_owned();
        assert_eq!(title(Act::Skill { name }), "Skill review");
        let (name, input) = ("TaskStop".to_owned(), String::new());
        assert_eq!(title(Act::Other { name, input }), "Stop a background task");
        let (about, text) = ("look again".to_owned(), String::new());
        assert_eq!(
            title(Act::Tell { about, text }),
            "To the subagent: look again"
        );
    }

    #[test]
    fn a_summary_counts_by_kind() {
        let step = |act: Act| Item {
            id: String::new(),
            at: 0,
            end: None,
            over: false,
            body: Body::Step(Step::new(act)),
        };
        let edit = || Act::Edit { path: "a".into() };
        let write = Act::Write { path: "b".into() };
        let read = Act::Read { path: "a".into() };
        let what = || "x".to_owned();
        let web = Act::Web { what: what() };
        let place = what();
        let search = Act::Search {
            what: what(),
            place,
        };
        let items = [edit(), write, read, web, search, Act::Tasks, edit()].map(step);
        assert_eq!(summary(items.iter()), "3 edits, 1 file read, 2 searches");
        assert_eq!(summary([].iter()), "Thinking");
        let mut failed = step(Act::Tasks);
        if let Body::Step(action) = &mut failed.body {
            action.state = StepState::Failed;
        }
        assert_eq!(summary([failed].iter()), "1 action");
    }

    #[test]
    fn a_used_up_limit_says_whose_it_is_and_when_it_is_back() {
        let local = |day, hour| {
            let dt = jiff::civil::date(2026, 12, day).at(hour, 5, 0, 0);
            let t = dt.to_zoned_datetime(jiff::tz::TimeZone::system()).unwrap();
            u64::try_from(t.timestamp().as_millisecond()).unwrap()
        };
        let of = |until, text: &str| {
            let why = Why::Limit { until };
            let text = text.to_owned();
            problem(&Problem { why, text }, "Codex", local(22, 12))
        };
        let words = "The limit of Codex is used up.";
        assert_eq!(of(None, ""), words);
        assert_eq!(
            of(Some(local(22, 14)), "x"),
            format!("{words} It resets at 14:05.")
        );
        assert_eq!(
            of(Some(local(23, 14)), "x"),
            format!("{words} It resets on 23 Dec at 14:05.")
        );
        assert_eq!(of(Some(local(22, 10)), "x"), words);
        assert_eq!(of(Some(u64::MAX), "x"), words);
        assert_eq!(of(None, "Ask your admin"), words);
    }

    #[test]
    fn acp_configuration_errors_name_the_fix_in_both_languages() {
        for russian in [false, true] {
            crate::lang::using(russian, || {
                let action = |text: &str, title: String| {
                    let failure = Problem {
                        why: Why::Other,
                        text: text.into(),
                    };
                    assert_eq!(problem(&failure, "Shop", 0), title);
                    let (card, reason) = problem_card(&failure, "Shop", 0, true);
                    assert_eq!(card, tr::HOVER_FOR_DETAILS.with(&title));
                    assert_eq!(reason.as_deref(), Some(text));
                };
                action(
                    "Shop 1.9 is too old, at least 1.18 is needed. To update: install shop",
                    tr::AGENT_UPDATE_REQUIRED.with("1.18"),
                );
                action(
                    "Shop 1.9 requires an update to 1.18 or later. install shop",
                    tr::AGENT_UPDATE_REQUIRED.with("1.18"),
                );
                action(
                    "Shop doesn't know the model small. Choose another one.",
                    tr::AGENT_UNKNOWN_MODEL.with("small"),
                );
                action("Shop has no mode plan", tr::AGENT_UNKNOWN_MODE.with("plan"));
                assert!(acp_action("Shop has no mode one\ntwo").is_none());
                assert!(acp_action("Shop is too old, at least random text is needed.").is_none());
            });
        }
    }

    #[test]
    fn exit_logs_folder_errors_and_retry_reasons_stay_out_of_translated_labels() {
        for russian in [false, true] {
            crate::lang::using(russian, || {
                let exit = |text| {
                    problem_card(
                        &Problem {
                            why: Why::Gone,
                            text,
                        },
                        "Shop",
                        0,
                        false,
                    )
                };
                let label = format!("Shop {}", tr::HAS_EXITED.get());
                assert_eq!(
                    exit("bad path".into()),
                    (format!("{label} – bad path"), None)
                );
                for diagnostic in ["detail\n".repeat(12), "x".repeat(900)] {
                    let (message, why) = exit(diagnostic.clone());
                    assert_eq!(message, tr::HOVER_FOR_DETAILS.with(&label));
                    assert_eq!(why, Some(detail(diagnostic.trim())));
                }
                let folder = Problem {
                    why: Why::Other,
                    text: "Cannot open the folder /shop: permission denied".into(),
                };
                assert_eq!(problem(&folder, "Shop", 0), tr::FOLDER_UNAVAILABLE.get());
                assert_eq!(problem_card(&folder, "Shop", 0, true).1, Some(folder.text));
                let retry = Hold::Retry {
                    why: RetryWhy::Words("detail\n".repeat(12)),
                    detail: None,
                    count: Some(2),
                    max: Some(8),
                    until: None,
                };
                let message = hold(&retry, 0);
                assert!(message.starts_with(tr::REQUEST_FAILED.get()));
                assert!(message.contains(tr::ATTEMPT.get()) && !message.contains("detail"));
            });
        }
    }

    #[test]
    fn provider_errors_are_details_and_have_a_bounded_desktop_tooltip() {
        for russian in [false, true] {
            crate::lang::using(russian, || {
                let failure = Problem {
                    why: Why::Other,
                    text: "  provider unavailable ".into(),
                };
                assert_eq!(
                    problem(&failure, "Shop", 0),
                    tr::TURN_ENDED_WITH_ERROR.with("Shop")
                );
                for starting in [false, true] {
                    let (label, reason) = problem_card(&failure, "Shop", 0, starting);
                    let prefix = if starting {
                        &tr::COULD_NOT_START_AGENT
                    } else {
                        &tr::TURN_ENDED_WITH_ERROR
                    };
                    assert_eq!(label, tr::HOVER_FOR_DETAILS.with(&prefix.with("Shop")));
                    assert!(!label.contains("provider unavailable"));
                    assert_eq!(reason.as_deref(), Some("provider unavailable"));
                }
                let failed = |words: &str| {
                    problem_card(
                        &Problem {
                            why: Why::Other,
                            text: words.into(),
                        },
                        "Shop",
                        0,
                        false,
                    )
                };
                assert_eq!(
                    failed("The agent didn't answer"),
                    (tr::AGENT_DIDNT_ANSWER.get().into(), None)
                );
                let (_, detail) = failed(&"shop\n".repeat(90));
                let detail = detail.unwrap();
                assert_eq!(detail.lines().count(), 8);
                assert!(detail.ends_with('…'));
                let (_, detail) = failed(&"🍵".repeat(900));
                assert_eq!(detail.unwrap().chars().count(), 801);
                assert_eq!(
                    failed("Shop cannot ask before every change. Choose another access mode."),
                    (tr::AGENT_CANNOT_ASK.with("Shop"), None)
                );
            });
        }
    }

    #[test]
    fn login_names_the_agent_that_asked_and_uses_the_installed_command() {
        let prompt = |agent: &str, name: &str, command: &str, interactive| {
            let why = Why::SignIn {
                agent: agent.into(),
                name: name.into(),
                command: command.into(),
                interactive,
            };
            problem(
                &Problem {
                    why,
                    text: String::new(),
                },
                "Claude Code",
                0,
            )
        };
        assert_eq!(
            prompt("codex", "Codex", "other", true),
            "Codex has logged out. Open a terminal and run codex login"
        );
        assert_eq!(
            prompt("shop", "Shop", "shop", true),
            "Shop isn't logged in. Open a terminal and run shop, it will offer to log in"
        );
        assert_eq!(
            prompt("site", "Site", "site auth", false),
            "Site isn't logged in. Open a terminal and run site auth"
        );
    }

    #[test]
    fn the_cli_names_aliases_and_can_leave_a_name_empty() {
        for (id, name, want) in [
            ("opus", "Opus 5.6", "Opus 5.6"),
            ("opus", "Opus 6", "Opus 6"),
            ("claude-haiku-4-5-20260101", "", "Haiku 4.5"),
            ("gpt-5", "GPT-5", "5"),
        ] {
            assert_eq!(
                model_label(&talk::Model {
                    id: id.into(),
                    name: name.into(),
                    ..Default::default()
                }),
                want
            );
        }
        let off = note(&Note::FastOff {
            why: FastOff::NoCredits,
        });
        assert!(off.contains("claude.ai") && off.contains("Settings → Usage"));
    }

    #[test]
    fn a_model_has_a_readable_name() {
        for (id, name) in [
            ("claude-opus-5-6[1m]", "Opus 5.6"),
            ("claude-haiku-4-5-20260101", "Haiku 4.5"),
            ("claude-sonnet-5", "Sonnet 5"),
            ("gpt-5.6-codex", "5.6-codex"),
            ("big", "big"),
        ] {
            assert_eq!(model(id), name);
        }
    }

    #[test]
    fn what_holds_an_answer_up_counts_down() {
        let retry = Hold::Retry {
            detail: None,
            why: RetryWhy::Overloaded,
            count: Some(2),
            max: Some(10),
            until: Some(5_000),
        };
        assert_eq!(
            hold(&retry, 2_000),
            "The server is overloaded. Attempt 2 of 10 in 3s"
        );
        assert_eq!(
            hold(&retry, 4_999),
            "The server is overloaded. Attempt 2 of 10 in 1s"
        );
        assert_eq!(
            hold(&retry, 5_000),
            "The server is overloaded. Attempt 2 of 10"
        );
        let offline = Hold::Retry {
            detail: None,
            why: RetryWhy::Offline,
            count: None,
            max: None,
            until: None,
        };
        assert_eq!(hold(&offline, 0), "No connection. Trying again");
    }
}
