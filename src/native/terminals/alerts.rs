//! Return a notice to the exact chat turn or terminal that requested it.
//! Core can reuse an address after the view is gone.
use super::*;
use crate::{model::Alert, settings::NotificationDelivery};
use desk::{AgentStatus, TerminalAgent};
use gpui::{App, EntityId, SystemNotification};
use std::collections::{HashMap, VecDeque};

#[derive(Default)]
pub(super) struct Alerts {
    delivery: NotificationDelivery,
    badge: usize,
    next: u64,
    sent: VecDeque<(String, Target)>,
}

enum Target {
    Terminal { address: String, view: EntityId },
    Chat(desk::ChatAlert),
}

pub(in crate::native) fn listen(
    panel: &Entity<Terminals>,
    delivery: NotificationDelivery,
    window: &Window,
    cx: &mut App,
) {
    panel.update(cx, |p, cx| {
        p.alerts.delivery = delivery;
        let Some(model) = p.model.as_ref().and_then(gpui::WeakEntity::upgrade) else {
            return;
        };
        model.update(cx, |m, _| {
            m.initial_delivery(delivery == NotificationDelivery::System)
        });
        p.reconcile_alerts(model.read(cx), cx);
        cx.observe(&model, |p, model, cx| {
            p.reconcile_alerts(model.read(cx), cx)
        })
        .detach();
        cx.subscribe(&model, |p, model, event, cx| {
            if let desk::Happened::Attention(sound, chat) = event
                && let Some((title, body)) = chat.words(model.read(cx))
            {
                crate::native::attention_sound(sound);
                p.post_alert(Target::Chat(chat.clone()), title, body, cx);
            }
        })
        .detach();
    });
    let owner = panel.downgrade();
    let handle = window.window_handle();
    cx.on_system_notification_response(move |response, cx| {
        let Some(panel) = owner.upgrade() else { return };
        let tag = response.tag;
        let target = panel.update(cx, |p, _| {
            let sent = &mut p.alerts.sent;
            let at = sent.iter().position(|(id, _)| id == &*tag)?;
            sent.remove(at).map(|(_, target)| target)
        });
        if target.is_none() && !tag.starts_with("herdr-mod/") {
            return;
        }
        cx.activate(true);
        cx.dismiss_system_notification(&tag).detach();
        let _ = handle.update(cx, |_, window, cx| {
            window.activate_window();
            if let Some(target) = target {
                panel.update(cx, |p, cx| p.follow_alert(&target, window, cx));
            } else {
                crate::alert::clicked(&tag);
            }
        });
    });
}

fn word(status: AgentStatus) -> &'static str {
    match status {
        AgentStatus::Idle => "idle",
        AgentStatus::Blocked => "blocked",
        AgentStatus::Working => "working",
    }
}

impl Terminals {
    fn reconcile_alerts(&mut self, model: &Model, cx: &App) {
        let system = model.system_notifications();
        self.alerts.delivery = if system {
            NotificationDelivery::System
        } else {
            NotificationDelivery::InApp
        };
        self.alerts.sent.retain(|(tag, target)| {
            let current = match target {
                Target::Chat(chat) => chat.current(model),
                Target::Terminal { address, .. } => self
                    .agents
                    .get(address)
                    .is_none_or(|a| !model.quiet_terminal(a)),
            };
            if !system || !current {
                cx.dismiss_system_notification(tag).detach();
                return false;
            }
            true
        });
        if cfg!(target_os = "macos") || cfg!(test) {
            let count = model.desk.badge_count();
            if count != self.alerts.badge {
                self.alerts.badge = count;
                #[cfg(all(target_os = "macos", not(test)))]
                if std::env::var_os("HERDR_NATIVE_PREVIEW").is_none() {
                    crate::badge::set((count > 0).then(|| count.to_string()).as_deref());
                }
            }
        }
    }

    pub(super) fn changed_agents(
        &mut self,
        reports: &HashMap<String, TerminalAgent>,
        cx: &mut Context<Self>,
    ) {
        for (address, now) in reports {
            let Some(before) = self.agents.get(address) else {
                continue;
            };
            if before.status == now.status
                || before.probe.agent != now.probe.agent
                || before.lease != now.lease
                || self.returning.contains_key(address)
            {
                continue;
            }
            let Some(pane) = self.main.get(address) else {
                continue;
            };
            let watching = self.reading.page.as_ref().is_some_and(|key| {
                self.groups.get(key).is_some_and(|g| {
                    g.contains(address) && (self.zoom.as_ref() != Some(key) || g.active == *address)
                })
            });
            if watching
                || self
                    .model
                    .as_ref()
                    .and_then(gpui::WeakEntity::upgrade)
                    .is_some_and(|model| model.read(cx).quiet_terminal(now))
            {
                continue;
            }
            let Some(alert) = crate::model::Model::alert(
                Some(word(before.status)),
                Some(word(now.status)),
                false,
            ) else {
                continue;
            };
            let target = Target::Terminal {
                address: address.clone(),
                view: pane.view.entity_id(),
            };
            let (sound, label) = match alert {
                Alert::Blocked => ("blocked", tr::NEEDS_YOU.get()),
                Alert::Done => ("done", tr::DONE.get()),
            };
            crate::native::attention_sound(sound);
            let name = crate::programs::name(&now.probe.agent);
            let title = format!("{name} · {label}");
            let body = now.title.clone();
            self.post_alert(target, title, body, cx);
        }
    }

    fn post_alert(&mut self, target: Target, title: String, body: String, cx: &mut Context<Self>) {
        if self.alerts.delivery == NotificationDelivery::System
            && (cfg!(test) || std::env::var_os("HERDR_NATIVE_PREVIEW").is_none())
        {
            // No paths or session identifiers in the system tag. Limit
            // pending responses, as notifications can be dismissed silently.
            if self.alerts.sent.len() == 256
                && let Some((old, _)) = self.alerts.sent.pop_front()
            {
                cx.dismiss_system_notification(&old).detach();
            }
            self.alerts.next += 1;
            let tag = format!(
                "herdr-native/{}/{}/{}",
                std::process::id(),
                feed::now(),
                self.alerts.next
            );
            // A chat title may come from the first line of the prompt.
            // Keep it in the window, away from the lock screen.
            let body = if matches!(target, Target::Chat(_)) {
                String::new()
            } else {
                body
            };
            self.alerts.sent.push_back((tag.clone(), target));
            cx.show_system_notification(SystemNotification {
                tag: tag.into(),
                title: title.into(),
                body: body.into(),
                actions: vec![],
            });
        } else if let Some(model) = self.model.as_ref().and_then(gpui::WeakEntity::upgrade) {
            let owner = cx.weak_entity();
            let chat = match &target {
                Target::Chat(chat) => Some(chat.clone()),
                Target::Terminal { .. } => None,
            };
            model.update(cx, |m, cx| {
                m.attention_for(
                    chat,
                    title,
                    body,
                    move |window, cx| {
                        let _ = owner.update(cx, |p, cx| p.follow_alert(&target, window, cx));
                    },
                    cx,
                )
            });
        }
    }

    pub(super) fn forget_alerts(&mut self, address: &str, cx: &App) {
        self.alerts.sent.retain(|(tag, target)| {
            if matches!(target,Target::Terminal{address: at,..} if at == address) {
                cx.dismiss_system_notification(tag).detach();
                return false;
            }
            true
        });
    }

    pub(in crate::native) fn notice_for(
        &mut self,
        address: &str,
        title: &str,
        body: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pane) = self.main.get(address) else {
            return false;
        };
        let target = Target::Terminal {
            address: address.to_owned(),
            view: pane.view.entity_id(),
        };
        self.post_alert(target, title.into(), body.into(), cx);
        true
    }

    pub(in crate::native) fn focus_address(
        &mut self,
        address: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pane) = self.main.get(address) {
            let target = Target::Terminal {
                address: address.to_owned(),
                view: pane.view.entity_id(),
            };
            self.follow_alert(&target, window, cx);
        }
    }

    fn follow_alert(&mut self, target: &Target, window: &mut Window, cx: &mut Context<Self>) {
        let Some(model) = self.model.as_ref().and_then(gpui::WeakEntity::upgrade) else {
            return;
        };
        let (address, view) = match target {
            Target::Chat(chat) => {
                if chat.current(model.read(cx)) {
                    desk::menu::close(&model, window, cx);
                    desk::over::close(&model, window, cx);
                    model.update(cx, |m, cx| m.go(desk::Page::Chat(chat.chat().into()), cx));
                }
                return;
            }
            Target::Terminal { address, view } => (address, *view),
        };
        let key = self.group_key(address);
        let valid = self
            .main
            .get(address)
            .is_some_and(|p| p.view.entity_id() == view && p.view.read(cx).ended.is_none())
            && self.groups.contains_key(&key)
            && !self.returning.contains_key(address);
        if !valid {
            model.update(cx, |m, cx| {
                m.failure(tr::TERMINAL_IS_NO_LONGER_HERE.get().into(), cx)
            });
            return;
        }
        desk::menu::close(&model, window, cx);
        desk::over::close(&model, window, cx);
        self.select_main(&key, address, cx);
        model.update(cx, |m, cx| m.go(desk::Page::Terminal(key), cx));
        cx.notify();
    }

    pub(super) fn terminal_notice(&self, title: &str, body: &str, cx: &mut Context<Self>) {
        if let Some(model) = self.model.as_ref().and_then(gpui::WeakEntity::upgrade) {
            model.update(cx, |m, cx| m.warn(title, body.into(), cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Axis;
    use gpui::{SystemNotificationResponse, TestAppContext, VisualTestContext};

    fn pane(address: &str, cx: &mut App) -> Pane {
        let view = cx.new(|cx| {
            let view = TerminalView::attach_with_mode(
                crate::hc::offline(),
                address.into(),
                (80, 10),
                false,
                cx,
            );
            view.fixture_text(b"shop");
            view
        });
        Pane {
            view,
            folder: "/shop".into(),
            lease: None,
            program: None,
        }
    }

    fn news(panel: &Entity<Terminals>, state: &str, cx: &mut VisualTestContext) {
        let list = json!({"terminals":[{"address":"two","labels":{"native":"main","native_agent":"codex"},"cwd":"/shop","state":"live","status":{"state":state,"app":"codex","title":"Checking the cart"}}]});
        cx.update(|_, cx| panel.update(cx, |p, cx| p.apply_live(&list, cx)));
        cx.run_until_parked();
    }

    fn open(
        delivery: NotificationDelivery,
        cx: &mut TestAppContext,
    ) -> (Entity<Model>, Entity<Terminals>, VisualTestContext) {
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_app_identity("dev.herdr-native.test", "Herdr Native");
            desk::keys(None, cx);
            if std::env::var_os("NATIVE_DARK").is_some() {
                Look::dark()
            } else {
                Look::light()
            }
            .install(cx);
        });
        let model = cx.new(|cx| Model::new(|_| 1, None, cx));
        let panel = cx.new(|cx| Terminals::new(&model, cx));
        let window = cx.add_window(|w, cx| {
            let mut s = desk::Shell::new(model.clone(), w, cx);
            listen(&panel, delivery, w, cx);
            s.install_guests(
                vec![super::super::tab()],
                Box::new(|_, _, _| Err("no live terminal in notification tests".into())),
                cx,
            );
            let center = cx.new(|cx| center::Center::new(panel.clone(), model.clone(), cx));
            s.console = Some(center.into());
            panel.update(cx, |p, cx| {
                for address in ["one", "two"] {
                    p.main.insert(address.into(), pane(address, cx));
                }
                let mut group = splits::Group::new("one");
                assert!(group.split("one", "two", Axis::Row));
                group.select("one");
                p.groups.insert("one".into(), group);
                p.zoom = Some("one".into());
            });
            model.update(cx, |m, cx| {
                m.attach_console(
                    desk::Console::new("one".into(), "/shop".into(), 10),
                    None,
                    false,
                    cx,
                )
            });
            s
        });
        cx.run_until_parked();
        (
            model,
            panel,
            VisualTestContext::from_window(window.into(), cx),
        )
    }

    fn clicked(model: &Entity<Model>, panel: &Entity<Terminals>, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        assert_eq!(
            model.read_with(cx, |m, _| m.desk.page.clone()),
            desk::Page::Terminal("one".into())
        );
        assert!(cx.debug_bounds("main-terminal").is_some());
        cx.update(|w, cx| {
            let p = panel.read(cx);
            assert_eq!(p.groups["one"].active, "two");
            assert!(p.main["two"].view.read(cx).focus_target(cx).is_focused(w));
        });
        news(panel, "working", cx);
        news(panel, "blocked", cx);
        assert!(model.read_with(cx, |m, _| m.notice().is_none()));
        assert!(cx.delivered_system_notifications().is_empty());
    }

    #[gpui::test]
    fn the_in_app_alert_selects_the_requesting_split_once(cx: &mut TestAppContext) {
        let (model, panel, mut window) = open(NotificationDelivery::InApp, cx);
        let cx = &mut window;
        news(&panel, "blocked", cx);
        assert!(model.read_with(cx, |m, _| m.notice().is_none()));
        news(&panel, "working", cx);
        news(&panel, "blocked", cx);
        news(&panel, "blocked", cx);
        let label = model.read_with(cx, |m, _| {
            let notice = m.notice().unwrap();
            assert_eq!(notice.body, "Checking the cart");
            let title = notice.title.as_ref().unwrap();
            assert!(title.ends_with("Needs you"));
            format!("notice: {title}")
        });
        let at = cx.debug_bounds(label.leak()).unwrap().center();
        cx.simulate_click(at, Default::default());
        clicked(&model, &panel, cx);
    }

    fn status(
        model: &Entity<Model>,
        chat: &str,
        turn: u64,
        status: AgentStatus,
        cx: &mut VisualTestContext,
    ) {
        cx.update(|_, cx| {
            model.update(cx, |m, cx| {
                let mut row = m.desk.row(chat).cloned().unwrap_or_default();
                row.chat = chat.into();
                row.opened = 8;
                row.turn = turn;
                row.status = status;
                row.agent = "codex".into();
                row.folder = "/shop".into();
                row.session = Some("unique-session".into());
                row.title = serde_json::from_value(
                    json!({"words":format!("Private first line: /shop/secret {chat}")}),
                )
                .unwrap();
                let rows = serde_json::from_value(json!({
                    "is": "rows", "revision": [0, 0], "rows": [row]
                }))
                .unwrap();
                m.hear([client::Word::News(rows)], cx);
            })
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn only_a_retired_chat_card_leaves_the_stack(cx: &mut TestAppContext) {
        let (model, panel, mut window) = open(NotificationDelivery::InApp, cx);
        let cx = &mut window;
        cx.update(|w, cx| {
            w.activate_window();
            model.update(cx, |m, cx| m.say("Other message".into(), cx));
        });
        cx.run_until_parked();
        news(&panel, "working", cx);
        news(&panel, "blocked", cx);
        let text = |cx: &VisualTestContext| {
            model.read_with(cx, |m, _| {
                m.notice().map(|n| n.body.clone()).unwrap_or_default()
            })
        };
        assert_eq!(text(cx), "Checking the cart");
        for chat in ["shop-a", "shop-b"] {
            status(&model, chat, 1, AgentStatus::Working, cx);
            status(&model, chat, 1, AgentStatus::Blocked, cx);
            assert!(text(cx).ends_with(chat));
        }
        status(&model, "shop-b", 2, AgentStatus::Working, cx);
        assert!(text(cx).ends_with("shop-a"), "{}", text(cx));
        cx.update(|_, cx| model.update(cx, |m, cx| m.go(desk::Page::Chat("shop-a".into()), cx)));
        cx.run_until_parked();
        assert_eq!(text(cx), "Checking the cart");
        status(&model, "shop-b", 2, AgentStatus::Idle, cx);
        assert!(text(cx).ends_with("shop-b"));
        cx.update(|_, cx| {
            model.update(cx, |m, cx| {
                let rows = serde_json::from_value(
                    json!({"is":"rows","revision":[0,0],"rows":[],"gone":["shop-b"]}),
                )
                .unwrap();
                m.hear([client::Word::News(rows)], cx);
            })
        });
        cx.run_until_parked();
        assert_eq!(text(cx), "Checking the cart");
        let label = model.read_with(cx, |m, _| {
            format!("notice: {}", m.notice().unwrap().title.as_ref().unwrap())
        });
        let at = cx.debug_bounds(label.leak()).unwrap().center();
        cx.simulate_click(at, Default::default());
        cx.run_until_parked();
        assert_eq!(
            model.read_with(cx, |m, _| m.desk.page.clone()),
            desk::Page::Terminal("one".into())
        );
        assert_eq!(
            panel.read_with(cx, |p, _| p.groups["one"].active.clone()),
            "two"
        );
        assert_eq!(text(cx), "Other message");
    }

    #[gpui::test]
    fn a_chat_notification_expires_on_the_next_turn_and_only_opens_its_own_thread(
        cx: &mut TestAppContext,
    ) {
        let (model, panel, mut window) = open(NotificationDelivery::System, cx);
        let cx = &mut window;
        let post = |turn, next, cx: &mut VisualTestContext| {
            status(&model, "shop-alert", turn, next, cx);
        };
        post(1, AgentStatus::Working, cx);
        assert!(cx.delivered_system_notifications().is_empty());
        post(1, AgentStatus::Blocked, cx);
        let all = cx.delivered_system_notifications();
        assert_eq!(all.len(), 1);
        let first = &all[0];
        assert_eq!(&*first.title, "Codex · Needs you");
        assert!(first.body.is_empty());
        assert!(!first.tag.contains("shop") && !first.tag.contains("unique-session"));
        assert_eq!(panel.read_with(cx, |p, _| p.alerts.badge), 1);
        post(2, AgentStatus::Working, cx);
        assert_eq!(panel.read_with(cx, |p, _| p.alerts.badge), 0);
        assert!(cx.delivered_system_notifications().is_empty());
        cx.simulate_system_notification_response(SystemNotificationResponse {
            tag: first.tag.clone(),
            action_id: None,
        });
        cx.run_until_parked();
        assert_eq!(
            model.read_with(cx, |m, _| m.desk.page.clone()),
            desk::Page::New
        );
        post(2, AgentStatus::Blocked, cx);
        let all = cx.delivered_system_notifications();
        assert_eq!(all.len(), 1);
        assert_ne!(all[0].tag, first.tag);
        cx.simulate_system_notification_response(SystemNotificationResponse {
            tag: all[0].tag.clone(),
            action_id: None,
        });
        cx.run_until_parked();
        assert_eq!(
            model.read_with(cx, |m, _| m.desk.page.clone()),
            desk::Page::Chat("shop-alert".into())
        );
        assert!(cx.delivered_system_notifications().is_empty());
    }

    #[gpui::test]
    fn a_system_click_can_only_focus_the_pane_that_posted_it(cx: &mut TestAppContext) {
        let (model, panel, mut window) = open(NotificationDelivery::System, cx);
        let cx = &mut window;
        let click = |cx: &mut VisualTestContext| {
            let all = cx.delivered_system_notifications();
            assert_eq!(all.len(), 1);
            let tag = all[0].tag.clone();
            assert!(!tag.contains("two"));
            cx.simulate_system_notification_response(SystemNotificationResponse {
                tag,
                action_id: None,
            });
            cx.run_until_parked();
        };
        news(&panel, "working", cx);
        news(&panel, "done", cx);
        cx.update(|_, cx| {
            panel.update(cx, |p, cx| {
                p.main.insert("two".into(), pane("two", cx));
            })
        });
        click(cx);
        assert_eq!(
            model.read_with(cx, |m, _| m.desk.page.clone()),
            desk::Page::New
        );
        assert!(model.read_with(cx, |m, _| m.notice().unwrap().body.contains("no longer")));
        let at = cx.debug_bounds("notice: It didn't work").unwrap().center();
        cx.simulate_click(at, Default::default());
        cx.run_until_parked();
        news(&panel, "working", cx);
        news(&panel, "done", cx);
        click(cx);
        clicked(&model, &panel, cx);
        assert_eq!(cx.shown_system_notifications().len(), 2);
    }
}
