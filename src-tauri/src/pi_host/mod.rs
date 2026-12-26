//! Push-based control link between the daemon and live Pi extensions (`AskHuman __pi-host`).

mod bridge;
mod deliver;
mod link;

pub use bridge::bridge_main;
pub(crate) use deliver::{can_deliver, deliver, rename, Delivery, RenameOutcome};
pub use link::{
    shared as manager, CheckIn, Command, Down, Manager, PiAgentSender, PiFile, PiSendMode, Refusal,
    Up, COMMAND_TIMEOUT, LINK_VERSION,
};

pub(crate) use link::Outcome;
use link::RunError;

/// Pi can be installed in a separate profile. A Dev session must use its own extension.
pub(crate) fn enabled(session_id: &str) -> bool {
    use crate::{agents::AgentKind::Pi, development::session, integrations::pi_extension, paths};
    let active = || {
        let extension = pi_extension::status();
        extension.lifecycle || extension.stop
    };
    if session::requires_test_profile() {
        return session::for_native(Pi, session_id).is_some_and(|profile| {
            profile.prepared && paths::with_agent_root(Pi, &profile.directory, active)
        });
    }
    active()
        || crate::integrations::agent_profiles::enabled_roots(Pi)
            .iter()
            .any(|root| paths::with_agent_root(Pi, root, active))
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;

    pub fn check_in(id: &str) -> CheckIn {
        CheckIn {
            id: id.into(),
            link_version: LINK_VERSION,
            version: "1.0.0".into(),
            pid: 42,
            bridge_pid: 43,
            session_id: "session-1".into(),
            generation: "lease-1".into(),
            idle: true,
            strict_steer: true,
        }
    }

    pub fn send(text: &str) -> Command {
        Command::Send {
            session_id: "session-1".into(),
            operation_id: "op-1".into(),
            text: text.into(),
            files: vec![],
            mode: PiSendMode::Steer,
            no_wake: false,
            sender_agent: None,
        }
    }
}
