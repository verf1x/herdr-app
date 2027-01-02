//! Words of the window: times, folders, modes.

pub use feed::lang::ago;
use feed::lang::book as tr;
#[cfg(test)]
use feed::lang::day;
use std::path::Path;
use talk::{Access, Time, Title, Trouble};

/// A language switch from another window keeps the value and selection.
pub(crate) fn search_field(
    model: &gpui::Entity<crate::Model>,
    words: tr::Text,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> gpui::Entity<gpui_base::input::InputState> {
    use crate::model::Happened;
    use gpui::AppContext;
    use gpui_base::input::{InputAccessibility, InputState};
    cx.new(|cx| {
        let mut field = InputState::new(window, cx);
        // Some dialogs reuse this field for names and commands. Expose one
        // focusable editor, with search semantics only for real searches.
        let role = match words {
            tr::ACTION_NAME
            | tr::COMMAND
            | tr::AGENT_DETECTED
            | tr::UP_REPO
            | tr::UP_BRANCH
            | tr::SSH_EXAMPLE
            | tr::HTTPS_EXAMPLE
            | tr::COMPUTER_NAME => gpui::Role::TextInput,
            _ => gpui::Role::SearchInput,
        };
        let label =
            move || InputAccessibility::new(Some(role)).with_label(Some(words.get().into()));
        field.set_accessibility(label());
        field.set_placeholder(words.get(), window, cx);
        cx.subscribe_in(
            model,
            window,
            move |field: &mut InputState, _, event, window, cx| {
                if let Happened::Language = event {
                    field.set_accessibility(label());
                    field.set_placeholder(words.get(), window, cx);
                }
            },
        )
        .detach();
        field
    })
}

/// Transport errors may contain paths or come from a different locale.
pub(crate) fn engine_unavailable(id: &'static str, detail: String) -> gpui::Stateful<gpui::Div> {
    use gpui::prelude::*;
    let words = tr::ENGINE_OFFLINE_TIP.get();
    gpui::div()
        .id(id)
        .debug_selector(move || id.to_string())
        .child(words)
        .tooltip(move |_, cx| cx.new(|_| feed::Tip(detail.clone().into())).into())
}

pub(crate) fn console_place(row: &talk::wire::Row) -> String {
    let current = feed::places::slash(&row.line);
    let project = feed::places::slash(&row.project);
    let dir = Path::new(current.as_ref());
    let home = Path::new(project.as_ref());
    let root = name(&row.project);
    let mut place = match dir.strip_prefix(home).map(|p| p.components().count()) {
        Ok(0) => root.to_owned(),
        Ok(1) => format!("{root}/{}", name(&row.line)),
        Ok(_) => format!("{root}/…/{}", name(&row.line)),
        Err(_) => format!("{root} · {}", name(&row.line)),
    };
    if let Some(branch) = &row.branch {
        place.push_str(" · ");
        place.push_str(branch);
    }
    place
}

/// How long until then, unless it has passed: “in 2h 5m”.
pub fn till(at: Time, now: Time) -> Option<String> {
    let left = at.checked_sub(now).filter(|left| *left > 0)?;
    let minutes = left.div_ceil(60_000);
    let (hours, days) = (minutes / 60, minutes / 1440);
    let (m, h) = (tr::MINUTE_ABBR.get(), tr::HOUR_ABBR.get());
    Some(match (days, hours) {
        (1.., _) => tr::IN_DAYS.show(days),
        (_, 1..) => format!("{} {hours}{h} {}{m}", tr::IN_TIME.get(), minutes % 60),
        _ => format!("{} {minutes}{m}", tr::IN_TIME.get()),
    })
}

/// A long number in groups of three.
pub fn digits(n: u64) -> String {
    let all = n.to_string();
    let mut out = String::with_capacity(all.len() * 2);
    for (at, digit) in all.chars().enumerate() {
        if at > 0 && (all.len() - at).is_multiple_of(3) {
            // Never broken over two lines.
            out.push_str(tr::GROUP_SEPARATOR.get());
        }
        out.push(digit);
    }
    out
}

/// The last name of a folder; `~` of a home folder.
pub fn name(folder: &str) -> &str {
    if feed::places::windows_path(folder) {
        let trimmed = folder.trim_end_matches(['/', '\\']);
        if trimmed.ends_with(':') {
            return folder;
        }
        return file_name(trimmed);
    }
    let mut parts = folder.trim_end_matches('/').split('/').skip(1);
    match (parts.next(), parts.next(), parts.next()) {
        (Some("Users" | "home"), Some(_), None) | (Some("root"), None, None) => return "~",
        _ => {}
    }
    let name = Path::new(folder).file_name().and_then(|n| n.to_str());
    name.unwrap_or(folder)
}

/// The name of a file without its folder.
pub fn file_name(path: &str) -> &str {
    if cfg!(windows) || feed::places::windows_path(path) {
        path.rsplit(['/', '\\']).next().unwrap_or(path)
    } else {
        path.rsplit('/').next().unwrap_or(path)
    }
}

/// Why git told nothing.
pub fn trouble(why: &Trouble) -> String {
    match why {
        Trouble::NoRepository => tr::NOT_A_GIT_REPOSITORY.get().into(),
        Trouble::Gone => tr::FOLDER_IS_GONE.get().into(),
        Trouble::Slow(what, seconds) => format!(
            "git {what} {} {seconds} {}",
            tr::DIDNT_ANSWER_IN.get(),
            tr::SECONDS.get()
        ),
        Trouble::Says(_) => tr::HOVER_FOR_DETAILS.with(tr::DIDNT_WORK.get()),
    }
}

pub fn git_detail(why: &Trouble) -> Option<String> {
    if let Trouble::Says(words) = why {
        return Some(feed::acts::detail(words));
    }
    None
}

/// With `~` for the home folder.
pub fn tilde(folder: &str) -> String {
    let home = std::env::home_dir();
    let home = home.as_deref().and_then(Path::to_str).unwrap_or("");
    relative_home(folder, home)
}

fn relative_home(folder: &str, home: &str) -> String {
    let home = feed::places::slash(home);
    let folder = feed::places::slash(folder);
    match folder.strip_prefix(home.as_ref()) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => {
            format!("~{rest}")
        }
        _ => folder.into_owned(),
    }
}

/// A way to work, and what it means.
pub fn agent_access(id: Option<&str>, choice: Access) -> (&'static str, &'static str) {
    match (id, choice) {
        (Some("dsh"), Access::Edits) => (tr::IN_PROJECT_FOLDER.get(), tr::EDIT_ACCESS_HINT.get()),
        (Some("dsh"), Access::Plan) => (tr::READ_ONLY.get(), tr::NO_FILE_CHANGES.get()),
        _ => access(choice),
    }
}

pub use feed::acts::access;

pub fn effort(id: &str) -> String {
    match id {
        "none" => tr::NONE.get(),
        "minimal" => tr::MINIMAL.get(),
        "low" => tr::LOW_EFFORT.get(),
        "medium" => tr::MEDIUM_EFFORT.get(),
        "high" => tr::HIGH_EFFORT.get(),
        "xhigh" => "XHigh",
        "max" => tr::MAX.get(),
        other => other,
    }
    .to_owned()
}

pub fn called(title: &Title) -> String {
    match title {
        Title::None => tr::NEW_THREAD.get(),
        Title::Words(words) => return talk::one_line(words),
        Title::Pictures => tr::PICTURE.get(),
        Title::Files => tr::FILES.get(),
    }
    .to_owned()
}

/// A program that has a conversation open, by what it calls itself.
pub fn program(app: &str) -> &'static str {
    match app {
        "orca" => "Orca",
        "cli" => tr::THE_TERMINAL.get(),
        "claude-desktop" => "Claude",
        "claude-vscode" => "VS Code",
        _ => tr::ANOTHER_PROGRAM.get(),
    }
}

/// The same with the word for where.
pub fn in_program(app: &str) -> String {
    match app {
        "cli" => tr::IN_TERMINAL.get().into(),
        "orca" | "claude-desktop" | "claude-vscode" => {
            format!("{} {}", tr::IN_PLACE.get(), program(app))
        }
        _ => tr::IN_ANOTHER_PROGRAM.get().into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_shows_the_project_a_short_folder_and_branch() {
        let mut row = talk::wire::Row {
            project: "/w/shop".into(),
            line: "/w/shop".into(),
            ..Default::default()
        };
        assert_eq!(console_place(&row), "shop");
        row.line = "/w/shop/src".into();
        assert_eq!(console_place(&row), "shop/src");
        row.line = "/w/shop/src/kit".into();
        row.branch = Some("cart".into());
        assert_eq!(console_place(&row), "shop/…/kit · cart");
    }

    #[test]
    fn a_thread_without_words_has_a_name() {
        assert_eq!(called(&Title::None), "New thread");
        assert_eq!(called(&Title::Pictures), "Picture");
        assert_eq!(called(&Title::Files), "Files");
        assert_eq!(called(&Title::Words("Shop".into())), "Shop");
    }

    #[test]
    fn changing_language_keeps_the_two_meanings_of_low() {
        // Desk links the real, process-wide feed locale. Isolate other tests.
        const CHILD: &str = "NATIVE_WORDS_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "words::tests::changing_language_keeps_the_two_meanings_of_low",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&child.stdout);
            assert!(child.status.success() && log.contains("1 passed"), "{log}");
            return;
        }
        let height = || {
            crate::shape::settings(&crate::Shape::default())[0]
                .iter()
                .find(|setting| setting.id == "high")
                .unwrap()
                .choices[0]
        };
        let date = jiff::civil::date(2026, 12, 25);
        let room = || crate::choices::room(105_500, 1_250_000);
        feed::lang::speak("ru-RU");
        assert_eq!(height(), "Низкие");
        assert_eq!(effort("low"), "Низкое");
        assert_eq!(room(), "Контекст: 106 тыс. из 1,3 млн, 8%");
        assert_eq!(day(date), "25 дек");
        assert_eq!(digits(1_234_567), "1\u{a0}234\u{a0}567");
        feed::lang::speak("en");
        assert_eq!(height(), "Low");
        assert_eq!(effort("low"), "Low");
        assert_eq!(room(), "Context: 106K of 1.3M, 8%");
        assert_eq!(day(date), "25 Dec");
        assert_eq!(digits(1_234_567), "1,234,567");
    }

    #[test]
    fn numbers_and_what_is_left_are_short() {
        assert_eq!(
            [7, 1_234, 12_345_678].map(digits),
            ["7", "1,234", "12,345,678"]
        );
        let of = |minutes: u64| till(minutes * 60_000, 60_000);
        assert_eq!([0, 1].map(of), [None, None]);
        let all = [6, 126, 2_881, 4_330].map(|m| of(m).unwrap());
        assert_eq!(all, ["in 5m", "in 2h 5m", "in 2 days", "in 3 days"]);
    }

    #[test]
    fn windows_folder_and_terminal_labels_use_every_separator() {
        let row = talk::wire::Row {
            project: "C:/Чай с мятой/shop".into(),
            line: r"C:\Чай с мятой\shop\src\site".into(),
            ..Default::default()
        };
        assert_eq!(console_place(&row), "shop/…/site");
        assert_eq!(
            relative_home(&row.line, "C:/Чай с мятой"),
            "~/shop/src/site"
        );
        assert_eq!(file_name(r"\\server\share\Shop tea.txt"), "Shop tea.txt");
        assert_eq!(name(r"C:\Shop tools\"), "Shop tools");
        assert_eq!(name("C:/"), "C:/");
        #[cfg(unix)]
        assert_eq!(file_name(r"/site/one\two"), r"one\two");
    }

    #[test]
    fn times_and_folders_are_short() {
        // Late in the evening is yesterday an hour after midnight.
        let zone = jiff::tz::TimeZone::system();
        let at = |month, day, hour| {
            let at = jiff::civil::date(2026, month, day).at(hour, 0, 0, 0);
            at.to_zoned_datetime(zone.clone())
                .unwrap()
                .timestamp()
                .as_millisecond() as Time
        };
        let now = at(11, 20, 1);
        assert_eq!(ago(at(11, 19, 22), now), "yesterday");
        let of = |minutes: u64| ago(at(11, 20, 20) - minutes * 60_000, at(11, 20, 20));
        assert_eq!([0, 5, 180].map(of), ["now", "5m", "3h"]);
        assert_eq!(ago(at(11, 14, 22), now), "6d");
        assert_eq!(ago(at(11, 12, 1), now), "12 Nov");
        assert_eq!((name("/w/shop"), name("/")), ("shop", "/"));
        assert_eq!((name("/Users/me"), name("/home/me/shop")), ("~", "shop"));
        let home = std::env::home_dir().unwrap();
        let home = home.to_str().unwrap();
        assert_eq!(tilde(&format!("{home}/shop")), "~/shop");
        assert_eq!(tilde(&format!("{home}shop")), format!("{home}shop"));
    }
}
