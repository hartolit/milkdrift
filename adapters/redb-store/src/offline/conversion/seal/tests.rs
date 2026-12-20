use super::*;
use crate::{offline::INSPECTION_MARKER, store::DATABASE_FILENAME};
use std::cell::Cell;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Step {
    Staged,
    Published,
}

thread_local! {
    static INTERRUPT: Cell<Option<Step>> = const { Cell::new(None) };
}

pub(super) fn interrupt(point: Step) -> Result<(), PersistenceError> {
    if INTERRUPT.get() == Some(point) {
        INTERRUPT.set(None);
        return Err(PersistenceError::InvalidDocument(format!(
            "interrupted at {point:?}"
        )));
    }
    Ok(())
}

fn stop(step: Step, action: impl FnOnce() -> Result<(), PersistenceError>) {
    INTERRUPT.set(Some(step));
    assert!(
        matches!(action(), Err(PersistenceError::InvalidDocument(message))
            if message == format!("interrupted at {step:?}"))
    );
    assert!(INTERRUPT.get().is_none());
}

fn guarded(target: &Path) -> TestResult {
    paths::create_directory(target)?;
    backup::write_guard(target, backup::CONVERSION_GUARD)?;
    Ok(())
}

#[test]
fn only_a_guarded_generation_can_start_and_bind_one_logical_result() -> TestResult {
    let private = paths::private_test_directory()?;
    let target = private.path().join("generation");
    let source = blake3::hash(b"source").to_string();
    let logical = blake3::hash(b"converted");
    let other = blake3::hash(b"different");
    let seal = Seal::new(&target, &source)?;
    assert!(!seal.started()?);
    assert!(seal.start().is_err());
    assert!(!target.exists());
    paths::create_directory(&target)?;
    assert!(seal.start().is_err());
    backup::write_guard(&target, backup::CONVERSION_GUARD)?;
    assert!(seal.bind(logical).is_err());
    assert!(seal.verify(logical).is_err());
    seal.start()?;
    assert!(seal.started()?);
    assert!(seal.verify(logical).is_err());
    fs::write(target.join(DATABASE_FILENAME), b"copied database")?;
    seal.bind(logical)?;
    let prior = fs::read(&seal.bound)?;
    assert_eq!(fs::read(&seal.started)?.len(), blake3::OUT_LEN);
    assert_eq!(prior.len(), 2 * blake3::OUT_LEN);
    let retry = Seal::new(&target.join("."), &source)?;
    retry.start()?;
    retry.bind(logical)?;
    retry.verify(logical)?;
    assert!(retry.bind(other).is_err());
    assert!(retry.verify(other).is_err());
    assert_eq!(fs::read(&retry.bound)?, prior);
    assert_eq!(fs::read_dir(&target)?.count(), 2);
    assert_eq!(
        fs::read(target.join(DATABASE_FILENAME))?,
        b"copied database"
    );
    backup::verify_guard(&target, backup::CONVERSION_GUARD)?;
    fs::remove_file(target.join(INSPECTION_MARKER))?;
    assert!(retry.started().is_err());
    assert!(retry.start().is_err());
    assert!(retry.bind(logical).is_err());
    assert!(retry.verify(logical).is_err());
    Ok(())
}

#[test]
fn retry_recovers_either_side_of_each_publication() -> TestResult {
    let private = paths::private_test_directory()?;
    let source = blake3::hash(b"source").to_string();
    let digest = blake3::hash(b"logical result");
    for step in [Step::Staged, Step::Published] {
        let target = private.path().join(format!("{step:?}"));
        guarded(&target)?;
        let seal = Seal::new(&target, &source)?;
        stop(step, || seal.start());
        let retry = Seal::new(&target, &source)?;
        assert_eq!(retry.started()?, step == Step::Published);
        retry.start()?;
        stop(step, || retry.bind(digest));
        let recovered = Seal::new(&target, &source)?;
        assert!(recovered.started()?);
        assert_eq!(recovered.verify(digest).is_ok(), step == Step::Published);
        recovered.bind(digest)?;
        recovered.verify(digest)?;
        backup::verify_guard(&target, backup::CONVERSION_GUARD)?;
    }
    // Two guarded directories, each with its own start and binding.
    assert_eq!(fs::read_dir(private.path())?.count(), 6);
    Ok(())
}

#[test]
fn markers_cannot_be_reused_for_another_source_or_destination() -> TestResult {
    let private = paths::private_test_directory()?;
    let target = private.path().join("first");
    let second = private.path().join("second");
    guarded(&target)?;
    guarded(&second)?;
    let source = blake3::hash(b"source").to_string();
    let digest = blake3::hash(b"converted");
    assert!(Seal::new(&target, "bad digest").is_err());
    let seal = Seal::new(&target, &source)?;
    seal.start()?;
    seal.bind(digest)?;
    let stale = Seal::new(&target, &blake3::hash(b"other source").to_string())?;
    assert!(stale.started().is_err());
    assert!(stale.start().is_err());
    let other = Seal::new(&second, &source)?;
    fs::copy(&seal.started, &other.started)?;
    assert!(other.started().is_err());
    fs::remove_file(&other.started)?;
    other.start()?;
    fs::copy(&seal.bound, &other.bound)?;
    assert!(other.verify(digest).is_err());
    assert!(other.bind(digest).is_err());
    fs::remove_file(&seal.started)?;
    assert!(seal.started().is_err());
    assert!(seal.start().is_err());
    Ok(())
}

#[test]
fn aliased_damaged_or_unrelated_files_are_not_replaced() -> TestResult {
    let private = paths::private_test_directory()?;
    let target = private.path().join("generation");
    guarded(&target)?;
    let seal = Seal::new(&target, &blake3::hash(b"source").to_string())?;
    let digest = blake3::hash(b"logical");
    // Another file could appear between checking for a marker and publishing it.
    fs::write(&seal.started, b"unrelated")?;
    assert!(
        seal.publish(&seal.started, seal.identity.as_bytes())
            .is_err()
    );
    assert!(seal.start().is_err());
    assert_eq!(fs::read(&seal.started)?, b"unrelated");
    fs::remove_file(&seal.started)?;
    seal.start()?;
    seal.bind(digest)?;
    let guard = target.join(INSPECTION_MARKER);
    for path in [&seal.started, &seal.bound, &guard] {
        let alias = private.path().join("alias");
        fs::hard_link(path, &alias)?;
        assert!(seal.started().is_err());
        assert!(seal.verify(digest).is_err());
        fs::remove_file(alias)?;
        seal.verify(digest)?;
    }
    for invalid in [vec![], vec![0; 31], vec![0; 64], vec![0; 4096]] {
        fs::write(&seal.bound, &invalid)?;
        assert!(seal.started().is_err());
        assert!(seal.bind(digest).is_err());
        assert_eq!(fs::read(&seal.bound)?, invalid);
    }
    Ok(())
}
