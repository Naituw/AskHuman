//! Test helpers that name a throwaway instance the way production does: one resolved target in
//! `routing::TARGET_ENV`. A test never points the code at a scratch directory through any other
//! channel, so the code under test has exactly one place to read its identity from.

use super::routing::{Target, TargetKind, TARGET_ENV};
use std::ffi::OsString;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

static PROCESS_ENV: Mutex<()> = Mutex::new(());

/// Serializes the tests that change the process-wide target. Hold it for as long as the pin or
/// unpin guard below lives.
pub fn process_env_lock() -> MutexGuard<'static, ()> {
    PROCESS_ENV
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

/// The target `--instance isolated --home <home>` resolves to, with the test binary as its program.
pub fn isolated_target(home: &Path) -> Target {
    Target {
        version: 1,
        kind: TargetKind::Isolated,
        binary: std::env::current_exe().expect("the test binary has a path"),
        home: home.to_path_buf(),
        worktree: None,
        reason: "unit test sandbox".into(),
        no_keychain: true,
        fixture: None,
    }
}

/// The value of `TARGET_ENV` for an isolated sandbox rooted at `home`.
pub fn isolated_target_json(home: &Path) -> String {
    serde_json::to_string(&isolated_target(home)).expect("a target serializes")
}

/// Puts `TARGET_ENV` back the way it was when dropped.
pub struct TargetGuard {
    previous: Option<OsString>,
}

impl TargetGuard {
    fn replace(value: Option<String>) -> Self {
        let previous = std::env::var_os(TARGET_ENV);
        match value {
            Some(value) => std::env::set_var(TARGET_ENV, value),
            None => std::env::remove_var(TARGET_ENV),
        }
        Self { previous }
    }
}

impl Drop for TargetGuard {
    fn drop(&mut self) {
        match self.previous.take() {
            Some(value) => std::env::set_var(TARGET_ENV, value),
            None => std::env::remove_var(TARGET_ENV),
        }
    }
}

/// Pins an isolated sandbox rooted at `home` for this process. Hold [`process_env_lock`] first.
pub fn pin_isolated_target(home: &Path) -> TargetGuard {
    TargetGuard::replace(Some(isolated_target_json(home)))
}

/// Leaves this process without a pinned target. Hold [`process_env_lock`] first.
pub fn unpin_target() -> TargetGuard {
    TargetGuard::replace(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_is_undone_when_its_guard_drops() {
        let _lock = process_env_lock();
        let before = std::env::var_os(TARGET_ENV);
        let home = tempfile::tempdir().unwrap();
        {
            let _pinned = pin_isolated_target(home.path());
            let target = super::super::routing::inherited().unwrap().unwrap();
            assert_eq!(target.kind, TargetKind::Isolated);
            assert_eq!(target.home, home.path());
        }
        assert_eq!(std::env::var_os(TARGET_ENV), before);
    }
}
