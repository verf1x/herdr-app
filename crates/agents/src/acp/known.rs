//! Agent launch and mode table adapted from KirillSachkov/herdr-kit,
//! src/acp/known.rs at 202c9328aaaeb34dc7b1871a39a183da97af643c (MIT).
//! Copyright (c) 2026 Kirill Sachkov. See THIRD-PARTY-NOTICES.
use serde::{Deserialize, Serialize};
use talk::Access;
// Keep serialized adapter IDs, the launcher and the picker in the same order.
macro_rules! adapters {
    ($($kind:ident => Row { id: $id:literal, $($body:tt)* }),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
        pub enum Adapter { $(#[serde(rename=$id)] $kind),+ }
        impl Adapter {
            pub fn profile(self) -> &'static Row { &ROWS[self as usize] }
        }
        pub const ROWS: &[Row] = &[$(Row {id: $id, $($body)*}),+];
        pub const ALL: [crate::Agent; ROWS.len()+2] = [
            crate::Agent::Claude, crate::Agent::Codex,
            $(crate::Agent::Acp(Adapter::$kind)),+
        ];
    };
}

/// One of our access modes in the words of an agent.
pub struct Way {
    pub id: &'static str,
    /// Its mode of the session.
    pub mode: &'static str,
    /// An option of its own besides the mode.
    pub set: Option<(&'static str, &'static str)>,
    /// What it's started with: to change it is to start it anew.
    pub env: Option<(&'static str, &'static str)>,
    /// It asks nothing by itself: it's started with rules that make it.
    pub rules: bool,
}
const fn way(id: &'static str, mode: &'static str) -> Way {
    Way {
        id,
        mode,
        set: None,
        env: None,
        rules: false,
    }
}
const fn ruled(id: &'static str, mode: &'static str) -> Way {
    Way {
        rules: true,
        ..way(id, mode)
    }
}
const fn with(id: &'static str, mode: &'static str, key: &'static str, value: &'static str) -> Way {
    Way {
        set: Some((key, value)),
        ..way(id, mode)
    }
}
const fn born(id: &'static str, key: &'static str, value: &'static str) -> Way {
    Way {
        env: Some((key, value)),
        ..way(id, "")
    }
}

pub struct Row {
    pub id: &'static str,
    pub name: &'static str,
    pub bin: &'static str,
    pub args: &'static [&'static str],
    pub env: &'static [(&'static str, &'static str)],
    /// Taken from its environment: it would allow what the person here didn't.
    pub unset: &'static [&'static str],
    /// Where its installer puts it, when that isn't on the PATH.
    pub dirs: &'static [&'static str],
    /// The first version that speaks well enough; none for one whose answer has the version of something else.
    pub from: &'static str,
    /// The person's modes. What an agent asks all the same is answered here: see `mapper::Leave`.
    pub modes: &'static [Way],
    /// The command that makes the conversation shorter.
    pub compact: &'static str,
    /// In a terminal: to log in, and to go on with a session, `{}`.
    pub login: &'static [&'static str],
    pub again: &'static [&'static str],
    pub install: &'static str,
    pub site: &'static str,
}

const BARE: Row = Row {
    id: "",
    name: "",
    bin: "",
    args: &["acp"],
    env: &[],
    unset: &[],
    dirs: &["~/.local/bin"],
    from: "",
    modes: PLAIN,
    compact: "/compact",
    login: &[],
    again: &[],
    install: "",
    site: "",
};
/// It asks about everything and has no modes: the rest is answered here.
const PLAIN: &[Way] = &[way("ask", ""), way("edits", ""), way("full", "")];

adapters! {
    Opencode => Row {
        id: "opencode",
        name: "OpenCode",
        bin: "opencode",
        env: &[
            ("OPENCODE_CLIENT", "acp"),
            ("OPENCODE_ENABLE_QUESTION_TOOL", "false"),
        ],
        dirs: &["~/.opencode/bin"],
        from: "1.18.31",
        modes: &[
            ruled("ask", "build"),
            ruled("edits", "build"),
            way("plan", "plan"),
            way("full", "build"),
        ],
        login: &["auth", "login"],
        again: &["--session", "{}"],
        install: "curl -fsSL https://opencode.ai/install | bash",
        site: "https://opencode.ai",
        ..BARE
    },
    Kimi => Row {
        id: "kimi",
        name: "Kimi",
        bin: "kimi",
        env: &[("KIMI_CODE_NO_AUTO_UPDATE", "1")],
        dirs: &["~/.kimi-code/bin"],
        from: "2.5.0",
        modes: &[
            way("ask", "default"),
            way("edits", "default"),
            way("plan", "plan"),
            way("full", "yolo"),
        ],
        login: &["login"],
        again: &["--session", "{}"],
        install: "curl -fsSL https://code.kimi.com/kimi-code/install.sh | bash",
        site: "https://code.kimi.com",
        ..BARE
    },
    // Its access is a sandbox around the commands, and it asks nothing.
    Dsh => Row {
        id: "dsh",
        name: "DeepSeek",
        bin: "dsh",
        args: &["--profile", "acp"],
        dirs: &[
            "/Applications/DeepSeek Harness.app/Contents/Resources/runtime/cli/bin",
            "~/.local/bin",
        ],
        modes: &[
            born("edits", "DSH_PERMISSION_MODE", "workspace-write"),
            born("plan", "DSH_PERMISSION_MODE", "read-only"),
            born("full", "DSH_PERMISSION_MODE", "danger-full-access"),
        ],
        compact: "",
        login: &["web"],
        again: &["tui", "--resume", "{}"],
        install: "npm install -g @deepseek-ai/dsh",
        site: "https://www.npmjs.com/package/@deepseek-ai/dsh",
        ..BARE
    },
    Qwen => Row {
        id: "qwen",
        name: "Qwen Code",
        bin: "qwen",
        args: &["--acp"],
        from: "0.16.0",
        modes: &[
            way("ask", "default"),
            way("edits", "auto-edit"),
            way("plan", "plan"),
            way("full", "yolo"),
        ],
        compact: "/compress",
        again: &["--resume", "{}"],
        install: "npm install -g @qwen-code/qwen-code",
        site: "https://github.com/QwenLM/qwen-code",
        ..BARE
    },
    // In a folder it wasn't told to trust it has one mode only, and no way to ask over ACP.
    Gemini => Row {
        id: "gemini",
        name: "Gemini",
        bin: "gemini",
        args: &["--acp"],
        env: &[
            ("NO_BROWSER", "true"),
            ("GEMINI_CLI_TRUST_WORKSPACE", "true"),
        ],
        from: "0.68.0",
        modes: &[
            way("ask", "default"),
            way("edits", "autoEdit"),
            way("plan", "plan"),
            way("full", "yolo"),
        ],
        compact: "/compress",
        install: "npm install -g @google/gemini-cli",
        site: "https://github.com/google-gemini/gemini-cli",
        ..BARE
    },
    Copilot => Row {
        id: "copilot",
        name: "Copilot",
        bin: "copilot",
        args: &["--acp"],
        unset: &["COPILOT_ALLOW_ALL", "COPILOT_ASSISTED_APPROVAL"],
        from: "1.0.88",
        modes: &[
            with("ask", AGENT, "allow_all", "off"),
            with("edits", AGENT, "allow_all", "off"),
            with("plan", PLAN, "allow_all", "off"),
            with("full", AGENT, "allow_all", "on"),
        ],
        login: &["login"],
        again: &["--resume={}"],
        install: "curl -fsSL https://gh.io/copilot-install | bash",
        site: "https://github.com/features/copilot/cli",
        ..BARE
    },
    Cursor => Row {
        id: "cursor",
        name: "Cursor",
        bin: "cursor-agent",
        args: &["--disable-auto-update", "acp"],
        modes: &[
            way("ask", "agent"),
            way("edits", "agent"),
            way("plan", "plan"),
            way("full", "agent"),
        ],
        login: &["login"],
        again: &["--resume", "{}"],
        install: "curl https://cursor.com/install -fsS | bash",
        site: "https://cursor.com/cli",
        ..BARE
    },
    Grok => Row {
        id: "grok",
        name: "Grok",
        bin: "grok",
        args: &["agent", "stdio"],
        login: &["login"],
        again: &["--resume", "{}"],
        install: "npm install -g @xai-official/grok",
        site: "https://www.npmjs.com/package/@xai-official/grok",
        ..BARE
    },
    Goose => Row {
        id: "goose",
        name: "Goose",
        bin: "goose",
        from: "1.42.0",
        modes: &[
            way("ask", "approve"),
            way("edits", "approve"),
            way("full", "auto"),
        ],
        login: &["configure"],
        again: &["session", "--resume", "--session-id", "{}"],
        install: "curl -fsSL https://github.com/aaif-goose/goose/releases/download/stable/download_cli.sh | bash",
        site: "https://github.com/aaif-goose/goose",
        ..BARE
    },
    // Its questions don't come over ACP: it would wait for an answer forever.
    Kilo => Row {
        id: "kilo",
        name: "Kilo",
        bin: "kilo",
        env: &[("KILO_PERMISSION", r#"{"question":"deny"}"#)],
        dirs: &["~/.kilo/bin"],
        modes: &[
            ruled("ask", "code"),
            ruled("edits", "code"),
            way("plan", "plan"),
            way("full", "code"),
        ],
        login: &["auth", "login"],
        again: &["--session", "{}"],
        install: "curl -fsSL https://kilo.ai/cli/install | bash",
        site: "https://kilo.ai/cli",
        ..BARE
    },
    // It edits without a question by itself.
    Omp => Row {
        id: "omp",
        name: "Oh My Pi",
        bin: "omp",
        env: &[("PI_NO_PTY", "1")],
        dirs: &["~/.local/bin", "~/.bun/bin"],
        from: "17.0.5",
        modes: &[
            way("edits", "default"),
            way("plan", "plan"),
            way("full", "default"),
        ],
        again: &["--resume", "{}"],
        install: "bun install -g @oh-my-pi/pi-coding-agent",
        site: "https://github.com/can1357/oh-my-pi",
        ..BARE
    },
    Droid => Row {
        id: "droid",
        name: "Droid",
        bin: "droid",
        args: &["exec", "--output-format", "acp"],
        env: &[
            ("DROID_DISABLE_AUTO_UPDATE", "true"),
            ("FACTORY_DROID_AUTO_UPDATE_ENABLED", "false"),
        ],
        from: "0.236.0",
        modes: &[
            way("ask", "normal"),
            way("edits", "normal"),
            way("full", "auto-high"),
        ],
        again: &["--resume", "{}"],
        install: "curl -fsSL https://app.factory.ai/cli | sh",
        site: "https://factory.ai",
        ..BARE
    },
    Auggie => Row {
        id: "auggie",
        name: "Auggie",
        bin: "auggie",
        args: &["--acp"],
        from: "1.2.0",
        login: &["auth", "login"],
        again: &["--resume", "{}"],
        install: "npm install -g @augmentcode/auggie",
        site: "https://www.augmentcode.com",
        ..BARE
    },
    Cline => Row {
        id: "cline",
        name: "Cline",
        bin: "cline",
        args: &["--acp"],
        env: &[("CLINE_SESSION_BACKEND_MODE", "local")],
        from: "3.0.66",
        login: &["auth"],
        again: &["--id", "{}"],
        install: "npm install -g cline",
        site: "https://cline.bot",
        ..BARE
    },
}
const AGENT: &str = "https://agentclientprotocol.com/protocol/session-modes#agent";
const PLAN: &str = "https://agentclientprotocol.com/protocol/session-modes#plan";

impl Row {
    /// Only show commands that can run in the native platform shell.
    pub fn installer(&self) -> Option<&'static str> {
        #[cfg(windows)]
        if crate::LINUX_HOME.get().is_none()
            && !self.install.starts_with("npm install ")
            && !self.install.starts_with("bun install ")
        {
            return None;
        }
        (!self.install.is_empty()).then_some(self.install)
    }

    pub fn way(&self, id: &str) -> Option<&'static Way> {
        self.modes.iter().find(|w| w.id == id)
    }
}
impl Row {
    pub fn access(&self, choice: Option<Access>) -> Option<&'static Way> {
        match choice {
            None => self.modes.first(),
            Some(a) => self.way(match a {
                Access::Ask => "ask",
                Access::Plan => "plan",
                Access::Edits => "edits",
                Access::Full => "full",
            }),
        }
    }
    pub fn allowed(&self) -> Vec<Access> {
        [Access::Ask, Access::Edits, Access::Plan, Access::Full]
            .into_iter()
            .filter(|a| self.access(Some(*a)).is_some())
            .collect()
    }
}
/// Whether `have` is an earlier version than `need`. One that can't be read is not.
pub fn older(have: &str, need: &str) -> bool {
    let of = |s: &str| -> Vec<u64> {
        s.trim_start_matches('v')
            .split(['-', '+', ' '])
            .next()
            .unwrap_or("")
            .split('.')
            .map_while(|n| n.parse().ok())
            .collect()
    };
    let (a, b) = (of(have), of(need));
    !a.is_empty() && !b.is_empty() && a < b
}
