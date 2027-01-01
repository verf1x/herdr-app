//! The keys: which command each does on this system, how it is called there,
//! and what the person has changed. The table is herdr-kit's.

use crate::over;
use crate::shell::*;
use feed::lang::book as tr;
use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate};
use indexmap::IndexMap;
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;

const MAC: bool = cfg!(target_os = "macos");

pub struct Command {
    pub id: &'static str,
    /// Its keys on a Mac, and on the other systems, where a plain Ctrl with a
    /// letter belongs to the program in a terminal and so has a second one. The
    /// first is the one that is told of.
    mac: &'static [&'static str],
    others: &'static [&'static str],
    pub(super) act: Box<dyn Action>,
}

pub fn commands() -> Vec<Command> {
    let command = |id, mac, others, act: &dyn Action| Command {
        id,
        mac,
        others,
        act: act.boxed_clone(),
    };
    let mut all = vec![
        command(
            "new",
            &["cmd-n"],
            &["ctrl-shift-n", "ctrl-n"],
            &NewThread as &dyn Action,
        ),
        command("palette", &["cmd-shift-p"], &["ctrl-shift-p"], &Palette),
        command("find", &["cmd-k"], &["ctrl-shift-k", "ctrl-k"], &Find),
        command("seek", &["cmd-f"], &["ctrl-shift-f", "ctrl-f"], &Seek),
        command("prompts", &["cmd-shift-h"], &["ctrl-shift-h"], &Prompts),
        command("recall-prompts", &[], &[], &RecallPrompts),
        command("insert-reference", &[], &[], &InsertReference),
        command("share-text", &[], &[], &ShareText),
        command("park-draft", &[], &[], &ParkDraft),
        command("close", &["cmd-w"], &["ctrl-shift-w", "ctrl-w"], &CloseTop),
        command(
            "close-thread",
            &["cmd-shift-backspace"],
            &["ctrl-shift-backspace"],
            &CloseThread,
        ),
        command("reopen", &["cmd-shift-t"], &["alt-shift-t"], &ReopenThread),
        command("rename", &["f2"], &["f2"], &RenameThread),
        // With Shift a key may come as the sign it types.
        command(
            "below",
            &["cmd-alt-down"],
            &["alt-down"],
            &ConsoleKey::Below,
        ),
        command("above", &["cmd-alt-up"], &["alt-up"], &ConsoleKey::Above),
        command(
            "down",
            &["ctrl-tab", "cmd-]", "cmd-shift-]", "cmd-}"],
            &["ctrl-tab", "ctrl-pagedown", "alt-]"],
            &NextThread,
        ),
        command(
            "up",
            &["ctrl-shift-tab", "cmd-[", "cmd-shift-[", "cmd-{"],
            &["ctrl-shift-tab", "ctrl-pageup", "alt-["],
            &PreviousThread,
        ),
        command("needs", &["cmd-shift-u"], &["ctrl-shift-a"], &NeedsYou),
        command("inbox", &["cmd-shift-l"], &["ctrl-shift-l"], &Inbox),
        command("resume-interrupted", &[], &[], &ResumeInterrupted),
        command("beside", &[], &[], &PreviousBeside),
        command("other-thread", &["f6"], &["f6"], &FocusOther),
        command("single-thread", &[], &[], &SingleThread),
        command("list", &["cmd-b"], &["ctrl-shift-b", "ctrl-b"], &ToggleList),
        command("changes", &["cmd-shift-g"], &["ctrl-shift-g"], &TurnChanges),
        command(
            "terminal",
            &["cmd-t"],
            &["ctrl-shift-t", "ctrl-t"],
            &NewTerminal,
        ),
        command(
            "side",
            &["cmd-j"],
            &["ctrl-shift-j", "ctrl-j"],
            &crate::Visit("terminal".into()),
        ),
        command(
            "split-right",
            &["cmd-d"],
            &["ctrl-shift-d"],
            &ConsoleKey::SplitRight,
        ),
        command(
            "split-down",
            &["cmd-shift-d"],
            &["alt-shift-d"],
            &ConsoleKey::SplitDown,
        ),
        command(
            "end-pane",
            &["cmd-shift-w"],
            &["ctrl-shift-x"],
            &ConsoleKey::ClosePane,
        ),
        command("files", &["cmd-shift-e"], &["ctrl-shift-e"], &TurnFiles),
        command("file", &["cmd-p"], &["ctrl-shift-o", "ctrl-p"], &FindFile),
        command("save", &["cmd-s"], &["ctrl-s"], &SaveFile),
        command("comment", &["cmd-shift-m"], &["ctrl-shift-m"], &CommentHere),
        command("field", &["cmd-l"], &["ctrl-shift-i", "ctrl-l"], &ToField),
        command(
            "keys",
            &["cmd-/", "cmd-shift-/", "cmd-?"],
            &["ctrl-?", "ctrl-shift-/", "ctrl-shift-?"],
            &ListKeys,
        ),
        // A key for it is the person's to give.
        command("look", &[], &[], &NextLook),
        command("perf", &[], &[], &Measure),
        command(
            "zoom_in",
            &["cmd-=", "cmd-+"],
            &["ctrl-=", "ctrl-+"],
            &Zoom(1),
        ),
        command("zoom_out", &["cmd--"], &["ctrl--"], &Zoom(-1)),
        command("zoom_reset", &["cmd-0"], &["ctrl-0"], &Zoom(0)),
        command("settings", &["cmd-,"], &["ctrl-,"], &AppSettings),
        command("remote-chats", &[], &[], &RemoteChats),
        command("quit", &["cmd-q"], &["ctrl-q"], &Quit),
    ];
    let digits: [(&str, &[&str], &[&str]); 9] = [
        ("go-1", &["cmd-1"], &["ctrl-1"]),
        ("go-2", &["cmd-2"], &["ctrl-2"]),
        ("go-3", &["cmd-3"], &["ctrl-3"]),
        ("go-4", &["cmd-4"], &["ctrl-4"]),
        ("go-5", &["cmd-5"], &["ctrl-5"]),
        ("go-6", &["cmd-6"], &["ctrl-6"]),
        ("go-7", &["cmd-7"], &["ctrl-7"]),
        ("go-8", &["cmd-8"], &["ctrl-8"]),
        ("go-9", &["cmd-9"], &["ctrl-9"]),
    ];
    let digits = digits.into_iter().enumerate();
    all.extend(digits.map(|(n, (id, mac, others))| command(id, mac, others, &Nth(n + 1))));
    all
}

type Mapping = IndexMap<String, Option<String>>;
type Table = BTreeMap<String, Vec<String>>;

fn stroke(mac: bool, key: &str) -> Option<gpui::Keystroke> {
    let os = if mac {
        gpui::OperatingSystem::Mac
    } else if cfg!(windows) {
        gpui::OperatingSystem::Windows
    } else {
        gpui::OperatingSystem::Linux
    };
    gpui::Keystroke::parse_with_os(key, os).ok()
}

fn candidate(key: &gpui::Keystroke) -> Option<String> {
    let m = key.modifiers;
    let function = key
        .key
        .strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n));
    if !(function || m.platform || m.control || m.alt) {
        return None;
    }
    let os = if MAC {
        gpui::OperatingSystem::Mac
    } else if cfg!(windows) {
        gpui::OperatingSystem::Windows
    } else {
        gpui::OperatingSystem::Linux
    };
    normalized(MAC, &key.unparse(os))
}

fn normalized(mac: bool, key: &str) -> Option<String> {
    key.split_whitespace()
        .map(|part| {
            let k = stroke(mac, part)?;
            if !mac && k.modifiers.control && k.modifiers.alt {
                // AltGr is how people type letters on many keyboards.
                return None;
            }
            // Use the same modifier names for comparing profile and native keys.
            Some(if k.key_char.is_none() {
                let mut key = String::new();
                for (active, name) in [
                    (k.modifiers.function, "fn-"),
                    (k.modifiers.platform, "cmd-"),
                    (k.modifiers.control, "ctrl-"),
                    (k.modifiers.alt, "alt-"),
                    (k.modifiers.shift, "shift-"),
                ] {
                    if active {
                        key.push_str(name);
                    }
                }
                key.push_str(&k.key);
                key
            } else {
                part.to_owned()
            })
        })
        .collect::<Option<Vec<_>>>()
        .filter(|v| !v.is_empty())
        .map(|v| v.join(" "))
}

/// The keys of each command. `own`: what the person has written, a command by
/// its key; `null` turns a key off.
fn table(mac: bool, own: &Mapping) -> Table {
    let own: IndexMap<_, _> = own
        .iter()
        .filter_map(|(k, v)| Some((normalized(mac, k)?, v)))
        .collect();
    let mut all = Table::new();
    for command in commands() {
        let keys = if mac { command.mac } else { command.others };
        let keys = keys
            .iter()
            .filter(|k| !normalized(mac, k).is_some_and(|k| own.contains_key(&k)));
        let theirs = own.iter().filter(|o| o.1.as_deref() == Some(command.id));
        // The person's own is the one to tell of.
        let keys = theirs
            .map(|o| o.0.clone())
            .chain(keys.map(|k| k.to_string()));
        all.insert(command.id.to_owned(), keys.collect());
    }
    all
}

// A GPUI app owns one keymap on the UI thread.
struct Active {
    table: Table,
    messages: [Table; 2],
    overrides: Mapping,
}

thread_local! {
    static NOW: std::cell::RefCell<Active> = std::cell::RefCell::new(Active {
        table: table(MAC, &Mapping::new()),
        messages: [false, true].map(|m| message::table(&Mapping::new(), m)),
        overrides: Mapping::new(),
    });
}

/// Global Herdr pane defaults do not supersede a kit key or a deliberate null.
pub fn claimed(key: &str) -> bool {
    let Some(key) = normalized(MAC, key) else {
        return true;
    };
    NOW.with_borrow(|active| {
        active.overrides.contains_key(&key) || active.table.values().flatten().any(|k| k == &key)
    })
}

/// A tab binding in the imported layout can be replaced in native-keys.json.
pub fn tab_key(key: &str, id: &str) -> bool {
    let Some(key) = normalized(MAC, key) else {
        return false;
    };
    NOW.with_borrow(|active| {
        active
            .overrides
            .get(&key)
            .and_then(|v| v.as_deref())
            .and_then(|v| v.strip_prefix("tab-"))
            == Some(id)
    })
}

/// What the person has changed: `{"cmd-y": "new", "cmd-n": null}`.
fn own(file: &Path) -> Mapping {
    let Ok(text) = std::fs::read(file) else {
        return Mapping::new();
    };
    match serde_json::from_slice(&text) {
        Ok(own) => own,
        Err(e) => {
            eprintln!("{}: {e}", file.display());
            Mapping::new()
        }
    }
}

/// Binds them; once for the application. `file`: the person's own keys.
pub fn install(file: Option<&Path>, cx: &mut App) {
    bind(file.map(own).unwrap_or_default(), cx)
}

/// Older Kit profiles installed Mac shortcuts on every OS. Only retire
/// those Kit bindings. The person's disabled keys and other actions stay.
pub(crate) fn platform_keys(keys: &mut serde_json::Value, mac: bool) {
    if mac {
        return;
    }
    for section in ["layout:kit", "mod:kit"] {
        if let Some(bindings) = keys.get_mut(section).and_then(|v| v.as_object_mut()) {
            bindings.retain(|key, action| {
                !key.starts_with("cmd-") || !action.as_str().is_some_and(|s| s.starts_with("kit."))
            });
        }
    }
}

fn herdr(value: &serde_json::Value) -> Mapping {
    let mut keys = Mapping::new();
    let known = commands();
    for (key, cmd) in value["global"].as_object().into_iter().flatten() {
        if let Some(name) = cmd.as_str().and_then(|s| s.strip_prefix("app."))
            && matches!(
                name,
                "zoom_in" | "zoom_out" | "zoom_reset" | "settings" | "palette"
            )
        {
            keys.insert(key.clone(), Some(name.into()));
        } else if cmd.is_null() {
            keys.insert(key.clone(), None);
        }
    }
    for section in ["layout:kit", "mod:kit"] {
        for (key, cmd) in value[section].as_object().into_iter().flatten() {
            if cmd.is_null() {
                keys.insert(key.clone(), None);
                continue;
            }
            let Some(name) = cmd.as_str().and_then(|s| s.strip_prefix("kit.")) else {
                continue;
            };
            let id = match name {
                "end-tab" => "close",
                "archive" => "close-thread",
                "next" => "needs",
                "search" => "find",
                "mode" => "look",
                "write" => "field",
                "sidebar" => "list",
                v => v,
            };
            // The kit writes the ordinary close binding in two sections.
            // A disabled shortcut in either section must stay off.
            if section == "mod:kit" && keys.get(key).is_some_and(Option::is_none) {
                continue;
            }
            if id.starts_with("tab-") || known.iter().any(|c| c.id == id) {
                keys.insert(key.clone(), Some(id.into()));
            }
        }
    }
    keys
}
mod config;
mod editor;
mod live;
mod message;
pub(crate) use config::Keyboard;
pub(crate) use editor::edit;
pub(crate) use message::{MessageKey, custom};

pub(super) fn bind_local(key: &str, action: impl Action, context: &str, cx: &mut App) {
    let gate = KeyBindingContextPredicate::parse(context).expect("a local key context");
    match KeyBinding::load(key, Box::new(action), Some(Rc::new(gate)), false, None, cx) {
        Ok(binding) => cx.bind_keys([binding]),
        Err(e) => eprintln!("the key {key}: {e:?}"),
    }
}

fn bind(own: Mapping, cx: &mut App) {
    let table = table(MAC, &own);
    // A field has some of these for itself: the window comes first.
    for context in ["Desk", "Desk > Input"] {
        let context = KeyBindingContextPredicate::parse(context).expect("a context");
        let context = Rc::new(context);
        for command in commands() {
            for key in &table[command.id] {
                let act = command.act.boxed_clone();
                match KeyBinding::load(key, act, Some(context.clone()), false, None, cx) {
                    Ok(binding) => cx.bind_keys([binding]),
                    Err(e) => eprintln!("the key {key}: {e:?}"),
                }
            }
        }
    }
    let overrides = own
        .into_iter()
        .filter_map(|(k, v)| Some((normalized(MAC, &k)?, v)))
        .collect();
    NOW.set(Active {
        table,
        messages: [false, true].map(|m| message::table(&overrides, m)),
        overrides,
    });
    for (key, action) in [
        (MessageKey::PageUp, ReadChat::PageUp),
        (MessageKey::PageDown, ReadChat::PageDown),
        (MessageKey::First, ReadChat::First),
        (MessageKey::Last, ReadChat::Last),
    ] {
        for chord in key.chords(false) {
            for context in ["EmptyField > Input", "FeedMargins", "Desk"] {
                bind_local(&chord, action, context, cx);
            }
        }
    }
    feed::keys(cx);
    over::keys(cx);
    crate::find::keys(cx);
    crate::seek::keys(cx);
    crate::changes::search_keys(cx);
    crate::composer::keys(cx);
    crate::jot::keys(cx);
    crate::files::keys(cx);
    // The last: a menu lies over all of these, and its keys are its own.
    crate::menu::keys(cx);
    cx.bind_keys([KeyBinding::new("escape", StopTurn, Some("Desk"))]);
}

/// A key as it is written on the keyboard of the system: “⇧⌘T”, “Ctrl+Shift+T”.
fn label(stroke: &str, mac: bool) -> String {
    let at = match stroke.strip_suffix('-') {
        Some(rest) => rest.len(),
        None => stroke.rfind('-').map_or(0, |at| at + 1),
    };
    let (mods, key) = stroke.split_at(at);
    let has = |m: &str| {
        mods.split('-')
            .any(|x| x == m || m == secondary(mac) && x == "secondary")
    };
    let names = match mac {
        true => [("ctrl", "⌃"), ("alt", "⌥"), ("shift", "⇧"), ("cmd", "⌘")],
        false => [
            ("ctrl", "Ctrl"),
            ("alt", "Alt"),
            ("shift", "Shift"),
            ("cmd", "Super"),
        ],
    };
    let key = match key {
        "up" => "↑".into(),
        "down" => "↓".into(),
        "left" => "←".into(),
        "right" => "→".into(),
        "enter" => "↵".into(),
        "escape" => "Esc".into(),
        "tab" => "Tab".into(),
        "home" => "Home".into(),
        "end" => "End".into(),
        "pageup" => "PgUp".into(),
        "pagedown" => "PgDn".into(),
        "space" => "Space".into(),
        "backspace" if mac => "⌫".into(),
        "backspace" => "Backspace".into(),
        // A letter, or F2.
        key => key.to_uppercase(),
    };
    let mods = names.iter().filter(|m| has(m.0)).map(|m| m.1.to_owned());
    let all: Vec<String> = mods.chain([key]).collect();
    all.join(if mac { "" } else { "+" })
}

fn secondary(mac: bool) -> &'static str {
    if mac { "cmd" } else { "ctrl" }
}

/// The names of the keys of a command, the first ones.
fn names(id: &str, most: usize) -> Vec<String> {
    NOW.with_borrow(|active| {
        let keys = |id: &str| active.table.get(id).into_iter().flatten();
        let other = match id {
            "up" => "above",
            "down" => "below",
            _ => "",
        };
        let mut names = Vec::new();
        for key in keys(other).chain(keys(id)) {
            // With Shift the same shortcut can arrive as the symbol it types.
            // Keep the readable form, even if it is the only one bound.
            if let Some(alternate) = match key.as_str() {
                "cmd-}" => Some("cmd-shift-]"),
                "cmd-{" => Some("cmd-shift-["),
                "cmd-shift-/" => Some("cmd-?"),
                "ctrl-shift-/" | "ctrl-shift-?" => Some("ctrl-?"),
                _ => None,
            } && keys(id).any(|k| k == alternate)
            {
                continue;
            }
            let name = plain(key);
            if !names.contains(&name) {
                names.push(name);
            }
            if names.len() == most {
                break;
            }
        }
        names
    })
}

/// The key of a command, empty when it has none.
pub fn hint(id: &str) -> String {
    names(id, 1).pop().unwrap_or_default()
}

/// The words of a tooltip with the key after them.
pub fn tip(words: &str, id: &str) -> String {
    format!("{words}  {}", hint(id)).trim_end().to_owned()
}

/// A key that is no command of the table: Enter, Esc.
pub fn plain(stroke: &str) -> String {
    stroke
        .split_whitespace()
        .map(|k| label(k, MAC))
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn send_key(modified: bool, now: bool) -> &'static str {
    match (modified, now) {
        (false, false) => "enter",
        (true, true) if MAC => "cmd-shift-enter",
        (true, true) => "ctrl-shift-enter",
        _ if MAC => "cmd-enter",
        _ => "ctrl-enter",
    }
}

/// Composer defaults are not commands in the table. Use canonical chords
/// here so a live override (including null) also wins inside an Input.
pub(super) fn message_key_free(key: &str) -> bool {
    NOW.with_borrow(|active| !active.overrides.contains_key(key))
}

pub(super) fn disabled(key: &str) -> bool {
    NOW.with_borrow(|a| a.overrides.get(key).is_some_and(Option::is_none))
}

pub(super) fn send_choice(modified: bool) -> String {
    let key = send_key(modified, false);
    let label = plain(key);
    match MessageKey::Send.hint(modified) {
        Some(active) if active == label => label,
        Some(active) if message_key_free(key) => format!("{active}, {label}"),
        Some(active) => format!("{label} → {active}"),
        None => format!("{label} · {}", tr::KEY_UNBOUND.get()),
    }
}

/// What a command is called and the keys it has.
pub type Named = (String, Vec<String>);

/// Both titles are searchable regardless of the current language.
pub(super) fn titles(id: &str) -> Option<tr::Text> {
    Some(match id {
        "below" | "down" => tr::NEXT_ONE_DOWN,
        "above" | "up" => tr::NEXT_ONE_UP,
        "needs" => tr::NEXT_ONE_THAT_NEEDS_YOU,
        "inbox" => tr::INBOX,
        "resume-interrupted" => tr::RESUME_INTERRUPTED,
        "beside" => tr::PREVIOUS_BESIDE,
        "other-thread" => tr::FOCUS_OTHER,
        "single-thread" => tr::SINGLE_THREAD,
        "find" => tr::FIND_THREAD_OR_PROJECT,
        "new" => tr::NEW_THREAD,
        "close" => tr::CLOSE_THREAD_OR_WHAT_IS_OVER,
        "close-thread" => tr::CLOSE_THREAD_AT_ONCE,
        "reopen" => tr::BRING_BACK_LAST_CLOSED_ONE,
        "rename" => tr::RENAME,
        "field" => tr::GO_TO_MESSAGE_FIELD,
        "seek" => tr::FIND_IN_CHAT,
        "prompts" => tr::FIND_YOUR_MESSAGES,
        "recall-prompts" => tr::INSERT_AN_EARLIER_MESSAGE,
        "insert-reference" => tr::INSERT_REFERENCE,
        "share-text" => tr::SHARE_TEXT,
        "park-draft" => tr::PARK_DRAFT,
        "terminal" => tr::NEW_TERMINAL,
        "side" => tr::TERMINAL_BESIDE_THREAD,
        "split-right" => tr::SPLIT_RIGHT,
        "split-down" => tr::SPLIT_DOWN,
        "end-pane" => tr::CLOSE_PANE,
        "files" => tr::FILES,
        "changes" => tr::CHANGES,
        "file" => tr::FIND_FILE_OR_TEXT,
        "save" => tr::SAVE_FILE,
        "comment" => tr::COMMENT_ON_LINES,
        "list" => tr::SIDEBAR,
        "look" => tr::NEXT_LOOK_OF_LIST,
        "perf" => tr::TOGGLE_PERFORMANCE_LOG,
        "zoom_in" => tr::ZOOM_IN,
        "zoom_out" => tr::ZOOM_OUT,
        "zoom_reset" => tr::ACTUAL_SIZE,
        "settings" => tr::SETTINGS,
        "remote-chats" => tr::REMOTE_CHATS,
        "keys" => tr::KEYBOARD_SHORTCUTS,
        "palette" => tr::COMMAND_PALETTE,
        "quit" => tr::QUIT,
        _ => return None,
    })
}

pub type Section = (&'static str, Vec<Named>);

/// The left column groups threads and terminals. The right column
/// groups message actions, window controls and installed tabs.
pub fn sheet(all: bool, tabs: &crate::guest::Tabs, modified: bool) -> [Vec<Section>; 2] {
    let most = if all { usize::MAX } else { 2 };
    let row = |id| {
        let name = titles(id).expect("a named command");
        (name.get().to_owned(), names(id, most))
    };
    let local = |key: MessageKey| {
        let n = if key == MessageKey::Line && !all {
            1
        } else {
            most
        };
        (key.title().get().to_owned(), key.labels(modified, n))
    };
    let mut threads = Vec::new();
    if all {
        for digit in 1..=9 {
            let keys = names(&format!("go-{digit}"), most);
            threads.push((
                format!("{} · {digit}", tr::THREAD_BY_ITS_PLACE_IN_LIST.get()),
                keys,
            ));
        }
    } else {
        let first = hint("go-1");
        let last = hint("go-9");
        if !first.is_empty() && !last.is_empty() {
            threads.push((
                tr::THREAD_BY_ITS_PLACE_IN_LIST.get().into(),
                vec![format!("{first} … {last}")],
            ));
        }
    }
    threads.extend(
        [
            "down",
            "up",
            "needs",
            "inbox",
            "other-thread",
            "find",
            "new",
            "close",
            "close-thread",
            "reopen",
            "rename",
        ]
        .map(row),
    );
    let mut terminals = vec![row("terminal"), row("split-right"), row("split-down")];
    let mut message = vec![
        local(MessageKey::Send),
        local(MessageKey::Line),
        local(MessageKey::Now),
        local(MessageKey::Stop),
        row("field"),
        row("seek"),
        row("prompts"),
    ];
    for (title, pair) in [
        (
            tr::SCROLL_ONE_PAGE,
            [MessageKey::PageUp, MessageKey::PageDown],
        ),
        (
            tr::FIRST_AND_LAST_MESSAGES,
            [MessageKey::First, MessageKey::Last],
        ),
    ] {
        let chords = pair
            .into_iter()
            .flat_map(|key| key.labels(modified, most))
            .collect();
        message.push((title.get().to_owned(), chords));
    }
    let mut window = [
        "files", "changes", "side", "file", "save", "comment", "list",
    ]
    .map(row)
    .to_vec();
    for tab in &tabs.guests {
        if let Some(keys) = tabs.shortcuts.get(&tab.id) {
            window.push((tab.label(), keys.iter().take(most).cloned().collect()));
        }
    }
    let mut installed = Vec::new();
    if all {
        message.extend([local(MessageKey::Earlier), local(MessageKey::Later)]);
        window.extend(
            [
                "look",
                "zoom_in",
                "zoom_out",
                "zoom_reset",
                "palette",
                "settings",
                "remote-chats",
                "keys",
                "quit",
            ]
            .map(row),
        );
        terminals.push(row("end-pane"));
        for (command, keys) in &tabs.commands {
            let title = match command.as_str() {
                "pane.go:left" => tr::PANE_LEFT,
                "pane.go:right" => tr::PANE_RIGHT,
                "pane.go:up" => tr::NEXT_ONE_UP,
                "pane.go:down" => tr::NEXT_ONE_DOWN,
                "pane.split:right" => tr::SPLIT_RIGHT,
                "pane.split:down" => tr::SPLIT_DOWN,
                "pane.close" => tr::CLOSE_PANE,
                "pane.zoom" => tr::PANE_ZOOM,
                "terminal.search" => tr::TERMINAL_SEARCH,
                "terminal.copy" => tr::COPY,
                "terminal.select_all" => tr::SELECT_ALL,
                "terminal.paste" => tr::PASTE,
                "terminal.paste_image" => tr::PASTE_IMAGE,
                "terminal.send" => tr::TO_SHELL,
                _ => {
                    installed.push((command.clone(), keys.clone()));
                    continue;
                }
            };
            terminals.push((title.get().to_owned(), keys.clone()));
        }
    }
    let left = vec![
        (tr::THREADS.get(), threads),
        (tr::TERMINALS.get(), terminals),
    ];
    let right = vec![
        (tr::MESSAGE.get(), message),
        (tr::WINDOW.get(), window),
        (tr::INSTALLED_TABS.get(), installed),
    ];
    [left, right].map(|mut parts| {
        for (_, rows) in &mut parts {
            rows.retain(|row| !row.1.is_empty());
        }
        parts.retain(|part| !part.1.is_empty());
        parts
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_uses_control_instead_of_importing_old_kit_command_keys() {
        let mut keys = serde_json::json!({
            "layout:kit":{"cmd-n":"kit.new","cmd-w":null,"cmd-p":"shop.find","ctrl-shift-k":null},
            "mod:kit":{"cmd-shift-t":"kit.reopen","ctrl-1":"kit.go-1"},
            "terminal":{"cmd-t":"terminal.new"}
        });
        let before = keys.clone();
        platform_keys(&mut keys, true);
        assert_eq!(keys, before);
        platform_keys(&mut keys, false);
        assert_eq!(
            keys["layout:kit"],
            serde_json::json!({"cmd-w":null,"cmd-p":"shop.find","ctrl-shift-k":null})
        );
        assert_eq!(keys["mod:kit"], serde_json::json!({"ctrl-1":"kit.go-1"}));
        assert_eq!(keys["terminal"], before["terminal"]);
        let all = table(false, &herdr(&keys));
        assert_eq!(all["new"], ["ctrl-shift-n", "ctrl-n"]);
        assert_eq!(all["find"], ["ctrl-k"]);
        for key in all.values().flatten() {
            let parsed =
                gpui::Keystroke::parse_with_os(key, gpui::OperatingSystem::Windows).unwrap();
            assert!(
                !parsed.modifiers.platform && !label(key, false).contains('⌘'),
                "{key}"
            );
        }
    }

    #[test]
    fn both_systems_have_the_same_commands_and_no_key_twice() {
        let of = |mac| {
            let table = table(mac, &Mapping::new());
            assert_eq!(table["other-thread"], ["f6"]);
            let mut keys: Vec<&String> = table.values().flatten().collect();
            let count = keys.len();
            keys.sort();
            keys.dedup();
            assert_eq!(keys.len(), count);
            for key in keys {
                // Option types letters on a Mac, Ctrl with Alt does elsewhere.
                let own = ["f2", "f6", "ctrl-tab", "ctrl-shift-tab"].contains(&key.as_str());
                match mac {
                    true => assert!(own || key.starts_with("cmd-"), "{key}"),
                    false => assert!(!(key.contains("ctrl-") && key.contains("alt-")), "{key}"),
                }
            }
            let bound = table.into_iter().filter(|k| !k.1.is_empty());
            bound.map(|k| k.0).collect::<Vec<_>>()
        };
        assert_eq!(of(true), of(false));
    }

    #[test]
    fn a_custom_key_has_one_owner_in_any_modifier_order() {
        let own = [
            ("ALT-secondary-Down".into(), Some("field".into())),
            ("secondary-UP".into(), None),
            ("shift-ctrl-N".into(), None),
            ("ctrl-alt-q".into(), Some("find".into())),
        ]
        .into();
        let mac = table(true, &own);
        assert_eq!(mac["field"][0], "cmd-alt-down");
        assert!(!mac["below"].contains(&"cmd-alt-down".into()));
        let other = table(false, &own);
        assert_eq!(other["new"], ["ctrl-n"]);
        assert_eq!(other["find"], ["ctrl-shift-k", "ctrl-k"]);
        assert_eq!(other["field"], ["ctrl-shift-i", "ctrl-l"]);
    }

    #[test]
    fn a_key_is_called_as_on_the_keyboard_of_the_system() {
        let of = |keys: &[&str], mac| {
            let names = keys.iter().map(|k| label(k, mac));
            names.collect::<Vec<_>>().join(" ")
        };
        let all = [
            "cmd-shift-t",
            "cmd-alt-down",
            "secondary-enter",
            "cmd--",
            "f2",
        ];
        assert_eq!(of(&all, true), "⇧⌘T ⌥⌘↓ ⌘↵ ⌘- F2");
        let all = [
            "ctrl-shift-t",
            "alt-down",
            "ctrl-pagedown",
            "secondary-enter",
        ];
        assert_eq!(of(&all, false), "Ctrl+Shift+T Alt+↓ Ctrl+PgDn Ctrl+↵");
    }

    #[test]
    fn the_persons_own_keys_are_the_ones_that_count() {
        let own = [
            ("cmd-y".to_owned(), Some("new".to_owned())),
            ("cmd-k".to_owned(), None),
            // Moved to another command.
            ("cmd-b".to_owned(), Some("look".to_owned())),
        ];
        let table = table(true, &own.into());
        assert_eq!(table["new"], ["cmd-y", "cmd-n"]);
        assert!(table["find"].is_empty() && table["list"].is_empty());
        assert_eq!(table["look"], ["cmd-b"]);
        let file = std::env::temp_dir().join(format!("hn-keys-{}.json", std::process::id()));
        std::fs::write(&file, r#"{"cmd-y": "new", "cmd-k": null}"#).unwrap();
        assert_eq!(super::own(&file).len(), 2);
        std::fs::write(&file, "{").unwrap();
        assert!(super::own(&file).is_empty());
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_disabled_key_is_not_recreated_by_an_alias_or_a_global_pane() {
        let profile = serde_json::json!({
            "layout:kit":{"cmd-w":null, "cmd-d":null, "f9":"kit.split-right", "f7":"kit.split-right",
                "f6":"kit.mode", "f5":"kit.end-pane", "f4":"kit.tab-notes"},
            "mod:kit":{"cmd-w":"kit.close"},
        });
        let keys = table(true, &herdr(&profile));
        assert!(keys["close"].is_empty());
        assert_eq!(keys["split-right"], ["f9", "f7"]);
        assert_eq!(keys["look"], ["f6"]);
        assert!(keys["other-thread"].is_empty());
        assert_eq!(keys["end-pane"], ["f5", "cmd-shift-w"]);
        let other = table(false, &Mapping::new());
        assert_eq!(other["split-right"], ["ctrl-shift-d"]);
        assert_eq!(other["split-down"], ["alt-shift-d"]);
        assert_eq!(other["file"][0], "ctrl-shift-o");
        assert_eq!(other["files"], ["ctrl-shift-e"]);
        assert_eq!(other["end-pane"], ["ctrl-shift-x"]);
    }

    #[test]
    fn every_command_has_a_title_for_the_palette_or_is_a_numbered_place() {
        for command in commands() {
            if !command.id.starts_with("go-") {
                assert!(titles(command.id).is_some(), "{}", command.id);
            }
        }
    }

    #[test]
    fn the_list_of_keys_has_only_what_has_one() {
        let sheet = sheet(false, &Default::default(), false);
        let words: Vec<_> = sheet.iter().flatten().flat_map(|p| &p.1).collect();
        assert!(words.iter().all(|r| !r.1.is_empty() && r.1.len() <= 2));
        assert!(!words.iter().any(|r| r.0 == "Next look of the list"));
    }
}

#[test]
fn the_herdr_profile_keeps_custom_shortcuts_and_disabled_keys() {
    let own = herdr(
        &serde_json::json!({"global":{"cmd-,":null,"cmd-shift-,":"app.settings","cmd-alt-p":"app.palette","cmd-shift-p":null},"layout:kit":{"cmd-b":null,"cmd-y":"kit.sidebar","cmd-shift-j":"kit.tab-notes","cmd-down":"kit.below","cmd-f":"kit.search"},"mod:kit":{"cmd-w":"kit.close"}}),
    );
    assert_eq!(own["cmd-b"], None);
    assert_eq!(own["cmd-shift-j"].as_deref(), Some("tab-notes"));
    let all = table(true, &own);
    assert_eq!(all["settings"], ["cmd-shift-,"]);
    assert_eq!(all["palette"], ["cmd-alt-p"]);
    assert_eq!(all["list"], ["cmd-y"]);
    assert_eq!(all["close"], ["cmd-w"]);
    assert!(all["seek"].is_empty());
    assert_eq!(all["below"][0], "cmd-down");
}
