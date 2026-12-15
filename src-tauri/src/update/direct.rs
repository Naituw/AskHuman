//! DirectUpdater: applies in-place updates for standalone binary installations (`install.sh`,
//! manual downloads, `~/.local/bin/AskHuman`) by fetching the platform npm tarball directly over
//! HTTPS without requiring Node.js or the npm CLI.
//!
//! Flow: fetch `askhuman/latest` -> reject downgrade/stale metadata -> fetch exact
//! `@humaninloop/<platform>/<version>` -> stream-download `.tgz` with fail-closed SHA-512 SRI ->
//! bounded pure-Rust single-file extraction -> (macOS) Apple Developer ID `codesign -R` ->
//! backup `.bak` -> atomic rename. Does not restart; daemon graceful-drain handles switchover.

use super::registry::{
    download_verified_tarball_from, extract_single_file_from_tgz, fetch_latest_main_from,
    fetch_package_version_from, platform_package_and_entry, NPM_REGISTRY_ORIGIN,
};
use super::{ProgressCb, Updater};
use anyhow::{anyhow, Context, Result};
use std::io::{Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Maximum downloaded compressed platform `.tgz` size (256 MiB).
const MAX_PLATFORM_TARBALL_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum total uncompressed bytes allowed while scanning the platform `.tgz` (320 MiB).
const MAX_PLATFORM_ARCHIVE_UNCOMPRESSED_BYTES: u64 = 320 * 1024 * 1024;
/// Maximum extracted executable size (256 MiB).
const MAX_PLATFORM_BINARY_BYTES: u64 = 256 * 1024 * 1024;

pub struct DirectUpdater;

impl DirectUpdater {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Updater for DirectUpdater {
    async fn apply(&self, progress: Option<ProgressCb>) -> Result<()> {
        #[cfg(unix)]
        {
            apply_unix(progress).await
        }
        #[cfg(windows)]
        {
            super::ensure_automatic_apply_allowed()?;
            apply_windows(progress).await
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = progress;
            Err(anyhow!("auto-update is unsupported on this platform"))
        }
    }
}

/// Refuses downgrades and stale registry responses older than an already-observed release.
fn validate_apply_candidate(
    candidate: &str,
    running_version: &str,
    persisted_latest: &str,
) -> Result<()> {
    if super::compare_versions(candidate, running_version) <= 0 {
        return Err(anyhow!(
            "refusing update to {candidate}: already running {running_version}"
        ));
    }
    if !persisted_latest.is_empty() && super::compare_versions(candidate, persisted_latest) < 0 {
        return Err(anyhow!(
            "registry returned {candidate}, which is older than observed {persisted_latest}; recheck updates and retry"
        ));
    }
    Ok(())
}

/// Downloads the verified platform `.tgz` from `origin` and extracts `expected_entry` directly
/// into `staged_file`, returning the verified version string.
#[allow(clippy::too_many_arguments)]
async fn download_and_extract_platform_binary_from(
    origin: &str,
    require_https: bool,
    platform_pkg: &str,
    expected_entry: &str,
    running_version: &str,
    persisted_latest: &str,
    staged_file: &mut std::fs::File,
    progress: Option<ProgressCb>,
) -> Result<String> {
    let main_dist = fetch_latest_main_from(origin, require_https, true).await?;
    validate_apply_candidate(&main_dist.version, running_version, persisted_latest)?;

    let pkg_dist = fetch_package_version_from(
        origin,
        require_https,
        platform_pkg,
        &main_dist.version,
        true,
    )
    .await?;

    let mut archive_file =
        tempfile::NamedTempFile::new().context("failed to create temporary archive file")?;
    download_verified_tarball_from(
        origin,
        require_https,
        &pkg_dist,
        archive_file.as_file_mut(),
        MAX_PLATFORM_TARBALL_BYTES,
        progress,
    )
    .await?;

    archive_file
        .as_file_mut()
        .seek(SeekFrom::Start(0))
        .context("failed to rewind downloaded archive")?;

    let extracted = extract_single_file_from_tgz(
        archive_file.as_file_mut(),
        expected_entry,
        MAX_PLATFORM_ARCHIVE_UNCOMPRESSED_BYTES,
        MAX_PLATFORM_BINARY_BYTES,
        staged_file,
    )?;
    match extracted {
        Some(n) if n > 0 => Ok(pkg_dist.version),
        Some(_) => Err(anyhow!(
            "extracted executable {expected_entry} is empty; aborting update"
        )),
        None => Err(anyhow!(
            "platform package {platform_pkg} missing executable entry {expected_entry}"
        )),
    }
}

#[cfg(unix)]
async fn apply_unix(progress: Option<ProgressCb>) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    super::ensure_automatic_apply_allowed()?;

    let (platform_pkg, expected_entry) = platform_package_and_entry()
        .ok_or_else(|| anyhow!("auto-update is unsupported on this platform"))?;
    let current = super::resolve_install_target().context("failed to resolve install target")?;
    let dir = current
        .parent()
        .ok_or_else(|| anyhow!("failed to locate installation directory"))?;

    let staged_path = dir.join(format!(".AskHuman.new-{}", uuid::Uuid::new_v4()));
    let mut staged_file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged_path)
        .context("failed to create staged executable")?;
    let mut staged_guard = FileCleanupGuard::new(staged_path.clone());

    let running_version = super::current_version();
    let persisted_latest = super::state::load().latest_version;
    download_and_extract_platform_binary_from(
        NPM_REGISTRY_ORIGIN,
        true,
        platform_pkg,
        expected_entry,
        &running_version,
        &persisted_latest,
        &mut staged_file,
        progress,
    )
    .await?;
    drop(staged_file);

    let mut perms = std::fs::metadata(&staged_path)?.permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&staged_path, perms).context("failed to chmod staged executable")?;

    // macOS: verify Apple Developer ID TeamID and Identifier on the same-directory staged file
    // immediately before atomic rename to prevent TOCTOU swaps.
    #[cfg(target_os = "macos")]
    verify_macos_signature(&staged_path)?;

    if let Some(bak) = backup_path(&current) {
        let _ = std::fs::copy(&current, &bak);
    }

    std::fs::rename(&staged_path, &current).context("failed to replace executable")?;
    staged_guard.disarm();
    Ok(())
}

#[cfg(windows)]
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct WindowsUpdateTransaction {
    target: PathBuf,
    worker: PathBuf,
    expected_version: String,
    #[serde(default)]
    expected_sha256: Option<String>,
    #[serde(default)]
    preserve_runtime_state: bool,
    restart_daemon: bool,
    restart_gui_host: bool,
    parent_pid: u32,
}

#[cfg(windows)]
async fn apply_windows(progress: Option<ProgressCb>) -> Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};

    super::cleanup_stale_windows_workdirs();
    let (platform_pkg, expected_entry) = platform_package_and_entry()
        .ok_or_else(|| anyhow!("auto-update is unsupported on this platform"))?;

    let work = std::env::temp_dir().join(format!("askhuman_update_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&work).context("failed to create temporary update directory")?;
    let worker = work.join("AskHuman.exe");
    let mut worker_file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&worker)
        .context("failed to create staged Windows executable")?;

    let running_version = super::current_version();
    let persisted_latest = super::state::load().latest_version;
    let expected_version = match download_and_extract_platform_binary_from(
        NPM_REGISTRY_ORIGIN,
        true,
        platform_pkg,
        expected_entry,
        &running_version,
        &persisted_latest,
        &mut worker_file,
        progress,
    )
    .await
    {
        Ok(version) => version,
        Err(err) => {
            drop(worker_file);
            let _ = std::fs::remove_dir_all(&work);
            return Err(err);
        }
    };
    drop(worker_file);

    verify_windows_authenticode(&worker)?;
    let version = Command::new(&worker)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .context("failed to verify downloaded AskHuman.exe")?;
    if !version.status.success()
        || !String::from_utf8_lossy(&version.stdout).contains(&expected_version)
    {
        let _ = std::fs::remove_dir_all(&work);
        return Err(anyhow!("downloaded AskHuman.exe version check failed"));
    }

    let target = super::resolve_install_target().context("failed to resolve AskHuman.exe path")?;
    let transaction = WindowsUpdateTransaction {
        target,
        worker: worker.clone(),
        expected_version,
        expected_sha256: file_sha256(&worker).ok(),
        preserve_runtime_state: false,
        restart_daemon: crate::ipc::transport::connect().await.is_ok(),
        restart_gui_host: crate::ipc::transport::connect_role("gui-host")
            .await
            .is_ok(),
        parent_pid: std::process::id(),
    };
    let transaction_path = work.join("transaction.json");
    crate::integrations::hook_edit::atomic_write_private(
        &transaction_path,
        &serde_json::to_vec(&transaction)?,
    )?;
    let (worker_stdout, worker_stderr) = super::windows_worker_log_files("direct")?;
    let mut command = Command::new(&worker);
    crate::development::routing::guard_fixture_program(worker.as_os_str())?;
    command
        .arg("__update-worker")
        .arg(&transaction_path)
        .creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::from(worker_stdout))
        .stderr(Stdio::from(worker_stderr));
    command
        .spawn()
        .context("failed to spawn Windows update worker")?;
    Ok(())
}

/// Validate the embedded Authenticode signature and its trust chain without displaying UI.
/// The release workflow timestamps every Windows artifact, so WinVerifyTrust also validates the
/// timestamped signature when the short-lived signing certificate has expired.
#[cfg(windows)]
pub(crate) fn verify_windows_authenticode(path: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::WinTrust::{
        WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0,
        WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
        WTD_REVOKE_WHOLECHAIN, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    };

    let wide_path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: wide_path.as_ptr(),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let status = unsafe {
        WinVerifyTrust(
            std::ptr::null_mut(),
            &mut action,
            (&mut data as *mut WINTRUST_DATA).cast(),
        )
    };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    let _ = unsafe {
        WinVerifyTrust(
            std::ptr::null_mut(),
            &mut action,
            (&mut data as *mut WINTRUST_DATA).cast(),
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(anyhow!(
            "Windows Authenticode verification failed for {} (0x{:08x})",
            path.display(),
            status as u32
        ))
    }
}

/// Hidden Windows updater role. It runs from the verified new binary outside the install path,
/// drains long-lived processes, replaces the locked target transactionally, verifies it, and
/// restores the daemon/GUI Host state that existed before the update.
#[cfg(windows)]
pub fn run_windows_worker(args: &[String]) -> Result<()> {
    use std::process::{Command, Stdio};

    let transaction_path = args
        .first()
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("missing update transaction"))?;
    let claimed_path = transaction_path.with_extension("claimed");
    std::fs::rename(&transaction_path, &claimed_path)
        .context("update transaction is missing or already claimed")?;
    let transaction: WindowsUpdateTransaction =
        serde_json::from_slice(&std::fs::read(&claimed_path)?)?;
    let running_worker = std::fs::canonicalize(std::env::current_exe()?)?;
    if running_worker != std::fs::canonicalize(&transaction.worker)? {
        return Err(anyhow!("update worker identity mismatch"));
    }
    if transaction
        .target
        .file_name()
        .and_then(|name| name.to_str())
        != Some("AskHuman.exe")
    {
        return Err(anyhow!("refusing to replace an unexpected target"));
    }

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (daemon_was_running, gui_host_was_running) = runtime.block_on(async {
        let daemon_was_running = crate::ipc::transport::connect().await.is_ok();
        let gui_host_was_running = crate::ipc::transport::connect_role("gui-host")
            .await
            .is_ok();
        // A capable daemon keeps serving until the verified replacement triggers its handoff.
        // Older daemons still finish their legacy callers before the installation proceeds.
        if !crate::client::recovery::available().await {
            let _ = crate::client::request_stop(false).await;
            crate::client::wait_until_down(std::time::Duration::from_secs(24 * 60 * 60)).await;
        }
        let _ = crate::gui_host::shutdown_if_running().await;
        for _ in 0..300 {
            if crate::ipc::transport::connect_role("gui-host")
                .await
                .is_err()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        (daemon_was_running, gui_host_was_running)
    });
    let restart_daemon =
        transaction.restart_daemon || (transaction.preserve_runtime_state && daemon_was_running);
    let restart_gui_host = transaction.restart_gui_host
        || (transaction.preserve_runtime_state && gui_host_was_running);

    let parent_deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while crate::agents::detect::pid_alive(transaction.parent_pid)
        && std::time::Instant::now() < parent_deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    if crate::agents::detect::pid_alive(transaction.parent_pid) {
        return Err(anyhow!("update caller did not exit"));
    }

    let directory = transaction
        .target
        .parent()
        .ok_or_else(|| anyhow!("update target has no parent directory"))?;
    let staged = directory.join(format!(".AskHuman.new-{}.exe", uuid::Uuid::new_v4()));
    std::fs::copy(&running_worker, &staged).context("failed to stage updated executable")?;
    let backup = if transaction.target.exists() {
        let backup = backup_path(&transaction.target)
            .ok_or_else(|| anyhow!("failed to allocate update backup path"))?;
        let replace_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10 * 60);
        loop {
            match std::fs::rename(&transaction.target, &backup) {
                Ok(()) => break,
                Err(error) if std::time::Instant::now() < replace_deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                    let _ = error;
                }
                Err(error) => {
                    return Err(error).context("timed out waiting for AskHuman.exe handles");
                }
            }
        }
        Some(backup)
    } else {
        None
    };
    if let Err(error) = std::fs::rename(&staged, &transaction.target) {
        if let Some(backup) = backup.as_ref() {
            let _ = std::fs::rename(backup, &transaction.target);
        }
        return Err(error).context("failed to install updated executable; restored backup");
    }

    let verification = Command::new(&transaction.target)
        .arg("--version")
        .stdin(Stdio::null())
        .output();
    let version_verified = verification.is_ok_and(|output| {
        output.status.success()
            && String::from_utf8_lossy(&output.stdout).contains(&transaction.expected_version)
    });
    let hash_verified = transaction.expected_sha256.as_ref().is_none_or(|expected| {
        expected.len() == 64
            && expected.chars().all(|ch| ch.is_ascii_hexdigit())
            && file_sha256(&transaction.target)
                .is_ok_and(|actual| actual.eq_ignore_ascii_case(expected))
    });
    let verified = version_verified && hash_verified;
    if !verified {
        let failed = directory.join(format!("AskHuman.failed-{}.exe", uuid::Uuid::new_v4()));
        let _ = std::fs::rename(&transaction.target, failed);
        if let Some(backup) = backup.as_ref() {
            std::fs::rename(backup, &transaction.target)
                .context("updated binary verification failed and rollback failed")?;
        }
        return Err(anyhow!(
            "updated binary verification failed; restored previous version"
        ));
    }

    if restart_daemon {
        let _ = Command::new(&transaction.target)
            .args(["daemon", "start"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    if restart_gui_host {
        let mut command = Command::new(&transaction.target);
        command
            .arg("--gui-host")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::daemon::spawn::configure_background(&mut command);
        let _ = command.spawn();
    }
    let _ = std::fs::remove_file(claimed_path);
    Ok(())
}

#[cfg(windows)]
fn file_sha256(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let mut file = std::fs::File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

#[cfg(not(windows))]
pub fn run_windows_worker(_args: &[String]) -> Result<()> {
    Err(anyhow!(
        "Windows update worker is unavailable on this platform"
    ))
}

/// macOS: enforces Apple Developer ID TeamID and Identifier via `/usr/bin/codesign -R`,
/// blocking ad-hoc signatures or forged identifiers.
#[cfg(target_os = "macos")]
fn verify_macos_signature(path: &Path) -> Result<()> {
    use std::process::Command;
    let requirement = format!(
        "=anchor apple generic and certificate leaf[subject.OU] = \"{}\" and identifier \"{}\"",
        super::EXPECTED_TEAM_ID,
        super::EXPECTED_MACOS_IDENTIFIER,
    );
    let verify = Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict", "-R", &requirement, "--"])
        .arg(path)
        .output()
        .context("failed to execute /usr/bin/codesign verification")?;
    if !verify.status.success() {
        return Err(anyhow!(
            "code signature verification failed: {}",
            String::from_utf8_lossy(&verify.stderr).trim()
        ));
    }
    Ok(())
}

/// Allocates a backup path `<exe>.<ver>.bak` (with numeric suffix on collision).
/// Uses `symlink_metadata` so a dangling symlink is treated as occupied rather than followed.
fn backup_path(current: &Path) -> Option<PathBuf> {
    let dir = current.parent()?;
    let stem = current.file_name()?.to_str()?;
    let ver = super::current_version();
    let mut p = dir.join(format!("{stem}.{ver}.bak"));
    let mut i = 1;
    while p.symlink_metadata().is_ok() {
        p = dir.join(format!("{stem}.{ver}.bak.{i}"));
        i += 1;
        if i > 100 {
            return None;
        }
    }
    Some(p)
}

#[cfg(unix)]
struct FileCleanupGuard {
    path: Option<PathBuf>,
}

#[cfg(unix)]
impl FileCleanupGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

#[cfg(unix)]
impl Drop for FileCleanupGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::registry::testkit;
    use serde_json::json;
    use std::collections::HashMap;

    #[cfg(windows)]
    #[tokio::test]
    async fn unsigned_windows_apply_is_blocked_before_download() {
        let error = DirectUpdater::new().apply(None).await.unwrap_err();
        assert!(error.to_string().contains("automatic update"));
    }

    #[test]
    fn validate_apply_candidate_rejects_downgrade_and_stale_registry() {
        assert!(validate_apply_candidate("0.21.2", "0.21.1", "0.21.2").is_ok());
        assert!(validate_apply_candidate("0.21.2", "0.21.2-rc.1", "").is_ok());
        assert!(validate_apply_candidate("0.21.1", "0.21.1", "0.21.1").is_err());
        assert!(validate_apply_candidate("0.21.0", "0.21.1", "").is_err());
        // Registry rolled back below persisted monotonic latest_version.
        assert!(validate_apply_candidate("0.21.2", "0.21.1", "0.21.3").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn backup_path_skips_dangling_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("AskHuman");
        std::fs::write(&exe, b"bin").unwrap();
        let ver = super::super::current_version();
        let first = dir.path().join(format!("AskHuman.{ver}.bak"));
        std::os::unix::fs::symlink(dir.path().join("nonexistent"), &first).unwrap();

        let allocated = backup_path(&exe).unwrap();
        assert_eq!(allocated, dir.path().join(format!("AskHuman.{ver}.bak.1")));
    }

    #[tokio::test]
    async fn download_and_extract_platform_binary_succeeds_and_rejects_empty_or_missing() {
        let main_tgz = testkit::build_tgz(&[("package/package.json", b"{}")]);
        let main_sri = testkit::sha512_sri(&main_tgz);
        let plat_tgz = testkit::build_tgz(&[
            ("package/package.json", b"{}"),
            ("package/bin/AskHuman", b"#!/bin/sh\necho ok\n"),
        ]);
        let plat_sri = testkit::sha512_sri(&plat_tgz);
        let empty_tgz = testkit::build_tgz(&[("package/bin/AskHuman", b"")]);
        let empty_sri = testkit::sha512_sri(&empty_tgz);
        let missing_tgz = testkit::build_tgz(&[("package/package.json", b"{}")]);
        let missing_sri = testkit::sha512_sri(&missing_tgz);

        let (origin, server) = testkit::spawn_mock_http(move |origin| {
            let mut r = HashMap::new();
            r.insert(
                "/askhuman/latest".to_string(),
                (
                    200,
                    "application/json".to_string(),
                    serde_json::to_vec(&json!({
                        "name": "askhuman",
                        "version": "0.99.0",
                        "dist": {
                            "tarball": format!("{origin}/askhuman/-/askhuman-0.99.0.tgz"),
                            "integrity": main_sri,
                        }
                    }))
                    .unwrap(),
                ),
            );
            r.insert(
                "/@humaninloop/darwin-arm64/0.99.0".to_string(),
                (
                    200,
                    "application/json".to_string(),
                    serde_json::to_vec(&json!({
                        "name": "@humaninloop/darwin-arm64",
                        "version": "0.99.0",
                        "dist": {
                            "tarball": format!("{origin}/@humaninloop/darwin-arm64/-/darwin-arm64-0.99.0.tgz"),
                            "integrity": plat_sri,
                        }
                    }))
                    .unwrap(),
                ),
            );
            r.insert(
                "/@humaninloop/darwin-arm64/-/darwin-arm64-0.99.0.tgz".to_string(),
                (200, "application/octet-stream".to_string(), plat_tgz),
            );
            r.insert(
                "/@humaninloop/empty-pkg/0.99.0".to_string(),
                (
                    200,
                    "application/json".to_string(),
                    serde_json::to_vec(&json!({
                        "name": "@humaninloop/empty-pkg",
                        "version": "0.99.0",
                        "dist": {
                            "tarball": format!("{origin}/@humaninloop/empty-pkg/-/empty-pkg-0.99.0.tgz"),
                            "integrity": empty_sri,
                        }
                    }))
                    .unwrap(),
                ),
            );
            r.insert(
                "/@humaninloop/empty-pkg/-/empty-pkg-0.99.0.tgz".to_string(),
                (200, "application/octet-stream".to_string(), empty_tgz),
            );
            r.insert(
                "/@humaninloop/missing-pkg/0.99.0".to_string(),
                (
                    200,
                    "application/json".to_string(),
                    serde_json::to_vec(&json!({
                        "name": "@humaninloop/missing-pkg",
                        "version": "0.99.0",
                        "dist": {
                            "tarball": format!("{origin}/@humaninloop/missing-pkg/-/missing-pkg-0.99.0.tgz"),
                            "integrity": missing_sri,
                        }
                    }))
                    .unwrap(),
                ),
            );
            r.insert(
                "/@humaninloop/missing-pkg/-/missing-pkg-0.99.0.tgz".to_string(),
                (200, "application/octet-stream".to_string(), missing_tgz),
            );
            r
        })
        .await;

        let dir = tempfile::tempdir().unwrap();
        let staged_path = dir.path().join("staged");
        let mut staged = std::fs::File::create(&staged_path).unwrap();
        let ver = download_and_extract_platform_binary_from(
            &origin,
            false,
            "@humaninloop/darwin-arm64",
            "package/bin/AskHuman",
            "0.21.1",
            "0.99.0",
            &mut staged,
            None,
        )
        .await
        .unwrap();
        assert_eq!(ver, "0.99.0");
        drop(staged);
        assert_eq!(
            std::fs::read(&staged_path).unwrap(),
            b"#!/bin/sh\necho ok\n"
        );

        // Empty executable is rejected.
        let mut staged_empty = std::fs::File::create(dir.path().join("empty")).unwrap();
        assert!(download_and_extract_platform_binary_from(
            &origin,
            false,
            "@humaninloop/empty-pkg",
            "package/bin/AskHuman",
            "0.21.1",
            "",
            &mut staged_empty,
            None,
        )
        .await
        .is_err());

        // Missing executable entry is rejected.
        let mut staged_missing = std::fs::File::create(dir.path().join("missing")).unwrap();
        assert!(download_and_extract_platform_binary_from(
            &origin,
            false,
            "@humaninloop/missing-pkg",
            "package/bin/AskHuman",
            "0.21.1",
            "",
            &mut staged_missing,
            None,
        )
        .await
        .is_err());

        server.abort();
    }
}
