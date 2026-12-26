//! Actual executable composition: no configuration/credentials/host are required offline.
#[path = "storage_admin/conversion.rs"]
mod conversion;

use milkdrift_blueprint::WorkflowId;
use milkdrift_persistence::{
    TimestampMillis, WorkflowCommandAcceptance, WorkflowCommit, WorkflowCommitOutcome,
    WorkflowSnapshot, WorkflowStore,
};
use milkdrift_redb_store::{RedbStore, offline::EXECUTION_DIRECTORY};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn admin(root: &Path, scratch: &Path, args: &[&str]) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_milkdrift-daemon"))
        .env_remove("MILKDRIFT_DAEMON_CONFIG")
        .args(["storage-admin", "--root"])
        .arg(root)
        .arg("--scratch")
        .arg(scratch)
        .args(args)
        .output()
}

fn report(root: &Path, scratch: &Path, args: &[&str]) -> TestResult<Value> {
    let output = admin(root, scratch, args)?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut envelope: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(envelope.get("kind"), Some(&json!("inspection_report")));
    assert_eq!(envelope.get("execution_authorized"), Some(&json!(false)));
    Ok(envelope.get_mut("report").ok_or("missing report")?.take())
}

fn seed_maximum_receipts(root: &Path) -> TestResult<(String, [String; 2])> {
    // The storage contract permits wider identities than authenticated daemon requests.
    // The final byte distinguishes the commands even with a common 1,027-byte key prefix.
    let actor = "α".repeat(256);
    let keys = ["β", "γ"].map(|suffix| format!("{}{suffix}", "β".repeat(255)));
    let writer = RedbStore::open(root)?;
    for (generation, key) in [1, 2].into_iter().zip(&keys) {
        let outcome = writer.commit_workflow(WorkflowCommit {
            method_activation: None,
            project_guard: None,
            project_id: None,
            expected_generation: (generation == 2).then_some(1),
            released_pins: Default::default(),
            lineage_changes: Default::default(),
            input_bindings: Vec::new(),
            task_rows: Default::default(),
            snapshot: WorkflowSnapshot {
                load: None,
                work_index: None,
                workflow: WorkflowId::new("receipt-pages")?,
                generation,
                title: "Offline receipt inspection".into(),
                description: String::new(),
                owner_actor: actor.clone(),
                updated_at: TimestampMillis::new(generation),
                document: json!({"generation": generation}),
                input_heads: Default::default(),
                task_bytes: 0,
                entered_invocations: Vec::new(),
                managed_executions: Vec::new(),
                activity: Default::default(),
                unentered_output_bytes: 0,
                open_outputs: Default::default(),
                reserved_bytes: 0,
                reserved_receipts: 0,
            },
            command: Some(WorkflowCommandAcceptance {
                actor: actor.clone(),
                key: key.clone(),
                reserved_action: None,
                canonical_request: serde_json::to_vec(&json!({"command": key}))?,
                result: json!({"generation": generation}),
            }),
        })?;
        assert!(matches!(outcome, WorkflowCommitOutcome::Applied(Some(_))));
    }
    Ok((actor, keys))
}

#[test]
fn receipt_records_resume_after_a_maximum_key() -> TestResult {
    let parent = milkdrift_redb_store::testing::private_offline_directory()?;
    let root = parent.path().join("source");
    let (actor, [first, second]) = seed_maximum_receipts(&root)?;
    let mut args = vec!["records", "--family", "receipts", "--limit", "1"];
    let page = report(&root, parent.path(), &args)?;
    let cursor = page
        .pointer("/data/next")
        .and_then(Value::as_str)
        .ok_or("missing receipt cursor")?;
    assert!(cursor.len() <= 8192);
    args.extend(["--after", cursor]);
    let last = report(&root, parent.path(), &args)?;
    assert_eq!(last.pointer("/data/next"), Some(&Value::Null));
    for (page, key, generation) in [(&page, first, 1), (&last, second, 2)] {
        let records = page
            .pointer("/data/records")
            .and_then(Value::as_array)
            .ok_or("missing receipt records")?;
        let [receipt] = records.as_slice() else {
            return Err("expected one receipt per page".into());
        };
        assert_eq!(receipt.get("type"), Some(&json!("receipt")));
        assert_eq!(receipt.get("actor"), Some(&json!(actor)));
        assert_eq!(receipt.get("command"), Some(&json!(key)));
        assert_eq!(receipt.get("generation"), Some(&json!(generation)));
    }
    Ok(())
}

#[test]
fn scan_and_guarded_backup_cover_maximum_receipt_keys() -> TestResult {
    let parent = milkdrift_redb_store::testing::private_offline_directory()?;
    let root = parent.path().join("source");
    seed_maximum_receipts(&root)?;
    let before = fs::read(root.join("milkdrift.redb"))?;
    // One workflow and its first receipt fill the page, leaving the second receipt to resume.
    let first = report(
        &root,
        parent.path(),
        &["scan", "--limit", "2", "--hash-artifacts"],
    )?;
    assert_eq!(first.pointer("/data/documents_checked"), Some(&json!(2)));
    let cursor = first
        .pointer("/data/next")
        .and_then(Value::as_str)
        .ok_or("missing scan cursor")?;
    assert!(cursor.len() <= 8192);
    let wrong_mode = admin(&root, parent.path(), &["scan", "--after", cursor])?;
    assert!(!wrong_mode.status.success());
    assert!(String::from_utf8_lossy(&wrong_mode.stderr).contains("hash mode"));
    let last = report(
        &root,
        parent.path(),
        &["scan", "--hash-artifacts", "--after", cursor],
    )?;
    assert_eq!(last.pointer("/data/next"), Some(&Value::Null));
    for page in [&first, &last] {
        assert_eq!(page.pointer("/data/failures"), Some(&json!([])));
    }
    let remaining = last
        .pointer("/data/documents_checked")
        .and_then(Value::as_u64)
        .ok_or("missing scan count")?;
    assert!(
        remaining >= 2,
        "second receipt and accounting row must be checked"
    );

    let backup = parent.path().join("backup");
    let copy = report(
        &root,
        parent.path(),
        &["backup", "--destination", backup.to_str().ok_or("path")?],
    )?;
    let verified = report(&backup, parent.path(), &["verify-backup"])?;
    assert_eq!(copy.get("data"), Some(&verified));
    assert_eq!(verified.get("copy_complete"), Some(&json!(true)));
    assert_eq!(
        verified.get("documents_checked"),
        Some(&json!(2 + remaining))
    );
    assert_eq!(verified.get("integrity_failures"), Some(&json!(0)));
    assert!(RedbStore::open(&backup).is_err());
    assert_eq!(before, fs::read(root.join("milkdrift.redb"))?);
    Ok(())
}

#[test]
fn maintenance_binary_inspects_backs_up_restores_and_refuses_existing_destination() -> TestResult {
    let parent = milkdrift_redb_store::testing::private_offline_directory()?;
    let root = parent.path().join("source");
    let writer = RedbStore::open(&root)?;
    assert!(!admin(&root, parent.path(), &["overview"])?.status.success());
    drop(writer);
    let before = fs::read(root.join("milkdrift.redb"))?;
    for args in [
        vec!["overview"],
        vec!["records", "--family", "workflows", "--limit", "1"],
        vec!["records", "--family", "receipts"],
        vec!["records", "--family", "peer-tombstones"],
        vec!["scan", "--hash-artifacts"],
    ] {
        report(&root, parent.path(), &args)?;
    }
    let backup = parent.path().join("backup");
    let restored = parent.path().join("restored");
    let output = admin(
        &root,
        parent.path(),
        &["backup", "--destination", backup.to_str().ok_or("path")?],
    )?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        admin(&backup, parent.path(), &["verify-backup"])?
            .status
            .success()
    );
    let output = admin(
        &backup,
        parent.path(),
        &["restore", "--destination", restored.to_str().ok_or("path")?],
    )?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !admin(
            &backup,
            parent.path(),
            &["restore", "--destination", restored.to_str().ok_or("path")?]
        )?
        .status
        .success()
    );
    assert!(RedbStore::open(&restored).is_err());
    assert_eq!(before, fs::read(root.join("milkdrift.redb"))?);
    assert_eq!(before, fs::read(restored.join("milkdrift.redb"))?);
    Ok(())
}

#[test]
fn maintenance_refuses_hard_links_to_the_database_and_unfinished_work() -> TestResult {
    let parent = milkdrift_redb_store::testing::private_offline_directory()?;
    let root = parent.path().join("source");
    drop(RedbStore::open(&root)?);
    let database = root.join("milkdrift.redb");
    let before = fs::read(&database)?;
    let backup = parent.path().join("backup");
    let copy = ["backup", "--destination", backup.to_str().ok_or("path")?];
    let alias = parent.path().join("outside-source");

    let refused = |args: &[&str]| -> TestResult {
        let output = admin(&root, parent.path(), args)?;
        assert!(!output.status.success(), "accepted {args:?}");
        assert!(output.stdout.is_empty());
        // A current store would also fail legacy conversion at the schema check.
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("one hard link"),
            "{args:?} failed with {error}"
        );
        assert!(!backup.try_exists()?);
        assert_eq!(before, fs::read(&database)?);
        Ok(())
    };

    fs::hard_link(&database, &alias)?;
    refused(&["overview"])?;
    refused(&["check-legacy-tasks"])?;
    refused(&copy)?;
    assert_eq!(before, fs::read(&alias)?);
    fs::remove_file(&alias)?;
    report(&root, parent.path(), &["overview"])?;

    let relative = Path::new(EXECUTION_DIRECTORY).join("partial.log");
    let work = root.join(&relative);
    fs::create_dir(root.join(EXECUTION_DIRECTORY))?;
    fs::write(&work, b"unfinished")?;
    fs::hard_link(&work, &alias)?;
    refused(&copy)?;
    assert_eq!(fs::read(&work)?, b"unfinished");
    assert_eq!(fs::read(&alias)?, b"unfinished");
    fs::remove_file(alias)?;

    let copied = report(&root, parent.path(), &copy)?;
    let verified = report(&backup, parent.path(), &["verify-backup"])?;
    assert_eq!(copied.get("data"), Some(&verified));
    assert_eq!(fs::read(backup.join(relative))?, b"unfinished");
    assert_eq!(before, fs::read(database)?);
    Ok(())
}

#[test]
fn maintenance_parsing_and_missing_roots_never_initialize_storage() -> TestResult {
    let parent = milkdrift_redb_store::testing::private_offline_directory()?;
    let root = parent.path().join("missing");
    for args in [
        vec!["overview"],
        vec!["records", "--family", "grants"],
        vec!["records", "--family", "workflows", "--limit", "0"],
        vec!["scan", "--limit", "129"],
        vec!["run", "--run", "unknown", "--maximum-events", "0"],
    ] {
        let output = admin(&root, parent.path(), &args)?;
        assert!(!output.status.success());
        assert!(!root.exists());
    }
    Ok(())
}
