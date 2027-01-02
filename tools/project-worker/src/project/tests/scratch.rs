use super::super::{MAX_SCRATCH_ARGV, scratch_command};
use super::folders;
use std::fs;
use std::io;
use std::os::unix::{
    fs::{PermissionsExt, symlink},
    net::UnixListener,
};
use std::process::Command;

#[test]
fn a_relative_executable_only_replaces_the_temporary_copy() -> io::Result<()> {
    folders(|root, base| {
        let owner = root.join("nightwatch");
        fs::write(&owner, "keep this")?;
        fs::set_permissions(&owner, fs::Permissions::from_mode(0o750))?;
        fs::create_dir_all(root.join("src/empty"))?;
        fs::write(root.join("src/input"), [0xff, 0x00])?;
        fs::write(root.join(".settings"), "original")?;

        let work = base.join("build");
        let mut command = scratch_command(root, &work, &["/bin/cp", "/bin/true", "./nightwatch"])?;
        assert_eq!(fs::metadata(&work)?.permissions().mode() & 0o777, 0o700);
        assert_eq!(fs::read(work.join("nightwatch"))?, b"keep this");
        assert!(work.join("src/empty").is_dir());
        assert_eq!(fs::read(work.join("src/input"))?, [0xff, 0x00]);
        assert_eq!(fs::read(work.join(".settings"))?, b"original");
        assert!(command.status()?.success());
        assert!(
            Command::new("./nightwatch")
                .current_dir(&work)
                .status()?
                .success()
        );

        assert_eq!(fs::read(&owner)?, b"keep this");
        assert_eq!(fs::metadata(&owner)?.permissions().mode() & 0o777, 0o750);
        assert!(scratch_command(root, &work, &["/bin/true"]).is_err());
        let again = base.join("again");
        scratch_command(root, &again, &["/bin/true"])?;
        assert_eq!(fs::read(again.join("nightwatch"))?, b"keep this");
        Ok(())
    })
}

#[test]
fn relative_reads_preserve_literal_arguments_and_child_failure() -> io::Result<()> {
    folders(|root, base| {
        let name = "input $PWD;*.txt";
        fs::write(root.join(name), "data")?;
        let mut argv = vec!["/bin/cat"];
        argv.extend([name; 15]);
        argv.push("does-not-exist");
        let mut command = scratch_command(root, &base.join("copy"), &argv)?;
        let tmp = command.get_envs().find(|(name, _)| *name == "TMPDIR");
        assert_eq!(
            tmp.and_then(|(_, path)| path),
            Some(std::ffi::OsStr::new("/tmp"))
        );
        let output = command.output()?;
        assert!(!output.status.success());
        assert_eq!(output.stdout, "data".repeat(15).as_bytes());
        assert!(!output.stderr.is_empty());
        assert_eq!(fs::read(root.join(name))?, b"data");
        assert_eq!(root.read_dir()?.count(), 1);
        Ok(())
    })
}

#[test]
fn invalid_or_overlong_commands_are_refused_before_copying() -> io::Result<()> {
    folders(|root, base| {
        let work = base.join("copy");
        for invalid in [
            &[][..],
            &[""],
            &["true"],
            &["./true"],
            &["/bin/true", "a\0b"],
        ] {
            assert!(scratch_command(root, &work, invalid).is_err());
        }
        let mut argv = vec!["/bin/true"];
        argv.resize(MAX_SCRATCH_ARGV + 1, "");
        assert!(scratch_command(root, &work, &argv).is_err());
        let exact = "a".repeat(32_768 - "/bin/true".len());
        assert!(scratch_command(root, &work, &["/bin/true", &format!("{exact}x")]).is_err());
        assert!(!work.exists());

        argv.truncate(MAX_SCRATCH_ARGV);
        let by_count = scratch_command(root, &work, &argv)?;
        assert_eq!(by_count.get_args().len(), MAX_SCRATCH_ARGV - 1);
        let by_size = scratch_command(root, &base.join("other"), &["/bin/true", &exact])?;
        assert_eq!(
            by_size.get_args().next(),
            Some(std::ffi::OsStr::new(&exact))
        );
        Ok(())
    })
}

#[test]
fn every_entry_must_be_copyable() -> io::Result<()> {
    folders(|root, base| {
        let owner = base.join("owner");
        fs::write(&owner, "private")?;
        let work = base.join("copy");
        let path = root.join("invalid");
        let refused = || scratch_command(root, &work, &["/bin/true"]).is_err();
        symlink(&owner, &path)?;
        assert!(refused());
        fs::remove_file(&path)?;
        fs::hard_link(&owner, &path)?;
        assert!(refused());
        fs::remove_file(&path)?;
        let socket = UnixListener::bind(&path)?;
        assert!(refused());
        drop(socket);
        fs::remove_file(&path)?;
        fs::File::create_new(&path)?.set_len(256 * 1024 + 1)?;
        assert!(refused());
        fs::remove_file(&path)?;
        for i in 0..513 {
            fs::write(root.join(i.to_string()), "")?;
        }
        assert!(refused());
        assert!(!work.exists());
        assert_eq!(fs::read(owner)?, b"private");
        Ok(())
    })
}

#[test]
fn copy_budget_counts_the_whole_tree_before_creating_the_destination() -> io::Result<()> {
    folders(|root, base| {
        let work = base.join("copy");
        let nested = root.join("nested");
        fs::create_dir(&nested)?;
        for i in 0..64 {
            fs::File::create_new(nested.join(i.to_string()))?.set_len(256 * 1024)?;
        }
        fs::write(root.join("extra"), [0])?;
        assert!(scratch_command(root, &work, &["/bin/true"]).is_err());
        assert!(!work.exists());
        fs::remove_file(root.join("extra"))?;
        scratch_command(root, &work, &["/bin/true"])?;
        assert_eq!(work.join("nested").read_dir()?.count(), 64);
        Ok(())
    })
}
