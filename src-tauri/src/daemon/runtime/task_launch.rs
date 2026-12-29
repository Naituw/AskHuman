//! Starting an Agent task on this Mac, shared by every surface that can ask for one: IM `/new`
//! and the iOS app. A surface collects the choices, words the outcome in its own way and, for the
//! terminal path, says what to remember about the launch before the window opens.

use super::*;
use crate::agents::model_catalog::ModelChoice;
use crate::agents::skill_catalog::{
    compose_task_prompt, compose_terminal_task, derive_clean_title, SkillEntry,
};
use crate::codex_desktop::LaunchTarget;
use crate::integrations::agent_launch::{self, LaunchPermission, LaunchRecord, LaunchSource};
use crate::integrations::agent_start;
use crate::integrations::workspace_trust::{self, StandaloneTrustAction, TrustAssessment};
use crate::todos::TodoEntry;
use std::path::Path;

/// Why creating a task is not possible right now. Each surface words it itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TaskBlock {
    /// "Allow creating Agent tasks from phone or IM" is off in Settings.
    Disabled,
    /// The daemon is not kept alive by its login item, so a new terminal could not be driven.
    NotReady,
    /// No terminal, desktop app or connected host can accept a task.
    NoTerminal,
}

/// The gate in front of every task flow, in the order the settings page explains them.
pub(super) fn task_gate(
    enabled: bool,
    keepalive_ready: bool,
    has_launcher: impl FnOnce() -> bool,
) -> Result<(), TaskBlock> {
    if !enabled {
        return Err(TaskBlock::Disabled);
    }
    if !keepalive_ready {
        return Err(TaskBlock::NotReady);
    }
    if !has_launcher() {
        return Err(TaskBlock::NoTerminal);
    }
    Ok(())
}

pub(super) async fn task_gate_now(config: &AppConfig) -> Result<(), TaskBlock> {
    task_gate_for(config, agent_start::has_launcher).await
}

/// Forks require a terminal. Both kinds of task use the same permission and persistence checks.
/// Login item and cold launch probes can run external programs.
pub(super) async fn task_gate_for(
    config: &AppConfig,
    has_launcher: fn(crate::config::AgentTaskTerminal) -> bool,
) -> Result<(), TaskBlock> {
    let enabled = config.agent_tasks.enabled;
    let keepalive =
        config.general.daemon_lifecycle == crate::config::DaemonLifecycleMode::KeepAlive;
    let terminal = config.agent_tasks.terminal;
    tokio::task::spawn_blocking(move || {
        let keepalive_ready =
            enabled && keepalive && crate::integrations::login_item::daemon_persistence_ready();
        task_gate(enabled, keepalive_ready, || has_launcher(terminal))
    })
    .await
    .map_err(|_| TaskBlock::NotReady)?
}

/// IM and iOS pick from the launch workspace's own queue. Send its link and the user's supplement.
pub(super) fn resolve_task_body(
    lang: crate::i18n::Lang,
    todo: Option<&TodoEntry>,
    input: Option<&str>,
    has_skills: bool,
) -> Result<String, String> {
    let input = input.unwrap_or_default().trim();
    let task = match todo {
        Some(todo) => {
            let mut task = crate::todo_refs::assignment(lang, &todo.text, &todo.id);
            if !input.is_empty() {
                task.push_str("\n\n");
                task.push_str(input);
            }
            task
        }
        None => input.to_string(),
    };
    agent_launch::validate_task_body(&task, has_skills)?;
    Ok(task)
}

/// Everything a launch needs once the user decided.
pub(super) struct TaskSpec {
    /// Additional trusted local files, such as task-scoped iOS uploads.
    pub files: Vec<String>,
    /// Who asked (`LaunchSource::channel`): an IM channel id or `ios`.
    pub channel: String,
    /// Where the asker lives (`LaunchSource::target`): the IM user or the phone id.
    pub source_target: String,
    pub workspace: String,
    pub kind: AgentKind,
    pub permission: LaunchPermission,
    pub target: Option<LaunchTarget>,
    pub task: String,
    pub skills: Vec<SkillEntry>,
    /// The model and effort picked for the task; the default leaves both to the Agent. Callers
    /// pass values already matched against the Agent's catalog.
    pub choice: ModelChoice,
    /// The user allowed Cursor's Max mode for this task. Only a surface that asked for it says
    /// `true`; everything else keeps Max off (docs/specs/cursor-max-control.md).
    pub allow_max: bool,
}

/// Where the task went.
pub(super) enum Started {
    /// A new terminal window was opened.
    Terminal,
    /// The Codex App or Cursor's Agents window accepted it; the value is the app's answer
    /// (carries `sessionId`).
    Desktop(serde_json::Value),
}

pub(super) enum StartError {
    WorkspaceTrustDeclined,
    /// Nothing was started, or the Codex App refused; the text is meant for the user as it is.
    Message(String),
    /// The terminal could not be opened.
    Terminal(anyhow::Error),
    /// A Cursor model that cannot run without Max, and Max was not allowed: nothing was started.
    MaxRequired(agent_launch::MaxRequired),
}

/// What IM tells the user when a Cursor task is refused for needing Max.
pub(super) fn max_required_text(
    required: &agent_launch::MaxRequired,
    lang: crate::i18n::Lang,
) -> String {
    required.guidance(lang)
}

/// What a task in Cursor's Agents window needs.
struct CursorDesktopTask {
    workspace: String,
    /// The task with its attachments named in it, as the terminal path words them.
    text: String,
    permission: &'static str,
    id: String,
    model: Option<String>,
    title: Option<String>,
    allow_max: bool,
}

/// Creates the task in Cursor's Agents window. A model that cannot run without Max is refused
/// here with the same typed reason as the terminal path, before Cursor is contacted; the
/// daemon's own plan repeats the check and stays the authority.
async fn start_cursor_desktop(task: CursorDesktopTask) -> Result<serde_json::Value, StartError> {
    let CursorDesktopTask {
        workspace,
        text,
        permission,
        id,
        model,
        title,
        allow_max,
    } = task;
    let planned = {
        let model = model.clone();
        tokio::task::spawn_blocking(move || {
            crate::cursor_desktop::plan(model.as_deref(), allow_max)
        })
        .await
    };
    match planned {
        Ok(Err(crate::cursor_desktop::PlanError::MaxRequired(required))) => {
            return Err(StartError::MaxRequired(required));
        }
        Ok(Err(error)) => return Err(StartError::Message(error.to_string())),
        Ok(Ok(_)) | Err(_) => {}
    }
    crate::cursor_desktop::execute(crate::cursor_desktop::Operation::Create {
        cwd: workspace,
        text,
        permission: permission.into(),
        id,
        model,
        allow_max,
        title,
        dry_run: false,
    })
    .await
    .map_err(StartError::Message)
}

/// What a task in the Antigravity App needs.
struct AntigravityDesktopTask {
    workspace: String,
    /// The task with its attachments named in it, as the terminal path words them.
    text: String,
    permission: &'static str,
    id: String,
    model: Option<String>,
    title: Option<String>,
}

/// Creates the task in the Antigravity App through the folder's sidecar. The answer carries the
/// conversation id as `sessionId`, so the asker can be paired with it at once.
async fn start_antigravity_desktop(
    task: AntigravityDesktopTask,
) -> Result<serde_json::Value, StartError> {
    crate::antigravity_desktop::execute(crate::antigravity_desktop::Operation::Create(
        crate::antigravity_desktop::CreateRequest {
            cwd: task.workspace,
            text: task.text,
            permission: task.permission.into(),
            id: task.id,
            model: task.model,
            title: task.title,
            dry_run: false,
        },
    ))
    .await
    .map_err(StartError::Message)
}

/// What a task on a DeepSeek Harness host that is already running needs.
struct DshHostTask {
    workspace: String,
    /// The task with its attachments named in it, as the terminal path words them.
    text: String,
    /// `agent-default` or `yolo`.
    permission: &'static str,
    id: String,
    choice: ModelChoice,
    title: Option<String>,
}

/// Creates the task on a running host. The answer carries the session id as `sessionId` and the
/// host's process as `hostPid`, so the asker can be paired with the session at once.
async fn start_dsh_host(task: DshHostTask) -> Result<serde_json::Value, StartError> {
    start_dsh_host_with(crate::dsh_host::manager(), task).await
}

async fn start_dsh_host_with(
    manager: &crate::dsh_host::Manager,
    task: DshHostTask,
) -> Result<serde_json::Value, StartError> {
    let created = crate::dsh_host::create(
        manager,
        crate::dsh_host::NewTask {
            operation_id: task.id,
            directory: task.workspace,
            prompt: task.text,
            title: task.title,
            model: task.choice.model,
            reasoning_effort: task.choice.effort,
            permission: (task.permission == "yolo")
                .then(|| crate::dsh_host::YOLO_PRESET.to_string()),
        },
    )
    .await
    .map_err(StartError::Message)?;
    Ok(serde_json::json!({
        "sessionId": created.session_id,
        "hostPid": created.host_pid,
    }))
}

/// Registers a session a DeepSeek Harness host just created, under its own id and the host's
/// process, so a watch can start before the first hook arrives and a message finds the host that
/// holds it; the hooks then find the record and carry on from it.
///
/// A session that is already tracked is left alone. The host's own reports can get here before
/// the answer to the create command does, and a retried create is answered with the session the
/// first one made: starting a turn on a record that has already moved on would leave it working
/// with nothing left to end the turn.
pub(super) fn register_dsh_session(
    state: &Arc<ServerState>,
    session_id: &str,
    workspace: &str,
    host_pid: Option<u32>,
) {
    if state.agents.knows_session(AgentKind::Dsh, session_id) {
        return;
    }
    if state.agents.apply_event(
        AgentKind::Dsh,
        LifecycleEvent::TurnStart,
        session_id,
        host_pid,
        Some(workspace.to_string()),
        0,
    ) {
        state.agents.persist();
        broadcast_agents_state(state);
    }
}

/// Registers a conversation the Antigravity App just created, under its own id, so a watch can
/// start before the first hook arrives; the hooks then find the record and carry on from it.
pub(super) fn register_app_session(state: &Arc<ServerState>, session_id: &str, workspace: &str) {
    if state
        .agents
        .knows_session(AgentKind::Antigravity, session_id)
    {
        return;
    }
    if state.agents.apply_event(
        AgentKind::Antigravity,
        LifecycleEvent::TurnStart,
        session_id,
        None,
        Some(workspace.to_string()),
        0,
    ) {
        state.agents.persist();
        broadcast_agents_state(state);
    }
}

/// How long a task the App created may stay silent before its asker is told.
const NO_HOOK_WARNING: Duration = Duration::from_secs(60);

/// Tells `channel` when the conversation the Antigravity App created has not reported through
/// AskHuman's hooks within a minute: the task keeps running, but watching it, confirming its stop
/// and answering it need the hooks, which means the plugin did not take effect in that
/// conversation (docs/specs/im-agent-task-launch.md D22).
pub(super) fn warn_when_unobserved(
    state: &Arc<ServerState>,
    session_id: &str,
    channel: &str,
    config: &AppConfig,
    lang: crate::i18n::Lang,
) {
    let state = state.clone();
    let config = config.clone();
    let session_id = session_id.to_string();
    let channel = channel.to_string();
    tokio::spawn(async move {
        tokio::time::sleep(NO_HOOK_WARNING).await;
        if state
            .agents
            .has_transcript(AgentKind::Antigravity, &session_id)
        {
            return;
        }
        let text = match lang {
            crate::i18n::Lang::Zh => "任务已在 Antigravity 创建，但 60 秒内没有收到该会话的 hook，无法实时关注进度；任务不会被终止。请确认 AskHuman 插件在 Antigravity 中已启用。",
            crate::i18n::Lang::En => "The task was created in Antigravity, but no hook from that conversation arrived within 60 seconds, so its progress cannot be watched live. The task was not stopped. Check that the AskHuman plugin is enabled in Antigravity.",
        };
        let _ = reply_channel_text(&channel, &config, text).await;
    });
}

/// Starts the task. `on_pending` runs for a terminal launch right before the window opens, with
/// the record the Agent's first session event will be matched against; when the window cannot be
/// opened the registration is dropped again.
pub(super) async fn start_task(
    state: &Arc<ServerState>,
    spec: TaskSpec,
    on_pending: impl FnOnce(&LaunchRecord),
) -> Result<Started, StartError> {
    start_task_with_title(state, spec, None, on_pending).await
}

pub(super) struct CollabSpawn {
    pub approve_workspace: bool,
    pub agent: AgentKind,
    pub task: String,
    pub cwd: String,
    pub title: Option<String>,
    pub choice: ModelChoice,
    pub permission: crate::agents::collab::SpawnPermission,
    pub parent_id: Option<String>,
    pub label: Option<String>,
    pub request: crate::integrations::terminal_placement::SpawnPlacementRequest,
    pub lang: crate::i18n::Lang,
}

pub(super) struct SpawnStarted {
    pub route: &'static str,
    pub session_id: Option<String>,
    pub launch_id: Option<String>,
    pub placement_label: String,
    pub terminal: Option<String>,
    pub keep_open: bool,
    pub process_ownership: Option<crate::agents::registry::LaunchProcessOwnership>,
    pub rex: Option<crate::agents::registry::OwnedRexBlock>,
    #[cfg(target_os = "macos")]
    pub dock_update: Option<crate::integrations::terminal_placement::RexDockSpawnUpdate>,
}

pub(super) struct PreparedSpawn {
    pub spawn: CollabSpawn,
    pub record: Option<LaunchRecord>,
}

pub(super) struct WindowPlacement {
    #[cfg(target_os = "macos")]
    pub window: crate::integrations::terminal_placement::ParentRexWindow,
    #[cfg(target_os = "macos")]
    pub persisted: Vec<String>,
    #[cfg(target_os = "macos")]
    pub dock_block_id: Option<String>,
    #[cfg(target_os = "macos")]
    pub active_detail_block_id: Option<String>,
    #[cfg(target_os = "macos")]
    pub detail_open: bool,
    #[cfg(target_os = "macos")]
    pub _guard: tokio::sync::OwnedMutexGuard<()>,
}

/// Resolve the launch and reject deterministic errors before pressure can close a child.
pub(super) async fn prepare_collab_spawn(spawn: CollabSpawn) -> Result<PreparedSpawn, String> {
    tokio::task::spawn_blocking(move || {
        let agent = spawn.agent;
        let colocate = crate::integrations::terminal_placement::parent_supports_colocation(
            spawn.request.parent_terminal.as_deref(),
        );
        let item = agent_launch::readiness(agent);
        let target = if colocate && item.launch_supported && item.ready {
            Some(LaunchTarget::Terminal)
        } else {
            agent_start::route(&item, &agent_start::LaunchStatuses::read())
        }
        .ok_or("agentNotReady")?;
        let record = if target == LaunchTarget::Terminal {
            let source = LaunchSource {
                channel: "collab".into(),
                target: spawn
                    .parent_id
                    .clone()
                    .unwrap_or_else(|| "cli-script".into()),
            };
            let mut record = agent_launch::create_spawn_record(
                source,
                Path::new(&spawn.cwd),
                agent,
                spawn.permission,
                &spawn.task,
                &spawn.choice,
            )
            .map_err(|e| e.to_string())?;
            record.approve_workspace = spawn.approve_workspace;
            Some(record)
        } else {
            if agent == AgentKind::Cursor {
                crate::cursor_desktop::plan(spawn.choice.model.as_deref(), false).map_err(|e| {
                    match e {
                        crate::cursor_desktop::PlanError::MaxRequired(required) => {
                            max_required_text(&required, spawn.lang)
                        }
                        other => other.to_string(),
                    }
                })?;
            }
            None
        };
        Ok(PreparedSpawn { spawn, record })
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(super) async fn start_collab_spawn(
    state: &Arc<ServerState>,
    prepared: PreparedSpawn,
    key: &mut String,
    window: Option<&WindowPlacement>,
) -> Result<SpawnStarted, String> {
    use crate::agents::collab::SpawnPermission;
    use crate::integrations::terminal_placement::open_spawn_terminal;
    let PreparedSpawn { spawn, record } = prepared;
    let CollabSpawn {
        agent,
        task,
        cwd,
        title,
        choice,
        permission,
        parent_id,
        label,
        request,
        lang,
        ..
    } = spawn;
    let keep_open = request.keep_open;
    let Some(mut record) = record else {
        let channel = "collab".to_string();
        let source_target = parent_id.unwrap_or_else(|| "cli-script".into());
        let spec = TaskSpec {
            files: vec![],
            channel,
            source_target,
            workspace: cwd.clone(),
            kind: agent,
            permission: if permission == SpawnPermission::Yolo {
                LaunchPermission::Yolo
            } else {
                LaunchPermission::AgentDefault
            },
            target: Some(LaunchTarget::Desktop),
            task,
            skills: vec![],
            choice,
            allow_max: false,
        };
        let Started::Desktop(answer) = start_task_with_title(state, spec, title, |_| {})
            .await
            .map_err(|e| match e {
                StartError::Message(s) => s,
                StartError::WorkspaceTrustDeclined => "workspaceTrustDeclined".into(),
                StartError::Terminal(e) => e.to_string(),
                StartError::MaxRequired(r) => max_required_text(&r, lang),
            })?
        else {
            unreachable!()
        };
        let sid = answer["sessionId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("missingSessionId")?;
        if !state.agents.knows_session(agent, sid) {
            state.agents.upsert_working(agent, sid, None, Some(cwd));
        }
        return Ok(SpawnStarted {
            route: "desktop",
            session_id: Some(sid.into()),
            launch_id: None,
            placement_label: "Desktop / Host".into(),
            terminal: None,
            keep_open,
            process_ownership: None,
            rex: None,
            #[cfg(target_os = "macos")]
            dock_update: None,
        });
    };
    if let Some(id) = parent_id {
        record
            .launch_env
            .insert("ASKHUMAN_PARENT_SESSION_ID".into(), id);
    }
    if let Some(label) = label {
        record.launch_env.insert("ASKHUMAN_SUB_LABEL".into(), label);
    }
    record.keep_open_on_error = !request.keep_open;
    state.pending_spawns.lock().unwrap().arm(key, &record.id)?;
    *key = record.id.clone();
    // create_spawn_record prepares the token. write_spawn_record saves it before opening
    // the terminal and strips it for direct exec and DSH.
    let has_wrapper = record.keep_open_on_error && agent != AgentKind::Dsh && cfg!(unix);
    let process_ownership =
        (agent != AgentKind::Dsh).then(|| crate::agents::registry::LaunchProcessOwnership {
            launch_id: record.id.clone(),
            has_wrapper,
            ctrl_socket_path: record.ctrl_socket_path.clone().filter(|_| has_wrapper),
        });
    #[cfg(target_os = "macos")]
    let window = window.map(|locked| {
        let dock = crate::integrations::terminal_placement::RexAutoContext {
            dock_block_id: locked.dock_block_id.clone(),
            active_detail_block_id: locked.active_detail_block_id.clone(),
            detail_open: locked.detail_open,
        };
        (locked.window.clone(), locked.persisted.clone(), dock)
    });
    #[cfg(not(target_os = "macos"))]
    let _ = window;
    let placed = tokio::task::spawn_blocking(move || {
        #[cfg(target_os = "macos")]
        let placement = match window {
            Some((window, persisted, dock)) => {
                crate::integrations::terminal_placement::open_spawn_terminal_with_dock(
                    &record, &request, &window, &persisted, &dock,
                )
            }
            None => open_spawn_terminal(&record, &request),
        };
        #[cfg(not(target_os = "macos"))]
        let placement = open_spawn_terminal(&record, &request);
        placement.map(|p| (record, p)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r);
    let (record, placement) = placed.inspect_err(|_| {
        if has_wrapper {
            crate::integrations::launch_ctrl::remove_token(key);
        }
        if agent == AgentKind::Dsh {
            crate::dsh_host::unstage(key);
        }
    })?;
    after_terminal_launch(&record);
    let terminal = placement.terminal_kind().map(str::to_owned);
    Ok(SpawnStarted {
        route: "terminal",
        session_id: None,
        launch_id: Some(key.clone()),
        placement_label: placement.placement_label,
        terminal,
        keep_open,
        process_ownership,
        rex: placement.rex,
        #[cfg(target_os = "macos")]
        dock_update: placement.dock_update,
    })
}

fn after_terminal_launch(record: &LaunchRecord) {
    // A launch that must keep Cursor's Max mode off is watched for a short while.
    if let Some(launch) = crate::agents::cursor_max::recheck::launch_of(record) {
        tokio::spawn(crate::agents::cursor_max::recheck::after_launch(launch));
    }
}

// Return a boxed Send future rather than an opaque `async fn` to break the Send-bound cycle
// between inbound IM task creation (`start_task_input_form` -> `start_task`) and IM confirm delivery.
fn resolve_daemon_terminal_workspace_trust<'a>(
    state: &'a Arc<ServerState>,
    kind: AgentKind,
    workspace: &'a str,
    cfg: AppConfig,
    yolo: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<bool, StartError>> + Send + 'a>> {
    Box::pin(async move {
        if !workspace_trust::supports_terminal_trust(kind) {
            return Ok(false);
        }
        let cwd = Path::new(workspace).to_owned();
        let roots = state.workspace_trust_roots_for(kind, &cfg);
        let inherit_worktree_trust = cfg.agent_collaboration.inherit_worktree_trust;
        let (assessment, cwd) = tokio::task::spawn_blocking(move || {
            let assessment = workspace_trust::assess_with_roots(
                kind,
                &cwd,
                inherit_worktree_trust,
                yolo,
                &roots,
            );
            (assessment, cwd)
        })
        .await
        .map_err(|e| StartError::Terminal(e.into()))?;
        match assessment {
            TrustAssessment::NotApplicable | TrustAssessment::AlreadyTrusted => return Ok(false),
            TrustAssessment::InheritableWorktree { .. } | TrustAssessment::YoloCleanDirectory => {}
            TrustAssessment::Untrusted | TrustAssessment::Distrusted => {
                let lang = Lang::resolve(&cfg.general.language);
                let task =
                    crate::client::new_task_trust_confirm(lang, kind, workspace, &assessment);
                let result = super::run_internal_collab_confirm(
                    state,
                    task,
                    None,
                    crate::cli::agents_collab_cmd::RESPONSE_TIMEOUT,
                )
                .await
                .map_err(StartError::Message)?;
                match result.and_then(|r| StandaloneTrustAction::from_action_id(&r.action_id)) {
                    Some(StandaloneTrustAction::TrustAndLaunch) => {}
                    Some(StandaloneTrustAction::LaunchInTerminal) => return Ok(false),
                    Some(StandaloneTrustAction::Cancel) | None => {
                        return Err(StartError::WorkspaceTrustDeclined)
                    }
                }
            }
        }
        let state = Arc::clone(state);
        let outcome = tokio::task::spawn_blocking(move || {
            state.grant_workspace_trust(kind, &cwd, &cfg, &assessment)
        })
        .await
        .map_err(|e| StartError::Terminal(e.into()))?
        .map_err(StartError::Terminal)?;
        Ok(outcome.pass_pi_approve_flag)
    })
}

async fn start_task_with_title(
    state: &Arc<ServerState>,
    spec: TaskSpec,
    title: Option<String>,
    on_pending: impl FnOnce(&LaunchRecord),
) -> Result<Started, StartError> {
    let TaskSpec {
        files,
        channel,
        source_target,
        workspace,
        kind,
        permission,
        target,
        task,
        skills,
        choice,
        allow_max,
    } = spec;
    let source = LaunchSource {
        channel,
        target: source_target,
    };
    let delivery_request_id = uuid::Uuid::new_v4().to_string();
    let target = match target {
        Some(target) => target,
        None => crate::codex_desktop::resolve_launch(kind, Some(&delivery_request_id), None)
            .map_err(StartError::Message)?,
    };

    if target == LaunchTarget::Desktop {
        let permission = match permission {
            LaunchPermission::AgentDefault => "agent-default",
            LaunchPermission::Yolo => "yolo",
        };
        let title = title.or_else(|| derive_clean_title(&task, &skills));
        if kind == AgentKind::Antigravity {
            let answer = start_antigravity_desktop(AntigravityDesktopTask {
                workspace: workspace.clone(),
                text: compose_task_prompt(kind, target, &skills, &task, &files, &[]),
                permission,
                id: delivery_request_id.clone(),
                model: choice.model,
                title,
            })
            .await?;
            if let Some(session_id) = answer["sessionId"].as_str() {
                register_app_session(state, session_id, &workspace);
            }
            return Ok(Started::Desktop(answer));
        }
        if kind == AgentKind::Dsh {
            let answer = start_dsh_host(DshHostTask {
                workspace: workspace.clone(),
                text: compose_task_prompt(kind, target, &skills, &task, &files, &[]),
                permission,
                id: delivery_request_id.clone(),
                choice,
                title,
            })
            .await?;
            if let Some(session_id) = answer["sessionId"].as_str() {
                register_dsh_session(
                    state,
                    session_id,
                    &workspace,
                    answer["hostPid"]
                        .as_u64()
                        .and_then(|pid| u32::try_from(pid).ok()),
                );
            }
            return Ok(Started::Desktop(answer));
        }
        if kind == AgentKind::Cursor {
            let answer = start_cursor_desktop(CursorDesktopTask {
                workspace,
                text: compose_task_prompt(kind, target, &skills, &task, &files, &[]),
                permission,
                id: delivery_request_id.clone(),
                model: choice.model,
                title,
                allow_max,
            })
            .await?;
            return Ok(Started::Desktop(answer));
        }
        let answer = crate::codex_desktop::shared()
            .execute(crate::codex_desktop::Operation::Create {
                cwd: workspace,
                text: compose_task_prompt(kind, target, &skills, &task, &[], &[]),
                files,
                permission: permission.into(),
                id: delivery_request_id.clone(),
                model: choice.model,
                effort: choice.effort,
                speed: choice.speed,
                skills: skills.iter().map(Into::into).collect(),
            })
            .await
            .map_err(StartError::Message)?;
        if let Some(sid) = answer["sessionId"]
            .as_str()
            .filter(|_| answer["transport"] != "queue")
        {
            if let Some(meta) = crate::codex_desktop::shared()
                .session(sid)
                .filter(|session| session.connected)
                .and_then(|session| session.meta)
            {
                state
                    .agents
                    .update_desktop(sid, &meta.title, &meta.cwd, true);
            }
        }
        return Ok(Started::Desktop(answer));
    }

    let workspace =
        std::fs::canonicalize(&workspace).map_err(|e| StartError::Terminal(e.into()))?;
    let yolo = permission == LaunchPermission::Yolo && agent_launch::permission_choice(kind);
    let approve_workspace = resolve_daemon_terminal_workspace_trust(
        state,
        kind,
        workspace
            .to_str()
            .ok_or_else(|| StartError::Message("Workspace path is not valid UTF-8".into()))?,
        state.config_snapshot(),
        yolo,
    )
    .await?;
    let mut delivery = crate::todo_attachments::TodoDelivery {
        files,
        warnings: Vec::new(),
    };
    let prompt = compose_terminal_task(kind, &skills, task, &mut delivery);
    let record = match agent_launch::create_record_with_workspace_trust(
        source,
        &workspace,
        kind,
        permission,
        &prompt,
        &delivery.files,
        &delivery.warnings,
        &choice,
        allow_max,
        approve_workspace,
    ) {
        Ok(record) => record,
        Err(error) => {
            return Err(match error.downcast::<agent_launch::MaxRequired>() {
                Ok(required) => StartError::MaxRequired(required),
                Err(error) => StartError::Terminal(error),
            });
        }
    };
    on_pending(&record);
    match agent_launch::open_terminal(&record) {
        Ok(()) => {
            after_terminal_launch(&record);
            Ok(Started::Terminal)
        }
        Err(error) => {
            if kind == AgentKind::Dsh {
                // The task was written down for the host that was about to start.
                crate::dsh_host::unstage(&record.id);
            }
            state
                .pending_launches
                .lock()
                .unwrap()
                .retain(|item| item.id != record.id);
            Err(StartError::Terminal(error))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trust_config(inherit: bool) -> AppConfig {
        let mut cfg = AppConfig::default();
        cfg.agent_collaboration.inherit_worktree_trust = inherit;
        cfg
    }

    fn linked_worktree(dir: &Path) -> std::path::PathBuf {
        let common = dir.join("main/.git");
        let git = common.join("worktrees/branch");
        let linked = dir.join("linked");
        std::fs::create_dir_all(&git).unwrap();
        std::fs::create_dir(&linked).unwrap();
        std::fs::write(common.join("HEAD"), "ref: refs/heads/main").unwrap();
        std::fs::write(linked.join(".git"), "gitdir: ../main/.git/worktrees/branch").unwrap();
        std::fs::write(git.join("gitdir"), "../../../../linked/.git").unwrap();
        std::fs::write(git.join("commondir"), "../..").unwrap();
        linked.canonicalize().unwrap()
    }

    #[tokio::test]
    async fn linked_worktree_inherits_trust_and_only_pi_needs_approval_flag() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let roots = state.workspace_trust_roots();
        let linked = linked_worktree(dir.path());
        for kind in [AgentKind::Pi, AgentKind::Claude, AgentKind::Codex] {
            workspace_trust::grant_with_roots(kind, &dir.path().join("main"), &roots).unwrap();
            assert!(!workspace_trust::is_trusted_with_roots(
                kind, &linked, &roots
            ));
            let result = resolve_daemon_terminal_workspace_trust(
                &state,
                kind,
                linked.to_str().unwrap(),
                trust_config(true),
                false,
            )
            .await;
            assert!(matches!(result, Ok(flag) if flag == (kind == AgentKind::Pi)));
            assert!(workspace_trust::is_trusted_with_roots(
                kind, &linked, &roots
            ));
        }
    }

    #[tokio::test]
    async fn untrusted_directory_without_confirmation_does_not_write_trust() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let result = resolve_daemon_terminal_workspace_trust(
            &state,
            AgentKind::Claude,
            dir.path().to_str().unwrap(),
            trust_config(true),
            false,
        )
        .await;
        assert!(matches!(result, Err(StartError::WorkspaceTrustDeclined)));
        assert!(!dir.path().join("trust-home").exists());
    }

    #[tokio::test]
    async fn disabled_inheritance_requires_confirmation_even_with_trusted_main() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let roots = state.workspace_trust_roots();
        let linked = linked_worktree(dir.path());
        let kind = AgentKind::Codex;
        workspace_trust::grant_with_roots(kind, &dir.path().join("main"), &roots).unwrap();
        let before = std::fs::read(&roots.codex_config_toml).unwrap();
        let result = resolve_daemon_terminal_workspace_trust(
            &state,
            kind,
            linked.to_str().unwrap(),
            trust_config(false),
            false,
        )
        .await;
        assert!(matches!(result, Err(StartError::WorkspaceTrustDeclined)));
        assert_eq!(std::fs::read(&roots.codex_config_toml).unwrap(), before);
    }

    #[tokio::test]
    async fn yolo_clean_directory_auto_trusts_across_all_supported_agents_including_pi_flag() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let clean = home.join("work/container");
        std::fs::create_dir_all(clean.join("plain-sub")).unwrap();
        std::fs::write(clean.join("BRIEF.md"), "# Task\n").unwrap();
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        let mut state = test_state(dir.path());
        Arc::get_mut(&mut state).unwrap().trust_roots = Some(
            workspace_trust::TrustRoots::under(&dir.path().join("trust-home")).with_home(home),
        );
        let roots = state.workspace_trust_roots();
        let canonical = clean.canonicalize().unwrap();

        for kind in [
            AgentKind::Antigravity,
            AgentKind::Claude,
            AgentKind::Codex,
            AgentKind::Grok,
            AgentKind::Pi,
        ] {
            assert!(!workspace_trust::is_trusted_with_roots(
                kind, &canonical, &roots
            ));
            let result = resolve_daemon_terminal_workspace_trust(
                &state,
                kind,
                canonical.to_str().unwrap(),
                trust_config(true),
                true,
            )
            .await;
            assert!(
                matches!(result, Ok(flag) if flag == (kind == AgentKind::Pi)),
                "YOLO clean directory should auto-trust for {kind:?}"
            );
            assert!(workspace_trust::is_trusted_with_roots(
                kind, &canonical, &roots
            ));
        }
    }

    #[tokio::test]
    async fn yolo_dirty_or_distrusted_directory_still_declines_without_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let dirty = home.join("repo");
        let clean = home.join("distrusted");
        std::fs::create_dir_all(dirty.join(".claude")).unwrap();
        std::fs::create_dir_all(&clean).unwrap();
        let mut state = test_state(dir.path());
        Arc::get_mut(&mut state).unwrap().trust_roots = Some(
            workspace_trust::TrustRoots::under(&dir.path().join("trust-home")).with_home(home),
        );
        let roots = state.workspace_trust_roots();
        let dirty_canon = dirty.canonicalize().unwrap();
        let clean_canon = clean.canonicalize().unwrap();

        let result = resolve_daemon_terminal_workspace_trust(
            &state,
            AgentKind::Claude,
            dirty_canon.to_str().unwrap(),
            trust_config(true),
            true,
        )
        .await;
        assert!(matches!(result, Err(StartError::WorkspaceTrustDeclined)));
        assert!(!roots.claude_json.exists());

        let key = serde_json::to_string(&clean_canon).unwrap();
        let refusal = format!("[projects.{key}]\ntrust_level = 'untrusted'\n");
        std::fs::create_dir_all(roots.codex_config_toml.parent().unwrap()).unwrap();
        std::fs::write(&roots.codex_config_toml, &refusal).unwrap();
        let result = resolve_daemon_terminal_workspace_trust(
            &state,
            AgentKind::Codex,
            clean_canon.to_str().unwrap(),
            trust_config(true),
            true,
        )
        .await;
        assert!(matches!(result, Err(StartError::WorkspaceTrustDeclined)));
        assert_eq!(
            std::fs::read_to_string(&roots.codex_config_toml).unwrap(),
            refusal
        );
    }

    #[test]
    fn task_body_allows_skill_only_and_counts_unicode_scalars() {
        assert_eq!(
            resolve_task_body(crate::i18n::Lang::En, None, None, true).unwrap(),
            ""
        );
        assert!(
            resolve_task_body(crate::i18n::Lang::En, None, Some(" "), false)
                .unwrap_err()
                .contains("empty")
        );
        let body = "👋".repeat(3000);
        assert_eq!(
            resolve_task_body(crate::i18n::Lang::En, None, Some(&body), true).unwrap(),
            body
        );
        assert!(
            resolve_task_body(crate::i18n::Lang::En, None, Some(&(body + "a")), true)
                .unwrap_err()
                .contains("3000")
        );
    }

    #[test]
    fn the_gate_reports_the_first_problem_in_settings_order() {
        assert_eq!(
            task_gate(false, false, || panic!("disabled")),
            Err(TaskBlock::Disabled)
        );
        assert_eq!(
            task_gate(true, false, || panic!("not ready")),
            Err(TaskBlock::NotReady)
        );
        assert_eq!(task_gate(true, true, || false), Err(TaskBlock::NoTerminal));
        assert_eq!(task_gate(true, true, || true), Ok(()));
    }

    fn dsh_task() -> DshHostTask {
        DshHostTask {
            workspace: crate::dsh_host::TEST_PROJECT_DIR.into(),
            text: "Fix the build".into(),
            permission: "yolo",
            id: "op-1".into(),
            choice: ModelChoice {
                model: Some("deepseek/chat".into()),
                effort: Some("high".into()),
                speed: None,
            },
            title: Some("Fix the build".into()),
        }
    }

    #[tokio::test]
    async fn a_task_on_a_running_host_answers_with_its_session_and_the_host_process() {
        use crate::dsh_host::{Abilities, CheckIn, Command, Down, Manager, Outcome, LINK_VERSION};
        let manager = Arc::new(Manager::new());
        let (generation, mut receiver) = manager
            .attach(
                &CheckIn {
                    id: "host-1".into(),
                    link_version: LINK_VERSION,
                    version: "1.0.0".into(),
                    pid: 4242,
                    bridge_pid: 4243,
                    profile: None,
                    dsh_version: None,
                    home: None,
                    launch_id: None,
                    abilities: Abilities {
                        send: true,
                        steer: true,
                        create: true,
                        catalog: true,
                        title: true,
                        missing: Vec::new(),
                    },
                },
                1,
            )
            .unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        {
            let (manager, asked) = (manager.clone(), asked.clone());
            tokio::spawn(async move {
                while let Some(outbound) = receiver.recv().await {
                    if let Some(written) = outbound.written {
                        let _ = written.send(true);
                    }
                    if let Down::Run {
                        command_id,
                        command,
                    } = outbound.frame
                    {
                        asked.lock().unwrap().push(command);
                        manager.complete(
                            "host-1",
                            generation,
                            &command_id,
                            Outcome::success(serde_json::json!({"sessionId": "session-9"})),
                        );
                    }
                }
            });
        }

        let answer = match start_dsh_host_with(&manager, dsh_task()).await {
            Ok(answer) => answer,
            Err(_) => panic!("the host should have taken the task"),
        };
        assert_eq!(
            answer,
            serde_json::json!({"sessionId": "session-9", "hostPid": 4242})
        );
        let asked = asked.lock().unwrap();
        match &asked[..] {
            [Command::Create(task)] => {
                assert_eq!(task.operation_id, "op-1");
                assert_eq!(task.directory, crate::dsh_host::TEST_PROJECT_DIR);
                assert_eq!(task.prompt, "Fix the build");
                assert_eq!(task.title.as_deref(), Some("Fix the build"));
                assert_eq!(task.model.as_deref(), Some("deepseek/chat"));
                assert_eq!(task.reasoning_effort.as_deref(), Some("high"));
                // YOLO is the host's full-access preset; the Agent default names none.
                assert_eq!(
                    task.permission.as_deref(),
                    Some(crate::dsh_host::YOLO_PRESET)
                );
            }
            other => panic!("{other:?}"),
        }
    }

    fn dsh_state_of(state: &Arc<ServerState>, session_id: &str) -> Option<String> {
        state
            .agents
            .snapshot()
            .as_array()?
            .iter()
            .find(|record| record["kind"] == "dsh" && record["sessionId"] == session_id)
            .and_then(|record| record["state"].as_str().map(str::to_string))
    }

    #[test]
    fn replayed_app_create_preserves_a_finished_failure() {
        use crate::agents::result::{observation, TurnOutcome};
        let directory = tempfile::tempdir().unwrap();
        let state = super::super::test_state(directory.path());
        let kind = AgentKind::Antigravity;
        let sid = "sample-session";
        register_app_session(&state, sid, "/work/project");
        assert_eq!(state.agents.working_count(), 1);
        let end = LifecycleEvent::TurnEnd;
        let failed = observation(
            kind,
            end,
            Some(&serde_json::json!({"terminationReason":"ERROR"})),
        );
        assert!(
            state
                .agents
                .apply_observed(kind, end, sid, None, None, 0, Some(&failed))
                .accepted
        );
        let failure = state.agents.last_turn_result(kind, sid).unwrap();
        assert_eq!(failure.outcome, TurnOutcome::Failed);
        register_app_session(&state, sid, "/work/project");
        assert_eq!(state.agents.idle_count(), 1);
        assert_eq!(state.agents.last_turn_result(kind, sid), Some(failure));
    }

    #[test]
    fn a_created_session_the_host_already_reported_is_not_started_again() {
        let directory = tempfile::tempdir().unwrap();
        let state = super::super::test_state(directory.path());
        let workspace = "/work/project";

        // Nobody has heard of the session: it is registered as working, ready to be watched.
        register_dsh_session(&state, "session-new", workspace, Some(4242));
        assert_eq!(
            dsh_state_of(&state, "session-new").as_deref(),
            Some("working")
        );

        // The host's own reports got here first and the turn is over: the answer to the create
        // command (or a retry of it) must not start a turn that nothing will end.
        let agents = &state.agents;
        agents.apply_event(
            AgentKind::Dsh,
            LifecycleEvent::TurnStart,
            "session-done",
            Some(4242),
            Some(workspace.to_string()),
            0,
        );
        agents.apply_event(
            AgentKind::Dsh,
            LifecycleEvent::TurnEnd,
            "session-done",
            Some(4242),
            None,
            0,
        );
        assert_eq!(
            dsh_state_of(&state, "session-done").as_deref(),
            Some("idle")
        );
        register_dsh_session(&state, "session-done", workspace, Some(4242));
        assert_eq!(
            dsh_state_of(&state, "session-done").as_deref(),
            Some("idle")
        );
    }

    #[tokio::test]
    async fn a_task_with_no_host_to_take_it_says_so_instead_of_starting_anything() {
        let manager = crate::dsh_host::Manager::new();
        match start_dsh_host_with(&manager, dsh_task()).await {
            Err(StartError::Message(text)) => assert!(text.contains("DeepSeek Harness"), "{text}"),
            Err(_) => panic!("the reason should be a message for the user"),
            Ok(answer) => panic!("a task was created: {answer}"),
        }
    }
}
