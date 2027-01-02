use super::{RESPONSE, STREAM, capture, check, compact, revision, run};
use std::fs;
use std::io;
use std::os::unix::{
    fs::{DirBuilderExt, PermissionsExt, symlink},
    net::UnixListener,
};
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};

mod scratch;

fn folders(operation: impl FnOnce(&Path, &Path) -> io::Result<()>) -> io::Result<()> {
    static NONCE: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "milkdrift-project-{}-{}",
        std::process::id(),
        NONCE.fetch_add(1, Ordering::Relaxed)
    ));
    fs::DirBuilder::new().mode(0o700).create(&path)?;
    let root = path.join("project");
    let baseline = path.join("original");
    fs::create_dir(&root)?;
    fs::create_dir(&baseline)?;
    let result = operation(&root, &baseline);
    fs::remove_dir_all(&path)?;
    result
}

#[test]
fn inspect_and_read_keep_text_bytes_and_report_ranges() -> io::Result<()> {
    folders(|root, base| {
        let input = "fn get_value() {}\r\nfn value() {\r\n    true\r\n}\r\n";
        fs::create_dir(root.join("src"))?;
        fs::write(root.join("src/lib.rs"), input)?;
        fs::write(root.join("notes"), "short note")?;
        let report = run(root, base, &["inspect", "src/lib.rs", "notes"])?;
        assert!(report.starts_with("notes (10 bytes)\nsrc/"));
        assert!(report.contains(&revision(input)));
        assert!(report.contains(input));
        assert!(report.ends_with("short note"));
        let report = run(root, base, &["inspect", "missing.rs", "notes"])?;
        assert!(report.contains("missing.rs (missing)"));
        assert!(report.ends_with("short note"));
        let selected = run(root, base, &["read", "/project/src/lib.rs", "@value", "1"])?;
        assert!(selected.contains("from line 2"));
        assert!(selected.contains("fn value() {\r\n"));
        assert!(selected.contains("[more lines]"));
        assert!(run(root, base, &["read", "src/lib.rs", "3", "2"])?.ends_with("    true\r\n}\r\n"));
        for first in ["0", "-1", "5", "@unknown", "@"] {
            assert!(run(root, base, &["read", "src/lib.rs", first]).is_err());
        }
        assert!(run(root, base, &["read", "src/lib.rs", "1", "0"]).is_err());
        Ok(())
    })
}

#[test]
fn patches_refuse_missing_overlapping_and_stale_edits() -> io::Result<()> {
    folders(|root, base| {
        let path = root.join("source");
        let text = "aaa\r\nfn run() {}\r\n";
        run(root, base, &["patch", "source", "", text])?;
        let tag = revision(text);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o740))?;
        let collision = run(root, base, &["patch", "source", "", "wrong"])
            .err()
            .ok_or_else(|| io::Error::other("Recreated existing file"))?;
        assert!(collision.to_string().contains("already exists"));
        let malformed = run(root, base, &["replace", "source", text, "wrong"])
            .err()
            .ok_or_else(|| io::Error::other("Accepted file contents as a revision"))?;
        assert!(malformed.to_string().contains("replacement text in new"));
        for old in ["aa", "missing", "aaa\n"] {
            assert!(run(root, base, &["patch", "source", old, "wrong"]).is_err());
        }
        assert_eq!(fs::read_to_string(&path)?, text);
        run(
            root,
            base,
            &["patch", "source", "fn run() {}", "fn run() { loop {} }"],
        )?;
        let stale = run(root, base, &["replace", "source", &tag, "stale"])
            .err()
            .ok_or_else(|| io::Error::other("Accepted stale revision"))?;
        assert!(stale.to_string().contains("Stale revision"));
        let next = fs::read_to_string(&path)?;
        assert_eq!(next, "aaa\r\nfn run() { loop {} }\r\n");
        run(
            root,
            base,
            &["replace", "source", &revision(&next), "whole file"],
        )?;
        run(root, base, &["patch", "source", "whole file", ""])?;
        assert_eq!(fs::read_to_string(&path)?, "");
        assert_eq!(fs::metadata(path)?.permissions().mode() & 0o777, 0o740);
        assert_eq!(root.read_dir()?.count(), 1);
        Ok(())
    })
}

#[test]
fn changes_compare_contents_even_at_the_same_length() -> io::Result<()> {
    folders(|root, base| {
        for dir in [root, base] {
            fs::write(dir.join("unchanged"), "text")?;
            fs::write(dir.join("changed"), "same")?;
        }
        assert_eq!(run(root, base, &["changes"])?, "No content changes\n");
        fs::write(root.join("changed"), "size")?;
        fs::write(base.join("removed"), "")?;
        fs::write(root.join("added"), "")?;
        assert_eq!(
            run(root, base, &["changes"])?,
            "A added\nM changed (4 -> 4 bytes)\nD removed\n"
        );
        assert!(run(root, &base.join("absent"), &["changes"]).is_err());
        Ok(())
    })
}

#[test]
fn links_special_files_and_escapes_do_not_reach_project_data() -> io::Result<()> {
    folders(|root, base| {
        fs::write(base.join("outside"), "private")?;
        symlink(base, root.join("parent"))?;
        symlink(base.join("outside"), root.join("link"))?;
        fs::hard_link(base.join("outside"), root.join("hard"))?;
        let _socket = UnixListener::bind(root.join("special"))?;
        for path in [
            "",
            "/tmp/file",
            "../original/outside",
            "/project/../original/outside",
            "a//b",
            "a/./b",
            "a\\b",
            "bad\nname",
            "parent/outside",
            "special",
            "hard",
            "link",
        ] {
            assert!(run(root, base, &["read", path]).is_err());
            assert!(run(root, base, &["patch", path, "private", "oops"]).is_err());
            assert!(run(root, base, &["patch", path, "", "oops"]).is_err());
        }
        assert!(run(root, base, &["inspect"]).is_err());
        assert!(run(root, base, &["changes"]).is_err());
        assert_eq!(fs::read_to_string(base.join("outside"))?, "private");
        Ok(())
    })
}

#[test]
fn large_files_requests_and_discovery_refuse_without_changing_content() -> io::Result<()> {
    folders(|root, base| {
        let path = root.join("large");
        let text = "a".repeat(256 * 1024);
        fs::write(&path, &text)?;
        fs::write(root.join("oversize"), format!("{text}b"))?;
        fs::write(root.join("binary"), [0xff])?;
        assert!(run(root, base, &["patch", "large", "a", &text]).is_err());
        assert!(run(root, base, &["read", "oversize"]).is_err());
        assert!(run(root, base, &["read", "binary"]).is_err());
        assert!(run(root, base, &["inspect"; 10]).is_err());
        assert!(run(root, base, &["check", "other"]).is_err());
        let report = run(root, base, &["read", "large"])?;
        assert!(report.len() <= RESPONSE && report.ends_with("[output clipped]\n"));
        assert_eq!(fs::read_to_string(path)?, text);
        for i in 0..510 {
            fs::write(root.join(format!("extra-{i}")), "")?;
        }
        assert!(run(root, base, &["inspect"]).is_err());
        Ok(())
    })
}

#[test]
fn bounded_feedback_handles_controls_and_multibyte_text() -> io::Result<()> {
    for s in ["\r\n", "\t", "\\", "\"", "\u{1b}", "\0", "🙂"] {
        let text = s.repeat(RESPONSE);
        let clipped = compact(text.clone(), RESPONSE);
        assert!(clipped.len() <= RESPONSE);
        assert!(clipped.ends_with("[output clipped]\n"));
        let stream = capture(text.as_bytes())?;
        assert!(stream.len() <= STREAM);
        assert!(stream.ends_with("[output clipped]\n"));
    }
    Ok(())
}

#[test]
fn check_propagates_exit_status_and_missing_executable() -> io::Result<()> {
    assert_eq!(check(Path::new("/bin/true"))?, ExitCode::SUCCESS);
    assert_eq!(check(Path::new("/bin/false"))?, ExitCode::FAILURE);
    assert!(check(Path::new("/dev/null/never")).is_err());
    folders(|root, _| {
        let path = root.join("check");
        symlink("/bin/true", &path)?;
        assert!(check(&path).is_err());
        Ok(())
    })
}
