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
use crate::todos::TodoEntry;

/// Why creating a task is not possible right now. Each surface words it itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TaskBlock {
    /// "Allow creating Agent tasks from phone or IM" is off in Settings.
    Disabled,
    /// The daemon is not kept alive by its login item, so a new terminal could not be driven.
    NotReady,
    /// Neither a supported terminal nor the Codex App is available.
    NoTerminal,
}

/// The gate in front of every task flow, in the order the settings page explains them.
pub(super) fn task_gate(
    enabled: bool,
    keepalive_ready: bool,
    terminal: bool,
    codex_desktop: bool,
) -> Result<(), TaskBlock> {
    if !enabled {
        return Err(TaskBlock::Disabled);
    }
    if !keepalive_ready {
        return Err(TaskBlock::NotReady);
    }
    if !terminal && !codex_desktop {
        return Err(TaskBlock::NoTerminal);
    }
    Ok(())
}

/// [`task_gate`] with the facts read from this machine.
pub(super) fn task_gate_now(config: &AppConfig) -> Result<(), TaskBlock> {
    let keepalive_ready = config.general.daemon_lifecycle
        == crate::config::DaemonLifecycleMode::KeepAlive
        && crate::integrations::login_item::daemon_is_installed()
        && !crate::integrations::login_item::daemon_needs_update();
    task_gate(
        config.agent_tasks.enabled,
        keepalive_ready,
        agent_launch::terminal_available_for(config.agent_tasks.terminal),
        crate::codex_desktop::available(&config.codex_desktop),
    )
}

/// The text of a task: the TODO's own text followed by what the user added, or just what the user
/// typed. Rejects empty, NUL-carrying and over-long text.
pub(super) fn resolve_task_input(
    todo: Option<&TodoEntry>,
    input: Option<&str>,
) -> Result<String, String> {
    resolve_task_body(todo, input, false)
}

pub(super) fn resolve_task_body(
    todo: Option<&TodoEntry>,
    input: Option<&str>,
    has_skills: bool,
) -> Result<String, String> {
    let input = input.unwrap_or_default().trim();
    let task = match todo {
        Some(todo) if input.is_empty() => todo.text.trim().to_string(),
        Some(todo) => format!("{}\n\n{input}", todo.text.trim()),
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
    /// `(project key, entry)` of the TODO the task comes from; taken off the list once started.
    pub todo: Option<(String, TodoEntry)>,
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

/// Registers a conversation the Antigravity App just created, under its own id, so a watch can
/// start before the first hook arrives; the hooks then find the record and carry on from it.
pub(super) fn register_app_session(state: &Arc<ServerState>, session_id: &str, workspace: &str) {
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
        todo,
        choice,
        allow_max,
    } = spec;
    let source = LaunchSource {
        channel,
        target: source_target,
    };
    let delivery_request_id = uuid::Uuid::new_v4().to_string();
    let mut delivery = if let Some((project, todo)) = todo.as_ref() {
        let expected: Vec<_> = todo.attachments.iter().map(|a| a.snapshot()).collect();
        crate::todos::prepare_delivery_consistent(
            project,
            &todo.id,
            &expected,
            &delivery_request_id,
        )
    } else {
        crate::todo_attachments::TodoDelivery::default()
    };
    delivery.files.extend(files);
    let take_todo = || {
        if let Some((project, todo)) = todo.as_ref() {
            let _ = crate::todos::take(project, std::slice::from_ref(&todo.id));
        }
    };
    let target = match target {
        Some(target) => target,
        None => crate::codex_desktop::resolve_launch(kind, Some(&delivery_request_id), None)
            .map_err(StartError::Message)?,
    };

    if target == LaunchTarget::Desktop {
        if !delivery.warnings.is_empty() {
            return Err(StartError::Message(delivery.warnings.join("\n")));
        }
        let permission = match permission {
            LaunchPermission::AgentDefault => "agent-default",
            LaunchPermission::Yolo => "yolo",
        };
        let title = derive_clean_title(&task, &skills);
        if kind == AgentKind::Antigravity {
            let answer = start_antigravity_desktop(AntigravityDesktopTask {
                workspace: workspace.clone(),
                text: compose_task_prompt(kind, target, &skills, &task, &delivery.files, &[]),
                permission,
                id: delivery_request_id.clone(),
                model: choice.model,
                title,
            })
            .await?;
            if let Some(session_id) = answer["sessionId"].as_str() {
                register_app_session(state, session_id, &workspace);
            }
            take_todo();
            return Ok(Started::Desktop(answer));
        }
        if kind == AgentKind::Cursor {
            let answer = start_cursor_desktop(CursorDesktopTask {
                workspace,
                text: compose_task_prompt(kind, target, &skills, &task, &delivery.files, &[]),
                permission,
                id: delivery_request_id.clone(),
                model: choice.model,
                title,
                allow_max,
            })
            .await?;
            take_todo();
            return Ok(Started::Desktop(answer));
        }
        let answer = crate::codex_desktop::shared()
            .execute(crate::codex_desktop::Operation::Create {
                cwd: workspace,
                text: compose_task_prompt(kind, target, &skills, &task, &[], &[]),
                files: delivery.files,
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
        take_todo();
        return Ok(Started::Desktop(answer));
    }

    let prompt = compose_terminal_task(kind, &skills, task, &mut delivery);
    let record = match agent_launch::create_record_with_options(
        source,
        std::path::Path::new(&workspace),
        kind,
        permission,
        &prompt,
        &delivery.files,
        &delivery.warnings,
        &choice,
        allow_max,
    ) {
        Ok(record) => record,
        Err(error) => {
            crate::todo_attachments::cleanup_delivery(&delivery_request_id);
            return Err(match error.downcast::<agent_launch::MaxRequired>() {
                Ok(required) => StartError::MaxRequired(required),
                Err(error) => StartError::Terminal(error),
            });
        }
    };
    on_pending(&record);
    match agent_launch::open_terminal(&record) {
        Ok(()) => {
            take_todo();
            // A launch that must keep Cursor's Max mode off is watched for a short while.
            if let Some(launch) = crate::agents::cursor_max::recheck::launch_of(&record) {
                tokio::spawn(crate::agents::cursor_max::recheck::after_launch(launch));
            }
            Ok(Started::Terminal)
        }
        Err(error) => {
            crate::todo_attachments::cleanup_delivery(&delivery_request_id);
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

    #[test]
    fn task_body_allows_skill_only_and_counts_unicode_scalars() {
        assert_eq!(resolve_task_body(None, None, true).unwrap(), "");
        assert!(resolve_task_body(None, Some(" "), false)
            .unwrap_err()
            .contains("empty"));
        let body = "👋".repeat(3000);
        assert_eq!(resolve_task_body(None, Some(&body), true).unwrap(), body);
        assert!(resolve_task_body(None, Some(&(body + "a")), true)
            .unwrap_err()
            .contains("3000"));
    }

    #[test]
    fn the_gate_reports_the_first_problem_in_settings_order() {
        assert_eq!(
            task_gate(false, false, false, false),
            Err(TaskBlock::Disabled)
        );
        assert_eq!(
            task_gate(true, false, false, false),
            Err(TaskBlock::NotReady)
        );
        assert_eq!(
            task_gate(true, true, false, false),
            Err(TaskBlock::NoTerminal)
        );
        assert_eq!(task_gate(true, true, true, false), Ok(()));
        // The Codex App alone is enough: it needs no terminal.
        assert_eq!(task_gate(true, true, false, true), Ok(()));
    }
}
