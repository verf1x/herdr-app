//! Application-wide actions belong to the main shell. The additional
//! window has its own files, changes, search within the thread and editor.
use super::super::*;
use gpui::{Action, App, Div, Stateful, WindowHandle};

impl Model {
    pub(crate) fn window_choice(&self, chat: &str) -> Option<menu::Line> {
        let windows = &self.windows;
        let label = if windows.single() {
            tr::BACK_TO_MAIN.get()
        } else if windows.connect.is_none() {
            return None;
        } else if windows.children.contains_key(chat) {
            tr::FOCUS_WINDOW.get()
        } else {
            tr::OPEN_WINDOW.get()
        };
        let mut line = menu::Line::pick(label, false, menu::Do::ThreadWindow(chat.into()))
            .with("external-link");
        if self.desk.row(chat).is_some_and(|row| {
            self.desk.kept.window_slot(row).is_some() || self.file_edits.borrow().has_separate(row)
        }) {
            line = line.tail(tr::DRAFT.get());
        }
        Some(line)
    }
}

fn route<A: Action>(main: WindowHandle<Shell>) -> impl Fn(&A, &mut Window, &mut App) {
    move |action, _, cx| {
        cx.stop_propagation();
        let action = action.boxed_clone();
        cx.defer(move |cx| {
            let _ = main.update(cx, |_, w, cx| {
                w.activate_window();
                w.dispatch_action(action, cx);
            });
        });
    }
}

impl Shell {
    pub(crate) fn watch_thread(model: &Entity<Model>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = &model.read(cx).windows.owner else {
            return;
        };
        let appearance = owner.appearance.clone();
        let mut title = None;
        cx.observe_in(model, window, move |_, m, window, cx| {
            let m = m.read(cx);
            if m.desk.page.chat() != Some(appearance.thread.chat.as_str())
                || m.desk.open().is_some_and(|r| !appearance.owns(r))
            {
                // The engine closed the only thread this window can own.
                // Never let an adjacent row inherit its editor.
                window.remove_window();
            } else if let Some(row) = m.desk.open()
                && title.as_ref() != Some(&row.title)
            {
                title = Some(row.title.clone());
                window.set_window_title(&called(&row.title));
            }
        })
        .detach();
    }

    pub(crate) fn return_button(&self, look: Look, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let parent = self.model.read(cx).windows.owner.as_ref()?;
        let chat = parent.appearance.thread.chat.clone();
        Some(
            in_bar(button(
                "return-main".into(),
                "arrow-left",
                tr::BACK_TO_MAIN.get(),
                look,
            ))
            .debug_selector(|| "return-main".into())
            .mr(px(8.))
            .on_click(cx.listener(move |shell, _, window, cx| {
                shell
                    .model
                    .update(cx, |m, cx| m.thread_window(chat.clone(), window, cx));
            })),
        )
    }

    pub(crate) fn thread_keys(&self, root: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        let Some(owner) = &self.model.read(cx).windows.owner else {
            return root;
        };
        let main = owner.main;
        root.capture_action(route::<NewThread>(main))
            .capture_action(route::<NewTerminal>(main))
            .capture_action(route::<ReopenThread>(main))
            .capture_action(route::<Palette>(main))
            .capture_action(route::<Find>(main))
            .capture_action(route::<AppSettings>(main))
            .capture_action(route::<RemoteChats>(main))
            .capture_action(route::<ListKeys>(main))
            .capture_action(route::<NextLook>(main))
            .capture_action(route::<NextThread>(main))
            .capture_action(route::<PreviousThread>(main))
            .capture_action(route::<NeedsYou>(main))
            .capture_action(route::<Inbox>(main))
            .capture_action(route::<PreviousBeside>(main))
            .capture_action(route::<ToggleList>(main))
            .capture_action(route::<Nth>(main))
            .capture_action(route::<crate::Visit>(main))
    }
}
