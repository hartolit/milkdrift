use super::*;
use crate::{offline::refuse_inspection_clone, store::DATABASE_FILENAME};
use std::cell::Cell;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const ORIGINAL: &[u8] = b"stopped original";
const CONVERTED: &[u8] = b"verified conversion";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Step {
    Staged,
    Published,
    Fenced,
    Released,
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

fn seed(parent: &Path, name: &str) -> TestResult<(PathBuf, PathBuf)> {
    let root = parent.join(format!("{name}-source"));
    let target = parent.join(format!("{name}-target"));
    paths::create_directory(&root)?;
    paths::create_directory(&target)?;
    fs::write(root.join(DATABASE_FILENAME), ORIGINAL)?;
    fs::write(target.join(DATABASE_FILENAME), CONVERTED)?;
    backup::write_guard(&target, backup::CONVERSION_GUARD)?;
    Ok((root, target))
}

fn digests() -> (String, String) {
    (
        blake3::hash(ORIGINAL).to_string(),
        blake3::hash(CONVERTED).to_string(),
    )
}

fn stop(root: &Path, target: &Path, step: Step) {
    let (source, converted) = digests();
    INTERRUPT.set(Some(step));
    let result = activate(root, target, &source, &converted);
    assert!(
        matches!(result, Err(PersistenceError::InvalidDocument(message))
        if message == format!("interrupted at {step:?}"))
    );
    assert!(INTERRUPT.get().is_none());
}

#[test]
fn interruption_leaves_one_owner_or_two_guards_and_never_reopens_the_source() -> TestResult {
    let private = paths::private_test_directory()?;
    let (source, converted) = digests();
    for step in [Step::Staged, Step::Published, Step::Fenced, Step::Released] {
        let (root, target) = seed(private.path(), &format!("{step:?}"))?;
        check_source(&root, &target, &source, &converted)?;
        stop(&root, &target, step);
        check_source(&root, &target, &source, &converted)?;
        assert_eq!(refuse_inspection_clone(&root).is_ok(), step == Step::Staged);
        if step != Step::Released {
            backup::verify_guard(&target, backup::CONVERSION_GUARD)?;
            activate(&root, &target, &source, &converted)?;
        }
        refuse_inspection_clone(&target)?;
        assert!(refuse_inspection_clone(&root).is_err());
        let marker = root.join(INSPECTION_MARKER);
        let fence = fs::read(&marker)?;
        // A missing destination guard may already mean new effects. Never undo or repeat.
        assert!(activate(&root, &target, &source, &converted).is_err());
        assert_eq!(fs::read(&marker)?, fence);
        refuse_inspection_clone(&target)?;
        assert_eq!(fs::read(root.join(DATABASE_FILENAME))?, ORIGINAL);
        assert_eq!(fs::read(target.join(DATABASE_FILENAME))?, CONVERTED);
    }
    Ok(())
}

#[test]
fn retry_binds_both_database_digests_and_the_canonical_destination() -> TestResult {
    let private = paths::private_test_directory()?;
    let (root, target) = seed(private.path(), "selected")?;
    let (_, other) = seed(private.path(), "other")?;
    let (source, converted) = digests();
    stop(&root, &target, Step::Fenced);
    let marker = root.join(INSPECTION_MARKER);
    let fence = fs::read(&marker)?;
    for (destination, original, new) in [
        (&other, &source, &converted),
        (&target, &converted, &converted),
        (&target, &source, &source),
    ] {
        assert!(check_source(&root, destination, original, new).is_err());
        assert!(activate(&root, destination, original, new).is_err());
        assert_eq!(fs::read(&marker)?, fence);
        backup::verify_guard(destination, backup::CONVERSION_GUARD)?;
    }
    activate(&root, &target.join("."), &source, &converted)?;
    assert_eq!(fs::read(marker)?, fence);
    refuse_inspection_clone(&target)?;
    backup::verify_guard(&other, backup::CONVERSION_GUARD)?;
    Ok(())
}

#[test]
fn an_unrelated_or_damaged_source_marker_is_never_replaced() -> TestResult {
    let private = paths::private_test_directory()?;
    let (root, target) = seed(private.path(), "guard")?;
    let (source, converted) = digests();
    let activation = Activation::new(&root, &target, &source, &converted)?;
    backup::write_guard(&root, &source)?;
    let marker = root.join(INSPECTION_MARKER);
    let prior = fs::read(&marker)?;
    // Simulate another marker appearing after the absence check.
    assert!(activation.publish_fence(private.path()).is_err());
    assert_eq!(fs::read(&marker)?, prior);
    for bytes in [
        prior,
        b"{".to_vec(),
        [activation.fence.as_slice(), b" "].concat(),
    ] {
        fs::write(&marker, &bytes)?;
        assert!(check_source(&root, &target, &source, &converted).is_err());
        assert!(activate(&root, &target, &source, &converted).is_err());
        assert_eq!(fs::read(&marker)?, bytes);
        backup::verify_guard(&target, backup::CONVERSION_GUARD)?;
    }
    Ok(())
}

#[test]
fn refuse_missing_damaged_or_aliased_guards_before_releasing_either_owner() -> TestResult {
    let private = paths::private_test_directory()?;
    let (source, converted) = digests();
    let (root, target) = seed(private.path(), "target")?;
    let marker = target.join(INSPECTION_MARKER);
    fs::remove_file(&marker)?;
    assert!(activate(&root, &target, &source, &converted).is_err());
    backup::write_guard(&target, &source)?;
    assert!(activate(&root, &target, &source, &converted).is_err());
    fs::remove_file(&marker)?;
    backup::write_guard(&target, backup::CONVERSION_GUARD)?;
    fs::hard_link(&marker, private.path().join("target-alias"))?;
    assert!(activate(&root, &target, &source, &converted).is_err());
    refuse_inspection_clone(&root)?;
    assert!(marker.is_file());

    let (root, target) = seed(private.path(), "source")?;
    stop(&root, &target, Step::Published);
    fs::hard_link(
        root.join(INSPECTION_MARKER),
        private.path().join("source-alias"),
    )?;
    assert!(check_source(&root, &target, &source, &converted).is_err());
    assert!(activate(&root, &target, &source, &converted).is_err());
    backup::verify_guard(&target, backup::CONVERSION_GUARD)?;
    Ok(())
}
