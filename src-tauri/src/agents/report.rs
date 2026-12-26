//! 生命周期上报器：由三家 Agent 的用户级 hook 调用，向 daemon 上报一条事件即退出（spec D20）。
//!
//! 调用形如 `AskHuman __agent-hook <agent> <event>`：
//! - `<agent>`：claude / codex / cursor（hook 安装时写死，**意图**家族）。
//! - `<event>`：session-start / turn-start / turn-end / session-end。
//!
//! Hook session IDs come from stdin first. Codex hooks never use the environment for identity.
//! pid 通过向上 walk 进程树定位到真实 Agent 进程；cwd 取 stdin / env / 当前目录。
//!
//! Cursor loads Claude hooks for compatibility. Grok loads both Claude and Cursor hooks.

use std::collections::HashMap;
use std::io::{BufReader, Cursor, IsTerminal, Read};

use serde::de::IgnoredAny;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::detect;
use super::AgentKind;
use crate::ipc::{ClientMsg, ToolPhase, ToolReport};

const MAX_HOOK_STDIN_BYTES: usize = 10 * 1024 * 1024;
const STREAM_BUFFER_BYTES: usize = 64 * 1024;

/// 入口：`args` 为 `__agent-hook` 之后的参数（`[<agent>, <event>]`）。失败一律静默退出。
pub fn run(args: &[String]) {
    let Some(intended) = args.first().and_then(|s| AgentKind::parse(s)) else {
        return;
    };
    // Antigravity has its own hook names (`pre-invocation`, `stop`) and its own payload.
    if intended == AgentKind::Antigravity {
        super::antigravity_hook::run(&args[1..]);
        return;
    }
    let Some(event) = args.get(1).and_then(|s| super::LifecycleEvent::parse(s)) else {
        return;
    };

    let env = detect::env_snapshot();

    // 去重：跳过「兼容加载他家 hook」造成的误触发。
    if should_skip(intended, &env) {
        return;
    }

    let stdin = read_stdin_json();
    let is_subagent = stdin
        .as_ref()
        .is_some_and(|input| super::result::is_subagent_event(intended, input));
    if let Some(input) = stdin.as_ref().filter(|_| !is_subagent) {
        super::session_info::capture_hook(intended, input, &env);
    }
    let session_id = resolve_session_id(intended, &env, stdin.as_ref());
    // 无会话 ID 无法作为身份键（spec D7），直接放弃（best-effort）。
    if session_id.is_empty() {
        return;
    }
    let external_host_reason = if is_subagent {
        super::external_host::marker_silenced(intended, &session_id)
    } else {
        super::external_host::classify_and_record_hook(intended, &session_id)
    };
    if let Some(reason) = external_host_reason {
        if event == super::LifecycleEvent::SessionStart {
            super::external_host::log_suppressed(
                "lifecycle_hook",
                Some(intended.as_str()),
                Some(&session_id),
                None,
                reason,
            );
        }
        return;
    }
    // 不在 hook 侧 walk 进程树（~280ms），改发 ppid 给 daemon 缓存解析。
    let silent = if is_subagent {
        None
    } else if event == super::LifecycleEvent::SessionStart {
        let is_compact = stdin.as_ref().is_some_and(|input| {
            ["source", "session_start_source", "sessionStartSource"]
                .into_iter()
                .filter_map(|key| input.get(key).and_then(Value::as_str))
                .any(|source| source.eq_ignore_ascii_case("compact"))
        });
        super::silent::sync_session_start(intended, &session_id, is_compact)
    } else {
        super::silent::classify_hook(intended, &session_id)
    }
    .is_some();
    let hint_pid = detect::parent_pid(std::process::id());
    let cwd = resolve_cwd(&env, stdin.as_ref());
    let transcript_path = if is_subagent {
        None
    } else {
        let path = resolve_transcript_path(intended, &env, stdin.as_ref());
        crate::development::session::bind_native(intended, &session_id, path.as_deref());
        path
    };
    // Grok registers Stop through the lifecycle marker, including on existing installations.
    if !silent && intended == AgentKind::Grok && event == super::LifecycleEvent::TurnEnd {
        if let Some(answer) = stdin.as_ref().and_then(|input| {
            super::stop::drain_stop(
                intended,
                &session_id,
                input,
                crate::client::report_agent_event_with_poll,
            )
        }) {
            println!("{answer}");
            return;
        }
    }
    if intended == AgentKind::Cursor {
        match event {
            super::LifecycleEvent::TurnStart => {
                crate::cursor_bg::clear_session_ended(&session_id);
            }
            super::LifecycleEvent::SessionEnd => {
                let _ = crate::cursor_bg::clean_session(&session_id);
                crate::cursor_bg::clear_session_ended(&session_id);
            }
            _ => {}
        }
    }
    let launch_id = env
        .get(crate::integrations::agent_launch::LAUNCH_ID_ENV)
        .cloned();
    let prompt_sha256 = matches!(event, super::LifecycleEvent::TurnStart)
        .then(|| initial_prompt(stdin.as_ref()))
        .flatten()
        .map(|prompt| format!("{:x}", Sha256::digest(prompt.as_bytes())));

    let cursor_pre_tool_protection = !silent
        && !is_subagent
        && cursor_pre_tool_protection_applies(intended, event, stdin.as_ref(), || {
            crate::config::AppConfig::load_without_secrets()
                .cursor_desktop
                .suppress_background_completion_follow_up
        });

    // Cursor preToolUse guard: block post-end wakeups and native/unawaited background shells.
    let cursor_guard = if cursor_pre_tool_protection {
        let program_name = crate::cli::help::program_name();
        cursor_pre_tool_guard(
            &session_id,
            cwd.as_deref(),
            transcript_path.as_deref(),
            stdin.as_ref(),
            &program_name,
        )
    } else {
        CursorPreToolGuard::Allow
    };

    // Suppressed post-end wakeups never report Activity or poll interjections, including direct
    // AskHuman handoff calls that pass through to receive `[cursor_away_report_saved]`.
    if let CursorPreToolGuard::BlockedPostEnd { deny } = cursor_guard {
        if let Some(deny_val) = deny {
            println!("{deny_val}");
        }
        return;
    }

    let cursor_guard_deny = match cursor_guard {
        CursorPreToolGuard::DeniedBackgroundShell(deny_val) => Some(deny_val),
        CursorPreToolGuard::Allow | CursorPreToolGuard::BlockedPostEnd { .. } => None,
    };

    // Only activity events carry tool metadata; omit it when a guard denied tool execution.
    let tool = if !is_subagent
        && matches!(event, super::LifecycleEvent::Activity)
        && cursor_guard_deny.is_none()
    {
        extract_tool(stdin.as_ref())
    } else {
        None
    };

    let poll_phase = if silent || is_subagent {
        None
    } else {
        poll_phase_for_session(
            intended,
            event,
            stdin.as_ref().filter(|_| cursor_guard_deny.is_none()),
        )
    };

    // Only a turn that ended in an error counts: Claude and Grok send `StopFailure`, Cursor a
    // `stop` with `status: error`, Pi a `stop_reason` of `error`.
    let failed = matches!(event, super::LifecycleEvent::TurnEnd)
        && stdin
            .as_ref()
            .is_some_and(|input| super::stop::turn_failed(intended, input));

    // A Claude `Stop` that leaves a background sub-agent running ends no turn. The shared Stop
    // handler (`stop.rs`) is what Claude's `Stop` normally goes through; this covers a hook entry
    // that was written before that handler existed.
    let event = if event == super::LifecycleEvent::TurnEnd
        && stdin
            .as_ref()
            .is_some_and(|input| super::result::stop_leaves_subagents_running(intended, input))
    {
        super::LifecycleEvent::Activity
    } else {
        event
    };

    // What the handback needs once `msg` has taken the session and the directory.
    let handback_context = cursor_pre_tool_protection.then(|| (session_id.clone(), cwd.clone()));
    // A title that waits for Claude Code leaves in the answer to its next prompt or its next start.
    let title_context = super::native_title::ClaudeHook::answering(intended, event)
        .filter(|_| !silent && !is_subagent)
        .map(|hook| (hook, session_id.clone(), transcript_path.clone()));
    let (parent_session_id, sub_label) = super::silent::lineage(silent, &env);
    let msg = ClientMsg::AgentEvent {
        agent: intended.as_str().to_string(),
        event: event.as_str().to_string(),
        session_id,
        pid: None,
        hint_pid,
        cwd,
        transcript_path,
        launch_id,
        prompt_sha256,
        ts: 0,
        tool,
        interject_poll: poll_phase.is_some(),
        failed,
        observation: Some(Box::new(super::result::observation_with_subagent(
            intended,
            event,
            stdin.as_ref(),
            is_subagent,
        ))),
        stop_drain: false,
        stop_gate: false,
        title: None,
        clear_title: false,
        session_candidate: None,
        mcp_codex_result: false,
        silent,
        parent_session_id,
        sub_label,
    };
    // A denial (the guard's, then the human's interjection) always wins. Only a call nothing
    // denies may be taken over by the handback, and that is worked out last so that no job
    // directory is made for a call that will not run.
    let handback = || {
        let (session_id, cwd) = handback_context?;
        cursor_handback_answer(&session_id, cwd.as_deref(), stdin.as_ref())
    };
    if let Some(deny_val) = cursor_guard_deny {
        crate::client::report_agent_event(msg);
        println!("{deny_val}");
    } else if let Some(phase) = poll_phase {
        match crate::client::report_agent_event_with_poll(msg) {
            crate::client::InterjectPollOutcome::Message(entries) => {
                println!("{}", interjection_json(intended, phase, &entries));
            }
            crate::client::InterjectPollOutcome::Allow => {
                if let Some(answer) = handback() {
                    println!("{answer}");
                }
            }
        }
    } else {
        crate::client::report_agent_event(msg);
        if let Some(answer) = handback() {
            println!("{answer}");
        }
    }
    if let Some((hook, session_id, transcript)) = title_context {
        let transcript = transcript.as_deref().map(std::path::Path::new);
        if let Some(answer) = super::native_title::claude_hook_answer(hook, &session_id, transcript)
        {
            println!("{answer}");
        }
    }
}

/// Whether the Cursor `preToolUse` protections (the guard and the long-command handback) apply to
/// this hook event: a tool call of the session itself, with background-completion follow-up
/// suppression on. `follow_up_suppressed` reads the config, so it is asked last and only when the
/// rest matches.
fn cursor_pre_tool_protection_applies(
    intended: AgentKind,
    event: super::LifecycleEvent,
    stdin: Option<&Value>,
    follow_up_suppressed: impl FnOnce() -> bool,
) -> bool {
    intended == AgentKind::Cursor
        && event == super::LifecycleEvent::Activity
        && stdin.and_then(detect_phase) == Some(ToolPhase::Pre)
        && follow_up_suppressed()
}

/// The `updated_input` answer for a Cursor `Shell` call that the foreground handback takes over
/// (`docs/specs/cursor-foreground-shell-handback.md`), or `None` to leave the call as it is.
fn cursor_handback_answer(
    session_id: &str,
    cwd: Option<&str>,
    stdin: Option<&Value>,
) -> Option<Value> {
    let exe = crate::executable::launch_path().ok()?;
    cursor_handback_answer_in(&crate::paths::state_dir(), &exe, session_id, cwd, stdin)
}

fn cursor_handback_answer_in(
    state_dir: &std::path::Path,
    exe: &std::path::Path,
    session_id: &str,
    cwd: Option<&str>,
    stdin: Option<&Value>,
) -> Option<Value> {
    let v = stdin?;
    let truncated = v
        .get("toolInputTruncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if tool_name(v).as_deref() != Some("Shell") || truncated {
        return None;
    }
    let input = tool_input(v)?;
    let command = input.get("command").and_then(Value::as_str)?;
    let timeout_ms = input.get("timeout").and_then(Value::as_f64);
    // The directory the call asked for, else the session's.
    let cwd = input.get("cwd").and_then(Value::as_str).or(cwd);
    crate::cursor_bg::pre_tool_use_handback(state_dir, exe, session_id, cwd, command, timeout_ms)
}

/// Only the session's own tool calls may consume its queue.
#[cfg(test)]
fn polls_for_interjection(
    kind: AgentKind,
    event: super::LifecycleEvent,
    input: Option<&Value>,
) -> Option<ToolPhase> {
    if input.is_some_and(|v| super::result::is_subagent_event(kind, v)) {
        return None;
    }
    poll_phase_for_session(kind, event, input)
}

fn poll_phase_for_session(
    kind: AgentKind,
    event: super::LifecycleEvent,
    input: Option<&Value>,
) -> Option<ToolPhase> {
    if event != super::LifecycleEvent::Activity {
        return None;
    }
    detect_phase(input?).filter(|phase| match phase {
        ToolPhase::Pre => matches!(
            kind,
            AgentKind::Claude
                | AgentKind::Grok
                | AgentKind::Cursor
                | AgentKind::Pi
                | AgentKind::Dsh
        ),
        ToolPhase::Post => matches!(kind, AgentKind::Claude | AgentKind::Grok | AgentKind::Codex),
    })
}

/// Compatibility-loader deduplication shared by lifecycle and Stop hooks.
pub(super) fn should_skip(intended: AgentKind, env: &HashMap<String, String>) -> bool {
    fn has_nonempty_env(env: &HashMap<String, String>, key: &str) -> bool {
        env.get(key).is_some_and(|value| !value.trim().is_empty())
    }

    let has_grok_hook = has_nonempty_env(env, "GROK_HOOK_EVENT");
    let has_grok_session = has_nonempty_env(env, "GROK_SESSION_ID");
    let has_cursor_runtime = has_nonempty_env(env, "CURSOR_AGENT")
        || has_nonempty_env(env, "CURSOR_VERSION")
        || has_nonempty_env(env, "CURSOR_CONVERSATION_ID");
    let has_claude_runtime =
        has_nonempty_env(env, "CLAUDECODE") || has_nonempty_env(env, "CLAUDE_CODE_SESSION_ID");

    match intended {
        AgentKind::Claude => {
            has_grok_hook
                || (!has_claude_runtime
                    && (has_grok_session
                        || has_cursor_runtime
                        || has_nonempty_env(env, "CURSOR_PROJECT_DIR")))
        }
        AgentKind::Cursor => has_grok_hook || (has_grok_session && !has_cursor_runtime),
        AgentKind::Codex
        | AgentKind::Grok
        | AgentKind::Pi
        | AgentKind::Antigravity
        | AgentKind::Dsh => false,
    }
}

/// Send a lifecycle event without tool data or interjection polling. `failed` marks a turn that
/// ended in an error.
pub(super) fn report_simple_event(
    intended: AgentKind,
    event: super::LifecycleEvent,
    session_id: String,
    cwd: Option<String>,
    input: &Value,
) {
    if session_id.trim().is_empty() {
        return;
    }
    let hint_pid = detect::parent_pid(std::process::id());
    let env = detect::env_snapshot();
    let silent = super::silent::classify_hook(intended, &session_id).is_some();
    let transcript_path = resolve_transcript_path(intended, &env, Some(input));
    crate::development::session::bind_native(intended, &session_id, transcript_path.as_deref());
    let (parent_session_id, sub_label) = super::silent::lineage(silent, &env);
    crate::client::report_agent_event(ClientMsg::AgentEvent {
        agent: intended.as_str().to_string(),
        event: event.as_str().to_string(),
        session_id,
        pid: None,
        hint_pid,
        cwd,
        transcript_path,
        launch_id: std::env::var(crate::integrations::agent_launch::LAUNCH_ID_ENV).ok(),
        prompt_sha256: None,
        ts: 0,
        tool: None,
        interject_poll: false,
        failed: super::stop::turn_failed(intended, input),
        observation: Some(Box::new(super::result::observation(
            intended,
            event,
            Some(input),
        ))),
        stop_drain: false,
        stop_gate: false,
        title: None,
        clear_title: false,
        session_candidate: None,
        mcp_codex_result: false,
        silent,
        parent_session_id,
        sub_label,
    });
}

fn initial_prompt(value: Option<&Value>) -> Option<&str> {
    let value = value?;
    ["prompt", "user_prompt", "userPrompt", "message"]
        .into_iter()
        .find_map(|key| value.get(key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn cursor_deny_value(reason: &str) -> Value {
    serde_json::json!({
        "permission": "deny",
        "agent_message": reason,
        "user_message": reason,
    })
}

#[derive(Debug, PartialEq)]
enum CursorPreToolGuard {
    Allow,
    BlockedPostEnd { deny: Option<Value> },
    DeniedBackgroundShell(Value),
}

fn cursor_pre_tool_guard(
    session_id: &str,
    cwd: Option<&str>,
    transcript_path: Option<&str>,
    stdin: Option<&Value>,
    program_name: &str,
) -> CursorPreToolGuard {
    cursor_pre_tool_guard_in(
        &crate::paths::state_dir(),
        session_id,
        cwd,
        transcript_path,
        stdin,
        program_name,
        &|sid| super::title::transcript_path(AgentKind::Cursor, sid),
    )
}

fn is_direct_askhuman_handoff_call(stdin: Option<&Value>) -> bool {
    let Some(v) = stdin else {
        return false;
    };
    match tool_name(v).as_deref() {
        Some("MCP:ask" | "MCP:whats_next") => true,
        Some("Shell") => {
            let Some(cmd) = tool_input(v).and_then(|ti| {
                ti.get("command")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            }) else {
                return false;
            };
            let Some(argv) = crate::shell_safety::parse_lone_literal_command(&cmd) else {
                return false;
            };
            let Some(prog) = argv.first() else {
                return false;
            };
            let base = std::path::Path::new(prog.as_str())
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(prog.as_str());
            let base = base.strip_suffix(".exe").unwrap_or(base);
            if !base.eq_ignore_ascii_case("AskHuman") {
                return false;
            }
            // Let genuine AskHuman ask / --whats-next calls reach the CLI guard so they receive
            // the standard `[cursor_away_report_saved]` stdout receipt instead of a hook error.
            let Some(first_arg) = argv.get(1).map(String::as_str) else {
                return false;
            };
            !first_arg.starts_with("__")
                && !matches!(
                    first_arg,
                    "todo"
                        | "away"
                        | "config"
                        | "channel"
                        | "agents"
                        | "daemon"
                        | "popup"
                        | "dev"
                        | "doctor"
                        | "setup"
                        | "update"
                        | "mcp"
                        | "cursor"
                )
        }
        _ => false,
    }
}

fn cursor_pre_tool_guard_in(
    state_dir: &std::path::Path,
    session_id: &str,
    cwd: Option<&str>,
    transcript_path: Option<&str>,
    stdin: Option<&Value>,
    program_name: &str,
    fallback_transcript: &dyn Fn(&str) -> Option<std::path::PathBuf>,
) -> CursorPreToolGuard {
    // Step A: B1+ post-end wakeup first-hop short-circuit on side-effecting tool calls.
    // Direct AskHuman `ask` / `whats_next` MCP or lone literal CLI calls pass through to the
    // MCP/CLI post-end wakeup guard so they receive a clean `[cursor_away_report_saved]` receipt.
    let tp = transcript_path
        .and_then(|raw| {
            super::session_paths::validate_path(AgentKind::Cursor, session_id, raw, cwd)
        })
        .or_else(|| fallback_transcript(session_id));
    let post_end =
        crate::cursor_bg::post_end_wakeup_decision_in(state_dir, session_id, tp.as_deref());
    // A denial tells the agent to stop its turn, so a wrong one has to be diagnosable: the audit
    // line carries the deciding branch and counters, never transcript content.
    let tool = stdin.and_then(tool_name);
    let audit = crate::cursor_bg::PostEndAudit {
        component: "pre_tool_guard",
        block_action: "denied",
        tool: tool.as_deref(),
        session_id,
        thread_id: None,
        turn_id: None,
    };
    if post_end.block {
        if !is_direct_askhuman_handoff_call(stdin) {
            audit.log(&post_end);
            return CursorPreToolGuard::BlockedPostEnd {
                deny: Some(cursor_deny_value(
                    &crate::cursor_bg::post_end_pre_tool_denial_reason(),
                )),
            };
        }
        return CursorPreToolGuard::BlockedPostEnd { deny: None };
    }
    audit.log(&post_end);

    // Step B: Intercept native background shells and unawaited foreground `&` escapes.
    let Some(v) = stdin else {
        return CursorPreToolGuard::Allow;
    };
    if tool_name(v).as_deref() == Some("Shell")
        && !v
            .get("toolInputTruncated")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    {
        if let Some(ti) = tool_input(v) {
            if let Some(reason) = crate::cursor_bg::pre_tool_use_shell_denial(&ti, program_name) {
                return CursorPreToolGuard::DeniedBackgroundShell(cursor_deny_value(&reason));
            }
        }
    }
    CursorPreToolGuard::Allow
}

fn interjection_json(
    kind: AgentKind,
    phase: ToolPhase,
    entries: &[crate::models::Interjection],
) -> Value {
    match kind {
        AgentKind::Cursor => cursor_deny_value(&crate::prompts::interject_deny_reason(entries)),
        AgentKind::Pi | AgentKind::Dsh => serde_json::json!({
            "block": true,
            "reason": crate::prompts::interject_deny_reason(entries),
        }),
        AgentKind::Claude | AgentKind::Grok | AgentKind::Codex => {
            let event = match phase {
                ToolPhase::Pre => "PreToolUse",
                ToolPhase::Post => "PostToolUse",
            };
            let context = crate::prompts::hook_context_limit(
                kind,
                crate::prompts::interject_lossless_context(entries),
            );
            serde_json::json!({"hookSpecificOutput":{"hookEventName":event,"additionalContext":context}})
        }
        AgentKind::Antigravity => unreachable!("Antigravity uses PreInvocation"),
    }
}

/// 从 hook stdin 解析本次工具调用（best-effort）：判 pre/post，pre 需能取到工具名（否则退化为无工具）。
fn extract_tool(stdin: Option<&Value>) -> Option<ToolReport> {
    let v = stdin?;
    match detect_phase(v)? {
        // post：清除不依赖名字，尽力带上（daemon 只按 session 清）。
        ToolPhase::Post => Some(ToolReport {
            name: tool_name(v).unwrap_or_default(),
            object: None,
            phase: ToolPhase::Post,
        }),
        // pre：无工具名无法展示 → 退化为无工具（纯心跳）。
        ToolPhase::Pre => {
            let name = tool_name(v)?;
            let object = super::activity::classify_tool(&name, tool_input(v).as_ref()).object;
            Some(ToolReport {
                name,
                object,
                phase: ToolPhase::Pre,
            })
        }
    }
}

/// 判断工具阶段：优先看显式 hook 事件名，否则按「有无结果字段 / 有无工具输入」启发式。
pub(super) fn detect_phase(v: &Value) -> Option<ToolPhase> {
    for k in ["hook_event_name", "hookEventName"] {
        if let Some(s) = v.get(k).and_then(|x| x.as_str()) {
            let l = s.to_ascii_lowercase();
            if l.contains("pretooluse") {
                return Some(ToolPhase::Pre);
            }
            if l.contains("posttooluse") {
                return Some(ToolPhase::Post);
            }
        }
    }
    // 结果字段（非空）→ post。
    for k in [
        "tool_response",
        "tool_result",
        "tool_output",
        "function_call_output",
        "response",
        "output",
    ] {
        if v.get(k).map(|x| !x.is_null()).unwrap_or(false) {
            return Some(ToolPhase::Post);
        }
    }
    // 有工具名 / 输入 → pre。
    let has_tool = [
        "tool_name",
        "toolName",
        "tool",
        "tool_input",
        "toolInput",
        "tool_calls",
    ]
    .iter()
    .any(|k| v.get(*k).map(|x| !x.is_null()).unwrap_or(false));
    has_tool.then_some(ToolPhase::Pre)
}

/// 取工具名（各家字段兼容）。
pub(super) fn tool_name(v: &Value) -> Option<String> {
    for k in ["tool_name", "toolName", "tool"] {
        if let Some(s) = v.get(k).and_then(|x| x.as_str()) {
            let s = s.trim();
            if !s.is_empty() {
                return Some(s.to_string());
            }
        }
    }
    None
}

/// 取工具输入（对象或原始 JSON 字符串，`classify_tool` 内部再 `parse_args`）。
pub(super) fn tool_input(v: &Value) -> Option<Value> {
    for k in ["tool_input", "toolInput", "input", "arguments"] {
        if let Some(x) = v.get(k) {
            if !x.is_null() {
                return Some(x.clone());
            }
        }
    }
    None
}

/// Prefer the hook payload over agent-specific environment variables.
///
/// A draft composer is not a conversation (see [`AgentKind::is_draft_session`]), so it resolves
/// to no identity at all: each hook path that needs one (lifecycle, Stop, session info) then
/// drops the event exactly as it drops one that carries no id.
pub(super) fn resolve_session_id(
    kind: AgentKind,
    env: &HashMap<String, String>,
    stdin: Option<&Value>,
) -> String {
    let id = payload_session_id(kind, env, stdin);
    if kind.is_draft_session(&id) {
        String::new()
    } else {
        id
    }
}

/// The id the environment or the hook payload names, before judging what it names.
fn payload_session_id(
    kind: AgentKind,
    env: &HashMap<String, String>,
    stdin: Option<&Value>,
) -> String {
    if let Some(v) = stdin {
        for key in [
            "session_id",
            "sessionId",
            "conversation_id",
            "conversationId",
            "thread_id",
            "threadId",
        ] {
            if let Some(s) = v.get(key).and_then(|x| x.as_str()) {
                let s = s.trim();
                if !s.is_empty() {
                    return s.to_string();
                }
            }
        }
    }
    // Codex sets CODEX_THREAD_ID for shell tools. A nested hook inherits the outer thread.
    if kind == AgentKind::Codex {
        return String::new();
    }
    detect::session_id_from_env_map(kind, env).unwrap_or_default()
}

/// 解析工作目录：stdin JSON `cwd` → env 工程目录 → 当前目录。
pub(crate) fn resolve_cwd(env: &HashMap<String, String>, stdin: Option<&Value>) -> Option<String> {
    if let Some(v) = stdin {
        if let Some(s) = v.get("cwd").and_then(|x| x.as_str()) {
            if !s.trim().is_empty() {
                return Some(s.to_string());
            }
        }
    }
    for key in [
        "CURSOR_PROJECT_DIR",
        "GROK_WORKSPACE_ROOT",
        "CLAUDE_PROJECT_DIR",
    ] {
        if let Some(s) = env.get(key) {
            if !s.trim().is_empty() {
                return Some(s.clone());
            }
        }
    }
    std::env::current_dir()
        .ok()
        .map(|p| p.display().to_string())
}

fn resolve_transcript_path(
    kind: AgentKind,
    env: &HashMap<String, String>,
    stdin: Option<&Value>,
) -> Option<String> {
    if let Some(input) = stdin {
        for key in [
            "transcript_path",
            "transcriptPath",
            "session_file",
            "sessionFile",
        ] {
            if let Some(path) = input
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(path.to_string());
            }
        }
    }
    if kind != AgentKind::Pi {
        return None;
    }
    env.get("PI_SESSION_FILE")
        .map(|path| path.trim().to_string())
        .filter(|path| !path.is_empty())
}

/// Read JSON delivered to a hook over stdin.
///
/// Inputs up to 10 MiB keep the original full-JSON behavior. Larger inputs are replayed through a
/// streaming summary parser that retains only lifecycle metadata and ignores large tool bodies.
/// Both paths consume stdin through EOF so the hook caller never sees a broken pipe merely because
/// its payload exceeded our in-memory full-JSON limit.
pub(super) fn read_stdin_json() -> Option<Value> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return None;
    }
    let mut locked = stdin.lock();
    read_stdin_json_from(&mut locked, MAX_HOOK_STDIN_BYTES)
}

fn read_stdin_json_from<R: Read>(reader: &mut R, max_bytes: usize) -> Option<Value> {
    let mut prefix = Vec::new();
    let prefix_result = reader
        .by_ref()
        .take(max_bytes.saturating_add(1) as u64)
        .read_to_end(&mut prefix);
    if prefix_result.is_err() {
        let _ = std::io::copy(reader, &mut std::io::sink());
        return None;
    }

    if prefix.len() <= max_bytes {
        return parse_stdin_bytes(&prefix, max_bytes);
    }

    // Replay the retained prefix, then continue directly from stdin. `IgnoredAny` makes
    // serde_json validate and skip large response/input values without materializing their base64
    // strings or nested JSON in memory. BufReader avoids byte-at-a-time reads from the pipe.
    let replay = Cursor::new(prefix).chain(reader.by_ref());
    let mut replay = BufReader::with_capacity(STREAM_BUFFER_BYTES, replay);
    let summary = serde_json::from_reader::<_, HookInputSummary>(&mut replay).ok();
    // A malformed document may make serde_json return before EOF. Drain whatever remains so the
    // writer still cannot receive SIGPIPE from our size/error handling path.
    let _ = std::io::copy(&mut replay, &mut std::io::sink());
    summary.map(HookInputSummary::into_value)
}

fn parse_stdin_bytes(bytes: &[u8], max_bytes: usize) -> Option<Value> {
    if bytes.len() > max_bytes {
        return None;
    }
    let trimmed = std::str::from_utf8(bytes).ok()?.trim();
    if trimmed.is_empty() {
        return None;
    }
    serde_json::from_str(trimmed).ok()
}

/// Minimal metadata retained when a hook payload is too large for full in-memory parsing.
///
/// Potentially large values use `IgnoredAny`, whose serde_json implementation skips strings and
/// containers in place. The reconstructed `Value` intentionally contains only fields consumed by
/// lifecycle reporting; tool input details and response bodies are not needed to close a
/// PostToolUse activity.
#[derive(Default, Deserialize)]
struct HookInputSummary {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default, rename = "sessionId")]
    session_id_camel: Option<String>,
    #[serde(default)]
    conversation_id: Option<String>,
    #[serde(default, rename = "conversationId")]
    conversation_id_camel: Option<String>,
    #[serde(default)]
    thread_id: Option<String>,
    #[serde(default, rename = "threadId")]
    thread_id_camel: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    hook_event_name: Option<String>,
    #[serde(default, rename = "hookEventName")]
    hook_event_name_camel: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    tool_name: Option<String>,
    #[serde(default, rename = "toolName")]
    tool_name_camel: Option<String>,
    #[serde(default)]
    tool: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    stop_reason: Option<String>,
    #[serde(default)]
    turn_id: Option<String>,
    #[serde(default, rename = "turnId")]
    turn_id_camel: Option<String>,
    #[serde(default, rename = "promptId")]
    prompt_id: Option<String>,
    #[serde(default)]
    generation_id: Option<String>,
    #[serde(default, rename = "generationId")]
    generation_id_camel: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default, rename = "cancelledBy")]
    cancelled_by: Option<String>,
    #[serde(default, rename = "subagentType")]
    subagent_type: Option<String>,
    #[serde(default)]
    agent_id: Option<String>,
    #[serde(default)]
    agent_type: Option<String>,
    #[serde(default, alias = "errorDetails", alias = "reasonDetails")]
    error_details: Option<String>,
    #[serde(default)]
    control_operation_id: Option<String>,
    #[serde(default)]
    transcript_path: Option<String>,
    #[serde(default, rename = "transcriptPath")]
    transcript_path_camel: Option<String>,

    #[serde(default)]
    tool_input: Option<IgnoredAny>,
    #[serde(default, rename = "toolInput")]
    tool_input_camel: Option<IgnoredAny>,
    #[serde(default)]
    input: Option<IgnoredAny>,
    #[serde(default)]
    arguments: Option<IgnoredAny>,
    #[serde(default)]
    tool_calls: Option<IgnoredAny>,

    #[serde(default)]
    tool_response: Option<IgnoredAny>,
    #[serde(default)]
    tool_result: Option<IgnoredAny>,
    #[serde(default)]
    tool_output: Option<IgnoredAny>,
    #[serde(default)]
    function_call_output: Option<IgnoredAny>,
    #[serde(default)]
    response: Option<IgnoredAny>,
    #[serde(default)]
    output: Option<IgnoredAny>,
}

impl HookInputSummary {
    fn into_value(self) -> Value {
        let mut map = serde_json::Map::new();

        let thread_id = self.thread_id.or(self.thread_id_camel);
        let session_id = self
            .session_id
            .or(self.session_id_camel)
            .or(self.conversation_id)
            .or(self.conversation_id_camel);
        if session_id.is_some() {
            insert_summary_string(&mut map, "session_id", session_id);
            insert_summary_string(&mut map, "thread_id", thread_id);
        } else {
            insert_summary_string(&mut map, "session_id", thread_id);
        }
        insert_summary_string(&mut map, "cwd", self.cwd);
        insert_summary_string(
            &mut map,
            "hook_event_name",
            self.hook_event_name.or(self.hook_event_name_camel),
        );
        insert_summary_string(&mut map, "source", self.source);
        insert_summary_string(
            &mut map,
            "tool_name",
            self.tool_name.or(self.tool_name_camel).or(self.tool),
        );
        insert_summary_string(&mut map, "status", self.status);
        insert_summary_string(&mut map, "stop_reason", self.stop_reason);
        insert_summary_string(
            &mut map,
            "turn_id",
            self.turn_id
                .or(self.turn_id_camel)
                .or(self.prompt_id)
                .or(self.generation_id)
                .or(self.generation_id_camel),
        );
        insert_summary_string(&mut map, "reason", self.reason);
        insert_summary_string(&mut map, "error", self.error);
        insert_summary_string(&mut map, "cancelledBy", self.cancelled_by);
        insert_summary_string(&mut map, "subagentType", self.subagent_type);
        insert_summary_string(&mut map, "agent_id", self.agent_id);
        insert_summary_string(&mut map, "agent_type", self.agent_type);
        insert_summary_string(&mut map, "error_details", self.error_details);
        insert_summary_string(&mut map, "control_operation_id", self.control_operation_id);
        insert_summary_string(
            &mut map,
            "transcript_path",
            self.transcript_path.or(self.transcript_path_camel),
        );

        if [
            self.tool_input,
            self.tool_input_camel,
            self.input,
            self.arguments,
            self.tool_calls,
        ]
        .into_iter()
        .any(|field| field.is_some())
        {
            map.insert("tool_input".to_string(), Value::Object(Default::default()));
            map.insert("toolInputTruncated".to_string(), Value::Bool(true));
        }
        if [
            self.tool_response,
            self.tool_result,
            self.tool_output,
            self.function_call_output,
            self.response,
            self.output,
        ]
        .into_iter()
        .any(|field| field.is_some())
        {
            map.insert("tool_response".to_string(), Value::Bool(true));
        }

        Value::Object(map)
    }
}

fn insert_summary_string(
    map: &mut serde_json::Map<String, Value>,
    key: &str,
    value: Option<String>,
) {
    if let Some(value) = value {
        map.insert(key.to_string(), Value::String(value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn claude_compat_hooks_are_skipped_but_nested_claude_runs() {
        let mut env = HashMap::from([
            ("CURSOR_AGENT".into(), "1".into()),
            ("CLAUDE_PROJECT_DIR".into(), "/project".into()),
        ]);
        assert!(should_skip(AgentKind::Claude, &env));
        env.insert("CLAUDECODE".into(), "1".into());
        assert!(!should_skip(AgentKind::Claude, &env));

        let mut env = HashMap::from([
            ("GROK_SESSION_ID".into(), "outer".into()),
            ("GROK_HOOK_EVENT".into(), "Stop".into()),
        ]);
        assert!(should_skip(AgentKind::Claude, &env));
        env.insert("CLAUDECODE".into(), "1".into());
        assert!(should_skip(AgentKind::Claude, &env));
        env.remove("GROK_HOOK_EVENT");
        assert!(!should_skip(AgentKind::Claude, &env));
    }

    #[test]
    fn grok_compat_hooks_are_skipped_but_nested_cursor_runs() {
        let mut env = HashMap::from([("GROK_SESSION_ID".into(), "outer".into())]);
        assert!(should_skip(AgentKind::Cursor, &env));
        env.insert("CURSOR_AGENT".into(), "1".into());
        assert!(!should_skip(AgentKind::Cursor, &env));
        env.insert("GROK_HOOK_EVENT".into(), "Stop".into());
        assert!(should_skip(AgentKind::Cursor, &env));
        env.insert("GROK_HOOK_EVENT".into(), "  ".into());
        assert!(!should_skip(AgentKind::Cursor, &env));
    }

    #[test]
    fn inherited_loader_markers_never_skip_other_hook_families() {
        for key in ["GROK_SESSION_ID", "GROK_WORKSPACE_ROOT", "CURSOR_AGENT"] {
            let env = HashMap::from([(key.into(), "1".into())]);
            for kind in [
                AgentKind::Codex,
                AgentKind::Pi,
                AgentKind::Dsh,
                AgentKind::Antigravity,
                AgentKind::Grok,
            ] {
                assert!(!should_skip(kind, &env), "{kind:?} with {key}");
            }
        }
    }

    #[test]
    fn hook_session_id_prefers_stdin_and_ignores_inherited_codex_threads() {
        for (kind, key) in [
            (AgentKind::Codex, "thread_id"),
            (AgentKind::Claude, "session_id"),
            (AgentKind::Cursor, "conversation_id"),
            (AgentKind::Grok, "conversationId"),
            (AgentKind::Pi, "sessionId"),
            (AgentKind::Dsh, "threadId"),
        ] {
            let env = HashMap::from([(detect::session_id_env_var(kind).into(), "outer".into())]);
            let input = json!({key: " child "});
            assert_eq!(
                resolve_session_id(kind, &env, Some(&input)),
                "child",
                "{kind:?}"
            );
            let fallback = if kind == AgentKind::Codex {
                ""
            } else {
                "outer"
            };
            for stdin in [None, Some(&json!({})), Some(&json!({"session_id": " "}))] {
                assert_eq!(resolve_session_id(kind, &env, stdin), fallback, "{kind:?}");
            }
        }
    }

    #[test]
    fn transcript_path_prefers_stdin_and_limits_env_fallback_to_pi() {
        let env = HashMap::from([("PI_SESSION_FILE".into(), "/outer.jsonl".into())]);
        for key in [
            "transcript_path",
            "transcriptPath",
            "session_file",
            "sessionFile",
        ] {
            let input = json!({key: "/child.jsonl"});
            assert_eq!(
                resolve_transcript_path(AgentKind::Pi, &env, Some(&input)).as_deref(),
                Some("/child.jsonl")
            );
        }
        for stdin in [None, Some(&json!({}))] {
            assert_eq!(
                resolve_transcript_path(AgentKind::Pi, &env, stdin).as_deref(),
                Some("/outer.jsonl")
            );
            for kind in [AgentKind::Codex, AgentKind::Claude] {
                assert_eq!(resolve_transcript_path(kind, &env, stdin), None);
            }
        }
    }

    /// Cursor fires hooks for the composer that holds an unsent draft (its `empty-state-draft`
    /// went out on every window start). None of those is a conversation.
    #[test]
    fn cursor_draft_composers_resolve_to_no_session() {
        let env_var = detect::session_id_env_var(AgentKind::Cursor);
        for draft in [
            "empty-state-draft",
            "tile-draft-7",
            "draft-123e4567-e89b-12d3-a456-426614174000",
        ] {
            for key in [
                "session_id",
                "sessionId",
                "conversation_id",
                "conversationId",
            ] {
                let input = json!({ key: draft });
                let resolved = resolve_session_id(AgentKind::Cursor, &HashMap::new(), Some(&input));
                assert_eq!(resolved, "", "{key}={draft}");
            }
            let env = HashMap::from([(env_var.to_string(), draft.to_string())]);
            assert_eq!(
                resolve_session_id(AgentKind::Cursor, &env, None),
                "",
                "{draft}"
            );
        }
    }

    #[test]
    fn real_conversations_and_other_agents_keep_their_identity() {
        let none = HashMap::new();
        for id in [
            "123e4567-e89b-12d3-a456-426614174000",
            "draft-notes",
            "molten-1",
        ] {
            let input = json!({ "conversation_id": id });
            assert_eq!(
                resolve_session_id(AgentKind::Cursor, &none, Some(&input)),
                id
            );
        }
        let input = json!({ "session_id": "empty-state-draft" });
        for kind in AgentKind::ALL {
            if kind != AgentKind::Cursor {
                assert_eq!(
                    resolve_session_id(kind, &none, Some(&input)),
                    "empty-state-draft",
                    "{kind:?}"
                );
            }
        }
    }

    #[test]
    fn hook_stdin_parser_rejects_empty_malformed_invalid_utf8_and_oversize() {
        assert!(parse_stdin_bytes(b"", 64).is_none());
        assert!(parse_stdin_bytes(b"not json", 64).is_none());
        assert!(parse_stdin_bytes(&[0xff], 64).is_none());
        assert!(parse_stdin_bytes(&[b' '; 65], 64).is_none());
        assert_eq!(
            parse_stdin_bytes(br#" {"session_id":"s1"} "#, 64).unwrap()["session_id"],
            "s1"
        );
    }

    #[test]
    fn oversized_post_tool_input_is_drained_and_summarized() {
        let payload = serde_json::to_vec(&json!({
            "session_id": "session-large",
            "cwd": "/tmp/project",
            "hook_event_name": "PostToolUse",
            "tool_name": "view_image",
            "tool_input": {"path": "/tmp/large.png"},
            "tool_response": format!("data:image/png;base64,{}", "A".repeat(4_096)),
            "tool_use_id": "call-1"
        }))
        .unwrap();
        let mut reader = Cursor::new(payload.as_slice());

        let parsed = read_stdin_json_from(&mut reader, 128).unwrap();

        assert_eq!(reader.position(), payload.len() as u64);
        assert_eq!(parsed["session_id"], "session-large");
        assert_eq!(parsed["cwd"], "/tmp/project");
        assert_eq!(parsed["hook_event_name"], "PostToolUse");
        let tool = extract_tool(Some(&parsed)).unwrap();
        assert_eq!(tool.name, "view_image");
        assert_eq!(tool.phase, ToolPhase::Post);
        assert_eq!(tool.object, None);
    }

    #[test]
    fn small_hook_input_preserves_full_tool_details() {
        let payload = serde_json::to_vec(&json!({
            "session_id": "session-small",
            "hook_event_name": "PreToolUse",
            "tool_name": "Shell",
            "tool_input": {"command": "cargo test"}
        }))
        .unwrap();
        let mut reader = Cursor::new(payload.as_slice());

        let parsed = read_stdin_json_from(&mut reader, 1_024).unwrap();
        let tool = extract_tool(Some(&parsed)).unwrap();

        assert_eq!(tool.phase, ToolPhase::Pre);
        assert_eq!(tool.object.as_deref(), Some("cargo test"));
    }

    #[test]
    fn oversized_summary_preserves_heuristic_phase_markers() {
        for (field, expected) in [
            ("tool_input", ToolPhase::Pre),
            ("tool_response", ToolPhase::Post),
        ] {
            let payload = serde_json::to_vec(&json!({
                "session_id": "session-phase",
                "tool_name": "custom_tool",
                (field): "A".repeat(4_096)
            }))
            .unwrap();
            let mut reader = Cursor::new(payload.as_slice());

            let parsed = read_stdin_json_from(&mut reader, 128).unwrap();
            assert_eq!(extract_tool(Some(&parsed)).unwrap().phase, expected);
        }
    }

    /// A huge Stop payload (a long last message) is summarized, and the summary must still say
    /// whether the turn failed.
    #[test]
    fn oversized_stop_payloads_keep_their_failure_markers() {
        for (kind, fields) in [
            (AgentKind::Claude, json!({"hook_event_name": "StopFailure"})),
            (AgentKind::Cursor, json!({"status": "error"})),
            (AgentKind::Pi, json!({"stop_reason": "error"})),
        ] {
            let mut payload = fields;
            payload["session_id"] = json!("session-stop");
            payload["last_assistant_message"] = json!("A".repeat(4_096));
            let bytes = serde_json::to_vec(&payload).unwrap();
            let mut reader = Cursor::new(bytes.as_slice());

            let parsed = read_stdin_json_from(&mut reader, 128).unwrap();
            assert!(super::super::stop::turn_failed(kind, &parsed), "{kind:?}");
        }
    }

    #[test]
    fn oversized_cancellation_preserves_the_native_round_and_reason() {
        for (kind, fields) in [
            (
                AgentKind::Grok,
                json!({"hookEventName":"StopCancelled", "promptId":"round", "reason":"max_turns", "cancelledBy":"runtime"}),
            ),
            (
                AgentKind::Cursor,
                json!({"generationId":"round", "status":"aborted"}),
            ),
        ] {
            let mut input = fields;
            input["tool_response"] = json!("x".repeat(4096));
            let bytes = serde_json::to_vec(&input).unwrap();
            let value = read_stdin_json_from(&mut Cursor::new(bytes), 128).unwrap();
            let observation = super::super::result::observation(
                kind,
                super::super::LifecycleEvent::TurnEnd,
                Some(&value),
            );
            assert_eq!(observation.turn_id.as_deref(), Some("round"));
            let outcome = observation.result.unwrap().outcome;
            assert_eq!(
                outcome,
                if kind == AgentKind::Grok {
                    super::super::result::TurnOutcome::Incomplete
                } else {
                    super::super::result::TurnOutcome::Interrupted
                }
            );
        }
    }

    #[test]
    fn malformed_oversized_input_is_still_drained() {
        let payload = format!("{{not-json:{}", "x".repeat(4_096));
        let mut reader = Cursor::new(payload.as_bytes());

        assert!(read_stdin_json_from(&mut reader, 64).is_none());
        assert_eq!(reader.position(), payload.len() as u64);
    }

    #[test]
    fn full_json_limit_is_ten_mib() {
        assert_eq!(MAX_HOOK_STDIN_BYTES, 10 * 1024 * 1024);
    }

    #[test]
    fn phase_pre_from_tool_input() {
        let v = json!({"tool_name":"Shell","tool_input":{"command":"cargo test"}});
        assert_eq!(detect_phase(&v), Some(ToolPhase::Pre));
        let t = extract_tool(Some(&v)).unwrap();
        assert_eq!(t.phase, ToolPhase::Pre);
        assert_eq!(t.name, "Shell");
        assert_eq!(t.object.as_deref(), Some("cargo test"));
    }

    #[test]
    fn phase_post_from_response_field() {
        let v = json!({"tool_name":"Read","tool_input":{"file_path":"/a/b.rs"},"tool_response":{"ok":true}});
        assert_eq!(detect_phase(&v), Some(ToolPhase::Post));
        assert_eq!(extract_tool(Some(&v)).unwrap().phase, ToolPhase::Post);
    }

    const ROOT: &str = "00000000-0000-4000-8000-000000000001";
    const CHILD: &str = "00000000-0000-4000-8000-000000000002";

    fn codex_post_tool_use() -> Value {
        json!({"session_id": ROOT, "hook_event_name": "PostToolUse", "tool_name": "Shell", "tool_response": "ok"})
    }

    #[test]
    fn codex_poll_phase_and_observation_reuse_the_hook_classification() {
        use super::super::{result, LifecycleEvent::Activity};
        let kind = AgentKind::Codex;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout.jsonl");
        let mut input = codex_post_tool_use();
        input["transcript_path"] = json!(path);
        let subagent = result::is_subagent_event(kind, &input);
        assert!(!subagent);

        // A header appearing later must not change the decision halfway through the hook.
        let meta = json!({"type": "session_meta", "payload": {"thread_source": "subagent"}});
        std::fs::write(&path, format!("{meta}\n")).unwrap();
        assert_eq!(
            poll_phase_for_session(kind, Activity, Some(&input)),
            Some(ToolPhase::Post)
        );
        let observed = result::observation_with_subagent(kind, Activity, Some(&input), subagent);
        assert!(!observed.subagent);
        assert!(polls_for_interjection(kind, Activity, Some(&input)).is_none());
    }

    #[test]
    fn codex_subagent_post_tool_use_never_polls_for_interjection() {
        use super::super::LifecycleEvent::Activity;
        let poll = |input: &Value| polls_for_interjection(AgentKind::Codex, Activity, Some(input));
        let root = codex_post_tool_use();
        assert_eq!(poll(&root), Some(ToolPhase::Post));
        for (key, value) in [
            ("agent_id", json!(CHILD)),
            ("agent_type", json!("worker")),
            ("thread_id", json!(CHILD)),
            (
                "transcript_path",
                json!(format!("/tmp/rollout-2026-12-26T10-00-00-{CHILD}.jsonl")),
            ),
        ] {
            let mut input = root.clone();
            input[key] = value;
            assert_eq!(poll(&input), None, "{input}");
        }
    }

    #[test]
    fn oversized_codex_subagent_payload_retains_agent_type_and_distinct_thread_id() {
        use super::super::LifecycleEvent::Activity;
        let max_bytes = 1024;
        for (key, value) in [("agent_type", "worker"), ("thread_id", CHILD)] {
            let mut input = codex_post_tool_use();
            input[key] = json!(value);
            input["tool_response"] = json!("x".repeat(64 * max_bytes));
            let bytes = serde_json::to_vec(&input).unwrap();
            let summary = read_stdin_json_from(&mut bytes.as_slice(), max_bytes).unwrap();
            assert_eq!(summary["session_id"], ROOT);
            assert_eq!(summary["hook_event_name"], "PostToolUse");
            assert_eq!(summary[key], value, "{summary}");
            assert_eq!(
                polls_for_interjection(AgentKind::Codex, Activity, Some(&summary)),
                None,
                "{summary}"
            );
        }
    }

    #[test]
    fn only_the_sessions_own_supported_tool_phases_poll() {
        use super::super::LifecycleEvent::{Activity, TurnEnd};
        let pre = json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "Bash",
            "tool_input": {"command": "ls"},
        });
        let post = json!({
            "hook_event_name": "PostToolUse",
            "tool_name": "Bash",
            "tool_input": {"command": "ls"},
            "tool_response": {"ok": true},
        });
        let mut inside_a_subagent = pre.clone();
        inside_a_subagent["agent_id"] = json!("ab68");

        for kind in [
            AgentKind::Claude,
            AgentKind::Codex,
            AgentKind::Grok,
            AgentKind::Pi,
            AgentKind::Cursor,
            AgentKind::Dsh,
        ] {
            assert_eq!(
                polls_for_interjection(kind, Activity, Some(&pre)),
                (kind != AgentKind::Codex).then_some(ToolPhase::Pre)
            );
            assert_eq!(
                polls_for_interjection(kind, Activity, Some(&post)),
                matches!(kind, AgentKind::Claude | AgentKind::Grok | AgentKind::Codex)
                    .then_some(ToolPhase::Post)
            );
        }
        // A sub-agent's tool call belongs to the sub-agent: the message stays queued for the
        // main agent instead of being denied into the wrong conversation.
        assert!(
            polls_for_interjection(AgentKind::Claude, Activity, Some(&inside_a_subagent)).is_none()
        );
        assert!(polls_for_interjection(AgentKind::Claude, TurnEnd, Some(&pre)).is_none());
        assert!(polls_for_interjection(AgentKind::Claude, Activity, None).is_none());
        inside_a_subagent["subagentType"] = json!("child");
        assert!(
            polls_for_interjection(AgentKind::Grok, Activity, Some(&inside_a_subagent)).is_none()
        );
    }

    #[test]
    fn explicit_hook_event_name_wins() {
        // 显式事件名优先于「有 tool_input 像 pre」的启发式。
        let v = json!({"hook_event_name":"PostToolUse","tool_name":"Read","tool_input":{}});
        assert_eq!(detect_phase(&v), Some(ToolPhase::Post));
    }

    #[test]
    fn no_tool_fields_is_none() {
        let v = json!({"session_id":"s","cwd":"/x"});
        assert_eq!(detect_phase(&v), None);
        assert!(extract_tool(Some(&v)).is_none());
    }

    #[test]
    fn pre_without_name_degrades() {
        let v = json!({"tool_input":{"command":"ls"}});
        assert_eq!(detect_phase(&v), Some(ToolPhase::Pre));
        assert!(extract_tool(Some(&v)).is_none());
    }

    #[test]
    fn lossless_outputs_match_the_host_schemas() {
        let entries = [crate::models::Interjection {
            message: "change direction".into(),
            ..Default::default()
        }];
        for kind in [AgentKind::Claude, AgentKind::Grok, AgentKind::Codex] {
            for (phase, name) in [
                (ToolPhase::Pre, "PreToolUse"),
                (ToolPhase::Post, "PostToolUse"),
            ] {
                if kind == AgentKind::Codex && phase == ToolPhase::Pre {
                    continue;
                }
                let context = crate::prompts::interject_lossless_context(&entries);
                assert!(context.contains("change direction") && !context.contains("blocked"));
                assert_eq!(
                    interjection_json(kind, phase, &entries),
                    json!({"hookSpecificOutput":{"hookEventName":name,"additionalContext":context}})
                );
            }
        }
        let long = [crate::models::Interjection {
            message: "🌍".repeat(11_000),
            ..Default::default()
        }];
        let result = interjection_json(AgentKind::Grok, ToolPhase::Post, &long);
        assert_eq!(
            result["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            10_000
        );
    }

    #[test]
    fn deny_json_cursor_shape() {
        let v = interjection_json(
            AgentKind::Cursor,
            ToolPhase::Pre,
            &[crate::models::Interjection {
                message: "停一下".into(),
                ..Default::default()
            }],
        );
        assert_eq!(v["permission"], "deny");
        // live 实测：Cursor 喂回模型的拒绝理由取自 user_message（agent_message 未见消费）——
        // 两字段须同为完整协议文本，缺一即丢话。
        let user_msg = v["user_message"].as_str().unwrap();
        assert!(user_msg.starts_with("[USER INTERJECTION]"));
        assert!(user_msg.contains("停一下"));
        assert_eq!(v["agent_message"], v["user_message"]);
        assert!(
            v.get("hookSpecificOutput").is_none(),
            "不应混入 Claude 字段"
        );
    }

    #[test]
    fn deny_json_pi_extension_shape() {
        let value = interjection_json(
            AgentKind::Pi,
            ToolPhase::Pre,
            &[crate::models::Interjection {
                message: "change direction".into(),
                ..Default::default()
            }],
        );
        assert_eq!(value["block"], true);
        let reason = value["reason"].as_str().unwrap();
        assert!(reason.starts_with("[USER INTERJECTION]"));
        assert!(reason.contains("change direction"));
        assert!(value.get("hookSpecificOutput").is_none());
    }

    #[test]
    fn cursor_pre_tool_guard_denies_post_end_and_background_shells_while_allowing_foreground() {
        let dir = tempfile::tempdir().unwrap();
        let state_dir = dir.path();
        let sid = "cursor-guard-s1";
        let transcript = dir.path().join("tx.jsonl");
        std::fs::write(
            &transcript,
            "{\"role\":\"user\",\"content\":\"hi\"}\n{\"role\":\"assistant\",\"content\":\"done\"}\n",
        )
        .unwrap();
        let lookup = |_: &str| Some(transcript.clone());

        // 1. Native BackgroundShell (missing timeout) is denied.
        let native_bg = json!({
            "hook_event_name": "preToolUse",
            "tool_name": "Shell",
            "tool_input": {"command": "npm run dev"}
        });
        let CursorPreToolGuard::DeniedBackgroundShell(deny_bg) = cursor_pre_tool_guard_in(
            state_dir,
            sid,
            None,
            None,
            Some(&native_bg),
            "AskHuman",
            &lookup,
        ) else {
            panic!("native BackgroundShell should be denied");
        };
        assert_eq!(deny_bg["permission"], "deny");
        assert_eq!(deny_bg["agent_message"], deny_bg["user_message"]);
        assert!(deny_bg["user_message"]
            .as_str()
            .unwrap()
            .contains("AskHuman __bg start"));

        // 2. Foreground `&` escape without wait is denied.
        let fg_escape = json!({
            "hook_event_name": "preToolUse",
            "tool_name": "Shell",
            "tool_input": {"command": "sleep 10 &", "timeout": 30000}
        });
        let CursorPreToolGuard::DeniedBackgroundShell(deny_escape) = cursor_pre_tool_guard_in(
            state_dir,
            sid,
            None,
            None,
            Some(&fg_escape),
            "AskHuman",
            &lookup,
        ) else {
            panic!("foreground unawaited & escape should be denied");
        };
        assert_eq!(deny_escape["permission"], "deny");
        assert!(deny_escape["user_message"]
            .as_str()
            .unwrap()
            .contains("unawaited background launch"));

        // 3. Foreground synchronous commands (`cargo test` and `a & b & wait`) pass through.
        for cmd in ["cargo test", "sleep 1 & sleep 2 & wait"] {
            let fg_sync = json!({
                "hook_event_name": "preToolUse",
                "tool_name": "Shell",
                "tool_input": {"command": cmd, "timeout": 30000}
            });
            assert_eq!(
                cursor_pre_tool_guard_in(
                    state_dir,
                    sid,
                    None,
                    None,
                    Some(&fg_sync),
                    "AskHuman",
                    &lookup,
                ),
                CursorPreToolGuard::Allow,
                "expected pass-through for {cmd}"
            );
        }

        // 4. B1+ post-end wakeup denies ANY tool (including Read / MCP:foo).
        crate::cursor_bg::mark_session_ended_with_transcript_in(
            state_dir,
            sid,
            Some("turn-1"),
            Some(&transcript),
        );
        for tool in [
            json!({"hook_event_name": "preToolUse", "tool_name": "Read", "tool_input": {"path": "/tmp/a"}}),
            json!({"hook_event_name": "preToolUse", "tool_name": "MCP:foo", "tool_input": {}}),
        ] {
            let CursorPreToolGuard::BlockedPostEnd {
                deny: Some(deny_post),
            } = cursor_pre_tool_guard_in(
                state_dir,
                sid,
                None,
                None,
                Some(&tool),
                "AskHuman",
                &lookup,
            )
            else {
                panic!("post-end wakeup should deny any tool");
            };
            assert_eq!(deny_post["permission"], "deny");
            assert_eq!(deny_post["agent_message"], deny_post["user_message"]);
            assert!(deny_post["user_message"]
                .as_str()
                .unwrap()
                .starts_with("[cursor_away_report_saved]"));
            assert!(deny_post["user_message"]
                .as_str()
                .unwrap()
                .contains(crate::prompts::USER_CONFIRMED_END_TURN_MARKER));
        }

        // Direct AskHuman `ask` / `whats_next` MCP and lone literal CLI handoff calls print no
        // hook denial so the MCP/CLI wakeup guard can deliver a clean success receipt, while still
        // staying marked `BlockedPostEnd` so lifecycle reporting and interjection polling stay off.
        // `whats_next` is the old tool of the handoff, `async` the old name of `no_reply`.
        for direct_handoff in [
            json!({"hook_event_name": "preToolUse", "tool_name": "MCP:whats_next", "tool_input": {"message": "done"}}),
            json!({"hook_event_name": "preToolUse", "tool_name": "MCP:ask", "tool_input": {"message": "done", "whats_next": {}}}),
            json!({"hook_event_name": "preToolUse", "tool_name": "MCP:ask", "tool_input": {"message": "note", "no_reply": true}}),
            json!({"hook_event_name": "preToolUse", "tool_name": "MCP:ask", "tool_input": {"message": "note", "async": true}}),
            json!({"hook_event_name": "preToolUse", "tool_name": "Shell", "tool_input": {"command": "AskHuman --whats-next 'done'", "timeout": 86400000}}),
        ] {
            assert_eq!(
                cursor_pre_tool_guard_in(
                    state_dir,
                    sid,
                    None,
                    None,
                    Some(&direct_handoff),
                    "AskHuman",
                    &lookup,
                ),
                CursorPreToolGuard::BlockedPostEnd { deny: None },
                "expected direct AskHuman handoff to suppress Activity without hook deny: {direct_handoff}"
            );
        }
    }

    /// Regression for the incident where a stale marker plus a rebuilt transcript made `preToolUse`
    /// deny every tool call of a turn the human had started, telling the agent to stop.
    #[test]
    fn cursor_pre_tool_guard_does_not_deny_a_turn_after_the_transcript_was_rebuilt() {
        let dir = tempfile::tempdir().unwrap();
        let state_dir = dir.path();
        let sid = "cursor-guard-rebuilt";
        let transcript = dir.path().join("rebuilt.jsonl");
        let history = concat!(
            r#"{"role":"user","message":{"content":[{"type":"text","text":"<user_query>first task</user_query>"}]}}"#,
            "\n",
            r#"{"role":"assistant","message":{"content":[{"type":"text","text":"done"}]}}"#,
            "\n",
        );
        let turn_ended = "{\"type\":\"turn_ended\",\"status\":\"success\"}\n";
        std::fs::write(&transcript, format!("{history}{turn_ended}")).unwrap();
        crate::cursor_bg::mark_session_ended_with_transcript_in(
            state_dir,
            sid,
            Some("turn-1"),
            Some(&transcript),
        );

        // Cursor rebuilds the file without the status record and appends the human's next prompt.
        std::fs::remove_file(&transcript).unwrap();
        let human = r#"{"role":"user","message":{"content":[{"type":"text","text":"<timestamp>Thu</timestamp>\n<user_query>second task, please continue</user_query>"}]}}"#;
        std::fs::write(&transcript, format!("{history}{human}\n")).unwrap();

        let lookup = |_: &str| Some(transcript.clone());
        let read_tool = json!({
            "hook_event_name": "preToolUse",
            "tool_name": "Read",
            "tool_input": {"path": "/tmp/a"}
        });
        assert_eq!(
            cursor_pre_tool_guard_in(
                state_dir,
                sid,
                None,
                None,
                Some(&read_tool),
                "AskHuman",
                &lookup,
            ),
            CursorPreToolGuard::Allow,
            "a human turn on a rebuilt transcript must not be denied"
        );
        assert!(!crate::cursor_bg::is_session_ended_in(state_dir, sid));
    }

    #[test]
    fn the_cursor_pre_tool_protections_need_the_switch_and_a_tool_call_of_the_session() {
        use super::super::LifecycleEvent::{Activity, TurnEnd};
        let pre = json!({"hook_event_name": "preToolUse", "tool_name": "Shell"});
        let post = json!({"hook_event_name": "postToolUse", "tool_name": "Shell"});
        let applies = |agent, event, stdin: Option<&Value>, switch| {
            cursor_pre_tool_protection_applies(agent, event, stdin, || switch)
        };

        assert!(applies(AgentKind::Cursor, Activity, Some(&pre), true));
        // The switch is off.
        assert!(!applies(AgentKind::Cursor, Activity, Some(&pre), false));
        // Not a call about to run.
        assert!(!applies(AgentKind::Cursor, Activity, Some(&post), true));
        assert!(!applies(AgentKind::Cursor, Activity, None, true));
        assert!(!applies(AgentKind::Cursor, TurnEnd, Some(&pre), true));
        // Not Cursor.
        assert!(!applies(AgentKind::Claude, Activity, Some(&pre), true));

        // The config is read only for a call that could use the answer.
        let read = std::cell::Cell::new(false);
        let reads = |agent, event, stdin: Option<&Value>| {
            read.set(false);
            cursor_pre_tool_protection_applies(agent, event, stdin, || {
                read.set(true);
                true
            });
            read.get()
        };
        assert!(reads(AgentKind::Cursor, Activity, Some(&pre)));
        assert!(!reads(AgentKind::Cursor, Activity, Some(&post)));
        assert!(!reads(AgentKind::Claude, Activity, Some(&pre)));
        assert!(!reads(AgentKind::Cursor, TurnEnd, Some(&pre)));
    }

    fn handback_call(tool: &str, command: &str, timeout_ms: Option<u64>) -> Value {
        let mut input = json!({"command": command});
        if let Some(ms) = timeout_ms {
            input["timeout"] = json!(ms);
        }
        json!({"hook_event_name": "preToolUse", "tool_name": tool, "tool_input": input})
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_long_pure_shell_call_is_answered_with_the_rewritten_command() {
        let dir = tempfile::tempdir().unwrap();
        let exe = std::path::Path::new("/Applications/AskHuman.app/Contents/MacOS/AskHuman");
        let answer = |call: &Value| {
            cursor_handback_answer_in(dir.path(), exe, "sess-1", Some("/work"), Some(call))
        };

        let call = handback_call("Shell", "cargo test 2>&1 | tail -n 5", Some(45_000));
        let value = answer(&call).expect("a rewrite");
        assert_eq!(value["updated_input"]["timeout"], 60_000);
        let rewritten = value["updated_input"]["command"].as_str().unwrap();
        assert!(
            rewritten.contains("cargo test 2>&1 | tail -n 5"),
            "{rewritten}"
        );
        assert!(rewritten.contains("__bg handback await"), "{rewritten}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_job_remembers_the_directory_the_call_asked_for_else_the_sessions() {
        fn recorded_cwd(root: &std::path::Path) -> String {
            let mut pending = vec![root.to_path_buf()];
            while let Some(dir) = pending.pop() {
                for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        pending.push(path);
                    } else if path.file_name().is_some_and(|name| name == "spec.json") {
                        let spec: Value =
                            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
                        return spec["cwd"].as_str().unwrap().to_string();
                    }
                }
            }
            panic!("no job spec under {}", root.display());
        }

        let exe = std::path::Path::new("/Applications/AskHuman.app/Contents/MacOS/AskHuman");
        for (asked, expected) in [(Some("/asked"), "/asked"), (None, "/session")] {
            let dir = tempfile::tempdir().unwrap();
            let mut call = handback_call("Shell", "cargo test", Some(45_000));
            if let Some(asked) = asked {
                call["tool_input"]["cwd"] = json!(asked);
            }
            cursor_handback_answer_in(dir.path(), exe, "sess-1", Some("/session"), Some(&call))
                .expect("a rewrite");
            assert_eq!(recorded_cwd(dir.path()), expected);
        }
    }

    #[test]
    fn timeout_only_and_unmodified_calls_create_no_job() {
        let dir = tempfile::tempdir().unwrap();
        let exe = std::path::Path::new("/Applications/AskHuman.app/Contents/MacOS/AskHuman");
        let answer = |call: Option<&Value>| {
            cursor_handback_answer_in(dir.path(), exe, "sess-1", Some("/work"), call)
        };

        assert!(answer(None).is_none());
        // Not a shell call.
        for tool in ["Read", "Write", "Task", "Grep"] {
            let call = handback_call(tool, "cargo test", Some(45_000));
            assert!(answer(Some(&call)).is_none(), "{tool}");
        }
        // Native background shell.
        for timeout in [None, Some(0)] {
            let call = handback_call("Shell", "cargo test", timeout);
            assert!(answer(Some(&call)).is_none(), "{timeout:?}");
        }
        // The shell must receive only a new timeout, preserving all other input fields.
        #[cfg(target_os = "macos")]
        for (command, ms, new_ms) in [
            ("cargo test", 10_000, 20_000),
            ("check && AskHuman __bg start -- make", 3_000, 20_000),
            ("export CI=1; cargo test", 45_000, 90_000),
        ] {
            let call = handback_call("Shell", command, Some(ms));
            assert_eq!(
                answer(Some(&call)),
                Some(json!({"updated_input":{"timeout":new_ms}}))
            );
        }
        for command in ["cargo test &", "AskHuman ask question"] {
            let call = handback_call("Shell", command, Some(45_000));
            assert!(answer(Some(&call)).is_none(), "{command}");
        }
        // The hook was given a cut-off command.
        let mut truncated = handback_call("Shell", "cargo test", Some(45_000));
        truncated["toolInputTruncated"] = json!(true);
        assert!(answer(Some(&truncated)).is_none());
        // Input that is not an object with a command.
        for call in [
            json!({"tool_name": "Shell"}),
            json!({"tool_name": "Shell", "tool_input": {"timeout": 45_000}}),
            json!({"tool_name": "Shell", "tool_input": {"command": 7, "timeout": 45_000}}),
        ] {
            assert!(answer(Some(&call)).is_none(), "{call}");
        }
        // A call that is left alone makes no job directory.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
