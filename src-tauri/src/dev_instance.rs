//! Dev Instance layout, legacy discovery, and command classification.
//!
//! When the process cwd sits under a worktree that has been `dev enable`d
//! (marker: `<root>/.askhuman-dev/enabled`), the CLI routes data and (when
//! present) re-execs into that tree's isolated binary with a pinned Dev target.
//! See `docs/specs/dev-instance-parallel.md`.

use std::path::{Path, PathBuf};

/// Marker file created by `dev enable` under the worktree root.
pub const ENABLED_MARKER: &str = "enabled";

/// Relative directory name under the worktree root.
pub const DEV_DIR: &str = ".askhuman-dev";

/// Whether this process runs in a Dev or isolated instance, that is, whether the resolved target
/// pinned for it (`routing::TARGET_ENV`) is anything but the System instance. The pinned target is
/// the only record of which instance a process belongs to.
pub fn is_dev_instance() -> bool {
    crate::development::routing::inherited()
        .ok()
        .flatten()
        .is_some_and(|target| target.kind != crate::development::routing::TargetKind::System)
}

/// Whether this process must leave **user-level global state** alone: the login items and the
/// Agent hook files (`~/.cursor/hooks.json`, `~/.codex/hooks.json`, `~/.claude/settings.json`, the
/// Pi extension).
///
/// An instance (a Dev Instance, or an isolated sandbox) shares those files with the production
/// install. Writing them from an instance hijacks production: the entries would point at the
/// instance binary and follow the instance's own, usually empty, preferences. This happened to the
/// login items (2026-07-25) and twice more in 2026-10, when an isolated QA daemon's startup
/// migration rewrote the user's Stop hooks and dropped `confirm`.
///
/// The pinned target alone is not enough: launchd can restart a daemon from a stale plist without
/// it, so the executable path (a `.askhuman-dev` segment) is checked as well.
///
/// This guards *automatic* writes. Explicit user actions (`AskHuman agents ...`, the settings
/// page) are not blocked.
pub fn is_dev_instance_context() -> bool {
    crate::development::routing::shared_writes_blocked()
        || is_dev_instance()
        || runs_from_dev_directory(std::env::current_exe().ok().as_deref())
}

fn runs_from_dev_directory(exe: Option<&Path>) -> bool {
    exe.is_some_and(|path| path.components().any(|part| part.as_os_str() == DEV_DIR))
}

/// Walk upward from `start` looking for `<ancestor>/.askhuman-dev/enabled`.
/// Returns the worktree root (`ancestor`) on the nearest hit.
pub fn find_dev_root(start: &Path) -> Option<PathBuf> {
    let mut cur = start.to_path_buf();
    if cur.is_file() {
        cur.pop();
    }
    loop {
        let marker = cur.join(DEV_DIR).join(ENABLED_MARKER);
        if marker.is_file() {
            return Some(cur);
        }
        if !cur.pop() {
            return None;
        }
    }
}

/// Instance home directory for a worktree root: `<root>/.askhuman-dev/home`.
pub fn instance_home(root: &Path) -> PathBuf {
    root.join(DEV_DIR).join("home")
}

/// Instance binary path for a worktree root.
pub fn instance_bin(root: &Path) -> PathBuf {
    let name = if cfg!(windows) {
        "AskHuman.exe"
    } else {
        "AskHuman"
    };
    root.join(DEV_DIR).join("bin").join(name)
}

/// Command class for dispatcher policy (spec D18 / plan §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandClass {
    /// Spawned child roles: never redirect by cwd.
    Skip,
    /// `dev` / help / version: may run without instance bin.
    Meta,
    /// Dev Instance management pins the target home but stays in the dispatcher binary. This lets
    /// Windows purge an instance without running from the executable being deleted.
    Dev,
    /// settings / history / config / channel: may run without instance bin (write instance home).
    Config,
    /// ask / daemon / mcp / …: require instance bin.
    Runtime,
}

/// Classify `argv` (full args including program name at `[0]`).
pub fn classify_command(argv: &[String]) -> CommandClass {
    let Some(first) = argv.get(1).map(|s| s.as_str()) else {
        // bare `AskHuman` with no args → treat as runtime-ish help path; no redirect needed
        // beyond env. Use Meta so missing bin does not hard-fail before help.
        return CommandClass::Meta;
    };
    match first {
        "--popup"
        | "--popup-host"
        | "--gui-host"
        | "__permission-diff-worker"
        | "__permission-shell-worker"
        | "__update-worker"
        | "__npm-update-worker" => CommandClass::Skip,
        "dev" => CommandClass::Dev,
        "--help" | "-h" | "--version" | "-v" | "--agent-help" | "--scripting-help" => {
            CommandClass::Meta
        }
        "--settings" | "--history" | "--todos" | "config" | "channel" | "setup" => {
            CommandClass::Config
        }
        _ => CommandClass::Runtime,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_process_belongs_to_a_dev_directory_by_its_executable_path() {
        let ordinary = Path::new("/usr/local/bin/AskHuman");
        let in_worktree = Path::new("/work/wt/.askhuman-dev/bin/AskHuman");

        // launchd can restart a daemon without its pinned target; its path still gives it away.
        assert!(runs_from_dev_directory(Some(in_worktree)));
        // The production install: an ordinary path.
        assert!(!runs_from_dev_directory(Some(ordinary)));
        // Nothing to go on: not treated as an instance.
        assert!(!runs_from_dev_directory(None));
        // Only a whole path segment counts, not a lookalike.
        for lookalike in [
            "/x/not.askhuman-dev/bin/AskHuman",
            "/x/.askhuman-dev-old/bin/AskHuman",
            "/x/askhuman-dev/bin/AskHuman",
        ] {
            assert!(!runs_from_dev_directory(Some(Path::new(lookalike))));
        }
    }

    #[test]
    fn the_pinned_target_decides_whether_a_process_is_an_instance() {
        use crate::development::testkit;
        let _guard = testkit::process_env_lock();
        let home = tempfile::tempdir().unwrap();

        let _unpinned = testkit::unpin_target();
        assert!(!is_dev_instance());

        let _pinned = testkit::pin_isolated_target(home.path());
        assert!(is_dev_instance());
        assert!(is_dev_instance_context());
    }

    #[test]
    fn find_dev_root_nearest_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("wt");
        let nested = root.join("src").join("deep");
        fs::create_dir_all(&nested).unwrap();
        fs::create_dir_all(root.join(DEV_DIR)).unwrap();
        fs::write(root.join(DEV_DIR).join(ENABLED_MARKER), b"").unwrap();

        assert_eq!(find_dev_root(&nested).as_deref(), Some(root.as_path()));
        assert_eq!(find_dev_root(&root).as_deref(), Some(root.as_path()));
        assert!(find_dev_root(tmp.path()).is_none());
    }

    #[test]
    fn classify_command_matrix() {
        let prog = |rest: &[&str]| {
            let mut v = vec!["AskHuman".into()];
            v.extend(rest.iter().map(|s| (*s).to_string()));
            v
        };
        assert_eq!(classify_command(&prog(&["--popup"])), CommandClass::Skip);
        assert_eq!(classify_command(&prog(&["--gui-host"])), CommandClass::Skip);
        assert_eq!(
            classify_command(&prog(&["__update-worker"])),
            CommandClass::Skip
        );
        assert_eq!(
            classify_command(&prog(&["__npm-update-worker"])),
            CommandClass::Skip
        );
        assert_eq!(
            classify_command(&prog(&["__permission-diff-worker"])),
            CommandClass::Skip
        );
        assert_eq!(
            classify_command(&prog(&["dev", "enable"])),
            CommandClass::Dev
        );
        assert_eq!(classify_command(&prog(&["--version"])), CommandClass::Meta);
        assert_eq!(
            classify_command(&prog(&["--settings"])),
            CommandClass::Config
        );
        assert_eq!(classify_command(&prog(&["--todos"])), CommandClass::Config);
        assert_eq!(
            classify_command(&prog(&["channel", "list"])),
            CommandClass::Config
        );
        assert_eq!(
            classify_command(&prog(&["setup", "--text"])),
            CommandClass::Config
        );
        assert_eq!(
            classify_command(&prog(&["daemon", "status"])),
            CommandClass::Runtime
        );
        assert_eq!(classify_command(&prog(&["hello?"])), CommandClass::Runtime);
    }
}
