//! A model answer can describe a command that never ran. Publish outcomes
//! from the host's own process boundary, independently of that answer.
use super::{AdapterError, adapter_error, rejected};
use milkdrift_capability::TerminalStatus;
use milkdrift_runtime::ExecutionDispatch;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) const NAME: &str = ExecutionDispatch::COMMAND_RESULTS;
pub(super) const MEDIA: &str = ExecutionDispatch::COMMAND_RESULTS_MEDIA;
pub(super) const MAX_BYTES: u64 = 8192;
pub(super) const SUCCESS: &str = ExecutionDispatch::SUCCESSFUL_COMMAND;
pub(super) const SUCCESS_MEDIA: &str = "application/json";
const SUCCESS_BYTES: u64 = 128;

pub(super) fn port() -> crate::TaskAuthoringPort {
    crate::TaskAuthoringPort {
        name: NAME.into(),
        label: "Command results (include last output excerpt)".into(),
        required: false,
        accepts_artifacts: true,
        media_type: Some(MEDIA.into()),
        max_bytes: MAX_BYTES,
    }
}

pub(super) fn validate_success(
    output: &milkdrift_blueprint::TaskOutputDeclaration,
) -> Result<(), AdapterError> {
    if output.max_bytes < SUCCESS_BYTES
        || output
            .media_type
            .as_deref()
            .is_some_and(|media| media != SUCCESS_MEDIA)
    {
        return Err(rejected(
            "Successful command evidence needs at least 128 bytes and the application/json media type",
        ));
    }
    Ok(())
}

// Sixteen status rows always fit in 2 KiB. Reserve those rows ahead of
// excerpt space, including when a task asks for a smaller publication.
pub(super) fn validate(
    limit: Option<&milkdrift_blueprint::TaskOutputDeclaration>,
) -> Result<(), AdapterError> {
    if let Some(output) = limit
        && (output.max_bytes < 2048
            || output
                .media_type
                .as_deref()
                .is_some_and(|media| media != MEDIA))
    {
        return Err(rejected(
            "Command results need at least 2048 bytes and the command results media type",
        ));
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Commands {
    rows: Vec<Value>,
    last: BTreeMap<&'static str, Option<String>>,
}

impl Commands {
    // A previous success cannot satisfy a later failed check. Only the
    // host's final process observation can supply this required output.
    pub(super) fn last_success(&self) -> Option<&Value> {
        self.rows
            .last()
            .filter(|row| row.get("status") == Some(&json!(TerminalStatus::Success)))
    }

    pub(super) fn observe(
        &mut self,
        call: u32,
        tool: u32,
        status: TerminalStatus,
        outputs: &BTreeMap<&str, Value>,
        include_text: bool,
    ) {
        self.rows
            .push(json!({"call":call,"tool":tool,"status":status}));
        self.last.clear();
        // Keep only the last command's selected result fields. Arguments,
        // file tools, provider messages and arbitrary artifacts stay out.
        if include_text {
            for name in ["worker_result", "stdout", "stderr"] {
                if let Some(output) = outputs.get(name) {
                    let text = output.get("text").and_then(Value::as_str);
                    self.last.insert(name, text.map(str::to_owned));
                    if name == "worker_result" {
                        break;
                    }
                }
            }
        }
    }

    pub(super) fn encode(&self, allowance: Option<u64>) -> Result<Vec<u8>, AdapterError> {
        let limit = allowance.unwrap_or(MAX_BYTES).min(MAX_BYTES);
        let mut tail = if allowance.is_some() { 4096_usize } else { 0 };
        loop {
            let mut last_output = BTreeMap::new();
            if allowance.is_some() {
                for (name, value) in &self.last {
                    let excerpt = value.as_ref().map(|text| {
                        let start = text.ceil_char_boundary(text.len().saturating_sub(tail));
                        json!({"text":text.get(start..),"omitted_bytes":start})
                    });
                    last_output.insert(name, excerpt);
                }
            }
            let bytes = serde_json::to_vec(&json!({
                "schema_version":1,"commands":self.rows,"last_output":last_output
            }))
            .map_err(adapter_error)?;
            if u64::try_from(bytes.len()).is_ok_and(|size| size <= limit) {
                return Ok(bytes);
            }
            if tail == 0 {
                return Err(rejected(
                    "command outcomes exceed the declared output allowance",
                ));
            }
            tail >>= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use milkdrift_blueprint::TaskOutputDeclaration;

    #[test]
    fn only_observed_process_outcomes_are_reported_and_text_is_opt_in()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut commands = Commands::default();
        let data = BTreeMap::from([
            ("worker_result", json!({"text":"test failed"})),
            ("unrelated", json!({"text":"private"})),
        ]);
        let empty: Value = serde_json::from_slice(&commands.encode(None)?)?;
        assert_eq!(empty.get("commands"), Some(&json!([])));
        commands.observe(2, 1, TerminalStatus::Failure, &data, false);
        let report: Value = serde_json::from_slice(&commands.encode(None)?)?;
        assert_eq!(
            report.get("commands"),
            Some(&json!([{"call":2,"tool":1,"status":"failure"}]))
        );
        assert_eq!(report.get("last_output"), Some(&json!({})));
        commands.observe(3, 1, TerminalStatus::Failure, &data, true);
        let report: Value = serde_json::from_slice(&commands.encode(Some(MAX_BYTES))?)?;
        assert_eq!(
            report.get("last_output"),
            Some(&json!({"worker_result":{"text":"test failed","omitted_bytes":0}}))
        );
        commands.observe(4, 0, TerminalStatus::Success, &BTreeMap::new(), true);
        let report: Value = serde_json::from_slice(&commands.encode(Some(MAX_BYTES))?)?;
        assert_eq!(
            report.pointer("/commands/2/status"),
            Some(&json!("success"))
        );
        assert_eq!(report.get("last_output"), Some(&json!({})));
        Ok(())
    }

    #[test]
    fn utf8_tails_preserve_outcomes_and_account_for_omitted_bytes()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut commands = Commands::default();
        let text = "λ🦀\n\0".repeat(3000);
        let data = BTreeMap::from([
            ("stdout", json!({"text":text})),
            ("stderr", json!({"text":null})),
        ]);
        for n in 1..=milkdrift_runtime::StepAccount::MAX_TOOL_CALLS {
            commands.observe(n, 15, TerminalStatus::Cancelled, &data, true);
        }
        let bytes = commands.encode(Some(2048))?;
        assert!(bytes.len() <= 2048);
        let report: Value = serde_json::from_slice(&bytes)?;
        assert_eq!(
            report
                .get("commands")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(16)
        );
        assert_eq!(report.pointer("/last_output/stderr"), Some(&Value::Null));
        let offset = report
            .pointer("/last_output/stdout/omitted_bytes")
            .and_then(Value::as_u64)
            .ok_or("missing omission count")?;
        assert!(offset > 0);
        let tail = report
            .pointer("/last_output/stdout/text")
            .and_then(Value::as_str)
            .ok_or("missing excerpt")?;
        assert!(!tail.is_empty());
        assert_eq!(text.get(usize::try_from(offset)?..), Some(tail));
        Ok(())
    }

    #[test]
    fn only_a_successful_last_process_supplies_the_receipt()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut commands = Commands::default();
        assert!(commands.last_success().is_none());
        for status in [
            TerminalStatus::Failure,
            TerminalStatus::Cancelled,
            TerminalStatus::Rejected,
            TerminalStatus::Uncertain,
        ] {
            commands.observe(1, 0, TerminalStatus::Success, &BTreeMap::new(), false);
            assert!(commands.last_success().is_some());
            commands.observe(2, 0, status, &BTreeMap::new(), false);
            assert!(commands.last_success().is_none());
        }
        commands.observe(
            u32::MAX,
            u32::MAX,
            TerminalStatus::Success,
            &BTreeMap::new(),
            false,
        );
        let receipt = commands.last_success().ok_or("missing successful retry")?;
        assert!(u64::try_from(serde_json::to_vec(receipt)?.len())? <= SUCCESS_BYTES);
        Ok(())
    }

    #[test]
    fn reject_insufficient_space_and_wrong_output_type_before_entry() {
        let mut output = TaskOutputDeclaration {
            required: false,
            media_type: Some(MEDIA.into()),
            max_bytes: 2047,
        };
        assert!(validate(Some(&output)).is_err());
        output.max_bytes = 2048;
        assert!(validate(Some(&output)).is_ok());
        output.media_type = Some("text/plain".into());
        assert!(validate(Some(&output)).is_err());
        assert!(validate_success(&output).is_err());
        output.media_type = Some(SUCCESS_MEDIA.into());
        output.max_bytes = SUCCESS_BYTES - 1;
        assert!(validate_success(&output).is_err());
        output.max_bytes = SUCCESS_BYTES;
        assert!(validate_success(&output).is_ok());
    }
}
