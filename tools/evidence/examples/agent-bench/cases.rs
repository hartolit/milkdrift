//! Each task fixes its allowed edits and input bytes before the worker starts.
//! Only the named source files may supply code to the checker.

use std::{
    fs,
    io::{self, Write},
    path::Path,
};

pub(super) struct Case {
    pub(super) name: &'static str,
    pub(super) goal: &'static str,
    pub(super) fixed: &'static [(&'static str, &'static str)],
    // None means the worker needs to create this file.
    pub(super) edits: &'static [(&'static str, Option<&'static str>)],
}

impl Case {
    pub(super) fn named(name: &str) -> io::Result<&'static Self> {
        CASES
            .iter()
            .find(|case| case.name == name)
            .ok_or_else(|| io::Error::other("Unknown case. Use list to see the available names."))
    }

    pub(super) fn prepare(&self, directory: &Path) -> io::Result<()> {
        fs::create_dir(directory)?;
        for &(name, source) in self.fixed {
            fs::File::create_new(directory.join(name))?.write_all(source.as_bytes())?;
        }
        for &(name, source) in self.edits {
            if let Some(text) = source {
                fs::File::create_new(directory.join(name))?.write_all(text.as_bytes())?;
            }
        }
        Ok(())
    }
}

pub(super) const CASES: &[Case] = &[
    Case {
        name: "nightwatch",
        goal: "Build and verify Nightwatch, a Rust 2024 telescope scheduler. Create your own workflow, decide dependencies, compile, test, and fix failures yourself. The project already contains types.rs, reader.rs, a faulty planner.rs, tonight.csv and immutable tests. Only modify planner.rs and create main.rs. Use standard library only. Maximize total score in u64, allowing a gap of at least the requested minutes. Break ties by fewer observations then lexicographically smallest chronological ID sequence. The CLI reads CSV on stdin and takes one optional gap from 0 to 1440, default 0. Invalid input (including invalid UTF-8) or args must produce stderr and exit 2. See tests for exact format.\n\
               Acceptance requires all 5 reader_tests.rs, 7 planner_tests.rs and 6 cli_tests.rs passing with rustc --edition 2024 --test, building main.rs as ./nightwatch before CLI tests, and ./nightwatch 5 < tonight.csv printing score 25 then A D. Check actual output and correct mistakes. Report observed results only.\n\
               The project workers can inspect files, make changes and run project checks. Work directly in the project. The project check builds in temporary storage and also checks invalid UTF-8 and compares 2,000 schedules against exhaustive search. Leave no other files.",
        fixed: &[
            ("types.rs", include_str!("nightwatch/types.rs")),
            ("reader.rs", include_str!("nightwatch/reader.rs")),
            ("tonight.csv", include_str!("nightwatch/tonight.csv")),
            (
                "reader_tests.rs",
                include_str!("nightwatch/reader_tests.rs"),
            ),
            (
                "planner_tests.rs",
                include_str!("nightwatch/planner_tests.rs"),
            ),
            ("cli_tests.rs", include_str!("nightwatch/cli_tests.rs")),
        ],
        edits: &[
            ("planner.rs", Some(include_str!("nightwatch/planner.rs"))),
            ("main.rs", None),
        ],
    },
    Case {
        name: "create",
        goal: "Create only initials.rs. Implement pub fn badge(text: &str) -> String in Rust 2024. Join the Unicode uppercase forms of the first characters of whitespace-separated words. Use the standard library only. Run the project check and fix failures.",
        fixed: &[("tests.rs", include_str!("create/tests.rs"))],
        edits: &[("initials.rs", None)],
    },
    Case {
        name: "repair",
        goal: "Repair only intervals.rs. The existing overlaps function must recognize intersecting half-open intervals [start, end). Empty or reversed ranges never intersect. Use Rust 2024 and the standard library. Run the project check and fix failures.",
        fixed: &[("tests.rs", include_str!("repair/tests.rs"))],
        edits: &[("intervals.rs", Some(include_str!("repair/intervals.rs")))],
    },
    Case {
        name: "diagnose",
        goal: "Customers sometimes paste a known identifier and get the wrong value or no match. Diagnose and fix the bug in index.rs. Matching ignores surrounding whitespace and ASCII case, preserves the first match and returns its value unchanged. Keep both function signatures. Change only index.rs. Run the Rust 2024 project check and explain the cause.",
        fixed: &[("tests.rs", include_str!("diagnose/tests.rs"))],
        edits: &[("index.rs", Some(include_str!("diagnose/index.rs")))],
    },
    Case {
        name: "refactor",
        goal: "Refactor billing.rs so the existing total function and a new public sum_lines function share one checked calculation. sum_lines should accept any IntoIterator<Item = (u32, u32)> and return Option<u64>. Retain total's signature and behavior, including overflow and empty input. Change only billing.rs. Run the Rust 2024 project check and fix failures.",
        fixed: &[("tests.rs", include_str!("refactor/tests.rs"))],
        edits: &[("billing.rs", Some(include_str!("refactor/billing.rs")))],
    },
    Case {
        name: "pipeline",
        goal: "Implement a two-stage daily report using Rust 2024 and the standard library. First finish parse.rs. Parse each nonempty line as an ASCII letters-only name, a colon and an i64 change, in order. Then create report.rs with pub fn render(input: &str) -> Option<String>. Sum each case-sensitive name's changes, sort by name and print one name=total line per name with a final newline. Empty input yields an empty string. Reject malformed input or sum overflow with None. Change only these two files. Run the project check and fix failures.",
        fixed: &[("tests.rs", include_str!("pipeline/tests.rs"))],
        edits: &[
            ("parse.rs", Some(include_str!("pipeline/parse.rs"))),
            ("report.rs", None),
        ],
    },
];
