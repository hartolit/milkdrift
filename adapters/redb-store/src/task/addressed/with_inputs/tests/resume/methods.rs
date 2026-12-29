//! Existing commands and a waiting use can already occupy the entire
//! ordinary allowance. Build those stopped bytes independently of admission.
use super::*;
use crate::{
    schema::{METHOD_CATALOG, METHOD_OPERATIONS},
    task::receipt_key,
};
use milkdrift_persistence::method::{MAX_METHOD_OPERATIONS, MethodUse};

#[derive(serde::Serialize, serde::Deserialize)]
struct PriorHistory {
    revision: u64,
    operations: u64,
    bytes: u64,
    closed: BTreeMap<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    adopted: Option<BTreeMap<String, Option<String>>>,
}

fn queue_request(id: &str) -> TestResult<MethodOperation> {
    Ok(MethodOperation {
        actor: ActorRef::new("actor")?,
        key: format!("queue-{id}"),
        canonical_request: serde_json::to_vec(&("queue", id))?,
        id: id.into(),
        generation: 1,
        workflow: Some(WorkflowId::new("waiting")?),
        workflow_generation: Some(2),
    })
}

fn queue(store: &RedbStore) -> TestResult<MethodUse> {
    let snapshot = create_with_document(store, &task(), &current_document()?)?;
    let (save, method) = prior_method()?;
    store.mutate_method(0, save, MethodMutation::Save(method.clone()))?;
    let expanded = milkdrift_blueprint::method::expand(
        &method.id,
        |_| Some(&method.template),
        &BTreeMap::new(),
    )?;
    let entry = MethodUse {
        id: "pending".into(),
        actor: ActorRef::new("actor")?,
        workflow: snapshot.workflow,
        version: 1,
        method_id: method.id,
        interface: expanded.interface,
        grant_digest: "reviewed grant".into(),
        envelope: "reviewed permissions".into(),
        direction: 0,
        bindings: BTreeMap::new(),
        prerequisites: BTreeMap::new(),
        purpose: "Read the measurement".into(),
        automatic: false,
        reviewer: None,
    };
    store.mutate_method(
        1,
        queue_request(&entry.id)?,
        MethodMutation::Queue(entry.clone()),
    )?;
    Ok(entry)
}

fn saturated(root: &Path, physical: u64, operations: u64) -> TestResult<MethodUse> {
    let entry = queue(&RedbStore::open(root)?)?;
    let (mut save, mut method) = prior_method()?;
    let db = Database::open(root.join(DATABASE_FILENAME))?;
    let write = db.begin_write()?;
    let mut receipts = write.open_table(METHOD_OPERATIONS)?;
    // Neither the original queue receipt nor the account had reservation
    // metadata in these formats.
    let original = queue_request(&entry.id)?;
    let queue_key = receipt_key(original.actor.as_str(), &original.key)?;
    assert!(
        receipts
            .insert(
                queue_key.as_str(),
                json::encode(&original, "method operation")?.as_slice()
            )?
            .is_some()
    );
    // The editor keeps changing the same template. The consumer has
    // neither authorized automatic activation nor withdrawn the use.
    for generation in 2..operations {
        save.generation = generation;
        method.generation = generation;
        save.key = format!("save-{generation}");
        save.canonical_request = serde_json::to_vec(&("save", generation))?;
        let key = receipt_key(save.actor.as_str(), &save.key)?;
        let bytes = json::encode(&save, "method operation")?;
        assert!(receipts.insert(key.as_str(), bytes.as_slice())?.is_none());
    }
    assert_eq!(receipts.len()?, operations);
    let mut bytes = 0;
    for row in receipts.iter()? {
        let (key, value) = row?;
        bytes = add(
            bytes,
            add(key.value().len() as u64, value.value().len() as u64)?,
        )?;
    }
    drop(receipts);
    let mut catalog = write.open_table(METHOD_CATALOG)?;
    let library = BTreeMap::from([(method.id.clone(), method)]);
    catalog.insert(
        "templates",
        json::encode(&library, "method library")?.as_slice(),
    )?;
    let account = PriorHistory {
        revision: operations,
        operations,
        bytes,
        closed: BTreeMap::new(),
        adopted: None,
    };
    catalog.insert(
        "history",
        json::encode(&account, "method history")?.as_slice(),
    )?;
    drop(catalog);
    write.commit()?;
    previous_format(&db, physical)?;
    Ok(entry)
}

#[test]
fn stopped_method_history_can_withdraw_at_both_slot_boundaries_without_reusing_the_reserve()
-> TestResult {
    let maximum = MAX_METHOD_OPERATIONS as u64;
    for (physical, count) in [
        (46, maximum.checked_sub(1).ok_or("maximum")?),
        (47, maximum),
    ] {
        let source = private_test_directory()?;
        let scratch = private_test_directory()?;
        let destination = &scratch.path().join("converted");
        let entry = saturated(source.path(), physical, count)?;
        let file = source.path().join(DATABASE_FILENAME);
        let before = fs::read(&file)?;
        let config = RedbStoreConfig::new(source.path());
        let prepared = convert(
            &config,
            scratch.path(),
            ConversionOperation::Prepare { destination },
            None,
        )?;
        assert!(RedbStore::open(destination).is_err());
        let report = convert(
            &config,
            scratch.path(),
            ConversionOperation::Activate {
                destination,
                source_digest: &prepared.source_database_blake3,
                destination_digest: &prepared.destination_database_blake3,
            },
            None,
        )?;
        assert!(report.activated);
        assert_eq!(fs::read(&file)?, before);
        let store = RedbStore::open(destination)?;
        assert_eq!(store.method_catalog()?.revision, count);
        let withdraw = MethodOperation {
            key: "cancel".into(),
            canonical_request: serde_json::to_vec(&("withdraw", &entry.id))?,
            ..queue_request(&entry.id)?
        };
        let mutation = MethodMutation::Withdraw(entry.id.clone());
        assert_eq!(
            store.mutate_method(count, withdraw.clone(), mutation.clone())?,
            withdraw
        );
        drop(store);
        let store = RedbStore::open(destination)?;
        assert_eq!(
            store.mutate_method(count, withdraw.clone(), mutation.clone())?,
            withdraw
        );
        let mut conflict = withdraw;
        conflict.canonical_request = serde_json::to_vec("changed")?;
        assert!(matches!(
            store.mutate_method(count, conflict, mutation),
            Err(PersistenceError::MethodConflict)
        ));
        let original = queue_request(&entry.id)?;
        assert_eq!(
            store.mutate_method(1, original.clone(), MethodMutation::Queue(entry.clone()))?,
            original
        );
        let (save, method) = prior_method()?;
        assert_eq!(
            store.mutate_method(0, save.clone(), MethodMutation::Save(method))?,
            save
        );
        let after = store.method_catalog()?;
        assert_eq!(after.revision, add(count, 1)?);
        assert!(after.queued.is_empty());
        let mut next = entry;
        next.id = "new".into();
        assert!(matches!(
            store.mutate_method(
                after.revision,
                queue_request("new")?,
                MethodMutation::Queue(next)
            ),
            Err(PersistenceError::Bounds {
                location: "method.receipt_entries",
                ..
            })
        ));
        assert_eq!(store.method_catalog()?, after);
        check_replay(&store)?;
    }
    Ok(())
}

#[test]
fn the_queue_receipt_prevents_a_new_use_claiming_the_older_allowance() -> TestResult {
    for adopted in [
        None,
        Some(BTreeMap::from([("pending".to_owned(), None)])),
        Some(BTreeMap::from([("unknown".to_owned(), None)])),
    ] {
        let root = private_test_directory()?;
        queue(&RedbStore::open(root.path())?)?;
        let db = Database::open(root.path().join(DATABASE_FILENAME))?;
        let write = db.begin_write()?;
        let mut catalog = write.open_table(METHOD_CATALOG)?;
        let mut account: PriorHistory = json::decode(
            catalog.get("history")?.ok_or("missing history")?.value(),
            "method history",
        )?;
        assert_eq!(account.adopted, Some(BTreeMap::new()));
        account.adopted = adopted;
        catalog.insert(
            "history",
            json::encode(&account, "method history")?.as_slice(),
        )?;
        drop(catalog);
        write.commit()?;
        drop(db);
        assert!(matches!(
            RedbStore::open(root.path()),
            Err(PersistenceError::Storage {
                class: StorageFailureClass::Corruption,
                ..
            })
        ));
    }
    Ok(())
}
