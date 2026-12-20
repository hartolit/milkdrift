use super::*;
use milkdrift_redb_store::{offline::INSPECTION_MARKER, testing::private_offline_directory};

fn refused(root: &Path, scratch: &Path, args: &[&str], reason: &str) -> TestResult {
    let output = admin(root, scratch, args)?;
    let message = String::from_utf8_lossy(&output.stderr);
    // A parser rejection would never exercise the storage owner.
    assert_eq!(output.status.code(), Some(1), "{args:?} returned {message}");
    assert!(output.stdout.is_empty());
    assert!(message.contains(reason), "{args:?} returned {message}");
    Ok(())
}

#[test]
fn prepare_refuses_current_storage_without_initializing_a_destination() -> TestResult {
    let parent = private_offline_directory()?;
    let root = parent.path().join("source");
    let destination = parent.path().join("converted");
    drop(RedbStore::open(&root)?);
    let database = root.join("milkdrift.redb");
    let before = fs::read(&database)?;
    refused(
        &root,
        parent.path(),
        &[
            "prepare-task-conversion",
            "--destination",
            destination.to_str().ok_or("destination path")?,
        ],
        "offline conversion requires physical",
    )?;
    assert!(!destination.try_exists()?);
    assert!(!root.join(INSPECTION_MARKER).try_exists()?);
    assert_eq!(fs::read(database)?, before);
    assert_eq!(fs::read_dir(parent.path())?.count(), 1);
    Ok(())
}

#[test]
fn activation_checks_both_digest_arguments_and_keeps_an_ordinary_backup_guarded() -> TestResult {
    let parent = private_offline_directory()?;
    let root = parent.path().join("source");
    let backup = parent.path().join("backup");
    let destination = backup.to_str().ok_or("backup path")?;
    drop(RedbStore::open(&root)?);
    let before = fs::read(root.join("milkdrift.redb"))?;
    let digest = blake3::hash(&before).to_string();
    let copy = report(
        &root,
        parent.path(),
        &["backup", "--destination", destination],
    )?;
    assert_eq!(copy.get("source_database_blake3"), Some(&json!(digest)));
    let marker = backup.join(INSPECTION_MARKER);
    let guard = fs::read(&marker)?;
    let activate = |source: &str, target: &str, reason: &str| {
        refused(
            &root,
            parent.path(),
            &[
                "activate-task-conversion",
                "--destination",
                destination,
                "--source-digest",
                source,
                "--destination-digest",
                target,
            ],
            reason,
        )
    };
    activate("bad", &digest, "invalid conversion database digest")?;
    activate(&digest, "bad", "invalid conversion database digest")?;
    activate(&digest, &digest, "offline conversion requires physical")?;
    assert_eq!(fs::read(marker)?, guard);
    assert!(!root.join(INSPECTION_MARKER).try_exists()?);
    assert_eq!(fs::read(root.join("milkdrift.redb"))?, before);
    assert_eq!(fs::read(backup.join("milkdrift.redb"))?, before);
    assert!(RedbStore::open(&backup).is_err());
    let verified = report(&backup, parent.path(), &["verify-backup"])?;
    assert_eq!(copy.get("data"), Some(&verified));
    Ok(())
}
