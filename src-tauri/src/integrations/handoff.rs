//! Launch a clean follow-up session when the human chooses "Approve & Hand Off" on a
//! `whats_next` card.
//!
//! Routing prefers a Rex split in the same tab when the caller lives inside Rex (or when Rex is
//! configured as the task terminal and the `rex` binary is available). Otherwise it falls back to
//! `terminal_placement::open_spawn_terminal`, covering tmux, Terminal.app, iTerm2, Linux desktop
//! terminals, Windows Terminal, and Windows Console for both `handoff_prompt` and `handoff_cmd`.
//!
//! Both paths execute through a private one-time `LaunchRecord` (`__agent-launch`). When
//! `handoff_cmd` is provided alongside `handoff_prompt`, the prompt is written to a private `0600`
//! file and passed solely via `ASKHUMAN_HANDOFF_PROMPT_FILE` (never via `rex --env`).

use crate::agents::AgentKind;
use crate::config::AgentTaskTerminal;
use crate::integrations::agent_launch::{self, LaunchRecord};
use crate::models::WhatsNextHandoff;
use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};

/// Where Rex should place the new handoff terminal block.
#[cfg(any(target_os = "macos", target_os = "linux", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HandoffTarget {
    SameTab {
        server: Option<String>,
        session_id: String,
        window_id: Option<String>,
        anchor_block_id: String,
    },
    NewWindowInSession {
        server: Option<String>,
        session_id: String,
    },
    NewSession {
        server: Option<String>,
        label: String,
    },
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
impl HandoffTarget {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn server(&self) -> Option<&str> {
        match self {
            Self::SameTab { server, .. }
            | Self::NewWindowInSession { server, .. }
            | Self::NewSession { server, .. } => server.as_deref(),
        }
    }

    pub(crate) fn is_same_tab(&self) -> bool {
        matches!(self, Self::SameTab { .. })
    }
}

/// Pure representation of the `rex` invocation for launching a handoff session.
#[cfg(any(target_os = "macos", target_os = "linux", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HandoffLaunchPlan {
    pub action: &'static str,
    pub target: HandoffTarget,
    pub args: Vec<String>,
}

/// Build the `rex` CLI argument vector (excluding the `rex` binary name and any `-S` server flag).
#[cfg(any(target_os = "macos", target_os = "linux", test))]
pub(crate) fn build_rex_launch_plan(
    target: HandoffTarget,
    cwd: &Path,
    tab_label: &str,
    command_argv: &[String],
) -> Result<HandoffLaunchPlan> {
    if command_argv.is_empty() {
        return Err(anyhow!("handoff command must not be empty"));
    }
    let cwd_str = cwd.to_string_lossy().into_owned();
    let (action, mut args) = match &target {
        HandoffTarget::SameTab {
            session_id,
            window_id,
            anchor_block_id,
            ..
        } => {
            let mut argv = vec!["split".into(), "-s".into(), session_id.clone()];
            if let Some(wid) = window_id.as_deref().filter(|s| !s.trim().is_empty()) {
                argv.push("-w".into());
                argv.push(wid.to_string());
            }
            argv.extend([
                "-b".into(),
                anchor_block_id.clone(),
                "--split=right".into(),
                "--cwd".into(),
                cwd_str,
                "--interactive".into(),
                "--keep-open".into(),
                "--focus=true".into(),
                "--json".into(),
                "--".into(),
            ]);
            ("split", argv)
        }
        HandoffTarget::NewWindowInSession { session_id, .. } => {
            let argv = vec![
                "window".into(),
                "new".into(),
                "-s".into(),
                session_id.clone(),
                tab_label.to_string(),
                "--cwd".into(),
                cwd_str,
                "--interactive".into(),
                "--keep-open".into(),
                "--focus=true".into(),
                "--json".into(),
                "--".into(),
            ];
            ("window new", argv)
        }
        HandoffTarget::NewSession { label, .. } => {
            let argv = vec![
                "session".into(),
                "new".into(),
                label.clone(),
                "--cwd".into(),
                cwd_str,
                "--interactive".into(),
                "--keep-open".into(),
                "--window".into(),
                tab_label.to_string(),
                "--json".into(),
                "--".into(),
            ];
            ("session new", argv)
        }
    };
    args.extend(command_argv.iter().cloned());
    Ok(HandoffLaunchPlan {
        action,
        target,
        args,
    })
}

/// Write a handoff prompt to a private (`0700` dir / `0600` file on Unix) file atomically.
pub(crate) fn write_handoff_prompt_file(
    dir: &Path,
    request_id: &str,
    prompt: &str,
) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)
        .with_context(|| format!("failed to create handoff dir {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("failed to secure handoff dir {}", dir.display()))?;
    }
    let safe_id: String = request_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let filename = format!(
        "{}-{}.md",
        if safe_id.is_empty() {
            "handoff"
        } else {
            &safe_id
        },
        uuid::Uuid::new_v4().simple()
    );
    let path = dir.join(&filename);
    let tmp_path = dir.join(format!(".{filename}.tmp"));
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp_path)
            .with_context(|| format!("failed to create {}", tmp_path.display()))?;
        file.write_all(prompt.as_bytes())
            .with_context(|| format!("failed to write {}", tmp_path.display()))?;
        file.sync_all()
            .with_context(|| format!("failed to flush {}", tmp_path.display()))?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&tmp_path, prompt.as_bytes())
            .with_context(|| format!("failed to write {}", tmp_path.display()))?;
    }
    std::fs::rename(&tmp_path, &path)
        .with_context(|| format!("failed to move {} into place", path.display()))?;
    Ok(path)
}

#[derive(Debug, Clone)]
pub(crate) struct HandoffExecutionRequest {
    pub request_id: String,
    pub handoff: WhatsNextHandoff,
    pub cwd: PathBuf,
    pub agent_kind: Option<AgentKind>,
    pub agent_pid: Option<u32>,
    pub rex_block: Option<String>,
    pub rex_server: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HandoffLaunched {
    pub terminal: String,
    pub detail: Option<String>,
    pub same_tab: bool,
}

impl HandoffLaunched {
    pub(crate) fn display_target(&self) -> String {
        match self
            .detail
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(detail) => format!("{} ({detail})", self.terminal),
            None => self.terminal.clone(),
        }
    }
}

/// Decide whether the Rex fast path should be attempted for a handoff request.
pub(crate) fn should_prefer_rex(
    has_rex_block: bool,
    parent_terminal: Option<&str>,
    configured_terminal: AgentTaskTerminal,
) -> bool {
    has_rex_block || parent_terminal == Some("rex") || configured_terminal == AgentTaskTerminal::Rex
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn resolve_rex_bin() -> Option<PathBuf> {
    crate::integrations::rex::resolve_binary()
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn rex_cmd(rex_bin: &Path, server: Option<&str>) -> std::process::Command {
    let mut cmd = std::process::Command::new(rex_bin);
    if let Some(s) = server.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.args(["-S", s]);
    }
    crate::development::routing::scrub_external_command_env(&mut cmd);
    cmd
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn run_rex_stdout(mut cmd: std::process::Command, action: &str) -> Result<Vec<u8>> {
    let out = cmd
        .output()
        .with_context(|| format!("rex {action} failed to start"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(anyhow!("rex {action} failed: {stderr}"));
    }
    Ok(out.stdout)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn resolve_rex_context(
    rex_block: Option<&str>,
    rex_server: Option<&str>,
    agent_pid: Option<u32>,
) -> (Option<String>, Option<String>) {
    use crate::integrations::terminal_focus::validate_rex_arg;

    match rex_block
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|b| validate_rex_arg(b, "REX_BLOCK").ok())
    {
        Some(block) => {
            let server = rex_server
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|s| validate_rex_arg(s, "REX_SERVER").ok())
                .map(str::to_owned);
            (Some(block.to_string()), server)
        }
        None => {
            let env = agent_pid
                .and_then(|pid| crate::agents::detect::find_process_env_with(pid, "REX_BLOCK"));
            let block = env
                .as_ref()
                .and_then(|m| m.get("REX_BLOCK"))
                .and_then(|b| validate_rex_arg(b, "REX_BLOCK").ok())
                .map(str::to_owned);
            let server = env
                .as_ref()
                .and_then(|m| m.get("REX_SERVER"))
                .and_then(|s| validate_rex_arg(s, "REX_SERVER").ok())
                .map(str::to_owned);
            (block, server)
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn resolve_rex_handoff_target(
    rex_bin: &Path,
    cwd: &Path,
    candidate_block: Option<String>,
    candidate_server: Option<String>,
) -> HandoffTarget {
    use crate::integrations::terminal_focus::parse_rex_block_inspect;

    if let Some(block_id) = candidate_block {
        let mut inspect = rex_cmd(rex_bin, candidate_server.as_deref());
        inspect.args(["block", "inspect", "-s", &block_id, &block_id, "--json"]);
        if let Ok(raw) = run_rex_stdout(inspect, "block inspect") {
            if let Ok(location) = parse_rex_block_inspect(&raw) {
                return HandoffTarget::SameTab {
                    server: candidate_server,
                    session_id: location.session_id,
                    window_id: location.window_id,
                    anchor_block_id: block_id,
                };
            }
        }
    }

    let label = cwd
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("AskHuman")
        .to_string();

    let mut ls = rex_cmd(rex_bin, candidate_server.as_deref());
    ls.args(["session", "ls", "--json"]);
    if let Ok(raw) = run_rex_stdout(ls, "session ls") {
        if let Ok(sessions) = crate::integrations::rex::parse_session_list(&raw) {
            let mut matched = sessions
                .into_iter()
                .filter(|s| s.label.eq_ignore_ascii_case(&label));
            if let Some(first) = matched.next() {
                if matched.next().is_none() {
                    return HandoffTarget::NewWindowInSession {
                        server: candidate_server,
                        session_id: first.session_id,
                    };
                }
            }
        }
    }

    HandoffTarget::NewSession {
        server: candidate_server,
        label,
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn try_launch_in_rex(
    req: &HandoffExecutionRequest,
    cwd: &Path,
    parent_terminal: Option<&str>,
    record: &LaunchRecord,
) -> Result<Option<HandoffLaunched>> {
    let (candidate_block, candidate_server) = resolve_rex_context(
        req.rex_block.as_deref(),
        req.rex_server.as_deref(),
        req.agent_pid,
    );
    let configured = crate::config::AppConfig::load_without_secrets()
        .agent_tasks
        .terminal;
    if !should_prefer_rex(candidate_block.is_some(), parent_terminal, configured) {
        return Ok(None);
    }
    let Some(rex_bin) = resolve_rex_bin() else {
        return Ok(None);
    };
    let target = resolve_rex_handoff_target(&rex_bin, cwd, candidate_block, candidate_server);
    let same_tab = target.is_same_tab();
    let command_argv = vec![
        record.askhuman_executable.clone(),
        "__agent-launch".into(),
        record.id.clone(),
    ];
    let plan = build_rex_launch_plan(target, cwd, "Handoff", &command_argv)?;
    let mut proc = rex_cmd(&rex_bin, plan.target.server());
    proc.args(&plan.args);
    let out = run_rex_stdout(proc, plan.action)?;
    let created = crate::integrations::rex::parse_created_target(&out);
    let session_id = match &plan.target {
        HandoffTarget::SameTab { session_id, .. }
        | HandoffTarget::NewWindowInSession { session_id, .. } => session_id.clone(),
        HandoffTarget::NewSession { .. } => created
            .session_id
            .context("rex session new succeeded without returning session_id")?,
    };
    let detail = created.block_id.or(created.window_id).unwrap_or(session_id);
    Ok(Some(HandoffLaunched {
        terminal: "Rex".into(),
        detail: Some(detail),
        same_tab,
    }))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn try_launch_in_rex(
    req: &HandoffExecutionRequest,
    _cwd: &Path,
    parent_terminal: Option<&str>,
    record: &LaunchRecord,
) -> Result<Option<HandoffLaunched>> {
    let _ = (req, parent_terminal, record);
    Ok(None)
}

fn cleanup_failed_launch(record_id: &str, prompt_file: Option<&Path>) {
    agent_launch::discard_record(record_id);
    if let Some(path) = prompt_file {
        let _ = std::fs::remove_file(path);
    }
}

/// Launch the follow-up handoff session in Rex when appropriate, or fall back to the platform's
/// native terminal launcher across macOS, Linux, and Windows.
pub(crate) fn launch_handoff(req: HandoffExecutionRequest) -> Result<HandoffLaunched> {
    let cwd = std::fs::canonicalize(&req.cwd).unwrap_or_else(|_| req.cwd.clone());
    if !cwd.is_dir() {
        return Err(anyhow!(
            "handoff workspace is not a directory: {}",
            cwd.display()
        ));
    }

    let prompt = req
        .handoff
        .prompt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let cmd = req
        .handoff
        .cmd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut prompt_file: Option<PathBuf> = None;
    let record = if let Some(raw_cmd) = cmd {
        if let Some(text) = prompt {
            prompt_file = Some(write_handoff_prompt_file(
                &crate::paths::config_dir().join("handoff"),
                &req.request_id,
                text,
            )?);
        }
        match agent_launch::create_handoff_command_record(
            &req.request_id,
            &cwd,
            req.agent_kind,
            raw_cmd,
            prompt_file.as_deref(),
        ) {
            Ok(record) => record,
            Err(err) => {
                if let Some(path) = prompt_file.as_deref() {
                    let _ = std::fs::remove_file(path);
                }
                return Err(err);
            }
        }
    } else if let Some(text) = prompt {
        let kind = req.agent_kind.ok_or_else(|| {
            anyhow!("handoff_prompt without handoff_cmd requires a known calling agent")
        })?;
        agent_launch::create_record_with_workspace_trust(
            agent_launch::LaunchSource {
                channel: agent_launch::HANDOFF_SOURCE_CHANNEL.into(),
                target: req.request_id.clone(),
            },
            &cwd,
            kind,
            agent_launch::LaunchPermission::AgentDefault,
            text,
            &[],
            &[],
            &crate::agents::model_catalog::ModelChoice::default(),
            false,
            false,
        )?
    } else {
        return Err(anyhow!("handoff payload is empty"));
    };

    let parent_terminal = req
        .agent_pid
        .and_then(crate::agents::detect::terminal_kind)
        .map(str::to_owned);

    match try_launch_in_rex(&req, &cwd, parent_terminal.as_deref(), &record) {
        Ok(Some(launched)) => return Ok(launched),
        Ok(None) => {}
        Err(err) => {
            cleanup_failed_launch(&record.id, prompt_file.as_deref());
            return Err(err);
        }
    }

    let placement_req = crate::integrations::terminal_placement::SpawnPlacementRequest {
        parent_pid: req.agent_pid,
        parent_terminal: parent_terminal.filter(|k| k != "rex"),
        mode: crate::config::RexPlacementMode::Split,
        keep_open: false,
        label: Some("Handoff".into()),
    };
    match crate::integrations::terminal_placement::open_spawn_terminal(&record, &placement_req) {
        Ok(placement) => {
            let same_tab = placement.placement_label.contains("· split")
                || placement.placement_label.contains("· tab");
            Ok(HandoffLaunched {
                terminal: placement.placement_label,
                detail: None,
                same_tab,
            })
        }
        Err(err) => {
            cleanup_failed_launch(&record.id, prompt_file.as_deref());
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_prefer_rex_routing_matrix() {
        assert!(should_prefer_rex(true, None, AgentTaskTerminal::System));
        assert!(should_prefer_rex(
            false,
            Some("rex"),
            AgentTaskTerminal::System
        ));
        assert!(should_prefer_rex(
            false,
            Some("tmux"),
            AgentTaskTerminal::Rex
        ));
        assert!(should_prefer_rex(false, None, AgentTaskTerminal::Rex));

        assert!(!should_prefer_rex(
            false,
            Some("tmux"),
            AgentTaskTerminal::System
        ));
        assert!(!should_prefer_rex(
            false,
            Some("apple-terminal"),
            AgentTaskTerminal::System
        ));
        assert!(!should_prefer_rex(
            false,
            Some("iterm2"),
            AgentTaskTerminal::System
        ));
        assert!(!should_prefer_rex(false, None, AgentTaskTerminal::System));
    }

    #[test]
    fn display_target_formats_terminal_with_optional_detail() {
        assert_eq!(
            HandoffLaunched {
                terminal: "Rex".into(),
                detail: Some("block:b1".into()),
                same_tab: true,
            }
            .display_target(),
            "Rex (block:b1)"
        );
        assert_eq!(
            HandoffLaunched {
                terminal: "Rex".into(),
                detail: Some("   ".into()),
                same_tab: false,
            }
            .display_target(),
            "Rex"
        );
        assert_eq!(
            HandoffLaunched {
                terminal: "Terminal.app · tab".into(),
                detail: None,
                same_tab: true,
            }
            .display_target(),
            "Terminal.app · tab"
        );
        assert_eq!(
            HandoffLaunched {
                terminal: "tmux · split".into(),
                detail: None,
                same_tab: true,
            }
            .display_target(),
            "tmux · split"
        );
        assert_eq!(
            HandoffLaunched {
                terminal: "Windows Terminal".into(),
                detail: None,
                same_tab: false,
            }
            .display_target(),
            "Windows Terminal"
        );
    }

    #[test]
    fn handoff_launched_i18n_is_terminal_agnostic() {
        for lang in [crate::i18n::Lang::En, crate::i18n::Lang::Zh] {
            let text = crate::i18n::tr(lang, "whatsNext.handoffLaunched");
            assert!(text.contains("{target}"), "missing placeholder in {text}");
            assert!(!text.contains("Rex"), "unexpected Rex coupling in {text}");
        }
    }

    #[test]
    fn same_tab_plan_uses_rex_split_with_anchor_window_and_block() {
        let cmd = vec![
            "/usr/bin/AskHuman".into(),
            "__agent-launch".into(),
            "launch-1".into(),
        ];
        let plan = build_rex_launch_plan(
            HandoffTarget::SameTab {
                server: Some("unix:///run/user/1000/rex/server.sock".into()),
                session_id: "session:s1".into(),
                window_id: Some("window:w1".into()),
                anchor_block_id: "block:b1".into(),
            },
            Path::new("/tmp/repo"),
            "Handoff",
            &cmd,
        )
        .unwrap();
        assert_eq!(plan.action, "split");
        assert!(plan.target.is_same_tab());
        assert_eq!(
            plan.args,
            vec![
                "split",
                "-s",
                "session:s1",
                "-w",
                "window:w1",
                "-b",
                "block:b1",
                "--split=right",
                "--cwd",
                "/tmp/repo",
                "--interactive",
                "--keep-open",
                "--focus=true",
                "--json",
                "--",
                "/usr/bin/AskHuman",
                "__agent-launch",
                "launch-1",
            ]
        );
        assert!(!plan.args.iter().any(|a| a == "--env"));
    }

    #[test]
    fn fallback_plans_build_window_new_and_session_new_without_env() {
        let cmd = vec![
            "/usr/bin/AskHuman".into(),
            "__agent-launch".into(),
            "launch-2".into(),
        ];
        let win = build_rex_launch_plan(
            HandoffTarget::NewWindowInSession {
                server: None,
                session_id: "session:s2".into(),
            },
            Path::new("/tmp/app"),
            "Handoff",
            &cmd,
        )
        .unwrap();
        assert_eq!(win.action, "window new");
        assert_eq!(
            &win.args[..5],
            &["window", "new", "-s", "session:s2", "Handoff"]
        );
        assert!(!win.target.is_same_tab());
        assert!(!win.args.iter().any(|a| a == "--env"));

        let sess = build_rex_launch_plan(
            HandoffTarget::NewSession {
                server: None,
                label: "app".into(),
            },
            Path::new("/tmp/app"),
            "Handoff",
            &cmd,
        )
        .unwrap();
        assert_eq!(sess.action, "session new");
        assert_eq!(&sess.args[..3], &["session", "new", "app"]);
        assert!(!sess.args.iter().any(|a| a == "--env"));
    }

    #[test]
    fn write_handoff_prompt_file_creates_private_file() {
        let dir = tempfile::tempdir().unwrap();
        let handoff_dir = dir.path().join("handoff");
        let path = write_handoff_prompt_file(&handoff_dir, "req/123", "Resume phase 2").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "Resume phase 2");
        assert!(!path.file_name().unwrap().to_string_lossy().contains('/'));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = std::fs::metadata(&handoff_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            let file_mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }
    }
}
