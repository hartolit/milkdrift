//! Initialize the managed-worker coding exercise without replacing user-edited input.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
};

const BRIEF: &[u8] = include_bytes!("slotbook-brief.md");

fn initialize(root: &Path) -> io::Result<bool> {
    for directory in ["source", "output", "docs", "home"] {
        fs::create_dir_all(root.join(directory))?;
    }
    let path = root.join("docs/slotbook.md");
    match OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut file) => {
            file.write_all(BRIEF)?;
            file.sync_all()?;
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if !fs::symlink_metadata(path)?.file_type().is_file() {
                return Err(io::Error::other("existing brief must be a regular file"));
            }
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

#[expect(
    clippy::print_stdout,
    reason = "The example reports its result to the worker's caller."
)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let created = initialize(&std::env::current_dir()?)?;
    println!(
        "{}",
        if created {
            "Created docs/slotbook.md"
        } else {
            "Preserved existing docs/slotbook.md"
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{BRIEF, initialize};
    use std::fs;

    #[test]
    fn initialization_installs_the_real_brief_and_preserves_edits()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        assert!(initialize(directory.path())?);
        let brief = directory.path().join("docs/slotbook.md");
        assert_eq!(fs::read(&brief)?, BRIEF);
        for name in ["source", "output", "docs", "home"] {
            assert!(directory.path().join(name).is_dir());
        }
        fs::write(&brief, b"user-edited brief")?;
        assert!(!initialize(directory.path())?);
        assert_eq!(fs::read(brief)?, b"user-edited brief");
        Ok(())
    }

    #[test]
    fn conflicting_paths_refuse_without_replacing_them() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("source");
        fs::write(&source, b"keep this file")?;
        assert!(initialize(directory.path()).is_err());
        assert_eq!(fs::read(source)?, b"keep this file");
        fs::create_dir_all(directory.path().join("docs/slotbook.md"))?;
        fs::remove_file(directory.path().join("source"))?;
        assert!(initialize(directory.path()).is_err());
        assert!(directory.path().join("docs/slotbook.md").is_dir());
        Ok(())
    }
}
