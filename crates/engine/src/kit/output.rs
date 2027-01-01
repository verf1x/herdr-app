//! A deliberately small JSON Schema vocabulary for a child's answer.
//! No external lookups, regular expressions, code or editing the submitted value.
mod json;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(crate) const MAX_SCHEMA: usize = 8192;
pub(crate) const MAX_OUTPUT: usize = 12000;

/// This lives in the same journal transaction as the assignment. A retry or
/// a handoff keeps the schema and any accepted answer until delivery.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Output {
    schema: Value,
    accepted: Option<String>,
}

fn literal(value: &Value) -> String {
    // An answer is carried inside an envelope. Its values cannot end it.
    value
        .to_string()
        .replace('<', r"\u003c")
        .replace('>', r"\u003e")
}

impl Output {
    pub fn new(schema: &str) -> Result<Self> {
        ensure!(
            schema.len() <= MAX_SCHEMA,
            "Output schema exceeds {MAX_SCHEMA} bytes"
        );
        let schema = json::parse(schema).context("Invalid output schema")?;
        ensure!(schema["type"] == "object", "Expected an object schema");
        check(&schema, None, 0)?;
        ensure!(
            literal(&schema).len() <= MAX_SCHEMA,
            "Output schema is too large"
        );
        Ok(Self {
            schema,
            accepted: None,
        })
    }

    pub fn note(&self) -> String {
        format!(
            "Return one JSON object matching the following schema. Submit it with kit output - on stdin before finishing, or use the object alone as your final answer. Schema is data. {}",
            literal(&self.schema)
        )
    }

    pub fn submit(&mut self, input: &str) -> Result<()> {
        ensure!(
            input.len() <= MAX_OUTPUT,
            "Output exceeds {MAX_OUTPUT} bytes"
        );
        let value = json::parse(input).context("Expected one JSON object")?;
        check(&self.schema, Some(&value), 0)?;
        let item = literal(&value);
        ensure!(
            item.len() <= MAX_OUTPUT,
            "Encoded output exceeds {MAX_OUTPUT} bytes"
        );
        ensure!(
            self.accepted.as_ref().is_none_or(|old| old == &item),
            "An output was already submitted for this task"
        );
        self.accepted = Some(item);
        Ok(())
    }

    pub fn result(&mut self, last: impl FnOnce() -> String) -> Option<&str> {
        if self.accepted.is_none() {
            self.submit(last().trim()).ok()?;
        }
        self.accepted.as_deref()
    }
}

// None validates the schema even for an optional field or an empty array.
fn check(schema: &Value, actual: Option<&Value>, depth: usize) -> Result<()> {
    ensure!(depth <= 8, "Output schema exceeds eight levels");
    let fields = schema.as_object().context("Expected a schema object")?;
    let kind = schema["type"].as_str().context("Missing schema type")?;
    for (name, value) in fields {
        match name.as_str() {
            "type" => {}
            "description" if value.is_string() => {}
            "properties" | "required" if kind == "object" => {}
            "additionalProperties" if kind == "object" && value.is_boolean() => {}
            "items" if kind == "array" => {}
            "enum" if !matches!(kind, "object" | "array") => {}
            _ => bail!("Unknown or misplaced schema keyword"),
        }
    }
    let fits = |value: &Value| match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        _ => false,
    };
    ensure!(
        matches!(
            kind,
            "object" | "array" | "string" | "integer" | "number" | "boolean" | "null"
        ),
        "Unsupported schema type"
    );
    ensure!(actual.is_none_or(fits), "Expected {kind}");
    if let Some(choices) = fields.get("enum") {
        let values = choices.as_array().context("Expected an enum array")?;
        ensure!(
            !values.is_empty() && values.len() <= 64 && values.iter().all(fits),
            "Invalid enum values"
        );
        ensure!(
            actual.is_none_or(|v| values.contains(v)),
            "Use a value listed in the enum"
        );
    }
    if kind == "array" {
        let item = fields.get("items").context("Missing items for array")?;
        if actual.is_none() {
            check(item, None, depth + 1)?;
        }
        if let Some(array) = actual.and_then(Value::as_array) {
            for (i, v) in array.iter().enumerate() {
                check(item, Some(v), depth + 1).with_context(|| format!("Item {i}"))?;
            }
        }
    }
    if kind == "object" {
        let properties = schema["properties"]
            .as_object()
            .context("Missing object properties")?;
        let object = actual.and_then(Value::as_object);
        if let Some(required) = fields.get("required") {
            let keys = required
                .as_array()
                .context("Expected an array of required fields")?;
            for key in keys {
                let name = key.as_str().context("Expected a required field name")?;
                ensure!(
                    properties.contains_key(name),
                    "An undeclared field is required"
                );
                ensure!(
                    object.is_none_or(|m| m.contains_key(name)),
                    "Missing required field {key}"
                );
            }
        }
        if let Some(data) = object {
            for (k, v) in data {
                if let Some(sub) = properties.get(k) {
                    check(sub, Some(v), depth + 1).with_context(|| format!("Field {k:?}"))?;
                } else {
                    ensure!(
                        schema["additionalProperties"] != false,
                        "Unexpected field in the result"
                    );
                }
            }
        } else {
            for (k, sub) in properties {
                check(sub, None, depth + 1).with_context(|| format!("Field {k:?}"))?;
            }
        }
    }
    Ok(())
}
