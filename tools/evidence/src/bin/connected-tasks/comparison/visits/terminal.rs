//! A new non-JSON CLI process for each choice. Keep the actual terminal
//! text from this controlled fixture so a reviewer can check what was visible.
use super::{WEB_GOAL, load, save, single};
use crate::comparison::micros;
use milkdrift_control_protocol::tasks::WorkflowReceipt;
use milkdrift_evidence::{
    EvidenceResult,
    application::{CliRunner, ensure, required_text, run_command},
};
use serde_json::{Value, json};
use std::{
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

fn read(runner: &CliRunner, args: &[&str], exit: i32, expected: &str) -> EvidenceResult<Value> {
    let start = Instant::now();
    let result = run_command(
        Command::new(&runner.executable)
            .arg("--endpoint")
            .arg(&runner.endpoint)
            .arg("--token-file")
            .arg(&runner.token_file)
            .args(["--timeout-secs", "8", "workflow"])
            .args(args),
        None,
        Duration::from_secs(10),
    )?;
    let elapsed_us = micros(start)?;
    ensure(
        result.status.code() == Some(exit),
        "unexpected terminal workflow outcome",
    )?;
    let text = if exit == 0 {
        result.stdout
    } else {
        result.stderr
    };
    ensure(
        text.len() <= 65_536 && text.contains(expected),
        "missing or excessive terminal evidence",
    )?;
    Ok(json!({"workflow":args, "exit":exit, "elapsed_us":elapsed_us, "text":text}))
}

pub(super) fn find(root: &Path, runner: &CliRunner, receipt: &WorkflowReceipt) -> EvidenceResult {
    let id = &receipt.workflow_id;
    let list = read(runner, &["list", "--search", WEB_GOAL], 0, id)?;
    let recovered = read(runner, &["receipt", &receipt.request_id], 0, id)?;
    let first = read(
        runner,
        &["result", id],
        0,
        "A slow display and a slow commit",
    )?;
    save(root, "cli-first.json", &[list, recovered, first])
}

pub(super) fn select(root: &Path, runner: &CliRunner, next: &WorkflowReceipt) -> EvidenceResult {
    let id = &next.workflow_id;
    let task = single(next)?;
    // Repeat the one-task command after a second task has settled. The
    // terminal must refuse to choose an answer on behalf of the reviewer.
    let ambiguous = read(runner, &["result", id], 2, "workflow show")?;
    let review = read(runner, &["show", id], 0, task)?;
    let result = read(
        runner,
        &["result", id, task],
        0,
        "first paint of that revision",
    )?;
    save(root, "cli-selection.json", &[ambiguous, review, result])
}

pub(super) fn review(root: &Path, runner: &CliRunner, file: &str) -> EvidenceResult {
    let workflow = required_text(&load(root, "investigation.json")?, &["workflow"])?;
    let page = read(runner, &["show", &workflow], 0, "Generation")?;
    save(root, file, &page)
}
