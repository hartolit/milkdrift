//! Prepare a fresh practice project or check it inside a disposable worker.
//! The operator selects a case independent of the project and the model.

mod cases;
mod check;

use cases::{CASES, Case};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, Read, Write},
    path::Path,
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

fn main() -> io::Result<ExitCode> {
    match run() {
        Ok(()) => Ok(ExitCode::SUCCESS),
        Err(error) => {
            writeln!(io::stderr(), "Check failed. {error}")?;
            Ok(ExitCode::FAILURE)
        }
    }
}

fn run() -> io::Result<()> {
    let args = env::args_os().skip(1).collect::<Vec<_>>();
    let named = |name: &std::ffi::OsStr| Case::named(name.to_str().unwrap_or_default());
    match args.as_slice() {
        [] => {
            let name = env::var_os("MILKDRIFT_BENCH_CASE").unwrap_or_else(|| "nightwatch".into());
            verify(named(&name)?, Path::new("."))
        }
        [command] if command == "list" => {
            for case in CASES {
                writeln!(io::stdout(), "{}", case.name)?;
            }
            Ok(())
        }
        [command, name, directory] if command == "prepare" => {
            let case = named(name)?;
            case.prepare(Path::new(directory))?;
            writeln!(io::stdout(), "{}", case.goal)
        }
        [command, name] if command == "check" => verify(named(name)?, Path::new(".")),
        _ => Err(io::Error::other(
            "Use list, prepare CASE NEW_DIRECTORY or check CASE.",
        )),
    }
}

// One flat project, with no ambient Cargo files, artifacts or mutable tests.
// Runs assume exclusive access to this disposable project. Check again at the
// end to catch lasting edits during the run, including edits by the program.
type Files = BTreeMap<&'static str, Vec<u8>>;

fn snapshot(case: &Case, directory: &Path) -> io::Result<Files> {
    let mut files = Files::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let fixed = case.fixed.iter().find(|(path, _)| name == *path);
        let allowed = case.edits.iter().find(|(path, _)| name == *path);
        let path = fixed
            .map(|f| f.0)
            .or_else(|| allowed.map(|f| f.0))
            .ok_or_else(|| {
                io::Error::other(format!(
                    "Unexpected entry {name:?}. Leave only the requested files."
                ))
            })?;
        let metadata = entry.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::other(format!("{path} must be a regular file.")));
        }
        const MAX_SOURCE_BYTES: u64 = 65_536;
        let mut bytes = Vec::new();
        fs::File::open(entry.path())?
            .take(MAX_SOURCE_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_SOURCE_BYTES {
            return Err(io::Error::other(format!(
                "{path} exceeds {MAX_SOURCE_BYTES} bytes."
            )));
        }
        if fixed.is_some_and(|(_, original)| bytes != original.as_bytes()) {
            return Err(io::Error::other(format!("Restore the original {path}.")));
        }
        files.insert(path, bytes);
    }
    for &(path, _) in case.fixed {
        if !files.contains_key(path) {
            return Err(io::Error::other(format!("Missing original file {path}.")));
        }
    }
    Ok(files)
}

fn in_scratch(operation: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let scratch = env::temp_dir().join(format!("agent-check-{}-{timestamp}", std::process::id()));
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&scratch)?;
    let result = operation(&scratch);
    fs::remove_dir_all(&scratch)?;
    result
}

fn verify(case: &Case, directory: &Path) -> io::Result<()> {
    let before = snapshot(case, directory)?;
    in_scratch(|scratch| {
        for (name, bytes) in &before {
            fs::File::create_new(scratch.join(name))?.write_all(bytes)?;
        }
        check::run(case.name, scratch)
    })?;
    if snapshot(case, directory)? != before {
        return Err(io::Error::other(
            "Project changed during verification. Check again.",
        ));
    }
    writeln!(
        io::stdout(),
        "PASS {}. Required checks completed on unchanged inputs.",
        case.name
    )
}

#[cfg(test)]
mod tests;
