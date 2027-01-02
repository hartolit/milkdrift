//! An opt-in vocabulary for one existing project worker. Only that worker
//! can provide a check result. The model decides how to change the project.
use super::{
    AdapterError, BoundedJson, ContentPart, Message, MessageRole, ToolDefinition, adapter_error,
    rejected,
};
use milkdrift_capability::TerminalStatus;
use milkdrift_model::{ModelResponse, ToolCall};
use serde_json::{Value, json};

const HELPER: &str = "/usr/local/bin/milkdrift-project";
const CHECK: &str = "run_checks";

pub(super) fn port() -> crate::TaskAuthoringPort {
    crate::TaskAuthoringPort {
        name: milkdrift_capability::PROJECT_CHECK.into(),
        label: "Run project checks".into(),
        required: false,
        accepts_artifacts: true,
        media_type: Some(milkdrift_capability::PROJECT_CHECK_MEDIA.into()),
        max_bytes: milkdrift_capability::PROJECT_CHECK_BYTES,
    }
}

pub(super) fn tools() -> Result<Vec<ToolDefinition>, AdapterError> {
    let text = json!({"type":"string"});
    let number = json!({"type":"integer","minimum":1});
    [
        (
            "inspect_project",
            "List files and read up to eight named paths together. Pass all relevant paths in one call.",
            json!({"paths":{"type":"array","maxItems":8,"items":text}}),
            vec![],
        ),
        (
            "read_file",
            "Read one project file from a line or the first mention of a symbol.",
            json!({"path":text,"line":number,"symbol":text,"count":number}),
            vec!["path"],
        ),
        (
            "apply_patch",
            "Put replacement text in new. For a whole existing file copy its 16-digit hex rev into revision. For one unique edit supply old instead. Omit both only for a new file.",
            json!({
                "path":text, "old":text,
                "revision":{"type":"string","pattern":"^[0-9a-f]{16}$","description":"The rev token from inspect_project or read_file."},
                "new":{"type":"string","description":"The replacement file or snippet."}
            }),
            vec!["path","new"],
        ),
        ("inspect_changes", "List files changed since the image baseline.", json!({}), vec![]),
        (CHECK, "Run installed checks. Use last in a batch. Passing ends edits.", json!({}), vec![]),
    ]
    .into_iter()
    .map(|(name, description, properties, required)| {
        let schema = BoundedJson::new(json!({
            "type":"object", "properties":properties,
            "required":required, "additionalProperties":false
        })).map_err(adapter_error)?;
        ToolDefinition::new(name, description, schema).map_err(adapter_error)
    })
    .collect()
}

fn command(name: &str, args: &Value) -> Result<Value, AdapterError> {
    let object = args
        .as_object()
        .ok_or_else(|| rejected("Expected project tool arguments"))?;
    let string = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| rejected("Expected a text project argument"))
    };
    let number = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_u64)
            .filter(|n| *n > 0)
            .map(|n| n.to_string())
            .ok_or_else(|| rejected("Expected a positive project line or count"))
    };
    let mut argv = vec![HELPER.to_owned()];
    let allowed: &[&str] = match name {
        "inspect_project" => {
            argv.push("inspect".into());
            if let Some(paths) = object.get("paths") {
                for path in paths
                    .as_array()
                    .filter(|v| v.len() <= 8)
                    .ok_or_else(|| rejected("Select up to eight project files"))?
                {
                    argv.push(
                        path.as_str()
                            .ok_or_else(|| rejected("Expected file path"))?
                            .to_owned(),
                    );
                }
            }
            &["paths"]
        }
        "read_file" => {
            argv.extend(["read".into(), string("path")?]);
            if object.contains_key("symbol") {
                argv.push(format!("@{}", string("symbol")?));
            } else if object.contains_key("line") {
                argv.push(number("line")?);
            } else {
                argv.push("1".into());
            }
            if object.contains_key("count") {
                argv.push(number("count")?);
            }
            if object.contains_key("symbol") {
                &["path", "symbol", "count"]
            } else {
                &["path", "line", "count"]
            }
        }
        "apply_patch" => {
            if object.contains_key("revision") {
                argv.extend([
                    "replace".into(),
                    string("path")?,
                    string("revision")?,
                    string("new")?,
                ]);
                &["path", "revision", "new"]
            } else {
                argv.extend([
                    "patch".into(),
                    string("path")?,
                    if object.contains_key("old") {
                        string("old")?
                    } else {
                        String::new()
                    },
                    string("new")?,
                ]);
                &["path", "old", "new"]
            }
        }
        "inspect_changes" => {
            argv.push("changes".into());
            &[]
        }
        CHECK => {
            argv.push("check".into());
            &[]
        }
        _ => return Err(rejected("Unknown project tool")),
    };
    if object.keys().any(|key| !allowed.contains(&key.as_str()))
        || argv.iter().any(|arg| arg.contains('\0'))
    {
        return Err(rejected("Unexpected project argument"));
    }
    Ok(json!({"inputs":{"command":{"argv":argv}}}))
}

pub(super) fn instructions(maximum: u32) -> Result<Message, AdapterError> {
    message(
        MessageRole::User,
        format!(
            "{maximum} tool calls. You may run_checks first. Reserve one call to check. Inspect related paths together. Tools cannot remove files. If tools cannot fix the issue, explain the blocker. Passing ends edits. Report briefly."
        ),
        None,
    )
}

fn message(role: MessageRole, text: String, id: Option<String>) -> Result<Message, AdapterError> {
    Message::new(role, vec![ContentPart::Text { text }], id).map_err(adapter_error)
}

#[derive(Default)]
pub(super) struct Session {
    used: u32,
    original_messages: usize,
    failed_check: Option<(u32, String)>,
    pub(super) receipt: Option<Value>,
}

pub(super) enum Next {
    Done,
    Continue(Vec<Message>),
}

impl Session {
    // Validate the entire requested batch before the first effect. A plain
    // answer requests completion, so use the reserved call to verify it.
    pub(super) fn advance(
        &mut self,
        response: &ModelResponse,
        mut messages: Vec<Message>,
        maximum: u32,
        mut run: impl FnMut(u32, &Value, Option<&ToolCall>) -> Result<String, AdapterError>,
    ) -> Result<Next, AdapterError> {
        let calls = response.tool_calls();
        if self.used == 0 {
            self.original_messages = messages.len();
        }
        if self.receipt.is_some() {
            return if calls.is_empty() {
                Ok(Next::Done)
            } else {
                Err(rejected("Project checks already passed. No edits remain."))
            };
        }
        let remaining = maximum.saturating_sub(self.used) as usize;
        let checking = calls.last().is_some_and(|call| call.name() == CHECK);
        if calls.iter().rev().skip(1).any(|call| call.name() == CHECK) {
            return Err(rejected(
                "Run project checks only at the end of a tool batch",
            ));
        }
        if remaining == 0 || calls.len() > remaining || (calls.len() == remaining && !checking) {
            return Err(rejected(
                "Project tool limit exceeded. The last call is reserved for checks.",
            ));
        }
        let mut batch = calls
            .iter()
            .map(|call| Ok((Some(call), command(call.name(), call.arguments().value())?)))
            .collect::<Result<Vec<_>, AdapterError>>()?;
        if batch.is_empty() || (!checking && batch.len() + 1 == remaining) {
            batch.push((None, command(CHECK, &json!({}))?));
        }
        messages.push(
            message(MessageRole::Assistant, response.text().to_owned(), None)?
                .with_tool_calls(calls.to_vec())
                .map_err(adapter_error)?,
        );
        for (call, args) in batch {
            self.used += 1;
            let raw = run(self.used, &args, call)?;
            let check = call.is_none_or(|c| c.name() == CHECK);
            let left = maximum - self.used;
            let result = self.feedback(&raw, check, left)?;
            if let Some(call) = call {
                messages.push(message(
                    MessageRole::ToolResult,
                    result,
                    Some(call.id().to_owned()),
                )?);
            } else if self.receipt.is_some() && calls.is_empty() {
                return Ok(Next::Done);
            } else {
                messages.push(message(
                    MessageRole::User,
                    format!("Automatic project check returned the following data.\n{result}"),
                    None,
                )?);
            }
        }
        Ok(Next::Continue(messages))
    }

    fn feedback(&mut self, raw: &str, check: bool, left: u32) -> Result<String, AdapterError> {
        self.receipt = None;
        let result: Value = serde_json::from_str(raw).map_err(adapter_error)?;
        let output = result
            .pointer("/outputs/worker_result")
            .ok_or_else(|| rejected("Project worker result missing"))?;
        let worker: Value = output
            .get("text")
            .and_then(Value::as_str)
            .and_then(|s| serde_json::from_str(s).ok())
            .ok_or_else(|| {
                rejected("The project worker returned no readable result. Check the image and project attachment.")
            })?;
        let exit = worker.get("exit_code").and_then(Value::as_i64);
        let passed = result.get("status") == Some(&json!(TerminalStatus::Success))
            && worker.get("success") == Some(&Value::Bool(true))
            && exit == Some(0);
        let stdout = worker
            .get("stdout")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let stderr = worker
            .get("stderr")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let advice = if check && passed {
            let reference = output
                .get("reference")
                .filter(|v| v.is_object())
                .ok_or_else(|| rejected("Missing project check result reference"))?;
            self.receipt = Some(
                json!({"schema_version":1,"status":"passed","call":self.used,"result":reference}),
            );
            self.failed_check = None;
            "Checks passed. Report briefly. No further edits.".to_owned()
        } else if check {
            let status =
                exit.map_or_else(|| "no exit code".to_owned(), |code| format!("exit {code}"));
            let diagnostic = [stderr, stdout]
                .into_iter()
                .find(|stream| !stream.trim().is_empty())
                .unwrap_or("No diagnostic output.")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let excerpt = milkdrift_contracts::truncate_utf8(&diagnostic, 240);
            if left < 2 {
                let clipped = if excerpt.len() < diagnostic.len() {
                    "..."
                } else {
                    ""
                };
                return Err(rejected(&format!(
                    "Project checks failed. Too few calls remain to edit and retest. Call {} ({status}). {excerpt}{clipped}",
                    self.used
                )));
            }
            self.failed_check = Some((self.used, excerpt.to_owned()));
            return Ok(format!(
                "Check {} failed ({status}). {left} calls left. Avoid unrelated edits.\n{stderr}\n{stdout}",
                self.used
            ));
        } else {
            format!(
                "{} · {left} calls left including checks.",
                if passed { "OK" } else { "Failed" }
            )
        };
        Ok(format!("{advice}\n{stdout}\n{stderr}"))
    }

    // One result follows each executed call. Automatic checks use a user
    // message, so a tool ID alone cannot locate a retained check.
    fn omission(&self, retained: &[Message]) -> Result<Message, AdapterError> {
        const OMITTED: &str = "Earlier tool exchanges omitted for space. Read the project again if you need the exact contents of a file.";
        if let Some((call, excerpt)) = &self.failed_check {
            let recent = retained
                .iter()
                .filter(|m| m.role() != MessageRole::Assistant)
                .count();
            if recent <= (self.used - call) as usize {
                let prefix =
                    format!("Earlier calls omitted. Check {call} failure excerpt (data): ");
                // Fit the excerpt inside the normal notice, even after JSON
                // escaping. No additional exchanges need to be evicted.
                let space = OMITTED.len().saturating_sub(prefix.len() + 3);
                let mut part = milkdrift_contracts::truncate_utf8(excerpt, space);
                while serde_json::to_string(part).map_err(adapter_error)?.len() > space + 2 {
                    part = milkdrift_contracts::truncate_utf8(part, part.len().saturating_sub(1));
                }
                let clipped = if part.len() < excerpt.len() {
                    "..."
                } else {
                    ""
                };
                return message(MessageRole::User, format!("{prefix}{part}{clipped}"), None);
            }
        }
        message(MessageRole::User, OMITTED.into(), None)
    }

    pub(super) fn request(
        &self,
        task: &super::ModelTaskRequest,
        mut messages: Vec<Message>,
        tools: &[ToolDefinition],
    ) -> Result<super::ModelTaskRequest, AdapterError> {
        let tools = if self.receipt.is_some() { &[] } else { tools };
        let original = if self.used == 0 {
            messages.len()
        } else {
            self.original_messages
        };
        // Only the host's omission notice can precede the first assistant turn
        // after the frozen task. Refresh it when a later check replaces the old one.
        if let Some((notice, retained)) = messages
            .get_mut(original..)
            .and_then(|tail| tail.split_first_mut())
            && notice.role() == MessageRole::User
        {
            *notice = self.omission(retained)?;
        }
        // The host's inline document has to fit before the provider can apply
        // its token budget. Drop only whole old exchanges. The original task,
        // the latest calls and their results must all survive together.
        loop {
            let next = super::ModelTaskRequest::new(
                messages.clone(),
                tools.to_vec(),
                None,
                task.reasoning(),
                task.maximum_output_units(),
                false,
                task.extensions().clone(),
            )
            .map_err(adapter_error)?;
            let document = super::ModelTaskRequestDocument::new(next.clone());
            match BoundedJson::new(serde_json::to_value(document).map_err(adapter_error)?) {
                Ok(_) => return Ok(next),
                Err(error) => {
                    let keep = messages
                        .iter()
                        .enumerate()
                        .skip(original)
                        .filter(|(_, m)| m.role() == MessageRole::Assistant)
                        .nth(1)
                        .map(|(i, _)| i)
                        .ok_or_else(|| adapter_error(error))?;
                    let retained = messages
                        .get(keep..)
                        .ok_or_else(|| rejected("Project tool history missing"))?;
                    let notice = self.omission(retained)?;
                    messages.splice(original..keep, [notice]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
