use super::*;
use crate::{schema::METHOD_OPERATIONS, task::receipt_key};
use milkdrift_authority::ActorRef;
use milkdrift_blueprint::WorkflowId;
use redb::Database;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn every_adopted_withdrawal_fits_at_the_last_byte_even_as_the_revision_gains_a_digit() -> TestResult
{
    let root = tempfile::tempdir()?;
    let db = Database::create(root.path().join("receipts.redb"))?;
    let write = db.begin_write()?;
    let mut receipts = write.open_table(METHOD_OPERATIONS)?;
    let mut history = History {
        revision: 999,
        operations: 999,
        bytes: MAX_METHOD_HISTORY_BYTES,
        ..History::default()
    };
    let account = charge(ACCOUNT, &json::encode(&history, "method history")?)?;
    history.bytes = MAX_METHOD_HISTORY_BYTES
        .checked_sub(account)
        .ok_or("account")?;
    let ordinary = json::encode(&history, "method history")?;
    assert_eq!(
        add(charge(ACCOUNT, &ordinary)?, history.bytes)?,
        MAX_METHOD_HISTORY_BYTES
    );
    let mut pending = MAX_METHOD_USES as u64;
    history.check(add(2, pending)?, &ordinary)?;
    history.adopted = Some(
        (0..MAX_METHOD_USES)
            .map(|i| (format!("{i:0128}"), None))
            .collect(),
    );
    for index in 0..MAX_METHOD_USES {
        let op = MethodOperation {
            actor: ActorRef::new("a".repeat(192))?,
            key: format!(
                "{}{}",
                "\\".repeat(index),
                "\"".repeat(512_usize.checked_sub(index).ok_or("key")?)
            ),
            // Cover the most expensive JSON byte-array encoding for
            // every byte, even though a real request contains punctuation.
            canonical_request: vec![255; MAX_METHOD_WITHDRAWAL_REQUEST_BYTES],
            id: format!("{index:0128}"),
            generation: u64::MAX,
            workflow: Some(WorkflowId::new("w".repeat(128))?),
            workflow_generation: Some(u64::MAX),
        };
        let key = receipt_key(op.actor.as_str(), &op.key)?;
        history.withdraw(&op)?;
        history.operation(&mut receipts, &op, &key, false)?;
        pending = pending.checked_sub(1).ok_or("queue")?;
        let bytes = json::encode(&history, "method history")?;
        history.check(add(2, pending)?, &bytes)?;
        assert_eq!(
            add(history.revision, history.spent())?,
            add(1000, index as u64)?
        );
        assert_eq!(history.operations, 999);
    }
    // A fresh use must cover its own reservation. None of the consumed
    // allowances is available, even though there are ordinary slots left.
    let bytes = json::encode(&history, "method history")?;
    assert!(matches!(
        history.check(3, &bytes),
        Err(PersistenceError::Bounds {
            location: "method.history_bytes",
            ..
        })
    ));
    Ok(())
}
