//! Self-update: checks the npm registry for the latest stable version, selects the install-mode
//! updater, and applies the update on disk without restarting (daemon graceful-drain switches
//! over after active requests finish).
//!
//! Two apply implementations selected from the canonicalized executable path:
//! - [`direct::DirectUpdater`]: downloads the platform npm tarball (`@humaninloop/*`), verifies
//!   SHA-512 SRI and code signature, and atomically replaces the installed executable;
//! - [`npm::NpmUpdater`]: runs `npm i -g askhuman@latest`.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub mod direct;
pub mod notes;
pub mod npm;
pub mod registry;
pub mod state;

#[cfg(windows)]
pub(crate) fn cleanup_stale_windows_workdirs() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    let cutoff = std::time::SystemTime::now()
        .checked_sub(std::time::Duration::from_secs(24 * 60 * 60))
        .unwrap_or(std::time::UNIX_EPOCH);
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("askhuman_update_") && !name.starts_with("askhuman_npm_update_") {
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|modified| modified < cutoff);
        if stale {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(windows)]
pub(crate) fn windows_worker_log_files(
    kind: &str,
) -> std::io::Result<(std::fs::File, std::fs::File)> {
    use std::io::Write;

    let directory = crate::paths::config_dir();
    std::fs::create_dir_all(&directory)?;
    let path = directory.join(format!("{kind}-update-worker.log"));
    if path
        .metadata()
        .is_ok_and(|metadata| metadata.len() > 1024 * 1024)
    {
        let _ = std::fs::remove_file(&path);
    }
    let mut stdout = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    writeln!(
        stdout,
        "\n--- worker started at {:?} ---",
        std::time::SystemTime::now()
    )?;
    let stderr = stdout.try_clone()?;
    Ok((stdout, stderr))
}

/// GitHub 仓库（更新检查 / 资产下载 / release notes 的来源）。
pub const GITHUB_OWNER: &str = "Naituw";
pub const GITHUB_REPO: &str = "AskHuman";
/// npm 主包名（npm 安装方式的版本检查与更新目标）。
pub const NPM_PACKAGE: &str = "askhuman";
/// 期望的 macOS 签名团队标识（替换前校验，保证完整性与钥匙串信任连续）。
pub const EXPECTED_TEAM_ID: &str = "DMJXDB9H6Q";
/// 期望的 macOS 签名代码标识符（与 `tauri.conf.json` / `scripts/install.sh` 一致）。
pub const EXPECTED_MACOS_IDENTIFIER: &str = "com.naituw.humaninloop";
/// Windows release artifacts are currently unsigned. Keep automatic apply disabled until a
/// separate signing project defines and verifies the complete publisher trust chain.
pub const WINDOWS_AUTOMATIC_APPLY_ENABLED: bool = false;

/// 安装方式（决定用哪套更新器）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    /// npm 全局安装：`current_exe` 在 `node_modules/@humaninloop|askhuman` 之下。
    Npm,
    /// 直装二进制：`install.sh` / 手动下载（如 `~/.local/bin`）。
    Direct,
}

/// How the current binary may apply an available update.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateApplyMode {
    Automatic,
    #[default]
    ManualDirect,
    ManualNpm,
    ExternallyManaged,
}

/// 一次检查的对外结果（供 daemon 落盘、前端展示）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    /// 远端正式版是否高于本地。
    pub available: bool,
    pub current_version: String,
    pub latest_version: String,
    /// 最新版更新日志（markdown），可空。
    pub release_notes: String,
    /// Platform asset or release page URL. This is always a URL, never a shell command.
    pub source_url: String,
    /// 安装方式是否为 npm（前端据此决定按钮文案 / 更新行为）。
    pub is_npm: bool,
    /// Automatic apply on macOS/Linux; manual Direct/npm paths on unsigned Windows.
    #[serde(default)]
    pub apply_mode: UpdateApplyMode,
    /// Fixed manual npm command. Empty for Direct installations.
    #[serde(default)]
    pub manual_command: String,
}

/// Download progress reported during `apply` for frontend progress indicators.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub downloaded: u64,
    pub total: Option<u64>,
    pub percentage: f64,
}

/// Callback invoked with download progress updates during `apply`.
pub type ProgressCb = Box<dyn Fn(DownloadProgress) + Send + Sync>;

/// Unified updater apply interface (writes the new binary to disk without restarting).
// async_trait adds a redundant must_use attribute to each boxed Future it generates.
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub trait Updater: Send + Sync {
    /// Applies the latest update to disk without restarting the daemon.
    async fn apply(&self, progress: Option<ProgressCb>) -> Result<()>;
}

/// Local version embedded at compile time.
pub fn current_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// Shared npm platform package directory key (`darwin-arm64`, `darwin-x64`, `linux-x64`,
/// `win32-x64`). Also reused by `cli::install_check`.
pub fn platform_key() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("darwin-arm64"),
        ("macos", "x86_64") => Some("darwin-x64"),
        ("linux", "x86_64") => Some("linux-x64"),
        ("windows", "x86_64") => Some("win32-x64"),
        _ => None,
    }
}

/// Resolves the canonical installation binary path once for install-kind classification and
/// Direct replacement (follows symlinks and honors Linux `launch_path()`).
pub fn resolve_install_target() -> Result<PathBuf> {
    let launch = crate::executable::launch_path()?;
    Ok(std::fs::canonicalize(&launch).unwrap_or(launch))
}

/// Detects the current installation mode from the canonicalized executable path.
pub fn detect_install_kind() -> InstallKind {
    match resolve_install_target() {
        Ok(p) => install_kind_from_path(&p.to_string_lossy()),
        Err(_) => InstallKind::Direct,
    }
}

const NIX_BASE32_ALPHABET: &[u8] = b"0123456789abcdfghijklmnpqrsvwxyz";

/// Returns whether `path` points inside `<store_dir>/<32-char-nix-base32>-<name>`.
pub fn is_nix_store_path(path: &str, store_dir: &str) -> bool {
    let normalized_store = store_dir.replace('\\', "/");
    let store_prefix = normalized_store.trim_end_matches('/');
    if store_prefix.is_empty() {
        return false;
    }
    let normalized_path = path.replace('\\', "/");
    let Some(rest) = normalized_path
        .strip_prefix(store_prefix)
        .and_then(|s| s.strip_prefix('/'))
    else {
        return false;
    };
    let component = rest.split('/').next().unwrap_or("");
    let Some((hash, name)) = component.split_once('-') else {
        return false;
    };
    !name.is_empty() && hash.len() == 32 && hash.bytes().all(|b| NIX_BASE32_ALPHABET.contains(&b))
}

fn is_nix_managed_path(path: &str) -> bool {
    let store_dir = option_env!("ASKHUMAN_NIX_STORE_DIR").unwrap_or("/nix/store");
    is_nix_store_path(path, store_dir)
}

/// Returns whether the running installation is managed by Nix.
pub fn is_nix_managed_install() -> bool {
    option_env!("ASKHUMAN_NIX_STORE_DIR").is_some()
        || resolve_install_target().is_ok_and(|p| is_nix_managed_path(&p.to_string_lossy()))
}

pub fn apply_mode_for(platform: &str, kind: InstallKind) -> UpdateApplyMode {
    if platform != "windows" || WINDOWS_AUTOMATIC_APPLY_ENABLED {
        return UpdateApplyMode::Automatic;
    }
    match kind {
        InstallKind::Direct => UpdateApplyMode::ManualDirect,
        InstallKind::Npm => UpdateApplyMode::ManualNpm,
    }
}

fn apply_mode_for_install(platform: &str, kind: InstallKind, nix_managed: bool) -> UpdateApplyMode {
    if nix_managed {
        UpdateApplyMode::ExternallyManaged
    } else {
        apply_mode_for(platform, kind)
    }
}

pub fn apply_mode() -> UpdateApplyMode {
    apply_mode_for_install(
        std::env::consts::OS,
        detect_install_kind(),
        is_nix_managed_install(),
    )
}

fn ensure_apply_allowed_for(mode: UpdateApplyMode, nix_managed: bool) -> Result<()> {
    if nix_managed {
        anyhow::bail!(
            "This installation is managed by Nix; update AskHuman through your flake or Nix profile instead of in-place self-update."
        );
    }
    match mode {
        UpdateApplyMode::Automatic => Ok(()),
        UpdateApplyMode::ExternallyManaged => anyhow::bail!(
            "This installation is managed by an external package manager; update AskHuman through your package manager instead of in-place self-update."
        ),
        UpdateApplyMode::ManualDirect | UpdateApplyMode::ManualNpm => anyhow::bail!(
            "Windows automatic update is currently unavailable; prepare and install the update manually"
        ),
    }
}

pub fn ensure_automatic_apply_allowed() -> Result<()> {
    ensure_apply_allowed_for(apply_mode(), is_nix_managed_install())
}

pub fn release_url(version: &str) -> String {
    format!("https://github.com/{GITHUB_OWNER}/{GITHUB_REPO}/releases/tag/v{version}")
}

#[cfg(windows)]
pub fn spawn_manual_prepare() -> Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};

    if matches!(
        apply_mode(),
        UpdateApplyMode::Automatic | UpdateApplyMode::ExternallyManaged
    ) {
        anyhow::bail!("manual update preparation is unavailable for this build");
    }
    let executable = std::env::current_exe()?;
    let (stdout, stderr) = windows_worker_log_files("manual-update-prepare")?;
    Command::new(executable)
        .args(["update", "prepare"])
        .creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .spawn()?;
    Ok(())
}

#[cfg(not(windows))]
pub fn spawn_manual_prepare() -> Result<()> {
    anyhow::bail!("manual update preparation is only available on Windows")
}

/// 纯函数：由路径字符串判定安装方式（便于单测）。
pub fn install_kind_from_path(path: &str) -> InstallKind {
    let s = path.replace('\\', "/");
    if s.contains("/node_modules/@humaninloop/") || s.contains("/node_modules/askhuman/") {
        InstallKind::Npm
    } else {
        InstallKind::Direct
    }
}

/// 按安装方式选择更新器。
pub fn select_updater() -> Box<dyn Updater> {
    match detect_install_kind() {
        InstallKind::Npm => Box::new(npm::NpmUpdater::new()),
        InstallKind::Direct => Box::new(direct::DirectUpdater::new()),
    }
}

/// 完整检查：查远端最新版 + 与本地比较，返回对外结果。
pub async fn check() -> Result<UpdateInfo> {
    check_with_freshness(false).await
}

/// Manual checks ask upstream caches to revalidate so a just-published release is not hidden by a
/// previously cached `/latest` response.
pub async fn check_fresh() -> Result<UpdateInfo> {
    check_with_freshness(true).await
}

async fn check_with_freshness(fresh: bool) -> Result<UpdateInfo> {
    let kind = detect_install_kind();
    let latest = registry::fetch_latest_main(fresh).await?;
    let current = current_version();
    let available = compare_versions(&latest.version, &current) > 0;
    let nix_managed = is_nix_managed_install();
    let apply_mode = apply_mode_for_install(std::env::consts::OS, kind, nix_managed);
    let is_npm = !nix_managed && matches!(kind, InstallKind::Npm);
    let source_url = release_url(&latest.version);
    Ok(UpdateInfo {
        available,
        current_version: current,
        latest_version: latest.version,
        // Release notes are loaded lazily by the UI from the npm notes index.
        release_notes: String::new(),
        source_url,
        is_npm,
        apply_mode,
        manual_command: is_npm
            .then(npm::NpmUpdater::manual_command)
            .unwrap_or_default(),
    })
}

/// Persist a successful check and reconcile it with the highest version observed by any process.
/// The returned value is what callers should display and broadcast.
pub fn persist_check_result(mut info: UpdateInfo, clear_dismissed: bool) -> UpdateInfo {
    let stored = state::record_check(&info.latest_version, &info.release_notes, clear_dismissed);
    if stored.latest_version != info.latest_version {
        info.latest_version = stored.latest_version;
        info.release_notes = stored.release_notes;
    }
    info.available = compare_versions(&info.latest_version, &info.current_version) > 0;
    if info.apply_mode != UpdateApplyMode::Automatic {
        info.source_url = release_url(&info.latest_version);
    }
    info
}

/// 规范化版本号：去前缀 `v`、丢弃预发布后缀、仅保留数字与点。
pub fn normalize_version(tag: &str) -> String {
    let core = tag.trim().trim_start_matches('v');
    // 丢弃 `-rc.1` 等预发布后缀（一期自更新只面向正式版）。
    let core = core.split('-').next().unwrap_or(core);
    core.chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect()
}

fn split_semver(raw: &str) -> (&str, Option<&str>) {
    let trimmed = raw.trim().trim_start_matches('v');
    let without_build = trimmed.split('+').next().unwrap_or(trimmed);
    match without_build.split_once('-') {
        Some((core, pre)) if !pre.is_empty() => (core, Some(pre)),
        Some((core, _)) => (core, None),
        None => (without_build, None),
    }
}

fn compare_prerelease(a: &str, b: &str) -> std::cmp::Ordering {
    let pa: Vec<&str> = a.split('.').collect();
    let pb: Vec<&str> = b.split('.').collect();
    for (x, y) in pa.iter().zip(pb.iter()) {
        let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(nx), Ok(ny)) => nx.cmp(&ny),
            (Ok(_), Err(_)) => std::cmp::Ordering::Less,
            (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
            (Err(_), Err(_)) => x.cmp(y),
        };
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    pa.len().cmp(&pb.len())
}

/// SemVer-aware comparison: returns 1 if `a > b`, -1 if `a < b`, 0 if equal.
/// Handles numeric core segments and `-prerelease` ordering (`0.21.1 < 0.21.2-rc.1 < 0.21.2`).
pub fn compare_versions(a: &str, b: &str) -> i32 {
    let (core_a, pre_a) = split_semver(a);
    let (core_b, pre_b) = split_semver(b);
    let pa: Vec<u64> = core_a.split('.').map(|s| s.parse().unwrap_or(0)).collect();
    let pb: Vec<u64> = core_b.split('.').map(|s| s.parse().unwrap_or(0)).collect();
    let n = pa.len().max(pb.len());
    for i in 0..n {
        let x = pa.get(i).copied().unwrap_or(0);
        let y = pb.get(i).copied().unwrap_or(0);
        if x > y {
            return 1;
        }
        if x < y {
            return -1;
        }
    }
    match (pre_a, pre_b) {
        (None, None) => 0,
        (None, Some(_)) => 1,
        (Some(_), None) => -1,
        (Some(xa), Some(xb)) => match compare_prerelease(xa, xb) {
            std::cmp::Ordering::Greater => 1,
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => 0,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_versions_basic() {
        assert_eq!(compare_versions("0.5.4", "0.5.3"), 1);
        assert_eq!(compare_versions("0.5.3", "0.5.3"), 0);
        assert_eq!(compare_versions("0.5.3", "0.5.4"), -1);
        assert_eq!(compare_versions("1.0.0", "0.9.9"), 1);
        // 段数不同：缺省段按 0。
        assert_eq!(compare_versions("0.5", "0.5.0"), 0);
        assert_eq!(compare_versions("0.5.1", "0.5"), 1);
        assert_eq!(compare_versions("0.6.0", "0.5.99"), 1);
    }

    #[test]
    fn normalize_version_strips_prefix_and_prerelease() {
        assert_eq!(normalize_version("v0.5.3"), "0.5.3");
        assert_eq!(normalize_version("0.5.3"), "0.5.3");
        assert_eq!(normalize_version("v0.6.0-rc.1"), "0.6.0");
        assert_eq!(normalize_version(" v1.2.3 "), "1.2.3");
    }

    #[test]
    fn install_kind_detects_npm_paths() {
        assert_eq!(
            install_kind_from_path(
                "/Users/x/.../node_modules/@humaninloop/darwin-arm64/bin/AskHuman"
            ),
            InstallKind::Npm
        );
        assert_eq!(
            install_kind_from_path("/usr/lib/node_modules/askhuman/bin/cli.js"),
            InstallKind::Npm
        );
        assert_eq!(
            install_kind_from_path("/Users/x/.local/bin/AskHuman"),
            InstallKind::Direct
        );
        // Windows 风格反斜杠路径也应识别。
        assert_eq!(
            install_kind_from_path(
                "C:\\Users\\x\\node_modules\\@humaninloop\\win32-x64\\bin\\AskHuman.exe"
            ),
            InstallKind::Npm
        );
    }

    #[test]
    fn unsigned_windows_uses_manual_apply_modes() {
        assert_eq!(
            apply_mode_for("windows", InstallKind::Direct),
            UpdateApplyMode::ManualDirect
        );
        assert_eq!(
            apply_mode_for("windows", InstallKind::Npm),
            UpdateApplyMode::ManualNpm
        );
    }

    #[cfg(windows)]
    #[test]
    fn unsigned_windows_rejects_automatic_apply() {
        assert!(ensure_automatic_apply_allowed().is_err());
    }

    #[test]
    fn unix_platforms_keep_automatic_apply() {
        for platform in ["macos", "linux"] {
            assert_eq!(
                apply_mode_for(platform, InstallKind::Direct),
                UpdateApplyMode::Automatic
            );
            assert_eq!(
                apply_mode_for(platform, InstallKind::Npm),
                UpdateApplyMode::Automatic
            );
        }
    }

    #[test]
    fn missing_apply_mode_deserializes_fail_closed() {
        let info: UpdateInfo = serde_json::from_value(serde_json::json!({
            "available": true,
            "currentVersion": "1.1.0",
            "latestVersion": "1.2.0",
            "releaseNotes": "",
            "sourceUrl": "https://example.invalid/release",
            "isNpm": false
        }))
        .unwrap();
        assert_eq!(info.apply_mode, UpdateApplyMode::ManualDirect);
        assert!(info.manual_command.is_empty());
    }

    #[test]
    fn compare_versions_handles_prereleases() {
        assert_eq!(compare_versions("0.21.1", "0.21.2-rc.1"), -1);
        assert_eq!(compare_versions("0.21.2-rc.1", "0.21.2"), -1);
        assert_eq!(compare_versions("0.21.2", "0.21.2-rc.1"), 1);
        assert_eq!(compare_versions("0.21.2-rc.1", "0.21.2-rc.2"), -1);
        assert_eq!(compare_versions("0.21.2-rc.2", "0.21.2-rc.10"), -1);
        assert_eq!(compare_versions("0.21.2-alpha.1", "0.21.2-beta.1"), -1);
        assert_eq!(compare_versions("v0.21.2-rc.1", "0.21.2-rc.1"), 0);
    }

    #[cfg(unix)]
    #[test]
    fn canonicalized_symlink_into_npm_is_classified_as_npm() {
        let dir = tempfile::tempdir().unwrap();
        let npm_bin = dir
            .path()
            .join("lib/node_modules/@humaninloop/darwin-arm64/bin/AskHuman");
        std::fs::create_dir_all(npm_bin.parent().unwrap()).unwrap();
        std::fs::write(&npm_bin, b"bin").unwrap();
        let link = dir.path().join("AskHuman");
        std::os::unix::fs::symlink(&npm_bin, &link).unwrap();

        let resolved = std::fs::canonicalize(&link).unwrap();
        assert_eq!(
            install_kind_from_path(&resolved.to_string_lossy()),
            InstallKind::Npm
        );
    }

    #[test]
    fn platform_key_present_on_supported_platforms() {
        let key = platform_key();
        if cfg!(any(
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "windows", target_arch = "x86_64"),
        )) {
            assert!(key.is_some());
        }
    }

    #[test]
    fn nix_store_path_detection() {
        let valid_hash = "0123456789abcdfghijklmnpqrsvwxyz";
        assert_eq!(valid_hash.len(), 32);

        // Valid Nix store paths (direct binary, wrapped binary, and store entry root).
        assert!(is_nix_store_path(
            &format!("/nix/store/{valid_hash}-askhuman/bin/AskHuman"),
            "/nix/store",
        ));
        assert!(is_nix_store_path(
            &format!("/nix/store/{valid_hash}-askhuman-0.21.1/bin/.AskHuman-wrapped"),
            "/nix/store",
        ));
        assert!(is_nix_store_path(
            &format!("/nix/store/{valid_hash}-askhuman"),
            "/nix/store",
        ));

        // Custom store_dir, trailing slash, and backslash normalization.
        assert!(is_nix_store_path(
            &format!("/custom/nix/store/{valid_hash}-askhuman/bin/AskHuman"),
            "/custom/nix/store",
        ));
        assert!(is_nix_store_path(
            &format!("/custom/nix/store/{valid_hash}-askhuman/bin/AskHuman"),
            "/custom/nix/store/",
        ));
        assert!(is_nix_store_path(
            &format!(r"\custom\nix\store\{valid_hash}-askhuman\bin\AskHuman"),
            r"\custom\nix\store\",
        ));
        assert!(!is_nix_store_path(
            &format!("/nix/store/{valid_hash}-askhuman/bin/AskHuman"),
            "/custom/nix/store",
        ));

        // Invalid hashes: wrong length and disallowed Nix base32 characters (e, o, t, u, uppercase).
        assert!(!is_nix_store_path(
            "/nix/store/0123456789abcdfghijklmnpqrsvwxy-askhuman/bin/AskHuman",
            "/nix/store",
        ));
        assert!(!is_nix_store_path(
            "/nix/store/0123456789abcdfghijklmnpqrsvwxyz0-askhuman/bin/AskHuman",
            "/nix/store",
        ));
        for bad_char in ['e', 'o', 't', 'u', 'A'] {
            let bad_hash = format!("{bad_char}123456789abcdfghijklmnpqrsvwxyz");
            assert!(
                !is_nix_store_path(
                    &format!("/nix/store/{bad_hash}-askhuman/bin/AskHuman"),
                    "/nix/store",
                ),
                "disallowed char {bad_char} should fail Nix base32 check"
            );
        }

        // Missing package name or separator.
        assert!(!is_nix_store_path(
            &format!("/nix/store/{valid_hash}-/bin/AskHuman"),
            "/nix/store",
        ));
        assert!(!is_nix_store_path(
            &format!("/nix/store/{valid_hash}/bin/AskHuman"),
            "/nix/store",
        ));

        // Non-store paths and prefix traps.
        assert!(!is_nix_store_path(
            "/home/user/.local/bin/AskHuman",
            "/nix/store"
        ));
        assert!(!is_nix_store_path(
            &format!("/nix/store-backup/{valid_hash}-askhuman/bin/AskHuman"),
            "/nix/store",
        ));
        assert!(!is_nix_store_path(
            &format!("/nix/store/nested/{valid_hash}-askhuman/bin/AskHuman"),
            "/nix/store",
        ));
        assert!(!is_nix_store_path(
            &format!("/nix/store//{valid_hash}-askhuman/bin/AskHuman"),
            "/nix/store",
        ));
        assert!(!is_nix_store_path(
            &format!("/{valid_hash}-askhuman/bin/AskHuman"),
            "",
        ));
        assert!(!is_nix_store_path(
            &format!("/{valid_hash}-askhuman/bin/AskHuman"),
            "/",
        ));
    }

    #[test]
    fn externally_managed_mode_serde_round_trip() {
        let json = serde_json::to_value(UpdateApplyMode::ExternallyManaged).unwrap();
        assert_eq!(json, "externallyManaged");
        let parsed: UpdateApplyMode = serde_json::from_value(json).unwrap();
        assert_eq!(parsed, UpdateApplyMode::ExternallyManaged);
    }

    #[test]
    fn nix_managed_install_uses_externally_managed_apply_mode() {
        for platform in ["linux", "macos"] {
            assert_eq!(
                apply_mode_for_install(platform, InstallKind::Direct, true),
                UpdateApplyMode::ExternallyManaged
            );
            assert_eq!(
                apply_mode_for_install(platform, InstallKind::Npm, true),
                UpdateApplyMode::ExternallyManaged
            );
            assert_eq!(
                apply_mode_for_install(platform, InstallKind::Direct, false),
                UpdateApplyMode::Automatic
            );
        }
        assert_eq!(
            apply_mode_for_install("windows", InstallKind::Npm, true),
            UpdateApplyMode::ExternallyManaged
        );
        assert_eq!(
            apply_mode_for_install("windows", InstallKind::Npm, false),
            UpdateApplyMode::ManualNpm
        );
    }

    #[test]
    fn nix_managed_install_rejects_in_place_apply() {
        let expected_err = "This installation is managed by Nix; update AskHuman through your flake or Nix profile instead of in-place self-update.";

        let err = ensure_apply_allowed_for(UpdateApplyMode::Automatic, true).unwrap_err();
        assert_eq!(err.to_string(), expected_err);

        let err_manual = ensure_apply_allowed_for(UpdateApplyMode::ManualDirect, true).unwrap_err();
        assert_eq!(err_manual.to_string(), expected_err);

        let err_external =
            ensure_apply_allowed_for(UpdateApplyMode::ExternallyManaged, true).unwrap_err();
        assert_eq!(err_external.to_string(), expected_err);

        let err_non_nix_external =
            ensure_apply_allowed_for(UpdateApplyMode::ExternallyManaged, false).unwrap_err();
        assert_eq!(
            err_non_nix_external.to_string(),
            "This installation is managed by an external package manager; update AskHuman through your package manager instead of in-place self-update."
        );

        assert!(ensure_apply_allowed_for(UpdateApplyMode::Automatic, false).is_ok());
        assert!(ensure_apply_allowed_for(UpdateApplyMode::ManualDirect, false).is_err());
    }
}
