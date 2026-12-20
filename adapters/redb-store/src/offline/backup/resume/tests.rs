use super::*;
use crate::{RedbStore, offline::INSPECTION_MARKER};
use std::cell::Cell;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const FIRST: &str = "artifacts/.tmp/upload";
const NEXT: &str = "execution/attempt/work";
const CONTENT: &[u8] = b"stopped database";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Step {
    Fingerprint,
    Guard,
    Directory,
    Chunk,
    File,
    Recorded,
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

fn seed(root: &Path) -> TestResult<FileBackend> {
    fs::create_dir_all(root.join("artifacts/.tmp"))?;
    fs::create_dir_all(root.join("execution/attempt/empty"))?;
    fs::write(root.join(DATABASE_FILENAME), CONTENT)?;
    fs::write(root.join(FIRST), vec![b'x'; COPY_CHUNK_BYTES + 123])?;
    fs::write(root.join(NEXT), b"saved")?;
    Ok(FileBackend::new(paths::read_file(
        &root.join(DATABASE_FILENAME),
    )?)?)
}

fn stop(root: &Path, source: &FileBackend, target: &Path, point: Step) -> TestResult {
    INTERRUPT.set(Some(point));
    let result = resume_generation(root, source, source.len()?, target);
    assert!(
        matches!(result, Err(PersistenceError::InvalidDocument(message))
        if message == format!("interrupted at {point:?}"))
    );
    assert!(INTERRUPT.get().is_none());
    if target.try_exists()? {
        verify_guard(target, CONVERSION_GUARD)?;
        assert!(RedbStore::open(target).is_err());
    }
    Ok(())
}

#[test]
fn any_copy_boundary_can_resume_without_rewriting_completed_files() -> TestResult {
    let private = paths::private_test_directory()?;
    let root = private.path().join("source");
    let source = seed(&root)?;
    let bytes = source.len()?;
    let modified = fs::metadata(root.join(DATABASE_FILENAME))?.modified()?;
    for point in [
        Step::Fingerprint,
        Step::Guard,
        Step::Directory,
        Step::Chunk,
        Step::File,
        Step::Recorded,
    ] {
        let target = private.path().join(format!("working-{point:?}"));
        stop(&root, &source, &target, point)?;
        assert!(verify_source(&root, &source, bytes, &target).is_err());
        let first = target.join(FIRST);
        if point == Step::Chunk {
            assert_eq!(fs::metadata(&first)?.len(), COPY_CHUNK_BYTES as u64);
        }
        let prior = if point == Step::Recorded {
            let file = fs::OpenOptions::new().write(true).open(&first)?;
            file.set_modified(std::time::SystemTime::UNIX_EPOCH)?;
            drop(file);
            Some(fs::metadata(&first)?.modified()?)
        } else {
            None
        };
        let (directories, files) = resume_generation(&root, &source, bytes, &target)?;
        if let Some(time) = prior {
            assert_eq!(fs::metadata(&first)?.modified()?, time);
        }
        assert_eq!(fs::read(target.join(DATABASE_FILENAME))?, CONTENT);
        assert_eq!(fs::read(&first)?, fs::read(root.join(FIRST))?);
        assert_eq!(fs::read(target.join(NEXT))?, b"saved");
        assert!(target.join("execution/attempt/empty").is_dir());
        super::super::verify_conversion_files(&target, &directories, &files)?;
        assert_eq!(
            verify_source(&root, &source, bytes, &target)?,
            (directories, files)
        );
        assert!(RedbStore::open(&target).is_err());
    }
    assert_eq!(
        fs::metadata(root.join(DATABASE_FILENAME))?.modified()?,
        modified
    );
    write_guard(&root, "fenced")?;
    let another = private.path().join("another");
    assert!(resume_generation(&root, &source, bytes, &another).is_err());
    assert!(!another.try_exists()?);
    drop(source);
    assert_eq!(fs::read(root.join(DATABASE_FILENAME))?, CONTENT);
    Ok(())
}

#[test]
fn a_partial_file_must_match_every_retained_byte_and_the_original_source() -> TestResult {
    let private = paths::private_test_directory()?;
    let root = private.path().join("source");
    let target = private.path().join("working");
    let source = seed(&root)?;
    let bytes = source.len()?;
    let retry = || resume_generation(&root, &source, bytes, &target);
    stop(&root, &source, &target, Step::Chunk)?;
    let first = target.join(FIRST);
    let prefix = fs::read(&first)?;
    fs::write(&first, vec![b'y'; prefix.len()])?;
    assert!(retry().is_err());
    assert_eq!(fs::read(&first)?, vec![b'y'; prefix.len()]);
    fs::write(&first, &prefix)?;
    // This file was not reached during the first attempt.
    fs::write(root.join(NEXT), b"other")?;
    assert!(retry().is_err());
    assert_eq!(fs::read(&first)?, prefix);
    fs::write(root.join(NEXT), b"saved")?;
    fs::write(target.join(NEXT), b"saved")?;
    assert!(retry().is_err(), "unexpected second in-progress entry");
    fs::remove_file(target.join(NEXT))?;
    let (dirs, files) = retry()?;
    assert_eq!(retry()?, (dirs, files));
    fs::write(&first, &prefix)?;
    assert!(retry().is_err(), "truncated completed file was resumed");
    assert_eq!(fs::read(&first)?, prefix);
    Ok(())
}

#[test]
fn only_the_matching_private_source_and_journal_can_continue_a_copy() -> TestResult {
    let private = paths::private_test_directory()?;
    let root = private.path().join("source");
    let target = private.path().join("working");
    let journal = private.path().join("working.milkdrift-copy");
    let source = seed(&root)?;
    let bytes = source.len()?;
    let retry = || resume_generation(&root, &source, bytes, &target);
    assert!(resume_generation(&root, &source, bytes, &root.join("nested")).is_err());
    assert!(!root.join("nested").try_exists()?);
    fs::create_dir(&target)?;
    assert!(retry().is_err());
    assert!(!journal.try_exists()?);
    fs::remove_dir(&target)?;
    fs::write(&journal, b"unrelated file")?;
    assert!(retry().is_err());
    assert_eq!(fs::read(&journal)?, b"unrelated file");
    fs::remove_file(&journal)?;
    stop(&root, &source, &target, Step::Recorded)?;
    let locked = append_handle(&journal)?;
    locked.try_lock()?;
    assert!(retry().is_err());
    drop(locked);
    let other = private.path().join("other");
    let alternate = seed(&other)?;
    assert!(resume_generation(&other, &alternate, bytes, &target).is_err());
    let alias = private.path().join("alias");
    for path in [
        root.join(NEXT),
        target.join(FIRST),
        target.join(INSPECTION_MARKER),
        journal.clone(),
    ] {
        fs::hard_link(&path, &alias)?;
        assert!(retry().is_err(), "accepted alias of {}", path.display());
        fs::remove_file(&alias)?;
    }
    let before = fs::read(&journal)?;
    let mut damaged = before.clone();
    *damaged.last_mut().ok_or("missing checkpoint")? ^= 1;
    fs::write(&journal, &damaged)?;
    assert!(retry().is_err());
    assert_eq!(fs::read(&journal)?, damaged);
    // A partial write of the final completion hash is recoverable only after
    // rereading the entire entry. A completed file cannot be silently replaced.
    fs::write(&journal, before.split_last().ok_or("missing checkpoint")?.1)?;
    retry()?;
    fs::write(target.join(NEXT), b"other")?;
    assert!(retry().is_err());
    assert_eq!(fs::read(target.join(NEXT))?, b"other");
    fs::write(target.join(NEXT), b"saved")?;
    fs::write(target.join(MANIFEST), b"not a conversion")?;
    assert!(retry().is_err());
    fs::remove_file(target.join(MANIFEST))?;
    fs::write(target.join(INSPECTION_MARKER), b"not guarded")?;
    assert!(retry().is_err());
    assert_eq!(fs::read(target.join(INSPECTION_MARKER))?, b"not guarded");
    Ok(())
}

#[test]
fn after_projection_only_the_copy_database_may_change() -> TestResult {
    let private = paths::private_test_directory()?;
    let root = private.path().join("source");
    let target = private.path().join("working");
    let source = seed(&root)?;
    let bytes = source.len()?;
    let copied = resume_generation(&root, &source, bytes, &target)?;
    fs::write(target.join(DATABASE_FILENAME), b"projected")?;
    assert!(resume_generation(&root, &source, bytes, &target).is_err());
    write_guard(&root, "fenced")?;
    assert_eq!(verify_source(&root, &source, bytes, &target)?, copied);
    assert_eq!(fs::read(target.join(DATABASE_FILENAME))?, b"projected");
    fs::create_dir(root.join("execution/added"))?;
    assert!(verify_source(&root, &source, bytes, &target).is_err());
    fs::remove_dir(root.join("execution/added"))?;
    drop(source);
    let database = root.join(DATABASE_FILENAME);
    fs::write(&database, vec![b'!'; CONTENT.len()])?;
    let changed = FileBackend::new(paths::read_file(&database)?)?;
    assert!(verify_source(&root, &changed, bytes, &target).is_err());
    Ok(())
}
