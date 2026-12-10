//! Refuses to start the unit tests while the environment pins them to the real account.
//!
//! A launcher or shell can leave `ASKHUMAN_RESOLVED_TARGET_V1` in the environment (older
//! `AskHuman __bg` builds put it into every command they started). A System target that names the
//! real account pins `paths::integration_home()` and `paths::config_dir()` to it whatever `HOME`
//! and `ASKHUMAN_HOME` say, so a test that believes it works in a throwaway home reads, rewrites
//! and deletes inside the developer's real one. That once emptied a real home and overwrote
//! `~/.askhuman/config.json`. The check runs when the test binary starts, before any test can reach
//! a path, and covers the children a test starts from the same binary.

use super::routing::{self, TargetKind, TARGET_ENV};
use std::path::Path;

/// Set by a test that starts the test binary with a leaked target on purpose, to prove that the
/// children it starts in turn do not inherit one (`onboarding::testutil`).
pub const ALLOW_LEAKED_TARGET_ENV: &str = "ASKHUMAN_TEST_ALLOW_LEAKED_TARGET";

/// Whether the environment pins this process to the real account's AskHuman home: a System target
/// that is not a fixture and names the account this process runs as. A development target, a System
/// fixture, and a System target naming some other account (such as the temporary one a test builds
/// to simulate a leak) point at homes that are not the developer's.
fn pinned_to_the_real_account() -> bool {
    let Ok(Some(target)) = routing::inherited() else {
        return false;
    };
    if target.kind != TargetKind::System || target.fixture.is_some() {
        return false;
    }
    match (target.home.parent(), crate::paths::account::home()) {
        (Some(named), Ok(real)) => same_directory(named, &real),
        _ => false,
    }
}

/// Equal paths, or the same directory reached through links (`/var` against `/private/var`).
fn same_directory(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (a.canonicalize(), b.canonicalize()),
            (Ok(a), Ok(b)) if a == b
        )
}

/// Runs before `main` of the test binary.
#[ctor::ctor]
unsafe fn refuse_a_leaked_real_account_target() {
    if std::env::var_os(ALLOW_LEAKED_TARGET_ENV).is_some() || !pinned_to_the_real_account() {
        return;
    }
    eprintln!(
        "error: {TARGET_ENV} is set and names the real AskHuman account, so the unit tests would \
         read, rewrite and delete inside it instead of a throwaway home.\n\
         A launcher or shell leaked it (older `AskHuman __bg` builds put it into every command they \
         started). Run the tests without it:\n\
         \n    env -u {TARGET_ENV} cargo test ...\n"
    );
    std::process::exit(2);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::development::routing::{Fixture, Target};
    use std::path::Path;
    use std::process::Command;

    fn target(kind: TargetKind, home: &Path, fixture: Option<Fixture>) -> String {
        serde_json::to_string(&Target {
            version: if fixture.is_some() { 2 } else { 1 },
            kind,
            binary: home.join("AskHuman"),
            home: home.to_path_buf(),
            worktree: None,
            reason: "test".into(),
            no_keychain: fixture.is_some(),
            fixture,
        })
        .unwrap()
    }

    /// Starts this test binary just to list its tests: nothing runs, so nothing can be touched.
    fn start_listing(target: &str, allow: bool) -> std::process::Output {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.arg("--list").env(TARGET_ENV, target);
        if allow {
            command.env(ALLOW_LEAKED_TARGET_ENV, "1");
        }
        command.output().unwrap()
    }

    #[test]
    fn a_test_binary_started_with_a_leaked_real_account_target_refuses_to_run() {
        let account = crate::paths::account::home().unwrap();
        let leaked = target(TargetKind::System, &account.join(".askhuman"), None);

        let refused = start_listing(&leaked, false);
        assert_eq!(refused.status.code(), Some(2));
        let stderr = String::from_utf8_lossy(&refused.stderr);
        assert!(stderr.contains(&format!("env -u {TARGET_ENV}")), "{stderr}");
        assert!(refused.stdout.is_empty(), "no test may be listed or run");

        assert!(start_listing(&leaked, true).status.success());
    }

    #[test]
    fn a_target_that_is_not_the_real_account_does_not_stop_the_tests() {
        let root = tempfile::tempdir().unwrap();
        let dev = target(TargetKind::Dev, &root.path().join("dev-home"), None);
        assert!(start_listing(&dev, false).status.success());

        let other_account = target(TargetKind::System, &root.path().join(".askhuman"), None);
        assert!(start_listing(&other_account, false).status.success());

        let account_home = root.path().canonicalize().unwrap();
        std::fs::create_dir(account_home.join(".askhuman")).unwrap();
        let fixture = target(
            TargetKind::System,
            &account_home.join(".askhuman"),
            Some(Fixture {
                version: 2,
                account_home,
            }),
        );
        assert!(start_listing(&fixture, false).status.success());
    }
}
