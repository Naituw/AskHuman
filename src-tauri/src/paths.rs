//! 跨平台路径：配置目录、临时目录、Cursor 相关路径。

#[cfg(unix)]
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub mod account;

/// Account anchor for formal resources, independent of the caller's HOME.
pub fn system_account_home() -> Result<PathBuf, String> {
    match crate::development::routing::fixture()? {
        Some(fixture) => Ok(fixture.account_home),
        None => account::home(),
    }
}

/// User-level integration artifacts follow System identity or the existing isolated caller.
pub fn integration_home() -> PathBuf {
    match crate::development::routing::inherited()
        .expect("the process target must be validated before accessing integration paths")
    {
        Some(target) if target.kind == crate::development::routing::TargetKind::System => target
            .home
            .parent()
            .expect("System home has an account parent")
            .to_path_buf(),
        None => {
            system_account_home().expect("System account home must be resolved during bootstrap")
        }
        Some(_) => home(),
    }
}

/// Caller home for user-supplied paths, preserving the invoking process environment.
pub fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// Data directory pinned by routing; a process without a pinned target uses the account root.
pub fn config_dir() -> PathBuf {
    if let Some(target) = crate::development::routing::inherited()
        .expect("the process target must be validated before accessing configuration")
    {
        return target.home;
    }
    system_account_home()
        .expect("System account home must be resolved during bootstrap")
        .join(".askhuman")
}

/// Legacy configuration follows the System account or the existing isolated caller semantics.
pub fn legacy_config_dir() -> PathBuf {
    integration_home().join(".humaninloop")
}

/// Machine-level Dev presets follow the formal account independently of the selected Dev data.
pub fn dev_presets_dir() -> PathBuf {
    system_account_home()
        .expect("formal presets require a resolved account home")
        .join(".askhuman/dev-presets")
}

/// 配置文件 `~/.askhuman/config.json`。
pub fn config_file() -> PathBuf {
    config_dir().join("config.json")
}

/// 旧版配置文件 `~/.humaninloop/config.json`（仅用于向后兼容读取）。
pub fn legacy_config_file() -> PathBuf {
    legacy_config_dir().join("config.json")
}

/// 本次请求的图片落盘目录 `temp/askhuman/<request_id>/`。
pub fn request_temp_dir(request_id: &str) -> PathBuf {
    std::env::temp_dir().join("askhuman").join(request_id)
}

/// Managed original files and thumbnail caches owned by project todos.
pub fn todo_attachments_dir() -> PathBuf {
    state_dir().join("todo-attachments")
}

/// Managed files for one todo. Callers must validate `todo_id` as a UUID first.
pub fn todo_attachment_dir(todo_id: &str) -> PathBuf {
    todo_attachments_dir().join(todo_id)
}

/// Request-scoped copies delivered to an Agent. The existing daemon temp GC removes the parent.
pub fn todo_delivery_dir(request_id: &str) -> PathBuf {
    request_temp_dir(request_id).join("todo-files")
}

/// 回复历史文件 `~/.askhuman/history.jsonl`（每行一条 JSON）。
pub fn history_file() -> PathBuf {
    config_dir().join("history.jsonl")
}

/// 回复历史写入锁 `~/.askhuman/history.lock`（写/裁剪/清空时持有）。
pub fn history_lock() -> PathBuf {
    config_dir().join("history.lock")
}

/// Private overwrite-only files used when a recovered AskHuman Message exceeds stdout limits.
pub fn show_last_dir() -> PathBuf {
    state_dir().join("show-last")
}

/// Private schema-hidden MCP session tokens, consumed once by AskHuman MCP handlers.
pub fn session_token_dir() -> PathBuf {
    state_dir().join("session-tokens")
}

/// 版本自更新状态文件 `~/.askhuman/update.json`（最新版本/检查时间/忽略集合/待生效）。
pub fn update_state_file() -> PathBuf {
    config_dir().join("update.json")
}

/// Cross-process write lock for `update.json`.
pub fn update_state_lock() -> PathBuf {
    config_dir().join("update.lock")
}

/// 自动集成产物的内部所有权账本 `~/.askhuman/integration-state.json`。
///
/// 它与用户设置 `config.json` 分离，只用于区分“用户预存配置”和“AskHuman 实际追加配置”，
/// 从而在卸载时只删除本应用拥有的增量。
pub fn integration_state_file() -> PathBuf {
    integration_state_file_in(&config_dir())
}

/// The ownership ledger below an explicit configuration directory.
pub fn integration_state_file_in(dir: &Path) -> PathBuf {
    dir.join("integration-state.json")
}

/// Cross-process lock for all integration artifact mutations.
pub fn integrations_lock_file() -> PathBuf {
    config_dir().join("integrations.lock")
}

/// Per-agent PermissionRequest preference; independent from the integration mode.
pub fn permission_preferences_file() -> PathBuf {
    config_dir().join("permission-preferences.json")
}

/// Per-agent Stop confirmation preference; independent from lifecycle tracking and integration mode.
pub fn stop_preferences_file() -> PathBuf {
    config_dir().join("stop-preferences.json")
}

/// Whether delegated (non-interactive) runs of an agent may use AskHuman. Default off = silent, as
/// if AskHuman were not integrated (spec codex-delegated-run-silence D2). Pure preference.
pub fn delegated_preferences_file() -> PathBuf {
    config_dir().join("delegated-preferences.json")
}

/// Per-session markers written by the Codex SessionStart hook for runs it classified as delegated
/// (`<state>/codex-delegated/<id>.json`). Read by the MCP guard, Stop, and PermissionRequest.
pub fn codex_delegated_marker_dir() -> PathBuf {
    state_dir().join("codex-delegated")
}

/// Per-agent lifecycle tracking preference. Tracking is available only while the corresponding
/// automatic Agent integration is active, but the explicit preference survives mode changes.
pub fn lifecycle_preferences_file() -> PathBuf {
    config_dir().join("lifecycle-preferences.json")
}

/// Claude 提问接管的开关（spec claude-ask-user-question D3），与 permission / stop 偏好同级。
pub fn ask_question_preferences_file() -> PathBuf {
    config_dir().join("ask-question-preferences.json")
}

/// File name of [`agents_file`], shared with the file-system watcher.
pub const AGENTS_FILE_NAME: &str = "agents.json";

/// Agent 生命周期追踪状态文件 `~/.askhuman/agents.json`（daemon 持久化、重启复核用）。
pub fn agents_file() -> PathBuf {
    config_dir().join(AGENTS_FILE_NAME)
}

/// iOS channel state `~/.askhuman/ios` (pairings, idempotency journal, staged uploads).
/// Every other instance gets its own through its pinned target's home.
pub fn ios_dir() -> PathBuf {
    config_dir().join("ios")
}

/// 杂项运行时状态目录 `~/.askhuman/state`（daemon 跨重启保留的小状态）。
pub fn state_dir() -> PathBuf {
    config_dir().join("state")
}

/// 「IM 会话期自动激活」当前活跃槽持久化文件 `~/.askhuman/state/auto-channel.json`。
/// 跨 daemon 重启保留；仅由「用户在某渠道的入站消息」更新。
pub fn auto_channel_file() -> PathBuf {
    state_dir().join("auto-channel.json")
}

/// `/watch` 实时关注订阅持久化文件 `~/.askhuman/state/watch.json`（跨 daemon 重启恢复，
/// 恢复后继续编辑同一张卡，见 `docs/specs/im-watch.md`）。
pub fn watch_file() -> PathBuf {
    state_dir().join("watch.json")
}

/// Agent 插话待送达队列持久化文件 `~/.askhuman/state/interject.json`（跨 daemon 重启恢复；
/// 只在变更时写、启动读一次——hook 热路径零文件 IO，见 `docs/specs/agent-interject.md` D8）。
pub fn interject_file() -> PathBuf {
    state_dir().join("interject.json")
}

/// Away mode and per-session mute (`~/.askhuman/state/away.json`, `docs/specs/special-replies.md`).
/// The daemon is the only writer; hooks read it directly because they must not wait for the daemon.
pub fn away_file() -> PathBuf {
    state_dir().join("away.json")
}

/// Where the user left the away-mode capsule (`~/.askhuman/state/away-capsule.json`); a window
/// position, so it lives with the other small state rather than in the configuration.
pub fn away_capsule_file() -> PathBuf {
    state_dir().join("away-capsule.json")
}

/// Final-failure cards the user has not answered yet (`~/.askhuman/state/failure-cards.json`).
/// Written while a card is waiting and removed once it is answered, replaced or revoked, so a daemon
/// replacement can bring the card back (`docs/specs/agent-failure-inbox.md` §5.1).
pub fn failure_cards_file() -> PathBuf {
    state_dir().join("failure-cards.json")
}

/// `/msg` 一次性输入卡的最小恢复账本。只保存卡片定位与目标会话，不保存用户输入内容。
pub fn msg_compose_file() -> PathBuf {
    state_dir().join("msg-compose.json")
}

/// File name of [`session_titles_file`], shared with the file-system watcher.
pub const SESSION_TITLES_FILE_NAME: &str = "session-titles.json";

/// Explicit per-session titles set via `AskHuman agents title`, overriding native titles across
/// daemon restarts and auxiliary windows (bounded by count and TTL).
pub fn session_titles_file() -> PathBuf {
    state_dir().join(SESSION_TITLES_FILE_NAME)
}

/// The file name of [`session_marks_file`], for the watcher that filters directory events by name.
pub const SESSION_MARKS_FILE_NAME: &str = "session-marks.json";

/// Marks the person puts on sessions (a glyph, a colour and a short label), kept by the daemon and
/// read by every GUI host.
pub fn session_marks_file() -> PathBuf {
    state_dir().join(SESSION_MARKS_FILE_NAME)
}

/// Titles waiting for an Agent to take them up itself (Claude Code applies one when the next
/// prompt is submitted), one small file per session.
pub fn native_title_outbox_dir() -> PathBuf {
    state_dir().join("native-title-outbox")
}

/// Per-session title history: one JSON event per change of a session's effective title, so a
/// session can be found by any name it ever had (`docs/specs/session-title-sync.md` §6).
pub fn session_title_history_file() -> PathBuf {
    state_dir().join("session-title-history.jsonl")
}

/// Cross-process lock held while the title history is appended to, compacted or cleared.
pub fn session_title_history_lock() -> PathBuf {
    state_dir().join("session-title-history.lock")
}

/// Workspaces discovered from recent local Agent sessions and user curation.
pub fn agent_workspaces_file() -> PathBuf {
    config_dir().join("agent-workspaces.json")
}

/// Cross-process lock for workspace discovery and curation.
pub fn agent_workspaces_lock() -> PathBuf {
    config_dir().join("agent-workspaces.lock")
}

/// Private, one-time launch records consumed by `AskHuman __agent-launch`.
pub fn agent_launch_dir() -> PathBuf {
    state_dir().join("agent-launches")
}

pub fn agent_launch_ctrl_tokens_path() -> PathBuf {
    state_dir().join("agent-launch-ctrl-tokens.json")
}

/// Keep launch sockets under macOS's 104-byte sun_path limit even for long instance homes.
#[cfg(unix)]
pub fn agent_launch_ctrl_runtime_dir() -> PathBuf {
    let state = crate::integrations::agent_rules::physical_root(state_dir());
    let digest = format!("{:x}", Sha256::digest(state.as_os_str().as_encoded_bytes()));
    PathBuf::from(format!("/tmp/ah-lc-{}", &digest[..8]))
}

#[cfg(unix)]
pub fn agent_launch_ctrl_socket_path(launch_id: &str) -> PathBuf {
    let digest = format!("{:x}", Sha256::digest(launch_id.as_bytes()));
    agent_launch_ctrl_runtime_dir().join(format!("{}.sock", &digest[..12]))
}

/// Extra agent config directory registry (`~/.askhuman/agent-profiles.json`).
pub fn agent_profiles_file() -> PathBuf {
    config_dir().join("agent-profiles.json")
}

pub fn silent_session_marker_dir() -> PathBuf {
    state_dir().join("silent-sessions")
}

/// Cached external-host thread delegation lookups (`~/.askhuman/state/host-threads`).
pub fn host_threads_cache_dir() -> PathBuf {
    state_dir().join("host-threads")
}

/// Session-keyed delegated child session markers (`~/.askhuman/state/host-delegated`).
pub fn host_delegated_marker_dir() -> PathBuf {
    state_dir().join("host-delegated")
}

thread_local! {
    static AGENT_ROOT_OVERRIDE: std::cell::RefCell<Option<(crate::agents::AgentKind, PathBuf)>> =
        const { std::cell::RefCell::new(None) };
}

struct AgentRootGuard {
    previous: Option<(crate::agents::AgentKind, PathBuf)>,
}

impl Drop for AgentRootGuard {
    fn drop(&mut self) {
        AGENT_ROOT_OVERRIDE.with(|slot| {
            *slot.borrow_mut() = self.previous.take();
        });
    }
}

/// Temporarily redirect `kind`'s configuration root on the current thread to `root` (canonicalized
/// via physical root). Strictly subordinate to `development::session::directory_for(kind)`, so
/// isolated Dev test profiles can never be redirected.
pub(crate) fn with_agent_root<T>(
    kind: crate::agents::AgentKind,
    root: &Path,
    f: impl FnOnce() -> T,
) -> T {
    let resolved = crate::integrations::agent_rules::physical_root(root.to_path_buf());
    let previous = AGENT_ROOT_OVERRIDE.with(|slot| slot.borrow_mut().replace((kind, resolved)));
    let _guard = AgentRootGuard { previous };
    f()
}

/// Active thread-local extra-profile root override for `kind`, if any (and not overridden by a
/// Dev test profile).
pub(crate) fn active_agent_root(kind: crate::agents::AgentKind) -> Option<PathBuf> {
    if crate::development::session::directory_for(kind).is_some() {
        return None;
    }
    AGENT_ROOT_OVERRIDE.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|(active_kind, _)| *active_kind == kind)
            .map(|(_, path)| path.clone())
    })
}

/// GUI 宿主进程的 IPC socket `~/.askhuman/gui-host.sock`（与 daemon socket 解耦，
/// 使 daemon 未运行时也能打开设置/历史窗口，spec D13）。
#[cfg(unix)]
pub fn gui_host_sock() -> PathBuf {
    config_dir().join("gui-host.sock")
}

/// GUI 宿主进程的跨平台单实例锁 `~/.askhuman/gui-host.lock`。
pub fn gui_host_lock() -> PathBuf {
    config_dir().join("gui-host.lock")
}

/// Cursor 目录 `~/.cursor`。
pub fn cursor_dir() -> PathBuf {
    crate::development::session::directory_for(crate::agents::AgentKind::Cursor)
        .or_else(|| active_agent_root(crate::agents::AgentKind::Cursor))
        .unwrap_or_else(|| integration_home().join(".cursor"))
}

/// `~/.cursor/hooks.json`。
pub fn cursor_hooks_json() -> PathBuf {
    cursor_dir().join("hooks.json")
}

/// AskHuman-owned Cursor timeout hook (`.sh` on Unix, `.ps1` on Windows).
pub fn cursor_hook_script() -> PathBuf {
    cursor_dir().join("hooks").join(if cfg!(windows) {
        "askhuman-timeout.ps1"
    } else {
        "askhuman-timeout.sh"
    })
}

/// 旧版 hook 脚本 `~/.cursor/hooks/humaninloop-timeout.sh`（仅用于向后兼容清理）。
pub fn legacy_cursor_hook_script() -> PathBuf {
    cursor_dir().join("hooks").join("humaninloop-timeout.sh")
}

/// Cursor 全局规则目录 `~/.cursor/rules`（用户级，跨项目，文件为 `*.mdc`）。
pub fn cursor_rules_dir() -> PathBuf {
    cursor_dir().join("rules")
}

/// 本应用独占的 Cursor 全局规则文件 `~/.cursor/rules/askhuman.mdc`。
pub fn cursor_rule_file() -> PathBuf {
    cursor_rules_dir().join("askhuman.mdc")
}

/// Cursor 用户级 MCP 配置文件 `~/.cursor/mcp.json`（与 hooks.json 不同文件）。
pub fn cursor_mcp_json() -> PathBuf {
    cursor_dir().join("mcp.json")
}

/// Per-session managed background job directory under `state_dir` (`<state>/cursor-bg`).
pub fn cursor_bg_dir_in(state_dir: &Path) -> PathBuf {
    state_dir.join("cursor-bg")
}

/// Per-session user-ended markers for Cursor under `state_dir` (`<state>/cursor-ended`).
pub fn cursor_ended_dir_in(state_dir: &Path) -> PathBuf {
    state_dir.join("cursor-ended")
}

fn sorted_matching_subdirs(dir: &Path, prefix: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut matches: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if !name.starts_with(prefix) {
                return None;
            }
            let path = entry.path();
            path.is_dir().then_some((name, path))
        })
        .collect();
    matches.sort_by(|a, b| a.0.cmp(&b.0));
    matches.into_iter().map(|(_, path)| path).collect()
}

fn backend_dir_has_daemon_storage(backend: &Path) -> bool {
    backend.join("sessions").is_dir()
        || backend.join("data.sqlite").is_file()
        || backend.join("daemon.sock").exists()
        || backend.join("daemon.pid").is_file()
        || backend.join("molten-daemon.pid").is_file()
}

fn expand_agent_host_backend_roots(top_roots: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for root in top_roots {
        if !out.contains(&root) {
            out.push(root.clone());
        }
        let backends_dir = root.join("backends");
        if backends_dir.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&backends_dir) {
                let mut backends: Vec<(String, PathBuf)> = entries
                    .flatten()
                    .filter_map(|entry| {
                        let path = entry.path();
                        (path.is_dir() && backend_dir_has_daemon_storage(&path))
                            .then(|| (entry.file_name().to_string_lossy().into_owned(), path))
                    })
                    .collect();
                backends.sort_by(|a, b| a.0.cmp(&b.0));
                for (_, backend) in backends {
                    if !out.contains(&backend) {
                        out.push(backend);
                    }
                }
            }
        }
    }
    out
}

/// Discover existing Cursor 3.33+ (`agent-host-daemon`) data roots below `home_dir`.
/// Exact canonical names precede suffixed variants, each followed by any custom/enterprise
/// `<root>/backends/<hash>` daemon storage roots sorted deterministically.
pub fn cursor_agent_host_dirs_in(home_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let grok_dir = home_dir.join(".grok");
    let primary_grok = grok_dir.join("agent-host-daemon");
    if primary_grok.is_dir() {
        dirs.push(primary_grok);
    }
    dirs.extend(sorted_matching_subdirs(&grok_dir, "agent-host-daemon-"));

    for exact in [".cursor-agents", ".molten-glass"] {
        let exact_dir = home_dir.join(exact);
        if exact_dir.is_dir() {
            dirs.push(exact_dir);
        }
        let prefix = format!("{exact}-");
        dirs.extend(sorted_matching_subdirs(home_dir, &prefix));
    }
    expand_agent_host_backend_roots(dirs)
}

/// Discover active Cursor 3.33+ (`agent-host-daemon`) data roots while respecting test and
/// extra-profile isolation.
pub fn cursor_agent_host_dirs() -> Vec<PathBuf> {
    if let Some(dir) = crate::development::session::directory_for(crate::agents::AgentKind::Cursor)
    {
        let candidate = dir.join("agent-host-daemon");
        return expand_agent_host_backend_roots(
            candidate
                .is_dir()
                .then_some(candidate)
                .into_iter()
                .collect(),
        );
    }
    if crate::development::session::requires_test_profile() {
        return Vec::new();
    }
    if let Some(dir) = active_agent_root(crate::agents::AgentKind::Cursor) {
        let candidate = dir.join("agent-host-daemon");
        return expand_agent_host_backend_roots(
            candidate
                .is_dir()
                .then_some(candidate)
                .into_iter()
                .collect(),
        );
    }
    cursor_agent_host_dirs_in(&integration_home())
}

fn collect_agent_host_projects_dirs(roots: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for root in roots {
        let direct = root.join("projects");
        if direct.is_dir() && !out.contains(&direct) {
            out.push(direct);
        }
        let backends_dir = root.join("backends");
        if backends_dir.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&backends_dir) {
                let mut backends: Vec<(String, PathBuf)> = entries
                    .flatten()
                    .filter_map(|entry| {
                        let path = entry.path();
                        path.is_dir()
                            .then(|| (entry.file_name().to_string_lossy().into_owned(), path))
                    })
                    .collect();
                backends.sort_by(|a, b| a.0.cmp(&b.0));
                for (_, backend) in backends {
                    let projects = backend.join("projects");
                    if projects.is_dir() && !out.contains(&projects) {
                        out.push(projects);
                    }
                }
            }
        }
    }
    out
}

/// Discover `projects/` directories below `agent-host-daemon` roots in `home_dir`, including both
/// `<root>/projects` and `<root>/backends/<backend>/projects`.
#[cfg(test)]
pub fn cursor_agent_host_projects_dirs_in(home_dir: &Path) -> Vec<PathBuf> {
    collect_agent_host_projects_dirs(cursor_agent_host_dirs_in(home_dir))
}

/// Discover `projects/` directories across active `agent-host-daemon` roots, respecting
/// test/profile isolation.
pub fn cursor_agent_host_projects_dirs() -> Vec<PathBuf> {
    collect_agent_host_projects_dirs(cursor_agent_host_dirs())
}

fn cursor_molten_dir_for_account_home(account_home: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        account_home.join("Library/Application Support/Cursor/molten")
    }
    #[cfg(windows)]
    {
        account_home.join("AppData/Roaming/Cursor/molten")
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        account_home.join(".config/Cursor/molten")
    }
}

/// Cursor 3.33+ Molten desktop shell directory (`<config_dir>/Cursor/molten`), respecting
/// test/profile/fixture isolation.
pub fn cursor_molten_dir() -> Option<PathBuf> {
    if let Some(dir) = crate::development::session::directory_for(crate::agents::AgentKind::Cursor)
    {
        let candidate = dir.join("molten");
        return candidate.is_dir().then_some(candidate);
    }
    if crate::development::session::requires_test_profile() {
        return None;
    }
    if let Some(dir) = active_agent_root(crate::agents::AgentKind::Cursor) {
        let candidate = dir.join("molten");
        return candidate.is_dir().then_some(candidate);
    }
    if let Some(fixture) = crate::development::routing::fixture().ok().flatten() {
        let candidate = cursor_molten_dir_for_account_home(&fixture.account_home);
        return candidate.is_dir().then_some(candidate);
    }
    dirs::config_dir().map(|d| d.join("Cursor").join("molten"))
}

/// Claude Code 配置目录 `~/.claude`。
pub fn claude_dir() -> PathBuf {
    crate::development::session::directory_for(crate::agents::AgentKind::Claude)
        .or_else(|| active_agent_root(crate::agents::AgentKind::Claude))
        .unwrap_or_else(|| integration_home().join(".claude"))
}

/// Claude Code 全局 memory 文件 `~/.claude/CLAUDE.md`（用户级，跨项目）。
pub fn claude_md() -> PathBuf {
    claude_dir().join("CLAUDE.md")
}

/// Claude Code 用户级设置文件 `~/.claude/settings.json`（hooks / env 等都写在此）。
pub fn claude_settings_json() -> PathBuf {
    claude_dir().join("settings.json")
}

/// Claude Code 用户级主配置文件 `~/.claude.json`（top-level `mcpServers` 写于此；
/// 文件通常很大、含大量项目历史，必须最小化编辑、绝不整写）。
/// Under custom `CLAUDE_CONFIG_DIR`, Claude Code reads `<CLAUDE_CONFIG_DIR>/.claude.json`.
pub fn claude_json() -> PathBuf {
    crate::development::session::directory_for(crate::agents::AgentKind::Claude)
        .or_else(|| active_agent_root(crate::agents::AgentKind::Claude))
        .map(|path| path.join(".claude.json"))
        .unwrap_or_else(|| integration_home().join(".claude.json"))
}

/// AskHuman-owned Claude Code timeout hook (`.sh` on Unix, `.ps1` on Windows).
pub fn claude_hook_script() -> PathBuf {
    claude_dir().join("hooks").join(if cfg!(windows) {
        "askhuman-timeout.ps1"
    } else {
        "askhuman-timeout.sh"
    })
}

/// Codex 配置目录 `~/.codex`。
pub fn codex_dir() -> PathBuf {
    crate::development::session::directory_for(crate::agents::AgentKind::Codex)
        .or_else(|| active_agent_root(crate::agents::AgentKind::Codex))
        .unwrap_or_else(|| integration_home().join(".codex"))
}

/// Codex 全局指令文件 `~/.codex/AGENTS.md`（用户级，跨项目）。
pub fn codex_agents_md() -> PathBuf {
    codex_dir().join("AGENTS.md")
}

/// Codex 用户级配置文件 `~/.codex/config.toml`（生命周期 hook 的信任 `[hooks.state]` 写于此）。
pub fn codex_config_toml() -> PathBuf {
    codex_dir().join("config.toml")
}

/// Codex 用户级 hook 定义文件 `~/.codex/hooks.json`（生命周期 hook 写于此；信任键以其绝对路径为前缀）。
pub fn codex_hooks_json() -> PathBuf {
    codex_dir().join("hooks.json")
}

/// Grok 配置目录 `~/.grok`。
pub fn grok_dir() -> PathBuf {
    crate::development::session::directory_for(crate::agents::AgentKind::Grok)
        .or_else(|| active_agent_root(crate::agents::AgentKind::Grok))
        .unwrap_or_else(|| integration_home().join(".grok"))
}

/// Grok 用户级配置文件 `~/.grok/config.toml`（`[mcp_servers.askhuman]` 写于此）。
pub fn grok_config_toml() -> PathBuf {
    grok_dir().join("config.toml")
}

pub fn grok_trusted_folders_toml() -> PathBuf {
    grok_dir().join("trusted_folders.toml")
}

/// 本应用独占的 Grok skill 目录 `~/.grok/skills/interaction-protocol`。
pub fn grok_skill_dir() -> PathBuf {
    grok_dir().join("skills").join("interaction-protocol")
}

/// 本应用独占的 Grok skill 文件 `~/.grok/skills/interaction-protocol/SKILL.md`（必读交互协议载体）。
pub fn grok_skill_md() -> PathBuf {
    grok_skill_dir().join("SKILL.md")
}

/// Grok 用户级 hook 目录 `~/.grok/hooks`（全局 hook 恒受信任，无需 trust 哈希）。
pub fn grok_hooks_dir() -> PathBuf {
    grok_dir().join("hooks")
}

/// 本应用独占的 Grok 生命周期 hook 定义文件 `~/.grok/hooks/askhuman-lifecycle.json`。
pub fn grok_hooks_json() -> PathBuf {
    grok_hooks_dir().join("askhuman-lifecycle.json")
}

/// Grok 会话目录 `~/.grok/sessions`（子目录为 URL 编码的 cwd，再下一层为 `<session_id>/`）。
pub fn grok_sessions_dir() -> PathBuf {
    grok_dir().join("sessions")
}

/// Pi coding-agent user directory `~/.pi/agent`.
pub fn pi_agent_dir() -> PathBuf {
    crate::development::session::directory_for(crate::agents::AgentKind::Pi)
        .or_else(|| active_agent_root(crate::agents::AgentKind::Pi))
        .unwrap_or_else(|| integration_home().join(".pi").join("agent"))
}

pub fn pi_trust_json() -> PathBuf {
    pi_agent_dir().join("trust.json")
}

pub fn pi_settings_json() -> PathBuf {
    pi_agent_dir().join("settings.json")
}

/// Pi global instructions file `~/.pi/agent/AGENTS.md`.
pub fn pi_agents_md() -> PathBuf {
    pi_agent_dir().join("AGENTS.md")
}

/// AskHuman-owned Pi extension directory.
pub fn pi_extension_dir() -> PathBuf {
    pi_agent_dir().join("extensions").join("askhuman")
}

/// AskHuman-owned Pi extension entry point.
pub fn pi_extension_file() -> PathBuf {
    pi_extension_dir().join("index.ts")
}

/// Pi's default session root. Custom session directories are reported by the extension at runtime.
pub fn pi_sessions_dir() -> PathBuf {
    pi_agent_dir().join("sessions")
}

/// DeepSeek Harness home: `~/.dsh`, or the directory of the extra config profile being worked on
/// (what `$DSH_HOME` names for a host that runs elsewhere). The environment variable itself is not
/// read, like `CODEX_HOME` and the other homes.
pub fn dsh_dir() -> PathBuf {
    crate::development::session::directory_for(crate::agents::AgentKind::Dsh)
        .or_else(|| active_agent_root(crate::agents::AgentKind::Dsh))
        .unwrap_or_else(|| integration_home().join(".dsh"))
}

/// DeepSeek Harness global instructions file `$DSH_HOME/AGENTS.md`.
pub fn dsh_agents_md() -> PathBuf {
    dsh_dir().join("AGENTS.md")
}

/// The machine-local Cordis patch file `$DSH_HOME/cordis.patch.yml` shared by every profile; the
/// AskHuman rows live in a marked block of it.
pub fn dsh_patch_file() -> PathBuf {
    dsh_dir().join("cordis.patch.yml")
}

/// AskHuman-owned directory below a DeepSeek Harness home.
pub fn dsh_plugin_dir() -> PathBuf {
    dsh_dir().join("askhuman")
}

/// AskHuman-owned Cordis plugin module, referenced by absolute path from the patch block.
pub fn dsh_plugin_file() -> PathBuf {
    dsh_plugin_dir().join("plugin.mjs")
}

/// Normalized DeepSeek Harness conversation logs written by the plugin and read by the daemon
/// (`~/.askhuman/state/dsh/transcripts/<session_id>.jsonl`).
pub fn dsh_transcripts_dir() -> PathBuf {
    state_dir().join("dsh").join("transcripts")
}

/// The DeepSeek Harness hosts connected to the daemon, as the daemon last published them for the
/// processes that cannot ask it (`~/.askhuman/state/dsh/hosts.json`).
pub fn dsh_hosts_file() -> PathBuf {
    state_dir().join("dsh").join("hosts.json")
}

/// Tasks waiting for the host AskHuman is starting for them, one private file per launch
/// (`~/.askhuman/state/dsh/launches/<launch id>.json`).
pub fn dsh_launches_dir() -> PathBuf {
    state_dir().join("dsh").join("launches")
}

/// The standalone Antigravity rule file of the earlier design, below an explicit home directory.
/// The plugin replaced it; only the migration cleanup still looks at it.
pub fn antigravity_rule_file_in(home_dir: &Path) -> PathBuf {
    home_dir.join(".gemini/config/rules/askhuman-antigravity.md")
}

pub fn antigravity_cli_settings_json() -> PathBuf {
    crate::development::session::directory_for(crate::agents::AgentKind::Antigravity)
        .or_else(|| active_agent_root(crate::agents::AgentKind::Antigravity))
        .unwrap_or_else(|| integration_home().join(".gemini"))
        .join("antigravity-cli")
        .join("settings.json")
}

/// Global MCP configuration for Google Antigravity.
pub fn antigravity_mcp_config_json() -> PathBuf {
    antigravity_mcp_config_json_in_root(&integration_home().join(".gemini"))
}

/// Global MCP configuration below an explicit Gemini root (`~/.gemini` or an extra `GEMINI_HOME`).
pub fn antigravity_mcp_config_json_in_root(gemini_root: &Path) -> PathBuf {
    gemini_root.join("config").join("mcp_config.json")
}

/// Antigravity's per-user configuration directory below an explicit home directory. The App and
/// `agy` read the same one.
pub fn antigravity_config_dir_in(home_dir: &Path) -> PathBuf {
    home_dir.join(".gemini/config")
}

/// The directories in which the App (`antigravity`), `agy` (`antigravity-cli`), and ACP servers
/// (`antigravity-acp`) keep their conversations under one Gemini root, one subdirectory per
/// conversation id.
pub fn antigravity_brain_dirs_in_root(gemini_root: &Path) -> [PathBuf; 3] {
    ["antigravity", "antigravity-cli", "antigravity-acp"]
        .map(|surface| gemini_root.join(surface).join("brain"))
}

/// The summary databases below one Gemini root (`antigravity`, `antigravity-cli`,
/// `antigravity-acp`).
pub fn antigravity_summary_dbs_in_root(gemini_root: &Path) -> [PathBuf; 3] {
    ["antigravity", "antigravity-cli", "antigravity-acp"]
        .map(|surface| gemini_root.join(surface).join("conversation_summaries.db"))
}

/// The files in which the App (`antigravity`) and `agy` (`antigravity-cli`) summarize their
/// conversations, one row each. A private format: only read, and only to seed a list.
pub fn antigravity_summary_dbs_in(home_dir: &Path) -> [PathBuf; 2] {
    ["antigravity", "antigravity-cli"].map(|surface| {
        home_dir
            .join(".gemini")
            .join(surface)
            .join("conversation_summaries.db")
    })
}

/// The directory of the AskHuman plugin below an explicit home directory.
pub fn antigravity_plugin_dir_in(home_dir: &Path) -> PathBuf {
    antigravity_config_dir_in(home_dir).join("plugins/askhuman")
}

/// The interaction rules the AskHuman plugin carries.
pub fn antigravity_plugin_rules_file() -> PathBuf {
    antigravity_plugin_dir_in(&integration_home()).join("rules/AGENTS.md")
}

/// This instance's ownership record of the AskHuman plugin, below its configuration directory.
pub fn antigravity_plugin_ledger_in(config_dir: &Path) -> PathBuf {
    config_dir.join("antigravity-plugin.json")
}

/// Ownership record for an extra Antigravity profile's plugin, keyed by stable profile ID.
pub fn antigravity_extra_plugin_ledger_in(config_dir: &Path, profile_id: &str) -> PathBuf {
    config_dir
        .join("antigravity-plugin-profiles")
        .join(format!("{profile_id}.json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::development::testkit;

    #[test]
    fn config_dir_follows_the_pinned_target() {
        let _lock = testkit::process_env_lock();
        let custom = tempfile::tempdir().unwrap();
        let _pinned = testkit::pin_isolated_target(custom.path());
        assert_eq!(config_dir(), custom.path());
    }

    #[cfg(unix)]
    #[test]
    fn launch_control_sockets_stay_short_under_long_isolated_homes() {
        let _lock = testkit::process_env_lock();
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("x".repeat(120));
        std::fs::create_dir_all(home.join("state")).unwrap();
        let _pinned = testkit::pin_isolated_target(&home);
        assert_eq!(
            agent_launch_ctrl_tokens_path(),
            home.join("state/agent-launch-ctrl-tokens.json")
        );
        let id = "a".repeat(128);
        let socket = agent_launch_ctrl_socket_path(&id);
        assert!(socket.as_os_str().len() < 60);
        assert_eq!(socket.parent().unwrap(), agent_launch_ctrl_runtime_dir());
        assert_eq!(socket, agent_launch_ctrl_socket_path(&id));
        assert_ne!(socket, agent_launch_ctrl_socket_path(&format!("{id}b")));
    }

    #[cfg(unix)]
    #[test]
    fn launch_control_runtime_dir_follows_the_physical_state_dir() {
        let _lock = testkit::process_env_lock();
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("first");
        let second = root.path().join("second");
        let alias = root.path().join("alias");
        std::fs::create_dir_all(first.join("state")).unwrap();
        std::fs::create_dir_all(second.join("state")).unwrap();
        std::os::unix::fs::symlink(&first, &alias).unwrap();
        let runtime_dir = |home: &Path| {
            let _pinned = testkit::pin_isolated_target(home);
            agent_launch_ctrl_runtime_dir()
        };
        assert_ne!(runtime_dir(&first), runtime_dir(&second));
        assert_eq!(runtime_dir(&first), runtime_dir(&alias));
    }

    #[test]
    fn config_dir_without_a_pinned_target_is_the_account_root() {
        let _lock = testkit::process_env_lock();
        let _unpinned = testkit::unpin_target();
        assert_eq!(
            config_dir(),
            system_account_home().unwrap().join(".askhuman")
        );
    }

    #[test]
    fn dev_presets_dir_not_under_an_instance_home() {
        let _lock = testkit::process_env_lock();
        let instance = tempfile::tempdir().unwrap();
        let _pinned = testkit::pin_isolated_target(instance.path());
        assert_eq!(
            dev_presets_dir(),
            system_account_home()
                .unwrap()
                .join(".askhuman")
                .join("dev-presets")
        );
        assert_ne!(dev_presets_dir(), config_dir().join("dev-presets"));
    }

    #[test]
    fn cursor_agent_host_dirs_discovers_all_brand_roots_and_projects() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();

        let grok_main = h.join(".grok").join("agent-host-daemon");
        let grok_staging = h.join(".grok").join("agent-host-daemon-staging");
        let grok_alpha = h.join(".grok").join("agent-host-daemon-alpha");
        let cursor_agents = h.join(".cursor-agents");
        let molten_glass = h.join(".molten-glass");
        let molten_glass_beta = h.join(".molten-glass-beta");
        let not_a_dir = h.join(".grok").join("agent-host-daemon-file");

        for d in [
            &grok_main,
            &grok_staging,
            &grok_alpha,
            &cursor_agents,
            &molten_glass,
            &molten_glass_beta,
        ] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(&not_a_dir, b"file").unwrap();

        let discovered = cursor_agent_host_dirs_in(h);
        assert_eq!(
            discovered,
            vec![
                grok_main.clone(),
                grok_alpha,
                grok_staging,
                cursor_agents.clone(),
                molten_glass.clone(),
                molten_glass_beta,
            ]
        );

        let main_projects = grok_main.join("projects");
        let backend_projects = grok_main.join("backends").join("local").join("projects");
        let ca_backend_projects = cursor_agents
            .join("backends")
            .join("remote")
            .join("projects");
        std::fs::create_dir_all(&main_projects).unwrap();
        std::fs::create_dir_all(&backend_projects).unwrap();
        std::fs::create_dir_all(&ca_backend_projects).unwrap();

        let projects = cursor_agent_host_projects_dirs_in(h);
        assert_eq!(
            projects,
            vec![
                main_projects.clone(),
                backend_projects.clone(),
                ca_backend_projects.clone()
            ]
        );

        // Custom/enterprise `backendUrl` storage roots carrying `sessions` or `data.sqlite` are
        // discovered as full daemon roots without duplicating `projects/` entries.
        let enterprise_root = grok_main.join("backends").join("ent-hash");
        std::fs::create_dir_all(enterprise_root.join("sessions")).unwrap();
        std::fs::create_dir_all(enterprise_root.join("projects")).unwrap();
        let discovered_with_backend = cursor_agent_host_dirs_in(h);
        assert!(discovered_with_backend.contains(&enterprise_root));
        let projects_with_backend = cursor_agent_host_projects_dirs_in(h);
        assert_eq!(
            projects_with_backend
                .iter()
                .filter(|p| **p == enterprise_root.join("projects"))
                .count(),
            1
        );
    }

    #[test]
    fn cursor_agent_host_and_molten_helpers_respect_agent_root_override() {
        let root = tempfile::tempdir().unwrap();
        with_agent_root(crate::agents::AgentKind::Cursor, root.path(), || {
            assert!(cursor_agent_host_dirs().is_empty());
            assert_eq!(cursor_molten_dir(), None);

            let daemon = root.path().join("agent-host-daemon");
            let projects = daemon.join("backends").join("local").join("projects");
            let molten = root.path().join("molten");
            std::fs::create_dir_all(&projects).unwrap();
            std::fs::create_dir_all(&molten).unwrap();

            assert_eq!(cursor_agent_host_dirs().len(), 1);
            assert_eq!(cursor_agent_host_projects_dirs().len(), 1);
            assert!(cursor_molten_dir().is_some());
        });
    }
}
