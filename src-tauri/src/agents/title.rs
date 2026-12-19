//! 把 `session_id` 解析成「对话标题」，复刻各家恢复对话列表里显示的标题（FINDINGS / spec D10）。
//!
//! - Cursor: the IDE database name, then CLI chat metadata, then the first user message.
//! - Codex：`~/.codex/sessions/**/rollout-*-<sid>.jsonl` 首条**真实**用户消息（跳过注入块；
//!   paginated 会话读 `item_completed` `UserMessage`，legacy 读 `event_msg/user_message`）。
//! - Claude: the latest manual title, automatic title, or legacy summary; then the first user message.
//!
//! 全部 best-effort：文件可能不存在 / 正在写 / 巨大，任何失败都返回 `None`（窗口显示「未命名」）。
//! 读 jsonl 有行数与字节上限，避免拖慢 daemon。

use crate::paths;
use serde_json::Value;
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::{grok_title as grok_host, AgentKind};

/// 标题最大展示长度（字符）。
const MAX_TITLE_CHARS: usize = 80;
/// 扫描 jsonl 的行数上限。
const MAX_LINES: usize = 4000;
const MAX_NAME_TAIL_BYTES: u64 = 1024 * 1024;
/// How much of an Antigravity conversation log is read to find its first request.
const MAX_ANTIGRAVITY_HEAD_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PI_HEADER_BYTES: u64 = 64 * 1024;
const MAX_PI_SESSION_FILES: usize = 4096;

fn valid_session_id(session_id: &str) -> bool {
    !session_id.trim().is_empty()
        && !session_id.contains('/')
        && !session_id.contains('\\')
        && !session_id.contains('\0')
        && session_id != "."
        && session_id != ".."
}

// A bound test session may only resolve files inside its own native client profile.
fn development_title(kind: AgentKind, session_id: &str) -> Option<Option<String>> {
    if crate::development::session::for_native(kind, session_id).is_some() {
        let path = crate::development::session::transcript_for(kind, session_id);
        return Some(path.and_then(|path| {
            match kind {
                AgentKind::Codex => codex_user_message(&path).or_else(|| first_user_message(&path)),
                AgentKind::Claude => {
                    claude_session_name(&path).or_else(|| first_user_message(&path))
                }
                AgentKind::Grok => path
                    .parent()
                    .and_then(grok_session_name)
                    .or_else(|| grok_first_query(&path)),
                AgentKind::Pi => pi_session_name(&path)
                    .flatten()
                    .or_else(|| pi_first_user(&path)),
                _ => None,
            }
        }));
    }
    crate::development::session::requires_test_profile().then_some(None)
}

fn development_manual_title(kind: AgentKind, session_id: &str) -> Option<Option<String>> {
    if crate::development::session::for_native(kind, session_id).is_some() {
        let path = crate::development::session::transcript_for(kind, session_id);
        return Some(path.and_then(|path| match kind {
            AgentKind::Claude => claude_manual_title(&path),
            AgentKind::Grok => path.parent().and_then(grok_manual_title),
            AgentKind::Pi => pi_session_name(&path).flatten(),
            _ => None,
        }));
    }
    crate::development::session::requires_test_profile().then_some(None)
}

/// Read the native name used for last-writer-wins comparisons. For Codex this excludes
/// the initial prompt but can include a generated name.
pub(crate) fn manual_native_title(
    kind: AgentKind,
    session_id: &str,
    codex_config: &crate::codex_desktop::Config,
) -> Option<String> {
    if !valid_session_id(session_id) {
        return None;
    }
    if let Some(title) = development_manual_title(kind, session_id) {
        return title
            .as_deref()
            .and_then(super::session_titles::normalize_native);
    }
    let raw = match kind {
        AgentKind::Codex => crate::codex_desktop::session_manual_title(codex_config, session_id),
        AgentKind::Claude => claude_session_file(session_id).and_then(|p| claude_manual_title(&p)),
        AgentKind::Grok => grok_manual_before_update(session_id).ok().flatten(),
        AgentKind::Pi => pi_session_file(session_id)
            .and_then(|p| pi_session_name(&p))
            .flatten(),
        AgentKind::Cursor => cursor_session_name(session_id),
        AgentKind::Dsh => dsh_session_file(session_id).and_then(|p| claude_manual_title(&p)),
        AgentKind::Antigravity => None,
    }?;
    super::session_titles::normalize_native(&raw)
}

/// The name the Agent shows for a session right before a title is written over it: what a title
/// is measured against to tell the person's rename in the Agent from a title set from here. An
/// error means the Agent's files could not be read, which is not the same as "no name".
pub(crate) fn name_before_update(
    kind: AgentKind,
    session_id: &str,
    codex_config: &crate::codex_desktop::Config,
) -> std::io::Result<Option<String>> {
    match kind {
        AgentKind::Claude => claude_title_before_update(session_id, None),
        AgentKind::Pi => pi_title_before_update(session_id),
        AgentKind::Grok => grok_manual_before_update(session_id),
        _ => Ok(manual_native_title(kind, session_id, codex_config)),
    }
}

/// Which source decided the title a resolution returned. The title history files a change under
/// the kind of party that made it (`docs/specs/session-title-sync.md` §6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TitleTier {
    /// Set with `AskHuman agents title`.
    ExplicitAgent,
    /// A rename the user made in the Agent itself, which wins over an explicit title set before it.
    ManualNative,
    /// The name the Agent saved for the session, whoever chose it.
    NativeSaved,
    /// Carried over from an earlier read because the Agent's files gave nothing.
    Cached,
    /// The session's first request, shown while it has no name of its own.
    FirstPrompt,
    /// A fixture of a development profile.
    Dev,
}

/// A resolved title together with the tier that produced it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TieredTitle {
    pub title: String,
    pub tier: TitleTier,
}

/// How a name an Agent saved for a session came about, as far as the Agent's own files tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SavedTitleOrigin {
    /// Desktop saves its generated first name and subsequent renames in the same column.
    CodexName,
    /// The user renamed the session.
    Manual,
    /// The Agent (or its summarizer) named the session.
    Automatic,
    /// The Agent copied the first request in as the name; not a title worth recording.
    FirstPrompt,
}

/// Classify a saved name that has just been read. `title` is the name as the history keeps it
/// (collapsed and clipped by [`clean_title`]).
///
/// Cursor keeps one name field for automatic and manual names, so its names count as automatic.
/// Codex stores the first request as the thread title until the session is renamed.
pub(crate) fn saved_title_origin(
    kind: AgentKind,
    session_id: &str,
    title: &str,
    codex_config: &crate::codex_desktop::Config,
) -> SavedTitleOrigin {
    if kind != AgentKind::Cursor {
        if let Some(manual) = manual_native_title(kind, session_id, codex_config) {
            if clean_title(&manual) == title {
                return if kind == AgentKind::Codex {
                    SavedTitleOrigin::CodexName
                } else {
                    SavedTitleOrigin::Manual
                };
            }
        }
    }
    if kind == AgentKind::Codex && codex_title_is_first_request(session_id, title) {
        return SavedTitleOrigin::FirstPrompt;
    }
    SavedTitleOrigin::Automatic
}

fn codex_first_request(session_id: &str) -> Option<String> {
    let file = transcript_path(AgentKind::Codex, session_id)?;
    // Prefer `event_msg{payload.type=="user_message"}` over injected prompt wrappers, then fall
    // back to the first real user message in `response_item`.
    codex_user_message(&file).or_else(|| first_user_message(&file))
}

/// Whether `title` is (the start of) the first request of the Codex session: what Codex files as
/// the thread title before anyone names it.
fn codex_title_is_first_request(session_id: &str, title: &str) -> bool {
    let Some(first) = codex_first_request(session_id) else {
        return false;
    };
    let first = first.split_whitespace().collect::<Vec<_>>().join(" ");
    // A clipped first request ends in an ellipsis, or in dots where the Agent clipped it.
    let stem = title.trim_end_matches(['…', '.']).trim_end();
    !stem.is_empty() && first.starts_with(stem)
}

/// Resolve an active explicit title for `(kind, session_id)`, yielding to a later native manual
/// rename if the native manual title changed since the explicit title's baseline snapshot.
pub(crate) fn effective_explicit_or_manual(
    kind: AgentKind,
    session_id: &str,
    codex_config: &crate::codex_desktop::Config,
) -> Option<String> {
    effective_explicit_or_manual_tiered(kind, session_id, codex_config)
        .map(|resolved| resolved.title)
}

/// [`effective_explicit_or_manual`] that also says which of the two decided.
pub(crate) fn effective_explicit_or_manual_tiered(
    kind: AgentKind,
    session_id: &str,
    codex_config: &crate::codex_desktop::Config,
) -> Option<TieredTitle> {
    if !valid_session_id(session_id)
        || !crate::development::session::native_binding_allowed(kind, session_id)
    {
        return None;
    }
    if kind == AgentKind::Antigravity {
        if let Some(title) = super::session_titles::antigravity_manual_title(session_id) {
            return Some(TieredTitle {
                title,
                tier: TitleTier::ManualNative,
            });
        }
    }
    let entry = super::session_titles::get_entry(kind, session_id)?;
    let manual = manual_native_title(kind, session_id, codex_config);
    if let Some(superseded) = super::session_titles::manual_title_supersedes(
        kind,
        &entry.title,
        entry.baseline_native_title.as_deref(),
        manual.as_deref(),
    ) {
        return Some(TieredTitle {
            title: superseded,
            tier: TitleTier::ManualNative,
        });
    }
    Some(TieredTitle {
        title: entry.title,
        tier: TitleTier::ExplicitAgent,
    })
}

/// Resolve the display title for `(kind, session_id)` using an explicit `codex_desktop` config.
/// Used by GUI Host and history recording where `codex_desktop::shared().config` may not be
/// initialized from `config.json`.
pub(crate) fn resolve_title_with_codex_config(
    kind: AgentKind,
    session_id: &str,
    codex_config: &crate::codex_desktop::Config,
) -> Option<String> {
    if !valid_session_id(session_id) {
        return None;
    }
    if let Some(title) = effective_explicit_or_manual(kind, session_id, codex_config) {
        return Some(clean_title(&title));
    }
    resolve_title_after_explicit(kind, session_id, || {
        crate::codex_desktop::session_title(codex_config, session_id)
    })
}

/// Resolve a validated session after the explicit-title lookup. A batch supplies its open
/// thread database here so a missing row goes straight to the first request in the rollout.
pub(crate) fn resolve_title_after_explicit(
    kind: AgentKind,
    session_id: &str,
    codex_thread_title: impl FnOnce() -> Option<String>,
) -> Option<String> {
    if let Some(title) = development_title(kind, session_id) {
        return title.map(|s| clean_title(&s));
    }
    let raw = match kind {
        AgentKind::Cursor => cursor_title(session_id),
        AgentKind::Codex => codex_thread_title().or_else(|| codex_first_request(session_id)),
        AgentKind::Claude => claude_title(session_id),
        AgentKind::Grok => grok_title(session_id),
        AgentKind::Pi => pi_title(session_id),
        AgentKind::Dsh => dsh_title(session_id),
        AgentKind::Antigravity => antigravity_title(session_id),
    }?;
    Some(clean_title(&raw))
}

/// Resolve the display title for `(kind, session_id)`. Returns `None` if unavailable.
pub fn resolve_title(kind: AgentKind, session_id: &str) -> Option<String> {
    if !valid_session_id(session_id) {
        return None;
    }
    let codex_config = crate::codex_desktop::shared()
        .config
        .lock()
        .unwrap()
        .clone();
    resolve_title_with_codex_config(kind, session_id, &codex_config)
}

/// Refresh native names once per popup presentation, retaining cached titles if metadata is absent.
pub(crate) fn resolve_popup_title(
    kind: AgentKind,
    session_id: &str,
    cached: Option<String>,
    codex_config: &crate::codex_desktop::Config,
) -> Option<String> {
    resolve_popup_title_tiered(kind, session_id, cached, codex_config)
        .map(|resolved| resolved.title)
}

/// [`resolve_popup_title`] that also says which tier produced the title.
pub(crate) fn resolve_popup_title_tiered(
    kind: AgentKind,
    session_id: &str,
    cached: Option<String>,
    codex_config: &crate::codex_desktop::Config,
) -> Option<TieredTitle> {
    if !valid_session_id(session_id) {
        return None;
    }
    if let Some(resolved) = effective_explicit_or_manual_tiered(kind, session_id, codex_config) {
        return Some(resolved);
    }
    if let Some(title) = development_title(kind, session_id) {
        return title.or(cached).map(|title| TieredTitle {
            title,
            tier: TitleTier::Dev,
        });
    }
    let saved = match kind {
        AgentKind::Cursor => cursor_session_name(session_id).map(Some),
        AgentKind::Codex => crate::codex_desktop::session_title(codex_config, session_id).map(Some),
        AgentKind::Claude => claude_session_file(session_id)
            .and_then(|path| claude_session_name(&path))
            .map(Some),
        AgentKind::Grok => grok_saved_title(session_id).map(Some),
        AgentKind::Pi => pi_session_file(session_id).and_then(|path| pi_session_name(&path)),
        AgentKind::Dsh => dsh_session_file(session_id)
            .and_then(|path| claude_session_name(&path))
            .map(Some),
        // A conversation has no name of its own; the fallback below uses its first request.
        AgentKind::Antigravity => None,
    };
    // Pi records an explicit empty name when the user clears it. Do not resurrect a cached name.
    let cached = if saved == Some(None) { None } else { cached };
    let (title, tier) = match saved.flatten() {
        Some(title) => (Some(title), TitleTier::NativeSaved),
        None => match cached.filter(|title| !title.trim().is_empty()) {
            Some(title) => (Some(title), TitleTier::Cached),
            None => (resolve_title(kind, session_id), TitleTier::FirstPrompt),
        },
    };
    title
        // The sidebar truncates visually; preserve the full saved name for its tooltip.
        .map(|title| title.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|title| !title.is_empty())
        .map(|title| TieredTitle { title, tier })
}

/// The title the registry keeps for the lists built from it (status window, tray, IM and phone
/// lists): the same native-name-first rule as [`resolve_popup_title_tiered`], clipped like
/// [`resolve_title`] so those surfaces keep their bounded titles.
pub(crate) fn resolve_list_title_tiered(
    kind: AgentKind,
    session_id: &str,
    cached: Option<String>,
    codex_config: &crate::codex_desktop::Config,
) -> Option<TieredTitle> {
    resolve_popup_title_tiered(kind, session_id, cached, codex_config).map(|resolved| TieredTitle {
        title: clean_title(&resolved.title),
        tier: resolved.tier,
    })
}

/// [`resolve_list_title_tiered`] without the tier, for tests of the title rules.
#[cfg(test)]
pub(crate) fn resolve_list_title(
    kind: AgentKind,
    session_id: &str,
    cached: Option<String>,
    codex_config: &crate::codex_desktop::Config,
) -> Option<String> {
    resolve_list_title_tiered(kind, session_id, cached, codex_config).map(|resolved| resolved.title)
}

pub(crate) fn clean_title(s: &str) -> String {
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() > MAX_TITLE_CHARS {
        let truncated: String = collapsed.chars().take(MAX_TITLE_CHARS).collect();
        format!("{}…", truncated.trim_end())
    } else {
        collapsed
    }
}

// ── Cursor ──

fn cursor_molten_index_title(molten_dir: &Path, session_id: &str) -> Option<String> {
    let db_path = molten_dir.join("molten-search-index.sqlite");
    if !db_path.is_file() {
        return None;
    }
    let conn = rusqlite::Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(std::time::Duration::from_millis(50));
    let title = conn
        .query_row(
            "SELECT title FROM sessions WHERE session_id = ?1 LIMIT 1",
            [session_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten()?;
    (!title.trim().is_empty()).then_some(title)
}

fn cursor_molten_meta_title_and_ts(session_id: &str) -> Option<(String, Option<u64>)> {
    let mut best: Option<(String, Option<u64>)> = None;
    for root in paths::cursor_agent_host_dirs() {
        let meta = root.join("sessions").join(session_id).join("meta.json");
        let Ok(file) = fs::File::open(&meta) else {
            continue;
        };
        let Ok(v) = serde_json::from_reader::<_, Value>(std::io::Read::take(file, 256 * 1024))
        else {
            continue;
        };
        let Some(title) = v
            .get("title")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
        else {
            continue;
        };
        let ts = v.get("updatedAtMs").and_then(Value::as_u64).or_else(|| {
            fs::metadata(&meta)
                .ok()?
                .modified()
                .ok()?
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .map(|d| d.as_millis() as u64)
        });
        match &best {
            Some((_, prev_ts)) if *prev_ts > ts => {}
            _ => best = Some((title, ts)),
        }
    }
    best
}

fn cursor_session_name_with_vscdb(
    session_id: &str,
    vscdb: Option<(String, Option<u64>)>,
) -> Option<String> {
    if !valid_session_id(session_id) {
        return None;
    }
    // Compare legacy Electron `state.vscdb` against Cursor 3.33+ Molten `sessions/<sid>/meta.json`
    // so sessions imported into Molten and later renamed reflect the newer Molten title instead of
    // a frozen pre-upgrade `state.vscdb` entry.
    let molten = cursor_molten_meta_title_and_ts(session_id);
    match (molten, vscdb) {
        (Some((m_title, m_ts)), Some((v_title, v_ts))) => {
            if v_ts.is_some() && m_ts.is_some() && v_ts > m_ts {
                return Some(v_title);
            }
            return Some(m_title);
        }
        (Some((m_title, _)), None) => return Some(m_title),
        (None, Some((v_title, _))) => return Some(v_title),
        (None, None) => {}
    }

    // 1) ~/.cursor/chats/*/<sid>/meta.json (and enabled extra Cursor profiles)
    let mut roots = vec![paths::cursor_dir()];
    roots.extend(crate::integrations::agent_profiles::enabled_roots(
        AgentKind::Cursor,
    ));
    for root in roots {
        let chats = root.join("chats");
        if let Ok(entries) = fs::read_dir(&chats) {
            for e in entries.flatten() {
                let meta = e.path().join(session_id).join("meta.json");
                if let Some(t) = read_json_field(&meta, "title") {
                    if !t.trim().is_empty() {
                        return Some(t);
                    }
                }
            }
        }
    }
    // 2) Cursor 3.33+ Molten search index fallback (read-only).
    if let Some(molten_dir) = paths::cursor_molten_dir() {
        if let Some(t) = cursor_molten_index_title(&molten_dir, session_id) {
            return Some(t);
        }
    }
    None
}

fn cursor_session_name(session_id: &str) -> Option<String> {
    if !valid_session_id(session_id) {
        return None;
    }
    let vscdb = super::cursor_vscdb::resolve_title(session_id).map(|title| {
        let ts = super::cursor_vscdb::session_metadata(session_id)
            .and_then(|meta| meta.get("lastUpdatedAt").and_then(Value::as_u64));
        (title, ts)
    });
    cursor_session_name_with_vscdb(session_id, vscdb)
}

fn cursor_title(session_id: &str) -> Option<String> {
    if let Some(title) = cursor_session_name(session_id) {
        return Some(title);
    }
    if let Some(path) = transcript_path(AgentKind::Cursor, session_id) {
        if let Some(t) = first_user_message(&path) {
            return Some(t);
        }
    }
    if let Some(t) = crate::cursor_desktop::molten_rpc::read_session_first_user_text(session_id) {
        return Some(t);
    }
    None
}

// ── Codex ──

/// Codex：扫描取首条真实用户消息。
///
/// Legacy rollout: `event_msg{payload.type=="user_message"}` 的 `message`。
/// Paginated rollout (0.147+): `event_msg/item_completed` `UserMessage` 的 content。
/// Codex 只为用户真实输入发出这些事件（注入的上下文走 response_item），故无需再过滤注入块。
fn codex_user_message(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let reader = BufReader::new(file);
    for (i, line) in reader.lines().enumerate() {
        if i >= MAX_LINES {
            break;
        }
        let Ok(line) = line else { break };
        if !line.contains("user_message") && !line.contains("UserMessage") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if v.get("type").and_then(|t| t.as_str()) != Some("event_msg") {
            continue;
        }
        let Some(payload) = v.get("payload") else {
            continue;
        };
        match payload.get("type").and_then(|t| t.as_str()) {
            Some("user_message") => {
                if let Some(msg) = payload.get("message").and_then(|m| m.as_str()) {
                    let cleaned = super::transcript_full::strip_host_wrappers(msg);
                    if !cleaned.is_empty() {
                        return Some(cleaned);
                    }
                }
            }
            Some("item_completed") => {
                let item = payload.get("item");
                if item
                    .and_then(|item| item.get("type"))
                    .and_then(|t| t.as_str())
                    == Some("UserMessage")
                {
                    if let Some(text) = item.and_then(super::transcript_full::codex_turn_item_text)
                    {
                        let cleaned = super::transcript_full::strip_host_wrappers(&text);
                        if !cleaned.is_empty() {
                            return Some(cleaned);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    None
}

// ── Claude ──

fn claude_session_file(session_id: &str) -> Option<PathBuf> {
    if !valid_session_id(session_id) {
        return None;
    }
    if let Some(path) = super::session_paths::get(AgentKind::Claude, session_id) {
        return Some(path);
    }
    let target = format!("{session_id}.jsonl");
    let mut roots = vec![paths::claude_dir()];
    roots.extend(crate::integrations::agent_profiles::enabled_roots(
        AgentKind::Claude,
    ));
    for root in roots {
        if let Some(found) = find_file_recursive(&root.join("projects"), &target, 3) {
            return Some(found);
        }
    }
    None
}

fn claude_title(session_id: &str) -> Option<String> {
    let file = claude_session_file(session_id)?;
    claude_session_name(&file).or_else(|| first_user_message(&file))
}

// ── DeepSeek Harness ──

/// The AskHuman-owned transcript the DeepSeek Harness plugin writes for one session. It carries
/// Claude's line shape (including the `custom-title` / `ai-title` lines the plugin derives from
/// the host's own title events), so the Claude readers serve it unchanged.
fn dsh_session_file(session_id: &str) -> Option<PathBuf> {
    if !valid_session_id(session_id) {
        return None;
    }
    if let Some(path) = super::session_paths::get(AgentKind::Dsh, session_id) {
        return Some(path);
    }
    let path = paths::dsh_transcripts_dir().join(format!("{session_id}.jsonl"));
    path.is_file().then_some(path)
}

fn dsh_title(session_id: &str) -> Option<String> {
    let file = dsh_session_file(session_id)?;
    claude_session_name(&file).or_else(|| first_user_message(&file))
}

// ── Grok ──

/// Grok 会话布局：`~/.grok/sessions/<url编码的 cwd>/<session_id>/`，内含 `summary.json`
/// （`session_summary` / `generated_title` 即恢复列表标题）与 `chat_history.jsonl`。
/// Prefer generated_title (including manual renames), then session_summary and the first user input.
///
/// 注意 Grok（cursor harness）会把用户真实输入包在 `<user_query>…</user_query>` 里，而其它以 `<`
/// 开头的块（`<user_info>`/`<git_status>` 等）才是注入上下文；故回退需先**解包** `<user_query>`，
/// 不能直接套用 [`first_user_message`]（它会把所有以 `<` 开头的文本当注入块跳过）。
fn grok_title(session_id: &str) -> Option<String> {
    grok_saved_title(session_id)
        .or_else(|| grok_first_query(&grok_session_dir(session_id)?.join("chat_history.jsonl")))
}

fn grok_saved_title(session_id: &str) -> Option<String> {
    if let Some(host) = grok_host::Session::find(session_id) {
        return host.title().ok().flatten();
    }
    grok_session_name(&grok_session_dir(session_id)?)
}

pub(crate) fn grok_manual_before_update(session_id: &str) -> std::io::Result<Option<String>> {
    if let Some(host) = grok_host::Session::find(session_id) {
        return host.manual();
    }
    if let Some(name) = development_manual_title(AgentKind::Grok, session_id) {
        return Ok(name);
    }
    Ok(grok_session_dir(session_id).and_then(|dir| grok_manual_title(&dir)))
}

pub(super) fn grok_session_dir(session_id: &str) -> Option<PathBuf> {
    if !valid_session_id(session_id) {
        return None;
    }
    if let Some(dir) = super::session_paths::get(AgentKind::Grok, session_id)
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .filter(|dir| dir.is_dir())
    {
        return Some(dir);
    }
    let mut session_roots = vec![paths::grok_sessions_dir()];
    session_roots.extend(
        crate::integrations::agent_profiles::enabled_roots(AgentKind::Grok)
            .into_iter()
            .map(|root| root.join("sessions")),
    );
    for sessions in session_roots {
        // 遍历各 cwd 目录，定位含本 session_id 子目录者（量小、best-effort）。
        let Ok(entries) = fs::read_dir(&sessions) else {
            continue;
        };
        for e in entries.flatten() {
            let dir = e.path().join(session_id);
            if dir.is_dir() {
                return Some(dir);
            }
        }
    }
    None
}

fn grok_session_name(dir: &Path) -> Option<String> {
    // The generated_title field also holds manual /rename titles (title_is_manual).
    let file = fs::File::open(dir.join("summary.json")).ok()?;
    let value: Value = serde_json::from_reader(file.take(MAX_NAME_TAIL_BYTES)).ok()?;
    ["generated_title", "session_summary"]
        .into_iter()
        .find_map(|key| {
            value
                .get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
        })
}

fn grok_manual_title(dir: &Path) -> Option<String> {
    let file = fs::File::open(dir.join("summary.json")).ok()?;
    let value: Value = serde_json::from_reader(file.take(MAX_NAME_TAIL_BYTES)).ok()?;
    if value.get("title_is_manual").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    value
        .get("generated_title")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
}

// ── Pi ──

fn pi_title(session_id: &str) -> Option<String> {
    let path = pi_session_file(session_id)?;
    pi_session_name(&path)
        .flatten()
        .or_else(|| pi_first_user(&path))
}

fn pi_session_name(path: &Path) -> Option<Option<String>> {
    let value = name_tail(path)
        .into_iter()
        .rev()
        .find(|value| value.get("type").and_then(Value::as_str) == Some("session_info"))?;
    Some(
        value
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string),
    )
}

fn pi_first_user(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let reader = BufReader::new(file);
    let mut first_user = None;
    for (index, line) in reader.lines().enumerate() {
        if index >= MAX_LINES {
            break;
        }
        let Ok(line) = line else { break };
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if first_user.is_none()
            && value.get("type").and_then(Value::as_str) == Some("message")
            && value.pointer("/message/role").and_then(Value::as_str) == Some("user")
        {
            if let Some(text) = value.pointer("/message/content").and_then(content_to_text) {
                let cleaned = super::transcript_full::strip_host_wrappers(&text);
                if !cleaned.is_empty() && !is_injected_block(&cleaned) {
                    first_user = Some(cleaned);
                }
            }
        }
    }
    first_user
}

fn pi_session_file(session_id: &str) -> Option<PathBuf> {
    super::session_paths::get(AgentKind::Pi, session_id).or_else(|| {
        let mut remaining = MAX_PI_SESSION_FILES;
        let mut roots = vec![paths::pi_sessions_dir()];
        roots.extend(
            crate::integrations::agent_profiles::enabled_roots(AgentKind::Pi)
                .into_iter()
                .map(|root| root.join("sessions")),
        );
        for root in roots {
            if let Some(found) = find_file_by_header(&root, session_id, 5, &mut remaining) {
                return Some(found);
            }
        }
        None
    })
}

fn find_file_by_header(
    root: &Path,
    session_id: &str,
    depth: usize,
    remaining: &mut usize,
) -> Option<PathBuf> {
    if depth == 0 || *remaining == 0 {
        return None;
    }
    for entry in fs::read_dir(root).ok()?.flatten() {
        if *remaining == 0 {
            return None;
        }
        *remaining -= 1;
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_file_by_header(&path, session_id, depth - 1, remaining) {
                return Some(found);
            }
            continue;
        }
        if path.extension().and_then(|value| value.to_str()) != Some("jsonl") {
            continue;
        }
        let Ok(file) = fs::File::open(&path) else {
            continue;
        };
        let mut first = String::new();
        if BufReader::new(file)
            .take(MAX_PI_HEADER_BYTES)
            .read_line(&mut first)
            .is_err()
        {
            continue;
        }
        let Ok(header) = serde_json::from_str::<Value>(&first) else {
            continue;
        };
        if header.get("type").and_then(Value::as_str) == Some("session")
            && header.get("id").and_then(Value::as_str) == Some(session_id)
        {
            return Some(path);
        }
    }
    None
}

/// 扫 Grok `chat_history.jsonl` 取首条真实用户输入：优先解包 `<user_query>…</user_query>` 的内层文本；
/// 若某条用户文本本身不以 `<` 开头（Build harness 可能不加包裹）则直接取用。均跳过纯注入块。
fn grok_first_query(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let reader = BufReader::new(file);
    for (i, line) in reader.lines().enumerate() {
        if i >= MAX_LINES {
            break;
        }
        let Ok(line) = line else { break };
        if !line.contains("\"user\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if !is_user_line(&v) {
            continue;
        }
        let Some(text) = extract_text(&v) else {
            continue;
        };
        let t = super::transcript_full::strip_host_wrappers(&text);
        if !t.is_empty() && !is_injected_block(&t) {
            return Some(t);
        }
    }
    None
}

/// 提取 `<tag>…</tag>` 之间的内层文本（找不到成对标签返回 `None`）。
#[cfg(test)]
pub(super) fn unwrap_tag(text: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&close)? + start;
    Some(text[start..end].to_string())
}

// ── Antigravity ──

/// Antigravity has no title the console can read, so a conversation is named after what the person
/// first asked.
fn antigravity_title(session_id: &str) -> Option<String> {
    let path = transcript_path(AgentKind::Antigravity, session_id)?;
    antigravity_first_request(&path)
}

/// Where the App (`antigravity`), `agy` (`antigravity-cli`), and ACP (`antigravity-acp`) keep a
/// conversation's step log under one Gemini root:
/// `<gemini_root>/<surface>/brain/<conversation id>/.system_generated/logs/transcript_full.jsonl`.
pub(crate) fn antigravity_transcript_in_root(
    gemini_root: &Path,
    session_id: &str,
) -> Option<PathBuf> {
    let id = uuid::Uuid::parse_str(session_id)
        .ok()?
        .hyphenated()
        .to_string();
    paths::antigravity_brain_dirs_in_root(gemini_root)
        .into_iter()
        .map(|brain| {
            brain
                .join(&id)
                .join(".system_generated/logs/transcript_full.jsonl")
        })
        .find(|path| path.is_file())
}

/// Where the App (`antigravity`), `agy` (`antigravity-cli`), and ACP (`antigravity-acp`) keep a
/// conversation's step log below a home directory.
/// The id arrives from a hook or from MCP metadata, so only its canonical UUID form is ever joined
/// into a path.
pub(crate) fn antigravity_transcript_in(home: &Path, session_id: &str) -> Option<PathBuf> {
    antigravity_transcript_in_root(&home.join(".gemini"), session_id)
}

/// The first request the person typed: the first `USER_INPUT` step the user wrote, with the
/// `<USER_REQUEST>` and external-host wrappers removed. A conversation started by another one (a
/// subagent) begins with a system message instead and has no such step.
fn antigravity_first_request(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let reader = BufReader::new(file.take(MAX_ANTIGRAVITY_HEAD_BYTES));
    for (index, line) in reader.lines().enumerate() {
        if index >= MAX_LINES {
            break;
        }
        let Ok(line) = line else { break };
        if !line.contains("USER_INPUT") {
            continue;
        }
        let Ok(step) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if step.get("type").and_then(Value::as_str) != Some("USER_INPUT")
            || step.get("source").and_then(Value::as_str) != Some("USER_EXPLICIT")
        {
            continue;
        }
        let Some(content) = step.get("content").and_then(Value::as_str) else {
            continue;
        };
        let request = super::transcript_full::strip_host_wrappers(content);
        if !request.is_empty() {
            return Some(request);
        }
    }
    None
}

// ── transcript 文件定位（供 activity.rs 复用）──

/// 按 `session_id` 定位某家 agent 的 transcript（jsonl）文件路径。取不到返回 `None`。
/// 与 `resolve_title` 的取标题不同，这里定位的是**对话流水**文件（供解析尾部「当前活动」）。
fn newest_cursor_transcript(
    projects_dirs: impl IntoIterator<Item = PathBuf>,
    session_id: &str,
) -> Option<PathBuf> {
    let file_name = format!("{session_id}.jsonl");
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for projects in projects_dirs {
        let Ok(entries) = fs::read_dir(&projects) else {
            continue;
        };
        for e in entries.flatten() {
            let f = e
                .path()
                .join("agent-transcripts")
                .join(session_id)
                .join(&file_name);
            if !f.is_file() {
                continue;
            }
            let modified = fs::metadata(&f)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            if best
                .as_ref()
                .is_none_or(|(best_time, _)| modified > *best_time)
            {
                best = Some((modified, f));
            }
        }
    }
    best.map(|(_, path)| path)
}

pub(crate) fn transcript_path(kind: AgentKind, session_id: &str) -> Option<PathBuf> {
    if let Some(path) = crate::development::session::transcript_for(kind, session_id) {
        return Some(path);
    }
    if !valid_session_id(session_id) || crate::development::session::requires_test_profile() {
        return None;
    }
    if let Some(path) = super::session_paths::get(kind, session_id) {
        return Some(path);
    }
    match kind {
        // The conversation log of the App, `agy`, or enabled extra profiles (such as an external host's ACP homes),
        // found by the id a hook or MCP reported; the activity, latest-text and transcript views
        // all read it.
        AgentKind::Antigravity => antigravity_transcript_in(&paths::integration_home(), session_id)
            .or_else(|| {
                crate::integrations::agent_profiles::enabled_roots(AgentKind::Antigravity)
                    .into_iter()
                    .find_map(|root| antigravity_transcript_in_root(&root, session_id))
            }),
        // ~/.cursor/projects/*/agent-transcripts/<sid>/<sid>.jsonl, enabled extra profiles,
        // and Cursor 3.33+ agent-host-daemon projects directories (preferring newest mtime).
        AgentKind::Cursor => {
            let mut projects_dirs = vec![paths::cursor_dir().join("projects")];
            projects_dirs.extend(
                crate::integrations::agent_profiles::enabled_roots(AgentKind::Cursor)
                    .into_iter()
                    .map(|root| root.join("projects")),
            );
            projects_dirs.extend(paths::cursor_agent_host_projects_dirs());
            newest_cursor_transcript(projects_dirs, session_id)
        }
        // ~/.codex/sessions/**/rollout-*-<sid>.jsonl (and enabled extra profiles)
        AgentKind::Codex => {
            let needle = format!("-{session_id}.jsonl");
            let mut roots = vec![paths::codex_dir()];
            roots.extend(crate::integrations::agent_profiles::enabled_roots(
                AgentKind::Codex,
            ));
            for root in roots {
                if let Some(found) = find_file_recursive(&root.join("sessions"), &needle, 4) {
                    return Some(found);
                }
            }
            None
        }
        // ~/.claude/projects/*/<sid>.jsonl (and enabled extra profiles)
        AgentKind::Claude => claude_session_file(session_id),
        // ~/.grok/sessions/<url编码 cwd>/<sid>/chat_history.jsonl (and enabled extra profiles)
        AgentKind::Grok => grok_session_dir(session_id)
            .map(|dir| dir.join("chat_history.jsonl"))
            .filter(|f| f.is_file()),
        AgentKind::Pi => pi_session_file(session_id),
        AgentKind::Dsh => dsh_session_file(session_id),
    }
}

// ── 通用 jsonl 解析 ──

/// 读 JSON 文件取顶层字符串字段。
fn read_json_field(path: &Path, field: &str) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    v.get(field).and_then(|x| x.as_str()).map(|s| s.to_string())
}

/// 扫描 jsonl 取「首条真实用户消息」（跳过 `<...>` 注入块与空文本）。
fn first_user_message(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let reader = BufReader::new(file);
    for (i, line) in reader.lines().enumerate() {
        if i >= MAX_LINES {
            break;
        }
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if !is_user_line(&v) {
            continue;
        }
        if let Some(text) = extract_text(&v) {
            // Cursor 把用户输入包在 `<timestamp>…</timestamp>` + `<user_query>` 里：先用
            // transcript 同款清洗剥壳（其它家族原样通过），再判注入块，否则真实输入会被
            // 「`<` 开头＝注入块」误滤而永远取不到标题（用户验收反馈）。
            let (cleaned, _) = super::transcript_full::clean_user(&text);
            let t = cleaned.trim();
            if t.is_empty() || is_injected_block(t) {
                continue; // 跳过注入块（见 is_injected_block）
            }
            return Some(t.to_string());
        }
    }
    None
}

/// 是否为会话开头注入的上下文块（非用户真实输入），用于回退路径过滤。
/// - 以 `<` 开头：`<environment_context>` / `<user_instructions>` / `<turn_aborted>` 等。
/// - Codex 把项目 AGENTS.md 作为 role=user 注入，文本以 `# AGENTS.md instructions` 开头。
fn is_injected_block(t: &str) -> bool {
    t.is_empty() || t.starts_with('<') || t.starts_with("# AGENTS.md instructions")
}

/// Read bounded metadata from the tail so a rename after a long conversation is visible.
fn name_tail(path: &Path) -> Vec<Value> {
    let Some(mut file) = fs::File::open(path).ok() else {
        return Vec::new();
    };
    let Some(len) = file.metadata().ok().map(|m| m.len()) else {
        return Vec::new();
    };
    let start = len.saturating_sub(MAX_NAME_TAIL_BYTES);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut bytes = Vec::new();
    if file
        .take(MAX_NAME_TAIL_BYTES)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    text.lines()
        .skip(usize::from(start > 0))
        .filter_map(|line| {
            if !line.contains("custom-title")
                && !line.contains("ai-title")
                && !line.contains("summary")
                && !line.contains("session_info")
            {
                return None;
            }
            serde_json::from_str(line).ok()
        })
        .collect()
}

/// Only title updates may search beyond the usual tail. A long conversation can push
/// the last /rename out of that window. Never assume a timed-out search found no name.
pub(crate) const RENAME_LOOKUP_BUDGET: Duration = Duration::from_secs(1);

pub(crate) fn claude_title_before_update(
    session_id: &str,
    transcript: Option<&Path>,
) -> std::io::Result<Option<String>> {
    let deadline = Instant::now() + RENAME_LOOKUP_BUDGET;
    let path = transcript
        .map(Path::to_path_buf)
        .or_else(|| transcript_path(AgentKind::Claude, session_id));
    let Some(path) = path else { return Ok(None) };
    Ok(read_claude_custom_title(&path, deadline)?
        .as_deref()
        .and_then(super::session_titles::normalize_native))
}

fn read_claude_custom_title(path: &Path, deadline: Instant) -> std::io::Result<Option<String>> {
    read_custom_title(path, deadline, b"\"custom-title\"", claude_custom_name)
}

pub(crate) fn pi_title_before_update(session_id: &str) -> std::io::Result<Option<String>> {
    let deadline = Instant::now() + RENAME_LOOKUP_BUDGET;
    let Some(path) = transcript_path(AgentKind::Pi, session_id) else {
        return Ok(None);
    };
    let name = read_custom_title(&path, deadline, b"\"session_info\"", |record| {
        // A blank /name clears older names. Stop at that entry even when it is empty.
        if record["type"] != "session_info" {
            return None;
        }
        record["name"].as_str().map(str::to_owned)
    })?;
    Ok(name
        .as_deref()
        .and_then(super::session_titles::normalize_native))
}

fn read_custom_title(
    path: &Path,
    deadline: Instant,
    field: &[u8],
    extract: fn(&Value) -> Option<String>,
) -> std::io::Result<Option<String>> {
    let mut file = fs::File::open(path)?;
    let mut end = file.metadata()?.len();
    let mut buffer = vec![0; end.min(MAX_NAME_TAIL_BYTES) as usize];
    let marker = memchr::memmem::Finder::new(field);
    let check_time = || {
        if Instant::now() >= deadline {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        Ok::<(), std::io::Error>(())
    };
    while end > 0 {
        check_time()?;
        let start = end.saturating_sub(MAX_NAME_TAIL_BYTES);
        let block = &mut buffer[..(end - start) as usize];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(block)?;
        // Read the leading partial line again with the preceding block. A message
        // longer than a block may span several reads and cannot be a title record.
        end = start;
        let complete = if start == 0 {
            &block[..]
        } else if let Some(first) = memchr::memchr(b'\n', block) {
            end += first as u64;
            &block[first + 1..]
        } else {
            continue;
        };
        let mut latest = None;
        let mut rest = complete;
        while let Some(pos) = marker.find(rest) {
            check_time()?;
            let from = memchr::memrchr(b'\n', &rest[..pos]).map_or(0, |i| i + 1);
            let to = memchr::memchr(b'\n', &rest[pos..]).map_or(rest.len(), |i| pos + i);
            if let Ok(record) = serde_json::from_slice::<Value>(&rest[from..to]) {
                if let Some(title) = extract(&record) {
                    latest = Some(title);
                }
            }
            rest = &rest[to..];
        }
        check_time()?;
        if latest.is_some() {
            return Ok(latest);
        }
    }
    Ok(None)
}

fn claude_custom_name(value: &Value) -> Option<String> {
    if value.get("type")?.as_str()? != "custom-title" {
        return None;
    }
    value
        .get("customTitle")?
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
}

/// Read the custom name from the usual bounded tail on ordinary title resolutions.
pub(crate) fn claude_manual_title(path: &Path) -> Option<String> {
    name_tail(path).iter().rev().find_map(claude_custom_name)
}

fn claude_session_name(path: &Path) -> Option<String> {
    let values = name_tail(path);
    // A manual name takes precedence over automatic titles and legacy summaries.
    [
        ("custom-title", "customTitle"),
        ("ai-title", "aiTitle"),
        ("summary", "summary"),
    ]
    .into_iter()
    .find_map(|(kind, field)| {
        values.iter().rev().find_map(|value| {
            (value.get("type").and_then(Value::as_str) == Some(kind))
                .then(|| {
                    value
                        .get(field)
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_string)
                })
                .flatten()
        })
    })
}

/// 判断一行 jsonl 是否「用户消息」。兼容三家不同结构。
fn is_user_line(v: &Value) -> bool {
    // claude: {type:"user", isMeta?:bool, message:{role:"user",...}}
    if v.get("type").and_then(|t| t.as_str()) == Some("user") {
        if v.get("isMeta").and_then(|b| b.as_bool()) == Some(true) {
            return false;
        }
        return true;
    }
    // cursor: {role:"user", ...} 或 {type:"user"}
    if v.get("role").and_then(|r| r.as_str()) == Some("user") {
        return true;
    }
    // codex rollout: {payload:{role:"user"|type:"message"...}} 或 {type:"response_item"...}
    if let Some(p) = v.get("payload") {
        if p.get("role").and_then(|r| r.as_str()) == Some("user") {
            return true;
        }
    }
    false
}

/// 从一行 jsonl 提取用户文本（兼容 string / {content} / [{text}] 等多种结构）。
fn extract_text(v: &Value) -> Option<String> {
    // 优先 message.content；其次 payload.content；其次顶层 content / text。
    let candidates = [
        v.get("message").and_then(|m| m.get("content")),
        v.get("payload").and_then(|p| p.get("content")),
        v.get("content"),
        v.get("text"),
        v.get("message").and_then(|m| m.get("text")),
    ];
    for c in candidates.into_iter().flatten() {
        if let Some(t) = content_to_text(c) {
            if !t.trim().is_empty() {
                return Some(t);
            }
        }
    }
    None
}

/// content 可能是字符串，或数组 `[{type:"text"|"input_text", text:"..."}]`。
fn content_to_text(c: &Value) -> Option<String> {
    match c {
        Value::String(s) => Some(s.clone()),
        Value::Array(arr) => {
            let mut parts = Vec::new();
            for item in arr {
                if let Some(s) = item.as_str() {
                    parts.push(s.to_string());
                } else if let Some(s) = item.get("text").and_then(|t| t.as_str()) {
                    parts.push(s.to_string());
                }
            }
            if parts.is_empty() {
                None
            } else {
                Some(parts.join(" "))
            }
        }
        _ => None,
    }
}

/// 在目录下递归（限深度）查找文件名以 `suffix` 结尾的第一个文件。
pub(super) fn find_file_recursive(root: &Path, suffix: &str, max_depth: usize) -> Option<PathBuf> {
    fn walk(dir: &Path, suffix: &str, depth: usize, max_depth: usize) -> Option<PathBuf> {
        let entries = fs::read_dir(dir).ok()?;
        let mut subdirs = Vec::new();
        for e in entries.flatten() {
            let p = e.path();
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir {
                subdirs.push(p);
            } else if p
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.ends_with(suffix))
                .unwrap_or(false)
            {
                return Some(p);
            }
        }
        if depth < max_depth {
            for d in subdirs {
                if let Some(found) = walk(&d, suffix, depth + 1, max_depth) {
                    return Some(found);
                }
            }
        }
        None
    }
    walk(root, suffix, 0, max_depth)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popup_title_preserves_full_saved_names_and_keeps_cache_when_unavailable() {
        let home = tempfile::tempdir().unwrap();
        let config = crate::codex_desktop::Config {
            codex_home: home.path().to_string_lossy().into_owned(),
            ..Default::default()
        };
        let db = rusqlite::Connection::open(home.path().join("state_5.sqlite")).unwrap();
        db.execute_batch("CREATE TABLE threads(id TEXT PRIMARY KEY,name TEXT,title TEXT);")
            .unwrap();
        let name = "长会话名称".repeat(30);
        db.execute(
            "INSERT INTO threads VALUES ('session',?1,'Original prompt')",
            [&name],
        )
        .unwrap();
        assert_eq!(
            resolve_popup_title(
                AgentKind::Codex,
                "session",
                Some("Old cached name".into()),
                &config
            ),
            Some(name)
        );
        db.execute_batch("DROP TABLE threads;").unwrap();
        assert_eq!(
            resolve_popup_title(
                AgentKind::Codex,
                "session",
                Some("Cached name".into()),
                &config
            ),
            Some("Cached name".into())
        );
    }

    #[test]
    fn claude_manual_name_wins_over_later_automatic_names_and_refreshes_at_the_tail() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        let mut lines =
            vec![r#"{"type":"ai-title","aiTitle":"Original automatic name"}"#.to_string()];
        // Names appended after the old line cap must still be read on the next request.
        for _ in 0..MAX_LINES + 10 {
            lines.push(r#"{"type":"progress"}"#.into());
        }
        lines.push(r#"{"type":"custom-title","customTitle":"Manual name"}"#.into());
        lines.push(r#"{"type":"ai-title","aiTitle":"Later automatic name"}"#.into());
        fs::write(&path, lines.join("\n")).unwrap();
        assert_eq!(claude_session_name(&path).as_deref(), Some("Manual name"));
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        use std::io::Write;
        writeln!(
            file,
            "\n{}",
            serde_json::json!({"type":"custom-title","customTitle":"Renamed manual name"})
        )
        .unwrap();
        assert_eq!(
            claude_session_name(&path).as_deref(),
            Some("Renamed manual name")
        );
    }

    #[test]
    fn grok_uses_the_native_title_instead_of_the_session_summary_and_rereads_renames() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("summary.json");
        fs::write(&path, r#"{"session_summary":"Long description","generated_title":"Manual name","title_is_manual":true}"#).unwrap();
        assert_eq!(
            grok_session_name(dir.path()).as_deref(),
            Some("Manual name")
        );
        fs::write(
            &path,
            r#"{"session_summary":"Long description","generated_title":"Renamed"}"#,
        )
        .unwrap();
        assert_eq!(grok_session_name(dir.path()).as_deref(), Some("Renamed"));
        fs::write(
            &path,
            r#"{"session_summary":"Legacy name","generated_title":" "}"#,
        )
        .unwrap();
        assert_eq!(
            grok_session_name(dir.path()).as_deref(),
            Some("Legacy name")
        );
    }

    #[test]
    fn claude_title_updates_find_early_and_split_renames_but_normal_reads_stay_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        let early = r#"{"type":"custom-title","customTitle":"Early"}"#;
        let latest = r#"{"type":"custom-title","customTitle":"Pinned"}"#;
        let size = MAX_NAME_TAIL_BYTES as usize;
        let check = || claude_title_before_update("sid", Some(&path)).unwrap();
        for padding in [size - 20, size, 2 * size + 10] {
            let text = format!("{early}\n{latest}\n{}", "x".repeat(padding));
            fs::write(&path, text).unwrap();
            assert_eq!(claude_manual_title(&path), None);
            assert_eq!(check().as_deref(), Some("Pinned"));
        }
        fs::write(
            &path,
            format!("{early}\n{latest}\n{{\"type\":\"custom-title\""),
        )
        .unwrap();
        assert_eq!(check().as_deref(), Some("Pinned"));
        assert_eq!(
            read_claude_custom_title(&path, Instant::now())
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::TimedOut
        );
        fs::write(&path, "x".repeat(size * 2)).unwrap();
        assert_eq!(check(), None);
    }

    #[test]
    fn name_tail_drops_partial_json_and_reads_only_its_byte_budget() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        let mut text = format!("{}\n", "x".repeat(MAX_NAME_TAIL_BYTES as usize + 20));
        text.push_str(r#"{"type":"ai-title","aiTitle":"Latest automatic name"}"#);
        fs::write(&path, text).unwrap();
        assert_eq!(
            claude_session_name(&path).as_deref(),
            Some("Latest automatic name")
        );
    }

    /// A conversation log below `home` for the given surface (`antigravity` or `antigravity-cli`).
    fn antigravity_log(home: &Path, surface: &str, id: &str, lines: &[&str]) -> PathBuf {
        let dir = home
            .join(".gemini")
            .join(surface)
            .join("brain")
            .join(id)
            .join(".system_generated/logs");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("transcript_full.jsonl");
        fs::write(&path, lines.join("\n")).unwrap();
        path
    }

    const AGY_USER_STEP: &str = r#"{"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","created_at":"2026-11-15T18:06:23Z","content":"<USER_REQUEST>\nStep 1: call the lab_echo tool once.\nStep 2: reply with done.\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is later.\n</ADDITIONAL_METADATA>"}"#;
    const AGY_REPLY_STEP: &str = r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","content":"done"}"#;
    /// What a subagent's log starts with: a message from the parent, not something the user typed.
    const AGY_SUBAGENT_STEP: &str = r#"{"step_index":0,"source":"SYSTEM","type":"SYSTEM_MESSAGE","status":"DONE","content":"The following is a <SYSTEM_MESSAGE> not sent by the user. USER_INPUT is not here."}"#;

    #[test]
    fn antigravity_conversation_is_named_after_its_first_request() {
        let home = tempfile::tempdir().unwrap();
        let id = "b9fee8f0-784e-4a24-8b56-fb29c435e8bd";
        let path = antigravity_log(
            home.path(),
            "antigravity",
            id,
            &[AGY_USER_STEP, AGY_REPLY_STEP],
        );
        assert_eq!(
            antigravity_transcript_in(home.path(), id).as_deref(),
            Some(path.as_path())
        );
        // The wrapper and the metadata after it are not part of what the person asked.
        let request = antigravity_first_request(&path).unwrap();
        assert_eq!(
            request,
            "Step 1: call the lab_echo tool once.\nStep 2: reply with done."
        );
        assert_eq!(
            clean_title(&request),
            "Step 1: call the lab_echo tool once. Step 2: reply with done."
        );
    }

    #[test]
    fn antigravity_cli_conversations_are_found_next_to_the_apps() {
        let home = tempfile::tempdir().unwrap();
        let (app_id, cli_id) = (
            "b9fee8f0-784e-4a24-8b56-fb29c435e8bd",
            "0d1bf56b-618e-4476-b7df-04ae3ff77a3a",
        );
        let app = antigravity_log(home.path(), "antigravity", app_id, &[AGY_USER_STEP]);
        let cli = antigravity_log(home.path(), "antigravity-cli", cli_id, &[AGY_USER_STEP]);
        assert_eq!(
            antigravity_transcript_in(home.path(), app_id).as_deref(),
            Some(app.as_path())
        );
        assert_eq!(
            antigravity_transcript_in(home.path(), cli_id).as_deref(),
            Some(cli.as_path())
        );
        assert_eq!(
            antigravity_transcript_in(home.path(), "c2c12c86-2d21-47d7-97a8-552e6c1aec81"),
            None
        );
    }

    #[test]
    fn only_a_canonical_uuid_ever_becomes_part_of_an_antigravity_path() {
        let home = tempfile::tempdir().unwrap();
        let id = "b9fee8f0-784e-4a24-8b56-fb29c435e8bd";
        let path = antigravity_log(home.path(), "antigravity", id, &[AGY_USER_STEP]);
        // Another spelling of the same UUID names the same directory.
        for same in [
            "B9FEE8F0-784E-4A24-8B56-FB29C435E8BD",
            "b9fee8f0784e4a248b56fb29c435e8bd",
        ] {
            assert_eq!(
                antigravity_transcript_in(home.path(), same).as_deref(),
                Some(path.as_path()),
                "{same}"
            );
        }
        for bad in [
            "",
            "not-a-uuid",
            "../antigravity/brain/b9fee8f0-784e-4a24-8b56-fb29c435e8bd",
            "b9fee8f0-784e-4a24-8b56-fb29c435e8bd/..",
            "/etc/passwd",
        ] {
            assert_eq!(antigravity_transcript_in(home.path(), bad), None, "{bad:?}");
        }
    }

    #[test]
    fn antigravity_titles_skip_what_the_person_did_not_type() {
        let home = tempfile::tempdir().unwrap();
        let id = "0d1bf56b-618e-4476-b7df-04ae3ff77a3a";
        let first = |lines: &[&str]| {
            let path = antigravity_log(home.path(), "antigravity", id, lines);
            antigravity_first_request(&path)
        };
        // A subagent's log starts with a message from its parent, so it stays unnamed.
        assert_eq!(first(&[AGY_SUBAGENT_STEP, AGY_REPLY_STEP]), None);
        assert_eq!(first(&[]), None);
        // Steps that only mention the type, are not JSON, or are cut off are passed over.
        assert_eq!(
            first(&[
                r#"{"step_index":0,"source":"MODEL","type":"PLANNER_RESPONSE","content":"USER_INPUT"}"#,
                "USER_INPUT but not JSON",
                r#"{"step_index":1,"source":"USER_EXPLICIT","type":"USER_INPUT","content":"<USER_REQUEST>\n \n</USER_REQUEST>"}"#,
                r#"{"step_index":2,"source":"USER_EXPLICIT","type":"USER_INPUT"}"#,
                r#"{"step_index":3,"source":"USER_EXPLICIT","type":"USER_INPUT","content":"plain text, no wrapper"}"#,
                AGY_USER_STEP,
            ])
            .as_deref(),
            Some("plain text, no wrapper")
        );
        // The first request wins over a later one.
        assert_eq!(
            first(&[
                AGY_REPLY_STEP,
                AGY_USER_STEP,
                r#"{"step_index":9,"source":"USER_EXPLICIT","type":"USER_INPUT","content":"<USER_REQUEST>\nlater\n</USER_REQUEST>"}"#,
            ])
            .as_deref(),
            Some("Step 1: call the lab_echo tool once.\nStep 2: reply with done.")
        );
    }

    #[test]
    fn an_oversized_antigravity_log_is_not_read_past_its_byte_budget() {
        let home = tempfile::tempdir().unwrap();
        let id = "b9fee8f0-784e-4a24-8b56-fb29c435e8bd";
        let padding = format!(
            r#"{{"step_index":0,"source":"MODEL","type":"PLANNER_RESPONSE","content":"{}"}}"#,
            "x".repeat(MAX_ANTIGRAVITY_HEAD_BYTES as usize)
        );
        let path = antigravity_log(
            home.path(),
            "antigravity",
            id,
            &[padding.as_str(), AGY_USER_STEP],
        );
        assert_eq!(antigravity_first_request(&path), None);
    }

    #[test]
    fn clean_truncates_and_collapses() {
        assert_eq!(clean_title("  a\n b   c "), "a b c");
        let long = "x".repeat(200);
        let out = clean_title(&long);
        assert!(out.chars().count() <= MAX_TITLE_CHARS + 1);
        assert!(out.ends_with('…'));
    }

    #[test]
    fn extract_text_handles_array_and_string() {
        let v: Value = serde_json::json!({"message":{"content":"hello"}});
        assert_eq!(extract_text(&v).as_deref(), Some("hello"));
        let v: Value =
            serde_json::json!({"payload":{"content":[{"type":"input_text","text":"hi there"}]}});
        assert_eq!(extract_text(&v).as_deref(), Some("hi there"));
    }

    #[test]
    fn first_user_message_skips_injected_blocks() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("s.jsonl");
        let lines = [
            r#"{"type":"user","message":{"content":"<environment_context>ctx</environment_context>"}}"#,
            r#"{"type":"user","isMeta":true,"message":{"content":"meta only"}}"#,
            r#"{"type":"user","message":{"content":"实际的第一句话"}}"#,
        ];
        std::fs::write(&f, lines.join("\n")).unwrap();
        assert_eq!(first_user_message(&f).as_deref(), Some("实际的第一句话"));
    }

    /// Cursor 把用户输入包在 `<timestamp>…</timestamp>` + `<user_query>` 里（用户验收反馈：
    /// 全部消息被当注入块滤掉 → 永远「未命名」）：回退路径须剥壳后取到真实问题。
    #[test]
    fn first_user_message_unwraps_cursor_timestamp_and_user_query() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("s.jsonl");
        let lines = [
            r#"{"role":"user","message":{"content":[{"type":"text","text":"<timestamp>Friday, Jul 24, 2026, 11:07 PM (UTC+8)</timestamp>\n<user_query>\n我想优化一下 agent 状态窗口\n</user_query>"}]}}"#,
        ];
        std::fs::write(&f, lines.join("\n")).unwrap();
        assert_eq!(
            first_user_message(&f).as_deref(),
            Some("我想优化一下 agent 状态窗口")
        );
    }

    #[test]
    fn codex_title_skips_agents_md_injection() {
        // 复刻 Codex rollout 开头结构：先注入 AGENTS.md(role=user) + environment_context，
        // 再是用户真实问题（既有 response_item 也有 event_msg/user_message）。
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("rollout-2026-06-13T21-00-16-sid.jsonl");
        let lines = [
            r#"{"type":"session_meta","payload":{"id":"sid"}}"#,
            r#"{"type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"<permissions instructions>...</permissions instructions>"}]}}"#,
            r##"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions for /x\n\n<INSTRUCTIONS>\n...\n</INSTRUCTIONS>"},{"type":"input_text","text":"<environment_context>\n  <cwd>/x</cwd>\n</environment_context>"}]}}"##,
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"帮我修一个 bug"}]}}"#,
            r#"{"type":"event_msg","payload":{"type":"user_message","message":"帮我修一个 bug","images":[]}}"#,
        ];
        std::fs::write(&f, lines.join("\n")).unwrap();
        // 主路径：event_msg/user_message。
        assert_eq!(codex_user_message(&f).as_deref(), Some("帮我修一个 bug"));
        // 回退路径：response_item 也要跳过 AGENTS.md 注入块、取到真实问题。
        assert_eq!(first_user_message(&f).as_deref(), Some("帮我修一个 bug"));
    }

    #[test]
    fn grok_first_query_unwraps_user_query_and_skips_injection() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("chat_history.jsonl");
        let lines = [
            r#"{"type":"system","content":"You are ..."}"#,
            r#"{"type":"user","content":[{"type":"text","text":"<user_info>\nOS...\n</user_info>\n<git_status>...</git_status>"}]}"#,
            r#"{"type":"user","content":[{"type":"text","text":"<user_query>\n帮我加一个功能\n</user_query>"}]}"#,
        ];
        std::fs::write(&f, lines.join("\n")).unwrap();
        assert_eq!(grok_first_query(&f).as_deref(), Some("帮我加一个功能"));
    }

    #[test]
    fn grok_first_query_falls_back_to_plain_text() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("chat_history.jsonl");
        // Build harness 可能不加 <user_query> 包裹：直接取首条非注入用户文本。
        let lines = [
            r#"{"type":"user","content":[{"type":"text","text":"<user_info>ctx</user_info>"}]}"#,
            r#"{"type":"user","content":"直接的问题"}"#,
        ];
        std::fs::write(&f, lines.join("\n")).unwrap();
        assert_eq!(grok_first_query(&f).as_deref(), Some("直接的问题"));
    }

    #[test]
    fn unwrap_tag_extracts_inner() {
        assert_eq!(
            unwrap_tag("a<user_query>\nhi\n</user_query>b", "user_query").as_deref(),
            Some("\nhi\n")
        );
        assert_eq!(unwrap_tag("no tags here", "user_query"), None);
    }

    /// Codex 0.148 paginated exec: no `event_msg/user_message`; authority is
    /// `item_completed` + `UserMessage`. Primary title path reads that event;
    /// response_item fallback still finds the real prompt after skipping injection.
    #[test]
    fn paginated_codex_title_reads_item_completed_user_message() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("rollout.jsonl");
        let lines = [
            r#"{"timestamp":"t","ordinal":0,"type":"session_meta","payload":{"id":"sid","history_mode":"paginated"}}"#,
            r#"{"timestamp":"t","ordinal":1,"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<recommended_plugins>skip me</recommended_plugins>"}]}}"#,
            r#"{"timestamp":"t","ordinal":2,"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"ASKHUMAN_PAGINATED_PROBE_20260820"}]}}"#,
            r#"{"timestamp":"t","ordinal":3,"type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","id":"um-1","content":[{"type":"text","text":"ASKHUMAN_PAGINATED_PROBE_20260820","text_elements":[]}]}}}"#,
        ];
        std::fs::write(&f, lines.join("\n")).unwrap();
        assert_eq!(
            codex_user_message(&f).as_deref(),
            Some("ASKHUMAN_PAGINATED_PROBE_20260820")
        );
        assert_eq!(
            first_user_message(&f).as_deref(),
            Some("ASKHUMAN_PAGINATED_PROBE_20260820")
        );
    }

    #[test]
    fn paginated_codex_148_real_session_title_when_present() {
        let sid = "01a01ec8-3867-7730-8acf-8911ef19b587";
        let Some(path) = transcript_path(AgentKind::Codex, sid) else {
            eprintln!("skip: paginated probe session not on disk");
            return;
        };
        let title = resolve_title(AgentKind::Codex, sid);
        eprintln!("real paginated title={title:?} path={path:?}");
        assert!(
            title
                .as_deref()
                .is_some_and(|text| text.contains("ASKHUMAN_PAGINATED_PROBE_20260820")),
            "expected fallback title from response_item, got {title:?}"
        );
    }

    #[test]
    fn last_summary_picks_last() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("s.jsonl");
        let lines = [
            r#"{"type":"summary","summary":"first"}"#,
            r#"{"type":"user","message":{"content":"hi"}}"#,
            r#"{"type":"summary","summary":"second"}"#,
        ];
        std::fs::write(&f, lines.join("\n")).unwrap();
        assert_eq!(claude_session_name(&f).as_deref(), Some("second"));
    }

    #[test]
    fn pi_title_prefers_latest_session_name_from_custom_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pi.jsonl");
        let lines = [
            serde_json::json!({"type":"session","version":3,"id":"pi-title-test","cwd":dir.path()}),
            serde_json::json!({"type":"message","message":{"role":"user","content":[{"type":"text","text":"first prompt"}]}}),
            serde_json::json!({"type":"session_info","name":"Named Pi session"}),
        ];
        std::fs::write(
            &path,
            lines
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        super::super::session_paths::register(
            AgentKind::Pi,
            "pi-title-test",
            &path.to_string_lossy(),
            Some(&dir.path().to_string_lossy()),
        )
        .unwrap();
        assert_eq!(
            pi_title("pi-title-test").as_deref(),
            Some("Named Pi session")
        );
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        use std::io::Write;
        for _ in 0..MAX_LINES + 10 {
            writeln!(file, "\n{}", serde_json::json!({"type":"message"})).unwrap();
        }
        let renamed = "Full renamed Pi session ".repeat(10).trim().to_string();
        writeln!(
            file,
            "{}",
            serde_json::json!({"type":"session_info","name":renamed})
        )
        .unwrap();
        assert_eq!(
            resolve_popup_title(
                AgentKind::Pi,
                "pi-title-test",
                Some("Nonempty stale cache".into()),
                &Default::default()
            ),
            Some(renamed)
        );
        writeln!(
            file,
            "{}",
            serde_json::json!({"type":"session_info","name":""})
        )
        .unwrap();
        assert_eq!(
            resolve_popup_title(
                AgentKind::Pi,
                "pi-title-test",
                Some("Stale manual name".into()),
                &Default::default()
            )
            .as_deref(),
            Some("first prompt")
        );
    }

    #[test]
    fn list_titles_are_clipped_like_resolved_titles_while_popup_titles_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pi-long.jsonl");
        let long = "Long Pi session name ".repeat(10).trim().to_string();
        let lines = [
            serde_json::json!({"type":"session","version":3,"id":"pi-long-title-test","cwd":dir.path()}),
            serde_json::json!({"type":"session_info","name":long}),
        ];
        std::fs::write(
            &path,
            lines
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        super::super::session_paths::register(
            AgentKind::Pi,
            "pi-long-title-test",
            &path.to_string_lossy(),
            Some(&dir.path().to_string_lossy()),
        )
        .unwrap();
        let config = Default::default();
        assert_eq!(
            resolve_popup_title(AgentKind::Pi, "pi-long-title-test", None, &config).as_deref(),
            Some(long.as_str())
        );
        let listed =
            resolve_list_title(AgentKind::Pi, "pi-long-title-test", None, &config).unwrap();
        assert_eq!(listed, clean_title(&long));
        assert!(listed.chars().count() <= MAX_TITLE_CHARS + 1);
        assert!(listed.ends_with('…'));
        // A title the registry already holds stays when no native name exists, tidied up.
        assert_eq!(
            resolve_list_title(
                AgentKind::Antigravity,
                "no-native-name",
                Some("  Held   name ".into()),
                &config
            )
            .as_deref(),
            Some("Held name")
        );
    }

    #[test]
    fn popup_resolution_names_the_tier_that_decided() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("session-titles.json");
        let claude_path = dir.path().join("tier-claude.jsonl");
        fs::write(
            &claude_path,
            "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hello there\"}}\n",
        )
        .unwrap();
        super::super::session_paths::register(
            AgentKind::Claude,
            "tier-claude",
            &claude_path.to_string_lossy(),
            Some(&dir.path().to_string_lossy()),
        )
        .unwrap();
        let config = Default::default();
        let tier = |cached: Option<&str>| {
            resolve_popup_title_tiered(
                AgentKind::Claude,
                "tier-claude",
                cached.map(str::to_string),
                &config,
            )
            .map(|resolved| (resolved.title, resolved.tier))
        };
        super::super::session_titles::with_test_file(&store, || {
            // No name yet: what is held beats the first request, and the first request is the last resort.
            assert_eq!(
                tier(Some("Held name")),
                Some(("Held name".into(), TitleTier::Cached))
            );
            assert_eq!(
                tier(None),
                Some(("hello there".into(), TitleTier::FirstPrompt))
            );
            // The Agent's own name is a saved name, whatever is held.
            fs::OpenOptions::new()
                .append(true)
                .open(&claude_path)
                .unwrap()
                .write_all(b"{\"type\":\"ai-title\",\"aiTitle\":\"Auto Claude Title\"}\n")
                .unwrap();
            assert_eq!(
                tier(Some("Held name")),
                Some(("Auto Claude Title".into(), TitleTier::NativeSaved))
            );
            // A title set with `agents title` beats it.
            super::super::session_titles::set_with_baseline(
                AgentKind::Claude,
                "tier-claude",
                "Explicit task",
                None,
            )
            .unwrap();
            assert_eq!(
                tier(None),
                Some(("Explicit task".into(), TitleTier::ExplicitAgent))
            );
            // And a rename by hand in the Agent beats that.
            fs::OpenOptions::new()
                .append(true)
                .open(&claude_path)
                .unwrap()
                .write_all(b"{\"type\":\"custom-title\",\"customTitle\":\"Renamed by hand\"}\n")
                .unwrap();
            assert_eq!(
                tier(None),
                Some(("Renamed by hand".into(), TitleTier::ManualNative))
            );
        });
        assert_eq!(
            resolve_popup_title_tiered(AgentKind::Claude, "  ", None, &config),
            None
        );
    }

    #[test]
    fn saved_names_are_told_apart_by_who_gave_them() {
        let dir = tempfile::tempdir().unwrap();
        let codex_home = dir.path().join("codex");
        fs::create_dir_all(&codex_home).unwrap();
        let db = rusqlite::Connection::open(codex_home.join("state_5.sqlite")).unwrap();
        db.execute(
            "CREATE TABLE threads (id TEXT PRIMARY KEY, title TEXT NOT NULL, name TEXT, cwd TEXT NOT NULL)",
            [],
        )
        .unwrap();
        for (id, name) in [("origin-named", Some("Login fix")), ("origin-plain", None)] {
            db.execute(
                "INSERT INTO threads (id, title, name, cwd) VALUES (?1, 'Please fix the login page now', ?2, '/repo')",
                rusqlite::params![id, name],
            )
            .unwrap();
        }
        let config = crate::codex_desktop::Config {
            codex_home: codex_home.to_string_lossy().into_owned(),
            ..Default::default()
        };
        // Codex files the first request as the thread title until the session is named.
        let rollout = dir
            .path()
            .join("rollout-2026-06-13T21-00-16-origin-plain.jsonl");
        fs::write(
            &rollout,
            "{\"type\":\"event_msg\",\"payload\":{\"type\":\"user_message\",\"message\":\"Please fix  the login page now\",\"images\":[]}}\n",
        )
        .unwrap();
        super::super::session_paths::register(
            AgentKind::Codex,
            "origin-plain",
            &rollout.to_string_lossy(),
            Some(&dir.path().to_string_lossy()),
        )
        .unwrap();

        assert_eq!(
            saved_title_origin(AgentKind::Codex, "origin-named", "Login fix", &config),
            SavedTitleOrigin::CodexName
        );
        let first_request = "Please fix the login page now";
        assert_eq!(
            saved_title_origin(AgentKind::Codex, "origin-plain", first_request, &config),
            SavedTitleOrigin::FirstPrompt
        );
        assert_eq!(
            saved_title_origin(
                AgentKind::Codex,
                "origin-plain",
                "Please fix the login…",
                &config
            ),
            SavedTitleOrigin::FirstPrompt
        );
        assert_eq!(
            saved_title_origin(AgentKind::Codex, "origin-plain", "Summarized name", &config),
            SavedTitleOrigin::Automatic
        );
        // Cursor keeps automatic and manual names in one field, so it never claims a manual one.
        assert_eq!(
            saved_title_origin(AgentKind::Cursor, "no-such-chat", "Any name", &config),
            SavedTitleOrigin::Automatic
        );
    }

    #[test]
    fn pi_title_lookup_finds_an_early_name_and_stops_at_an_explicit_clear() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long.jsonl");
        let sid = "pi-title-long-test";
        let header = serde_json::json!({"type":"session","version":3,"id":sid,"cwd":dir.path()});
        let mut file = fs::File::create(&path).unwrap();
        writeln!(file, "{header}").unwrap();
        writeln!(
            file,
            "{}",
            serde_json::json!({"type":"session_info","name":"Keep"})
        )
        .unwrap();
        writeln!(file, "{}", "x".repeat(2 * MAX_NAME_TAIL_BYTES as usize)).unwrap();
        super::super::session_paths::register(
            AgentKind::Pi,
            sid,
            &path.to_string_lossy(),
            Some(&dir.path().to_string_lossy()),
        )
        .unwrap();
        assert!(pi_session_name(&path).is_none());
        assert_eq!(
            pi_title_before_update(sid).unwrap().as_deref(),
            Some("Keep")
        );
        writeln!(
            file,
            "{}",
            serde_json::json!({"type":"session_info","name":""})
        )
        .unwrap();
        assert_eq!(pi_title_before_update(sid).unwrap(), None);
    }

    #[test]
    fn pi_protects_a_custom_title_and_only_replaces_a_confirmed_agent_title() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("session-titles.json");
        let path = dir.path().join("pi-explicit.jsonl");
        let sid = "pi-explicit-override-test";
        let lines = [
            serde_json::json!({"type":"session","version":3,"id":sid,"cwd":dir.path()}),
            serde_json::json!({"type":"session_info","name":"Native Pi name"}),
        ];
        std::fs::write(
            &path,
            lines
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        super::super::session_paths::register(
            AgentKind::Pi,
            sid,
            &path.to_string_lossy(),
            Some(&dir.path().to_string_lossy()),
        )
        .unwrap();
        let config = Default::default();
        super::super::session_titles::with_test_file(&store, || {
            assert_eq!(
                resolve_title(AgentKind::Pi, sid).as_deref(),
                Some("Native Pi name")
            );
            let baseline = manual_native_title(AgentKind::Pi, sid, &config);
            assert_eq!(baseline.as_deref(), Some("Native Pi name"));
            use super::super::session_titles::{self, SetError};
            let set = |title| {
                session_titles::set_with_baseline(AgentKind::Pi, sid, title, baseline.as_deref())
            };
            assert_eq!(
                set("Native Pi name"),
                Err(SetError::Manual("Native Pi name".into()))
            );
            assert!(matches!(
                set("Switch to second task"),
                Err(SetError::Manual(_))
            ));
            session_titles::set_with_baseline(AgentKind::Pi, sid, "Native Pi name", None).unwrap();
            assert!(session_titles::mark_native_synced(
                AgentKind::Pi,
                sid,
                "Native Pi name"
            ));
            set("Switch to second task").unwrap();
            assert_eq!(
                resolve_title(AgentKind::Pi, sid).as_deref(),
                Some("Switch to second task")
            );
            assert_eq!(
                resolve_popup_title(AgentKind::Pi, sid, Some("Cached".into()), &config).as_deref(),
                Some("Switch to second task")
            );
            assert_eq!(
                resolve_list_title(AgentKind::Pi, sid, Some("Cached".into()), &config).as_deref(),
                Some("Switch to second task")
            );
            assert!(super::super::session_titles::clear(AgentKind::Pi, sid));
            assert_eq!(
                resolve_popup_title(AgentKind::Pi, sid, None, &config).as_deref(),
                Some("Native Pi name")
            );
        });
    }

    #[test]
    fn last_writer_wins_isolates_auto_titles_for_codex_claude_and_grok() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("session-titles.json");

        // 1. Codex: threads.title (auto) must not supersede; threads.name (manual) must supersede.
        let codex_home = dir.path().join("codex");
        fs::create_dir_all(&codex_home).unwrap();
        let db = rusqlite::Connection::open(codex_home.join("state_5.sqlite")).unwrap();
        db.execute(
            "CREATE TABLE threads (id TEXT PRIMARY KEY, title TEXT NOT NULL, name TEXT, cwd TEXT NOT NULL)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO threads (id, title, name, cwd) VALUES ('codex-lww', 'First prompt', NULL, '/repo')",
            [],
        )
        .unwrap();
        let codex_cfg = crate::codex_desktop::Config {
            codex_home: codex_home.to_string_lossy().into_owned(),
            ..Default::default()
        };

        // 2. Claude: ai-title must not supersede; custom-title must supersede.
        let claude_path = dir.path().join("claude-lww.jsonl");
        fs::write(
            &claude_path,
            "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hello\"}}\n",
        )
        .unwrap();
        super::super::session_paths::register(
            AgentKind::Claude,
            "claude-lww",
            &claude_path.to_string_lossy(),
            Some(&dir.path().to_string_lossy()),
        )
        .unwrap();

        // 3. Grok: generated_title with title_is_manual=false must not supersede; true must.
        let grok_dir = dir.path().join("grok-lww");
        fs::create_dir_all(&grok_dir).unwrap();
        let grok_hist = grok_dir.join("chat_history.jsonl");
        fs::write(&grok_hist, "{\"role\":\"user\",\"content\":\"hi\"}\n").unwrap();
        fs::write(
            grok_dir.join("summary.json"),
            r#"{"generated_title":"Auto Grok","title_is_manual":false}"#,
        )
        .unwrap();
        super::super::session_paths::register(
            AgentKind::Grok,
            "grok-lww",
            &grok_hist.to_string_lossy(),
            Some(&dir.path().to_string_lossy()),
        )
        .unwrap();

        super::super::session_titles::with_test_file(&store, || {
            // Codex: without explicit override, resolve_title_with_codex_config reads threads.title.
            assert_eq!(
                resolve_title_with_codex_config(AgentKind::Codex, "codex-lww", &codex_cfg)
                    .as_deref(),
                Some("First prompt")
            );
            // Codex: baseline is None while threads.name is NULL.
            assert_eq!(
                manual_native_title(AgentKind::Codex, "codex-lww", &codex_cfg),
                None
            );
            super::super::session_titles::set_with_baseline(
                AgentKind::Codex,
                "codex-lww",
                "Agent Task 1",
                None,
            )
            .unwrap();
            // Async auto-generated threads.title arrives: must NOT supersede.
            db.execute(
                "UPDATE threads SET title = 'Async Auto Codex Title' WHERE id = 'codex-lww'",
                [],
            )
            .unwrap();
            assert_eq!(
                resolve_popup_title(AgentKind::Codex, "codex-lww", None, &codex_cfg).as_deref(),
                Some("Agent Task 1")
            );
            assert_eq!(
                resolve_title_with_codex_config(AgentKind::Codex, "codex-lww", &codex_cfg)
                    .as_deref(),
                Some("Agent Task 1")
            );
            // User manually renames via threads.name: MUST supersede.
            db.execute(
                "UPDATE threads SET name = 'User Codex Rename' WHERE id = 'codex-lww'",
                [],
            )
            .unwrap();
            assert_eq!(
                resolve_popup_title(AgentKind::Codex, "codex-lww", None, &codex_cfg).as_deref(),
                Some("User Codex Rename")
            );
            // Agent switches task with refreshed baseline: explicit wins again.
            let next_base = manual_native_title(AgentKind::Codex, "codex-lww", &codex_cfg);
            assert_eq!(next_base.as_deref(), Some("User Codex Rename"));
            super::super::session_titles::set_with_baseline(
                AgentKind::Codex,
                "codex-lww",
                "Agent Task 2",
                next_base.as_deref(),
            )
            .unwrap();
            assert_eq!(
                resolve_popup_title(AgentKind::Codex, "codex-lww", None, &codex_cfg).as_deref(),
                Some("Agent Task 2")
            );

            // Claude: ai-title does not supersede, custom-title does.
            super::super::session_titles::set_with_baseline(
                AgentKind::Claude,
                "claude-lww",
                "Claude Agent Task",
                None,
            )
            .unwrap();
            fs::OpenOptions::new()
                .append(true)
                .open(&claude_path)
                .unwrap()
                .write_all(b"{\"type\":\"ai-title\",\"aiTitle\":\"Auto Claude Title\"}\n")
                .unwrap();
            assert_eq!(
                resolve_popup_title(AgentKind::Claude, "claude-lww", None, &codex_cfg).as_deref(),
                Some("Claude Agent Task")
            );
            fs::OpenOptions::new()
                .append(true)
                .open(&claude_path)
                .unwrap()
                .write_all(b"{\"type\":\"custom-title\",\"customTitle\":\"Manual Claude Name\"}\n")
                .unwrap();
            assert_eq!(
                resolve_popup_title(AgentKind::Claude, "claude-lww", None, &codex_cfg).as_deref(),
                Some("Manual Claude Name")
            );

            // Grok: auto generated_title does not supersede, manual does.
            super::super::session_titles::set_with_baseline(
                AgentKind::Grok,
                "grok-lww",
                "Grok Agent Task",
                None,
            )
            .unwrap();
            assert_eq!(
                resolve_popup_title(AgentKind::Grok, "grok-lww", None, &codex_cfg).as_deref(),
                Some("Grok Agent Task")
            );
            fs::write(
                grok_dir.join("summary.json"),
                r#"{"generated_title":"Manual Grok Name","title_is_manual":true}"#,
            )
            .unwrap();
            assert_eq!(
                resolve_popup_title(AgentKind::Grok, "grok-lww", None, &codex_cfg).as_deref(),
                Some("Manual Grok Name")
            );
        });
    }

    #[test]
    fn cursor_molten_session_name_reads_daemon_meta_and_search_index_and_guards_traversal() {
        let root = tempfile::tempdir().unwrap();
        let meta_sid = "molten-meta-session-1";
        let index_sid = "molten-index-session-2";
        let daemon_session_dir = root
            .path()
            .join("agent-host-daemon")
            .join("sessions")
            .join(meta_sid);
        fs::create_dir_all(&daemon_session_dir).unwrap();
        fs::write(
            daemon_session_dir.join("meta.json"),
            r#"{"title":"Molten Meta Title","updatedAtMs":1796000200000}"#,
        )
        .unwrap();

        let molten_dir = root.path().join("molten");
        fs::create_dir_all(&molten_dir).unwrap();
        let db = rusqlite::Connection::open(molten_dir.join("molten-search-index.sqlite")).unwrap();
        db.execute(
            "CREATE TABLE sessions (session_id TEXT PRIMARY KEY, title TEXT)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO sessions (session_id, title) VALUES (?1, ?2)",
            [index_sid, "Molten Index Title"],
        )
        .unwrap();

        paths::with_agent_root(AgentKind::Cursor, root.path(), || {
            assert_eq!(
                cursor_session_name(meta_sid).as_deref(),
                Some("Molten Meta Title")
            );
            // Imported session renamed in Cursor 3.33 Molten wins over frozen older `state.vscdb`.
            assert_eq!(
                cursor_session_name_with_vscdb(
                    meta_sid,
                    Some(("Frozen Legacy Vscdb Title".into(), Some(1_700_000_000_000)))
                )
                .as_deref(),
                Some("Molten Meta Title")
            );
            // If `state.vscdb` was updated more recently than `meta.json`, `state.vscdb` wins.
            assert_eq!(
                cursor_session_name_with_vscdb(
                    meta_sid,
                    Some(("Newer Vscdb Title".into(), Some(1_800_000_000_000)))
                )
                .as_deref(),
                Some("Newer Vscdb Title")
            );
            assert_eq!(
                cursor_session_name(index_sid).as_deref(),
                Some("Molten Index Title")
            );
            assert_eq!(cursor_session_name("../escape"), None);
            assert_eq!(cursor_session_name("a/b"), None);
            assert_eq!(cursor_session_name("a\\b"), None);
            assert_eq!(transcript_path(AgentKind::Cursor, "../escape"), None);
        });
    }

    #[test]
    fn cursor_molten_transcript_discovery_covers_backends_and_prefers_newer_mtime() {
        use std::time::{Duration, SystemTime};

        let root = tempfile::tempdir().unwrap();
        let sid_direct = "molten-tx-direct-1";
        let sid_backend = "molten-tx-backend-2";
        let sid_imported = "molten-tx-imported-3";

        let direct_tx = root
            .path()
            .join("agent-host-daemon")
            .join("projects")
            .join("repo-a")
            .join("agent-transcripts")
            .join(sid_direct)
            .join(format!("{sid_direct}.jsonl"));
        fs::create_dir_all(direct_tx.parent().unwrap()).unwrap();
        fs::write(&direct_tx, "{\"role\":\"user\",\"content\":\"hi\"}\n").unwrap();

        let backend_tx = root
            .path()
            .join("agent-host-daemon")
            .join("backends")
            .join("local")
            .join("projects")
            .join("repo-b")
            .join("agent-transcripts")
            .join(sid_backend)
            .join(format!("{sid_backend}.jsonl"));
        fs::create_dir_all(backend_tx.parent().unwrap()).unwrap();
        fs::write(&backend_tx, "{\"role\":\"user\",\"content\":\"hi\"}\n").unwrap();

        // Imported session present in both legacy and Molten project directories: newer mtime wins.
        let legacy_tx = root
            .path()
            .join("projects")
            .join("repo-c")
            .join("agent-transcripts")
            .join(sid_imported)
            .join(format!("{sid_imported}.jsonl"));
        let molten_tx = root
            .path()
            .join("agent-host-daemon")
            .join("projects")
            .join("repo-c")
            .join("agent-transcripts")
            .join(sid_imported)
            .join(format!("{sid_imported}.jsonl"));
        fs::create_dir_all(legacy_tx.parent().unwrap()).unwrap();
        fs::create_dir_all(molten_tx.parent().unwrap()).unwrap();
        fs::write(&legacy_tx, "{}\n").unwrap();
        fs::write(&molten_tx, "{}\n").unwrap();

        let older = SystemTime::now() - Duration::from_secs(120);
        let newer = SystemTime::now();
        fs::OpenOptions::new()
            .write(true)
            .open(&legacy_tx)
            .unwrap()
            .set_modified(older)
            .unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&molten_tx)
            .unwrap()
            .set_modified(newer)
            .unwrap();

        paths::with_agent_root(AgentKind::Cursor, root.path(), || {
            assert_eq!(
                transcript_path(AgentKind::Cursor, sid_direct)
                    .map(|p| fs::canonicalize(p).unwrap()),
                Some(fs::canonicalize(&direct_tx).unwrap())
            );
            assert_eq!(
                transcript_path(AgentKind::Cursor, sid_backend)
                    .map(|p| fs::canonicalize(p).unwrap()),
                Some(fs::canonicalize(&backend_tx).unwrap())
            );
            assert_eq!(
                transcript_path(AgentKind::Cursor, sid_imported)
                    .map(|p| fs::canonicalize(p).unwrap()),
                Some(fs::canonicalize(&molten_tx).unwrap())
            );
        });
    }
}
