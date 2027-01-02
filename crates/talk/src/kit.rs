//! Commands a single invocation of kit can send to the engine.
use serde::{Deserialize, Serialize};

mod reports;
pub use reports::{REPORT_LIMIT, pack_reports};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Kit {
    Threads,
    Secret(crate::secrets::Form),
    Show {
        path: String,
        line: Option<u32>,
        more: bool,
    },
    Transfer {
        agent: String,
        mode: Mode,
        text: String,
        worktree: bool,
        copy: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pick: Option<Box<Pick>>,
    },
    Find(String),
    Read {
        target: String,
        slice: Slice,
    },
    New(Box<StartThread>),
    /// Only the calling child can supply data for its own current task.
    Output(String),
    Send {
        target: String,
        text: String,
        confirmed: bool,
    },
    Stop {
        target: String,
        confirmed: bool,
    },
    Close {
        target: String,
        confirmed: bool,
    },
    Projects,
    Project {
        name: String,
        remove: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Slice {
    Turns(usize),
    All,
    Answer,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StartThread {
    #[serde(default)]
    pub settings: Option<crate::Settings>,
    #[serde(default)]
    pub files: Vec<String>,
    pub text: String,
    pub title: Option<String>,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub project: Option<String>,
    pub report: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    pub handoff: bool,
    pub worktree: bool,
    pub from: Option<String>,
}

/// A user-selected boundary, independent of list offsets and paging.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Through {
    pub id: String,
    pub at: crate::Time,
}

impl Through {
    pub fn matches(&self, item: &crate::Item) -> bool {
        self.id == item.id
            && self.at == item.at
            && matches!(item.body, crate::Body::User(_) | crate::Body::Text { .. })
    }
}

/// Options chosen in the window for this destination only.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pick {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub speed: Option<String>,
    pub through: Option<Through>,
}

pub fn can_branch(row: &crate::wire::Row) -> bool {
    !row.reading
        && row.title != crate::Title::None
        && row.live.is_none()
        && row.terminal.is_none()
        && !crate::snapshot::is_view(&row.chat)
}

/// Where the work goes and who prepares the instructions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Latest,
    Full,
    Ask,
    Task,
    Independent,
}

impl Mode {
    pub fn direct(self) -> bool {
        matches!(self, Self::Latest | Self::Full)
    }
    pub fn task(self) -> bool {
        matches!(self, Self::Task | Self::Independent)
    }
    pub fn allowed(self, row: &crate::wire::Row, branch: bool) -> bool {
        if branch {
            self.direct() && can_branch(row)
        } else {
            self.offered(row)
        }
    }
    pub fn offered(self, row: &crate::wire::Row) -> bool {
        if crate::snapshot::is_view(&row.chat) || row.reading || row.title == crate::Title::None {
            return false;
        }
        if row.terminal.is_some() || row.live.is_some() {
            return self.direct() && row.session.is_some() && row.status == crate::Status::Idle;
        }
        if self.task() {
            row.parent.is_none()
        } else {
            row.status == crate::Status::Idle
        }
    }
}

/// The envelope is presentation data only. The engine checks permissions
/// against the caller's recorded relationship, never against these words.
#[derive(Debug)]
pub struct Letter<'a> {
    pub kind: &'a str,
    pub chat: &'a str,
    pub agent: &'a str,
    pub title: &'a str,
    pub project: &'a str,
    pub broken: bool,
    pub next: Option<&'a str>,
    pub text: &'a str,
    /// Only a report group has children. Their visible text is also safe to
    /// copy as a single plain message without exposing the transport header.
    pub reports: Vec<Letter<'a>>,
}

impl<'a> Letter<'a> {
    pub fn parse(words: &'a str) -> Option<Self> {
        let (header, rest) = words.strip_prefix("<thread ")?.split_once(">\n")?;
        let mut header = header;
        let mut take = |name: &str| {
            let pair = header
                .strip_prefix(name)?
                .strip_prefix("=\"")?
                .split_once('"')?;
            header = pair.1;
            Some(pair.0)
        };
        let kind = take("kind")?;
        if !matches!(
            kind,
            "start" | "task" | "handoff" | "report" | "reports" | "reply" | "message"
        ) {
            return None;
        }
        let chat = take(" id")?;
        let agent = take(" agent")?;
        let title = take(" title")?;
        let project = take(" project")?;
        let parts = if kind == "reports" {
            Some(take(" parts")?)
        } else {
            None
        };
        let next = if matches!(kind, "start" | "handoff") {
            take(" next")
        } else {
            None
        };
        let broken = match header {
            "" | " end=\"ok\"" => false,
            " end=\"error\"" => true,
            _ => return None,
        };
        if chat.is_empty() || agent.is_empty() || chat.contains(char::is_whitespace) {
            return None;
        }
        let (text, note) = rest
            .strip_suffix("</note>\n</thread>")?
            .rsplit_once("\n<note>")?;
        if note.contains("</note>") || text.is_empty() {
            return None;
        }
        let reports = match parts {
            Some(parts) => reports::unpack(parts, text, broken)?,
            None => Vec::new(),
        };
        Some(Self {
            kind,
            chat,
            agent,
            title,
            project,
            broken,
            next,
            text,
            reports,
        })
    }

    pub fn visible(words: &'a str) -> &'a str {
        Self::parse(words).map_or(words, |l| l.text)
    }

    /// The next instruction can be shortened for the header. Never use
    /// that preview in a draft or when copying the message.
    pub fn opening(words: &'a str) -> &'a str {
        Self::parse(words).map_or(words, |l| {
            l.next.filter(|s| !s.is_empty()).unwrap_or(l.text)
        })
    }

    pub fn expanded(&self) -> bool {
        self.next.is_none() && matches!(self.kind, "start" | "task" | "handoff")
    }
}
