//! Test helper: run one test body in a child process that has a throwaway `HOME` and a pinned
//! isolated target (`development::testkit`), so tests of the wizard's machine-reading code never
//! touch the real home, Agent configuration, login items or keychain. Same pattern as the
//! Antigravity tests in `commands.rs`: the parent test re-executes the test binary for exactly
//! itself.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const CHILD_ENV: &str = "ASKHUMAN_TEST_ONBOARDING_CHILD";

/// True inside the re-executed child.
pub fn in_child() -> bool {
    std::env::var_os(CHILD_ENV).is_some()
}

/// Re-run `module_path::name` in a child process with an isolated profile and assert it passes.
/// `module_path` is the caller's `module_path!()`; its leading crate segment is stripped because
/// the test harness addresses tests relative to the crate root.
pub fn run_in_child(module_path: &str, name: &str) {
    run_in_child_with(module_path, name, |_| {});
}

/// Like [`run_in_child`], with a chance to prepare the child's `HOME` first.
pub fn run_in_child_with(module_path: &str, name: &str, prepare: impl FnOnce(&std::path::Path)) {
    let root = tempfile::tempdir().unwrap();
    // Keep the child HOME free of temporary-root aliases such as macOS /var.
    let home = root.path().canonicalize().unwrap();
    let state = home.join("state");
    std::fs::create_dir(&state).unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    prepare(&home);
    let relative = module_path
        .split_once("::")
        .map_or(module_path, |(_, rest)| rest);
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("{relative}::{name}"), "--nocapture"])
        .env(CHILD_ENV, "1")
        .env("HOME", &home)
        // Never let a developer's own overrides leak into the child.
        .env_remove("CODEX_HOME")
        .env_remove(crate::development::session::PROFILE_ENV)
        .env_remove(crate::development::workbench::WINDOW_ENV)
        // The child's identity is the throwaway sandbox, set here and nowhere else. A resolved
        // target leaked from an older launcher or inherited shell would pin
        // `paths::integration_home()` and `paths::config_dir()` to the real account whatever
        // `HOME` says; this one replaces it, so a test that resets "the home" resets the sandbox.
        .env(
            crate::development::routing::TARGET_ENV,
            crate::development::testkit::isolated_target_json(&state),
        )
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "child `{relative}::{name}` failed\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    // The harness prints "running 0 tests" when the name filter matched nothing.
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(
        stdout.contains("running 1 test"),
        "child did not run exactly the requested test `{relative}::{name}`: {stdout}"
    );
}

/// The integration home of the re-executed child, once it is proven to be the throwaway `HOME`.
/// A test body that empties or rewrites "the home" must call this first: it panics before
/// anything is touched when the home is anything but a directory inside the temporary root, in
/// particular when it is the real account home.
pub fn throwaway_home() -> PathBuf {
    assert!(
        in_child(),
        "throwaway_home() is only meaningful inside the re-executed child"
    );
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let home = canonical(&crate::paths::integration_home());
    let env_home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .expect("the child has a HOME");
    assert_eq!(
        home,
        canonical(&env_home),
        "paths::integration_home() does not follow the child's HOME; refusing to touch it"
    );
    let temporary = canonical(&std::env::temp_dir());
    assert!(
        home.starts_with(&temporary) && home != temporary,
        "{} is not a directory inside the temporary root {}; refusing to touch it",
        home.display(),
        temporary.display()
    );
    if let Ok(account) = crate::paths::account::home() {
        assert_ne!(
            home,
            canonical(&account),
            "the integration home is the real account home; refusing to touch it"
        );
    }
    home
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::development::routing::{Target, TargetKind, TARGET_ENV};

    const LEAK_PARENT: &str = "ASKHUMAN_TEST_TARGET_LEAK_PARENT";

    /// What an uncleaned launcher environment carries: a System target naming the account.
    fn leaked_system_target(account: &Path) -> String {
        serde_json::to_string(&Target {
            version: 1,
            kind: TargetKind::System,
            binary: account.join(".local/bin/AskHuman"),
            home: account.join(".askhuman"),
            worktree: None,
            reason: "leaked from the caller".into(),
            no_keychain: false,
            fixture: None,
        })
        .unwrap()
    }

    /// The throwaway child must be isolated even when its parent carries a resolved target.
    #[test]
    fn a_resolved_target_never_reaches_the_throwaway_child() {
        if std::env::var_os(LEAK_PARENT).is_none() {
            // Re-run this test in a child whose environment carries the target: the first level
            // plays the developer's shell, the second level is what `run_in_child` starts.
            let account = crate::paths::account::home().unwrap();
            let relative = module_path!()
                .split_once("::")
                .map_or(module_path!(), |(_, rest)| rest);
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    &format!("{relative}::a_resolved_target_never_reaches_the_throwaway_child"),
                    "--nocapture",
                ])
                .env(LEAK_PARENT, "1")
                .env(TARGET_ENV, leaked_system_target(&account))
                // The test binary refuses to start under such a target unless told it is on purpose.
                .env(crate::development::test_gate::ALLOW_LEAKED_TARGET_ENV, "1")
                .output()
                .unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("running 1 test"),
                "stdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        run_in_child(module_path!(), "the_child_has_a_throwaway_home");
    }

    /// Runs inside the second-level child of the test above; passes trivially anywhere else.
    #[test]
    fn the_child_has_a_throwaway_home() {
        if !in_child() {
            return;
        }
        let pinned = crate::development::routing::inherited()
            .unwrap()
            .expect("the throwaway child is pinned to its sandbox");
        assert_eq!(
            pinned.kind,
            TargetKind::Isolated,
            "the resolved target leaked into the throwaway child"
        );
        let home = throwaway_home();
        assert_eq!(pinned.home, home.join("state"));
        assert_eq!(crate::paths::config_dir(), home.join("state"));
    }

    #[test]
    fn throwaway_home_refuses_a_process_that_is_not_the_child() {
        if in_child() {
            return;
        }
        let refused = std::panic::catch_unwind(throwaway_home);
        assert!(refused.is_err());
    }
}
