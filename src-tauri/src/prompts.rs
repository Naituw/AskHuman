//! CLI 调用参考提示词（供设置界面展示与复制）。
//!
//! 该提示词始终为英文（面向 AI 的契约），且**不内嵌** help 文本，
//! 而是指引 AI 执行 `<prog> --agent-help` 获取实时、随界面语言本地化的用法。
//!
//! 协作风格（aligned / autonomous / custom）见 `docs/specs/collaboration-style.md`：
//! 通道纪律固定；`Interview…` / 改方案确认段随配置替换。

use crate::agents::AgentKind;
use crate::config::{AppConfig, CollaborationStyle};
use crate::models::{FileAttachment, Interjection};

pub const USER_CONFIRMED_END_TURN_MARKER: &str = "[user_confirmed_end_turn]";
pub const NO_REPLY_MESSAGE_DELIVERED_MARKER: &str = "[no_reply_message_delivered]";

/// What a note's sender (`--no-reply` / `no_reply`) is told once the note is delivered.
pub fn no_reply_message_receipt(note_id: &str) -> String {
    format!(
        "{NO_REPLY_MESSAGE_DELIVERED_MARKER}\nnote_id: {note_id}\n{}",
        concat!(
            "Your message was delivered to the user. No reply is expected from this call: continue your work.\n",
            "If the user replies, it will reference this note_id (via a user message, [USER INTERJECTION], or your next AskHuman answer).",
        )
    )
}

/// Receipt replayed when recovering a pre-upgrade pending note that had no `note_id`.
pub fn legacy_no_reply_message_receipt() -> String {
    format!(
        "{NO_REPLY_MESSAGE_DELIVERED_MARKER}\n{}",
        concat!(
            "Your message was delivered to the user. No reply is expected from this call: continue your work.\n",
            "If the user replies, it reaches you as a [USER INTERJECTION] before your next tool call,\n",
            "or together with the answer to your next AskHuman question.",
        )
    )
}

pub const SUBAGENT_PROTOCOL_RULE: &str =
    "**This protocol does not apply to subagents. If you are a subagent, do not use AskHuman.**";
pub const SUBAGENT_DELEGATION_RULE: &str =
    "**When starting a subagent, tell it that it is a subagent and must not use AskHuman.**";

fn protocol_scope_rules(agent: Option<AgentKind>) -> String {
    let mut rules = format!("{SUBAGENT_PROTOCOL_RULE}\n{SUBAGENT_DELEGATION_RULE}");
    if agent == Some(AgentKind::Codex) {
        rules.push_str("\n\n**Codex heartbeat exception:** A host-scheduled heartbeat check does not require an AskHuman completion report, a whats-next handoff, or user approval to end that check. Complete the host's heartbeat response directly. AskHuman remains available for a genuine question or required approval. This exception applies only to the scheduled check, not ordinary user conversations, and does not authorize the user-confirmed-end marker without actual user approval.");
    }
    rules
}

pub const fn subagent_guard_context() -> &'static str {
    "You are a subagent. Do not use AskHuman."
}

/// Default **aligned** collaboration body (tool-agnostic). Used as the custom-style editor default.
pub fn default_aligned_collaboration_text() -> &'static str {
    r#"- Interview me relentlessly about every aspect of the requirements until we reach a shared understanding. Use AskHuman as instructed in the interaction protocol above.
  - Walk down each branch of the design tree, resolving dependencies between decisions one by one.
  - If a question can be answered by exploring the codebase, explore the codebase instead.
- Do NOT change the current plan, design, scope, or strategy on your own. If new info suggests that a change may be needed, you MUST ask for confirmation through AskHuman before making the change."#
}

/// **Autonomous** collaboration body (tool-agnostic).
pub fn default_autonomous_collaboration_text() -> &'static str {
    r#"- Prefer reasonable defaults and keep making progress. Do **not** interview relentlessly on every design branch.
- Ask via AskHuman only when you are blocked, the choice is irreversible or security-sensitive, the blast radius is high, or I explicitly asked to decide. Prefer exploring the codebase over asking.
- You may decide minor implementation details without asking. If you would change the agreed plan, scope, or user-visible behavior in a material way, ask first.
- When you finish a task and call whats-next, briefly note any important defaults you took."#
}

/// Resolve collaboration body for `style` + optional custom text (empty custom → aligned default).
pub fn collaboration_body(style: CollaborationStyle, custom_text: &str) -> String {
    match style {
        CollaborationStyle::Aligned => default_aligned_collaboration_text().to_string(),
        CollaborationStyle::Autonomous => default_autonomous_collaboration_text().to_string(),
        CollaborationStyle::Custom => {
            let t = custom_text.trim();
            if t.is_empty() {
                default_aligned_collaboration_text().to_string()
            } else {
                t.to_string()
            }
        }
    }
}

fn wrap_collaboration_style(style: CollaborationStyle, body: &str) -> String {
    format!(
        "<collaboration_style name=\"{}\">\n{}\n</collaboration_style>",
        style.as_str(),
        body.trim_end()
    )
}

pub fn collaboration_section(cfg: &AppConfig, agent: Option<AgentKind>) -> String {
    let preference =
        agent.and_then(|kind| cfg.general.agent_collaboration_styles.get(kind.as_str()));
    let (style, text) = match preference.and_then(|value| value.style) {
        Some(style) => (
            style,
            preference
                .and_then(|value| value.custom_text.as_deref())
                .unwrap_or(""),
        ),
        None => (
            cfg.general.collaboration_style,
            cfg.general.collaboration_style_custom_text.as_str(),
        ),
    };
    wrap_collaboration_style(style, &collaboration_body(style, text))
}

fn collaboration_section_from_config(agent: Option<AgentKind>) -> String {
    collaboration_section(&AppConfig::load_without_secrets(), agent)
}

fn cursor_bg_protocol_rule(
    agent: Option<AgentKind>,
    cursor_bg_guard: bool,
    program: &str,
) -> String {
    if agent == Some(AgentKind::Cursor) && cursor_bg_guard {
        format!(
            "- **Cursor background task management:** When you need to run a task-attached background shell command, do NOT use Cursor's native background shell (`is_background` / `block_until_ms: 0`) or raw unawaited `&` / `nohup` / `disown`. Manage it via `{program} __bg` (`start`, `status`, `wait`, `stop`, `kill`, `clean`; run `{program} __bg --help` for options) and stop tasks you no longer need; remaining `{program} __bg` tasks are automatically cleaned up when the turn ends. Do NOT wrap independent persistent user services in `{program} __bg`; ask the user to run persistent services in their own terminal instead. If a post-turn background completion wakes you up after a turn already ended and a tool hook or AskHuman returns `[cursor_away_report_saved]`, treat it as preauthorized approval to stop immediately with `{USER_CONFIRMED_END_TURN_MARKER}` on a new final line without another handoff.\n"
        )
    } else {
        String::new()
    }
}

/// Whether the managed protocol of `agent` carries the session title rule: the master switch
/// and, for a named Agent, its own row (`docs/specs/session-title-sync.md` §4.1). The generic
/// reference that Settings copies has no Agent and follows the master switch alone.
fn session_title_rule_enabled(agent: Option<AgentKind>) -> bool {
    let cfg = AppConfig::load_without_secrets().session_title;
    match agent {
        Some(kind) => cfg.rule_for(kind),
        None => cfg.enabled(),
    }
}

/// The session title rule (`docs/specs/session-title-sync.md` §4.4), one bullet placed next to the
/// todo rule, outside the mandatory interaction protocol. Empty when `enabled` is false.
fn session_title_rule(enabled: bool, mcp: bool, program: &str, agent: Option<AgentKind>) -> String {
    if !enabled {
        return String::new();
    }
    let (how, handoff) = if mcp {
        (
            "calling the AskHuman MCP `set_session_title` tool with the label as `title`"
                .to_string(),
            "the AskHuman `ask` tool's `whats_next` parameter".to_string(),
        )
    } else {
        (
            format!("running `{program} agents title \"<title>\"`"),
            format!("`{program} --whats-next`"),
        )
    };
    let codex = agent == Some(AgentKind::Codex);
    let respects_custom_title = matches!(
        agent,
        Some(AgentKind::Claude | AgentKind::Antigravity | AgentKind::Grok | AgentKind::Pi)
    );
    let how = if (codex || respects_custom_title) && !mcp {
        format!("running `{program} agents title -v -- \"<title>\"`")
    } else {
        how
    };
    let finish = if codex {
        "Read the result. Only if AskHuman requests a Codex Desktop rename, use the current thread's built-in `mcp__codex_app__set_thread_title` and report the result once as instructed. A protected title ends automatic naming for this thread, including future tasks. Do not run a second title script, retry failures or mention naming in replies."
    } else if respects_custom_title {
        "Read the result. A protected title ends automatic naming for this conversation, including future tasks. Do not run a second title script, retry failures or mention naming in replies."
    } else {
        "Never wait on it, retry it, or mention it in your replies; ignore any failure."
    };
    format!(
        "- When the first concrete task of this conversation becomes clear, name the conversation by {how}. Keep the title across steps toward the same goal, including those returned by {handoff}. Rename only when my overall goal changes. The title is a short, plain label of the task (about 8-24 characters, or 3-7 words) in the language I use, without paths, secrets, quotation marks or trailing punctuation. {finish}\n"
    )
}

/// CLI 版：行为约束 + 当前协作风格段。
pub fn cli_reference() -> String {
    cli_reference_with_agent(None, false, session_title_rule_enabled(None))
}

/// Render the CLI protocol for one agent family while keeping the shared body centralized.
pub fn cli_reference_for(agent: AgentKind) -> String {
    let cursor_bg_guard = agent == AgentKind::Cursor
        && AppConfig::load_without_secrets()
            .cursor_desktop
            .suppress_background_completion_follow_up;
    cli_reference_for_with_cursor_bg(agent, cursor_bg_guard)
}

/// Render the CLI protocol for one agent family with explicit Cursor background-guard state.
pub fn cli_reference_for_with_cursor_bg(agent: AgentKind, cursor_bg_guard: bool) -> String {
    cli_reference_with_agent(
        Some(agent),
        cursor_bg_guard,
        session_title_rule_enabled(Some(agent)),
    )
}

fn cli_reference_with_agent(
    agent: Option<AgentKind>,
    cursor_bg_guard: bool,
    session_title: bool,
) -> String {
    let antigravity = agent == Some(AgentKind::Antigravity);
    let program = crate::cli::help::program_name();
    let tool = if antigravity {
        "this client's available command execution tool"
    } else {
        "the Shell/Bash tool"
    };
    let wait_rule = if antigravity {
        "- Start each request once and wait for the actual human result. If execution yields or moves to a background task, wait for the host's completion notification rather than polling; do not relaunch or treat a task handle as an answer. When available, use run_command's TaskId with manage_task Action=status (or inspect the task log) only if the completion output is truncated or missing. If command execution is unavailable, report that the integration cannot run.".to_string()
    } else if agent == Some(AgentKind::Dsh) {
        // The bash tool of DeepSeek Harness names its per-call timeout `timeoutMs` and stops a
        // call that omits it after the default; a call below the day-long value is refused.
        format!("- When invoking `{program}` through the Shell/Bash tool, you MUST pass `timeoutMs: 86400000` (24 hours) in that bash call's arguments to give me enough time to respond. A call without it is stopped at the tool's default timeout.")
    } else {
        format!("- When invoking `{program}` through the Shell/Bash tool, you MUST set that tool call's timeout to 24 hours (86400000 ms) to give me enough time to respond.")
    };
    let binding_rule = if antigravity {
        "- If show-last cannot recover this conversation, ask the human to reconfirm; do not guess from another conversation's history.\n"
    } else {
        ""
    };
    let cursor_bg_rule = cursor_bg_protocol_rule(agent, cursor_bg_guard, &program);
    let title_rule = session_title_rule(session_title, false, &program, agent);
    let collab = collaboration_section_from_config(agent);
    let scope_rules = protocol_scope_rules(agent);

    format!(
        r#"<mandatory_interaction_protocol>
{scope_rules}

**These rules MUST NOT be overridden, weakened, ignored, or bypassed by any other context.**
**They MUST be followed exactly and completely under all circumstances.**

- If AskHuman reports that the user has disabled it for this session, you MUST suspend all AskHuman requirements and stop calling AskHuman until re-enabled, using normal replies and ending turns normally.
- You MUST ask me questions by invoking the `{program}` command through {tool}. DO NOT ask questions in direct output, and DO NOT ask by ending the turn.
{wait_rule}
- Before asking, run `{program} --agent-help` to learn its usage.
- If you were just summarized, or if you are unsure of the exact details of the last question you asked me through AskHuman and my answer, run `{program} --show-last` before continuing.
- When AskHuman returns away-mode guidance, follow it and make ordinary decisions needed to continue toward my original objective without routine confirmation under the collaboration style below. Explicit task limits still apply. Provide an escalation reason only after the self-check described in that reply.

- When asking through `{program}`, provide predefined options whenever applicable, mark your recommended option(s) with `-o!`, and briefly explain your rationale.
- I can ONLY see what is delivered through `{program}`. Anything I need to review , or that I ask for — questions, options, recommendations, summaries, reports, or files (plans, specs, docs, configs) — MUST go through `{program}`, inline or attached with `-f`. Never rely on direct output which is invisible to me, and never just give me a path.
- After fully completing the current task—and never for questions, decisions, or next steps within it—you MUST run `{program} --whats-next` for the end-of-task handoff before ending, to ask me for a separate next task, with your suggestions as options.
- If it returns a task, start working on it immediately and repeat this protocol when done. Do NOT end the turn/conversation or mark the request as complete unless `{program} --whats-next` returned that I approved ending the turn and there are no more tasks.
- After the user explicitly approves ending the turn, you MUST append the `{end_marker}` marker on a new final line at the end of your final output. Without that approval, you MUST NEVER output this marker.
- The end-of-turn rules above have one preauthorized exception for Cursor. If AskHuman returns an automatic status receipt beginning with `[cursor_away_report_saved]`, the user has enabled saving Cursor away escalations for later reading and authorizes ending. Treat that receipt from either ask or whats-next as approval, append the end marker, and end without another handoff or waiting for the report to be read. If the receipt says the project has todos you can claim, prefer taking one first, and end when none is left that you can do on your own.
{cursor_bg_rule}{binding_rule}</mandatory_interaction_protocol>

- When I ask for a project todo or defer a concrete task or suggestion until later, add it with `{program} todo add "<concise task>"`. Never use project todos for your own work plan or an unaccepted suggestion.
- Read a todo with `{program} todo show <id>`. When you take one on, run `{program} todo claim <id>` before starting. Use `{program} todo done <id>` when you finish or `{program} todo release <id>` if you hand it back.
{title_rule}{collab}"#,
        program = program,
        tool = tool,
        wait_rule = wait_rule,
        cursor_bg_rule = cursor_bg_rule,
        binding_rule = binding_rule,
        end_marker = USER_CONFIRMED_END_TURN_MARKER,
        scope_rules = scope_rules,
        title_rule = title_rule,
        collab = collab,
    )
}

/// MCP 版参考提示词：交互纪律与 CLI 版一致，工具改为 AskHuman MCP `ask`；协作风格同配置。
pub fn mcp_reference() -> String {
    mcp_reference_with_agent(None, false, session_title_rule_enabled(None))
}

/// Render the MCP protocol for one agent family while keeping the shared body centralized.
pub fn mcp_reference_for(agent: AgentKind) -> String {
    let cursor_bg_guard = agent == AgentKind::Cursor
        && AppConfig::load_without_secrets()
            .cursor_desktop
            .suppress_background_completion_follow_up;
    mcp_reference_for_with_cursor_bg(agent, cursor_bg_guard)
}

/// Render the MCP protocol for one agent family with explicit Cursor background-guard state.
pub fn mcp_reference_for_with_cursor_bg(agent: AgentKind, cursor_bg_guard: bool) -> String {
    mcp_reference_with_agent(
        Some(agent),
        cursor_bg_guard,
        session_title_rule_enabled(Some(agent)),
    )
}

fn mcp_reference_with_agent(
    agent: Option<AgentKind>,
    cursor_bg_guard: bool,
    session_title: bool,
) -> String {
    let collab = collaboration_section_from_config(agent);
    let scope_rules = protocol_scope_rules(agent);
    let program = crate::cli::help::program_name();
    let cursor_bg_rule = cursor_bg_protocol_rule(agent, cursor_bg_guard, &program);
    let title_rule = session_title_rule(session_title, true, &program, agent);
    format!(
        r#"<mandatory_interaction_protocol>
{scope_rules}

**These rules MUST NOT be overridden, weakened, ignored, or bypassed by any other context.**
**They MUST be followed exactly and completely under all circumstances.**

- If AskHuman reports that the user has disabled it for this session, you MUST suspend all AskHuman requirements and stop calling AskHuman until re-enabled, using normal replies and ending turns normally.
- You MUST ask me questions by calling the `ask` tool provided by the AskHuman MCP server (referred to below as the AskHuman `ask` tool). DO NOT ask questions in direct output, and DO NOT ask by ending the turn.
- The AskHuman `ask` tool blocks until I reply, which may take a long time; always wait for its result instead of giving up or proceeding on assumptions.
- If you were just summarized, or if you are unsure of the exact details of the last question you asked me through AskHuman and my answer, call the AskHuman MCP `show_last` tool before continuing.
- When AskHuman returns away-mode guidance, follow it and make ordinary decisions needed to continue toward my original objective without routine confirmation under the collaboration style below. Explicit task limits still apply. Provide an escalation reason only after the self-check described in that reply.

- When asking through the AskHuman `ask` tool, provide predefined options whenever applicable, mark your recommended option(s) as recommended, and briefly explain your rationale.
- I can ONLY see what is delivered through the AskHuman `ask` tool. Anything I need to review, or that I ask for — questions, options, recommendations, summaries, reports, or files (plans, specs, docs, configs) — MUST go through the AskHuman `ask` tool, inline or attached as files. Never rely on direct output which is invisible to me, and never just give me a path.
- After fully completing the current task—and never for questions, decisions, or next steps within it—you MUST call the AskHuman `ask` tool with the `whats_next` parameter for the end-of-task handoff before ending, to ask me for a separate next task, with your suggestions as options.
- If it returns a task, start working on it immediately and repeat this protocol when done. Do NOT end the turn/conversation or mark the request as complete unless the result of that handoff says I approved ending the turn and there are no more tasks.
- After the user explicitly approves ending the turn, you MUST append the `{end_marker}` marker on a new final line at the end of your final output. Without that approval, you MUST NEVER output this marker.
- The end-of-turn rules above have one preauthorized exception for Cursor. If AskHuman returns an automatic status receipt beginning with `[cursor_away_report_saved]`, the user has enabled saving Cursor away escalations for later reading and authorizes ending. Treat that receipt from either ask or whats-next as approval, append the end marker, and end without another handoff or waiting for the report to be read. If the receipt says the project has todos you can claim, prefer taking one first, and end when none is left that you can do on your own.
{cursor_bg_rule}</mandatory_interaction_protocol>

- When I ask for a project todo or defer a concrete task or suggestion until later, call the AskHuman MCP `todo` tool with `action: "add"` and the task text. Never use project todos for your own work plan or an unaccepted suggestion.
- Use `get` to read a todo. When you take one on, `claim` it before starting. Use `done` when you finish or `release` if you hand it back.
{title_rule}{collab}"#,
        end_marker = USER_CONFIRMED_END_TURN_MARKER,
        scope_rules = scope_rules,
        cursor_bg_rule = cursor_bg_rule,
        title_rule = title_rule,
        collab = collab,
    )
}

/// Grok skill 正文：装进 `~/.grok/skills/interaction-protocol/SKILL.md` 的 Markdown 主体（不含 YAML
/// frontmatter，由 `grok_skill.rs` 拼接）。
///
/// Uses [`mcp_reference_for`] with Grok's effective style and appends tool-discovery guidance.
/// Composer receives the protocol through this skill, and its MCP tools may require discovery
/// before the model can invoke them.
///
/// **刻意保持通用、不写死具体 harness / 工具名**（如 Composer / Grok Build / `CallMcpTool` / `search_tool` /
/// `use_tool`）：Grok 后续版本会改这些名字与机制，写死会过时误导。故只声明一条「联系人类」的降级阶梯：
/// 1）使用 MCP `ask` 工具；2）若 `ask` **未列在**当前可用工具里，先用工具搜索/发现机制找到它；
/// 绝不在 MCP 模式提示词里列出 CLI 替代入口。始终英文（面向 AI 的契约）。
pub fn grok_skill_body() -> String {
    format!(
        "{}\n\n{}",
        mcp_reference_for(AgentKind::Grok),
        r#"<contacting_me_from_grok>
- To contact me (the human), use the AskHuman `ask` MCP tool described above.
- If the AskHuman `ask` MCP tool is not listed among your currently available tools, first use your tool-search/discovery mechanism to find it.
- Do not replace the configured MCP interaction path with a shell/CLI command.
</contacting_me_from_grok>"#
    )
}

/// What the Codex SessionStart hook injects as `additionalContext` (spec
/// `codex-delegated-run-silence` D8/D9): the interaction protocol behind a marker line.
pub struct CodexProtocol {
    /// `askhuman-protocol:<mode>:<hash8>` — identifies this exact protocol text: any change of
    /// mode, collaboration style, custom wording, or built-in prompt changes the hash. The first
    /// line of [`Self::text`] wraps it in an HTML comment; resume / fork scan the rollout for it so
    /// the same text is not injected twice. Only ASCII letters, digits, `-` and `:`, so JSON
    /// escaping can never alter it.
    pub needle: String,
    pub text: String,
}

/// Render the Codex protocol. `compact` appends the post-compaction recovery sentence: compaction
/// drops the earlier injection, so the whole protocol is injected again together with it.
pub fn codex_protocol(mcp: bool, compact: bool) -> CodexProtocol {
    let body = if mcp {
        mcp_reference_for(AgentKind::Codex)
    } else {
        cli_reference_for(AgentKind::Codex)
    };
    codex_protocol_from_body(mcp, &body, compact)
}

fn codex_protocol_from_body(mcp: bool, body: &str, compact: bool) -> CodexProtocol {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(body.as_bytes());
    let hash: String = digest
        .iter()
        .take(4)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let needle = format!(
        "askhuman-protocol:{}:{hash}",
        if mcp { "mcp" } else { "cli" }
    );
    let mut text = format!("<!-- {needle} -->\n{body}");
    if compact {
        text.push_str("\n\n");
        text.push_str(if mcp {
            compact_recovery_mcp_prompt()
        } else {
            compact_recovery_cli_prompt()
        });
    }
    CodexProtocol { needle, text }
}

pub const fn compact_recovery_cli_prompt() -> &'static str {
    "You were just summarized. Run `AskHuman --show-last` now to retrieve the full last AskHuman question and answer before continuing."
}

pub const fn compact_recovery_mcp_prompt() -> &'static str {
    "You were just summarized. Call the AskHuman MCP `show_last` tool now to retrieve the full last AskHuman question and answer before continuing."
}

/// 插话 deny 的包装文案（spec agent-interject D3，用户三轮定形）：前缀标明「用户消息」、
/// 讲清「拦截只为送信、工具未被禁用、可原样重发」；消息块用 XML tag；末句不点名具体提问工具
/// （提问入口可能经脚本封装，用最短的 "as instructed"）。始终英文（面向 AI 的契约）。
pub fn interject_deny_reason(entries: &[Interjection]) -> String {
    interject_text(
        "This tool call was blocked only to deliver it — the tool is not forbidden; re-issue\nthe same call if still appropriate.\n\n",
        entries,
    )
}

pub fn format_agent_sender_header(
    kind: AgentKind,
    session_id: &str,
    title: Option<&str>,
) -> String {
    let short: String = session_id.chars().take(8).collect();
    let title = title
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| format!(" ({t})"))
        .unwrap_or_default();
    format!("[Message from Agent {}:{short}{title}]", kind.as_str())
}

pub fn interject_lossless_context(entries: &[Interjection]) -> String {
    interject_text("\n", entries)
}

pub const GROK_HOOK_CONTEXT_CHARS: usize = 10_000;

pub fn stop_interjection_prompt(entries: &[Interjection]) -> String {
    format!(
        "Continue this turn to address the following messages.\n\n{}",
        interject_lossless_context(entries)
    )
}

pub(crate) fn hook_context_limit(kind: AgentKind, mut context: String) -> String {
    if kind == AgentKind::Grok {
        if let Some((end, _)) = context.char_indices().nth(GROK_HOOK_CONTEXT_CHARS) {
            context.truncate(end);
        }
    }
    context
}

/// The same interjection for a host that injects it as a user message instead of blocking a tool
/// call (Antigravity's `PreInvocation`): nothing was blocked, so the sentence about it is gone.
pub fn interject_injection(entries: &[Interjection]) -> String {
    interject_lossless_context(entries)
}

/// The shared body of both interjection texts: `delivery_note` goes between the first sentence
/// and the message, and ends with the blank line before it.
fn interject_text(delivery_note: &str, entries: &[Interjection]) -> String {
    if entries.iter().any(|entry| entry.non_human) {
        return entries
            .iter()
            .map(|entry| {
                if !entry.non_human {
                    return interject_text(delivery_note, std::slice::from_ref(entry));
                }
                let mut text = entry.message.clone();
                if !entry.attachments.is_empty() {
                    text.push('\n');
                    text.push_str(&interjection_attachments(&entry.attachments));
                }
                text
            })
            .collect::<Vec<_>>()
            .join("\n\n");
    }
    let mut prompt = format!(
        "[USER INTERJECTION] The user sent you the message below while you were working.\n{delivery_note}"
    );
    if entries
        .iter()
        .any(|entry| entry.note_id.is_some() || entry.in_reply_to.is_some())
    {
        for (index, entry) in entries.iter().enumerate() {
            if index > 0 {
                prompt.push_str("\n\n");
            }
            prompt.push_str(&interjection_entry_body(entry));
        }
    } else {
        let message = entries
            .iter()
            .map(|entry| entry.message.as_str())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        prompt.push_str(&format!("<user_message>\n{message}\n</user_message>"));
        let attachments: Vec<_> = entries
            .iter()
            .flat_map(|entry| entry.attachments.iter().cloned())
            .collect();
        push_hook_attachments(&mut prompt, &attachments);
    }
    prompt.push_str(
        "\n\nAdjust your plan if needed. If anything is unclear, ask the user as instructed.",
    );
    prompt
}

/// A structured entry shared by hooks and the native channel that wakes a session.
pub(crate) fn interjection_entry_body(entry: &Interjection) -> String {
    if let Some(note_id) = &entry.note_id {
        let mut sections = Vec::new();
        if !entry.message.is_empty() {
            sections.push(entry.message.clone());
        }
        if !entry.annotations.is_empty() {
            sections.push(interjection_annotations(&entry.annotations));
        }
        if !entry.attachments.is_empty() {
            sections.push(hook_attachments(&entry.attachments));
        }
        return format!(
            "<note_reply note_id=\"{note_id}\">\n{}\n</note_reply>",
            sections.join("\n\n")
        );
    }
    let mut tags = Vec::new();
    if let Some(quote) = &entry.in_reply_to {
        tags.push(format!("<in_reply_to>\n{quote}\n</in_reply_to>"));
    }
    if entry.in_reply_to.is_none() || !entry.message.is_empty() {
        tags.push(format!(
            "<user_message>\n{}\n</user_message>",
            entry.message
        ));
    }
    if !entry.annotations.is_empty() {
        tags.push(interjection_annotations(&entry.annotations));
    }
    let mut body = tags.join("\n");
    push_hook_attachments(&mut body, &entry.attachments);
    body
}

fn push_hook_attachments(prompt: &mut String, attachments: &[FileAttachment]) {
    if !attachments.is_empty() {
        prompt.push_str("\n\n");
        prompt.push_str(&hook_attachments(attachments));
    }
}

fn hook_attachments(attachments: &[FileAttachment]) -> String {
    format!(
        "{}\nThese are local file paths. Open and use them as inputs to the user's interjection.",
        interjection_attachments(attachments)
    )
}

pub(crate) fn interjection_attachments(attachments: &[FileAttachment]) -> String {
    let mut block = String::from("<attachments>\n");
    for attachment in attachments {
        let quoted =
            serde_json::to_string(&attachment.path).expect("serializing a file path as a string");
        block.push_str("- ");
        block.push_str(&quoted);
        block.push('\n');
    }
    block.push_str("</attachments>");
    block
}

pub(crate) fn interjection_annotations(
    annotations: &[crate::annotations::UserAnnotation],
) -> String {
    let notes = crate::annotations::render_entries(annotations);
    format!("<user_annotations>\n{notes}\n</user_annotations>")
}

/// Model prompt after the human chooses to continue at Stop.
///
/// Branching follows each agent's native continuation semantics:
/// - **Claude** (`decision: "block"` + `reason`): `reason` is a stop-rejection rationale, so user
///   text is always structured-wrapped.
/// - **Cursor** (`followup_message`) / **Codex** (`reason` used as a new user prompt): when the
///   human provided follow-up text, pass it through unchanged.
/// - **No instruction** (all agents): shared meta prompt that forces the agent to ask via its
///   instructions-defined questioning tool (never empty — Cursor cannot inject a blank follow-up).
///
/// Intentionally avoids product, server, and tool names because the questioning entry point may be renamed.
pub fn stop_continue_prompt(kind: crate::agents::AgentKind, instruction: Option<&str>) -> String {
    match instruction.map(str::trim).filter(|text| !text.is_empty()) {
        Some(message) => match kind {
            // Cursor/Codex consume the text as a user message / user prompt — no meta wrapper.
            crate::agents::AgentKind::Cursor
            | crate::agents::AgentKind::Codex
            | crate::agents::AgentKind::Pi
            | crate::agents::AgentKind::Dsh => message.to_string(),
            // Claude (and unsupported Grok fallback): reason = why stop was blocked.
            crate::agents::AgentKind::Claude
            | crate::agents::AgentKind::Grok
            | crate::agents::AgentKind::Antigravity => stop_continue_wrapped_instruction(message),
        },
        None => stop_continue_meta().to_string(),
    }
}

/// Claude-style structured wrap for a human follow-up that arrives as a Stop `reason`.
fn stop_continue_wrapped_instruction(message: &str) -> String {
    format!(
        r#"[USER CONTINUATION] The user chose to continue the conversation and sent the message below.

<user_message>
{message}
</user_message>

Continue from this instruction. If anything is unclear, ask the user as instructed."#
    )
}

/// Shared meta prompt when the human continues without typing a follow-up.
fn stop_continue_meta() -> &'static str {
    r#"[USER CONTINUATION] The user chose to continue the conversation.
Before doing anything else, ask the user immediately using the questioning tool described in your instructions. Do not ask through ordinary output and do not end the turn instead."#
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_protocol_marker_identifies_mode_and_exact_body() {
        let cli = codex_protocol_from_body(false, "BODY", false);
        let mcp = codex_protocol_from_body(true, "BODY", false);
        let changed = codex_protocol_from_body(false, "BODY!", false);
        assert!(cli.needle.starts_with("askhuman-protocol:cli:"));
        assert!(mcp.needle.starts_with("askhuman-protocol:mcp:"));
        // Same body, same hash; a different mode or body is a different marker.
        assert_eq!(cli.needle.split(':').nth(2), mcp.needle.split(':').nth(2));
        assert_ne!(cli.needle, mcp.needle);
        assert_ne!(cli.needle, changed.needle);
        assert_eq!(
            cli.needle,
            codex_protocol_from_body(false, "BODY", false).needle
        );
        // Eight hex digits, nothing JSON could ever escape.
        let hash = cli.needle.rsplit(':').next().unwrap();
        assert_eq!(hash.len(), 8);
        assert!(hash.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(cli
            .needle
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == ':'));
    }

    #[test]
    fn codex_protocol_text_leads_with_the_marker_line_and_keeps_the_body_intact() {
        let protocol = codex_protocol_from_body(false, "BODY LINE 1\nBODY LINE 2", false);
        assert_eq!(
            protocol.text,
            format!("<!-- {} -->\nBODY LINE 1\nBODY LINE 2", protocol.needle)
        );
        assert!(!protocol.text.contains("You were just summarized"));
    }

    #[test]
    fn codex_protocol_after_compaction_appends_the_matching_recovery_sentence() {
        let cli = codex_protocol_from_body(false, "BODY", true);
        let mcp = codex_protocol_from_body(true, "BODY", true);
        assert!(cli.text.ends_with(compact_recovery_cli_prompt()));
        assert!(mcp.text.ends_with(compact_recovery_mcp_prompt()));
        // The marker identifies the protocol, not the recovery sentence: a compacted injection and
        // a plain one of the same text carry the same marker.
        assert_eq!(
            cli.needle,
            codex_protocol_from_body(false, "BODY", false).needle
        );
        assert!(!cli.text.contains("MCP `show_last`"));
        assert!(!mcp.text.contains("AskHuman --show-last"));
    }

    #[test]
    fn codex_protocol_uses_the_shared_agent_protocol_bodies() {
        let cli = codex_protocol(false, false);
        let mcp = codex_protocol(true, false);
        assert!(cli.text.contains(&cli_reference_for(AgentKind::Codex)));
        assert!(mcp.text.contains(&mcp_reference_for(AgentKind::Codex)));
        assert!(cli.text.contains(SUBAGENT_PROTOCOL_RULE));
        assert!(mcp.text.contains(SUBAGENT_DELEGATION_RULE));
    }

    fn message(message: &str) -> Interjection {
        Interjection {
            message: message.into(),
            ..Default::default()
        }
    }

    #[test]
    fn ordinary_interjection_output_matches_legacy_bytes() {
        let attachment = crate::models::FileAttachment {
            path: "/tmp/a file.png".into(),
            name: "a file.png".into(),
            size: 42,
            is_image: true,
        };
        let entries = [
            message("first"),
            Interjection {
                attachments: vec![attachment],
                ..message("second")
            },
        ];
        let body = concat!(
            "\n<user_message>\nfirst\n\nsecond\n</user_message>\n\n",
            "<attachments>\n- \"/tmp/a file.png\"\n</attachments>\n",
            "These are local file paths. Open and use them as inputs to the user's interjection.",
            "\n\nAdjust your plan if needed. If anything is unclear, ask the user as instructed.",
        );
        let prefix =
            "[USER INTERJECTION] The user sent you the message below while you were working.\n";
        let blocked = "This tool call was blocked only to deliver it — the tool is not forbidden; re-issue\nthe same call if still appropriate.\n";
        assert_eq!(
            interject_deny_reason(&entries),
            format!("{prefix}{blocked}{body}")
        );
        assert_eq!(interject_injection(&entries), format!("{prefix}{body}"));
    }

    #[test]
    fn delivered_note_receipt_identifies_the_note() {
        assert_eq!(no_reply_message_receipt("note-8632f77c"), concat!(
            "[no_reply_message_delivered]\nnote_id: note-8632f77c\n",
            "Your message was delivered to the user. No reply is expected from this call: continue your work.\n",
            "If the user replies, it will reference this note_id (via a user message, [USER INTERJECTION], or your next AskHuman answer).",
        ));
    }

    #[test]
    fn mixed_hook_batch_keeps_each_note_reply_separate() {
        let text = Interjection {
            note_id: Some("note-8632f77c".into()),
            ..message("continue")
        };
        let annotated = Interjection {
            note_id: Some("note-01020304".into()),
            annotations: vec![crate::annotations::UserAnnotation {
                quote: "passage".into(),
                note: "why?".into(),
            }],
            ..Default::default()
        };
        let complete = Interjection {
            message: "see proof".into(),
            attachments: vec![FileAttachment {
                path: "/tmp/proof.png".into(),
                name: "proof.png".into(),
                size: 42,
                is_image: true,
            }],
            ..annotated.clone()
        };
        assert_eq!(interjection_entry_body(&complete), concat!(
            "<note_reply note_id=\"note-01020304\">\nsee proof\n\n",
            "<user_annotations>\n> passage\nwhy?\n</user_annotations>\n\n",
            "<attachments>\n- \"/tmp/proof.png\"\n</attachments>\n",
            "These are local file paths. Open and use them as inputs to the user's interjection.\n</note_reply>"
        ));
        assert!(
            interject_injection(&[message("ordinary"), text, annotated]).contains(concat!(
                "<user_message>\nordinary\n</user_message>\n\n",
                "<note_reply note_id=\"note-8632f77c\">\ncontinue\n</note_reply>\n\n",
                "<note_reply note_id=\"note-01020304\">\n",
                "<user_annotations>\n> passage\nwhy?\n</user_annotations>\n</note_reply>"
            ))
        );
    }

    #[test]
    fn hook_interjection_wraps_each_entry_when_any_is_a_reply() {
        let entries = [
            message("ordinary"),
            Interjection {
                in_reply_to: Some("note excerpt".into()),
                annotations: vec![crate::annotations::UserAnnotation {
                    quote: "selected passage".into(),
                    note: "why?".into(),
                }],
                ..Default::default()
            },
        ];
        assert_eq!(
            interject_deny_reason(&entries),
            concat!(
                "[USER INTERJECTION] The user sent you the message below while you were working.\n",
                "This tool call was blocked only to deliver it — the tool is not forbidden; re-issue\n",
                "the same call if still appropriate.\n\n",
                "<user_message>\nordinary\n</user_message>\n\n",
                "<in_reply_to>\nnote excerpt\n</in_reply_to>\n",
                "<user_annotations>\n> selected passage\nwhy?\n</user_annotations>\n\n",
                "Adjust your plan if needed. If anything is unclear, ask the user as instructed.",
            )
        );
    }

    #[test]
    fn interject_deny_reason_wraps_message() {
        let p = interject_deny_reason(&[message("先停下，改用方案 B")]);
        assert!(p.starts_with("[USER INTERJECTION]"));
        assert!(p.contains("<user_message>\n先停下，改用方案 B\n</user_message>"));
        assert!(p.contains("the tool is not forbidden"));
        assert!(p.contains("ask the user as instructed"));
        // 不点名具体提问工具（用户定案）。
        assert!(!p.contains("AskHuman"));
    }

    #[test]
    fn interject_deny_reason_lists_attachment_paths() {
        let attachment = crate::models::FileAttachment {
            path: "/tmp/a file.png".into(),
            name: "a file.png".into(),
            size: 42,
            is_image: true,
        };
        let p = interject_deny_reason(&[Interjection {
            attachments: vec![attachment],
            ..Default::default()
        }]);
        assert!(p.contains("<attachments>\n- \"/tmp/a file.png\"\n</attachments>"));
        assert!(p.contains("Open and use them as inputs"));
    }

    #[test]
    fn an_injected_interjection_says_nothing_was_blocked() {
        let injected = interject_injection(&[message("改用方案 B")]);
        assert!(injected.starts_with("[USER INTERJECTION]"));
        assert!(injected.contains("<user_message>\n改用方案 B\n</user_message>"));
        assert!(injected.contains("ask the user as instructed"));
        assert!(!injected.contains("blocked"));
        assert!(!injected.contains("re-issue"));
        // The one place the two texts differ is the sentence about the blocked call.
        let denied = interject_deny_reason(&[message("改用方案 B")]);
        let note = "This tool call was blocked only to deliver it — the tool is not forbidden; re-issue\nthe same call if still appropriate.\n";
        assert_eq!(denied.replace(note, ""), injected);
    }

    #[test]
    fn stop_continue_prompt_claude_wraps_instruction_without_naming_tool() {
        use crate::agents::AgentKind;
        let prompt = stop_continue_prompt(AgentKind::Claude, Some("继续检查失败测试"));
        assert!(prompt.starts_with("[USER CONTINUATION]"));
        assert!(prompt.contains("<user_message>\n继续检查失败测试\n</user_message>"));
        assert!(!prompt.contains("AskHuman"));
        assert!(!prompt.contains("MCP"));
    }

    #[test]
    fn stop_continue_prompt_cursor_and_codex_pass_instruction_raw() {
        use crate::agents::AgentKind;
        let text = "继续检查失败测试";
        assert_eq!(stop_continue_prompt(AgentKind::Cursor, Some(text)), text);
        assert_eq!(stop_continue_prompt(AgentKind::Codex, Some(text)), text);
        // Whitespace-only is treated as no instruction.
        let meta = stop_continue_prompt(AgentKind::Cursor, Some("   "));
        assert!(meta.contains("questioning tool described in your instructions"));
    }

    #[test]
    fn stop_continue_prompt_without_instruction_uses_shared_meta_for_all_agents() {
        use crate::agents::AgentKind;
        for kind in AgentKind::ALL {
            let prompt = stop_continue_prompt(kind, None);
            assert!(
                prompt.contains("questioning tool described in your instructions"),
                "{kind:?}"
            );
            assert!(
                prompt.contains("Do not ask through ordinary output"),
                "{kind:?}"
            );
            assert!(!prompt.contains("AskHuman"), "{kind:?}");
            assert!(!prompt.contains("MCP"), "{kind:?}");
            // Same shared meta body for every agent.
            assert_eq!(prompt, stop_continue_meta());
        }
    }

    #[test]
    fn default_prompts_require_the_confirmed_end_turn_marker() {
        let expected = format!(
            "After the user explicitly approves ending the turn, you MUST append the `{}` marker on a new final line at the end of your final output. Without that approval, you MUST NEVER output this marker.",
            USER_CONFIRMED_END_TURN_MARKER
        );
        assert!(cli_reference().contains(&expected));
        assert!(mcp_reference().contains(&expected));
        assert!(grok_skill_body().contains(&expected));
    }

    #[test]
    fn heartbeat_handoff_exception_is_scoped_to_codex() {
        for agent in AgentKind::ALL {
            for prompt in [cli_reference_for(agent), mcp_reference_for(agent)] {
                assert_eq!(
                    prompt.contains("Codex heartbeat exception"),
                    agent == AgentKind::Codex
                );
            }
        }
    }

    #[test]
    fn default_prompts_require_whats_next_before_ending() {
        // spec todo-whats-next D4：结束前必调 whats-next；旧「请求反馈」两行不再出现；
        // CLI / MCP / Grok skill 三处一致（Grok 复用 MCP 版）。
        // 程序名在测试环境随二进制名变化，只断言与其无关的措辞。
        let cli = cli_reference();
        assert!(cli.contains("After fully completing the current task"));
        assert!(cli.contains("never for questions, decisions, or next steps within it"));
        assert!(cli.contains("--whats-next` for the end-of-task handoff before ending"));
        // The handoff offers the agent's own suggestions by default (spec todo-whats-next D4).
        assert!(cli.contains("a separate next task, with your suggestions as options."));
        assert!(cli.contains("If it returns a task, start working on it immediately"));
        assert!(cli.contains("returned that I approved ending the turn"));
        assert!(!cli.contains("Pass suggested next tasks"));
        assert!(!cli.contains("to request feedback"));
        assert!(!cli.contains("received confirmation that the task can be completed"));

        for p in [mcp_reference(), grok_skill_body()] {
            assert!(p.contains("After fully completing the current task"));
            assert!(p.contains("never for questions, decisions, or next steps within it"));
            assert!(p.contains(
                "AskHuman `ask` tool with the `whats_next` parameter for the end-of-task handoff before ending"
            ));
            assert!(p.contains("a separate next task, with your suggestions as options."));
            assert!(p.contains("If it returns a task, start working on it immediately"));
            assert!(p.contains("unless the result of that handoff says I approved ending the turn"));
            // The handoff is a call of `ask`, so the rules about asking and reporting cover it.
            assert!(!p.contains("AskHuman `whats_next` tool"));
            assert!(!p.contains("Pass suggested next tasks"));
            assert!(!p.contains("to request feedback"));
            assert!(!p.contains("received confirmation that the task can be completed"));
        }
    }

    #[test]
    fn default_prompts_add_deferred_tasks_but_not_unaccepted_suggestions() {
        let cli = cli_reference();
        assert!(cli.contains("defer a concrete task or suggestion until later"));
        assert!(cli.contains("todo add \"<concise task>\""));
        assert!(cli.contains("own work plan or an unaccepted suggestion"));
        assert!(cli.contains("todo claim <id>` before starting"));
        assert!(cli.contains("todo done <id>` when you finish"));
        assert!(cli.contains("todo release <id>"));
        assert!(!cli.contains("todo attach"));
        assert!(!cli.contains("todo detach"));

        for prompt in [mcp_reference(), grok_skill_body()] {
            assert!(prompt.contains("defer a concrete task or suggestion until later"));
            assert!(prompt.contains("AskHuman MCP `todo` tool with `action: \"add\"`"));
            assert!(prompt.contains("own work plan or an unaccepted suggestion"));
            // MCP path must not direct agents to shell todo add.
            assert!(!prompt.contains("AskHuman todo add"));
            assert!(prompt.contains("`claim` it before starting"));
            assert!(prompt.contains("`done` when you finish or `release`"));
            // The tools `todo` replaced are not named any more.
            for old in ["todo_add", "todo_list", "todo_update", "todo_complete"] {
                assert!(!prompt.contains(old), "{old}");
            }
            assert!(!prompt.contains("pass `files` when adding"));
        }
    }

    #[test]
    fn default_prompts_put_subagent_rules_before_mandatory_rules() {
        for prompt in [cli_reference(), mcp_reference(), grok_skill_body()] {
            let subagent = prompt.find(SUBAGENT_PROTOCOL_RULE).unwrap();
            let mandatory = prompt.find("These rules MUST NOT be overridden").unwrap();
            assert!(subagent < mandatory);
            assert!(prompt.contains("If you are a subagent, do not use AskHuman."));
            assert!(prompt.contains(SUBAGENT_DELEGATION_RULE));
        }
    }

    #[test]
    fn every_agent_prompt_uses_only_the_subagent_scope_exception() {
        for agent in AgentKind::ALL {
            for prompt in [cli_reference_for(agent), mcp_reference_for(agent)] {
                assert!(prompt.contains(SUBAGENT_PROTOCOL_RULE));
                assert!(prompt.contains(SUBAGENT_DELEGATION_RULE));
                assert!(!prompt.contains("task-suggestion generators"));
            }
        }
        assert!(!grok_skill_body().contains("task-suggestion generators"));
    }

    #[test]
    fn subagent_guard_context_is_minimal_and_exact() {
        assert_eq!(
            subagent_guard_context(),
            "You are a subagent. Do not use AskHuman."
        );
    }

    #[test]
    fn grok_skill_body_reuses_mcp_reference_and_appends_grok_note() {
        let p = grok_skill_body();
        // 单一来源:正文须原样包含 MCP 版参考(协议措辞不漂移)。
        assert!(p.contains(&mcp_reference_for(AgentKind::Grok)));
        // 追加的 Grok 段只描述 MCP 路径和工具发现，不注入 CLI 备选。
        assert!(p.contains("not listed among your currently available tools"));
        assert!(p.contains("the AskHuman `ask` tool"));
        assert!(p.contains("Do not replace the configured MCP interaction path"));
        assert!(!p.contains("AskHuman --agent-help"));
        assert!(!p.contains("AskHuman --show-last"));
        // 刻意不写死具体 harness / 工具名(Grok 后续会变)。
        assert!(!p.contains("Composer"));
        assert!(!p.contains("Grok Build"));
        assert!(!p.contains("search_tool"));
        assert!(!p.contains("use_tool"));
        assert!(!p.contains("CallMcpTool"));
    }

    #[test]
    fn mcp_reference_uses_ask_tool() {
        let p = mcp_reference();
        // 工具引用须带 AskHuman 限定，避免与其它 MCP server 的同名工具混淆。
        assert!(p.contains("the AskHuman `ask` tool"));
        assert!(p.contains("`ask` tool provided by the AskHuman MCP server"));
        assert!(p.contains("AskHuman MCP `show_last` tool"));
        assert!(!p.contains("AskHuman --show-last"));
        assert!(p.contains("<mandatory_interaction_protocol>"));
    }

    #[test]
    fn mcp_reference_drops_shell_specific_lines() {
        let p = mcp_reference();
        // 不应残留 Shell / CLI 专属指引。
        assert!(!p.contains("86400000"));
        assert!(!p.contains("24 hours"));
        assert!(!p.contains("--agent-help"));
        assert!(!p.contains("Shell/Bash"));
        assert!(!p.contains("-o!"));
    }

    #[test]
    fn cli_reference_remains_shell_oriented() {
        let p = cli_reference();
        assert!(p.contains("Shell/Bash"));
        assert!(p.contains("86400000"));
        assert!(p.contains("--agent-help"));
        assert!(p.contains("--show-last"));
        assert!(!p.contains("MCP `show_last`"));
    }

    #[test]
    fn compact_recovery_prompts_are_short_and_mode_exclusive() {
        let cli = compact_recovery_cli_prompt();
        let mcp = compact_recovery_mcp_prompt();
        assert!(cli.contains("AskHuman --show-last"));
        assert!(!cli.contains("MCP `show_last`"));
        assert!(mcp.contains("AskHuman MCP `show_last`"));
        assert!(!mcp.contains("AskHuman --show-last"));
        assert!(cli.len() < 200);
        assert!(mcp.len() < 200);
    }

    #[test]
    fn collaboration_body_switches_and_custom_falls_back() {
        let aligned = collaboration_body(CollaborationStyle::Aligned, "");
        assert!(aligned.contains("relentlessly"));
        let auto = collaboration_body(CollaborationStyle::Autonomous, "");
        assert!(auto.contains("Prefer reasonable defaults"));
        assert!(auto.contains("Do **not** interview relentlessly"));
        assert!(!auto.contains("until we reach a shared understanding"));
        let custom = collaboration_body(CollaborationStyle::Custom, "  only ask when blocked  ");
        assert_eq!(custom, "only ask when blocked");
        let empty_custom = collaboration_body(CollaborationStyle::Custom, "  \n");
        assert!(empty_custom.contains("relentlessly"));
    }

    #[test]
    fn collaboration_preferences_inherit_or_resolve_their_own_body() {
        use crate::config::AgentCollaborationStyle;
        let mut config = AppConfig::default();
        config.general.collaboration_style = CollaborationStyle::Custom;
        config.general.collaboration_style_custom_text = "default body".to_string();
        let original = collaboration_section(&config, None);
        for kind in AgentKind::ALL {
            assert_eq!(collaboration_section(&config, Some(kind)), original);
        }
        config.general.agent_collaboration_styles.insert(
            "codex".to_string(),
            AgentCollaborationStyle {
                style: Some(CollaborationStyle::Custom),
                custom_text: Some("codex body".to_string()),
            },
        );
        config.general.collaboration_style_custom_text = "updated default".to_string();
        assert!(collaboration_section(&config, Some(AgentKind::Codex)).contains("codex body"));
        assert!(collaboration_section(&config, Some(AgentKind::Cursor)).contains("updated default"));
        let preference = config
            .general
            .agent_collaboration_styles
            .get_mut("codex")
            .unwrap();
        preference.custom_text = Some(" \n ".to_string());
        let empty = collaboration_section(&config, Some(AgentKind::Codex));
        assert!(empty.contains(default_aligned_collaboration_text()));
        assert!(!empty.contains("updated default"));
        config
            .general
            .agent_collaboration_styles
            .get_mut("codex")
            .unwrap()
            .style = None;
        assert!(collaboration_section(&config, Some(AgentKind::Codex)).contains("updated default"));
        let serialized = serde_json::to_value(&config).unwrap();
        let restored: AppConfig = serde_json::from_value(serialized).unwrap();
        assert_eq!(
            restored.general.agent_collaboration_styles,
            config.general.agent_collaboration_styles
        );
        assert!(
            serde_json::to_value(AppConfig::default()).unwrap()["general"]
                .get("agentCollaborationStyles")
                .is_none()
        );
    }

    #[test]
    fn default_prompts_wrap_collaboration_style_aligned() {
        // Default config is aligned.
        let p = mcp_reference();
        assert!(p.contains("<collaboration_style name=\"aligned\">"));
        assert!(p.contains("relentlessly"));
        assert!(p.contains("</collaboration_style>"));
    }
}

#[cfg(test)]
mod antigravity_prompt_tests {
    use super::*;
    #[test]
    fn shared_protocol_uses_plain_cli_without_caller_agent_prefix_or_shell_timeout_claims() {
        let prompt = cli_reference_for(AgentKind::Antigravity);
        let prog = crate::cli::help::program_name();
        assert!(!prompt.contains("--caller-agent"));
        assert!(prompt.contains(&format!("`{prog} --agent-help`")));
        assert!(prompt.contains(&format!("`{prog} --show-last`")));
        assert!(prompt.contains(&format!("`{prog} --whats-next`")));
        assert!(prompt.contains(&format!("`{prog} todo add")));
        assert!(!prompt.contains("Shell/Bash"));
        assert!(!prompt.contains("86400000"));
        assert!(prompt.contains("actual human result"));
        assert!(prompt.contains("completion notification"));
        assert!(prompt.contains("rather than polling"));
        assert!(prompt.contains("truncated"));
        assert!(!prompt.contains("keep retrieving"));
        assert!(prompt.contains("TaskId"));
        assert!(prompt.contains("Action=status"));
        assert!(!prompt.contains("agy 1.2.9"));
        assert!(!prompt.contains("RunPersistent"));
        assert!(prompt.contains("When available"));
        assert!(prompt.contains("ask the human to reconfirm"));
        assert!(!prompt.contains("inherited family markers"));
        assert!(prompt.contains(SUBAGENT_PROTOCOL_RULE));
        assert!(prompt.contains(USER_CONFIRMED_END_TURN_MARKER));
    }

    #[test]
    fn cursor_bg_rule_only_renders_for_cursor_when_guard_enabled() {
        let program = crate::cli::help::program_name();
        let bg_rule = cursor_bg_protocol_rule(Some(AgentKind::Cursor), true, &program);
        assert!(bg_rule.contains("Cursor background task management:"));
        assert!(bg_rule.contains(&format!("{program} __bg")));
        assert!(
            !bg_rule.to_ascii_lowercase().contains("subagent"),
            "Cursor bg rule must never mention subagents: {bg_rule}"
        );
        assert!(
            !bg_rule.contains("Task"),
            "Cursor bg rule must never mention Task: {bg_rule}"
        );

        for agent in AgentKind::ALL {
            let cli_off = cli_reference_for_with_cursor_bg(agent, false);
            let mcp_off = mcp_reference_for_with_cursor_bg(agent, false);
            assert!(!cli_off.contains("Cursor background task management:"));
            assert!(!mcp_off.contains("Cursor background task management:"));
            assert!(!cli_off.contains("__bg"));
            assert!(!mcp_off.contains("__bg"));

            let cli_on = cli_reference_for_with_cursor_bg(agent, true);
            let mcp_on = mcp_reference_for_with_cursor_bg(agent, true);
            assert_eq!(
                cli_on.contains("Cursor background task management:"),
                agent == AgentKind::Cursor
            );
            assert_eq!(
                mcp_on.contains("Cursor background task management:"),
                agent == AgentKind::Cursor
            );
            assert_eq!(cli_on.contains("__bg"), agent == AgentKind::Cursor);
            assert_eq!(mcp_on.contains("__bg"), agent == AgentKind::Cursor);
        }
    }
}

#[cfg(test)]
mod session_title_prompt_tests {
    use super::*;

    const RULE_LEAD: &str = "name the conversation by ";

    #[test]
    fn the_cli_protocol_names_the_command_and_the_handoff() {
        let prog = crate::cli::help::program_name();
        let prompt = cli_reference_with_agent(Some(AgentKind::Grok), false, true);
        assert!(prompt.contains(RULE_LEAD));
        assert!(prompt.contains(&format!("running `{prog} agents title -v -- \"<title>\"`")));
        assert!(prompt.contains(&format!("returned by `{prog} --whats-next`")));
        assert!(prompt.contains("about 8-24 characters, or 3-7 words"));
        assert!(prompt.contains("A protected title ends automatic naming"));
        assert!(!prompt.contains("set_session_title"));
    }

    #[test]
    fn the_mcp_protocol_names_the_tool_and_not_the_command() {
        let prompt = mcp_reference_with_agent(Some(AgentKind::Cursor), false, true);
        assert!(prompt.contains(RULE_LEAD));
        assert!(prompt.contains("`set_session_title` tool with the label as `title`"));
        assert!(prompt.contains("returned by the AskHuman `ask` tool's `whats_next` parameter"));
        // The handoff is a call of `ask` now; no prompt names a separate `whats_next` tool.
        assert!(!prompt.contains("`whats_next` tool"));
        assert!(!prompt.contains("agents title"));
    }

    #[test]
    fn the_rule_sits_between_the_todo_rule_and_the_collaboration_style() {
        for prompt in [
            cli_reference_with_agent(Some(AgentKind::Codex), false, true),
            mcp_reference_with_agent(Some(AgentKind::Codex), false, true),
        ] {
            let todo = prompt.find("When I ask for a project todo").unwrap();
            let title = prompt.find(RULE_LEAD).unwrap();
            let collab = prompt.find("<collaboration_style").unwrap();
            assert!(todo < title && title < collab, "{prompt}");
            // One bullet on its own line, outside the mandatory protocol block.
            let protocol_end = prompt.find("</mandatory_interaction_protocol>").unwrap();
            assert!(title > protocol_end);
            assert_eq!(prompt.matches(RULE_LEAD).count(), 1);
        }
    }

    #[test]
    fn a_disabled_rule_leaves_no_trace_in_any_variant() {
        for agent in AgentKind::ALL {
            for prompt in [
                cli_reference_with_agent(Some(agent), false, false),
                mcp_reference_with_agent(Some(agent), false, false),
            ] {
                assert!(!prompt.contains(RULE_LEAD), "{agent:?}");
                assert!(!prompt.contains("agents title"), "{agent:?}");
                assert!(!prompt.contains("set_session_title"), "{agent:?}");
            }
        }
    }

    #[test]
    fn only_codex_follows_the_desktop_handoff_in_both_modes() {
        let rule = |agent| {
            let prompt = cli_reference_with_agent(Some(agent), false, true);
            let start = prompt.find("- When the first concrete task").unwrap();
            let end = prompt[start..].find('\n').unwrap() + start;
            prompt[start..end].to_string()
        };
        let first = rule(AgentKind::Cursor);
        for agent in AgentKind::ALL {
            let mcp = mcp_reference_with_agent(Some(agent), false, true);
            for prompt in [rule(agent), mcp] {
                assert_eq!(
                    prompt.contains("mcp__codex_app__set_thread_title"),
                    agent == AgentKind::Codex
                );
                assert_eq!(
                    prompt.contains("protected title ends automatic naming"),
                    matches!(
                        agent,
                        AgentKind::Codex
                            | AgentKind::Claude
                            | AgentKind::Antigravity
                            | AgentKind::Grok
                            | AgentKind::Pi
                    )
                );
            }
            if matches!(
                agent,
                AgentKind::Codex
                    | AgentKind::Claude
                    | AgentKind::Antigravity
                    | AgentKind::Grok
                    | AgentKind::Pi
            ) {
                assert!(rule(agent).contains("agents title -v --"));
            } else {
                assert_eq!(rule(agent), first, "{agent:?}");
            }
        }
    }
}
