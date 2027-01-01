//! Optional host picker for the main Codex composer.

use super::{Model, Page};
use gpui::{App, Context, Entity, Window};
use serde_json::{Value, json};
use std::rc::Rc;
use talk::{Model as Model_, Settings, wire::AgentRow};

type Open = dyn Fn(&Entity<Model>, Value, &mut Window, &mut App) -> bool;

#[derive(Default)]
pub(super) struct Picker {
    open: Option<Rc<Open>>,
    token: u64,
    target: Option<(Page, Option<String>)>,
}

impl Model {
    pub fn set_model_picker(
        &mut self,
        open: impl Fn(&Entity<Model>, Value, &mut Window, &mut App) -> bool + 'static,
    ) {
        self.picker.open = Some(Rc::new(open));
        self.picker.target = None;
    }

    fn picker_agent(&self) -> Option<&AgentRow> {
        if self.desk.page.chat().is_some_and(talk::snapshot::is_view) {
            return None;
        }
        self.desk.agent_here().filter(|a| {
            a.agent == "codex" && a.installed && a.acp.is_none() && !a.models.is_empty()
        })
    }

    fn picker_model(&self) -> Option<&Model_> {
        let told = self.here().and_then(|o| o.head.model.as_deref());
        self.desk.model(told)
    }

    pub(crate) fn try_model_picker(to: &Entity<Self>, window: &mut Window, cx: &mut App) -> bool {
        let request = to.update(cx, |m, _| {
            m.picker.target = None;
            let open = m.picker.open.clone()?;
            let agent = m.picker_agent()?;
            let models: Vec<_> = agent.models.iter().map(|model| {
                let speeds: Vec<_> = model.speeds.iter()
                    .map(|(id, name)| json!({"id": id, "name": name}))
                    .collect();
                json!({"id": model.id, "name": model.name, "about": model.about,
                       "efforts": model.efforts, "speeds": speeds})
            }).collect();
            let token = m.picker.token + 1;
            let payload = json!({
                "token": token,
                "catalog": {"models": models, "now": agent.usual, "reset_speed": agent.can.reset_speed},
                "set": m.desk.settings(),
                "actual": m.picker_model().map(|model| &model.id),
            });
            m.picker.token = token;
            m.picker.target = Some((m.desk.page.clone(), m.root()));
            Some((open, payload))
        });
        let Some((open, payload)) = request else {
            return false;
        };
        // The host can read or update this entity synchronously.
        if open(to, payload, window, cx) {
            return true;
        }
        to.update(cx, |m, _| m.picker.target = None);
        false
    }

    pub fn apply_model_choice(&mut self, patch: &Value, cx: &mut Context<Self>) -> bool {
        if patch["token"].as_u64() != Some(self.picker.token)
            || self.picker.target != Some((self.desk.page.clone(), self.root()))
        {
            return false;
        }
        let Some(agent) = self.picker_agent() else {
            return false;
        };
        let Some(set) = checked(
            &agent.models,
            self.picker_model(),
            agent.can.reset_speed,
            self.desk.settings(),
            patch,
        ) else {
            return false;
        };
        self.choose(|s| *s = set, cx);
        true
    }
}

fn checked(
    models: &[Model_],
    current: Option<&Model_>,
    reset_speed: bool,
    mut set: Settings,
    patch: &Value,
) -> Option<Settings> {
    let fields = patch.as_object()?;
    if fields
        .keys()
        .any(|k| !matches!(k.as_str(), "token" | "model" | "effort" | "speed"))
        || !fields.keys().any(|k| k != "token")
    {
        return None;
    }
    let model = if let Some(value) = fields.get("model") {
        let id = value.as_str()?;
        let model = models.iter().find(|m| m.id == id)?;
        set.model = Some(model.id.clone());
        model
    } else {
        current?
    };
    if let Some(value) = fields.get("effort") {
        set.effort = match value {
            Value::Null => None,
            Value::String(e) if model.efforts.contains(e) => Some(e.clone()),
            _ => return None,
        };
    }
    if let Some(value) = fields.get("speed") {
        set.speed = match value {
            Value::Null => None,
            Value::String(s) if s == "default" && reset_speed => Some(s.clone()),
            Value::String(s) if s != "default" && model.speeds.iter().any(|(id, _)| id == s) => {
                Some(s.clone())
            }
            _ => return None,
        };
    }
    Some(set)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_away_from_fast_can_reset_a_model_without_speeds() {
        let models = [Model_ {
            id: "ordinary".into(),
            ..Default::default()
        }];
        let old = Settings {
            speed: Some("fast".into()),
            ..Default::default()
        };
        let patch = json!({"model":"ordinary","speed":"default"});
        let choice = checked(&models, None, true, old, &patch).unwrap();
        assert_eq!(choice.model.as_deref(), Some("ordinary"));
        assert_eq!(choice.speed.as_deref(), Some("default"));
    }

    #[test]
    fn checks_the_target_model_before_changing_any_setting() {
        let models = [Model_ {
            id: "new".into(),
            efforts: vec!["high".into()],
            speeds: vec![("fast".into(), "Fast".into())],
            ..Default::default()
        }];
        let apply = |patch: Value| checked(&models, None, true, Settings::default(), &patch);
        let set = apply(json!({"model":"new","effort":"high","speed":"fast"})).unwrap();
        assert_eq!(set.model.as_deref(), Some("new"));
        assert_eq!(set.effort.as_deref(), Some("high"));
        assert_eq!(set.speed.as_deref(), Some("fast"));
        assert!(apply(json!({"model":"old"})).is_none());
        assert!(apply(json!({"model":"new","effort":"low"})).is_none());
        assert!(apply(json!({"model":"new","speed":"turbo"})).is_none());
        assert!(apply(json!({"model":"new","access":"all"})).is_none());
    }
}
