//! Compile in a fresh directory with the worker image's Rust compiler. A
//! previous executable or a model-supplied result cannot satisfy a test.

use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
    process::{Command, Output, Stdio},
    thread,
};

const NIGHT: &str = include_str!("nightwatch/tonight.csv");

pub(super) fn run(case: &str, directory: &Path) -> io::Result<()> {
    if case != "nightwatch" {
        return suite(directory, "tests.rs", 3);
    }
    fs::File::create_new(directory.join("oracle.rs"))?
        .write_all(include_bytes!("nightwatch/oracle.rs"))?;
    suite(directory, "reader_tests.rs", 5)?;
    suite(directory, "planner_tests.rs", 7)?;
    compile(directory, "main.rs", "nightwatch", false)?;
    suite(directory, "cli_tests.rs", 6)?;
    let sample = execute(directory, "./nightwatch", &["5"], NIGHT.as_bytes())?;
    if !sample.status.success() || !sample.stderr.is_empty() || sample.stdout != b"score 25\nA D\n"
    {
        return Err(failed("Expected score 25 then A D for gap 5", &sample));
    }
    writeln!(
        io::stdout(),
        "./nightwatch 5 < tonight.csv printed score 25 then A D"
    )?;
    let invalid = execute(directory, "./nightwatch", &[], &[0xff])?;
    if invalid.status.code() != Some(2) || invalid.stderr.is_empty() || !invalid.stdout.is_empty() {
        return Err(failed(
            "Invalid UTF-8 needs stderr, empty stdout and exit 2",
            &invalid,
        ));
    }
    writeln!(io::stdout(), "Invalid UTF-8 rejected with exit 2.")?;
    suite(directory, "oracle.rs", 2)?;
    writeln!(io::stdout(), "2,000 schedules matched exhaustive search.")
}

fn suite(directory: &Path, source: &str, expected: usize) -> io::Result<()> {
    compile(directory, source, "run-tests", true)?;
    let mut output = execute(directory, "./run-tests", &["--test-threads=1"], &[])?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let summary = stdout
        .lines()
        .find(|line| line.starts_with("test result: ok."));
    let passed = summary
        .and_then(|line| line.split_whitespace().nth(3))
        .and_then(|count| count.parse::<usize>().ok());
    if !output.status.success() || passed.is_none_or(|value| value < expected) {
        // A short status excerpt should show the assertion and values.
        // The list of successful tests can fill that space by itself.
        if let Some((_, failures)) = stdout.split_once("\nfailures:\n\n") {
            output.stdout = failures.as_bytes().to_vec();
        }
        return Err(failed(source, &output));
    }
    writeln!(
        io::stdout(),
        "{source} passed all {expected} required tests."
    )
}

fn compile(directory: &Path, source: &str, program: &str, test: bool) -> io::Result<()> {
    let mut args = vec!["--edition", "2024", "-o", program];
    if test {
        args.push("--test");
    }
    args.push(source);
    let output = execute(directory, "rustc", &args, &[])?;
    if !output.status.success() {
        return Err(failed(source, &output));
    }
    Ok(())
}

fn failed(step: &str, output: &Output) -> io::Error {
    let streams = [&output.stderr[..], &output.stdout[..]].concat();
    let text = String::from_utf8_lossy(&streams);
    let mut detail = text[..text.floor_char_boundary(2_048)].to_owned();
    if detail.len() < text.len() {
        detail.push_str("\n[diagnostic shortened]");
    }
    io::Error::other(format!("{step} ({})\n{detail}", output.status))
}

// The worker enforces a deadline and process limits. Drain both pipes
// concurrently so diagnostics cannot block each other or grow unchecked.
fn execute(directory: &Path, program: &str, args: &[&str], input: &[u8]) -> io::Result<Output> {
    let mut child = Command::new(program)
        .current_dir(directory)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| io::Error::other(format!("Cannot start {program}. {error}")))?;
    let sent = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("Missing stdin pipe"))?
        .write_all(input);
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("Missing stdout pipe"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("Missing stderr pipe"))?;
    let error_reader = thread::spawn(move || read_bounded(stderr));
    let out = read_bounded(stdout);
    let err = error_reader
        .join()
        .map_err(|_| io::Error::other("Failed to collect stderr"));
    let status = child.wait()?;
    sent?;
    Ok(Output {
        status,
        stdout: out?,
        stderr: err??,
    })
}

fn read_bounded(stream: impl Read) -> io::Result<Vec<u8>> {
    const LIMIT: u64 = 8192;
    let mut data = Vec::new();
    stream.take(LIMIT + 1).read_to_end(&mut data)?;
    if data.len() as u64 > LIMIT {
        return Err(io::Error::other("Check output exceeded 8 KiB."));
    }
    Ok(data)
}

#[test]
fn excessive_output_fails_instead_of_truncating_a_test_result() -> io::Result<()> {
    let data = [b'x'; 8193];
    assert_eq!(read_bounded(&data[..8192])?.len(), 8192);
    assert!(read_bounded(data.as_slice()).is_err());
    Ok(())
}
