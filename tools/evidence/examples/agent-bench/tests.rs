//! Exercise the real checker on trusted inputs. Keep each candidate outside
//! the repository and prove that its build did not pollute the project.
use super::{CASES, Case, in_scratch, snapshot, verify};
use std::{fs, io};

#[test]
fn preparation_is_repeatable_and_never_replaces_existing_projects() -> io::Result<()> {
    in_scratch(|scratch| {
        assert!(Case::named("missing").is_err());
        for case in CASES {
            let directory = scratch.join(case.name);
            case.prepare(&directory)?;
            let initial = snapshot(case, &directory)?;
            assert!(!case.goal.is_empty());
            assert!(case.prepare(&directory).is_err());
            assert_eq!(snapshot(case, &directory)?, initial);
            if case.name == "nightwatch" {
                assert_eq!(initial.len(), 7);
                assert!(!initial.contains_key("main.rs"));
            }
        }
        Ok(())
    })
}

#[test]
fn refuses_dirty_tests_unexpected_files_and_oversize_inputs() -> io::Result<()> {
    in_scratch(|scratch| {
        let case = Case::named("repair")?;
        let directory = scratch.join("candidate");
        case.prepare(&directory)?;
        let extra = directory.join("target");
        fs::create_dir(&extra)?;
        assert!(snapshot(case, &directory).is_err());
        fs::remove_dir(extra)?;
        let tests = directory.join("tests.rs");
        fs::write(&tests, "fn main() {}")?;
        assert!(snapshot(case, &directory).is_err());
        fs::remove_file(&tests)?;
        assert!(snapshot(case, &directory).is_err());
        fs::write(tests, include_str!("repair/tests.rs"))?;
        fs::write(directory.join("intervals.rs"), vec![b'x'; 65_537])?;
        assert!(snapshot(case, &directory).is_err());
        Ok(())
    })
}

#[cfg(unix)]
#[test]
fn refuses_a_symlink_in_place_of_a_source() -> io::Result<()> {
    in_scratch(|scratch| {
        let case = Case::named("create")?;
        let directory = scratch.join("candidate");
        case.prepare(&directory)?;
        std::os::unix::fs::symlink("tests.rs", directory.join("initials.rs"))?;
        assert!(snapshot(case, &directory).is_err());
        Ok(())
    })
}

#[test]
fn original_nightwatch_reports_a_specific_scheduler_failure() -> io::Result<()> {
    in_scratch(|scratch| {
        let case = Case::named("nightwatch")?;
        let directory = scratch.join("candidate");
        case.prepare(&directory)?;
        let Err(error) = verify(case, &directory) else {
            return Err(io::Error::other("Accepted the broken scheduler."));
        };
        let detail = error.to_string();
        assert!(detail.contains("planner_tests.rs"), "{detail}");
        assert!(detail.contains("beats_greedy"), "{detail}");
        let preview = detail.chars().take(240).collect::<String>();
        assert!(
            preview.contains("left:") && preview.contains("right:"),
            "{preview}"
        );
        Ok(())
    })
}

#[test]
fn failing_tests_and_compilation_are_not_successes() -> io::Result<()> {
    in_scratch(|scratch| {
        let case = Case::named("repair")?;
        let directory = scratch.join("candidate");
        case.prepare(&directory)?;
        let Err(error) = verify(case, &directory) else {
            return Err(io::Error::other("Accepted the broken starter."));
        };
        assert!(error.to_string().contains("touching"));
        let source = directory.join("intervals.rs");
        fs::write(&source, "broken")?;
        assert!(verify(case, &directory).is_err());
        fs::write(
            source,
            "pub fn overlaps(a: (u32,u32), b: (u32,u32)) -> bool {
            a.0.max(b.0) < a.1.min(b.1)
        }",
        )?;
        verify(case, &directory)
    })
}
