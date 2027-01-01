//! All providers share the same question card. Keep their option values in the
//! original request, so a saved question can be answered after an engine restart.
use super::permissions::{response, selected};
use super::*;
use talk::{Act, AskWhat, Choice, Question, StepState};

#[derive(PartialEq)]
enum Style {
    Cursor,
    Grok,
    Qwen,
    Pick,
    Schema,
}
struct Field {
    card: Question,
    ids: Vec<Value>,
    kind: String,
    custom: bool,
}
impl Field {
    fn new(id: String, prompt: &str, header: &str, many: bool) -> Self {
        Self {
            card: Question {
                id,
                header: header.into(),
                text: prompt.trim().into(),
                many,
                attachments: false,
                options: vec![],
            },
            ids: vec![],
            kind: String::new(),
            custom: false,
        }
    }
    fn add(&mut self, label: &str, about: &str, id: Value) {
        if label.trim().is_empty() {
            return;
        }
        self.card.options.push(Choice {
            label: label.into(),
            about: about.into(),
        });
        self.ids.push(id);
    }
    fn schema(key: &str, spec: &Value, root: &Value, message: &str) -> Self {
        let kind = text(spec, "type");
        let title = text(spec, "title");
        let prompt = [text(spec, "description"), title, message, key]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or(key);
        let mut f = Self::new(
            key.into(),
            prompt,
            if title == prompt { "" } else { title },
            kind == "array",
        );
        f.custom = root[format!("{key}_custom")].is_object();
        f.kind = kind.into();
        if kind == "boolean" {
            f.add("Yes", "", json!(true));
            f.add("No", "", json!(false));
        } else {
            let item = if f.card.many { &spec["items"] } else { spec };
            if let Some(options) = ["oneOf", "anyOf", "enum"]
                .iter()
                .find_map(|k| item[k].as_array().filter(|a| !a.is_empty()))
            {
                for option in options {
                    let id = option.get("const").unwrap_or(option);
                    let label = option["title"]
                        .as_str()
                        .or_else(|| id.as_str())
                        .map(str::to_owned)
                        .unwrap_or_else(|| id.to_string());
                    f.add(&label, text(option, "description"), id.clone());
                }
            }
        }
        let free = if f.custom {
            &root[format!("{key}_custom")]
        } else {
            spec
        };
        f.card.attachments = (f.custom || f.card.options.is_empty())
            && free["type"] == "string"
            && free["format"].is_null()
            && free["enum"].is_null()
            && free["const"].is_null()
            && free["writeOnly"] != true
            && free["isSecret"] != true;
        f
    }
    fn simplify(&mut self) {
        if let Some((head, rest)) = self.card.text.split_once('\n') {
            let lines = rest
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>();
            if !head.is_empty()
                && !lines.is_empty()
                && lines.len() == self.card.options.len()
                && lines.iter().zip(&self.card.options).all(|(line, o)| {
                    line.strip_prefix(&o.label).is_some_and(|tail| {
                        tail.is_empty() || tail.starts_with([':', ' ', '–', '-'])
                    })
                })
            {
                self.card.text = head.to_owned();
            }
        }
    }
}
pub(super) struct Form {
    style: Style,
    fields: Vec<Field>,
}
impl Form {
    pub fn parse(line: &Value) -> Option<Self> {
        let method = text(line, "method");
        let p = &line["params"];
        let call = &p["toolCall"];
        let meta = &call["_meta"];
        let style = match method {
            "elicitation/create" if p["mode"] != "url" => Style::Schema,
            "session/request_permission"
                if meta["qwenInteractionKind"] == "user_question"
                    || list(&p["options"]).any(|o| o["optionId"] == "__ask_question_skip__") =>
            {
                if meta["qwenQuestions"].is_array() {
                    Style::Qwen
                } else {
                    Style::Pick
                }
            }
            _ if matches!(
                method.rsplit('/').next(),
                Some("ask_question" | "ask_user_question")
            ) =>
            {
                if method.starts_with("cursor/") {
                    Style::Cursor
                } else {
                    Style::Grok
                }
            }
            _ => return None,
        };
        let mut fields = Vec::new();
        match style {
            Style::Pick => {
                let words = list(&call["content"])
                    .find_map(|b| b["content"]["text"].as_str())
                    .unwrap_or_else(|| text(call, "title"));
                let mut field = Field::new("0".into(), words, "", false);
                for o in list(&p["options"]).filter(|o| {
                    o["kind"] == "allow_once" && o["optionId"] != "__ask_question_skip__"
                }) {
                    field.add(text(o, "name"), "", o["optionId"].clone());
                }
                fields.push(field)
            }
            Style::Schema => {
                let props = &p["requestedSchema"]["properties"];
                for (id, spec) in props.as_object().into_iter().flatten() {
                    if id
                        .strip_suffix("_custom")
                        .is_some_and(|prefix| props[prefix].is_object())
                    {
                        continue;
                    }
                    fields.push(Field::schema(id, spec, props, text(p, "message")));
                }
            }
            _ => {
                let rows = if style == Style::Qwen {
                    &meta["qwenQuestions"]
                } else {
                    &p["questions"]
                };
                for (n, item) in list(rows).enumerate() {
                    let id = item["id"]
                        .as_str()
                        .filter(|_| style != Style::Qwen)
                        .map(str::to_owned)
                        .unwrap_or_else(|| n.to_string());
                    let prompt = item["question"]
                        .as_str()
                        .unwrap_or_else(|| text(item, "prompt"));
                    let mut field = Field::new(
                        id,
                        prompt,
                        text(item, "header"),
                        item["multiSelect"] == true || item["allowMultiple"] == true,
                    );
                    for o in list(&item["options"]) {
                        let label = o.as_str().unwrap_or_else(|| text(o, "label"));
                        field.add(
                            label,
                            text(o, "description"),
                            o.get("id").cloned().unwrap_or_else(|| label.into()),
                        );
                    }
                    field.card.attachments = matches!(style, Style::Qwen | Style::Grok)
                        && item["isSecret"] != true
                        && item["allowCustom"] != false;
                    fields.push(field);
                }
            }
        }
        for f in &mut fields {
            f.simplify()
        }
        Some(Self { style, fields })
    }
    fn cancel(&self) -> Value {
        match self.style {
            Style::Schema => json!({"action":"cancel"}),
            Style::Grok => json!({"outcome":"cancelled"}),
            _ => selected(None),
        }
    }
    pub fn answer(&self, answer: &Answer) -> Value {
        let Answer::Chosen(map) = answer else {
            return self.cancel();
        };
        let mut data = json!({});
        let mut notes = json!({});
        let mut rows = vec![];
        for f in &self.fields {
            let q = &f.card;
            let Some(values) = map.get(&q.id).filter(|v| !v.is_empty()) else {
                return self.cancel();
            };
            let mut ids = Vec::new();
            let mut labels = Vec::new();
            let mut words = Vec::new();
            for s in values {
                if let Some(i) = q.options.iter().position(|o| o.label == *s) {
                    ids.push(f.ids[i].clone());
                    labels.push(s.as_str());
                } else if !s.trim().is_empty() {
                    words.push(s.as_str());
                }
            }
            let own = words.join(", ");
            match self.style {
                Style::Pick => return selected(ids.first().and_then(Value::as_str)),
                Style::Qwen => data[&q.id] = values.join(", ").into(),
                Style::Cursor => {
                    if ids.is_empty() {
                        return self.cancel();
                    }
                    rows.push(json!({"questionId":q.id,"selectedOptionIds":ids}))
                }
                Style::Grok => {
                    if !own.is_empty() {
                        notes[&q.text] = json!({"notes":own});
                        if labels.is_empty() {
                            labels.push("Other")
                        }
                    }
                    data[&q.text] = if q.many {
                        json!(labels)
                    } else {
                        json!(labels.first())
                    };
                }
                Style::Schema => {
                    if !own.is_empty() {
                        if f.custom {
                            data[format!("{}_custom", q.id)] = own.into();
                        } else {
                            let value = match f.kind.as_str() {
                                "integer" => own.trim().parse::<i64>().ok().map(Value::from),
                                "number" => own
                                    .trim()
                                    .parse::<f64>()
                                    .ok()
                                    .filter(|v| v.is_finite())
                                    .map(Value::from),
                                "boolean" => own.trim().parse::<bool>().ok().map(Value::from),
                                _ => Some(own.into()),
                            };
                            let Some(v) = value else { return self.cancel() };
                            ids.push(v);
                        }
                    }
                    if !ids.is_empty() {
                        data[&q.id] = if q.many { json!(ids) } else { ids.remove(0) };
                    }
                }
            }
        }
        match self.style {
            Style::Cursor => json!({"outcome":{"outcome":"answered","answers":rows}}),
            Style::Grok => {
                let mut result = json!({"outcome":"accepted","answers":data});
                if notes != json!({}) {
                    result["annotations"] = notes;
                }
                result
            }
            Style::Qwen => {
                let mut result = selected(Some("proceed_once"));
                result["answers"] = data;
                result
            }
            Style::Pick => self.cancel(),
            Style::Schema => json!({"action":"accept","content":data}),
        }
    }
}

impl Acp {
    pub(super) fn interaction(&mut self, line: &Value, out: &mut Heard) -> bool {
        let p = &line["params"];
        let current = self.current(p)
            || (p.get("sessionId").is_none()
                && self.active.is_some()
                && !self.cancelled
                && line["method"] != "session/request_permission");
        if let Some(form) = Form::parse(line) {
            if current && !form.fields.is_empty() {
                let questions = form.fields.into_iter().map(|f| f.card).collect();
                self.wait_for(line, AskWhat::Questions { questions }, out);
            } else {
                self.replies.push_back(response(line, form.cancel()));
            }
            return true;
        }
        let method = text(line, "method").rsplit('/').next().unwrap_or("");
        let result = match method {
            "create_plan" | "exit_plan_mode" if current => {
                let plan = ["plan", "planContent", "overview"]
                    .iter()
                    .map(|k| text(p, k).trim())
                    .find(|s| !s.is_empty());
                if let Some(plan) = plan {
                    let id = format!(
                        "{}:plan:{}",
                        self.active.as_deref().unwrap_or_default(),
                        line["id"]
                    );
                    out.tell(Event::Step {
                        id: id.clone(),
                        act: Act::plan(plan),
                        edits: vec![],
                    });
                    out.tell(Event::StepEnded {
                        id,
                        state: StepState::Done,
                        out: String::new(),
                        edits: None,
                        pictures: vec![],
                        answers: vec![],
                    });
                }
                if method == "create_plan" && plan.is_some() {
                    json!({"outcome":{"outcome":"accepted"}})
                } else {
                    json!({"outcome":"abandoned","feedback":"Wait for the user's next message before acting on this plan."})
                }
            }
            "start_turn" if current => json!({"accepted":true}),
            "drainMidTurnQueue" => json!({"messages":[],"hasQueuedPrompt":false}),
            _ => return false,
        };
        self.replies.push_back(response(line, result));
        true
    }
}
