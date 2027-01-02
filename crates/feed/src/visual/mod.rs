//! Native implementation of the visual format of herdr-kit
//! 2566b4ce7b71f0618f932f6798fbb02423a8b470 (MIT, see THIRD-PARTY-NOTICES).
//! The source is declarative. No scripts, network or file access.

pub(crate) mod chart;
mod formula;
use crate::lang::book as tr;
pub(crate) use formula::number;
use formula::{Expr, truth};
use serde_json::Value;
use std::{cell::RefCell, collections::HashMap, rc::Rc};

type Result<T> = std::result::Result<T, String>;
pub(crate) type Scope = HashMap<String, Value>;
pub(crate) const MAX: usize = 100_000;
pub(crate) fn too_big() -> String {
    tr::VISUAL_TOO_LARGE.get().into()
}
pub(crate) fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
pub(crate) fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.as_f64().unwrap_or_default().to_string(),
        Value::Bool(v) => v.to_string(),
        _ => String::new(),
    }
}
pub(crate) fn num(v: &Value, unit: &str) -> String {
    match v {
        Value::Bool(true) => tr::YES.get().into(),
        Value::Bool(false) => tr::NO.get().into(),
        Value::String(s) if !s.is_empty() => s.clone(),
        Value::Number(n) => format_number(n.as_f64().unwrap_or_default(), unit, false),
        _ => "–".into(),
    }
}
pub(crate) fn format_number(v: f64, unit: &str, short: bool) -> String {
    if !v.is_finite() {
        return "–".into();
    }
    let a = v.abs();
    let (a, d, suffix) = if short && a >= 1e9 {
        (a / 1e9, 1, tr::BILLION_ABBR.get())
    } else if short && a >= 1e6 {
        (a / 1e6, 1, tr::MILLION_ABBR.get())
    } else if short && a >= 1e4 {
        (a / 1e3, 1, tr::THOUSAND_ABBR.get())
    } else {
        (
            a,
            if a >= 1000. {
                0
            } else if a >= 100. {
                1
            } else if a >= 1. || a == 0. {
                2
            } else {
                (2. - a.log10().floor()).min(8.) as usize
            },
            "",
        )
    };
    let raw = format!("{a:.d$}");
    let (whole, part) = raw.split_once('.').unwrap_or((&raw, ""));
    let part = part.trim_end_matches('0');
    let mut out = String::new();
    if v < 0. && (whole != "0" || !part.is_empty()) {
        out.push('−')
    }
    let currency = matches!(unit, "$" | "€" | "£");
    if currency {
        out.push_str(unit)
    }
    for (i, c) in whole.char_indices() {
        if i != 0 && (whole.len() - i).is_multiple_of(3) {
            out.push_str(tr::GROUP_SEPARATOR.get())
        }
        out.push(c);
    }
    if !part.is_empty() {
        out.push_str(tr::DECIMAL_SEPARATOR.get());
        out.push_str(part)
    }
    out.push_str(suffix);
    if !currency && !unit.is_empty() {
        out.push(' ');
        out.push_str(unit)
    }
    out
}

pub(crate) enum Control {
    Choice(Vec<String>),
    Switch,
    Slider { min: f64, max: f64, step: f64 },
}
pub(crate) struct Input {
    pub id: String,
    pub label: String,
    pub unit: String,
    pub control: Control,
    pub initial: Value,
}
impl Input {
    fn read(v: &Value) -> Result<Option<Self>> {
        let id = text(&v["id"]);
        if !id.starts_with(|c: char| c == '_' || c.is_alphabetic())
            || !id.chars().all(|c| c == '_' || c.is_alphanumeric())
        {
            return Ok(None);
        }
        let label = v.get("label").map(text).unwrap_or_else(|| id.clone());
        let options: Vec<_> = list(&v["options"]).iter().take(8).map(text).collect();
        let initial = &v["value"];
        let (control, initial) = if let Some(first) = options.first() {
            let val = text(initial);
            let val = if options.contains(&val) {
                val
            } else {
                first.clone()
            };
            (Control::Choice(options), Value::String(val))
        } else if initial.is_boolean() {
            (Control::Switch, initial.clone())
        } else {
            let error = || format!("{label} – {}", tr::INVALID_RANGE.get());
            let bound = |k: &str, default| {
                if v[k].is_null() {
                    Ok(default)
                } else {
                    number(&v[k]).ok_or_else(error)
                }
            };
            let min = bound("min", 0.)?;
            let max = bound("max", 100.)?.max(min + 1e-9);
            let span = max - min;
            if !span.is_finite() || span <= 0. {
                return Err(error());
            }
            let step = number(&v["step"]).filter(|n| *n > 0.).unwrap_or(
                if span >= 10. && span.fract() == 0. {
                    1.
                } else {
                    span / 100.
                },
            );
            (
                Control::Slider { min, max, step },
                number(initial).unwrap_or(min).clamp(min, max).into(),
            )
        };
        Ok(Some(Self {
            id,
            label,
            unit: text(&v["unit"]),
            control,
            initial,
        }))
    }
}

pub(crate) struct Spec {
    pub inputs: Vec<Input>,
    title: String,
    vars: Vec<(String, Value)>,
    body: Vec<Value>,
    fixed: RefCell<Fixed>,
}
pub(crate) struct Scene {
    pub title: String,
    pub body: Vec<Rc<Block>>,
}
pub(crate) struct Block {
    pub id: usize,
    pub data: Value,
    pub nested: Vec<Vec<Rc<Block>>>,
    pub chart: Option<chart::Chart>,
}
impl Spec {
    pub fn read(source: &str) -> Result<Self> {
        if source.len() > MAX && source.chars().count() > MAX {
            return Err(too_big());
        }
        let mut v: Value = serde_json::from_str(source)
            .map_err(|e| format!("{} – {e}", tr::INVALID_JSON.get()))?;
        let inputs = list(&v["inputs"])
            .iter()
            .take(8)
            .filter_map(|v| Input::read(v).transpose())
            .collect::<Result<_>>()?;
        let vars = v["let"]
            .as_object()
            .into_iter()
            .flatten()
            .take(60)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let (title, body) = if v["type"].is_string() {
            if let Some(o) = v.as_object_mut() {
                o.remove("inputs");
                o.remove("let");
            }
            (String::new(), vec![v])
        } else {
            let title = text(&v["title"]);
            let body = if v.is_array() {
                v
            } else {
                v.get_mut("body").map(Value::take).unwrap_or_default()
            };
            (
                title,
                match body {
                    Value::Array(a) => a,
                    _ => vec![],
                },
            )
        };
        if body.is_empty() {
            return Err(tr::NO_BLOCKS_IN_BODY.get().into());
        }
        Ok(Self {
            inputs,
            title,
            vars,
            body,
            fixed: RefCell::default(),
        })
    }
    pub fn scene(&self, changed: &Scope) -> Result<Scene> {
        let mut fixed = self.fixed.borrow_mut();
        let language = crate::lang::is_russian();
        if fixed.russian != language {
            fixed.blocks.clear();
            fixed.russian = language;
        }
        let mut cx = Count {
            fixed: &mut fixed.blocks,
            scope: Scope::new(),
            blocks: 0,
            left: 1_000_000,
            work: 2_000_000,
        };
        for i in &self.inputs {
            cx.scope.insert(
                i.id.clone(),
                changed.get(&i.id).unwrap_or(&i.initial).clone(),
            );
        }
        for (k, v) in &self.vars {
            let val = cx.value(v)?;
            if val.is_object() || val.is_array() {
                return Err(tr::EXPECTED_SCALAR.get().into());
            }
            cx.scope.insert(k.clone(), val);
        }
        let title = cx.fill(&self.title)?;
        let body = cx.body(&self.body, 0)?;
        Ok(Scene { title, body })
    }
}

/// A static leaf owns one copy of its chart data across edits. The
/// block number alone is not enough: an earlier conditional container
/// may start working after an input fixes an invalid formula.
#[derive(Default)]
struct Fixed {
    russian: bool,
    blocks: HashMap<usize, Ready>,
}
struct Ready {
    source: Value,
    block: Rc<Block>,
    cost: usize,
}

fn constant(v: &Value) -> bool {
    match v {
        Value::String(s) => !s.trim_start().starts_with('=') && !s.contains('{'),
        Value::Object(o) => !o.contains_key("if") && o.values().all(constant),
        Value::Array(a) => a.iter().all(constant),
        _ => true,
    }
}

struct Count<'a> {
    fixed: &'a mut HashMap<usize, Ready>,
    scope: Scope,
    blocks: usize,
    left: usize,
    work: usize,
}
impl Count<'_> {
    fn charge(&mut self, n: usize) -> Result<()> {
        self.left = self.left.checked_sub(n).ok_or_else(too_big)?;
        Ok(())
    }
    fn value(&mut self, v: &Value) -> Result<Value> {
        if let Some(s) = v.as_str().and_then(|s| s.trim_start().strip_prefix('=')) {
            let v = Expr::parse(s)?.eval(&self.scope, None)?;
            self.charge(v.as_str().map_or(0, str::len))?;
            Ok(v)
        } else {
            Ok(v.clone())
        }
    }
    fn fill(&mut self, s: &str) -> Result<String> {
        let mut out = String::new();
        let mut rest = s;
        while let Some((head, tail)) = rest.split_once('{') {
            out.push_str(head);
            let end = tail
                .chars()
                .take(201)
                .position(|c| matches!(c, '{' | '}' | '\n'));
            if let Some(pos) = end
                .and_then(|n| tail.char_indices().nth(n))
                .filter(|(_, c)| *c == '}')
                .map(|(p, _)| p)
                && let Ok(v) = Expr::parse(&tail[..pos]).and_then(|e| e.eval(&self.scope, None))
            {
                let expanded = num(&v, "");
                self.charge(expanded.len())?;
                out.push_str(&expanded);
                rest = &tail[pos + 1..];
            } else {
                out.push('{');
                rest = tail;
            }
        }
        out.push_str(rest);
        Ok(out)
    }
    fn prepared(&mut self, id: usize, v: &Value, depth: usize) -> Result<Option<Rc<Block>>> {
        if let Some(hit) = self.fixed.get(&id).filter(|r| r.source == *v) {
            let (block, cost) = (hit.block.clone(), hit.cost);
            // Reuse is an optimisation only. Cached material still counts
            // against the same expansion bound as on the first frame.
            self.charge(cost)?;
            return Ok(Some(block));
        }
        let initial = self.left;
        let result = self.block(id, v, depth)?.map(Rc::new);
        if let Some(block) = &result
            && block.nested.is_empty()
            && constant(v)
        {
            self.fixed.insert(
                id,
                Ready {
                    source: v.clone(),
                    block: block.clone(),
                    cost: initial - self.left,
                },
            );
        }
        Ok(result)
    }

    fn body(&mut self, src: &[Value], depth: usize) -> Result<Vec<Rc<Block>>> {
        if depth >= 3 {
            return Err(tr::NESTED_TOO_DEEP.get().into());
        }
        let mut blocks = Vec::new();
        for v in src {
            self.blocks += 1;
            if self.blocks > 80 {
                return Err(tr::TOO_MANY_BLOCKS.get().into());
            }
            let id = self.blocks;
            match self.prepared(id, v, depth) {
                Ok(Some(b)) => blocks.push(b),
                Ok(None) => {}
                Err(error) => blocks.push(Rc::new(Block {
                    id,
                    data: serde_json::json!({"type":"fault","text":error}),
                    nested: vec![],
                    chart: None,
                })),
            }
        }
        Ok(blocks)
    }
    fn expand(&mut self, v: &mut Value, key: &str, depth: usize) -> Result<()> {
        if depth > 6 {
            return Err(tr::INVALID_DATA.get().into());
        }
        match v {
            Value::String(s)
                if matches!(
                    key,
                    "value" | "delta" | "values" | "rows" | "from" | "to" | "at" | "x"
                ) && s.trim_start().starts_with('=') =>
            {
                *v = self.value(v)?
            }
            Value::String(s) if s.contains('{') => *s = self.fill(s)?,
            Value::Array(a) => {
                for item in a {
                    self.expand(item, key, depth + 1)?
                }
            }
            Value::Object(o) => {
                for (k, item) in o {
                    self.expand(item, k, depth + 1)?
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn block(&mut self, id: usize, src: &Value, depth: usize) -> Result<Option<Block>> {
        let kind = src["type"]
            .as_str()
            .ok_or_else(|| tr::MISSING_BLOCK_TYPE.get().to_string())?;
        let mut data = src.clone();
        let mut nested = vec![];
        let mut chart = None;
        let mut visible = true;
        if let Some(cond) = src.get("if") {
            let enabled = if let Some(s) = cond.as_str() {
                let expr = s.trim_start();
                Expr::parse(expr.strip_prefix('=').unwrap_or(expr))?.eval(&self.scope, None)?
            } else {
                cond.clone()
            };
            visible = truth(&enabled);
        }
        let fields: &[(&str, usize)] = match kind {
            "text" => &[],
            "stats" | "cards" | "ask" | "tabs" => &[("items", 8)],
            "columns" => &[("items", 4)],
            "steps" | "share" | "spans" => &[("items", 40)],
            "table" => &[("columns", 12), ("rows", 300)],
            "heat" => &[("x", 60), ("y", 40), ("values", 40)],
            "flow" => &[("nodes", 40), ("edges", 120)],
            "chart" => &[("series", 8), ("lines", 4)],
            _ => return Err(format!("{} {kind}", tr::UNKNOWN_BLOCK.get())),
        };
        for &(name, cap) in fields {
            if !matches!(name, "rows" | "edges" | "lines") && list(&data[name]).is_empty() {
                return Err(format!("{kind} – {} {name}", tr::EMPTY_LIST.get()));
            }
            if let Some(a) = data[name].as_array_mut() {
                a.truncate(cap)
            }
        }
        if matches!(kind, "tabs" | "columns") {
            for item in data["items"].as_array_mut().unwrap() {
                let children = if item.is_array() {
                    item.take()
                } else if let Some(body) = item.get_mut("body") {
                    body.take()
                } else {
                    Value::Array(vec![item.take()])
                };
                nested.push(self.body(list(&children), depth + 1)?);
            }
        }
        if !visible {
            return Ok(None);
        }
        if kind == "chart" {
            chart = Some(self.chart(&data)?);
            data["series"] = Value::Null;
            data["x"] = Value::Null;
        }
        self.expand(&mut data, "", 0)?;
        // A unit is repeated for each value and copied again into tooltips.
        if kind == "table" {
            for c in list(&data["columns"]) {
                self.charge(text(&c["unit"]).len() * list(&data["rows"]).len())?;
            }
        }
        if let Some(chart) = &chart {
            self.charge(text(&data["unit"]).len() * chart.labels.len() * chart.series.len())?;
        }
        Ok(Some(Block {
            id,
            data,
            nested,
            chart,
        }))
    }
}
#[cfg(test)]
mod tests;
