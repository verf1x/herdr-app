//! Focused installed panel keys have priority over the shortcuts of the desk.
use crate::mods;
use gpui::prelude::*;
use gpui::{
    App, Context, Entity, FocusHandle, KeyBinding, KeyBindingContextPredicate, KeyContext, Window,
    div,
};
use herdr_shell::ShellRoot;
use serde_json::{Value, json};
use std::rc::Rc;

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace=native,no_json)]
struct Command(String);

pub fn bind(keys: &Value, name: &str, shortcuts: &mut Vec<(String, String)>, cx: &mut App) {
    let predicate = Rc::new(KeyBindingContextPredicate::Equal(
        "mod".into(),
        name.to_owned().into(),
    ));
    for (key, value) in keys[format!("mod:{name}")]
        .as_object()
        .into_iter()
        .flatten()
    {
        if let Some((target, command)) = value.as_str().and_then(|v| v.split_once('.'))
            && target == name
            && !command.is_empty()
            && let Ok(binding) = KeyBinding::load(
                key,
                Box::new(Command(command.into())),
                Some(predicate.clone()),
                false,
                None,
                cx,
            )
        {
            shortcuts.push((format!("{target}.{command}"), key.clone()));
            cx.bind_keys([binding]);
        }
    }
}

pub struct Panel {
    copy: u64,
    name: String,
    focus: FocusHandle,
    view: Entity<ShellRoot>,
}

impl Panel {
    pub fn new(
        copy: u64,
        name: String,
        view: Entity<ShellRoot>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            copy,
            name,
            focus,
            view,
        }
    }
}
impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut context = KeyContext::default();
        context.add("Mod");
        context.set("mod", self.name.clone());
        div()
            .size_full()
            .key_context(context)
            .debug_selector(|| "installed-panel".into())
            .track_focus(&self.focus)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|panel, _, window, cx| {
                    if !panel.focus.contains_focused(window, cx) {
                        panel.focus.focus(window, cx);
                    }
                }),
            )
            .on_action(cx.listener(|panel, cmd: &Command, _, cx| {
                if !mods::send_command_to(panel.copy, &cmd.0) {
                    cx.propagate();
                }
            }))
            .child(self.view.clone())
    }
}

pub fn current(id: Option<&str>) {
    let node = json!({"id":"panel","type":"row","hidden":id.is_none(),
        "children":[{"id":"panel-body","type":"stack","active":id,"children":[]}]});
    if let Ok(layout) = serde_json::from_value(node) {
        mods::publish_layout(&layout);
    }
}

pub fn activity(w: &Window) {
    if mods::publish_window(json!({"active":w.is_window_active(),"visible":w.is_visible()})) {
        mods::request(mods::Request::Changed);
    }
}
