//! Stable run header and conservative command names.
// Behaviour adapted from KirillSachkov/herdr-kit@3fad4fe8c2d7274e0f1caa80c0284ab5d9396ae5
// (herdr/mods/kit/talk.js and turn.js, MIT, licenses/herdr-kit-MIT.txt).
use super::*;

// Neither the single-line label nor the purpose needs a whole shell script.
const LABEL_BYTES: usize = 1024;

pub(super) fn title(act: &Act, folder: &str) -> (&'static str, String) {
    if let Act::Run { command, about } = act {
        let text = if about.is_empty() { command } else { about };
        if text.len() > LABEL_BYTES {
            let prefix = &text[..text.floor_char_boundary(LABEL_BYTES)];
            let mut line = acts::line(prefix, 120);
            if !line.ends_with('…') {
                line.push('…');
            }
            return ("terminal", line);
        }
    }
    acts::title(act, folder)
}

/// A saved description always wins. Only familiar, single commands get
/// a short purpose, with their original first line still alongside.
pub(super) fn purpose(act: &Act) -> Option<&'static str> {
    let Act::Run { command, about } = act else {
        return None;
    };
    if command.len() > LABEL_BYTES
        || (!about.is_empty() && about != command)
        || command.contains([';', '&', '|', '`', '$', '<', '>', '\n', '\r'])
    {
        return None;
    }
    let mut parts = command.split_whitespace();
    let name = parts.next()?;
    let verb = parts.next();
    let action = if verb == Some("run") {
        parts.next()
    } else {
        verb
    };
    Some(
        match (name, action) {
            ("npm" | "bun" | "pnpm" | "yarn" | "cargo" | "go", Some("test")) | ("pytest", _) => {
                tr::RUN_TESTS
            }
            ("npm" | "bun" | "pnpm" | "yarn" | "cargo", Some("build")) => tr::BUILD_PROJECT,
            ("rg" | "grep", _) if verb.is_some() => tr::SEARCH_FILES,
            ("git", _) if matches!(verb, Some("diff" | "status")) => tr::CHECK_CHANGES,
            ("git", _) if verb == Some("log") => tr::READ_COMMIT_HISTORY,
            _ => return None,
        }
        .get(),
    )
}

impl Feed {
    pub(in crate::view) fn group(
        &self,
        index: usize,
        row: Row,
        open: bool,
        look: Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let info = self.rows.activity(row);
        let current = self.rows.current_step(row, &info);
        let (title, tip) = match current.map(|i| &i.body) {
            Some(Body::Step(step)) => {
                let raw = title(&step.act, &self.folder).1;
                (purpose(&step.act).unwrap_or(&raw).to_owned(), raw)
            }
            Some(_) => (tr::THINKING.get().into(), info.label.clone()),
            None => (info.label.clone(), info.label.clone()),
        };
        let count = current.map(|_| tr::STEPS_COUNT.show(info.count));
        let mark = if open {
            "chevron-down"
        } else {
            "chevron-right"
        };
        let label = count
            .as_ref()
            .map_or_else(|| title.clone(), |n| format!("{title} · {n}"));
        let toggle = quiet(("group", index), look)
            .aria_label(label)
            .aria_expanded(open)
            .debug_selector(|| format!("line: {title}"))
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .h(px(26.))
            .gap(px(7.))
            .text_size(px(13.))
            .text_color(look.muted)
            .tooltip(says(tip))
            .on_click(cx.listener(move |feed, _, _, cx| feed.flip(index, cx)))
            .child(icon(mark, 12., look.dim))
            .when(info.running.is_some(), |line| {
                line.child(spinner(12., look.works))
            })
            .child(div().min_w_0().truncate().child(self.marked(title, look)))
            .children(count.map(|n| {
                small(look)
                    .flex_none()
                    .debug_selector(|| format!("steps: {n}"))
                    .child(n)
            }));
        div().flex().items_center().child(toggle).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_simple_undescribed_command_gets_a_purpose() {
        let command = |command: &str, about: &str| Act::Run {
            command: command.into(),
            about: about.into(),
        };
        let cases = [
            ("npm run test -- --watch", "Run tests"),
            ("bun test src/cart.ts", "Run tests"),
            ("go test ./...", "Run tests"),
            ("pytest", "Run tests"),
            ("rg cart", "Search files"),
            ("grep -Fi shop", "Search files"),
            ("git status --short", "Check changes"),
            ("git diff --stat", "Check changes"),
            ("git log -2", "Read commit history"),
            ("cargo build", "Build project"),
            ("pnpm run build", "Build project"),
        ];
        for (raw, expected) in cases {
            assert_eq!(purpose(&command(raw, "")), Some(expected));
            assert_eq!(purpose(&command(raw, "Verify shopping cart")), None);
        }
        for raw in [
            "go build",
            "git run diff",
            "rg",
            "npm run pretest",
            "shop test",
            "git status | head",
            "npm test && npm run build",
            "cargo test\ncd ..",
            "pytest $FILES",
            "git diff > patch",
            "go test; echo done",
        ] {
            assert_eq!(purpose(&command(raw, "")), None, "{raw}");
        }
        lang::using(true, || {
            assert_eq!(
                purpose(&command("git diff", "")),
                Some("Проверка изменений")
            );
        });
    }
}
