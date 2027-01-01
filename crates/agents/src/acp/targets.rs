//! ACP reports file names in locations, diff blocks and tool-specific arguments.
use super::*;
use std::path::{Component, Path};
use talk::Edit;

#[derive(Default)]
pub(super) struct Targets<'a> {
    pub paths: Vec<&'a str>,
    pub edits: Vec<Edit>,
    uncertain: bool,
}

impl<'a> Targets<'a> {
    fn push(&mut self, value: &'a Value) {
        if let Some(path) = value.as_str().filter(|p| !p.trim().is_empty()) {
            self.paths.push(path);
        } else {
            self.uncertain = true;
        }
    }
    fn input(&mut self, value: &'a Value) {
        let Some(fields) = value.as_object() else {
            self.uncertain |= !value.is_null();
            return;
        };
        for (name, field) in fields {
            let name = name.to_ascii_lowercase().replace('_', "");
            match name.as_str() {
                "files" | "paths" | "filepaths" | "changes" | "edits" => {
                    let Some(rows) = field.as_array() else {
                        self.uncertain = true;
                        continue;
                    };
                    for row in rows {
                        if row.is_string() {
                            self.push(row);
                        } else {
                            let before = self.paths.len();
                            self.input(row);
                            self.uncertain |= self.paths.len() == before;
                        }
                    }
                }
                "command" | "commands" | "cmd" | "script" | "patch" | "patchtext" | "workdir"
                | "cwd" => self.uncertain = true,
                "file" | "filename" | "target" | "source" | "destination" | "uri" | "from"
                | "to" => self.push(field),
                _ if name.ends_with("path") || name.ends_with("file") => self.push(field),
                _ if field.is_object() => self.input(field),
                _ => {}
            }
        }
    }
    pub fn include(&mut self, tool: &'a Value) {
        // Text decoded for display is not a structured permission request.
        if tool["displayInput"] == true || tool["kind"].as_str().is_some_and(|k| k != "edit") {
            self.uncertain = true
        }
        for loc in list(&tool["locations"]) {
            self.push(&loc["path"]);
        }
        for item in list(&tool["content"]).filter(|v| v["type"] == "diff") {
            self.push(&item["path"]);
            if let Some(path) = item["path"]
                .as_str()
                .or_else(|| self.paths.first().copied())
            {
                let (old, new) = (text(item, "oldText"), text(item, "newText"));
                // Some adapters put fragments of the file headers into a creation diff.
                let (old, new) = if old == "-- /dev/null" {
                    (
                        "",
                        new.strip_prefix("++ b/")
                            .and_then(|s| s.split_once('\n'))
                            .map_or(new, |(_, body)| body),
                    )
                } else {
                    (old, new)
                };
                self.edits.push(Edit::of(path, old, new));
            }
        }
        for key in ["locations", "content"] {
            self.uncertain |= !tool[key].is_null() && !tool[key].is_array();
        }
        let input = &tool["rawInput"];
        let start = self.paths.len();
        self.input(input);
        if self.edits.is_empty()
            && let Some(path) = self.paths.get(start).or(self.paths.first())
        {
            let from = |keys: &[&str]| keys.iter().find_map(|k| input[k].as_str());
            let actual = &tool["rawOutput"];
            let patch = [
                &actual["metadata"]["diff"],
                &actual["diff"],
                &input["diff"],
                &input["patch"],
            ]
            .into_iter()
            .filter_map(Value::as_str)
            .find(|p| p.contains("@@ -"));
            if let Some(patch) = patch {
                self.edits.push(Edit::from_patch(path, patch));
            } else {
                let old = from(&["old_string", "oldString", "oldText", "old_str", "old_text"]);
                let new = from(&[
                    "new_string",
                    "newString",
                    "newText",
                    "new_str",
                    "new_text",
                    "content",
                    "file_text",
                ]);
                if old.is_some() || new.is_some() {
                    self.edits.push(Edit::of(
                        path,
                        old.unwrap_or_default(),
                        new.unwrap_or_default(),
                    ));
                }
            }
        }
    }
    pub fn inside(&self, folder: &str, safe: &dyn Fn(&Path) -> bool) -> bool {
        !self.uncertain
            && !self.paths.is_empty()
            && self.paths.iter().all(|p| {
                if p.contains(['\\', ':', '\0']) || p.starts_with(['~', '$']) {
                    return false;
                }
                let path = Path::new(p);
                let relative = if path.is_absolute() {
                    let Ok(rel) = path.strip_prefix(folder) else {
                        return false;
                    };
                    rel
                } else {
                    path
                };
                let mut pieces = relative.components();
                if pieces.clone().next() == Some(Component::CurDir) {
                    pieces.next();
                }
                let relative = pieces.as_path();
                relative.file_name().is_some()
                    && relative
                        .components()
                        .all(|part| matches!(part, Component::Normal(_)))
                    && safe(relative)
            })
    }
}
