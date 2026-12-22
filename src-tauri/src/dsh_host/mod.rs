//! DeepSeek Harness hosts: what the daemon can have one do, and how it reaches it
//! (docs/specs/deepseek-harness-integration.md §6.8).
//!
//! A host (`dsh web`, the Desktop App, `dsh headless`) is one process that owns many sessions, and
//! only code inside it can message, create or list them. AskHuman's plugin runs inside every host
//! and keeps a resident AskHuman child connected to the daemon (`bridge`); `link` has the frames on
//! that connection and the daemon's table of connected hosts.

mod bridge;
mod deliver;
mod launch;
mod link;
mod ops;
mod presence;
mod rename;
mod stage;

pub use bridge::main as bridge_main;
pub(crate) use deliver::{can_deliver, can_steer, deliver, steer, Delivery};
pub use launch::{launch_status, resolve_launch, Config, LaunchStatus};
pub use link::{
    shared as manager, CheckIn, Command, Down, LinkInfo, Manager, NewTask, Outbound, Refusal,
    RunError, SteerAgentSender, SteerFile, Up, COMMAND_TIMEOUT, LINK_VERSION,
};
#[cfg(test)]
pub use link::{Abilities, Outcome};
pub use ops::{
    catalog_blocking, catalog_blocking_timeout, create, create_on, execute, serve_here, Operation,
};
pub use presence::publish as publish_hosts;
pub use rename::{rename, Rename, RENAME_TIMEOUT};
pub use stage::{claim, stage, unstage, Staged, YOLO_PRESET};

/// A project directory that counts as absolute on the platform the tests run on: a command to
/// create a task is refused for a directory that is not absolute.
#[cfg(test)]
pub(crate) const TEST_PROJECT_DIR: &str = if cfg!(windows) {
    r"C:\work\project"
} else {
    "/work/project"
};

// MARK: - Whether the daemon accepts a host

/// Decides whether the daemon takes the host that just checked in: it must speak this version of
/// the link and run AskHuman's plugin as this machine has installed it. `Err` is what the bridge
/// is told.
pub fn admit(check_in: &CheckIn) -> Result<(), Refusal> {
    admit_when(
        crate::integrations::dsh_plugin::status().installed,
        check_in,
    )
}

fn admit_when(plugin_installed: bool, check_in: &CheckIn) -> Result<(), Refusal> {
    let refuse = |reason: &str, restart: bool| Refusal {
        reason: reason.to_string(),
        restart,
    };
    if !link::valid_id(&check_in.id) {
        return Err(refuse("This is not a DeepSeek Harness host id", false));
    }
    // An older bridge is told to exit: the plugin starts it again from the file on disk, which is
    // the build that is installed now.
    if check_in.link_version < LINK_VERSION {
        return Err(refuse(
            "This bridge is an older build than the daemon",
            true,
        ));
    }
    if check_in.link_version > LINK_VERSION {
        return Err(refuse(
            "This bridge is a newer build than the daemon",
            false,
        ));
    }
    if !plugin_installed {
        return Err(refuse(
            "The DeepSeek Harness integration is not turned on in AskHuman",
            false,
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_in(id: &str, link_version: u32) -> CheckIn {
        CheckIn {
            id: id.to_string(),
            link_version,
            version: "1.0.0".into(),
            pid: 7,
            bridge_pid: 8,
            profile: None,
            dsh_version: None,
            home: None,
            launch_id: None,
            abilities: Abilities::default(),
        }
    }

    #[test]
    fn a_host_of_this_link_version_with_the_integration_on_is_taken() {
        assert_eq!(
            admit_when(
                true,
                &check_in("0b7f2c1e-aaaa-4bbb-8ccc-ddddeeeeffff", LINK_VERSION)
            ),
            Ok(())
        );
    }

    #[test]
    fn what_is_not_a_host_id_is_refused_for_good() {
        for id in ["", "../x", "a b", &"x".repeat(65)] {
            match admit_when(true, &check_in(id, LINK_VERSION)) {
                Err(Refusal { restart, .. }) => assert!(!restart, "{id:?}"),
                other => panic!("{id:?}: {other:?}"),
            }
        }
    }

    #[test]
    fn an_older_bridge_is_told_to_restart_and_a_newer_one_to_wait() {
        match admit_when(true, &check_in("host-1", LINK_VERSION - 1)) {
            Err(Refusal { restart, .. }) => assert!(restart),
            other => panic!("{other:?}"),
        }
        match admit_when(true, &check_in("host-1", LINK_VERSION + 1)) {
            Err(Refusal { restart, .. }) => assert!(!restart),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_host_is_not_taken_while_the_integration_is_off() {
        match admit_when(false, &check_in("host-1", LINK_VERSION)) {
            Err(Refusal { restart, reason }) => {
                assert!(!restart);
                assert!(reason.contains("not turned on"), "{reason}");
            }
            other => panic!("{other:?}"),
        }
    }
}
