//! Whether a task can be started on an Agent right now: the one rule behind the phone's "New task"
//! page, IM `/new`, the Settings readiness matrix and `AskHuman doctor`, so that no surface can
//! call an Agent unstartable while another one starts it.
//!
//! An Agent is judged by the way it would be started. Codex, Cursor, Antigravity and DeepSeek
//! Harness have two routes (their desktop app or a running host, and the CLI in a terminal) and
//! whichever their launch status resolves to counts: a Mac that has only the Codex Desktop App,
//! only Cursor's Agents window, only the Antigravity App with its sidecar allowed, or only a
//! DeepSeek Harness that is already running, starts tasks all the same. Every other family has the
//! CLI route alone and needs both a ready CLI and an available terminal.

use serde::Serialize;

use super::agent_launch::{self, AgentReadiness};
use crate::agents::AgentKind;
use crate::antigravity_desktop;
use crate::codex_desktop::{self, LaunchTarget};
use crate::cursor_desktop;
use crate::dsh_host;

/// The launch statuses of the families that have a route besides the CLI. A caller that judges
/// several Agents reads them once and passes them along.
pub struct LaunchStatuses {
    pub terminal: bool,
    pub codex: codex_desktop::LaunchStatus,
    pub cursor: cursor_desktop::LaunchStatus,
    pub antigravity: antigravity_desktop::LaunchStatus,
    pub dsh: dsh_host::LaunchStatus,
}

impl LaunchStatuses {
    /// Reads all four from this machine (cached probes, no process is started for the App
    /// routes, no host is contacted).
    pub fn read() -> Self {
        Self {
            terminal: agent_launch::terminal_available(),
            codex: codex_desktop::launch_status(false),
            cursor: cursor_desktop::launch_status(false),
            antigravity: antigravity_desktop::launch_status(false),
            dsh: dsh_host::launch_status(false),
        }
    }
}

/// A connected host or native app can accept tasks without a terminal. Avoid probing
/// unrelated CLIs when the first available launcher already answers the question.
pub fn has_launcher(terminal: crate::config::AgentTaskTerminal) -> bool {
    agent_launch::terminal_available_for(terminal)
        || dsh_host::launch_status(false).desktop_available
        || codex_desktop::launch_status(false).desktop_available
        || cursor_desktop::launch_status(false).desktop_available
        || antigravity_desktop::launch_status(false).desktop_available
}

/// The route a task on `item` would run on, or `None` when none can be started now.
pub fn route(item: &AgentReadiness, statuses: &LaunchStatuses) -> Option<LaunchTarget> {
    if !item.launch_supported {
        return None;
    }
    match item.kind {
        AgentKind::Codex => statuses.codex.target,
        AgentKind::Cursor => statuses.cursor.target,
        AgentKind::Antigravity => statuses.antigravity.target,
        AgentKind::Dsh => statuses.dsh.target,
        _ => (item.ready && statuses.terminal).then_some(LaunchTarget::Terminal),
    }
}

/// Whether a task can be started on `item` right now.
pub fn startable(item: &AgentReadiness, statuses: &LaunchStatuses) -> bool {
    route(item, statuses).is_some()
}

/// Read just the selected Agent's route, refreshing the probe on submission.
pub fn route_now(item: &AgentReadiness, force: bool) -> Option<LaunchTarget> {
    if !item.launch_supported {
        return None;
    }
    match item.kind {
        AgentKind::Codex => codex_desktop::launch_status(force).target,
        AgentKind::Cursor => cursor_desktop::launch_status(force).target,
        AgentKind::Antigravity => antigravity_desktop::launch_status(force).target,
        AgentKind::Dsh => dsh_host::launch_status(force).target,
        _ => (item.ready && agent_launch::terminal_available()).then_some(LaunchTarget::Terminal),
    }
}

/// One Agent's readiness together with the verdict, as Settings and `doctor` read it. The
/// readiness fields stay where they were; the rest is added beside them.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentStart {
    #[serde(flatten)]
    pub readiness: AgentReadiness,
    /// Whether a task can be started on this Agent now (see [`route`]).
    pub startable: bool,
    /// Where it would run; `None` when it cannot start.
    pub start_route: Option<LaunchTarget>,
    /// Codex, Cursor, Antigravity and DeepSeek Harness: the launch status behind the verdict (both
    /// routes and why each is unavailable), in the shape of `codex_launch_status` /
    /// `cursor_launch_status` / `antigravity_launch_status` / `dsh_launch_status`.
    pub launch: Option<serde_json::Value>,
}

/// Judges `items`. A launch status is read only when its Agent is among them, and from the probe
/// cache the items were just read from, so no login shell is started a second time.
pub fn judge(items: Vec<AgentReadiness>) -> Vec<AgentStart> {
    let terminal = agent_launch::terminal_available();
    let has = |kind: AgentKind| items.iter().any(|item| item.kind == kind);
    let codex = has(AgentKind::Codex).then(|| codex_desktop::launch_status(false));
    let cursor = has(AgentKind::Cursor).then(|| cursor_desktop::launch_status(false));
    let antigravity =
        has(AgentKind::Antigravity).then(|| antigravity_desktop::launch_status(false));
    let dsh = has(AgentKind::Dsh).then(|| dsh_host::launch_status(false));
    items
        .into_iter()
        .map(|item| {
            let (start_route, launch) = match item.kind {
                _ if !item.launch_supported => (None, None),
                AgentKind::Codex => match &codex {
                    Some(status) => (status.target, serde_json::to_value(status).ok()),
                    None => (None, None),
                },
                AgentKind::Cursor => match &cursor {
                    Some(status) => (status.target, serde_json::to_value(status).ok()),
                    None => (None, None),
                },
                AgentKind::Antigravity => match &antigravity {
                    Some(status) => (status.target, serde_json::to_value(status).ok()),
                    None => (None, None),
                },
                AgentKind::Dsh => match &dsh {
                    Some(status) => (status.target, serde_json::to_value(status).ok()),
                    None => (None, None),
                },
                _ => (
                    (item.ready && terminal).then_some(LaunchTarget::Terminal),
                    None,
                ),
            };
            AgentStart {
                startable: start_route.is_some(),
                start_route,
                launch,
                readiness: item,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: AgentKind, ready: bool) -> AgentReadiness {
        AgentReadiness {
            kind,
            label: kind.label().to_string(),
            command: String::new(),
            executable: None,
            custom_command_active: false,
            custom_command_via_powershell: false,
            custom_command_env_keys: Vec::new(),
            custom_command_error: None,
            version: None,
            binary_ready: ready,
            lifecycle_ready: ready,
            integration_ready: ready,
            integration_mode: "cli".into(),
            ready,
            launch_supported: crate::integrations::agent_launch::launch_supported(kind),
            diagnostics: Vec::new(),
            protocol_minimum_version: None,
            protocol_supported: true,
        }
    }

    fn codex_status(target: Option<LaunchTarget>) -> codex_desktop::LaunchStatus {
        codex_desktop::LaunchStatus {
            preference: LaunchTarget::Desktop,
            target,
            desktop_available: target == Some(LaunchTarget::Desktop),
            terminal_available: target == Some(LaunchTarget::Terminal),
            integrated: true,
            desktop_reason: None,
            terminal_reason: None,
            create_transport: None,
        }
    }

    fn cursor_status(target: Option<LaunchTarget>) -> cursor_desktop::LaunchStatus {
        cursor_desktop::LaunchStatus {
            preference: LaunchTarget::Terminal,
            target,
            desktop_available: target == Some(LaunchTarget::Desktop),
            terminal_available: target == Some(LaunchTarget::Terminal),
            integrated: true,
            desktop_reason: None,
            terminal_reason: None,
        }
    }

    fn antigravity_status(target: Option<LaunchTarget>) -> antigravity_desktop::LaunchStatus {
        antigravity_desktop::LaunchStatus {
            preference: LaunchTarget::Desktop,
            target,
            desktop_available: target == Some(LaunchTarget::Desktop),
            terminal_available: target == Some(LaunchTarget::Terminal),
            integrated: true,
            desktop_reason: None,
            terminal_reason: None,
        }
    }

    fn dsh_status(target: Option<LaunchTarget>) -> dsh_host::LaunchStatus {
        dsh_host::LaunchStatus {
            preference: LaunchTarget::Desktop,
            target,
            desktop_available: target == Some(LaunchTarget::Desktop),
            terminal_available: target == Some(LaunchTarget::Terminal),
            integrated: true,
            desktop_reason: None,
            terminal_reason: None,
            hosts: Vec::new(),
        }
    }

    fn statuses(
        codex: Option<LaunchTarget>,
        cursor: Option<LaunchTarget>,
        antigravity: Option<LaunchTarget>,
    ) -> LaunchStatuses {
        LaunchStatuses {
            terminal: true,
            codex: codex_status(codex),
            cursor: cursor_status(cursor),
            antigravity: antigravity_status(antigravity),
            dsh: dsh_status(None),
        }
    }

    fn with_dsh(mut routes: LaunchStatuses, dsh: Option<LaunchTarget>) -> LaunchStatuses {
        routes.dsh = dsh_status(dsh);
        routes
    }

    #[test]
    fn codex_cursor_and_antigravity_start_by_their_route_whatever_the_cli_says() {
        let desktop = Some(LaunchTarget::Desktop);
        let routes = statuses(desktop, desktop, desktop);
        // The CLI of all three is missing, yet each has a route that works.
        for kind in [AgentKind::Codex, AgentKind::Cursor, AgentKind::Antigravity] {
            assert_eq!(
                route(&item(kind, false), &routes),
                Some(LaunchTarget::Desktop),
                "{kind:?}"
            );
        }
        // And the CLI being ready does not start an Agent whose routes are both unusable.
        let none = statuses(None, None, None);
        for kind in [AgentKind::Codex, AgentKind::Cursor, AgentKind::Antigravity] {
            assert!(!startable(&item(kind, true), &none), "{kind:?}");
        }
    }

    #[test]
    fn each_family_reads_its_own_status_and_no_other() {
        let only_antigravity = statuses(None, None, Some(LaunchTarget::Desktop));
        assert!(startable(
            &item(AgentKind::Antigravity, false),
            &only_antigravity
        ));
        assert!(!startable(&item(AgentKind::Codex, true), &only_antigravity));
        assert!(!startable(
            &item(AgentKind::Cursor, true),
            &only_antigravity
        ));
        let only_cursor = statuses(None, Some(LaunchTarget::Terminal), None);
        assert!(!startable(
            &item(AgentKind::Antigravity, true),
            &only_cursor
        ));
    }

    #[test]
    fn deepseek_harness_starts_by_its_route_whatever_the_cli_says() {
        let host = with_dsh(statuses(None, None, None), Some(LaunchTarget::Desktop));
        // No `dsh` command at all, yet a host that is running takes the task.
        assert_eq!(
            route(&item(AgentKind::Dsh, false), &host),
            Some(LaunchTarget::Desktop)
        );
        // And a ready CLI does not start it when neither route can.
        let none = with_dsh(statuses(Some(LaunchTarget::Desktop), None, None), None);
        assert!(!startable(&item(AgentKind::Dsh, true), &none));
        // Only its own status counts.
        let only_codex = statuses(Some(LaunchTarget::Desktop), None, None);
        assert!(!startable(&item(AgentKind::Dsh, true), &only_codex));
        assert!(!startable(&item(AgentKind::Codex, true), &host));
    }

    #[test]
    fn a_host_without_a_terminal_only_offers_native_routes() {
        let mut routes = statuses(None, None, None);
        routes.terminal = false;
        let desktop = Some(LaunchTarget::Desktop);
        let host = with_dsh(routes, desktop);
        assert_eq!(route(&item(AgentKind::Dsh, false), &host), desktop);
        assert_eq!(route(&item(AgentKind::Claude, true), &host), None);
    }

    #[test]
    fn the_other_families_start_by_their_own_readiness() {
        let routes = statuses(
            Some(LaunchTarget::Desktop),
            Some(LaunchTarget::Desktop),
            Some(LaunchTarget::Desktop),
        );
        for kind in [AgentKind::Claude, AgentKind::Grok, AgentKind::Pi] {
            assert_eq!(
                route(&item(kind, true), &routes),
                Some(LaunchTarget::Terminal),
                "{kind:?}"
            );
            assert_eq!(route(&item(kind, false), &routes), None, "{kind:?}");
        }
    }

    #[test]
    fn a_family_that_cannot_launch_never_starts() {
        let routes = statuses(
            Some(LaunchTarget::Terminal),
            Some(LaunchTarget::Terminal),
            Some(LaunchTarget::Desktop),
        );
        let mut unsupported = item(AgentKind::Antigravity, true);
        unsupported.launch_supported = false;
        assert_eq!(route(&unsupported, &routes), None);
        assert_eq!(route_now(&unsupported, false), None);
    }

    #[test]
    fn the_verdict_is_added_beside_the_readiness_fields() {
        let value = serde_json::to_value(AgentStart {
            readiness: item(AgentKind::Claude, true),
            startable: true,
            start_route: Some(LaunchTarget::Terminal),
            launch: None,
        })
        .unwrap();
        // The fields the readiness always had are still at the top level.
        assert_eq!(value["kind"], "claude");
        assert_eq!(value["ready"], true);
        assert_eq!(value["launchSupported"], true);
        assert_eq!(value["startable"], true);
        assert_eq!(value["startRoute"], "terminal");
        assert_eq!(value["launch"], serde_json::Value::Null);
    }
}
