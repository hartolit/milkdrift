//! A new non-JSON CLI process for each choice. Keep the actual terminal
//! text from this controlled fixture so a reviewer can check what was visible.
use super::{VisitCli, WEB_GOAL, load, run_probe, save, single};
use crate::comparison::micros;
use milkdrift_control_protocol::tasks::WorkflowReceipt;
use milkdrift_evidence::{
    EvidenceResult,
    application::{ensure, required_text},
};
use serde_json::{Value, json};
use std::{
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

fn read(runner: &VisitCli, args: &[&str], exit: i32, expected: &str) -> EvidenceResult<Value> {
    let start = Instant::now();
    let result = run_probe(
        Command::new(&runner.cli.executable)
            .arg("--endpoint")
            .arg(&runner.cli.endpoint)
            .arg("--token-file")
            .arg(&runner.cli.token_file)
            .args(["--timeout-secs", "8", "workflow"])
            .args(args),
        Duration::from_secs(10),
        runner.deadline,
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

pub(super) fn find(root: &Path, runner: &VisitCli, receipt: &WorkflowReceipt) -> EvidenceResult {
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

pub(super) fn select(root: &Path, runner: &VisitCli, next: &WorkflowReceipt) -> EvidenceResult {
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

pub(super) fn review(root: &Path, runner: &VisitCli, file: &str) -> EvidenceResult {
    let workflow = required_text(&load(root, "investigation.json")?, &["workflow"])?;
    let page = read(runner, &["show", &workflow], 0, "Generation")?;
    save(root, file, &page)
}
