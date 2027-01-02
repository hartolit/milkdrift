//! Compact project operations for an installed Linux worker image. The
//! worker supplies the project mount and enforces the process lifetime.
use std::io::{self, Write};
use std::process::ExitCode;

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod project;

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn run() -> io::Result<ExitCode> {
    use std::path::Path;
    let root = Path::new("/project");
    if std::env::current_dir()? != root {
        return Err(io::Error::other(
            "This tool needs the /project working directory",
        ));
    }
    // Keep the command name and one excess argument so an oversized
    // request is rejected instead of running a shortened command.
    let args = std::env::args_os()
        .skip(1)
        .take(project::MAX_SCRATCH_ARGV + 2)
        .map(|arg| {
            arg.into_string()
                .map_err(|_| io::Error::other("Expected UTF-8 arguments"))
        })
        .collect::<io::Result<Vec<_>>>()?;
    let args = args.iter().map(String::as_str).collect::<Vec<_>>();
    if let ["scratch", argv @ ..] = args.as_slice() {
        return project::scratch(root, argv);
    }
    if args.as_slice() == ["check"] {
        return project::check(Path::new("/usr/local/bin/milkdrift-check"));
    }
    let text = project::run(
        root,
        Path::new("/usr/local/share/milkdrift-baseline"),
        &args,
    )?;
    io::stdout().write_all(text.as_bytes())?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
fn run() -> io::Result<ExitCode> {
    Err(io::Error::other("The project worker requires Linux x86-64"))
}

fn main() -> ExitCode {
    match run() {
        Ok(status) => status,
        Err(error) => {
            if writeln!(io::stderr(), "{error}").is_err() {
                return ExitCode::FAILURE;
            }
            ExitCode::from(2)
        }
    }
}
