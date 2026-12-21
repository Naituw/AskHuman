//! Where a new DeepSeek Harness task runs: on a host that is already running, or on a `dsh web`
//! AskHuman starts in a terminal (docs/specs/deepseek-harness-integration.md §6.8, D14–D16).
//!
//! Same shape as the Codex, Cursor and Antigravity choices: a preference that only says which
//! route to try first, a cheap check of what is available, and one resolved target per task that
//! is never changed afterwards. `Desktop` is the host route (a running `dsh web`, the Desktop App
//! or `dsh headless` that has AskHuman's plugin and is connected to the daemon), `Terminal` is the
//! route that opens `dsh web`. What cannot be known without acting (whether the host accepts the
//! project and the model) is found out when the task is created and refuses it there; it never
//! turns into a silent switch to the other route.

use super::presence::{self, HostRow};
use crate::agents::AgentKind;
use crate::codex_desktop::LaunchTarget;
use crate::i18n::Lang;
use crate::integrations::agent_mode::Mode;
use serde::{Deserialize, Serialize};

/// What the user chose for DeepSeek Harness tasks.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Which route a new task tries first; the other one is the fallback.
    pub launch_preference: LaunchTarget,
}

/// Why a route cannot be used right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum UnavailableReason {
    /// AskHuman's plugin is not installed in DeepSeek Harness (the integration mode is none).
    IntegrationDisabled,
    /// No host that runs AskHuman's plugin is connected to the daemon.
    NoHost,
    /// Hosts are connected, but none of them can create a task.
    HostCannotCreate,
    CliNotDetected,
    CliIntegrationNotConfigured,
    CliTrackingDisabled,
    CliTrackingNeedsUpdate,
    CliTrackingNotConfigured,
    UnsupportedPlatform,
    TerminalUnavailable,
}

impl UnavailableReason {
    pub fn text(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::IntegrationDisabled, Lang::Zh) => "DeepSeek Harness 的 AskHuman 集成未启用",
            (Self::IntegrationDisabled, Lang::En) => {
                "DeepSeek Harness integration with AskHuman is disabled"
            }
            (Self::NoHost, Lang::Zh) => {
                "没有已连接 AskHuman 的 DeepSeek Harness（先打开 dsh web 或桌面 App）"
            }
            (Self::NoHost, Lang::En) => {
                "No DeepSeek Harness is connected to AskHuman (open dsh web or the Desktop App first)"
            }
            (Self::HostCannotCreate, Lang::Zh) => "已连接的 DeepSeek Harness 不支持新建任务",
            (Self::HostCannotCreate, Lang::En) => {
                "The connected DeepSeek Harness cannot create tasks"
            }
            (Self::CliNotDetected, Lang::Zh) => "未检测到 dsh 命令行",
            (Self::CliNotDetected, Lang::En) => "The dsh command was not detected",
            (Self::CliIntegrationNotConfigured, Lang::Zh) => "CLI 的 AskHuman 集成未配置",
            (Self::CliIntegrationNotConfigured, Lang::En) => {
                "CLI integration with AskHuman is not configured"
            }
            (Self::CliTrackingDisabled, Lang::Zh) => "CLI 的生命周期追踪未启用",
            (Self::CliTrackingDisabled, Lang::En) => "CLI lifecycle tracking is disabled",
            (Self::CliTrackingNeedsUpdate, Lang::Zh) => "CLI 的生命周期追踪需要更新",
            (Self::CliTrackingNeedsUpdate, Lang::En) => "CLI lifecycle tracking needs updating",
            (Self::CliTrackingNotConfigured, Lang::Zh) => "CLI 的生命周期追踪未配置",
            (Self::CliTrackingNotConfigured, Lang::En) => {
                "CLI lifecycle tracking is not configured"
            }
            (Self::UnsupportedPlatform, Lang::Zh) => "当前平台不支持此运行方式",
            (Self::UnsupportedPlatform, Lang::En) => "This runtime is unsupported on this platform",
            (Self::TerminalUnavailable, Lang::Zh) => "系统终端不可用",
            (Self::TerminalUnavailable, Lang::En) => "The system terminal is unavailable",
        }
    }
}

/// The host route needs the integration on and a connected host that can create a task. Hosts
/// that cannot send a message or list models still take part: each missing ability only disables
/// what it is needed for (spec D11).
pub(crate) fn host_reason(mode: Mode, hosts: &[HostRow]) -> Option<UnavailableReason> {
    use UnavailableReason::*;
    if mode == Mode::None {
        Some(IntegrationDisabled)
    } else if hosts.is_empty() {
        Some(NoHost)
    } else if !hosts.iter().any(|host| host.create) {
        Some(HostCannotCreate)
    } else {
        None
    }
}

pub(crate) fn cli_reason(
    binary: bool,
    integrated: bool,
    tracking: &crate::integrations::agent_lifecycle::LifecycleStatus,
    terminal: bool,
) -> Option<UnavailableReason> {
    use UnavailableReason::*;
    if !binary {
        Some(CliNotDetected)
    } else if !integrated {
        Some(CliIntegrationNotConfigured)
    } else if !tracking.supported {
        Some(UnsupportedPlatform)
    } else if !tracking.enabled {
        Some(CliTrackingDisabled)
    } else if tracking.outdated {
        Some(CliTrackingNeedsUpdate)
    } else if !tracking.installed {
        Some(CliTrackingNotConfigured)
    } else if !terminal {
        Some(TerminalUnavailable)
    } else {
        None
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchStatus {
    pub preference: LaunchTarget,
    pub target: Option<LaunchTarget>,
    pub desktop_available: bool,
    pub terminal_available: bool,
    pub integrated: bool,
    pub desktop_reason: Option<UnavailableReason>,
    pub terminal_reason: Option<UnavailableReason>,
    /// The hosts connected right now, for Settings and `doctor`.
    pub hosts: Vec<HostRow>,
}

pub(crate) fn status_from(
    preference: LaunchTarget,
    desktop_reason: Option<UnavailableReason>,
    terminal_reason: Option<UnavailableReason>,
    integrated: bool,
    hosts: Vec<HostRow>,
) -> LaunchStatus {
    let desktop_available = desktop_reason.is_none();
    let terminal_available = terminal_reason.is_none();
    LaunchStatus {
        preference,
        target: crate::codex_desktop::select_target(
            preference,
            desktop_available,
            terminal_available,
        ),
        desktop_available,
        terminal_available,
        integrated,
        desktop_reason,
        terminal_reason,
        hosts,
    }
}

/// Reads the facts from this machine. Never starts a host and never contacts one: the connected
/// hosts are what the daemon last published.
pub fn launch_status(force: bool) -> LaunchStatus {
    use crate::integrations::{agent_launch, agent_lifecycle, agent_mode, agent_rules};
    let config = crate::config::AppConfig::load_without_secrets().dsh_host;
    let cli = if force {
        agent_launch::readiness_fresh(AgentKind::Dsh)
    } else {
        agent_launch::readiness(AgentKind::Dsh)
    };
    let tracking = agent_lifecycle::status(AgentKind::Dsh);
    let hosts = presence::live();
    let desktop = host_reason(agent_mode::current(agent_rules::AgentTarget::Dsh), &hosts);
    let terminal = cli_reason(
        cli.binary_ready,
        cli.integration_ready,
        &tracking,
        agent_launch::terminal_available(),
    );
    status_from(
        config.launch_preference,
        desktop,
        terminal,
        cli.integration_mode != "none",
        hosts,
    )
}

/// Resolve once before dispatch. A host task has no receipt to pin a retry to its route: whoever
/// retries asks again, and a task is only ever created by a command the host answered.
pub fn resolve_launch(
    _id: Option<&str>,
    explicit: Option<LaunchTarget>,
) -> Result<LaunchTarget, String> {
    if let Some(target) = explicit {
        return Ok(target);
    }
    let status = launch_status(true);
    status.target.ok_or_else(|| status.description(Lang::En))
}

impl LaunchStatus {
    pub fn description(&self, lang: Lang) -> String {
        if let Some(target) = self.target {
            let result = match (target, lang) {
                (LaunchTarget::Desktop, Lang::Zh) => "新任务将使用已连接的 DeepSeek Harness",
                (LaunchTarget::Terminal, Lang::Zh) => "新任务将使用 dsh web（终端）",
                (LaunchTarget::Desktop, Lang::En) => {
                    "New tasks will use the connected DeepSeek Harness"
                }
                (LaunchTarget::Terminal, Lang::En) => "New tasks will use dsh web in a terminal",
            };
            if target != self.preference {
                let reason = match self.preference {
                    LaunchTarget::Desktop => self.desktop_reason,
                    LaunchTarget::Terminal => self.terminal_reason,
                };
                if let Some(reason) = reason {
                    return match lang {
                        Lang::Zh => format!("{result}（{}）", reason.text(lang)),
                        Lang::En => format!("{result} ({})", reason.text(lang)),
                    };
                }
            }
            return result.into();
        }
        // Neither route works: say why for both, the preferred one first.
        let obstacles = match self.preference {
            LaunchTarget::Desktop => [self.desktop_reason, self.terminal_reason],
            LaunchTarget::Terminal => [self.terminal_reason, self.desktop_reason],
        };
        let mut reasons = Vec::new();
        for reason in obstacles.into_iter().flatten() {
            if !reasons.contains(&reason.text(lang)) {
                reasons.push(reason.text(lang));
            }
        }
        match lang {
            Lang::Zh => format!("暂时无法启动：{}", reasons.join("；")),
            Lang::En => format!("Unable to start: {}", reasons.join("; ")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integrations::agent_lifecycle::LifecycleStatus;

    fn host(create: bool) -> HostRow {
        HostRow {
            id: "host-1".into(),
            pid: 1,
            profile: Some("web".into()),
            dsh_version: None,
            home: None,
            launch_id: None,
            send: true,
            steer: true,
            create,
            catalog: true,
            title: true,
            missing: Vec::new(),
            connected_at: 1,
        }
    }

    fn tracking() -> LifecycleStatus {
        LifecycleStatus {
            enabled: true,
            preference_configured: true,
            installed: true,
            outdated: false,
            supported: true,
            needs_update: false,
            cleanup_required: false,
        }
    }

    #[test]
    fn the_host_route_needs_the_integration_and_a_host_that_can_create() {
        use UnavailableReason::*;
        assert_eq!(host_reason(Mode::Cli, &[host(true)]), None);
        assert_eq!(host_reason(Mode::Mcp, &[host(false), host(true)]), None);
        assert_eq!(
            host_reason(Mode::None, &[host(true)]),
            Some(IntegrationDisabled)
        );
        assert_eq!(host_reason(Mode::Cli, &[]), Some(NoHost));
        assert_eq!(
            host_reason(Mode::Cli, &[host(false)]),
            Some(HostCannotCreate)
        );
        // The first problem is the one reported, in the order of the settings page.
        assert_eq!(host_reason(Mode::None, &[]), Some(IntegrationDisabled));
    }

    #[test]
    fn the_terminal_route_reports_the_first_problem() {
        use UnavailableReason::*;
        let ok = tracking();
        assert_eq!(cli_reason(true, true, &ok, true), None);
        assert_eq!(cli_reason(false, true, &ok, true), Some(CliNotDetected));
        assert_eq!(
            cli_reason(true, false, &ok, true),
            Some(CliIntegrationNotConfigured)
        );
        let mut off = tracking();
        off.enabled = false;
        assert_eq!(
            cli_reason(true, true, &off, true),
            Some(CliTrackingDisabled)
        );
        let mut old = tracking();
        old.outdated = true;
        assert_eq!(
            cli_reason(true, true, &old, true),
            Some(CliTrackingNeedsUpdate)
        );
        let mut missing = tracking();
        missing.installed = false;
        assert_eq!(
            cli_reason(true, true, &missing, true),
            Some(CliTrackingNotConfigured)
        );
        assert_eq!(
            cli_reason(true, true, &ok, false),
            Some(TerminalUnavailable)
        );
        // The binary is checked before everything that depends on it.
        assert_eq!(cli_reason(false, false, &off, false), Some(CliNotDetected));
    }

    #[test]
    fn the_preference_picks_the_first_route_and_falls_back_to_the_other() {
        let status =
            |preference, host: Option<UnavailableReason>, cli: Option<UnavailableReason>| {
                status_from(preference, host, cli, true, Vec::new())
            };
        let none = None;
        let blocked = Some(UnavailableReason::NoHost);
        let both = status(LaunchTarget::Desktop, none, none);
        assert_eq!(both.target, Some(LaunchTarget::Desktop));
        let terminal_first = status(LaunchTarget::Terminal, none, none);
        assert_eq!(terminal_first.target, Some(LaunchTarget::Terminal));
        let fallback = status(LaunchTarget::Desktop, blocked, none);
        assert_eq!(fallback.target, Some(LaunchTarget::Terminal));
        assert!(!fallback.desktop_available && fallback.terminal_available);
        let neither = status(
            LaunchTarget::Desktop,
            blocked,
            Some(UnavailableReason::CliNotDetected),
        );
        assert_eq!(neither.target, None);
    }

    #[test]
    fn the_description_names_the_route_and_why_the_preferred_one_was_not_used() {
        let fallback = status_from(
            LaunchTarget::Desktop,
            Some(UnavailableReason::NoHost),
            None,
            true,
            Vec::new(),
        );
        let text = fallback.description(Lang::En);
        assert!(
            text.starts_with("New tasks will use dsh web in a terminal ("),
            "{text}"
        );
        assert!(
            text.contains("open dsh web or the Desktop App first"),
            "{text}"
        );
        let neither = status_from(
            LaunchTarget::Desktop,
            Some(UnavailableReason::NoHost),
            Some(UnavailableReason::CliNotDetected),
            true,
            Vec::new(),
        );
        let text = neither.description(Lang::En);
        assert!(text.starts_with("Unable to start: "), "{text}");
        assert!(text.contains("The dsh command was not detected"), "{text}");
        assert!(neither.description(Lang::Zh).starts_with("暂时无法启动："));
    }

    #[test]
    fn an_explicit_route_is_used_as_it_is() {
        assert_eq!(
            resolve_launch(None, Some(LaunchTarget::Terminal)),
            Ok(LaunchTarget::Terminal)
        );
    }

    #[test]
    fn the_preference_is_stored_the_way_the_other_families_store_theirs() {
        let config: Config = serde_json::from_str(r#"{"launchPreference":"terminal"}"#).unwrap();
        assert_eq!(config.launch_preference, LaunchTarget::Terminal);
        assert_eq!(Config::default().launch_preference, LaunchTarget::Desktop);
        let empty: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, Config::default());
    }
}
