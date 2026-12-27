use milkdrift_evidence::{
    EvidenceResult,
    application::{ensure, write_private},
};
use std::{
    fmt::Write as _,
    fs,
    io::{ErrorKind, Read as _},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub(super) const WALL_MS: u64 = 30_000;
const CANCEL: &str = "cancel";
const OCCUPIED: &str = "occupied";

// Only the pinned copy under tools/ can use the private growth fixture.
// Neither the submitted task nor the helper's arguments choose a release path.
pub(super) fn growth_directory(executable: &Path) -> EvidenceResult<PathBuf> {
    let executable = executable.canonicalize()?;
    let helper = format!("tools/cargo-report{}", std::env::consts::EXE_SUFFIX);
    ensure(
        executable.ends_with(helper),
        "expected the pinned growth report helper",
    )?;
    let root = executable
        .parent()
        .and_then(Path::parent)
        .ok_or("missing growth fixture root")?;
    let directory = root.join("daemon-a");
    ensure(
        directory.canonicalize()? == directory && directory.is_dir(),
        "invalid growth daemon directory",
    )?;
    Ok(directory)
}

pub(super) struct GrowthBarrier(PathBuf);

impl GrowthBarrier {
    pub(super) fn prepare(directory: &Path) -> EvidenceResult<Self> {
        let barrier = Self::arm(directory)?;
        for role in [CANCEL, OCCUPIED] {
            write_private(&barrier.arrival_path(role), b"")?;
        }
        Ok(barrier)
    }

    fn arm(directory: &Path) -> EvidenceResult<Self> {
        let barrier = Self(directory.join("release-reports"));
        ensure(!barrier.released()?, "growth reports were already released")?;
        Ok(barrier)
    }

    fn arrival_path(&self, role: &str) -> PathBuf {
        self.0.with_file_name(format!("report-{role}.lock"))
    }

    // The helper opens an existing file read-only. Its shared lock disappears
    // even on forced termination, unlike a marker left behind by a dead child.
    fn arrive(&self, role: &str, deadline: Instant) -> EvidenceResult<fs::File> {
        let handle = fs::File::open(self.arrival_path(role))?;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            ensure(!remaining.is_zero(), "growth report arrival timed out")?;
            match handle.try_lock_shared() {
                Ok(()) => return Ok(handle),
                // A driver checking for arrival briefly owns the exclusive lock.
                Err(fs::TryLockError::WouldBlock) => {
                    std::thread::sleep(remaining.min(Duration::from_millis(5)));
                }
                Err(fs::TryLockError::Error(error)) => return Err(error.into()),
            }
        }
    }

    fn present(&self, role: &str) -> EvidenceResult<bool> {
        let handle = fs::File::options()
            .read(true)
            .write(true)
            .open(self.arrival_path(role))?;
        match handle.try_lock() {
            Ok(()) => Ok(false),
            Err(fs::TryLockError::WouldBlock) => Ok(true),
            Err(fs::TryLockError::Error(error)) => Err(error.into()),
        }
    }

    pub(super) async fn wait_for_helpers(&self, deadline: Instant) -> EvidenceResult {
        loop {
            let cancel = self.present(CANCEL)?;
            let occupied = self.present(OCCUPIED)?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!(
                    "growth report helpers did not reach the barrier in time (cancel={cancel}, occupied={occupied})"
                )
                .into());
            }
            if cancel && occupied {
                return Ok(());
            }
            tokio::time::sleep(remaining.min(Duration::from_millis(25))).await;
        }
    }

    pub(super) fn confirm_survivor(&self) -> EvidenceResult {
        ensure(
            !self.present(CANCEL)?,
            "cancelled report still held its lock",
        )?;
        ensure(
            self.present(OCCUPIED)?,
            "surviving report left before release",
        )
    }

    fn released(&self) -> EvidenceResult<bool> {
        match fs::symlink_metadata(&self.0) {
            Ok(file) if file.is_file() && file.len() == 0 => Ok(true),
            Ok(_) => Err("invalid growth report release".into()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn wait(self, deadline: Instant) -> EvidenceResult {
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            ensure(!remaining.is_zero(), "growth report release timed out")?;
            if self.released()? {
                return Ok(());
            }
            std::thread::sleep(remaining.min(Duration::from_millis(25)));
        }
    }

    pub(super) fn release(self) -> EvidenceResult {
        write_private(&self.0, b"")?;
        Ok(())
    }
}

fn held_report(growth_barrier: bool, bytes: &[u8]) -> Option<&'static str> {
    match (growth_barrier, bytes) {
        (true, b"[package]\nname='cancel'\n") => Some(CANCEL),
        (true, b"[package]\nname='occupied'\n") => Some(OCCUPIED),
        _ => None,
    }
}

pub(super) fn run(path: &Path, delay_ms: u64, growth_barrier: bool) -> EvidenceResult {
    let deadline = Instant::now() + Duration::from_millis(WALL_MS);
    ensure(delay_ms <= 10_000, "report delay exceeds fixture bound")?;
    let file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(1_048_577).read_to_end(&mut bytes)?;
    ensure(bytes.len() <= 1_048_576, "manifest exceeds 1 MiB")?;
    let text = std::str::from_utf8(&bytes)?;
    let manifest: toml::Value = toml::from_str(text)?;
    let result = describe(&manifest, &bytes)?;
    if let Some(role) = held_report(growth_barrier, &bytes) {
        let directory = growth_directory(&std::env::current_exe()?)?;
        let barrier = GrowthBarrier::arm(&directory)?;
        let _arrival = barrier.arrive(role, deadline)?;
        barrier.wait(deadline)?;
    } else {
        std::thread::sleep(Duration::from_millis(delay_ms));
    }
    fs::write("report.txt", result.as_bytes())?;
    Ok(())
}

fn describe(manifest: &toml::Value, bytes: &[u8]) -> EvidenceResult<String> {
    let mut output = String::from("Cargo project analysis\n======================\n");
    writeln!(output, "Captured manifest bytes: {}", bytes.len())?;
    writeln!(output, "Captured digest: b3_{}", blake3::hash(bytes))?;
    if let Some(package) = manifest.get("package").and_then(toml::Value::as_table) {
        writeln!(
            output,
            "Package: {}",
            package
                .get("name")
                .and_then(toml::Value::as_str)
                .unwrap_or("[inherited or absent]")
        )?;
        for field in ["version", "edition", "rust-version", "description"] {
            if let Some(value) = package.get(field) {
                writeln!(output, "{field}: {value}")?;
            }
        }
    }
    if let Some(workspace) = manifest.get("workspace").and_then(toml::Value::as_table) {
        if let Some(members) = workspace.get("members").and_then(toml::Value::as_array) {
            writeln!(output, "Workspace members: {}", members.len())?;
            for member in members {
                writeln!(output, "  Member: {member}")?;
            }
        }
        dependencies(
            &mut output,
            workspace.get("dependencies"),
            "Workspace dependency",
        )?;
    }
    for (key, label) in [
        ("dependencies", "Dependency"),
        ("dev-dependencies", "Development dependency"),
        ("build-dependencies", "Build dependency"),
    ] {
        dependencies(&mut output, manifest.get(key), label)?;
    }
    if let Some(targets) = manifest.get("target").and_then(toml::Value::as_table) {
        for (target, table) in targets {
            writeln!(output, "Platform selector: {target}")?;
            for key in ["dependencies", "dev-dependencies", "build-dependencies"] {
                dependencies(&mut output, table.get(key), "Platform dependency")?;
            }
        }
    }
    let mut explicit_targets = 0usize;
    for kind in ["lib", "bin", "example", "test", "bench"] {
        if let Some(value) = manifest.get(kind) {
            if let Some(entries) = value.as_array() {
                for entry in entries {
                    writeln!(output, "Declared {kind} target: {entry}")?;
                    explicit_targets += 1;
                }
            } else {
                writeln!(output, "Declared {kind} target: {value}")?;
                explicit_targets += 1;
            }
        }
    }
    writeln!(output, "Explicit target declarations: {explicit_targets}")?;
    if let Some(features) = manifest.get("features").and_then(toml::Value::as_table) {
        for (name, value) in features {
            writeln!(output, "Feature {name}: {value}")?;
        }
    }
    writeln!(
        output,
        "\nScope: this report parses the supplied manifest bytes. It does not resolve a lockfile, access the network, compile code, or infer targets from files that were not supplied."
    )?;
    ensure(
        output.len() <= 65_536,
        "computed manifest report exceeds output bound",
    )?;
    Ok(output)
}

fn dependencies(output: &mut String, value: Option<&toml::Value>, label: &str) -> EvidenceResult {
    if let Some(values) = value.and_then(toml::Value::as_table) {
        for (name, configuration) in values {
            writeln!(output, "{label}: {name} = {configuration}")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_occupied_growth_reports_wait_for_release() {
        for role in ["cancel", "occupied"] {
            let manifest = format!("[package]\nname='{role}'\n");
            assert_eq!(held_report(true, manifest.as_bytes()), Some(role));
            assert!(held_report(false, manifest.as_bytes()).is_none());
        }
        for name in ["waiting", "neighbor", "repaired", "../cancel"] {
            let manifest = format!("[package]\nname='{name}'\n");
            assert!(held_report(true, manifest.as_bytes()).is_none());
        }
    }

    #[tokio::test]
    async fn growth_barrier_requires_two_live_helpers_then_only_the_survivor() -> EvidenceResult {
        let directory = tempfile::tempdir()?;
        let driver = GrowthBarrier::prepare(directory.path())?;
        let helper = GrowthBarrier::arm(directory.path())?;
        let deadline = Instant::now() + Duration::from_secs(2);
        let cancel = helper.arrive(CANCEL, deadline)?;
        assert!(driver.present(CANCEL)?);
        assert!(!driver.present(OCCUPIED)?);
        let survivor = helper.arrive(OCCUPIED, deadline)?;
        driver.wait_for_helpers(deadline).await?;
        assert!(driver.confirm_survivor().is_err());
        drop(cancel);
        driver.confirm_survivor()?;
        drop(survivor);
        assert!(driver.confirm_survivor().is_err());
        assert!(!driver.released()?);
        Ok(())
    }

    #[tokio::test]
    async fn growth_barrier_reports_the_missing_helper_without_releasing() -> EvidenceResult {
        let directory = tempfile::tempdir()?;
        let driver = GrowthBarrier::prepare(directory.path())?;
        let helper = GrowthBarrier::arm(directory.path())?;
        let _arrival = helper.arrive(CANCEL, Instant::now() + Duration::from_secs(2))?;
        let missing = driver
            .wait_for_helpers(Instant::now() + Duration::from_millis(10))
            .await;
        assert!(
            matches!(missing, Err(error) if error.to_string().contains("cancel=true, occupied=false"))
        );
        assert!(!driver.released()?);
        assert!(helper.arrive(OCCUPIED, Instant::now()).is_err());
        Ok(())
    }

    #[test]
    fn growth_reports_require_a_new_release_before_the_deadline() -> EvidenceResult {
        let directory = tempfile::tempdir()?;
        let arm = || GrowthBarrier::arm(directory.path());
        assert!(arm()?.wait(Instant::now()).is_err());
        let report = arm()?;
        let driver = arm()?;
        let duplicate = arm()?;
        assert!(!report.released()?);
        driver.release()?;
        report.wait(Instant::now() + Duration::from_secs(1))?;
        assert!(duplicate.release().is_err());
        assert!(arm().is_err());
        Ok(())
    }

    #[test]
    fn a_malformed_release_cannot_publish_the_report() -> EvidenceResult {
        let directory = tempfile::tempdir()?;
        let report = GrowthBarrier::arm(directory.path())?;
        fs::write(&report.0, b"unexpected")?;
        assert!(
            report
                .wait(Instant::now() + Duration::from_secs(1))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn report_follows_supplied_manifest_instead_of_returning_fixed_content() -> EvidenceResult {
        let first = "[package]\nname='train-routes'\nversion='0.1.0'\n[dependencies]\nserde='1'\n[[bin]]\nname='routes'\npath='src/main.rs'\n";
        let second = "[package]\nname='learned-animation'\nversion='0.2.0'\n[dependencies]\nndarray='0.16'\n";
        let a = describe(&toml::from_str(first)?, first.as_bytes())?;
        let b = describe(&toml::from_str(second)?, second.as_bytes())?;
        assert!(a.contains("Package: train-routes"));
        assert!(a.contains("Dependency: serde"));
        assert!(a.contains("Explicit target declarations: 1"));
        assert!(b.contains("Package: learned-animation"));
        assert!(b.contains("Dependency: ndarray"));
        assert!(!b.contains("Dependency: serde"));
        assert_ne!(a, b);
        Ok(())
    }
}
