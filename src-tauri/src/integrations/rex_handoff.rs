//! Launch a clean follow-up session inside Rex when the human chooses "Approve & Hand Off" on a
//! `whats_next` card.
//!
//! When the calling session's `REX_BLOCK` can be resolved via `rex block inspect`, the new session
//! is opened as a split inside the same Rex tab (`rex split -s <session> -w <window> -b <block>`).
//! Otherwise it falls back to a new window in a matching session or a new session.
//!
//! Prompts are never passed via `rex --env` (which Rex persists with the terminal metadata). When
//! `handoff_cmd` is provided alongside `handoff_prompt`, the prompt is written to a private `0600`
//! file and exported to the command solely as `ASKHUMAN_HANDOFF_PROMPT_FILE`.

use crate::agents::AgentKind;
use crate::models::WhatsNextHandoff;
use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};

/// Where Rex should place the new handoff terminal block.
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

impl HandoffTarget {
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HandoffLaunchPlan {
    pub action: &'static str,
    pub target: HandoffTarget,
    pub args: Vec<String>,
}

/// Build the `rex` CLI argument vector (excluding the `rex` binary name and any `-S` server flag).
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

/// Build the argv executed inside the new Rex block.
///
/// - When `cmd` is `None`, launches via an AskHuman one-time launch record (`__agent-launch`).
/// - When `cmd` is `Some(c)` and `prompt_file` is `None`, executes `/bin/sh -c <c>`.
/// - When `cmd` is `Some(c)` and `prompt_file` is `Some(p)`, exports
///   `ASKHUMAN_HANDOFF_PROMPT_FILE` via positional shell arguments so neither `c` nor `p` is ever
///   interpolated into a shell string or persisted in `rex --env`.
pub(crate) fn build_handoff_command_argv(
    cmd: Option<&str>,
    prompt_file: Option<&Path>,
    agent_launch_argv: Option<(&str, &str)>,
) -> Result<Vec<String>> {
    if let Some(raw_cmd) = cmd.map(str::trim).filter(|s| !s.is_empty()) {
        if raw_cmd.contains('\0') {
            return Err(anyhow!("handoff_cmd contains unsupported NUL byte"));
        }
        return match prompt_file {
            Some(path) => Ok(vec![
                "/bin/sh".into(),
                "-c".into(),
                "export ASKHUMAN_HANDOFF_PROMPT_FILE=\"$1\"; exec /bin/sh -c \"$2\"".into(),
                "askhuman-handoff".into(),
                path.to_string_lossy().into_owned(),
                raw_cmd.to_string(),
            ]),
            None => Ok(vec!["/bin/sh".into(), "-c".into(), raw_cmd.to_string()]),
        };
    }
    if let Some((exe, record_id)) = agent_launch_argv {
        return Ok(vec![
            exe.to_string(),
            "__agent-launch".into(),
            record_id.to_string(),
        ]);
    }
    Err(anyhow!(
        "handoff requires either handoff_cmd or a supported agent_kind with handoff_prompt"
    ))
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
    pub session_id: String,
    pub window_id: Option<String>,
    pub block_id: Option<String>,
    pub same_tab: bool,
}

impl HandoffLaunched {
    pub(crate) fn display_target(&self) -> &str {
        self.block_id
            .as_deref()
            .or(self.window_id.as_deref())
            .unwrap_or(&self.session_id)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn resolve_rex_bin() -> Result<PathBuf> {
    if let Some(found) = crate::integrations::rex::resolve_binary() {
        return Ok(found);
    }
    Err(anyhow!("Rex CLI is unavailable"))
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
fn resolve_handoff_target(
    rex_bin: &Path,
    cwd: &Path,
    rex_block: Option<&str>,
    rex_server: Option<&str>,
    agent_pid: Option<u32>,
) -> HandoffTarget {
    use crate::integrations::terminal_focus::{parse_rex_block_inspect, validate_rex_arg};

    let (candidate_block, candidate_server) = match rex_block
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
    };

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

/// Launch the follow-up handoff session inside Rex.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn launch_handoff(req: HandoffExecutionRequest) -> Result<HandoffLaunched> {
    let rex_bin = resolve_rex_bin()?;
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

    let command_argv = if cmd.is_some() {
        let prompt_file = match prompt {
            Some(text) => Some(write_handoff_prompt_file(
                &crate::paths::config_dir().join("handoff"),
                &req.request_id,
                text,
            )?),
            None => None,
        };
        build_handoff_command_argv(cmd, prompt_file.as_deref(), None)?
    } else if let Some(text) = prompt {
        let kind = req.agent_kind.ok_or_else(|| {
            anyhow!("handoff_prompt without handoff_cmd requires a known calling agent")
        })?;
        let record = crate::integrations::agent_launch::create_record_with_workspace_trust(
            crate::integrations::agent_launch::LaunchSource {
                channel: "whats_next_handoff".into(),
                target: req.request_id.clone(),
            },
            &cwd,
            kind,
            crate::integrations::agent_launch::LaunchPermission::AgentDefault,
            text,
            &[],
            &[],
            &crate::agents::model_catalog::ModelChoice::default(),
            false,
            false,
        )?;
        build_handoff_command_argv(None, None, Some((&record.askhuman_executable, &record.id)))?
    } else {
        return Err(anyhow!("handoff payload is empty"));
    };

    let target = resolve_handoff_target(
        &rex_bin,
        &cwd,
        req.rex_block.as_deref(),
        req.rex_server.as_deref(),
        req.agent_pid,
    );
    let same_tab = target.is_same_tab();
    let plan = build_rex_launch_plan(target, &cwd, "Handoff", &command_argv)?;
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
    Ok(HandoffLaunched {
        session_id,
        window_id: created.window_id,
        block_id: created.block_id,
        same_tab,
    })
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn launch_handoff(_req: HandoffExecutionRequest) -> Result<HandoffLaunched> {
    Err(anyhow!(
        "Rex handoff launch is only supported on macOS and Linux"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_tab_plan_uses_rex_split_with_anchor_window_and_block() {
        let cmd = vec!["/bin/sh".into(), "-c".into(), "echo next".into()];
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
                "/bin/sh",
                "-c",
                "echo next",
            ]
        );
    }

    #[test]
    fn fallback_plans_build_window_new_and_session_new() {
        let cmd = vec!["/bin/sh".into(), "-c".into(), "claude".into()];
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
    fn build_command_argv_handles_all_three_modes_without_env_flag() {
        let launch_only =
            build_handoff_command_argv(None, None, Some(("/usr/bin/AskHuman", "launch-1")))
                .unwrap();
        assert_eq!(
            launch_only,
            vec!["/usr/bin/AskHuman", "__agent-launch", "launch-1"]
        );

        let cmd_only = build_handoff_command_argv(Some("codex exec 'hi'"), None, None).unwrap();
        assert_eq!(cmd_only, vec!["/bin/sh", "-c", "codex exec 'hi'"]);

        let cmd_with_prompt = build_handoff_command_argv(
            Some("cat \"$ASKHUMAN_HANDOFF_PROMPT_FILE\""),
            Some(Path::new("/tmp/h/p'q.md")),
            None,
        )
        .unwrap();
        assert_eq!(cmd_with_prompt[0], "/bin/sh");
        assert_eq!(cmd_with_prompt[1], "-c");
        assert_eq!(cmd_with_prompt[3], "askhuman-handoff");
        assert_eq!(cmd_with_prompt[4], "/tmp/h/p'q.md");
        assert_eq!(cmd_with_prompt[5], "cat \"$ASKHUMAN_HANDOFF_PROMPT_FILE\"");
    }

    #[test]
    fn build_command_argv_rejects_empty_and_nul() {
        assert!(build_handoff_command_argv(None, None, None).is_err());
        assert!(build_handoff_command_argv(Some("   "), None, None).is_err());
        assert!(build_handoff_command_argv(Some("echo\0bad"), None, None).is_err());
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
