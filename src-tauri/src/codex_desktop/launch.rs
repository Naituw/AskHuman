use super::{runtime, Config, CreateTransport, LaunchTarget};
use crate::i18n::Lang;
use std::collections::HashSet;
use std::path::PathBuf;

pub fn integration_enabled() -> bool {
    cfg!(target_os = "macos")
        && !crate::dev_instance::is_dev_instance_context()
        && integration_configured()
}

fn integration_configured() -> bool {
    crate::integrations::agent_mode::current(crate::integrations::agent_rules::AgentTarget::Codex)
        != crate::integrations::agent_mode::Mode::None
}

pub fn available(config: &Config) -> bool {
    integration_enabled() && runtime::detect_for_control(config).is_ok()
}

pub fn queue_send_available(session_id: &str) -> bool {
    uuid::Uuid::parse_str(session_id).is_ok()
        && integration_enabled()
        && queue_home().is_some_and(|home| runtime::is_desktop_thread(&home, session_id))
}

pub fn queue_sendable<'a>(ids: impl Iterator<Item = &'a str>) -> HashSet<String> {
    queue_sendable_with(ids, integration_enabled)
}

fn queue_sendable_with<'a>(
    ids: impl Iterator<Item = &'a str>,
    enabled: impl FnOnce() -> bool,
) -> HashSet<String> {
    let ids: Vec<_> = ids.filter(|id| uuid::Uuid::parse_str(id).is_ok()).collect();
    if ids.is_empty() || !enabled() {
        return HashSet::new();
    }
    queue_home()
        .and_then(|home| runtime::desktop_threads(&home, &ids))
        .unwrap_or_default()
}

fn queue_home() -> Option<PathBuf> {
    let config = crate::config::AppConfig::load_without_secrets().codex_desktop;
    let control = runtime::inspect_control(&config).ok()?;
    (control.transport == CreateTransport::Queue).then_some(control.installation.home)
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchStatus {
    pub preference: LaunchTarget,
    pub target: Option<LaunchTarget>,
    pub desktop_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub create_transport: Option<CreateTransport>,
    pub terminal_available: bool,
    pub integrated: bool,
    pub desktop_reason: Option<UnavailableReason>,
    pub terminal_reason: Option<UnavailableReason>,
}

pub fn select_target(
    preference: LaunchTarget,
    desktop: bool,
    terminal: bool,
) -> Option<LaunchTarget> {
    match (preference, desktop, terminal) {
        (LaunchTarget::Desktop, true, _) => Some(LaunchTarget::Desktop),
        (LaunchTarget::Terminal, _, true) => Some(LaunchTarget::Terminal),
        (_, true, _) => Some(LaunchTarget::Desktop),
        (_, _, true) => Some(LaunchTarget::Terminal),
        _ => None,
    }
}

pub fn launch_status(force: bool) -> LaunchStatus {
    use crate::agents::AgentKind;
    use crate::integrations::{agent_launch, agent_lifecycle};
    let config = crate::config::AppConfig::load_without_secrets().codex_desktop;
    let cli = if force {
        agent_launch::readiness_fresh(AgentKind::Codex)
    } else {
        agent_launch::readiness(AgentKind::Codex)
    };
    let integrated = cli.integration_mode != "none";
    let control = if !integrated {
        Err(UnavailableReason::IntegrationDisabled)
    } else {
        runtime::inspect_control(&config)
    };
    let create_transport = control.as_ref().ok().map(|control| control.transport);
    let desktop_reason = control.err();
    let lifecycle = agent_lifecycle::status(AgentKind::Codex);
    let terminal_reason = cli_unavailable_reason(
        cli.binary_ready,
        cli.integration_ready,
        &lifecycle,
        agent_launch::terminal_available(),
    );
    let desktop_available = desktop_reason.is_none();
    let terminal_available = terminal_reason.is_none();
    LaunchStatus {
        preference: config.launch_preference,
        target: select_target(
            config.launch_preference,
            desktop_available,
            terminal_available,
        ),
        desktop_available,
        create_transport,
        terminal_available,
        desktop_reason,
        terminal_reason,
        integrated,
    }
}

/// The Codex a task started on `target` runs on, as far as its model catalog is concerned: the
/// executable and the data directory to read the catalog with. The Desktop App brings its own
/// runtime; the terminal route runs the user's `codex` (`terminal_executable`, as the login shell
/// resolves it) against the same data directory. `None` when that route cannot be used.
pub fn catalog_runtime(
    target: LaunchTarget,
    terminal_executable: Option<&str>,
) -> Option<(PathBuf, PathBuf)> {
    let config = crate::config::AppConfig::load_without_secrets().codex_desktop;
    match target {
        LaunchTarget::Desktop => runtime::inspect(&config)
            .ok()
            .map(|installation| (installation.executable, installation.home)),
        LaunchTarget::Terminal => {
            let executable = PathBuf::from(terminal_executable?);
            Some((executable, runtime::data_home(&config)))
        }
    }
}

/// Where to look for disk skills if the catalog runtime is unavailable.
pub fn catalog_home() -> PathBuf {
    runtime::data_home(&crate::config::AppConfig::load_without_secrets().codex_desktop)
}

fn cli_unavailable_reason(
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

/// Resolve once before dispatch. An existing desktop receipt pins retries to their original route.
pub fn resolve_launch(
    kind: crate::agents::AgentKind,
    id: Option<&str>,
    explicit: Option<LaunchTarget>,
) -> Result<LaunchTarget, String> {
    match kind {
        crate::agents::AgentKind::Codex => {}
        // Cursor has its own route choice (the Agents window), decided the same way.
        crate::agents::AgentKind::Cursor => {
            return crate::cursor_desktop::resolve_launch(id, explicit)
        }
        // Antigravity's App route works through sidecars; its choice is made the same way.
        crate::agents::AgentKind::Antigravity => {
            return crate::antigravity_desktop::resolve_launch(id, explicit)
        }
        // DeepSeek Harness: a host that is already running, or `dsh web` in a terminal.
        crate::agents::AgentKind::Dsh => return crate::dsh_host::resolve_launch(id, explicit),
        _ => return Ok(LaunchTarget::Terminal),
    }
    if let Some(id) = id {
        uuid::Uuid::parse_str(id).map_err(|_| "Invalid operation ID")?;
        if crate::paths::state_dir()
            .join("codex-desktop-actions")
            .join(format!("{id}.json"))
            .exists()
        {
            return Ok(LaunchTarget::Desktop);
        }
    }
    if let Some(target) = explicit {
        return Ok(target);
    }
    let status = launch_status(true);
    status.target.ok_or_else(|| status.description(Lang::En))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum UnavailableReason {
    AppNotDetected,
    AppRuntimeMissing,
    AppDataUnavailable,
    AppIpcUnavailable,
    CliNotDetected,
    CliTrackingDisabled,
    CliTrackingNeedsUpdate,
    CliTrackingNotConfigured,
    CliIntegrationNotConfigured,
    TerminalUnavailable,
    UnsupportedPlatform,
    IntegrationDisabled,
}
impl UnavailableReason {
    pub fn text(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::AppNotDetected, Lang::Zh) => "未检测到 Desktop App",
            (Self::AppNotDetected, Lang::En) => "Desktop App was not detected",
            (Self::AppRuntimeMissing, Lang::Zh) => "Desktop App 的内置运行程序不可用",
            (Self::AppRuntimeMissing, Lang::En) => "Desktop App’s bundled runtime is unavailable",
            (Self::AppDataUnavailable, Lang::Zh) => "Desktop App 的本地数据不可用",
            (Self::AppDataUnavailable, Lang::En) => "Desktop App’s local data is unavailable",
            (Self::AppIpcUnavailable, Lang::Zh) => "当前 Desktop App 版本未开放本地 IPC 控制",
            (Self::AppIpcUnavailable, Lang::En) => {
                "This Desktop App version does not expose local IPC control"
            }
            (Self::CliNotDetected, Lang::Zh) => "未检测到 Codex CLI",
            (Self::CliNotDetected, Lang::En) => "Codex CLI was not detected",
            (Self::CliTrackingDisabled, Lang::Zh) => "CLI 的生命周期追踪未启用",
            (Self::CliTrackingDisabled, Lang::En) => "CLI lifecycle tracking is disabled",
            (Self::CliTrackingNeedsUpdate, Lang::Zh) => "CLI 的生命周期追踪需要更新",
            (Self::CliTrackingNeedsUpdate, Lang::En) => "CLI lifecycle tracking needs updating",
            (Self::CliTrackingNotConfigured, Lang::Zh) => "CLI 的生命周期追踪未配置",
            (Self::CliTrackingNotConfigured, Lang::En) => {
                "CLI lifecycle tracking is not configured"
            }
            (Self::CliIntegrationNotConfigured, Lang::Zh) => "CLI 的 AskHuman 集成未配置",
            (Self::CliIntegrationNotConfigured, Lang::En) => {
                "CLI integration with AskHuman is not configured"
            }
            (Self::TerminalUnavailable, Lang::Zh) => "系统终端不可用",
            (Self::TerminalUnavailable, Lang::En) => "The system terminal is unavailable",
            (Self::UnsupportedPlatform, Lang::Zh) => "当前平台不支持此运行方式",
            (Self::UnsupportedPlatform, Lang::En) => "This runtime is unsupported on this platform",
            (Self::IntegrationDisabled, Lang::Zh) => "Codex 集成未启用",
            (Self::IntegrationDisabled, Lang::En) => "Codex integration is disabled",
        }
    }
}
impl LaunchStatus {
    pub fn description(&self, lang: Lang) -> String {
        if let Some(target) = self.target {
            let result = match (target, lang) {
                (LaunchTarget::Desktop, Lang::Zh) => "新任务将使用 Desktop App",
                (LaunchTarget::Terminal, Lang::Zh) => "新任务将使用 CLI",
                (LaunchTarget::Desktop, Lang::En) => "New tasks will use Desktop App",
                (LaunchTarget::Terminal, Lang::En) => "New tasks will use CLI",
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
        if self.desktop_reason == Some(UnavailableReason::AppNotDetected)
            && self.terminal_reason == Some(UnavailableReason::CliNotDetected)
        {
            return match lang {
                Lang::Zh => "暂时无法启动：未检测到 Desktop App 和 Codex CLI",
                Lang::En => "Unable to start: neither Desktop App nor Codex CLI was detected",
            }
            .into();
        }
        let mut reasons = Vec::new();
        for reason in [self.desktop_reason, self.terminal_reason]
            .into_iter()
            .flatten()
        {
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

    #[cfg(target_os = "macos")]
    #[test]
    fn queue_probe_reads_once_per_list_and_reloads_all_sources() {
        use crate::{onboarding::testutil, paths};
        use std::{fs, os::unix::fs::PermissionsExt};

        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "queue_probe_reads_once_per_list_and_reloads_all_sources",
            );
        }
        let home = testutil::throwaway_home();
        let codex = paths::codex_dir();
        let app = home.join("Sample.app");
        let exe = app.join("Contents/Resources/codex");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, "#!/bin/sh\necho 'codex-cli 0.148.0'\n").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        let plist = app.join("Contents/Info.plist");
        let version = |v: &str| {
            let xml = format!("<plist><dict><key>CFBundleShortVersionString</key><string>{v}</string></dict></plist>");
            fs::write(&plist, xml).unwrap();
        };
        version("26.1117.31558");
        fs::create_dir_all(&codex).unwrap();
        let toml = paths::codex_config_toml();
        fs::write(&toml, "[mcp_servers.askhuman]").unwrap();
        let configure = |dir: &std::path::Path| {
            fs::write(
                paths::config_file(),
                serde_json::json!({"codexDesktop":{"appPath":app,"codexHome":dir}}).to_string(),
            )
            .unwrap()
        };
        configure(&codex);
        let db = rusqlite::Connection::open(codex.join("state_5.sqlite")).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
            CREATE TABLE threads(id TEXT PRIMARY KEY, archived INTEGER DEFAULT 0,
            originator TEXT DEFAULT 'Codex Desktop', source TEXT);",
        )
        .unwrap();
        let ids: Vec<_> = (0..34).map(|_| uuid::Uuid::new_v4().to_string()).collect();
        for id in &ids {
            db.execute("INSERT INTO threads(id) VALUES (?1)", [id])
                .unwrap();
        }
        let calls = std::cell::Cell::new(0);
        let probe = || {
            queue_sendable_with(ids.iter().map(String::as_str), || {
                calls.set(calls.get() + 1);
                integration_configured()
            })
        };
        assert_eq!(probe().len(), ids.len());
        assert_eq!(calls.get(), 1);
        assert_eq!(runtime::tests::DB_OPENS.get(), 1);
        assert_eq!(runtime::tests::PLIST_READS.get(), 1);

        db.execute("UPDATE threads SET archived=1 WHERE id=?1", [&ids[0]])
            .unwrap();
        assert!(!probe().contains(&ids[0]));
        db.execute("UPDATE threads SET archived=0", []).unwrap();
        assert!(probe().contains(&ids[0]));
        version("26.1117.31557");
        assert!(probe().is_empty());
        version("26.1117.31558");
        assert_eq!(probe().len(), 34);
        fs::write(&toml, "[mcp_servers.examplex]").unwrap();
        assert!(probe().is_empty());
        fs::write(&toml, "[mcp_servers.askhuman]").unwrap();
        paths::with_agent_root(crate::agents::AgentKind::Codex, &home, || {
            assert!(probe().is_empty())
        });
        configure(&home);
        assert!(probe().is_empty());
        configure(&codex);
        assert_eq!(probe().len(), 34);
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
    fn cli_reasons_distinguish_installation_tracking_and_terminal() {
        let mut state = tracking();
        assert_eq!(cli_unavailable_reason(true, true, &state, true), None);
        assert_eq!(
            cli_unavailable_reason(false, true, &state, true),
            Some(UnavailableReason::CliNotDetected)
        );
        assert_eq!(
            cli_unavailable_reason(true, false, &state, true),
            Some(UnavailableReason::CliIntegrationNotConfigured)
        );
        state.enabled = false;
        assert_eq!(
            cli_unavailable_reason(true, true, &state, true),
            Some(UnavailableReason::CliTrackingDisabled)
        );
        state.enabled = true;
        state.installed = false;
        assert_eq!(
            cli_unavailable_reason(true, true, &state, true),
            Some(UnavailableReason::CliTrackingNotConfigured)
        );
        state.installed = true;
        state.outdated = true;
        assert_eq!(
            cli_unavailable_reason(true, true, &state, true),
            Some(UnavailableReason::CliTrackingNeedsUpdate)
        );
        state.outdated = false;
        assert_eq!(
            cli_unavailable_reason(true, true, &state, false),
            Some(UnavailableReason::TerminalUnavailable)
        );
    }
    #[test]
    fn fallback_description_names_the_actual_missing_requirement() {
        let mut status = LaunchStatus {
            preference: LaunchTarget::Desktop,
            target: Some(LaunchTarget::Terminal),
            desktop_available: false,
            create_transport: None,
            terminal_available: true,
            integrated: true,
            desktop_reason: Some(UnavailableReason::AppNotDetected),
            terminal_reason: None,
        };
        assert_eq!(
            status.description(Lang::Zh),
            "新任务将使用 CLI（未检测到 Desktop App）"
        );
        status.target = None;
        status.terminal_reason = Some(UnavailableReason::CliNotDetected);
        assert_eq!(
            status.description(Lang::Zh),
            "暂时无法启动：未检测到 Desktop App 和 Codex CLI"
        );
        status.target = Some(LaunchTarget::Desktop);
        status.desktop_reason = None;
        assert_eq!(status.description(Lang::Zh), "新任务将使用 Desktop App");
    }

    #[test]
    fn missing_app_ipc_explains_cli_fallback_and_failure_in_both_languages() {
        let mut status = LaunchStatus {
            preference: LaunchTarget::Desktop,
            target: select_target(LaunchTarget::Desktop, false, true),
            desktop_available: false,
            create_transport: None,
            terminal_available: true,
            integrated: true,
            desktop_reason: Some(UnavailableReason::AppIpcUnavailable),
            terminal_reason: None,
        };
        assert_eq!(
            serde_json::to_value(&status).unwrap()["desktopReason"],
            "appIpcUnavailable"
        );
        assert!(serde_json::to_value(&status)
            .unwrap()
            .get("createTransport")
            .is_none());
        status.create_transport = Some(CreateTransport::Queue);
        assert_eq!(
            serde_json::to_value(&status).unwrap()["createTransport"],
            "queue"
        );
        status.create_transport = Some(CreateTransport::LegacyIpc);
        assert_eq!(
            serde_json::to_value(&status).unwrap()["createTransport"],
            "legacyIpc"
        );
        status.create_transport = None;
        assert_eq!(
            status.description(Lang::Zh),
            "新任务将使用 CLI（当前 Desktop App 版本未开放本地 IPC 控制）"
        );
        assert_eq!(
            status.description(Lang::En),
            "New tasks will use CLI (This Desktop App version does not expose local IPC control)"
        );

        status.target = select_target(LaunchTarget::Desktop, false, false);
        status.terminal_available = false;
        status.terminal_reason = Some(UnavailableReason::CliNotDetected);
        assert_eq!(
            status.description(Lang::Zh),
            "暂时无法启动：当前 Desktop App 版本未开放本地 IPC 控制；未检测到 Codex CLI"
        );
        assert_eq!(status.description(Lang::En), "Unable to start: This Desktop App version does not expose local IPC control; Codex CLI was not detected");
    }
}
