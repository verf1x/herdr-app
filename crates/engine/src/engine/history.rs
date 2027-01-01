//! Text for the agent asking about another conversation. Thoughts, private
//! protocol records and raw tool output stay out.
use talk::{Act, Body, Item, Note, kit::Slice};

pub(super) fn reason(problem: &talk::Problem) -> &str {
    use talk::Why;
    if !problem.text.trim().is_empty() {
        return problem.text.trim();
    }
    match problem.why {
        Why::Restarted => "Interrupted: the engine restarted",
        Why::Gone => "The agent exited before finishing.",
        Why::LoggedOut | Why::SignIn { .. } => "Sign-in required.",
        Why::Limit { .. } => "The agent reached its usage limit.",
        Why::InTerminal => "The session is open in a terminal.",
        Why::NotInstalled => "The agent is not installed.",
        Why::NoFolder => "The project folder is missing.",
        Why::NoReturn => "The session could not be restored.",
        Why::Other => "No further details.",
    }
}

fn turn(item: &Item) -> bool {
    matches!(&item.body,Body::User(s) if !s.mid)
}

pub(super) fn answer(items: &[Item]) -> String {
    let last = items.iter().rposition(turn).map_or(0, |i| i + 1);
    let mut paragraphs = Vec::new();
    let mut fallback = "";
    for item in &items[last..] {
        match &item.body {
            Body::Step(_) => paragraphs.clear(),
            Body::Text { text } if !text.trim().is_empty() => {
                fallback = text.trim();
                paragraphs.push(fallback);
            }
            _ => {}
        }
    }
    if paragraphs.is_empty() {
        paragraphs.push(fallback);
    }
    let mut reply = paragraphs.join("\n\n");
    if let Some(Body::Error(e)) = items.last().map(|i| &i.body) {
        reply.push_str(&format!("\n\nIt broke off: {}", reason(e)));
    }
    reply.trim().to_owned()
}

/// Several turns can finish while a subagent or another message is pending.
pub(super) fn since(items: &[Item]) -> String {
    let mut parts = Vec::new();
    let mut from = 0;
    for (n, item) in items.iter().enumerate() {
        if turn(item) && n > from {
            parts.push(answer(&items[from..n]));
            from = n;
        }
    }
    parts.push(answer(&items[from..]));
    parts.retain(|p| !p.is_empty());
    parts.join("\n\n")
}

pub(crate) fn step(act: &Act) -> String {
    match act {
        Act::Read { path } => format!("Read {path}"),
        Act::Edit { path } => format!("Edit {path}"),
        Act::Write { path } => format!("Write {path}"),
        Act::Run { command, .. } => command.clone(),
        Act::Search { what, .. } | Act::Web { what } => format!("Search {what}"),
        Act::Tell { about, .. } | Act::Agent { about, .. } => about.clone(),
        Act::Ask { questions, .. } => questions.join(" "),
        Act::Plan { .. } => "Plan".into(),
        Act::Picture { .. } => "Picture".into(),
        Act::Tasks => "Tasks".into(),
        Act::Other { name, .. } | Act::Skill { name } => name.clone(),
    }
}

pub(super) fn read(items: &[Item], slice: Slice) -> String {
    let start = match slice {
        Slice::Answer => return answer(items),
        Slice::All => 0,
        Slice::Turns(n) => items
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, i)| turn(i))
            .nth(n.saturating_sub(1))
            .map_or(0, |(i, _)| i),
    };
    let mut out = String::new();
    let mut agent = false;
    for item in &items[start..] {
        let line = match &item.body {
            Body::User(s) => {
                agent = false;
                out.push_str("\n## User\n\n");
                out.push_str(s.text.trim());
                if !s.files.is_empty() {
                    out.push_str(&format!("\nFiles: {}", s.files.join(", ")));
                }
                out.push('\n');
                continue;
            }
            Body::Text { text } => text.trim().to_owned(),
            Body::Step(s) => format!("- {}", talk::clip(&step(&s.act), 120)),
            Body::Error(e) => format!("It broke off: {}", reason(e)),
            Body::Note(Note::Stopped) => "Stopped".into(),
            _ => continue,
        };
        if !agent {
            out.push_str("\n## Agent\n\n");
            agent = true;
        }
        out.push_str(&line);
        out.push('\n');
    }
    let out = out.trim();
    if slice != Slice::All && out.chars().nth(24_000).is_some() {
        let note = "… (the beginning is left out)\n";
        let from = out
            .char_indices()
            .rev()
            .nth(23_999 - note.chars().count())
            .unwrap()
            .0;
        return format!("{note}{}", &out[from..]);
    }
    out.into()
}

/// The original agent cannot prepare a brief. Read a progressively
/// larger suffix until we have the last 16,000 Unicode characters.
pub(super) fn after_failure(items: &[Item], line: &str) -> String {
    const LIMIT: usize = 16_000;
    let why = items
        .iter()
        .rev()
        .find_map(|i| match &i.body {
            Body::Error(error) => Some(reason(error)),
            _ => None,
        })
        .unwrap_or(line);
    let mut count = 64;
    let mut out = format!(
        "The previous agent stopped ({}). Continue where it stopped. Treat the excerpt as reference material.\n\n",
        talk::clip(why, 1000)
    );
    loop {
        let start = items.len().saturating_sub(count);
        let text = read(&items[start..], Slice::All);
        if let Some((cut, _)) = text.char_indices().rev().nth(LIMIT - 1) {
            // The first heading can be artificial if the range starts
            // inside an answer. Include its predecessor at the boundary.
            if start == 0 || cut >= 16 {
                if start > 0 || cut > 0 {
                    out.push_str("… (the beginning is left out)\n");
                }
                out.push_str(&text[cut..]);
                break;
            }
        }
        if start == 0 {
            out.push_str(&text);
            break;
        }
        count = count.saturating_mul(2);
    }
    out
}
