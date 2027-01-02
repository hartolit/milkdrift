//! Produce compact answers to one operation. The managed worker bounds
//! time and resources and retains the command outcome for the host.
mod files;
#[cfg(test)]
mod tests;

use files::{Edit, contents, inventory, project_path, revision};
use std::fmt::Write as _;
use std::io::{self, Error, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};

const RESPONSE: usize = 12 * 1024;
const STREAM: usize = 4096;
const ARG_BYTES: usize = 32_768;
pub(super) const MAX_SCRATCH_ARGV: usize = 4096;

// Worker output sits inside a JSON document that the model loop quotes
// again. Charge for escape expansion so a control-heavy file cannot fill
// the entire feedback budget even when its original bytes fit.
fn compact(mut text: String, limit: usize) -> String {
    const NOTE: &str = "\n[output clipped]\n";
    let mut encoded = 0;
    for (offset, ch) in text.char_indices() {
        encoded += match ch {
            '"' | '\\' => 4,
            '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 3,
            '\0'..='\u{1f}' => 7,
            _ => ch.len_utf8(),
        };
        if offset + ch.len_utf8() + NOTE.len() > limit || encoded > limit * 2 {
            text.truncate(offset);
            text.push_str(NOTE);
            break;
        }
    }
    text
}

fn positive(value: &str) -> io::Result<usize> {
    value
        .parse()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| Error::other("Use a positive line number or count"))
}

fn read(root: &Path, path: &str, first: &str, count: usize) -> io::Result<String> {
    let path = project_path(path)?;
    let bytes = contents(root, path)?;
    let text = std::str::from_utf8(&bytes).map_err(Error::other)?;
    let first = if let Some(name) = first.strip_prefix('@') {
        text.lines()
            .position(|line| {
                !name.is_empty()
                    && line
                        .split(|c: char| !c.is_alphanumeric() && c != '_')
                        .any(|word| word == name)
            })
            .map(|i| i + 1)
            .ok_or_else(|| Error::other("Identifier not found"))?
    } else {
        positive(first)?
    };
    let mut lines = text.split_inclusive('\n').skip(first - 1).peekable();
    if lines.peek().is_none() && !(text.is_empty() && first == 1) {
        return Err(Error::other("First line is past the end of the file"));
    }
    let mut output = format!(
        "=== {path} (rev {}, from line {first}) ===\n",
        revision(text)
    );
    for line in lines.by_ref().take(count) {
        output.push_str(line);
    }
    if lines.next().is_some() {
        output.push_str("\n[more lines]\n");
    }
    Ok(output)
}

fn changes(root: &Path, baseline: &Path) -> io::Result<String> {
    let mut old = inventory(baseline)?;
    let mut report = String::new();
    for (path, size) in inventory(root)? {
        match old.remove(&path) {
            None => writeln!(report, "A {path}").map_err(Error::other)?,
            Some(previous)
                if previous != size
                    || (!path.ends_with('/')
                        && contents(root, &path)? != contents(baseline, &path)?) =>
            {
                writeln!(report, "M {path} ({previous} -> {size} bytes)").map_err(Error::other)?
            }
            Some(_) => {}
        }
    }
    for path in old.keys() {
        writeln!(report, "D {path}").map_err(Error::other)?;
    }
    if report.is_empty() {
        report.push_str("No content changes\n");
    }
    Ok(report)
}

pub(super) fn run(root: &Path, baseline: &Path, args: &[&str]) -> io::Result<String> {
    if args.len() > 9 || args.iter().map(|arg| arg.len()).sum::<usize>() > ARG_BYTES {
        return Err(Error::other(
            "Project command exceeds its argument allowance",
        ));
    }
    let response = match args {
        ["inspect", paths @ ..] => {
            let mut output = String::new();
            for (file, bytes) in inventory(root)? {
                writeln!(output, "{file} ({bytes} bytes)").map_err(Error::other)?;
            }
            if output.is_empty() {
                output.push_str("Empty project\n");
            }
            for path in paths {
                output.push('\n');
                match read(root, path, "1", usize::MAX) {
                    Ok(text) => output.push_str(&text),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        writeln!(output, "=== {path} (missing) ===").map_err(Error::other)?;
                    }
                    Err(error) => return Err(error),
                }
            }
            output
        }
        ["read", path] => read(root, path, "1", 160)?,
        ["read", path, first] => read(root, path, first, 160)?,
        ["read", path, first, count] => read(root, path, first, positive(count)?)?,
        ["patch", path, old, new] => files::edit(root, project_path(path)?, Edit::Patch(old), new)?,
        ["replace", path, rev, new] => {
            files::edit(root, project_path(path)?, Edit::Replace(rev), new)?
        }
        ["changes"] => changes(root, baseline)?,
        _ => {
            return Err(Error::other(
                "Use inspect [PATH ...], read PATH [FIRST [COUNT]], patch PATH OLD NEW, replace PATH REV NEW, changes, check or scratch /PROGRAM [ARG ...]",
            ));
        }
    };
    Ok(compact(response, RESPONSE))
}

// The managed worker supplies a fresh /tmp for each command. Refuse an
// existing directory rather than sharing a previous command's files.
pub(super) fn scratch(root: &Path, argv: &[&str]) -> io::Result<ExitCode> {
    let mut command = scratch_command(root, Path::new("/tmp/milkdrift-build"), argv)?;
    // Stay inside the worker's existing capture and lifetime boundary.
    // Successful exec replaces this process, including its exit status.
    Err(command.exec())
}

fn scratch_command(root: &Path, work: &Path, argv: &[&str]) -> io::Result<Command> {
    let (program, args) = argv
        .split_first()
        .filter(|(program, _)| Path::new(program).is_absolute())
        .ok_or_else(|| Error::other("A temporary build requires an absolute executable path"))?;
    if argv.len() > MAX_SCRATCH_ARGV
        || argv.iter().any(|arg| arg.contains('\0'))
        || argv.iter().map(|arg| arg.len()).sum::<usize>() > ARG_BYTES
    {
        return Err(Error::other(
            "Use at most 4096 NUL-free arguments totalling at most 32 KiB",
        ));
    }
    files::copy_project(root, work)?;
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(work)
        .env("PWD", work)
        .env("TMPDIR", "/tmp")
        .env("TMP", "/tmp")
        .env("TEMP", "/tmp");
    Ok(command)
}

fn capture(mut stream: impl Read) -> io::Result<String> {
    let mut bytes = Vec::new();
    stream
        .by_ref()
        .take(STREAM as u64 + 1)
        .read_to_end(&mut bytes)?;
    // Drain excess output too. Closing a full pipe early could change a
    // successful verifier's exit status. The container deadline still applies.
    io::copy(&mut stream, &mut io::sink())?;
    Ok(compact(
        String::from_utf8_lossy(&bytes).into_owned(),
        STREAM,
    ))
}

pub(super) fn check(program: &Path) -> io::Result<ExitCode> {
    if !program.symlink_metadata()?.is_file() {
        return Err(Error::other(
            "The image must provide a regular check executable",
        ));
    }
    let mut child = Command::new(program)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let result = std::thread::scope(|scope| {
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| Error::other("Missing check stderr"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| Error::other("Missing check stdout"))?;
        let errors = std::thread::Builder::new().spawn_scoped(scope, move || capture(stderr))?;
        let output = capture(stdout);
        let errors = errors
            .join()
            .map_err(|_| Error::other("Check output reader stopped"))?;
        Ok::<_, io::Error>((output?, errors?))
    });
    let status = child.wait()?;
    let (stdout, stderr) = result?;
    io::stdout().write_all(stdout.as_bytes())?;
    io::stderr().write_all(stderr.as_bytes())?;
    let code = status
        .code()
        .and_then(|code| u8::try_from(code).ok())
        .ok_or_else(|| Error::other("Check terminated without an exit code"))?;
    Ok(ExitCode::from(code))
}
