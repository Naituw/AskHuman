//! 运行时识别真实 Agent、从 env 取会话 ID、向上 walk 进程树定位 Agent 进程、kill-0 探活。
//!
//! 复刻 `demo/agent-lifecycle/harness/common.cjs` 的实测逻辑（FINDINGS §7.6 / §1.1）：
//! - `detect_running_agent`：从 hook/ask 子进程 env 判定真实 Agent（解决 Cursor 双触发去重）。
//!   顺序 **必须** 先判 Cursor（它也会设 `CLAUDE_PROJECT_DIR`），再 Codex，再 Claude。
//! - `walk_agent_pid`：从本进程向上回溯进程树，取第一个命中 Agent token、且非自身的祖先 pid。
//! - `pid_alive`：`kill(pid, 0)`（unix）判存活。

use std::collections::HashMap;

use super::AgentKind;

/// 进程链节点：pid / 父 pid / 可执行名(comm) / 完整命令行(command)。
#[derive(Debug, Clone)]
struct ProcEntry {
    pid: u32,
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    ppid: u32,
    comm: String,
    command: String,
    /// Exact OS argument vector when available (macOS `KERN_PROCARGS2`, Linux `/proc/<pid>/cmdline`,
    /// Windows `CommandLineToArgvW` split). `None` when only a flattened command line is available.
    argv: Option<Vec<String>>,
}

impl ProcEntry {
    /// Return lowercased tokens plus whether they came from exact OS `argv` boundaries.
    fn command_tokens_lower(&self) -> (Vec<String>, bool) {
        if let Some(argv) = &self.argv {
            (argv.iter().map(|s| s.to_ascii_lowercase()).collect(), true)
        } else {
            let lower = self.command.to_ascii_lowercase();
            let tokens = if lower.contains('"') {
                split_windows_command_line(&lower)
            } else {
                lower.split_whitespace().map(str::to_string).collect()
            };
            (tokens, false)
        }
    }
}

/// Native process facts used by lifecycle binding. Fields that the OS refuses to disclose stay
/// `None`; callers must fail closed rather than substituting another process's identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub parent_pid: u32,
    pub executable: Option<String>,
    pub command_line: Option<String>,
    pub session_id: Option<u32>,
    /// Windows FILETIME ticks since 1601; unavailable on Unix adapters today.
    pub creation_time: Option<u64>,
}

/// 本程序自身可执行文件名的标记（避免把 reporter / daemon / mcp / ask 子进程误判成 Agent）。
/// **只按可执行名匹配**（comm + argv0 basename），**不扫描参数**——否则命令行参数里恰好提到
/// "askhuman" 的 agent（如 `codex exec "用 askhuman 提问…"`）会被误判为自身而被 walk 跳过，
/// 导致 walk 上溯命中外层 agent 或漏报。我们自己的进程 argv0 恒为 `AskHuman`（含旧名 humaninloop），
/// 据此即可精准自识别；reporter 的 `__agent-hook` 是参数、其 argv0 同样是 AskHuman，故无需单列。
const SELF_MARKERS: [&str; 2] = ["askhuman", "humaninloop"];

/// Codex runtime environment markers injected into child shells and hooks.
/// Excludes user-exported configuration variables such as `CODEX_HOME` and `CODEX_CONFIG`,
/// which can be set in a shell profile shared with other agents.
fn is_codex_runtime_env(key: &str) -> bool {
    matches!(
        key,
        "CODEX_THREAD_ID"
            | "CODEX_SANDBOX"
            | "CODEX_SANDBOX_NETWORK_DISABLED"
            | "CODEX_CI"
            | "CODEX_SHELL"
            | "CODEX_MANAGED_BY_NPM"
            | "CODEX_MANAGED_BY_BUN"
    )
}

/// 从一个 env map 判定真实运行的 Agent（去重判据，见 FINDINGS §7.6）。
///
/// `CLAUDE_PROJECT_DIR` **不可** 作判据——Cursor 兼容性也会设它，故必须先判 Cursor。
/// 判不出返回 `None`（调用方应按 intended 处理，避免漏报）。
pub fn detect_running_agent_from(env: &HashMap<String, String>) -> Option<AgentKind> {
    let has = |k: &str| env.contains_key(k);
    if env
        .get("PI_CODING_AGENT")
        .is_some_and(|value| value == "true")
        || has("PI_SESSION_ID")
        || has("PI_SESSION_FILE")
    {
        return Some(AgentKind::Pi);
    }
    // DeepSeek Harness injects both markers into every command its bash tool runs, and the
    // AskHuman plugin sets them for the hook processes it spawns.
    if env.get("DSH_SHELL").is_some_and(|value| value == "1") && has("DSH_SESSION_ID") {
        return Some(AgentKind::Dsh);
    }
    // Grok **必须**最先判：它在**每个** hook 子进程都注入 `CLAUDE_PROJECT_DIR`（Claude 兼容别名），
    // 并会合并触发 `~/.claude`/`~/.cursor` 的兼容 hook。凭 `GROK_HOOK_EVENT`（hook runner 恒注入）/
    // `GROK_SESSION_ID` 认出真实家族是 Grok，配合 reporter 的「running==Grok 且 intended!=Grok 跳过」
    // 去重，避免 Grok 会话被错标成 Claude/Cursor（FINDINGS：兼容读取的坑）。
    if has("GROK_HOOK_EVENT") || has("GROK_SESSION_ID") {
        return Some(AgentKind::Grok);
    }
    if has("CURSOR_AGENT") || has("CURSOR_VERSION") || has("CURSOR_CONVERSATION_ID") {
        return Some(AgentKind::Cursor);
    }
    if env
        .iter()
        .any(|(k, v)| is_codex_runtime_env(k) && !v.trim().is_empty())
    {
        return Some(AgentKind::Codex);
    }
    if has("CLAUDECODE") || has("CLAUDE_CODE_SESSION_ID") {
        return Some(AgentKind::Claude);
    }
    if has("ANTIGRAVITY_CONVERSATION_ID")
        || env
            .get("ANTIGRAVITY_AGENT")
            .is_some_and(|value| !value.trim().is_empty() && value.trim() != "0")
    {
        return Some(AgentKind::Antigravity);
    }
    // Workspace-only variables are weaker fallbacks so an inherited directory marker cannot
    // override another agent's active runtime or session marker.
    if has("GROK_WORKSPACE_ROOT") {
        return Some(AgentKind::Grok);
    }
    if has("CURSOR_PROJECT_DIR") {
        return Some(AgentKind::Cursor);
    }
    None
}

/// 读取本进程 env 判定真实 Agent。
pub fn detect_running_agent() -> Option<AgentKind> {
    detect_running_agent_from(&env_snapshot())
}

/// Identify the Agent that directly invoked a short-lived CLI command. Environment markers are
/// fast and precise; the process-tree fallback covers MCP launchers that clear Agent variables.
/// Unlike the latency-sensitive ask path, metadata-only commands can afford this synchronous walk.
pub fn detect_invoking_agent() -> Option<AgentKind> {
    detect_running_agent().or_else(|| walk_any_agent_from_self().map(|(kind, _)| kind))
}

/// 各家会话 ID 的 env 变量名（shell 工具子进程注入；hook 子进程通常无，靠 stdin）。
pub fn session_id_env_var(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Claude => "CLAUDE_CODE_SESSION_ID",
        AgentKind::Codex => "CODEX_THREAD_ID",
        AgentKind::Cursor => "CURSOR_CONVERSATION_ID",
        // Grok 在每个 hook 子进程注入 `GROK_SESSION_ID`（见 grok hooks 文档）。
        AgentKind::Grok => "GROK_SESSION_ID",
        AgentKind::Pi => "PI_SESSION_ID",
        AgentKind::Antigravity => "ANTIGRAVITY_CONVERSATION_ID",
        AgentKind::Dsh => "DSH_SESSION_ID",
    }
}

/// 从一个 env map 取指定家族的会话 ID。
pub fn session_id_from_env_map(kind: AgentKind, env: &HashMap<String, String>) -> Option<String> {
    if kind == AgentKind::Antigravity {
        return None;
    }
    env.get(session_id_env_var(kind))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// The conversation an Antigravity tool process names in its environment.
///
/// The host sets it for the tools it runs, but a process started from such a tool inherits it
/// unchanged, so it is not authority by itself. Callers pass it on as a candidate and the daemon
/// accepts it only for a conversation its lifecycle hooks have registered as live.
pub fn antigravity_session_candidate(env: &HashMap<String, String>) -> Option<String> {
    let value = env.get(session_id_env_var(AgentKind::Antigravity))?.trim();
    uuid::Uuid::parse_str(value)
        .ok()
        .map(|id| id.hyphenated().to_string())
}

/// A copy of this process's environment. Entries that are not valid Unicode are skipped:
/// `std::env::vars()` panics on them, and release builds abort on panic.
pub(crate) fn env_snapshot() -> HashMap<String, String> {
    std::env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .collect()
}

/// 识别一个进程节点是否「属于」指定家族的 Agent 进程。
///
/// - Claude / Codex：可执行名(comm) 子串含 `claude` / `codex`，或 argv0 basename 等于之。
/// - Cursor：cursor-agent 的可执行名是 `agent`（argv0 basename == `agent`），或命令行特异含 `cursor-agent`。
/// - Grok: the unified build is the file `agent-host-<version>-<platform>`, which `grok`, and since
///   Cursor 3.33 also `cursor-agent` and `agent`, link to. Its file name names it whichever link
///   started it, where argv0 alone cannot tell it from the Node-based Cursor CLI.
fn matches_agent(entry: &ProcEntry, kind: AgentKind) -> bool {
    let comm = basename(&entry.comm).to_ascii_lowercase();
    let command = entry.command.to_ascii_lowercase();
    let argv0_base = command
        .split_whitespace()
        .next()
        .map(basename)
        .unwrap_or_default();
    match kind {
        AgentKind::Claude => comm.contains("claude") || argv0_base == "claude",
        AgentKind::Codex => comm.contains("codex") || argv0_base == "codex",
        AgentKind::Cursor => {
            argv0_base == "agent"
                || comm.contains("cursor-agent")
                || command.contains("cursor-agent")
        }
        // Grok 可执行名为 `grok`（软链）或 `grok-macos-*`（真身），故按子串 `grok` 匹配。
        AgentKind::Grok => {
            comm.contains("grok")
                || argv0_base.contains("grok")
                || is_unified_grok_file(&entry.comm)
        }
        AgentKind::Antigravity => comm == "agy" || argv0_base == "agy" || argv0_base == "agy.exe",
        // Keep Pi matching exact: the two-letter name appears in ordinary arguments frequently.
        AgentKind::Pi => {
            argv0_base == "pi"
                || argv0_base == "pi.js"
                || command.contains("/pi-coding-agent/")
                || command.contains("\\pi-coding-agent\\")
        }
        // DeepSeek Harness runs as a Node script (`node …/bin/dsh web`) or from its own package;
        // `dsh` as a bare argument elsewhere on a command line must not match.
        AgentKind::Dsh => {
            let is_dsh_name = |token: &str| {
                matches!(
                    basename(token).as_str(),
                    "dsh" | "dsh.js" | "dsh.mjs" | "dsh.cjs" | "dsh.exe"
                )
            };
            comm == "dsh"
                || command.split_whitespace().take(3).any(is_dsh_name)
                || command.contains("/@deepseek-ai/dsh/")
                || command.contains("\\@deepseek-ai\\dsh\\")
        }
    }
}

/// 识别一个进程节点是否为 Codex「共享 app-server 守护」而非 TUI 本体（spec D25/D27）。
///
/// 新版 Codex TUI 经 Unix domain socket 连一个**长寿共享 app-server 守护**跑 agent，hook / 工具 /
/// MCP 子进程都跑在 app-server 的进程树里 → 从子进程向上 walk **只会命中 app-server、永远拿不到
/// TUI pid**；且该守护多会话共用、可 reparent 到 PID 1。故把它的 pid 当作「无可用会话 pid」
/// （`walk_agent_pid` 命中它即返回 None，让该会话落到 registry 的「无 pid」路径 = 同 Claude 被
/// PID-scrub 时）。
///
/// 判据（D27 主判据）：命令行里基名为 `codex` 的令牌之后，**跳过前导全局选项**，第一个非选项
/// token 是 `app-server` 子命令（覆盖 `codex app-server …`、`node <path>/codex app-server …`，
/// 以及 ChatGPT / Codex Desktop 的 `codex -c features.…=true app-server …`）。
///
/// 只认「codex 后的子命令位」而非「参数里任意出现 app-server」，以免把提示词里恰好含
/// "app-server" 的 TUI（如 `codex exec "用 app-server 提问"`）误判。嵌入 / 旧模式 TUI 命令为纯
/// `codex`（子命令是 `exec`/`resume`/无）→ 返回 false，pid 照常可用。
/// Unwrap supported launcher wrappers (`env`, `node`, `bun`, `deno`, `npx`, etc.) and return the
/// invoked executable/script token alongside its remaining arguments, without scanning arguments
/// of an unrelated script.
fn invoked_executable<'a, 'b>(tokens: &'b [&'a str]) -> Option<(&'a str, &'b [&'a str])> {
    let mut slice = tokens;
    for _ in 0..3 {
        let first = *slice.first()?;
        let base = basename(first).to_ascii_lowercase();
        if base == "env" {
            let mut i = 1;
            while i < slice.len() {
                let tok = slice[i];
                if tok == "--" {
                    i += 1;
                    break;
                }
                if tok.starts_with('-') {
                    if !tok.contains('=')
                        && matches!(
                            tok.to_ascii_lowercase().as_str(),
                            "-u" | "--unset" | "-c" | "--chdir" | "-s" | "--split-string"
                        )
                    {
                        i += 2;
                    } else {
                        i += 1;
                    }
                    continue;
                }
                if tok.contains('=')
                    && !tok.starts_with('/')
                    && !tok.starts_with('\\')
                    && !tok.starts_with('.')
                {
                    i += 1;
                    continue;
                }
                break;
            }
            slice = slice.get(i..)?;
            continue;
        }
        if matches!(
            base.as_str(),
            "node" | "nodejs" | "bun" | "deno" | "npx" | "tsx" | "ts-node" | "volta-shim"
        ) {
            let mut i = 1;
            let mut skipped_runner_sub = false;
            while i < slice.len() {
                let tok = slice[i];
                if tok == "--" {
                    i += 1;
                    break;
                }
                if !tok.starts_with('-') {
                    if !skipped_runner_sub
                        && matches!(base.as_str(), "bun" | "deno")
                        && matches!(tok.to_ascii_lowercase().as_str(), "run" | "x")
                    {
                        skipped_runner_sub = true;
                        i += 1;
                        continue;
                    }
                    break;
                }
                let opt = tok.to_ascii_lowercase();
                let opt_name = opt.split_once('=').map_or(opt.as_str(), |(k, _)| k);
                if matches!(base.as_str(), "node" | "nodejs" | "bun" | "deno")
                    && matches!(opt_name, "-e" | "--eval" | "-p" | "--print")
                {
                    return None;
                }
                if base == "npx" && matches!(opt_name, "-c" | "--call") {
                    return None;
                }
                if !opt.contains('=')
                    && ((base == "npx" && matches!(opt_name, "-p" | "--package"))
                        || matches!(
                            opt_name,
                            "-r" | "--require"
                                | "--import"
                                | "--loader"
                                | "--experimental-loader"
                                | "-c"
                                | "--conditions"
                                | "--env-file"
                                | "--env-file-if-exists"
                                | "--title"
                                | "--redirect-warnings"
                                | "--diagnostic-dir"
                                | "--heap-prof-dir"
                                | "--cpu-prof-dir"
                        ))
                {
                    i += 2;
                    continue;
                }
                i += 1;
            }
            let script = *slice.get(i)?;
            return Some((script, &slice[i + 1..]));
        }
        return Some((first, &slice[1..]));
    }
    None
}

/// Return the argument slice following `target` (either invoked directly or in the script position
/// of a supported wrapper such as `node` or `env`), without scanning arguments of another script.
fn executable_args<'a, 'b>(tokens: &'b [&'a str], target: &str) -> Option<&'b [&'a str]> {
    let (exec, rest) = invoked_executable(tokens)?;
    basename(exec).eq_ignore_ascii_case(target).then_some(rest)
}

fn executable_subcommand<'a>(
    tokens: &[&'a str],
    target: &str,
    parse: fn(&[&'a str]) -> Option<&'a str>,
) -> Option<&'a str> {
    parse(executable_args(tokens, target)?)
}

/// Classification of a `codex app-server` ancestor process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodexAppServerKind {
    /// Multi-session or ambiguous `codex app-server` host (fail-closed): managed daemon,
    /// socket/WebSocket listener, ChatGPT/Codex Desktop/IDE host, or bare `codex app-server`.
    Shared,
    /// Dedicated single-session `codex app-server --stdio` subprocess with no shared-host flags.
    PrivateStdio,
}

/// Value-taking options accepted after `codex app-server` (from `codex app-server --help`).
const CODEX_APP_SERVER_VALUE_OPTS: &[&str] = &[
    "-c",
    "--config",
    "--enable",
    "--disable",
    "--startup-client-info",
    "--cloud-skills-snapshot",
    "--code-mode-host",
    "--listen",
    "--ws-auth",
    "--ws-token-file",
    "--ws-token-sha256",
    "--ws-shared-secret-file",
    "--ws-issuer",
    "--ws-audience",
    "--ws-max-clock-skew-seconds",
];

fn is_shared_app_server_opt(opt: &str) -> bool {
    let name = opt.split_once('=').map_or(opt, |(k, _)| k);
    matches!(
        name,
        "--managed-daemon" | "--analytics-default-enabled" | "--listen"
    ) || name.starts_with("--ws-")
}

/// Classify a `codex app-server` process. Only an exact standalone `--stdio` argument (verified
/// from exact OS `argv`) without shared-host flags or nested `app-server` subcommands (`daemon`,
/// `proxy`, etc.) resolves as a dedicated single-session child; bare `codex app-server`,
/// `--listen stdio://`, and flattened commands without exact `argv` remain `Shared` because Codex
/// Desktop, ChatGPT, and IDE extensions multiplex sessions over stdio too.
fn codex_app_server_kind(entry: &ProcEntry) -> Option<CodexAppServerKind> {
    let (owned_tokens, exact_argv) = entry.command_tokens_lower();
    let tokens: Vec<&str> = owned_tokens.iter().map(String::as_str).collect();
    let codex_args = executable_args(&tokens, "codex")?;
    let (pre_args, sub, post_args) = codex_subcommand_split(codex_args)?;
    if sub != "app-server" {
        return None;
    }
    // Without exact OS `argv` boundaries, a flattened command line could split a quoted config
    // value containing `--stdio`; fail closed to `Shared`.
    if !exact_argv {
        return Some(CodexAppServerKind::Shared);
    }

    let mut i = 0;
    while i < pre_args.len() {
        let t = pre_args[i];
        if is_shared_app_server_opt(t) {
            return Some(CodexAppServerKind::Shared);
        }
        if !t.contains('=') && CODEX_VALUE_OPTS.contains(&t) {
            i += 2;
            continue;
        }
        i += 1;
    }

    let mut has_stdio = false;
    let mut j = 0;
    while j < post_args.len() {
        let t = post_args[j];
        if t == "--" {
            break;
        }
        if is_shared_app_server_opt(t) {
            return Some(CodexAppServerKind::Shared);
        }
        if t == "--stdio" {
            has_stdio = true;
            j += 1;
            continue;
        }
        if !t.starts_with('-') {
            if matches!(
                t,
                "daemon" | "proxy" | "generate-ts" | "generate-json-schema" | "help"
            ) {
                return Some(CodexAppServerKind::Shared);
            }
            j += 1;
            continue;
        }
        if !t.contains('=') && CODEX_APP_SERVER_VALUE_OPTS.contains(&t) {
            j += 2;
            continue;
        }
        j += 1;
    }

    Some(if has_stdio {
        CodexAppServerKind::PrivateStdio
    } else {
        CodexAppServerKind::Shared
    })
}

#[cfg(test)]
fn is_shared_app_server(entry: &ProcEntry) -> bool {
    codex_app_server_kind(entry) == Some(CodexAppServerKind::Shared)
}

/// Identifies a shared `agy acp` process (such as an external host's Antigravity provider) that can host
/// multiple `session/new` conversations under a single PID. Returning `None` from `walk_agent_pid`
/// avoids same-PID eviction across concurrent ACP sessions.
fn is_shared_agy_acp(entry: &ProcEntry) -> bool {
    let (owned_tokens, _) = entry.command_tokens_lower();
    let tokens: Vec<&str> = owned_tokens.iter().map(String::as_str).collect();
    executable_subcommand(&tokens, "agy", agy_subcommand) == Some("acp")
}

/// Identifies the shared `agent-host-daemon` background daemon shared across Cursor 3.33+
/// (`grokBuildBrand`), Grok Bot.app, and Grok CLI 2.0.15+. Because multiple sessions across brands
/// run under one detached daemon PID, callers must skip it rather than binding any session PID
/// or attributing it to a single `AgentKind`.
fn is_shared_agent_host_daemon(entry: &ProcEntry) -> bool {
    let is_daemon_name = |name: &str| {
        matches!(
            name,
            "grok-agents" | "cursor-agents" | "molten-glass" | "agent-host-daemon"
        )
    };
    let has_daemon_dir = |path: &str| {
        let lower = path.to_ascii_lowercase();
        lower.contains("/agent-host-daemon/") || lower.contains("\\agent-host-daemon\\")
    };
    let comm_base = basename(&entry.comm).to_ascii_lowercase();
    if is_daemon_name(&comm_base) || has_daemon_dir(&entry.comm) {
        return true;
    }
    let (owned_tokens, _) = entry.command_tokens_lower();
    let tokens: Vec<&str> = owned_tokens.iter().map(String::as_str).collect();
    if let Some(argv0) = tokens.first() {
        if is_daemon_name(&basename(argv0)) || has_daemon_dir(argv0) {
            return true;
        }
    }
    if let Some((script, _)) = invoked_executable(&tokens) {
        if is_daemon_name(&basename(script)) || has_daemon_dir(script) {
            return true;
        }
    }
    false
}

const AGY_VALUE_OPTS: &[&str] = &[
    "--gemini-dir",
    "--app-data-dir",
    "--workspace",
    "--model",
    "-m",
    "--config",
    "-c",
];

fn agy_subcommand<'a>(args: &[&'a str]) -> Option<&'a str> {
    let mut i = 0;
    while i < args.len() {
        let t = args[i];
        if t == "--" {
            return None;
        }
        if !t.starts_with('-') {
            return Some(t);
        }
        if t.contains('=') {
            i += 1;
            continue;
        }
        if AGY_VALUE_OPTS.contains(&t) {
            i += 2;
            continue;
        }
        i += 1;
    }
    None
}

/// Codex CLI 在 argv0（或包装路径中的 `…/codex`）之后、**子命令之前**常见的取值型全局选项。
/// 命中时需连同下一 token（选项值）一起跳过，才能正确定位子命令（D27 / ChatGPT Desktop）。
const CODEX_VALUE_OPTS: &[&str] = &[
    "-c",
    "--config",
    "-m",
    "--model",
    "-p",
    "--profile",
    "--cdn-base-url",
    // The remaining value-taking global options of `codex --help` (0.163.0). Without them a
    // leading `-s read-only exec …` would put `read-only` in the subcommand slot.
    "-s",
    "--sandbox",
    "-a",
    "--ask-for-approval",
    "-C",
    "--cd",
    "-i",
    "--image",
    "--add-dir",
    "--enable",
    "--disable",
    "--env",
    "--remote",
    "--remote-auth-token-env",
    "--local-provider",
];

/// 从 `codex` 之后的参数里取出**第一个非选项 token**（即子命令位）；全是选项则 `None`。
///
/// 跳过规则：`--flag=value` / `-c=value` 计一个 token；已知取值型选项（见 `CODEX_VALUE_OPTS`）
/// 再吞掉紧随的值；其余以 `-` 开头的当作 boolean / 未知 flag 只跳自身。这样
/// `codex -c features.code_mode_host=true app-server …` 的子命令仍是 `app-server`，而
/// `codex exec … app-server …` 的子命令仍是 `exec`。
fn codex_subcommand<'a>(args: &[&'a str]) -> Option<&'a str> {
    codex_subcommand_split(args).map(|(_, sub, _)| sub)
}

fn codex_subcommand_split<'a, 'b>(
    args: &'b [&'a str],
) -> Option<(&'b [&'a str], &'a str, &'b [&'a str])> {
    let mut i = 0;
    while i < args.len() {
        let t = args[i];
        if t == "--" {
            return None;
        }
        if !t.starts_with('-') {
            return Some((&args[..i], t, &args[i + 1..]));
        }
        if t.contains('=') {
            i += 1;
            continue;
        }
        if CODEX_VALUE_OPTS.contains(&t) {
            i += 2;
            continue;
        }
        i += 1;
    }
    None
}

fn is_self(entry: &ProcEntry) -> bool {
    let comm = basename(&entry.comm).to_ascii_lowercase();
    let argv0_base = entry
        .command
        .split_whitespace()
        .next()
        .map(basename)
        .unwrap_or_default()
        .to_ascii_lowercase();
    SELF_MARKERS
        .iter()
        .any(|m| comm.contains(m) || argv0_base.contains(m))
}

fn basename(p: &str) -> String {
    let name = p
        .trim_matches('"')
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(p)
        .trim_matches('"');
    name.strip_suffix(".exe").unwrap_or(name).to_string()
}

/// Whether `path_or_name` is the file of the unified Grok program, `agent-host-<version>-<platform>`
/// (Grok 2.0 and Cursor 3.33+). `grok`, `cursor-agent` and `agent` are links to it, so the file
/// names the program whichever of them started it. The version after the prefix is what tells it
/// from the shared `agent-host-daemon`, which is another program.
pub fn is_unified_grok_file(path_or_name: &str) -> bool {
    basename(path_or_name)
        .to_ascii_lowercase()
        .strip_prefix("agent-host-")
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
}

/// Outcome of walking a hook or tool process chain for an Agent ancestor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PidResolution {
    /// Dedicated per-session Agent process PID.
    Session(u32),
    /// Shared multi-session host daemon (`codex app-server`, `agy acp`, `agent-host-daemon`).
    /// Its PID and inherited environment are shared across sessions and cannot identify one session.
    SharedHost,
    /// No matching Agent ancestor was found.
    None,
}

impl PidResolution {
    pub fn pid(self) -> Option<u32> {
        match self {
            Self::Session(pid) => Some(pid),
            Self::SharedHost | Self::None => None,
        }
    }

    pub fn is_shared_host(self) -> bool {
        matches!(self, Self::SharedHost)
    }
}

/// Walk upward from `start_pid` and classify the nearest matching non-self Agent ancestor.
pub fn resolve_agent_pid(kind: AgentKind, start_pid: u32) -> PidResolution {
    let chain = process_chain(start_pid);
    resolve_agent_pid_in_chain(kind, &chain)
}

fn resolve_agent_pid_in_chain(kind: AgentKind, chain: &[ProcEntry]) -> PidResolution {
    for entry in chain.iter().filter(|e| !is_self(e)) {
        if is_shared_agent_host_daemon(entry) {
            if matches!(kind, AgentKind::Grok | AgentKind::Cursor) {
                return PidResolution::SharedHost;
            }
            continue;
        }
        // Check Codex app-server before `matches_agent` so wrapper commands such as
        // `node /opt/homebrew/bin/codex app-server ...` classify consistently too.
        if kind == AgentKind::Codex {
            match codex_app_server_kind(entry) {
                Some(CodexAppServerKind::Shared) => return PidResolution::SharedHost,
                Some(CodexAppServerKind::PrivateStdio) => {
                    return PidResolution::Session(entry.pid);
                }
                None => {}
            }
        }
        if kind == AgentKind::Antigravity && is_shared_agy_acp(entry) {
            return PidResolution::SharedHost;
        }
        if !matches_agent(entry, kind) {
            continue;
        }
        return PidResolution::Session(entry.pid);
    }
    PidResolution::None
}

/// 从 `start_pid` 向上回溯进程树，返回第一个命中指定家族、且非自身的祖先 pid。
/// 找不到时返回 `None` → 调用方落 TTL 兜底。
///
/// spec D25/D27：Codex 命中的祖先若是**共享 app-server 守护**（`is_shared_app_server`）→ 返回
/// `None`（walk 只会命中它、拿不到 TUI pid；该会话按「无 pid」路径治理，见 registry）。
pub fn walk_agent_pid(kind: AgentKind, start_pid: u32) -> Option<u32> {
    resolve_agent_pid(kind, start_pid).pid()
}

#[cfg(test)]
fn walk_agent_pid_in_chain(kind: AgentKind, chain: &[ProcEntry]) -> Option<u32> {
    resolve_agent_pid_in_chain(kind, chain).pid()
}

/// 从 `start_pid` 向上回溯，返回最近的（非自身）Agent 祖先及其家族。
///
/// 用于 **env 判不出家族** 的兜底——典型为 MCP 模式：agent 启动 STDIO MCP server 时
/// `env_clear()`，子进程看不到任何 `CODEX_*`/`CURSOR_*`/`CLAUDE*` 变量（既判不出家族、也拿不到
/// 会话 ID），但进程树依旧能定位到 agent 本体。返回的 pid 是当次现取、真实存活的（可用作 registry
/// 按 pid 匹配的键）；拿不到 `session_id`。
pub fn walk_any_agent(start_pid: u32) -> Option<(AgentKind, u32)> {
    walk_any_agent_in_chain(&process_chain(start_pid))
}

fn walk_any_agent_in_chain(chain: &[ProcEntry]) -> Option<(AgentKind, u32)> {
    const KINDS: [AgentKind; 7] = [
        AgentKind::Pi,
        AgentKind::Dsh,
        AgentKind::Grok,
        AgentKind::Codex,
        AgentKind::Claude,
        AgentKind::Cursor,
        AgentKind::Antigravity,
    ];
    for entry in chain.iter().filter(|e| !is_self(e)) {
        // Stop at any shared multi-session host rather than crossing upward into an outer Agent.
        if is_shared_agent_host_daemon(entry) {
            return None;
        }
        match codex_app_server_kind(entry) {
            Some(CodexAppServerKind::Shared) => return None,
            Some(CodexAppServerKind::PrivateStdio) => return Some((AgentKind::Codex, entry.pid)),
            None => {}
        }
        if is_shared_agy_acp(entry) {
            return None;
        }
        if let Some(kind) = KINDS.iter().copied().find(|&k| matches_agent(entry, k)) {
            return Some((kind, entry.pid));
        }
    }
    None
}

/// 从当前进程向上 walk 定位最近的任意家族 Agent 祖先（kind + pid）。
pub fn walk_any_agent_from_self() -> Option<(AgentKind, u32)> {
    walk_any_agent(std::process::id())
}

fn has_any_agent_ancestor_in_chain(chain: &[ProcEntry]) -> bool {
    const KINDS: [AgentKind; 7] = [
        AgentKind::Pi,
        AgentKind::Dsh,
        AgentKind::Grok,
        AgentKind::Codex,
        AgentKind::Claude,
        AgentKind::Cursor,
        AgentKind::Antigravity,
    ];
    chain.iter().filter(|e| !is_self(e)).any(|e| {
        is_shared_agent_host_daemon(e)
            || codex_app_server_kind(e).is_some()
            || is_shared_agy_acp(e)
            || KINDS.iter().any(|&k| matches_agent(e, k))
    })
}

/// A shared host is an Agent boundary, but its PID cannot identify a session.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CollabAncestry {
    Session(AgentKind, u32),
    Shared(Option<AgentKind>),
    Outside,
}

pub(crate) fn collab_ancestry(pid: u32) -> Option<CollabAncestry> {
    collab_ancestry_in(&process_chain(pid))
}

fn collab_ancestry_in(chain: &[ProcEntry]) -> Option<CollabAncestry> {
    for entry in chain.iter().filter(|e| !is_self(e)) {
        if is_shared_agent_host_daemon(entry) {
            return Some(CollabAncestry::Shared(None));
        }
        match codex_app_server_kind(entry) {
            Some(CodexAppServerKind::Shared) => {
                return Some(CollabAncestry::Shared(Some(AgentKind::Codex)));
            }
            Some(CodexAppServerKind::PrivateStdio) => {
                return Some(CollabAncestry::Session(AgentKind::Codex, entry.pid));
            }
            None => {}
        }
        if is_shared_agy_acp(entry) {
            return Some(CollabAncestry::Shared(Some(AgentKind::Antigravity)));
        }
        if let Some((kind, pid)) = walk_any_agent_in_chain(std::slice::from_ref(entry)) {
            return Some(CollabAncestry::Session(kind, pid));
        }
    }
    // A truncated walk cannot prove the caller is outside every Agent.
    (chain.last()?.ppid <= 1).then_some(CollabAncestry::Outside)
}

/// True when any non-self ancestor in the current process chain is an Agent runtime or a shared
/// multi-session Agent host daemon (`agent-host-daemon` / `grok-agents`, `codex app-server`,
/// `agy acp`), even when environment variables were stripped (`env -i`).
pub fn has_any_agent_ancestor_from_self() -> bool {
    has_any_agent_ancestor_in_chain(&process_chain(std::process::id()))
}

/// Codex subcommands that run a task without a human attending it (`codex exec`, its alias `e`,
/// and `codex review`, which the CLI dispatches to the same non-interactive runner).
pub const DELEGATED_CODEX_SUBCOMMANDS: [&str; 3] = ["exec", "e", "review"];

/// Families searched by [`nearest_agent_invocation`], in the same order as [`walk_any_agent`].
const AGENT_KINDS: [AgentKind; 5] = [
    AgentKind::Pi,
    AgentKind::Grok,
    AgentKind::Codex,
    AgentKind::Claude,
    AgentKind::Cursor,
];

/// How the nearest Agent ancestor of a process was started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentInvocation {
    pub kind: AgentKind,
    pub pid: u32,
    /// Codex only: the first non-option argument after the executable (`exec`, `app-server`,
    /// `resume`, …), taken from the exact argument vector. `None` when it is a plain interactive
    /// launch or when the OS refuses to disclose the arguments.
    pub codex_subcommand: Option<String>,
}

impl AgentInvocation {
    /// True for a Codex process started as `codex exec` / `codex e` / `codex review`.
    pub fn is_delegated_codex_command(&self) -> bool {
        self.kind == AgentKind::Codex
            && self
                .codex_subcommand
                .as_deref()
                .is_some_and(|sub| DELEGATED_CODEX_SUBCOMMANDS.contains(&sub))
    }
}

/// Find the nearest Agent ancestor of `start_pid` within `max_hops` process-table hops.
///
/// Unlike [`walk_any_agent`] (two `ps` calls per hop, all the way to the root), this issues one
/// cheap query per hop and stops at the first Agent, so it is affordable in once-per-session or
/// once-per-process paths (SessionStart hook, MCP startup, Stop / permission fallback). It is
/// **not** meant for per-tool-call hooks. The Codex subcommand comes from the exact argument
/// vector, not from `ps` output (which flattens argv): `codex "review the diff"` is an interactive
/// session with a prompt, and only a real `review` argument counts as the subcommand.
pub fn nearest_agent_invocation(start_pid: u32, max_hops: usize) -> Option<AgentInvocation> {
    nearest_in_chain(&process_chain_bounded(start_pid, max_hops), &exact_argv)
}

fn nearest_in_chain(
    chain: &[ProcEntry],
    argv_of: &dyn Fn(&ProcEntry) -> Option<Vec<String>>,
) -> Option<AgentInvocation> {
    let (entry, kind) = chain
        .iter()
        .filter(|entry| !is_self(entry) && !is_shared_agent_host_daemon(entry))
        .find_map(|entry| {
            if codex_app_server_kind(entry).is_some() {
                return Some((entry, AgentKind::Codex));
            }
            AGENT_KINDS
                .iter()
                .copied()
                .find(|&kind| matches_agent(entry, kind))
                .map(|kind| (entry, kind))
        })?;
    let codex_subcommand = (kind == AgentKind::Codex)
        .then(|| argv_of(entry).and_then(|argv| codex_subcommand_from_argv(&argv)))
        .flatten();
    Some(AgentInvocation {
        kind,
        pid: entry.pid,
        codex_subcommand,
    })
}

/// Subcommand slot of a Codex argument vector whose element 0 is the executable (or a wrapper).
fn codex_subcommand_from_argv(argv: &[String]) -> Option<String> {
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    if let Some(args) = executable_args(&refs, "codex") {
        return codex_subcommand(args).map(str::to_string);
    }
    let rest = refs.get(1..)?;
    codex_subcommand(rest).map(str::to_string)
}

/// Inspect only the CLI process identified by the daemon's caller check. Shared hosts
/// cannot tell us the permission of one of their sessions.
pub(crate) fn cli_yolo(kind: AgentKind, pid: u32) -> bool {
    #[cfg(windows)]
    let argv = inspect_process(pid)
        .and_then(|process| process.command_line)
        .map(|command| split_windows_command_line(&command));
    #[cfg(not(windows))]
    let argv = process_argv(pid);
    argv.is_some_and(|argv| yolo_from_argv(kind, &argv))
}

fn yolo_from_argv(kind: AgentKind, argv: &[String]) -> bool {
    use AgentKind::*;
    let flag = crate::integrations::agent_launch::yolo_flag(kind);
    if flag.is_empty() {
        return false;
    }
    let mut args = argv.iter().skip(1).map(String::as_str).peekable();
    if kind == Cursor && args.peek() == Some(&"--use-system-ca") {
        args.next();
    }
    if kind == Cursor && args.peek().is_some_and(|path| basename(path) == "index.js") {
        args.next();
    }
    let mut yolo = false;
    let mut subcommand = false;
    // Only cross known options. In particular, a prompt or option value can be
    // exactly the same string as the full-access switch.
    while let Some(arg) = args.next() {
        if arg == flag
            || matches!(
                (kind, arg),
                (Codex, "--yolo") | (Cursor, "--always-approve")
            )
        {
            yolo = true;
            continue;
        }
        let (name, inline) = arg
            .split_once('=')
            .map_or((arg, None), |(k, v)| (k, Some(v)));
        match (kind, name) {
            (_, "--") => break,
            (Codex, "exec" | "e" | "review" | "fork" | "resume") if !subcommand => {
                subcommand = true;
            }
            (Codex, "app-server") | (Antigravity, "acp" | "server" | "--hub") => return false,
            (Claude | Grok, "--permission-mode") => {
                if inline.or_else(|| args.next()) != Some("bypassPermissions") {
                    return false;
                }
                yolo = true;
            }
            (Codex, "--sandbox" | "-s" | "--ask-for-approval" | "-a" | "--approve-for-me")
            | (Antigravity, "--sandbox" | "--mode") => return false,
            (Codex, "--no-alt-screen" | "--oss" | "--search" | "--last" | "--json")
            | (Antigravity, "--no-server" | "--continue" | "-c")
            | (Claude, "--print" | "-p" | "--allow-dangerously-skip-permissions")
            | (Claude | Grok, "--continue" | "-c" | "--fork-session") => {}
            (Codex, opt) if CODEX_VALUE_OPTS.contains(&opt) => {
                if inline.is_none() {
                    args.next();
                }
            }
            (_, "--model" | "--effort")
            | (Grok, "--reasoning-effort")
            | (Grok | Cursor, "-m")
            | (
                Claude | Grok,
                "--resume" | "-r" | "--session-id" | "--system-prompt" | "--append-system-prompt",
            )
            | (
                Antigravity,
                "--conversation" | "-r" | "--resume" | "--agent" | "--project" | "--add-dir",
            ) => {
                if inline.is_none() {
                    args.next();
                }
            }
            _ => break,
        }
    }
    yolo
}

#[cfg(windows)]
fn exact_argv(entry: &ProcEntry) -> Option<Vec<String>> {
    // The Windows command line keeps the original quoting, so it can be split faithfully.
    entry
        .argv
        .clone()
        .or_else(|| Some(split_windows_command_line(&entry.command)))
}

#[cfg(not(windows))]
fn exact_argv(entry: &ProcEntry) -> Option<Vec<String>> {
    entry.argv.clone().or_else(|| process_argv(entry.pid))
}

/// Split a Windows command line following the `CommandLineToArgvW` quoting rules.
fn split_windows_command_line(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut has_token = false;
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            '\\' => {
                let mut backslashes = 0;
                while index < chars.len() && chars[index] == '\\' {
                    backslashes += 1;
                    index += 1;
                }
                has_token = true;
                if index < chars.len() && chars[index] == '"' {
                    current.push_str(&"\\".repeat(backslashes / 2));
                    if backslashes % 2 == 1 {
                        // An odd run escapes the quote; an even run leaves it as a delimiter.
                        current.push('"');
                        index += 1;
                    }
                } else {
                    current.push_str(&"\\".repeat(backslashes));
                }
                continue;
            }
            '"' => {
                in_quotes = !in_quotes;
                has_token = true;
            }
            ch if ch.is_whitespace() && !in_quotes => {
                if has_token {
                    args.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            ch => {
                current.push(ch);
                has_token = true;
            }
        }
        index += 1;
    }
    if has_token {
        args.push(current);
    }
    args
}

/// Raw `KERN_PROCARGS2` buffer for a process on macOS, without spawning `ps`.
#[cfg(target_os = "macos")]
fn procargs2_raw(pid: u32) -> Option<Vec<u8>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
    let mut size: libc::size_t = 0;
    // SAFETY: `mib` has three valid entries; a null buffer asks the kernel for the needed size.
    let status = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 || size == 0 {
        return None;
    }
    let mut buffer = vec![0u8; size];
    // SAFETY: `buffer` is writable for `size` bytes and `size` is updated to the bytes written.
    let status = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buffer.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 {
        return None;
    }
    buffer.truncate(size);
    Some(buffer)
}

/// Exact `argv` of a process on macOS (`KERN_PROCARGS2`), without spawning `ps`.
#[cfg(target_os = "macos")]
fn process_argv(pid: u32) -> Option<Vec<String>> {
    parse_procargs2(&procargs2_raw(pid)?)
}

/// Environment variables of a process on macOS (`KERN_PROCARGS2`), without spawning `ps`.
#[cfg(target_os = "macos")]
pub fn process_env(pid: u32) -> Option<HashMap<String, String>> {
    parse_procargs2_env(&procargs2_raw(pid)?)
}

/// Linux exposes the initial environment as NUL-separated key/value pairs.
#[cfg(target_os = "linux")]
pub fn process_env(pid: u32) -> Option<HashMap<String, String>> {
    let raw = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    Some(
        raw.split(|byte| *byte == 0)
            .filter_map(|entry| {
                let (key, value) = entry.split_at(entry.iter().position(|b| *b == b'=')?);
                Some((
                    std::str::from_utf8(key).ok()?.to_owned(),
                    String::from_utf8_lossy(&value[1..]).into_owned(),
                ))
            })
            .collect(),
    )
}

/// Read a process's environment, falling back to its ancestors below the terminal server
/// when the target process cleared its own environment.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn find_process_env_with(pid: u32, required_key: &str) -> Option<HashMap<String, String>> {
    if let Some(env) = process_env(pid) {
        if env.get(required_key).is_some_and(|v| !v.trim().is_empty()) {
            return Some(env);
        }
    }
    for entry in process_chain(pid).into_iter().skip(1) {
        if terminal_of_entry(&entry).is_some() {
            break;
        }
        if let Some(env) = process_env(entry.pid) {
            if env.get(required_key).is_some_and(|v| !v.trim().is_empty()) {
                return Some(env);
            }
        }
    }
    None
}

/// Layout of `KERN_PROCARGS2`: native-endian `argc`, the executable path, NUL padding, then `argc`
/// NUL-terminated arguments followed by the environment.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_procargs2(buffer: &[u8]) -> Option<Vec<String>> {
    parse_procargs2_parts(buffer).map(|(args, _)| args)
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_procargs2_env(buffer: &[u8]) -> Option<HashMap<String, String>> {
    parse_procargs2_parts(buffer).map(|(_, env)| env)
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_procargs2_parts(buffer: &[u8]) -> Option<(Vec<String>, HashMap<String, String>)> {
    let argc = i32::from_ne_bytes(buffer.get(..4)?.try_into().ok()?);
    let argc = usize::try_from(argc).ok()?;
    let mut position = 4;
    while *buffer.get(position)? != 0 {
        position += 1;
    }
    while buffer.get(position) == Some(&0) {
        position += 1;
    }
    let mut args = Vec::with_capacity(argc);
    for _ in 0..argc {
        let start = position;
        while *buffer.get(position)? != 0 {
            position += 1;
        }
        args.push(String::from_utf8_lossy(&buffer[start..position]).into_owned());
        position += 1;
    }
    let mut env = HashMap::new();
    while position < buffer.len() {
        if buffer[position] == 0 {
            break;
        }
        let start = position;
        while position < buffer.len() && buffer[position] != 0 {
            position += 1;
        }
        let entry = String::from_utf8_lossy(&buffer[start..position]);
        if let Some((key, value)) = entry.split_once('=') {
            env.insert(key.to_string(), value.to_string());
        }
        if position < buffer.len() {
            position += 1;
        }
    }
    Some((args, env))
}

/// Exact `argv` of a process on Linux (`/proc/<pid>/cmdline`, NUL separated).
#[cfg(target_os = "linux")]
fn process_argv(pid: u32) -> Option<Vec<String>> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    split_nul_separated(&raw)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn split_nul_separated(raw: &[u8]) -> Option<Vec<String>> {
    if raw.is_empty() {
        return None;
    }
    let body = raw.strip_suffix(&[0]).unwrap_or(raw);
    Some(
        body.split(|byte| *byte == 0)
            .map(|part| String::from_utf8_lossy(part).into_owned())
            .collect(),
    )
}

/// Other platforms cannot disclose argv exactly; callers then treat the launch as interactive.
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn process_argv(_pid: u32) -> Option<Vec<String>> {
    None
}

/// Return the direct parent process id using the platform process snapshot.
pub fn parent_pid(pid: u32) -> Option<u32> {
    #[cfg(target_os = "macos")]
    {
        macos_pid_bsdinfo(pid)
            .map(|(ppid, _)| ppid)
            .filter(|parent| *parent != 0)
    }
    #[cfg(not(target_os = "macos"))]
    {
        process_chain(pid)
            .first()
            .map(|entry| entry.ppid)
            .filter(|parent| *parent != 0)
    }
}

/// Inspect one process without launching helper subprocesses on macOS or Windows.
pub fn inspect_process(pid: u32) -> Option<ProcessIdentity> {
    #[cfg(target_os = "macos")]
    {
        let (parent_pid, bsd_name) = macos_pid_bsdinfo(pid)?;
        let exec_path = macos_pid_path(pid);
        let executable = exec_path
            .clone()
            .or_else(|| (!bsd_name.is_empty()).then_some(bsd_name));
        let command_line = macos_pid_args(pid)
            .filter(|args| !args.is_empty())
            .map(|args| args.join(" "))
            .or(exec_path);
        Some(ProcessIdentity {
            pid,
            parent_pid,
            executable,
            command_line,
            session_id: None,
            creation_time: None,
        })
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        #[cfg(target_os = "linux")]
        let (parent_pid, executable) = (
            ps_ppid_comm(pid)?.0,
            std::fs::read_link(format!("/proc/{pid}/exe"))
                .ok()?
                .into_os_string()
                .into_string()
                .ok()?,
        );
        #[cfg(not(target_os = "linux"))]
        let (parent_pid, executable) = ps_ppid_comm(pid)?;
        Some(ProcessIdentity {
            pid,
            parent_pid,
            executable: (!executable.is_empty()).then_some(executable),
            command_line: ps_command(pid),
            session_id: None,
            creation_time: None,
        })
    }
    #[cfg(windows)]
    {
        inspect_process_windows(pid)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        None
    }
}

/// 识别 `pid` 所在的终端 App：沿进程链向上找首个已知终端祖先，返回稳定标识串
/// （`apple-terminal` / `iterm2` / `ghostty` / `kitty` / `wezterm` / `alacritty` / `tmux`
/// / `vscode` / `cursor`）；找不到返回 `None`。
///
/// 供 Agent 状态窗口「聚焦终端」按钮**按支持度显隐**：前端仅对已支持的终端（v1 = `apple-terminal`）
/// 展示按钮。tmux 在外层终端之前命中（pane 与外层 Tab 不是同一个，单纯聚焦外层 Tab 不准），故视为
/// 暂不支持。
pub fn terminal_kind(pid: u32) -> Option<&'static str> {
    terminal_kind_in_chain(&process_chain(pid))
}

fn terminal_kind_in_chain(chain: &[ProcEntry]) -> Option<&'static str> {
    chain.iter().find_map(terminal_of_entry)
}

/// Identify whether a single process node belongs to a known terminal using executable path
/// components and basename boundaries rather than matching arbitrary command arguments.
fn terminal_of_entry(e: &ProcEntry) -> Option<&'static str> {
    if is_rex_server_command(e) {
        return Some("rex");
    }
    if let Some(kind) = terminal_of_path(&e.comm) {
        return Some(kind);
    }
    // When `comm` already holds an executable path (macOS `proc_pidpath` or Windows full image
    // path), do not scan `command` arguments. Otherwise prefer exact OS `argv[0]` when available,
    // falling back to `command`'s executable prefix only when exact `argv` is absent.
    if !e.comm.contains(['/', '\\']) {
        if let Some(argv0) = e.argv.as_ref().and_then(|v| v.first()) {
            return terminal_of_path(argv0);
        }
        if let Some(exec) = command_executable(&e.command, &e.comm) {
            return terminal_of_path(&exec);
        }
    }
    None
}

fn terminal_of_path(raw: &str) -> Option<&'static str> {
    let lower = raw.trim().trim_matches('"').to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    let components: Vec<&str> = lower
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect();
    let has_component = |target: &str| components.contains(&target);
    let base_raw = components.last().copied().unwrap_or(lower.as_str());
    let base = base_raw.strip_suffix(".exe").unwrap_or(base_raw);

    if has_component("terminal.app") {
        return Some("apple-terminal");
    }
    if has_component("iterm.app")
        || has_component("iterm2.app")
        || has_component("iterm2")
        || base == "iterm2"
        || base.starts_with("itermserver")
    {
        return Some("iterm2");
    }
    if has_component("rex server.app")
        || has_component("com.superlogical.rex")
        || has_component("rex.app")
    {
        return Some("rex");
    }
    if base == "windowsterminal" || base == "windows terminal" {
        return Some("windows-terminal");
    }
    if has_component("ghostty.app") || base == "ghostty" {
        return Some("ghostty");
    }
    if has_component("wezterm.app") || base == "wezterm" || base.starts_with("wezterm-") {
        return Some("wezterm");
    }
    if has_component("alacritty.app") || base == "alacritty" {
        return Some("alacritty");
    }
    if has_component("kitty.app") || base == "kitty" {
        return Some("kitty");
    }
    if base == "tmux" || base.starts_with("tmux:") {
        return Some("tmux");
    }
    if has_component("cursor.app")
        || has_bundle_with_prefix(&components, "cursor helper")
        || has_word_prefix(base, "cursor helper")
    {
        return Some("cursor");
    }
    if has_component("code.app")
        || has_component("code - insiders.app")
        || has_component("code - oss.app")
        || has_bundle_with_prefix(&components, "visual studio code")
        || has_bundle_with_prefix(&components, "code helper")
        || has_bundle_with_prefix(&components, "code - insiders helper")
        || has_component("visual studio code")
        || has_component("microsoft vs code")
        || has_component("microsoft vs code insiders")
        || has_word_prefix(base, "visual studio code")
        || has_word_prefix(base, "code helper")
        || has_word_prefix(base, "code - insiders helper")
        || matches!(base_raw, "code.exe" | "code - insiders.exe")
    {
        return Some("vscode");
    }
    None
}

fn has_word_prefix(value: &str, prefix: &str) -> bool {
    value
        .strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
}

fn has_bundle_with_prefix(components: &[&str], prefix: &str) -> bool {
    components.iter().any(|component| {
        component
            .strip_suffix(".app")
            .is_some_and(|stem| has_word_prefix(stem, prefix))
    })
}

fn command_executable(command: &str, comm: &str) -> Option<String> {
    let trimmed = command.trim_start();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('"') {
        return split_windows_command_line(trimmed).into_iter().next();
    }
    let first = trimmed.split_whitespace().next()?;
    // If `comm` already matches the first whitespace-delimited token (e.g. Linux `comm="codex"`,
    // `command="/usr/bin/codex exec ./dist/Code.app/..."`), `first` is the complete executable
    // path and later tokens are arguments that must not be scanned.
    let comm_trimmed = comm.trim();
    if !comm_trimmed.is_empty() && basename(first).eq_ignore_ascii_case(comm_trimmed) {
        return Some(first.to_string());
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
    {
        let head = split_before_arg(trimmed);
        let lower = head.to_ascii_lowercase();
        if let Some(pos) = lower.find(".exe") {
            let end = pos + 4;
            if head.as_bytes().get(end).is_none_or(u8::is_ascii_whitespace) {
                return Some(head[..end].to_string());
            }
        }
    }
    if trimmed.starts_with('/') {
        let head = split_before_arg(trimmed);
        if head.to_ascii_lowercase().contains(".app/") {
            return Some(head.to_string());
        }
    }
    Some(first.to_string())
}

/// Trim flattened command text before the first CLI flag (` -x` / ` --...`) or subsequent path
/// argument (` /`, ` \`, ` ./`, ` ../`), without cutting inside spaced names such as
/// `Visual Studio Code - Insiders.app`.
fn split_before_arg(s: &str) -> &str {
    let bytes = s.as_bytes();
    for i in 0..bytes.len() {
        if !bytes[i].is_ascii_whitespace() {
            continue;
        }
        let rest = &s[i + 1..];
        if rest.starts_with('/')
            || rest.starts_with('\\')
            || rest.starts_with("./")
            || rest.starts_with("../")
            || rest.starts_with(".\\")
            || rest.starts_with("..\\")
        {
            return &s[..i];
        }
        if bytes.get(i + 1) == Some(&b'-')
            && bytes.get(i + 2).is_some_and(|b| !b.is_ascii_whitespace())
        {
            return &s[..i];
        }
    }
    s
}

fn is_rex_server_command(entry: &ProcEntry) -> bool {
    if let Some(argv) = &entry.argv {
        return argv
            .first()
            .is_some_and(|argv0| basename(argv0).eq_ignore_ascii_case("rex"))
            && argv
                .get(1)
                .is_some_and(|sub| sub.eq_ignore_ascii_case("server"));
    }
    let mut parts = entry.command.split_whitespace();
    let Some(argv0) = parts.next() else {
        return false;
    };
    basename(argv0).eq_ignore_ascii_case("rex")
        && parts
            .next()
            .is_some_and(|sub| sub.eq_ignore_ascii_case("server"))
}

/// 进程是否存活（`kill(pid, 0)`：Ok / EPERM 视为存活，ESRCH 为已死）。
#[cfg(unix)]
pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if r == 0 {
        return true;
    }
    // errno: EPERM(1) 存在但无权限 → 存活；ESRCH(3) → 已死。
    matches!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::EPERM)
    )
}

#[cfg(windows)]
pub fn pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if pid == 0 {
        return false;
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return std::io::Error::last_os_error().raw_os_error() == Some(ERROR_ACCESS_DENIED as i32);
    }
    let mut exit_code = 0u32;
    let ok = unsafe { GetExitCodeProcess(process, &mut exit_code) } != 0;
    unsafe {
        CloseHandle(process);
    }
    ok && exit_code == STILL_ACTIVE as u32
}

#[cfg(not(any(unix, windows)))]
pub fn pid_alive(_pid: u32) -> bool {
    false
}

// ── Process ancestry (macOS: native proc_pidinfo/sysctl; other Unix: ps; Windows: Toolhelp) ──

#[cfg(target_os = "macos")]
fn process_chain(start_pid: u32) -> Vec<ProcEntry> {
    process_chain_macos(start_pid, usize::MAX, false)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn process_chain(start_pid: u32) -> Vec<ProcEntry> {
    let mut chain = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut pid = start_pid;
    while pid > 1 && seen.insert(pid) {
        let Some((ppid, comm)) = ps_ppid_comm(pid) else {
            break;
        };
        #[cfg(target_os = "linux")]
        let argv = process_argv(pid);
        #[cfg(not(target_os = "linux"))]
        let argv = None;
        let command = ps_command(pid).unwrap_or_default();
        chain.push(ProcEntry {
            pid,
            ppid,
            comm,
            command,
            argv,
        });
        if ppid == 0 {
            break;
        }
        pid = ppid;
    }
    chain
}

/// Ancestors of `start_pid` (itself first), at most `max_hops` entries.
/// `comm` is the executable name from argv0, which keeps directory names such as
/// `/work/codex/bin/node` from matching an Agent family.
#[cfg(target_os = "macos")]
fn process_chain_bounded(start_pid: u32, max_hops: usize) -> Vec<ProcEntry> {
    process_chain_macos(start_pid, max_hops, true)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn process_chain_bounded(start_pid: u32, max_hops: usize) -> Vec<ProcEntry> {
    let mut chain = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut pid = start_pid;
    while pid > 1 && chain.len() < max_hops && seen.insert(pid) {
        let Some((ppid, command)) = ps_ppid_command(pid) else {
            break;
        };
        #[cfg(target_os = "linux")]
        let argv = process_argv(pid);
        #[cfg(not(target_os = "linux"))]
        let argv = None;
        let argv0 = argv
            .as_ref()
            .and_then(|v| v.first())
            .map(String::as_str)
            .or_else(|| command.split_whitespace().next())
            .unwrap_or_default();
        chain.push(ProcEntry {
            pid,
            ppid,
            comm: basename(argv0),
            command,
            argv,
        });
        if ppid == 0 {
            break;
        }
        pid = ppid;
    }
    chain
}

/// Walk process ancestors on macOS using native XNU syscalls (`proc_pidinfo`, `proc_pidpath`,
/// `sysctl(KERN_PROCARGS2)`) instead of spawning `ps` subprocesses per hop.
#[cfg(target_os = "macos")]
fn process_chain_macos(start_pid: u32, max_hops: usize, basename_comm: bool) -> Vec<ProcEntry> {
    let mut chain = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut pid = start_pid;
    while pid > 1 && chain.len() < max_hops && seen.insert(pid) {
        let Some((ppid, bsd_name)) = macos_pid_bsdinfo(pid) else {
            break;
        };
        let exec_path = macos_pid_path(pid);
        let args = macos_pid_args(pid);
        let command = args
            .as_ref()
            .filter(|v| !v.is_empty())
            .map(|v| v.join(" "))
            .or_else(|| exec_path.clone())
            .unwrap_or_else(|| bsd_name.clone());
        let comm = if basename_comm {
            let argv0 = args
                .as_ref()
                .and_then(|v| v.first())
                .map(String::as_str)
                .or(exec_path.as_deref())
                .unwrap_or(&bsd_name);
            basename(argv0)
        } else {
            exec_path.unwrap_or(bsd_name)
        };
        chain.push(ProcEntry {
            pid,
            ppid,
            comm,
            command,
            argv: args,
        });
        if ppid == 0 {
            break;
        }
        pid = ppid;
    }
    chain
}

/// `proc_bsdshortinfo` of `<sys/proc_info.h>`; the `libc` crate does not declare it. Only the
/// parent and the name are read, but the kernel fills the whole struct, so all of it is declared.
#[cfg(target_os = "macos")]
#[repr(C)]
#[allow(dead_code)]
struct ProcBsdShortInfo {
    pbsi_pid: u32,
    pbsi_ppid: u32,
    pbsi_pgid: u32,
    pbsi_status: u32,
    pbsi_comm: [libc::c_char; 16],
    pbsi_flags: u32,
    pbsi_uid: u32,
    pbsi_gid: u32,
    pbsi_ruid: u32,
    pbsi_rgid: u32,
    pbsi_svuid: u32,
    pbsi_svgid: u32,
    pbsi_rfu: u32,
}

/// `PROC_PIDT_SHORTBSDINFO` of `<sys/proc_info.h>`.
#[cfg(target_os = "macos")]
const PROC_PIDT_SHORTBSDINFO: libc::c_int = 13;

/// Parent pid and name of `pid`. The full `PROC_PIDTBSDINFO` is refused (EPERM) for processes of
/// another user, and every interactive shell sits below one: `login` is owned by root and stands
/// between the shell and the terminal app that started it. The short variant answers for those
/// too, so the walk up the ancestry does not stop at `login` and lose the terminal behind it.
#[cfg(target_os = "macos")]
fn macos_pid_bsdinfo(pid: u32) -> Option<(u32, String)> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let read = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if read == size {
        let info = unsafe { info.assume_init() };
        let name = c_buf_to_string(&info.pbi_name);
        let comm = if name.is_empty() {
            c_buf_to_string(&info.pbi_comm)
        } else {
            name
        };
        return Some((info.pbi_ppid, comm));
    }
    let mut short = std::mem::MaybeUninit::<ProcBsdShortInfo>::uninit();
    let size = std::mem::size_of::<ProcBsdShortInfo>() as libc::c_int;
    let read = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            PROC_PIDT_SHORTBSDINFO,
            0,
            short.as_mut_ptr().cast(),
            size,
        )
    };
    if read != size {
        return None;
    }
    let short = unsafe { short.assume_init() };
    Some((short.pbsi_ppid, c_buf_to_string(&short.pbsi_comm)))
}

#[cfg(target_os = "macos")]
fn c_buf_to_string(buf: &[libc::c_char]) -> String {
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let bytes: Vec<u8> = buf[..len].iter().map(|&b| b as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(target_os = "macos")]
fn macos_pid_path(pid: u32) -> Option<String> {
    // PROC_PIDPATHINFO_MAXSIZE = 4 * MAXPATHLEN (4096).
    let mut buf = vec![0u8; 4096];
    let len = unsafe {
        libc::proc_pidpath(
            pid as libc::c_int,
            buf.as_mut_ptr().cast(),
            buf.len() as u32,
        )
    };
    if len <= 0 {
        return None;
    }
    buf.truncate(len as usize);
    let s = String::from_utf8_lossy(&buf).into_owned();
    (!s.is_empty()).then_some(s)
}

#[cfg(target_os = "macos")]
fn macos_pid_args(pid: u32) -> Option<Vec<String>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
    let mut size: libc::size_t = 0;
    let res = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if res != 0 || size < std::mem::size_of::<libc::c_int>() {
        return None;
    }
    // Cap allocation defensively against absurd kernel buffer sizes.
    let alloc = size.min(1024 * 1024);
    let mut buf = vec![0u8; alloc];
    let mut out_size = buf.len();
    let res = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            buf.as_mut_ptr().cast(),
            &mut out_size,
            std::ptr::null_mut(),
            0,
        )
    };
    if res != 0 || out_size < std::mem::size_of::<libc::c_int>() {
        return None;
    }
    buf.truncate(out_size);
    parse_kern_procargs2(&buf)
}

/// Parse XNU `KERN_PROCARGS2` buffer: `[i32 argc][exec_path\0][\0*][argv[0]\0 ... argv[argc-1]\0]`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_kern_procargs2(buf: &[u8]) -> Option<Vec<String>> {
    if buf.len() < 4 {
        return None;
    }
    let argc = i32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]);
    if argc <= 0 {
        return None;
    }
    let mut pos = 4;
    // Skip the exec_path C string.
    while pos < buf.len() && buf[pos] != 0 {
        pos += 1;
    }
    // Skip trailing NUL alignment padding after exec_path.
    while pos < buf.len() && buf[pos] == 0 {
        pos += 1;
    }
    let mut args = Vec::with_capacity((argc as usize).min(64));
    for _ in 0..argc {
        if pos >= buf.len() {
            break;
        }
        let start = pos;
        while pos < buf.len() && buf[pos] != 0 {
            pos += 1;
        }
        args.push(String::from_utf8_lossy(&buf[start..pos]).into_owned());
        if pos < buf.len() {
            pos += 1;
        }
    }
    (!args.is_empty()).then_some(args)
}

#[cfg(windows)]
fn process_chain_bounded(start_pid: u32, max_hops: usize) -> Vec<ProcEntry> {
    process_chain_windows(start_pid, max_hops)
}

#[cfg(not(any(unix, windows)))]
fn process_chain_bounded(_start_pid: u32, _max_hops: usize) -> Vec<ProcEntry> {
    Vec::new()
}

#[cfg(windows)]
fn process_chain(start_pid: u32) -> Vec<ProcEntry> {
    process_chain_windows(start_pid, usize::MAX)
}

#[cfg(windows)]
fn process_chain_windows(start_pid: u32, max_hops: usize) -> Vec<ProcEntry> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let mut table = HashMap::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut has_entry = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
    while has_entry {
        let end = entry
            .szExeFile
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
        table.insert(entry.th32ProcessID, (entry.th32ParentProcessID, name));
        has_entry = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
    }
    unsafe {
        CloseHandle(snapshot);
    }

    let mut chain = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut pid = start_pid;
    while pid > 0 && chain.len() < max_hops && seen.insert(pid) {
        let Some((ppid, name)) = table.get(&pid).cloned() else {
            break;
        };
        let native = inspect_process_windows_with_parent(pid, ppid);
        let comm = native
            .as_ref()
            .and_then(|process| process.executable.clone())
            .unwrap_or_else(|| name.clone());
        let command_line = native.and_then(|process| process.command_line);
        let argv = command_line
            .as_deref()
            .map(split_windows_command_line)
            .filter(|v| !v.is_empty());
        let command = command_line.unwrap_or(name);
        chain.push(ProcEntry {
            pid,
            ppid,
            comm,
            command,
            argv,
        });
        pid = ppid;
    }
    chain
}

#[cfg(windows)]
fn inspect_process_windows(pid: u32) -> Option<ProcessIdentity> {
    inspect_process_windows_with_parent(pid, toolhelp_parent_pid(pid)?)
}

#[cfg(windows)]
fn inspect_process_windows_with_parent(pid: u32, parent_pid: u32) -> Option<ProcessIdentity> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    let executable = query_process_image(process);
    let command_line = query_process_command_line(process);
    let mut session_id = 0u32;
    let session_id =
        (unsafe { ProcessIdToSessionId(pid, &mut session_id) } != 0).then_some(session_id);
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let creation_time =
        (unsafe { GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) }
            != 0)
            .then_some(((creation.dwHighDateTime as u64) << 32) | creation.dwLowDateTime as u64);
    unsafe {
        CloseHandle(process);
    }

    Some(ProcessIdentity {
        pid,
        parent_pid,
        executable,
        command_line,
        session_id,
        creation_time,
    })
}

#[cfg(windows)]
fn query_process_image(process: windows_sys::Win32::Foundation::HANDLE) -> Option<String> {
    use windows_sys::Win32::System::Threading::QueryFullProcessImageNameW;

    let mut buffer = vec![0u16; 32_768];
    let mut length = buffer.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut length) } == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buffer[..length as usize]))
}

#[cfg(windows)]
fn query_process_command_line(process: windows_sys::Win32::Foundation::HANDLE) -> Option<String> {
    #[repr(C)]
    struct UnicodeString {
        length: u16,
        maximum_length: u16,
        buffer: *const u16,
    }

    unsafe extern "system" {
        fn NtQueryInformationProcess(
            process_handle: windows_sys::Win32::Foundation::HANDLE,
            process_information_class: u32,
            process_information: *mut std::ffi::c_void,
            process_information_length: u32,
            return_length: *mut u32,
        ) -> i32;
    }

    const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
    let mut required = 0u32;
    unsafe {
        NtQueryInformationProcess(
            process,
            PROCESS_COMMAND_LINE_INFORMATION,
            std::ptr::null_mut(),
            0,
            &mut required,
        );
    }
    if required < std::mem::size_of::<UnicodeString>() as u32 {
        return None;
    }
    let mut storage = vec![0u8; required as usize];
    let status = unsafe {
        NtQueryInformationProcess(
            process,
            PROCESS_COMMAND_LINE_INFORMATION,
            storage.as_mut_ptr().cast(),
            required,
            &mut required,
        )
    };
    if status < 0 {
        return None;
    }
    let value = unsafe { &*(storage.as_ptr().cast::<UnicodeString>()) };
    let byte_len = value.length as usize;
    if byte_len == 0 || !byte_len.is_multiple_of(2) || value.buffer.is_null() {
        return None;
    }
    let storage_start = storage.as_ptr() as usize;
    let storage_end = storage_start.checked_add(storage.len())?;
    let text_start = value.buffer as usize;
    let text_end = text_start.checked_add(byte_len)?;
    if text_start < storage_start || text_end > storage_end {
        return None;
    }
    Some(String::from_utf16_lossy(unsafe {
        std::slice::from_raw_parts(value.buffer, byte_len / 2)
    }))
}

#[cfg(windows)]
fn toolhelp_parent_pid(pid: u32) -> Option<u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = None;
    let mut has_entry = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
    while has_entry {
        if entry.th32ProcessID == pid {
            found = Some(entry.th32ParentProcessID);
            break;
        }
        has_entry = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
    }
    unsafe {
        CloseHandle(snapshot);
    }
    found
}

#[cfg(not(any(unix, windows)))]
fn process_chain(_start_pid: u32) -> Vec<ProcEntry> {
    Vec::new()
}

/// `ps -o ppid=,comm= -p <pid>` → (ppid, comm)。
#[cfg(all(unix, not(target_os = "macos")))]
fn ps_ppid_comm(pid: u32) -> Option<(u32, String)> {
    let out = run_ps(&["-o", "ppid=,comm=", "-p", &pid.to_string()])?;
    let trimmed = out.trim();
    let mut it = trimmed.splitn(2, char::is_whitespace);
    let ppid = it.next()?.trim().parse::<u32>().ok()?;
    let comm = it.next().unwrap_or("").trim().to_string();
    Some((ppid, comm))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn ps_command(pid: u32) -> Option<String> {
    run_ps(&["-o", "command=", "-p", &pid.to_string()]).map(|s| s.trim().to_string())
}

/// `ps -o ppid=,command= -p <pid>` → (ppid, flattened command line) in a single query.
#[cfg(all(unix, not(target_os = "macos")))]
fn ps_ppid_command(pid: u32) -> Option<(u32, String)> {
    let out = run_ps(&["-o", "ppid=,command=", "-p", &pid.to_string()])?;
    let (ppid, command) = parse_ppid_command(&out)?;
    Some((ppid, command))
}

#[cfg_attr(any(not(unix), target_os = "macos"), allow(dead_code))]
fn parse_ppid_command(output: &str) -> Option<(u32, String)> {
    let trimmed = output.trim();
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let ppid = parts.next()?.trim().parse::<u32>().ok()?;
    let command = parts.next().unwrap_or("").trim().to_string();
    (!command.is_empty()).then_some((ppid, command))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn run_ps(args: &[&str]) -> Option<String> {
    let output = std::process::Command::new("ps").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&output.stdout).to_string();
    if s.trim().is_empty() {
        None
    } else {
        Some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_of(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn detect_cursor_takes_priority_over_claude_project_dir() {
        // Cursor 兼容性会设 CLAUDE_PROJECT_DIR，但必须判成 cursor。
        let env = env_of(&[("CURSOR_AGENT", "1"), ("CLAUDE_PROJECT_DIR", "/x")]);
        assert_eq!(detect_running_agent_from(&env), Some(AgentKind::Cursor));
    }

    #[test]
    fn detect_pi_from_native_session_environment() {
        let env = env_of(&[
            ("PI_CODING_AGENT", "1"),
            ("PI_SESSION_ID", "pi-session"),
            ("PI_SESSION_FILE", "/tmp/pi-session.jsonl"),
            ("CLAUDE_PROJECT_DIR", "/x"),
        ]);
        assert_eq!(detect_running_agent_from(&env), Some(AgentKind::Pi));
        assert_eq!(
            session_id_from_env_map(AgentKind::Pi, &env),
            Some("pi-session".to_string())
        );
    }

    #[test]
    fn detect_grok_takes_priority_over_claude_and_cursor_compat() {
        // Grok 在每个 hook 都设 CLAUDE_PROJECT_DIR；触发 claude/cursor 兼容 hook 时 env 还可能带
        // CURSOR_*，但只要有 GROK_HOOK_EVENT / GROK_SESSION_ID 就必须判成 Grok（供 reporter 去重）。
        let env = env_of(&[
            ("GROK_SESSION_ID", "gs1"),
            ("GROK_HOOK_EVENT", "session_start"),
            ("CLAUDE_PROJECT_DIR", "/x"),
            ("CURSOR_AGENT", "1"),
        ]);
        assert_eq!(detect_running_agent_from(&env), Some(AgentKind::Grok));
        assert_eq!(
            session_id_from_env_map(AgentKind::Grok, &env),
            Some("gs1".to_string())
        );
    }

    #[test]
    fn detect_codex_by_prefix() {
        let env = env_of(&[("CODEX_MANAGED_BY_NPM", "1")]);
        assert_eq!(detect_running_agent_from(&env), Some(AgentKind::Codex));
    }

    #[test]
    fn detect_claude_when_only_claude_markers() {
        let env = env_of(&[("CLAUDECODE", "1"), ("CLAUDE_CODE_SESSION_ID", "abc")]);
        assert_eq!(detect_running_agent_from(&env), Some(AgentKind::Claude));
    }

    #[test]
    fn detect_none_when_ambiguous() {
        // 仅 CLAUDE_PROJECT_DIR 不足以判定（Cursor 也设它）。
        let env = env_of(&[("CLAUDE_PROJECT_DIR", "/x")]);
        assert_eq!(detect_running_agent_from(&env), None);
    }

    #[test]
    fn session_id_from_env_reads_per_kind_var() {
        let env = env_of(&[("CODEX_THREAD_ID", " tid ")]);
        assert_eq!(
            session_id_from_env_map(AgentKind::Codex, &env),
            Some("tid".to_string())
        );
        assert_eq!(session_id_from_env_map(AgentKind::Claude, &env), None);
    }

    #[test]
    fn matches_agent_recognizes_cursor_agent_named_agent() {
        let e = ProcEntry {
            pid: 1,
            ppid: 0,
            comm: "/Users/u/.local/bin/agent".to_string(),
            command: "agent --use-system-ca /x/index.js --yolo".to_string(),
            argv: None,
        };
        assert!(matches_agent(&e, AgentKind::Cursor));
        assert!(!matches_agent(&e, AgentKind::Claude));
    }

    #[test]
    fn terminal_detection_recognizes_windows_terminal_process() {
        let entry = ProcEntry {
            pid: 42,
            ppid: 1,
            comm: r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal\WindowsTerminal.exe"
                .to_string(),
            command: "Windows Terminal".to_string(),
            argv: None,
        };
        assert_eq!(terminal_of_entry(&entry), Some("windows-terminal"));
    }

    #[test]
    fn self_marker_excluded() {
        let e = ProcEntry {
            pid: 1,
            ppid: 0,
            comm: "AskHuman".to_string(),
            command: "AskHuman __agent-hook cursor turn-start".to_string(),
            argv: None,
        };
        assert!(is_self(&e));
        // 完整安装路径作为 comm（detect.rs 的 `ps -o comm=` 取完整路径）同样应识别为自身。
        let e2 = ProcEntry {
            pid: 2,
            ppid: 0,
            comm: "/Users/u/.local/bin/AskHuman".to_string(),
            command: "/Users/u/.local/bin/AskHuman mcp".to_string(),
            argv: None,
        };
        assert!(is_self(&e2));
    }

    #[test]
    fn shared_app_server_detected_by_command_token() {
        // 共享 app-server 守护：子命令位为 app-server（unix / stdio 皆算）。
        let unix = ProcEntry {
            pid: 52407,
            ppid: 1,
            comm: "codex".to_string(),
            command: "/opt/homebrew/lib/.../bin/codex app-server --listen unix://".to_string(),
            argv: None,
        };
        assert!(is_shared_app_server(&unix));
        let stdio = ProcEntry {
            pid: 39788,
            ppid: 39755,
            comm: "codex".to_string(),
            command: "/Applications/Codex.app/.../codex app-server --listen stdio://".to_string(),
            argv: None,
        };
        assert!(is_shared_app_server(&stdio));
        // node 包装器：`node <path>/codex app-server …`——codex 后子命令 app-server 也算。
        let wrapper = ProcEntry {
            pid: 52404,
            ppid: 1,
            comm: "node".to_string(),
            command: "node /opt/homebrew/bin/codex app-server --listen unix://".to_string(),
            argv: None,
        };
        assert!(is_shared_app_server(&wrapper));
        // ChatGPT / Codex Desktop：`codex -c features.…=true app-server …`——全局 -c 插在子命令前。
        let desktop = ProcEntry {
            pid: 98289,
            ppid: 98175,
            comm: "codex".to_string(),
            command: "/Applications/ChatGPT.app/Contents/Resources/codex -c features.code_mode_host=true app-server --analytics-default-enabled".to_string(),
            argv: None,
        };
        assert!(is_shared_app_server(&desktop));
        // `--config=value` 合并写法、以及布尔 flag 夹在中间。
        let config_eq = ProcEntry {
            pid: 1,
            ppid: 1,
            comm: "codex".to_string(),
            command:
                "codex --config=features.code_mode_host=true --analytics-default-enabled app-server"
                    .to_string(),
            argv: None,
        };
        assert!(is_shared_app_server(&config_eq));
    }

    #[test]
    fn plain_codex_tui_is_not_app_server() {
        // 嵌入 / 旧模式 TUI：纯 codex（无 app-server 子命令）→ 不算共享守护，pid 照常可用。
        for cmd in [
            "/opt/homebrew/lib/.../bin/codex",
            "codex",
            "codex resume",
            "codex exec 用 app-server 关键词提问", // "app-server" 在提示词里，子命令仍是 exec
            // 真实 TUI：全局 flag + 用户 prompt，子命令位不是 app-server
            "codex --dangerously-bypass-approvals-and-sandbox 帮我分析一下提交",
            // -c 的值碰巧含 app-server 字样也不应误判（子命令缺省 / 另有子命令）
            "codex -c foo.app-server=true resume",
            // Prompt arguments mentioning `codex app-server` or `app-server` after `--` must stay
            // classified as a dedicated TUI session, never as a shared app-server host.
            "codex -- Fix shared Codex app-server launch binding",
            "codex -- app-server",
            "codex Fix shared Codex app-server launch binding",
            "zsh -c \"echo codex app-server\"",
        ] {
            let e = ProcEntry {
                pid: 1,
                ppid: 2,
                comm: "codex".to_string(),
                command: cmd.to_string(),
                argv: None,
            };
            assert!(!is_shared_app_server(&e), "should not flag: {cmd}");
        }
    }

    #[test]
    fn codex_subcommand_skips_leading_options() {
        assert_eq!(codex_subcommand(&["app-server"]), Some("app-server"));
        assert_eq!(
            codex_subcommand(&["-c", "features.code_mode_host=true", "app-server"]),
            Some("app-server")
        );
        assert_eq!(
            codex_subcommand(&["--config=x=y", "app-server", "--listen", "unix://"]),
            Some("app-server")
        );
        assert_eq!(
            codex_subcommand(&["exec", "用", "app-server", "提问"]),
            Some("exec")
        );
        assert_eq!(codex_subcommand(&["-c", "x=y"]), None);
    }

    #[test]
    fn non_codex_with_app_server_token_is_not_flagged() {
        // argv0 / comm 不是 codex，即便命令行恰好含 app-server 令牌也不误判。
        let e = ProcEntry {
            pid: 1,
            ppid: 2,
            comm: "node".to_string(),
            command: "node my-app-server app-server".to_string(),
            argv: None,
        };
        assert!(!is_shared_app_server(&e));
    }

    #[test]
    fn shared_agy_acp_is_detected_without_flagging_interactive_agy() {
        let acp = ProcEntry {
            pid: 100,
            ppid: 1,
            comm: "agy".to_string(),
            command: "/Users/u/.local/bin/agy acp --gemini-dir /Users/u/host-data/providers/antigravity/abc --app-data-dir antigravity-acp".to_string(),
            argv: None,
        };
        assert!(is_shared_agy_acp(&acp));

        let with_opts = ProcEntry {
            pid: 101,
            ppid: 1,
            comm: "agy".to_string(),
            command: "agy --gemini-dir /tmp/g acp".to_string(),
            argv: None,
        };
        assert!(is_shared_agy_acp(&with_opts));

        for cmd in [
            "agy",
            "/Users/u/.local/bin/agy --workspace /tmp/repo",
            "agy chat \"talk about acp\"",
            "agy -- Fix agy acp",
            "agy -- acp",
            "node acp-tool acp",
        ] {
            let e = ProcEntry {
                pid: 102,
                ppid: 1,
                comm: "agy".to_string(),
                command: cmd.to_string(),
                argv: None,
            };
            assert!(!is_shared_agy_acp(&e), "should not flag: {cmd}");
        }
    }

    fn entry(pid: u32, ppid: u32, command: &str) -> ProcEntry {
        let argv0 = command.split_whitespace().next().unwrap_or_default();
        ProcEntry {
            pid,
            ppid,
            comm: basename(argv0),
            command: command.to_string(),
            argv: None,
        }
    }

    fn argv(parts: &[&str]) -> Option<Vec<String>> {
        Some(parts.iter().map(|part| part.to_string()).collect())
    }

    #[test]
    fn spawn_yolo_matches_only_agent_options_in_exact_argv() {
        use AgentKind::*;
        let yolo = |kind, args: &[&str]| yolo_from_argv(kind, &argv(args).unwrap());
        for (kind, args) in [
            (
                Antigravity,
                &[
                    "agy",
                    "--dangerously-skip-permissions",
                    "--model",
                    "m",
                    "-i",
                    "task",
                ][..],
            ),
            (Claude, &["claude", "--dangerously-skip-permissions"]),
            (
                Claude,
                &["claude", "-p", "--permission-mode=bypassPermissions"],
            ),
            (
                Codex,
                &[
                    "codex",
                    "-c",
                    "x=true",
                    "fork",
                    "--dangerously-bypass-approvals-and-sandbox",
                    "--",
                    "id",
                ],
            ),
            (Codex, &["codex", "--yolo"]),
            (
                Cursor,
                &["agent", "--use-system-ca", "/pkg/index.js", "--yolo"],
            ),
            (Cursor, &["agent", "--always-approve"]),
            (Grok, &["grok", "--always-approve"]),
            (Grok, &["grok", "--permission-mode", "bypassPermissions"]),
        ] {
            assert!(yolo(kind, args), "{args:?}");
        }
        for (kind, args) in [
            (
                Antigravity,
                &["agy", "-i", "--dangerously-skip-permissions"][..],
            ),
            (
                Antigravity,
                &["agy", "--dangerously-skip-permissions=false"],
            ),
            (
                Antigravity,
                &["agy", "--dangerously-skip-permissions", "acp"],
            ),
            (Codex, &["codex", "--", "--yolo"]),
            (Codex, &["codex", "--model", "--yolo"]),
            (
                Codex,
                &[
                    "codex",
                    "explain --dangerously-bypass-approvals-and-sandbox",
                ],
            ),
            (Codex, &["codex", "app-server", "--yolo"]),
            (Codex, &["codex", "-a", "never"]),
            (Codex, &["codex", "--sandbox=danger-full-access"]),
            (Claude, &["claude", "--allow-dangerously-skip-permissions"]),
            (
                Claude,
                &[
                    "claude",
                    "--system-prompt",
                    "--dangerously-skip-permissions",
                ],
            ),
            (
                Claude,
                &[
                    "claude",
                    "--dangerously-skip-permissions",
                    "--permission-mode",
                    "plan",
                ],
            ),
            (Cursor, &["agent", "task", "--yolo"]),
            (Grok, &["grok", "--permission-mode", "auto"]),
            (Pi, &["pi", "--yolo"]),
            (Dsh, &["dsh", "web", "--yolo"]),
        ] {
            assert!(!yolo(kind, args), "{args:?}");
        }
    }

    #[test]
    fn codex_subcommand_covers_every_value_taking_global_option() {
        for args in [
            &["-s", "read-only", "exec", "task"][..],
            &["--sandbox", "read-only", "exec", "task"][..],
            &["-a", "never", "exec", "task"][..],
            &["-C", "/repo", "exec", "task"][..],
            &["--cd", "/repo", "exec", "task"][..],
            &["--add-dir", "/tmp", "exec", "task"][..],
            &["--enable", "hooks", "exec", "task"][..],
            &["--disable", "hooks", "exec", "task"][..],
            &["--cloud", "--env", "staging", "exec", "task"][..],
            &["-c", "a=b", "-m", "gpt", "-p", "work", "exec", "task"][..],
        ] {
            assert_eq!(codex_subcommand(args), Some("exec"), "{args:?}");
        }
        // Boolean flags do not swallow the subcommand.
        assert_eq!(
            codex_subcommand(&["--oss", "--search", "review"]),
            Some("review")
        );
    }

    #[test]
    fn nearest_invocation_is_the_first_agent_ancestor_and_skips_askhuman() {
        let chain = vec![
            entry(
                10,
                9,
                "/Users/u/.local/bin/AskHuman __context-recovery-hook codex session-start",
            ),
            entry(
                9,
                8,
                "sh -c /Users/u/.local/bin/AskHuman __context-recovery-hook codex session-start",
            ),
            entry(
                8,
                7,
                "/opt/homebrew/lib/node_modules/@openai/codex/vendor/codex/codex exec review",
            ),
            entry(7, 1, "claude --dangerously-skip-permissions"),
        ];
        let found = nearest_in_chain(&chain, &|_| {
            argv(&[
                "/opt/homebrew/bin/codex",
                "-s",
                "read-only",
                "exec",
                "review",
            ])
        })
        .unwrap();
        assert_eq!(found.kind, AgentKind::Codex);
        assert_eq!(found.pid, 8);
        assert_eq!(found.codex_subcommand.as_deref(), Some("exec"));
        assert!(found.is_delegated_codex_command());
    }

    #[test]
    fn delegated_commands_are_exactly_exec_e_and_review() {
        for (sub, delegated) in [
            ("exec", true),
            ("e", true),
            ("review", true),
            ("app-server", false),
            ("resume", false),
            ("fork", false),
            ("cloud", false),
            ("mcp", false),
        ] {
            let invocation = AgentInvocation {
                kind: AgentKind::Codex,
                pid: 1,
                codex_subcommand: Some(sub.to_string()),
            };
            assert_eq!(invocation.is_delegated_codex_command(), delegated, "{sub}");
        }
        let interactive = AgentInvocation {
            kind: AgentKind::Codex,
            pid: 1,
            codex_subcommand: None,
        };
        assert!(!interactive.is_delegated_codex_command());
        let claude = AgentInvocation {
            kind: AgentKind::Claude,
            pid: 1,
            codex_subcommand: Some("exec".into()),
        };
        assert!(!claude.is_delegated_codex_command());
    }

    #[test]
    fn a_prompt_that_starts_with_a_subcommand_word_is_not_a_subcommand() {
        // `ps` flattens `codex "review the diff"` to `codex review the diff`; the exact argv keeps
        // the prompt as one element, so the session stays interactive.
        let chain = vec![entry(8, 1, "/usr/local/bin/codex review the diff")];
        let found = nearest_in_chain(&chain, &|_| {
            argv(&["/usr/local/bin/codex", "review the diff"])
        })
        .unwrap();
        assert_eq!(found.codex_subcommand.as_deref(), Some("review the diff"));
        assert!(!found.is_delegated_codex_command());
    }

    #[test]
    fn undisclosed_arguments_fail_open() {
        let chain = vec![entry(8, 1, "/usr/local/bin/codex exec task")];
        let found = nearest_in_chain(&chain, &|_| None).unwrap();
        assert_eq!(found.codex_subcommand, None);
        assert!(!found.is_delegated_codex_command());
    }

    #[test]
    fn shared_app_server_is_the_nearest_agent_not_a_skipped_hop() {
        let chain = vec![
            entry(10, 9, "/Users/u/.local/bin/AskHuman mcp"),
            entry(
                9,
                1,
                "/Applications/ChatGPT.app/Contents/Resources/codex -c features.x=true app-server",
            ),
        ];
        let found = nearest_in_chain(&chain, &|_| {
            argv(&[
                "/Applications/ChatGPT.app/Contents/Resources/codex",
                "-c",
                "features.x=true",
                "app-server",
            ])
        })
        .unwrap();
        assert_eq!(found.codex_subcommand.as_deref(), Some("app-server"));
        assert!(!found.is_delegated_codex_command());
    }

    #[test]
    fn directory_names_do_not_make_a_process_an_agent() {
        let chain = vec![entry(8, 1, "/work/codex/bin/node server.js")];
        assert!(nearest_in_chain(&chain, &|_| None).is_none());
    }

    #[test]
    fn ppid_command_line_parsing() {
        assert_eq!(
            parse_ppid_command("  4321 /opt/bin/codex exec \"x y\"\n"),
            Some((4321, "/opt/bin/codex exec \"x y\"".to_string()))
        );
        assert_eq!(parse_ppid_command("  1 \n"), None);
        assert_eq!(parse_ppid_command("not-a-pid command"), None);
        assert_eq!(parse_ppid_command(""), None);
    }

    #[test]
    fn procargs2_layout_is_decoded_into_exact_arguments() {
        let mut buffer = Vec::new();
        buffer.extend_from_slice(&3i32.to_ne_bytes());
        buffer.extend_from_slice(b"/usr/local/bin/codex\0\0\0");
        buffer.extend_from_slice(b"codex\0review the diff\0\0");
        buffer.extend_from_slice(b"HOME=/Users/u\0PATH=/bin\0");
        assert_eq!(
            parse_procargs2(&buffer),
            Some(vec![
                "codex".to_string(),
                "review the diff".to_string(),
                String::new()
            ])
        );
        assert_eq!(parse_procargs2(&[1, 0]), None);
        // Fewer arguments than argc → malformed, not partially trusted.
        let mut truncated = Vec::new();
        truncated.extend_from_slice(&5i32.to_ne_bytes());
        truncated.extend_from_slice(b"/bin/codex\0\0codex\0exec\0");
        assert_eq!(parse_procargs2(&truncated), None);
    }

    #[test]
    fn proc_cmdline_split_keeps_empty_and_spaced_arguments() {
        assert_eq!(
            split_nul_separated(b"codex\0exec\0two words\0\0"),
            Some(vec![
                "codex".to_string(),
                "exec".to_string(),
                "two words".to_string(),
                String::new()
            ])
        );
        assert_eq!(split_nul_separated(b""), None);
    }

    #[test]
    fn windows_command_lines_split_like_commandlinetoargvw() {
        assert_eq!(
            split_windows_command_line(
                r#""C:\Program Files\codex\codex.exe" "review this PR" -c a=b"#
            ),
            vec![
                r"C:\Program Files\codex\codex.exe".to_string(),
                "review this PR".to_string(),
                "-c".to_string(),
                "a=b".to_string()
            ]
        );
        assert_eq!(
            split_windows_command_line(r#"codex.exe exec "say \"hi\"" "" tail"#),
            vec![
                "codex.exe".to_string(),
                "exec".to_string(),
                r#"say "hi""#.to_string(),
                String::new(),
                "tail".to_string()
            ]
        );
        assert_eq!(
            split_windows_command_line(r#"x "C:\dir\\" y"#),
            vec!["x".to_string(), r"C:\dir\".to_string(), "y".to_string()]
        );
        assert!(split_windows_command_line("   ").is_empty());
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn exact_argv_of_the_running_process_matches_std_env_args() {
        let expected: Vec<String> = std::env::args().collect();
        let actual = process_argv(std::process::id()).expect("own argv is readable");
        assert_eq!(actual.len(), expected.len());
        assert_eq!(actual.last(), expected.last());
    }

    #[cfg(unix)]
    #[test]
    fn bounded_chain_stops_at_the_hop_limit() {
        let chain = process_chain_bounded(std::process::id(), 2);
        assert!(chain.len() <= 2);
        assert_eq!(
            chain.first().map(|entry| entry.pid),
            Some(std::process::id())
        );
    }

    #[test]
    fn is_self_ignores_marker_in_agent_args() {
        // codex 命令行**参数**里提到 "askhuman"（如 `codex exec "用 askhuman 提问"`）不应被误判为自身——
        // 否则 walk 会跳过真正的 codex、上溯命中外层 agent。仅按可执行名（comm/argv0）匹配即可避免。
        let e = ProcEntry {
            pid: 1,
            ppid: 0,
            comm: "/opt/homebrew/lib/node_modules/@openai/codex/.../bin/codex".to_string(),
            command: "/opt/homebrew/lib/.../bin/codex exec 用 askhuman 工具向我提问".to_string(),
            argv: None,
        };
        assert!(!is_self(&e));
        assert!(matches_agent(&e, AgentKind::Codex));
    }

    #[cfg(unix)]
    #[test]
    fn env_snapshot_skips_entries_that_are_not_unicode() {
        use std::os::unix::ffi::OsStrExt;
        const CHILD: &str = "ASKHUMAN_TEST_ENV_SNAPSHOT_CHILD";
        const NOT_UNICODE: &str = "ASKHUMAN_TEST_NOT_UNICODE";
        if std::env::var_os(CHILD).is_none() {
            // `std::env::vars()` panics on such an entry and mutating this process's environment
            // would race other tests, so observe a child process that inherits the entry.
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "agents::detect::tests::env_snapshot_skips_entries_that_are_not_unicode",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env(NOT_UNICODE, std::ffi::OsStr::from_bytes(b"caf\xff"))
                .env_remove(crate::development::routing::TARGET_ENV)
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("env snapshot child ok"),
                "stdout: {stdout}\nstderr: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let env = env_snapshot();
        assert!(!env.contains_key(NOT_UNICODE));
        assert_eq!(env.get(CHILD).map(String::as_str), Some("1"));
        println!("env snapshot child ok");
    }

    #[test]
    fn terminal_of_entry_detects_rex_without_false_positives() {
        let rex_bundle = ProcEntry {
            pid: 16871,
            ppid: 1,
            comm: "/Users/me/Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex".into(),
            command: "/Users/me/Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex server run".into(),
            argv: None,
        };
        assert_eq!(terminal_of_entry(&rex_bundle), Some("rex"));

        let standalone = ProcEntry {
            pid: 200,
            ppid: 1,
            comm: "rex".into(),
            command: "/opt/homebrew/bin/rex server run".into(),
            argv: None,
        };
        assert_eq!(terminal_of_entry(&standalone), Some("rex"));

        let nixos_command = ProcEntry {
            pid: 202,
            ppid: 1,
            comm: "rex".into(),
            command:
                "/nix/store/2343j6vhaqw5fvvn3rsdplllcrnnxq51-rex-1.0.1/bin/rex server run --tailscale"
                    .into(),
            argv: None,
        };
        assert_eq!(terminal_of_entry(&nixos_command), Some("rex"));

        let nixos_argv = ProcEntry {
            pid: 203,
            ppid: 1,
            comm: "rex".into(),
            command:
                "/nix/store/2343j6vhaqw5fvvn3rsdplllcrnnxq51-rex-1.0.1/bin/rex server run --tailscale"
                    .into(),
            argv: Some(vec![
                "/nix/store/2343j6vhaqw5fvvn3rsdplllcrnnxq51-rex-1.0.1/bin/rex".into(),
                "server".into(),
                "run".into(),
                "--tailscale".into(),
            ]),
        };
        assert_eq!(terminal_of_entry(&nixos_argv), Some("rex"));

        let unrelated = ProcEntry {
            pid: 201,
            ppid: 1,
            comm: "firefox".into(),
            command: "/Applications/Firefox.app/Contents/MacOS/firefox --regex foo".into(),
            argv: None,
        };
        assert_eq!(terminal_of_entry(&unrelated), None);
    }

    #[test]
    fn terminal_kind_in_chain_does_not_misclassify_xcode_python_as_vscode() {
        let xcode_python = ProcEntry {
            pid: 8293,
            ppid: 84138,
            comm: "/Applications/Xcode.app/Contents/Developer/Library/Frameworks/Python3.framework/Versions/3.9/Resources/Python.app/Contents/MacOS/Python".into(),
            command: "/Applications/Xcode.app/Contents/Developer/Library/Frameworks/Python3.framework/Versions/3.9/Resources/Python.app/Contents/MacOS/Python /Users/me/scripts/codex_worker.py start".into(),
            argv: None,
        };
        assert_eq!(terminal_of_entry(&xcode_python), None);

        let bare_comm_xcode_python = ProcEntry {
            pid: 8294,
            ppid: 84138,
            comm: "Python".into(),
            command: xcode_python.command.clone(),
            argv: None,
        };
        assert_eq!(terminal_of_entry(&bare_comm_xcode_python), None);

        let chain = vec![
            ProcEntry {
                pid: 8301,
                ppid: 8293,
                comm: "/Users/me/.local/bin/codex".into(),
                command: "/Users/me/.local/bin/codex app-server --stdio".into(),
                argv: argv(&["/Users/me/.local/bin/codex", "app-server", "--stdio"]),
            },
            xcode_python,
            ProcEntry {
                pid: 84138,
                ppid: 16871,
                comm: "/Users/me/.local/bin/agy".into(),
                command: "/Users/me/.local/bin/agy --dangerously-skip-permissions".into(),
                argv: None,
            },
            ProcEntry {
                pid: 16871,
                ppid: 1,
                comm: "/Users/me/Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex".into(),
                command: "/Users/me/Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex server run".into(),
                argv: None,
            },
        ];
        assert_eq!(terminal_kind_in_chain(&chain), Some("rex"));
    }

    #[test]
    fn terminal_of_entry_matches_known_terminals_only_on_boundaries() {
        for (comm, command, expected) in [
            (
                "/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal",
                "/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal",
                Some("apple-terminal"),
            ),
            (
                "/Applications/iTerm.app/Contents/MacOS/iTerm2",
                "/Applications/iTerm.app/Contents/MacOS/iTerm2",
                Some("iterm2"),
            ),
            (
                "/Users/me/Library/Application Support/iTerm2/iTermServer-3.5.0",
                "/Users/me/Library/Application Support/iTerm2/iTermServer-3.5.0",
                Some("iterm2"),
            ),
            (
                "/Applications/Ghostty.app/Contents/MacOS/ghostty",
                "/Applications/Ghostty.app/Contents/MacOS/ghostty",
                Some("ghostty"),
            ),
            (
                "/Applications/WezTerm.app/Contents/MacOS/wezterm-gui",
                "/Applications/WezTerm.app/Contents/MacOS/wezterm-gui",
                Some("wezterm"),
            ),
            (
                "wezterm-mux-ser",
                "/usr/bin/wezterm-mux-server --daemonize",
                Some("wezterm"),
            ),
            (
                "/Applications/Alacritty.app/Contents/MacOS/alacritty",
                "/Applications/Alacritty.app/Contents/MacOS/alacritty",
                Some("alacritty"),
            ),
            (
                "/Applications/kitty.app/Contents/MacOS/kitty",
                "/Applications/kitty.app/Contents/MacOS/kitty",
                Some("kitty"),
            ),
            ("tmux: server", "tmux: server", Some("tmux")),
            (
                "/Applications/Cursor.app/Contents/MacOS/Cursor",
                "/Applications/Cursor.app/Contents/MacOS/Cursor",
                Some("cursor"),
            ),
            (
                "Cursor Helper (Pl",
                "/Applications/Cursor.app/Contents/Frameworks/Cursor Helper (Plugin).app/Contents/MacOS/Cursor Helper (Plugin)",
                Some("cursor"),
            ),
            (
                "/Applications/Visual Studio Code.app/Contents/MacOS/Electron",
                "/Applications/Visual Studio Code.app/Contents/MacOS/Electron",
                Some("vscode"),
            ),
            (
                "/Applications/Visual Studio Code - Insiders.app/Contents/MacOS/Electron",
                "/Applications/Visual Studio Code - Insiders.app/Contents/MacOS/Electron",
                Some("vscode"),
            ),
            (
                "/Applications/Code.app/Contents/MacOS/Electron",
                "/Applications/Code.app/Contents/MacOS/Electron",
                Some("vscode"),
            ),
            (
                "/Applications/Code - Insiders.app/Contents/MacOS/Electron",
                "/Applications/Code - Insiders.app/Contents/MacOS/Electron",
                Some("vscode"),
            ),
            (
                "/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper (Plugin).app/Contents/MacOS/Code Helper (Plugin)",
                "/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper (Plugin).app/Contents/MacOS/Code Helper (Plugin) --type=utility",
                Some("vscode"),
            ),
            (
                "Code Helper (Pl",
                "/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper (Plugin).app/Contents/MacOS/Code Helper (Plugin) --type=utility",
                Some("vscode"),
            ),
            (
                "Electron",
                "/Applications/Code.app/Contents/MacOS/Electron --type=ptyHost",
                Some("vscode"),
            ),
            (
                "Electron",
                "/Applications/Code - Insiders.app/Contents/MacOS/Electron --type=ptyHost",
                Some("vscode"),
            ),
            (
                "Code",
                r"C:\Program Files\Microsoft VS Code Insiders\Code - Insiders.exe --type=ptyHost",
                Some("vscode"),
            ),
            (
                r"C:\Users\me\AppData\Local\Programs\Microsoft VS Code\Code.exe",
                r#""C:\Users\me\AppData\Local\Programs\Microsoft VS Code\Code.exe" --type=ptyHost"#,
                Some("vscode"),
            ),
            ("Code.exe", "Code.exe --type=extensionHost", Some("vscode")),
            // Negative boundary and argument-collision cases must not match any terminal.
            (
                "/Applications/Xcode.app/Contents/MacOS/Xcode",
                "/Applications/Xcode.app/Contents/MacOS/Xcode",
                None,
            ),
            (
                "/Applications/Xcode.app/Contents/Frameworks/Xcode Helper.app/Contents/MacOS/Xcode Helper",
                "/Applications/Xcode.app/Contents/Frameworks/Xcode Helper.app/Contents/MacOS/Xcode Helper",
                None,
            ),
            (
                "/Applications/OpenCode.app/Contents/MacOS/OpenCode",
                "/Applications/OpenCode.app/Contents/MacOS/OpenCode",
                None,
            ),
            (
                "/Applications/MyTerminal.app/Contents/MacOS/MyTerminal",
                "/Applications/MyTerminal.app/Contents/MacOS/MyTerminal",
                None,
            ),
            (
                "/Applications/Durex.app/Contents/MacOS/Durex",
                "/Applications/Durex.app/Contents/MacOS/Durex",
                None,
            ),
            (
                "/Applications/MyCursor.app/Contents/MacOS/MyCursor",
                "/Applications/MyCursor.app/Contents/MacOS/MyCursor",
                None,
            ),
            (
                "/Applications/HelloKitty.app/Contents/MacOS/HelloKitty",
                "/Applications/HelloKitty.app/Contents/MacOS/HelloKitty",
                None,
            ),
            (
                "/Users/me/.local/bin/cursor-agent",
                "/Users/me/.local/bin/cursor-agent chat",
                None,
            ),
            (
                "/Users/me/.local/bin/agy",
                "/Users/me/.local/bin/agy -i fix tmux kitty wezterm ghostty alacritty iterm2 visual studio code code.app/ terminal.app/ cursor.app/ windows terminal",
                None,
            ),
            (
                "python3",
                "/usr/bin/python3 /Applications/Code.app/Contents/MacOS/Electron",
                None,
            ),
            (
                "codex",
                "/usr/bin/codex exec Inspect ./dist/Code.app/Contents/MacOS/Electron",
                None,
            ),
            (
                "python3",
                "/usr/bin/python3.11 script.py ./dist/Code.app/Contents/MacOS/Electron",
                None,
            ),
        ] {
            let entry = ProcEntry {
                pid: 300,
                ppid: 1,
                comm: comm.into(),
                command: command.into(),
                argv: None,
            };
            assert_eq!(
                terminal_of_entry(&entry),
                expected,
                "comm={comm:?} command={command:?}"
            );
        }

        // Exact argv0 avoids scanning prompt arguments even when comm is a bare name.
        let exact_linux_codex = ProcEntry {
            pid: 301,
            ppid: 1,
            comm: "codex".into(),
            command: "/usr/bin/codex exec Inspect ./dist/Code.app/Contents/MacOS/Electron".into(),
            argv: argv(&[
                "/usr/bin/codex",
                "exec",
                "Inspect ./dist/Code.app/Contents/MacOS/Electron",
            ]),
        };
        assert_eq!(terminal_of_entry(&exact_linux_codex), None);
    }

    #[test]
    fn codex_app_server_distinguishes_private_stdio_from_shared_hosts() {
        let child = ProcEntry {
            pid: 900,
            ppid: 800,
            comm: "/Users/me/.local/bin/AskHuman".into(),
            command: "/Users/me/.local/bin/AskHuman __agent-hook codex session-start".into(),
            argv: argv(&[
                "/Users/me/.local/bin/AskHuman",
                "__agent-hook",
                "codex",
                "session-start",
            ]),
        };

        for (comm, args) in [
            (
                "/Users/me/.local/bin/codex",
                &["/Users/me/.local/bin/codex", "app-server", "--stdio"][..],
            ),
            (
                "/Users/me/.local/bin/codex",
                &[
                    "/Users/me/.local/bin/codex",
                    "app-server",
                    "--stdio",
                    "-c",
                    r#"mcp_servers.askhuman={command="false",enabled=false}"#,
                ],
            ),
            (
                "/Users/me/.local/bin/codex",
                &[
                    "/Users/me/.local/bin/codex",
                    "app-server",
                    "--stdio",
                    "--disable",
                    "hooks",
                    "-c",
                    r#"mcp_servers.askhuman={command="false",enabled=false}"#,
                ],
            ),
            (
                "/Users/me/.local/bin/codex",
                &[
                    "/Users/me/.local/bin/codex",
                    "-c",
                    "model=gpt-5",
                    "app-server",
                    "-c",
                    r#"developer_instructions="hello world""#,
                    "--stdio",
                ],
            ),
            (
                "node",
                &["node", "/opt/homebrew/bin/codex", "app-server", "--stdio"],
            ),
            (
                "env",
                &[
                    "env",
                    "CODEX_HOME=/tmp/codex",
                    "node",
                    "/opt/homebrew/bin/codex",
                    "app-server",
                    "--stdio",
                ],
            ),
            (
                r"C:\Program Files\codex\codex.exe",
                &[r"C:\Program Files\codex\codex.exe", "app-server", "--stdio"],
            ),
        ] {
            let command = args.join(" ");
            let server = ProcEntry {
                pid: 800,
                ppid: 1,
                comm: comm.into(),
                command: command.clone(),
                argv: argv(args),
            };
            let chain = vec![child.clone(), server.clone()];
            assert!(!is_shared_app_server(&server), "private stdio: {command}");
            assert_eq!(
                resolve_agent_pid_in_chain(AgentKind::Codex, &chain),
                PidResolution::Session(800),
                "resolve_agent_pid: {command}"
            );
            assert_eq!(
                walk_any_agent_in_chain(&chain),
                Some((AgentKind::Codex, 800)),
                "walk_any_agent: {command}"
            );
            assert!(
                has_any_agent_ancestor_in_chain(&chain),
                "away-off guard: {command}"
            );
            assert_eq!(
                collab_ancestry_in(&chain),
                Some(CollabAncestry::Session(AgentKind::Codex, 800)),
                "collab_ancestry: {command}"
            );
        }

        // Shared hosts with exact OS argv boundaries (including spaced `-c` values containing
        // `--stdio` or preceding `app-server --listen unix://`) must remain SharedHost.
        for (comm, args) in [
            (
                "/Users/me/.codex/packages/app-server-daemon/releases/0.180.0/bin/codex",
                &[
                    "/Users/me/.codex/packages/app-server-daemon/releases/0.180.0/bin/codex",
                    "app-server",
                    "--listen",
                    "unix://",
                    "--analytics-default-enabled",
                    "--managed-daemon",
                ][..],
            ),
            (
                "/opt/homebrew/bin/codex",
                &[
                    "/opt/homebrew/bin/codex",
                    "app-server",
                    "--listen",
                    "unix://",
                ],
            ),
            (
                "/opt/homebrew/bin/codex",
                &[
                    "/opt/homebrew/bin/codex",
                    "app-server",
                    "--listen",
                    "ws://127.0.0.1:4500",
                ],
            ),
            (
                "/Applications/Codex.app/Contents/Resources/codex",
                &[
                    "/Applications/Codex.app/Contents/Resources/codex",
                    "app-server",
                    "--listen",
                    "stdio://",
                ],
            ),
            (
                "/Applications/ChatGPT.app/Contents/Resources/codex",
                &[
                    "/Applications/ChatGPT.app/Contents/Resources/codex",
                    "-c",
                    "features.code_mode_host=true",
                    "app-server",
                    "--analytics-default-enabled",
                ],
            ),
            (
                "/Users/me/.local/bin/codex",
                &[
                    "/Users/me/.local/bin/codex",
                    "-s",
                    "read-only",
                    "-a",
                    "never",
                    "app-server",
                ],
            ),
            (
                "/Users/me/.local/bin/codex",
                &["/Users/me/.local/bin/codex", "app-server"],
            ),
            (
                "/Users/me/.local/bin/codex",
                &[
                    "/Users/me/.local/bin/codex",
                    "app-server",
                    "--stdio",
                    "--managed-daemon",
                ],
            ),
            (
                "/Users/me/.local/bin/codex",
                &[
                    "/Users/me/.local/bin/codex",
                    "app-server",
                    "--stdio",
                    "--listen",
                    "unix://",
                ],
            ),
            (
                "/Users/me/.local/bin/codex",
                &[
                    "/Users/me/.local/bin/codex",
                    "app-server",
                    "--stdio",
                    "--listen=stdio://",
                ],
            ),
            (
                "/Users/me/.local/bin/codex",
                &[
                    "/Users/me/.local/bin/codex",
                    "app-server",
                    "--stdio",
                    "--analytics-default-enabled",
                ],
            ),
            (
                "/Users/me/.local/bin/codex",
                &[
                    "/Users/me/.local/bin/codex",
                    "--analytics-default-enabled",
                    "app-server",
                    "--stdio",
                ],
            ),
            (
                "/Users/me/.local/bin/codex",
                &[
                    "/Users/me/.local/bin/codex",
                    "app-server",
                    "daemon",
                    "--stdio",
                ],
            ),
            (
                "/Users/me/.local/bin/codex",
                &[
                    "/Users/me/.local/bin/codex",
                    "app-server",
                    "proxy",
                    "--stdio",
                ],
            ),
            (
                "/Users/me/.local/bin/codex",
                &[
                    "/Users/me/.local/bin/codex",
                    "app-server",
                    "-c",
                    "foo=--stdio",
                ],
            ),
            (
                "/Users/me/.local/bin/codex",
                &["/Users/me/.local/bin/codex", "app-server", "-c", "--stdio"],
            ),
            (
                "/Users/me/.local/bin/codex",
                &[
                    "/Users/me/.local/bin/codex",
                    "app-server",
                    "-c",
                    r#"developer_instructions="use --stdio for workers""#,
                ],
            ),
            (
                "/Users/me/.local/bin/codex",
                &[
                    "/Users/me/.local/bin/codex",
                    "-c",
                    r#"developer_instructions="hello world""#,
                    "app-server",
                    "--listen",
                    "unix://",
                ],
            ),
            (
                "/Users/me/.local/bin/codex",
                &[
                    "/Users/me/.local/bin/codex",
                    "--cloud",
                    "--env",
                    "staging",
                    "app-server",
                    "--listen",
                    "unix://",
                ],
            ),
            (
                "/Users/me/.local/bin/codex",
                &[
                    "/Users/me/.local/bin/codex",
                    "app-server",
                    "--listen",
                    "stdio://",
                    "-c",
                    r#"developer_instructions="Review /work/agent-host-daemon/main.js""#,
                ],
            ),
            (
                "/Users/me/.local/bin/codex",
                &["/Users/me/.local/bin/codex", "app-server", "--", "--stdio"],
            ),
            (
                r"C:\Program Files\codex\codex.exe",
                &[
                    r"C:\Program Files\codex\codex.exe",
                    "app-server",
                    "--managed-daemon",
                ],
            ),
        ] {
            let command = args.join(" ");
            let server = ProcEntry {
                pid: 801,
                ppid: 1,
                comm: comm.into(),
                command: command.clone(),
                argv: argv(args),
            };
            let chain = vec![child.clone(), server.clone()];
            assert!(is_shared_app_server(&server), "shared host: {command}");
            assert_eq!(
                resolve_agent_pid_in_chain(AgentKind::Codex, &chain),
                PidResolution::SharedHost,
                "resolve_agent_pid: {command}"
            );
            assert_eq!(
                walk_any_agent_in_chain(&chain),
                None,
                "walk_any_agent: {command}"
            );
            assert!(
                has_any_agent_ancestor_in_chain(&chain),
                "away-off guard: {command}"
            );
            assert_eq!(
                collab_ancestry_in(&chain),
                Some(CollabAncestry::Shared(Some(AgentKind::Codex))),
                "collab_ancestry: {command}"
            );
        }

        // Without exact OS argv boundaries, flattened command lines fail closed to SharedHost.
        let flattened_stdio = ProcEntry {
            pid: 802,
            ppid: 1,
            comm: "/Users/me/.local/bin/codex".into(),
            command: "/Users/me/.local/bin/codex app-server --stdio".into(),
            argv: None,
        };
        assert_eq!(
            resolve_agent_pid_in_chain(AgentKind::Codex, &[child.clone(), flattened_stdio]),
            PidResolution::SharedHost
        );

        // Wrapper matching inspects only the invoked script position: a Pi CLI prompt mentioning
        // `codex app-server --stdio` must stay Pi, not Codex.
        for exact in [true, false] {
            let pi_args = [
                "node",
                "/pkg/pi-coding-agent/dist/cli.js",
                "-p",
                "Explain codex app-server --stdio transport",
            ];
            let pi_proc = ProcEntry {
                pid: 803,
                ppid: 1,
                comm: "node".into(),
                command: pi_args.join(" "),
                argv: exact.then(|| argv(&pi_args).unwrap()),
            };
            assert!(!is_shared_app_server(&pi_proc));
            assert_eq!(
                resolve_agent_pid_in_chain(AgentKind::Codex, &[child.clone(), pi_proc.clone()]),
                PidResolution::None
            );
            assert_eq!(
                walk_any_agent_in_chain(&[child.clone(), pi_proc]),
                Some((AgentKind::Pi, 803))
            );
        }

        // Inline `node -e` code mentioning `codex app-server --stdio` must not match Codex.
        let node_eval = ProcEntry {
            pid: 804,
            ppid: 1,
            comm: "node".into(),
            command: "node -e codex app-server --stdio".into(),
            argv: argv(&["node", "-e", "codex app-server --stdio"]),
        };
        assert_eq!(
            resolve_agent_pid_in_chain(AgentKind::Codex, &[child.clone(), node_eval]),
            PidResolution::None
        );

        // Shared multi-session hosts stop `walk_any_agent_in_chain` instead of crossing into an
        // outer Agent ancestor.
        let outer_claude = ProcEntry {
            pid: 700,
            ppid: 1,
            comm: "claude".into(),
            command: "/Users/me/.local/bin/claude".into(),
            argv: argv(&["/Users/me/.local/bin/claude"]),
        };
        for shared in [
            ProcEntry {
                pid: 805,
                ppid: 700,
                comm: "codex".into(),
                command:
                    "/Applications/Codex.app/Contents/Resources/codex app-server --listen stdio://"
                        .into(),
                argv: argv(&[
                    "/Applications/Codex.app/Contents/Resources/codex",
                    "app-server",
                    "--listen",
                    "stdio://",
                ]),
            },
            ProcEntry {
                pid: 806,
                ppid: 700,
                comm: "grok-agents".into(),
                command: "/opt/cursor/grok-agents --stdio".into(),
                argv: argv(&["/opt/cursor/grok-agents", "--stdio"]),
            },
            ProcEntry {
                pid: 807,
                ppid: 700,
                comm: "agy".into(),
                command: "/opt/bin/agy acp".into(),
                argv: argv(&["/opt/bin/agy", "acp"]),
            },
        ] {
            assert_eq!(
                walk_any_agent_in_chain(&[child.clone(), shared, outer_claude.clone()]),
                None
            );
        }

        // `nearest_in_chain` recognizes a Node-wrapped `codex app-server --stdio` instead of
        // skipping it and hitting an outer `codex exec`.
        let node_wrapped_codex = ProcEntry {
            pid: 808,
            ppid: 701,
            comm: "node".into(),
            command: "node /opt/homebrew/bin/codex app-server --stdio".into(),
            argv: argv(&["node", "/opt/homebrew/bin/codex", "app-server", "--stdio"]),
        };
        let outer_codex_exec = ProcEntry {
            pid: 701,
            ppid: 1,
            comm: "codex".into(),
            command: "/opt/homebrew/bin/codex exec task".into(),
            argv: argv(&["/opt/homebrew/bin/codex", "exec", "task"]),
        };
        let nearest = nearest_in_chain(&[child, node_wrapped_codex, outer_codex_exec], &|entry| {
            entry.argv.clone()
        })
        .expect("node-wrapped codex matches");
        assert_eq!(nearest.kind, AgentKind::Codex);
        assert_eq!(nearest.pid, 808);
        assert_eq!(nearest.codex_subcommand.as_deref(), Some("app-server"));
        assert!(!nearest.is_delegated_codex_command());
    }

    /// Every interactive shell is a child of `login`, which is owned by root. Reading the parent of
    /// a process of another user must work, or the walk from an Agent up to its terminal app stops
    /// at `login` and an Agent in a plain shell is taken for one that runs nowhere known.
    #[cfg(target_os = "macos")]
    #[test]
    fn parents_of_other_users_processes_are_readable() {
        let listing = std::process::Command::new("ps")
            .args(["-axo", "pid=,ppid=,user="])
            .output()
            .expect("ps runs");
        let listing = String::from_utf8_lossy(&listing.stdout).into_owned();
        let mut checked = 0;
        for line in listing.lines() {
            let mut fields = line.split_whitespace();
            let (Some(pid), Some(ppid), Some(user)) = (
                fields.next().and_then(|v| v.parse::<u32>().ok()),
                fields.next().and_then(|v| v.parse::<u32>().ok()),
                fields.next(),
            ) else {
                continue;
            };
            if user != "root" || pid <= 1 {
                continue;
            }
            match macos_pid_bsdinfo(pid) {
                Some((parent, _)) => {
                    assert_eq!(parent, ppid, "wrong parent for root process {pid}");
                    checked += 1;
                }
                // It may have exited between the listing and the lookup.
                None => assert!(!pid_alive(pid), "no parent for live root process {pid}"),
            }
            if checked >= 25 {
                break;
            }
        }
        assert!(checked > 0, "no root-owned process could be inspected");
    }

    #[test]
    fn parse_procargs2_extracts_environment_entries_and_stops_at_empty_separator() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&2i32.to_ne_bytes());
        buf.extend_from_slice(b"/usr/local/bin/agy\0\0\0");
        buf.extend_from_slice(b"agy\0--flag\0");
        buf.extend_from_slice(b"REX_BLOCK=block:abc\0REX_SERVER=unix:///tmp/rex.sock\0PLAIN\0\0");
        buf.extend_from_slice(b"executable_path=/ignored\0");

        let env = parse_procargs2_env(&buf).expect("env parses");
        assert_eq!(env.get("REX_BLOCK").map(String::as_str), Some("block:abc"));
        assert_eq!(
            env.get("REX_SERVER").map(String::as_str),
            Some("unix:///tmp/rex.sock")
        );
        assert!(!env.contains_key("PLAIN"));
        assert!(!env.contains_key("executable_path"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_peer_identity_uses_the_image_and_keeps_non_unicode_agent_markers() {
        use std::io::{Read, Write};
        use std::os::unix::ffi::OsStringExt;
        use std::process::{Command, Stdio};

        let peer = inspect_process(std::process::id()).unwrap();
        assert_eq!(
            peer.executable.as_deref(),
            std::fs::read_link("/proc/self/exe").unwrap().to_str()
        );
        let mut child = Command::new("cat")
            .env_clear()
            .env("PI_SESSION_ID", std::ffi::OsString::from_vec(vec![0xff]))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // `posix_spawn` wakes the parent in `exec_mmap` before `create_elf_tables` populates
        // `/proc/<pid>/environ`; echo one byte to prove `cat` is running in userspace.
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        stdin.write_all(b"x").unwrap();
        stdin.flush().unwrap();
        let mut ack = [0u8; 1];
        stdout.read_exact(&mut ack).unwrap();
        assert_eq!(&ack, b"x");

        let env = process_env(child.id());
        drop(stdin);
        assert!(child.wait().unwrap().success());
        assert_eq!(
            detect_running_agent_from(&env.unwrap()),
            Some(AgentKind::Pi)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn find_process_env_with_falls_back_to_parent_when_child_clears_env() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};

        let mut parent = Command::new("/bin/sh")
            .arg("-c")
            .arg(":; /usr/bin/env -i /bin/sh -c 'echo $$; read -r _'; true")
            .env("REX_BLOCK", "block:parent-test")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = parent.stdin.take().unwrap();
        let mut stdout = BufReader::new(parent.stdout.take().unwrap());
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        let child_pid: u32 = line.trim().parse().expect("child pid");

        assert!(process_env(child_pid).is_some_and(|env| !env.contains_key("REX_BLOCK")));
        let found = find_process_env_with(child_pid, "REX_BLOCK").expect("parent REX_BLOCK found");
        assert_eq!(
            found.get("REX_BLOCK").map(String::as_str),
            Some("block:parent-test")
        );

        drop(stdin);
        assert!(parent.wait().unwrap().success());
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn process_env_reads_own_environment() {
        let env = process_env(std::process::id()).expect("own env is readable");
        if let Ok(home) = std::env::var("HOME") {
            assert_eq!(env.get("HOME").map(String::as_str), Some(home.as_str()));
        }
    }
}

#[cfg(test)]
mod antigravity_detection_tests {
    use super::*;
    #[test]
    fn cli_ancestry_is_precise_and_does_not_authenticate_a_session() {
        let mut process = ProcEntry {
            pid: 100,
            ppid: 1,
            comm: "agy".into(),
            command: "/nix/store/example/bin/agy --headless".into(),
            argv: None,
        };
        assert!(matches_agent(&process, AgentKind::Antigravity));
        process.comm = "Code.exe".into();
        process.command = "Code.exe --type=extensionHost".into();
        assert!(!matches_agent(&process, AgentKind::Antigravity));
        process.comm = "sh".into();
        process.command = "sh -c echo agy".into();
        assert!(!matches_agent(&process, AgentKind::Antigravity));
        // The App runs hooks under one language server shared by all of its conversations, so no
        // process id may be bound to a single conversation (the registry falls back to its TTL).
        process.comm = "language_server_macos_arm".into();
        process.command =
            "/Applications/Antigravity.app/Contents/Resources/app/bin/language_server_macos_arm --lsp"
                .into();
        assert!(!matches_agent(&process, AgentKind::Antigravity));
        let env = HashMap::from([("ANTIGRAVITY_CONVERSATION_ID".into(), "not-authority".into())]);
        assert_eq!(
            detect_running_agent_from(&env),
            Some(AgentKind::Antigravity)
        );
        assert_eq!(session_id_from_env_map(AgentKind::Antigravity, &env), None);

        let agent_flag = HashMap::from([("ANTIGRAVITY_AGENT".into(), "1".into())]);
        assert_eq!(
            detect_running_agent_from(&agent_flag),
            Some(AgentKind::Antigravity)
        );
        assert_eq!(
            session_id_from_env_map(AgentKind::Antigravity, &agent_flag),
            None
        );

        let disabled_flag = HashMap::from([("ANTIGRAVITY_AGENT".into(), "0".into())]);
        assert_eq!(detect_running_agent_from(&disabled_flag), None);

        let nested_claude = HashMap::from([
            ("ANTIGRAVITY_AGENT".into(), "1".into()),
            ("ANTIGRAVITY_CONVERSATION_ID".into(), "inherited".into()),
            ("CLAUDECODE".into(), "1".into()),
        ]);
        assert_eq!(
            detect_running_agent_from(&nested_claude),
            Some(AgentKind::Claude)
        );

        // User-exported Codex config variables must not steal detection from Antigravity or a plain shell.
        let codex_config_with_antigravity = HashMap::from([
            ("CODEX_HOME".into(), "/tmp/codex".into()),
            ("CODEX_CONFIG".into(), "/tmp/codex/config.toml".into()),
            ("ANTIGRAVITY_AGENT".into(), "1".into()),
            ("ANTIGRAVITY_CONVERSATION_ID".into(), "conv-123".into()),
        ]);
        assert_eq!(
            detect_running_agent_from(&codex_config_with_antigravity),
            Some(AgentKind::Antigravity)
        );
        let codex_config_only = HashMap::from([
            ("CODEX_HOME".into(), "/tmp/codex".into()),
            ("CODEX_THREAD_ID".into(), " ".into()),
        ]);
        assert_eq!(detect_running_agent_from(&codex_config_only), None);

        // Inherited workspace-only markers must not override Antigravity, while still working as
        // fallbacks when no stronger runtime/session marker is present.
        for workspace_var in ["CURSOR_PROJECT_DIR", "GROK_WORKSPACE_ROOT"] {
            let with_workspace = HashMap::from([
                (workspace_var.into(), "/tmp/project".into()),
                ("ANTIGRAVITY_AGENT".into(), "1".into()),
                ("ANTIGRAVITY_CONVERSATION_ID".into(), "conv-123".into()),
            ]);
            assert_eq!(
                detect_running_agent_from(&with_workspace),
                Some(AgentKind::Antigravity),
                "{workspace_var}"
            );
        }
        assert_eq!(
            detect_running_agent_from(&HashMap::from([(
                "GROK_WORKSPACE_ROOT".into(),
                "/tmp/project".into()
            )])),
            Some(AgentKind::Grok)
        );
        assert_eq!(
            detect_running_agent_from(&HashMap::from([(
                "CURSOR_PROJECT_DIR".into(),
                "/tmp/project".into()
            )])),
            Some(AgentKind::Cursor)
        );
    }

    #[test]
    fn parse_kern_procargs2_extracts_argc_and_argv() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&3i32.to_ne_bytes());
        buf.extend_from_slice(b"/usr/local/bin/node\0\0\0");
        buf.extend_from_slice(b"node\0--inspect\0app.js\0HOME=/tmp\0");
        assert_eq!(
            parse_kern_procargs2(&buf),
            Some(vec![
                "node".to_string(),
                "--inspect".to_string(),
                "app.js".to_string()
            ])
        );
        assert_eq!(parse_kern_procargs2(&[0, 0]), None);
        assert_eq!(parse_kern_procargs2(&0i32.to_ne_bytes()), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_native_process_chain_walks_current_process() {
        let pid = std::process::id();
        let chain = process_chain(pid);
        assert!(!chain.is_empty());
        assert_eq!(chain[0].pid, pid);
        assert!(chain[0].ppid > 0);
        assert!(!chain[0].comm.is_empty());
        assert!(!chain[0].command.is_empty());

        let bounded = process_chain_bounded(pid, 2);
        assert!(!bounded.is_empty());
        assert!(bounded.len() <= 2);
        assert_eq!(bounded[0].pid, pid);
        assert!(!bounded[0].comm.contains('/'));
    }

    #[test]
    fn matches_agent_ignores_agent_name_in_parent_directory_of_comm() {
        let e = ProcEntry {
            pid: 42,
            ppid: 1,
            comm: "/work/codex/bin/node".into(),
            command: "node /tmp/script.js".into(),
            argv: None,
        };
        assert!(!matches_agent(&e, AgentKind::Codex));
        assert!(!matches_agent(&e, AgentKind::Claude));
    }

    #[test]
    fn collab_stops_at_shared_hosts_and_rejects_incomplete_walks() {
        let mut chain = vec![ProcEntry {
            pid: 50,
            ppid: 40,
            comm: "sh".into(),
            command: "sh".into(),
            argv: None,
        }];
        assert_eq!(collab_ancestry_in(&chain), None);
        chain.push(ProcEntry {
            pid: 40,
            ppid: 1,
            comm: "agent-host-daemon".into(),
            command: "agent-host-daemon".into(),
            argv: None,
        });
        assert_eq!(
            collab_ancestry_in(&chain),
            Some(CollabAncestry::Shared(None))
        );
        chain[1].comm = "codex".into();
        chain[1].command = "codex app-server".into();
        assert_eq!(
            collab_ancestry_in(&chain),
            Some(CollabAncestry::Shared(Some(AgentKind::Codex)))
        );
        chain[1].command = "codex".into();
        assert_eq!(
            collab_ancestry_in(&chain),
            Some(CollabAncestry::Session(AgentKind::Codex, 40))
        );
        chain.pop();
        chain[0].ppid = 1;
        assert_eq!(collab_ancestry_in(&chain), Some(CollabAncestry::Outside));
    }

    #[test]
    fn shared_agent_host_daemon_is_skipped_neutrally_while_real_grok_cli_matches() {
        let child = ProcEntry {
            pid: 500,
            ppid: 400,
            comm: "/Users/u/.local/bin/AskHuman".into(),
            command: "/Users/u/.local/bin/AskHuman mcp".into(),
            argv: None,
        };
        let cursor_grok_agents = ProcEntry {
            pid: 400,
            ppid: 1,
            comm: "grok-agents".into(),
            command: "/Applications/Cursor.app/Contents/Resources/app/extensions/cursor-agent-host/dist/agent-host-daemon/out/grok-agents --disable-sigusr1".into(),
            argv: None,
        };
        assert!(is_shared_agent_host_daemon(&cursor_grok_agents));
        let chain = vec![child.clone(), cursor_grok_agents];
        assert_eq!(walk_any_agent_in_chain(&chain), None);
        assert_eq!(walk_agent_pid_in_chain(AgentKind::Grok, &chain), None);
        assert_eq!(walk_agent_pid_in_chain(AgentKind::Cursor, &chain), None);
        assert_eq!(nearest_in_chain(&chain, &|_| None), None);

        for (comm, command) in [
            ("cursor-agents", "/opt/cursor/cursor-agents --stdio"),
            ("molten-glass", "/opt/cursor/molten-glass --worker"),
            (
                "node",
                "node /Applications/Cursor.app/extensions/cursor-agent-host/dist/agent-host-daemon/main.js",
            ),
            (
                "node",
                r"node C:\Cursor\resources\app\extensions\cursor-agent-host\dist\agent-host-daemon\main.js",
            ),
        ] {
            let daemon = ProcEntry {
                pid: 401,
                ppid: 1,
                comm: comm.into(),
                command: command.into(),
                argv: None,
            };
            assert!(is_shared_agent_host_daemon(&daemon), "{command}");
            let chain = vec![child.clone(), daemon];
            assert_eq!(walk_any_agent_in_chain(&chain), None);
            assert_eq!(walk_agent_pid_in_chain(AgentKind::Grok, &chain), None);
            assert_eq!(walk_agent_pid_in_chain(AgentKind::Cursor, &chain), None);
            assert_eq!(nearest_in_chain(&chain, &|_| None), None);
            assert!(
                has_any_agent_ancestor_in_chain(&chain),
                "shared daemon must still count as an agent ancestor for away-off guard: {command}"
            );
        }

        let codex_app_server = ProcEntry {
            pid: 402,
            ppid: 1,
            comm: "codex".into(),
            command: "/opt/bin/codex app-server".into(),
            argv: None,
        };
        let app_server_chain = vec![child.clone(), codex_app_server];
        assert_eq!(walk_any_agent_in_chain(&app_server_chain), None);
        assert!(has_any_agent_ancestor_in_chain(&app_server_chain));

        let agy_acp = ProcEntry {
            pid: 403,
            ppid: 1,
            comm: "agy".into(),
            command: "/opt/bin/agy acp".into(),
            argv: None,
        };
        let agy_acp_chain = vec![child.clone(), agy_acp];
        assert_eq!(walk_any_agent_in_chain(&agy_acp_chain), None);
        assert!(has_any_agent_ancestor_in_chain(&agy_acp_chain));
        assert_eq!(
            resolve_agent_pid_in_chain(AgentKind::Codex, &app_server_chain),
            PidResolution::SharedHost
        );
        assert_eq!(
            resolve_agent_pid_in_chain(
                AgentKind::Codex,
                &[
                    child.clone(),
                    ProcEntry {
                        pid: 408,
                        ppid: 1,
                        comm: "node".into(),
                        command: "node /opt/homebrew/bin/codex app-server --listen unix://".into(),
                        argv: None,
                    }
                ]
            ),
            PidResolution::SharedHost
        );
        assert_eq!(
            resolve_agent_pid_in_chain(AgentKind::Antigravity, &agy_acp_chain),
            PidResolution::SharedHost
        );
        assert_eq!(
            resolve_agent_pid_in_chain(
                AgentKind::Grok,
                &[
                    child.clone(),
                    ProcEntry {
                        pid: 405,
                        ppid: 1,
                        comm: "grok-agents".into(),
                        command: "/opt/cursor/grok-agents --stdio".into(),
                        argv: None,
                    }
                ]
            ),
            PidResolution::SharedHost
        );
        assert_eq!(
            resolve_agent_pid_in_chain(
                AgentKind::Codex,
                &[
                    child.clone(),
                    ProcEntry {
                        pid: 406,
                        ppid: 1,
                        comm: "codex".into(),
                        command:
                            "/opt/bin/codex --dangerously-bypass-approvals-and-sandbox -- task"
                                .into(),
                        argv: None,
                    }
                ]
            ),
            PidResolution::Session(406)
        );
        assert_eq!(
            resolve_agent_pid_in_chain(
                AgentKind::Codex,
                &[
                    child.clone(),
                    ProcEntry {
                        pid: 407,
                        ppid: 1,
                        comm: "zsh".into(),
                        command: "-zsh".into(),
                        argv: None,
                    }
                ]
            ),
            PidResolution::None
        );

        let human_shell = ProcEntry {
            pid: 404,
            ppid: 1,
            comm: "zsh".into(),
            command: "-zsh".into(),
            argv: None,
        };
        assert!(!has_any_agent_ancestor_in_chain(&[
            child.clone(),
            human_shell
        ]));

        // Real Grok CLI (both direct binary and agent-host 2.0.15 invoked via grok symlink) still
        // resolves to AgentKind::Grok.
        let grok_direct = ProcEntry {
            pid: 410,
            ppid: 1,
            comm: "grok".into(),
            command: "/Users/u/.local/bin/grok".into(),
            argv: None,
        };
        assert!(!is_shared_agent_host_daemon(&grok_direct));
        let direct_chain = vec![child.clone(), grok_direct];
        assert_eq!(
            walk_any_agent_in_chain(&direct_chain),
            Some((AgentKind::Grok, 410))
        );
        assert_eq!(
            walk_agent_pid_in_chain(AgentKind::Grok, &direct_chain),
            Some(410)
        );
        assert_eq!(
            nearest_in_chain(&direct_chain, &|_| None).map(|inv| (inv.kind, inv.pid)),
            Some((AgentKind::Grok, 410))
        );

        let grok_agent_host = ProcEntry {
            pid: 411,
            ppid: 1,
            comm: "agent-host-2.0.15-macos-aarch64".into(),
            command: "/Users/u/.local/bin/grok --resume s1".into(),
            argv: None,
        };
        assert!(!is_shared_agent_host_daemon(&grok_agent_host));
        let host_chain = vec![child, grok_agent_host];
        assert_eq!(
            walk_any_agent_in_chain(&host_chain),
            Some((AgentKind::Grok, 411))
        );
        assert_eq!(
            walk_agent_pid_in_chain(AgentKind::Grok, &host_chain),
            Some(411)
        );
        assert_eq!(
            nearest_in_chain(&host_chain, &|_| None).map(|inv| (inv.kind, inv.pid)),
            Some((AgentKind::Grok, 411))
        );
    }

    #[test]
    fn the_unified_grok_program_is_found_under_every_name_it_is_linked_as() {
        let hook = ProcEntry {
            pid: 500,
            ppid: 411,
            comm: "/Users/u/.local/bin/AskHuman".into(),
            command: "/Users/u/.local/bin/AskHuman __agent-hook grok session-start".into(),
            argv: None,
        };
        let file = "/Users/u/.grok/downloads/agent-host-2.0.15-macos-aarch64";
        for argv0 in [
            "cursor-agent",
            "agent",
            "grok",
            "/Users/u/.local/bin/cursor-agent",
        ] {
            let tui = ProcEntry {
                pid: 411,
                ppid: 1,
                comm: file.into(),
                command: format!("{argv0} --resume s1"),
                argv: None,
            };
            let chain = vec![hook.clone(), tui];
            assert_eq!(
                walk_agent_pid_in_chain(AgentKind::Grok, &chain),
                Some(411),
                "{argv0}"
            );
            assert_eq!(
                walk_any_agent_in_chain(&chain),
                Some((AgentKind::Grok, 411)),
                "{argv0}"
            );
        }

        // The Node-based Cursor CLI goes by the same name but is another program.
        let node_cli = ProcEntry {
            pid: 412,
            ppid: 1,
            comm: "/Users/u/.local/share/cursor-agent/versions/2026.01.01/node".into(),
            command: "/Users/u/.local/bin/cursor-agent chat".into(),
            argv: None,
        };
        let chain = vec![hook, node_cli];
        assert_eq!(walk_agent_pid_in_chain(AgentKind::Grok, &chain), None);
        assert_eq!(
            walk_any_agent_in_chain(&chain),
            Some((AgentKind::Cursor, 412))
        );
    }

    #[test]
    fn only_a_versioned_agent_host_file_is_the_unified_grok_program() {
        assert!(is_unified_grok_file(
            "/Users/u/.grok/downloads/agent-host-2.0.15-macos-aarch64"
        ));
        assert!(is_unified_grok_file("agent-host-2.0.15-macos-aarch64"));
        assert!(is_unified_grok_file(
            r"C:\Users\u\.grok\downloads\agent-host-2.0.15-windows-x86_64.exe"
        ));
        for other in [
            "agent-host-daemon",
            "/Users/u/.local/bin/agent-host",
            "grok-macos-aarch64",
            "node",
        ] {
            assert!(!is_unified_grok_file(other), "{other}");
        }
    }
}
