use super::*;
use crate::RedbStore;
use redb::{StorageBackend, backends::FileBackend};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const SAVED_FILES: [&str; 3] = [
    "execution/attempt/partial.log",
    "artifacts/.tmp/upload.part",
    "artifacts/ab/content",
];

fn seed_generation(root: &Path) -> TestResult<FileBackend> {
    drop(RedbStore::open(root)?);
    fs::create_dir_all(root.join("execution/attempt/empty"))?;
    fs::create_dir(root.join("artifacts/ab"))?;
    for path in SAVED_FILES {
        fs::write(root.join(path), b"saved")?;
    }
    let database = paths::read_file(&root.join(DATABASE_FILENAME))?;
    Ok(FileBackend::new(database)?)
}

#[test]
fn conversion_refuses_hard_links_in_the_source_and_verified_copy() -> TestResult {
    let parent = paths::private_test_directory()?;
    let root = parent.path().join("source");
    let source = seed_generation(&root)?;
    let bytes = source.len()?;
    let copy = parent.path().join("copy");
    let stage = || copy_generation(&root, &source, bytes, &copy, CONVERSION_GUARD);

    // An alias outside both roots leaves every inventory path and digest unchanged.
    let alias = parent.path().join("alias");
    for path in SAVED_FILES {
        fs::hard_link(root.join(path), &alias)?;
        assert!(stage().is_err(), "copied hard-linked source {path}");
        assert!(!copy.try_exists()?, "created a destination for {path}");
        fs::remove_file(&alias)?;
        assert_eq!(fs::read(root.join(path))?, b"saved");
    }

    let (directories, files) = stage()?;
    let verify = || verify_conversion_files(&copy, &directories, &files);
    verify()?;
    for path in SAVED_FILES
        .into_iter()
        .chain([DATABASE_FILENAME, INSPECTION_MARKER])
    {
        fs::hard_link(copy.join(path), &alias)?;
        assert!(verify().is_err(), "verified hard-linked copy {path}");
        fs::remove_file(&alias)?;
        verify()?;
    }
    Ok(())
}

#[test]
fn conversion_rechecks_execution_files_artifacts_and_empty_directories() -> TestResult {
    let parent = paths::private_test_directory()?;
    let root = parent.path().join("source");
    let source = seed_generation(&root)?;
    let copy = parent.path().join("copy");
    let (directories, files) =
        copy_generation(&root, &source, source.len()?, &copy, CONVERSION_GUARD)?;
    let _locked = FileBackend::new(paths::read_file(&copy.join(DATABASE_FILENAME))?)?;
    let verify = || verify_conversion_files(&copy, &directories, &files);
    verify()?;
    for path in SAVED_FILES {
        let target = copy.join(path);
        fs::write(&target, b"other")?;
        assert!(verify().is_err(), "accepted same-size change to {path}");
        fs::write(&target, b"save")?;
        assert!(verify().is_err(), "accepted truncated {path}");
        fs::write(&target, b"saved")?;
        verify()?;
    }

    let work = copy.join("execution/attempt/partial.log");
    let extra = copy.join("execution/attempt/other.log");
    fs::remove_file(&work)?;
    assert!(verify().is_err());
    fs::write(&extra, b"saved")?;
    assert!(verify().is_err(), "accepted renamed work");
    fs::write(work, b"saved")?;
    assert!(verify().is_err(), "accepted extra work");
    fs::remove_file(extra)?;
    verify()?;

    let empty = copy.join("execution/attempt/empty");
    let additional = copy.join("execution/attempt/other");
    fs::remove_dir(&empty)?;
    assert!(verify().is_err());
    fs::create_dir(&additional)?;
    assert!(verify().is_err(), "accepted renamed empty directory");
    fs::create_dir(empty)?;
    assert!(verify().is_err(), "accepted extra directory");
    fs::remove_dir(additional)?;
    verify()?;
    Ok(())
}

#[test]
fn conversion_requires_its_own_guard_and_no_backup_manifest() -> TestResult {
    let parent = paths::private_test_directory()?;
    let root = parent.path();
    fs::write(root.join(DATABASE_FILENAME), b"converted")?;
    let (directories, files) = inventory(root)?;
    let verify = || verify_conversion_files(root, &directories, &files);
    assert!(verify().is_err(), "missing guard");
    let marker = root.join(INSPECTION_MARKER);
    write_guard(root, &"a".repeat(64))?;
    assert!(verify().is_err(), "backup guard");
    fs::write(
        &marker,
        br#"{"inspection_only":false,"source_database_blake3":"conversion-incomplete"}"#,
    )?;
    assert!(verify().is_err(), "execution permitted");
    fs::remove_file(&marker)?;
    write_guard(root, CONVERSION_GUARD)?;
    verify()?;
    let mut oversized = fs::read(&marker)?;
    oversized.resize(1025, b' ');
    fs::write(&marker, oversized)?;
    assert!(verify().is_err(), "oversized guard");
    fs::remove_file(marker)?;
    write_guard(root, CONVERSION_GUARD)?;
    fs::write(root.join(MANIFEST), b"{}")?;
    assert!(verify().is_err(), "backup manifest");
    fs::remove_file(root.join(MANIFEST))?;
    verify()?;
    Ok(())
}

#[test]
fn only_conversion_allows_database_contents_to_change() -> TestResult {
    let parent = paths::private_test_directory()?;
    let root = parent.path();
    let database = root.join(DATABASE_FILENAME);
    fs::write(&database, b"old")?;
    write_guard(root, CONVERSION_GUARD)?;
    let files = [FileEntry {
        path: DATABASE_FILENAME.into(),
        bytes: 3,
        blake3: blake3::hash(b"old").to_hex().to_string(),
    }];
    let verify_backup_files = || {
        let (_, digest) = paths::hash_file(&database)?;
        verify_inventory(root, &[], &files, DatabaseContents::Backup(&digest))
    };
    verify_backup_files()?;
    for replacement in [b"new".as_slice(), b"converted"] {
        fs::write(&database, replacement)?;
        assert!(verify_backup_files().is_err());
        verify_conversion_files(root, &[], &files)?;
    }
    fs::remove_file(database)?;
    assert!(verify_conversion_files(root, &[], &files).is_err());
    assert!(verify_conversion_files(root, &[], &[]).is_err());
    Ok(())
}
