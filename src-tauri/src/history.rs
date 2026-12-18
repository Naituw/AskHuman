//! Reply history store: append-only JSONL at `~/.askhuman/history.jsonl` (one entry per line).
//!
//! Recording is a best-effort side channel invoked from the per-request coordinator after a
//! terminal result is produced; it must never affect the main flow (stdout / exit code). Image and
//! reply-file values are stored as paths only (never base64); display is best-effort (a missing
//! file just renders a placeholder). Mutating ops hold a cross-process file lock. Rewrites use an
//! atomic temp-file rename, while full deletion removes the store. Reads tolerate malformed lines.

use crate::models::{ChannelAction, FileAttachment, MessagePrompt, Question};
use crate::paths;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// One question's recorded answer (paths only, no base64).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryAnswer {
    #[serde(default)]
    pub selected_options: Vec<String>,
    #[serde(default)]
    pub user_input: Option<String>,
    /// Saved image file paths (already written to disk by `render_result`).
    #[serde(default)]
    pub images: Vec<String>,
    /// Reply file absolute paths (passed through, not copied).
    #[serde(default)]
    pub files: Vec<String>,
}

/// Names "the same question asked again" for the draft kept from an abandoned ask (spec
/// `popup-draft-on-cancel` D3/D6): the asking session plus the coalescing fingerprint. It is only
/// an identifier and never carries what the user typed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftKey {
    /// `ask_dedup::session_key` of the asker. A draft is only ever loaded into the same session; an
    /// ask with no session key can keep a draft for the history window but never gets one back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_key: Option<String>,
    /// `ask_dedup::coalesce_fingerprint`, so a whats-next / Stop card whose todo queue changed in
    /// between still counts as the same question.
    pub fingerprint: String,
}

/// What the user had typed in an ask when its caller went away (spec `popup-draft-on-cancel`).
/// Lives on the cancel entry of that ask, never in `answers`, which keeps meaning "what was sent".
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryDraft {
    /// Whose question this was. Without it the draft stays readable in the history window but is
    /// never loaded into a new card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<DraftKey>,
    /// One per question, same shape as a sent answer (images and files are paths).
    #[serde(default)]
    pub answers: Vec<HistoryAnswer>,
    /// Notes on passages of the message or the questions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotations: Vec<crate::annotations::UserAnnotation>,
    /// Notes and visual marks on attachments, linked files, or reply images.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_annotations: Vec<crate::annotations::AttachmentAnnotationGroup>,
    /// The request whose card loaded this draft. A draft is loaded at most once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_by: Option<String>,
}

impl HistoryDraft {
    /// Whether the user typed anything worth keeping: a chosen option, text, an image, a reply
    /// file or a note. An empty draft is never stored.
    pub fn has_content(&self) -> bool {
        !self.annotations.is_empty()
            || !self.attachment_annotations.is_empty()
            || self.answers.iter().any(|answer| {
                !answer.selected_options.is_empty()
                    || answer
                        .user_input
                        .as_deref()
                        .is_some_and(|text| !text.trim().is_empty())
                    || !answer.images.is_empty()
                    || !answer.files.is_empty()
            })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WinnerDevice {
    pub kind: String,
    pub name: String,
}

/// How a request that another Mac asked ended, as that Mac told this one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteOutcome {
    /// This Mac answered it (or cancelled it): the entry holds what was sent.
    Answered,
    /// Another device answered it first; what it sent never reached this Mac.
    AnsweredElsewhere,
    /// The origin withdrew it: the Agent went away, or the question was cancelled there.
    Cancelled,
    /// It ran out of time at the origin.
    Expired,
    /// It ended while this Mac could not hear the origin; the reason is unknown.
    Ended,
}

/// Where an entry came from when the request was asked on another Mac (Mac Multiplex) and this Mac only
/// received it. Such an entry keeps the request as this Mac showed it and how it ended, like the history of
/// the iOS app; its `project` is the origin's key namespaced by the origin (`mac:{host_id}:{key}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRecord {
    /// The origin Mac's pairing id.
    pub host_id: String,
    /// The origin's name as this Mac showed it when the request ended.
    pub host_name: String,
    /// The origin's device icon as this Mac showed it when the request ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_icon: Option<String>,
    pub outcome: RemoteOutcome,
    /// The device that answered instead of this Mac (`AnsweredElsewhere`), as the origin named it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

/// One recorded reply (one per request: the winning terminal result).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub winner_device: Option<WinnerDevice>,
    pub id: String,
    pub timestamp_ms: i64,
    /// Unix milliseconds the Agent originally asked the request; absent on legacy entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_at_ms: Option<i64>,
    #[serde(default)]
    pub project: String,
    /// Caller source name (`ASKHUMAN_ENV_SOURCE_NAME`).
    #[serde(default)]
    pub source: String,
    /// Caller agent family (claude/codex/cursor/grok). None when undetected or for
    /// entries recorded before this field existed. For MCP-originated asks the env
    /// carries nothing; the daemon's async process-tree walk backfills the value
    /// before the entry is recorded (best-effort).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_kind: Option<String>,
    /// Native Agent conversation/session id. None for legacy, non-Agent, or calls where the MCP
    /// client could not provide a trustworthy per-call binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_session_id: Option<String>,
    /// Effective session title captured when this entry was recorded. Preserves task context for
    /// multi-task sessions whose title changes later; None for legacy entries or untitled sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    /// Random id owned by one long-lived AskHuman MCP server process. This is only a best-effort
    /// fallback partition when no true Agent session id is available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_instance_id: Option<String>,
    /// Channel id that submitted / cancelled (popup / dingding / feishu / telegram).
    #[serde(default)]
    pub channel: String,
    pub action: ChannelAction,
    #[serde(default)]
    pub is_markdown: bool,
    #[serde(default)]
    pub message: MessagePrompt,
    #[serde(default)]
    pub questions: Vec<Question>,
    /// Per-question answers (empty for a cancel).
    #[serde(default)]
    pub answers: Vec<HistoryAnswer>,
    /// Notes the user wrote on passages of the message, as cleaned by the daemon (quotes whole,
    /// not shortened). Omitted when there are none, so older entries and older builds are unaffected.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotations: Vec<crate::annotations::UserAnnotation>,
    /// Notes and visual marks on attachments, linked files, or reply images, materialized with
    /// baked paths and dimensions for `--show-last` and read-only history replay.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_annotations: Vec<crate::annotations::AttachmentAnnotationGroup>,
    /// What the user had typed when the caller went away (cancel entries only; spec
    /// `popup-draft-on-cancel`). Omitted otherwise, so older entries and older builds are unaffected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<HistoryDraft>,
    /// A non-blocking note that the user has handled.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub r#async: bool,
    /// The note was an Agent's away report.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub away_report: bool,
    /// Acknowledgements carry no reply. Replies retain their original delivery route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_reply: Option<NoteReply>,
    /// Set when another Mac asked this request and this one only received it. Omitted otherwise, so
    /// older entries and older builds are unaffected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<RemoteRecord>,
}

/// The route used when the user responded, before any later queue consumption.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteDelivery {
    Interject,
    Wake,
}

/// A delivered note reply with displayable attachment metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteReply {
    pub delivery: NoteDelivery,
    pub text: String,
    pub attachments: Vec<FileAttachment>,
    pub annotations: Vec<crate::annotations::UserAnnotation>,
}

/// Aggregated project info for the history window's project picker.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectInfo {
    pub key: String,
    pub name: String,
    pub count: usize,
    pub last_ms: i64,
}

/// Current unix time in milliseconds.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Resolve the effective session title at history-recording time (best-effort).
pub fn snapshot_session_title(
    agent_kind: Option<&str>,
    agent_session_id: Option<&str>,
    codex_config: &crate::codex_desktop::Config,
) -> Option<String> {
    let kind = agent_kind.and_then(crate::agents::AgentKind::parse)?;
    let session_id = agent_session_id.map(str::trim).filter(|s| !s.is_empty())?;
    crate::agents::title::resolve_title_with_codex_config(kind, session_id, codex_config)
        .map(|title| title.trim().to_string())
        .filter(|title| !title.is_empty())
}

// ===== Public API (locks + default file path) =====

/// Append one entry (only when `limit > 0`) then trim to the most recent `limit`. When `limit == 0`
/// no new entry is recorded, but existing entries are still trimmed to the limit (i.e. cleared) on
/// the same schedule as a positive limit. Best-effort: errors are ignored.
pub fn record(entry: HistoryEntry, limit: u32) {
    let _guard = lock();
    record_at(&paths::history_file(), entry, limit);
}

/// Load entries (optionally filtered to one project), most recent first.
pub fn load(project: Option<&str>, all: bool) -> Vec<HistoryEntry> {
    load_at(&paths::history_file(), project, all)
}

/// Whether any recorded reply came from a real Agent (`agent_kind` set). A question typed by hand
/// in a terminal carries no Agent family, so it does not count. Used as evidence by the setup
/// wizard's "Agent domain already decided" check.
pub fn has_agent_origin() -> bool {
    has_agent_origin_at(&paths::history_file())
}

/// Recent completed Send entries for a scope: newest-first slice of length ≤ `n`, plus total.
#[derive(Debug, Clone)]
pub struct RecentSends {
    /// Newest first; length ≤ requested `n`.
    pub entries: Vec<HistoryEntry>,
    /// Total matching Send entries in the store for this partition.
    pub total: usize,
}

/// Most recent completed exchanges for one exact native Agent session.
pub fn recent_sends_for_session(agent_kind: &str, session_id: &str, n: usize) -> RecentSends {
    recent_sends_for_session_at(&paths::history_file(), agent_kind, session_id, n)
}

/// Most recent completed exchanges in one MCP-process/project fallback partition.
pub fn recent_sends_for_mcp_instance(
    mcp_instance_id: &str,
    project: &str,
    n: usize,
) -> RecentSends {
    recent_sends_for_mcp_instance_at(&paths::history_file(), mcp_instance_id, project, n)
}

/// Most recent completed exchanges for a project (non-Agent CLI fallback).
pub fn recent_sends_for_project(project: &str, n: usize) -> RecentSends {
    recent_sends_for_project_at(&paths::history_file(), project, n)
}

/// A page of one Agent session's completed exchanges, newest first.
#[derive(Debug, Clone)]
pub struct SendsPage {
    /// At most the requested count.
    pub entries: Vec<HistoryEntry>,
    /// There are matching exchanges older than the last of `entries`.
    pub more: bool,
}

/// Completed exchanges of one exact native Agent session that are older than the cursor, newest first
/// (docs/specs/ios-session-history.md §5.2). The cursor is `(before_ms, before_id)`: an exchange is older when
/// its `(timestamp, id)` is below it, and, without an id, when its timestamp is below `before_ms`. Exchanges
/// are ordered by `(timestamp, id)`, so two answers recorded in the same millisecond are neither skipped nor
/// repeated from one page to the next.
pub fn sends_for_session_before(
    agent_kind: &str,
    session_id: &str,
    before_ms: i64,
    before_id: Option<&str>,
    limit: usize,
) -> SendsPage {
    sends_for_session_before_at(
        &paths::history_file(),
        agent_kind,
        session_id,
        before_ms,
        before_id,
        limit,
    )
}

/// Completed exchanges of one MCP instance + project that are older than the cursor, newest first.
/// Used by desktop inline session history when a local request has an MCP instance id but no native
/// Agent session identity.
pub fn sends_for_mcp_instance_before(
    mcp_instance_id: &str,
    project: &str,
    before_ms: i64,
    before_id: Option<&str>,
    limit: usize,
) -> SendsPage {
    sends_for_mcp_instance_before_at(
        &paths::history_file(),
        mcp_instance_id,
        project,
        before_ms,
        before_id,
        limit,
    )
}

/// One recorded entry by its id, the id of the request it answered; `None` when the store has no such
/// entry (it keeps the most recent few hundred). Whatever the action: a cancelled ask is an entry too.
pub fn entry_by_id(id: &str) -> Option<HistoryEntry> {
    entry_by_id_at(&paths::history_file(), id)
}

fn entry_by_id_at(path: &Path, id: &str) -> Option<HistoryEntry> {
    read_all_at(path).into_iter().find(|entry| entry.id == id)
}

/// Keep what the user had typed on the cancel entry of an abandoned ask (spec
/// `popup-draft-on-cancel` D4). Only a `Cancel` entry of this id that holds no draft yet takes it:
/// no such entry (history off, trimmed away), a reply that was sent, or a draft already there leave
/// the store untouched. Best-effort like recording; returns whether the draft was stored.
pub fn attach_draft(id: &str, draft: HistoryDraft) -> bool {
    let _guard = lock();
    attach_draft_at(&paths::history_file(), id, draft)
}

/// Whether `attach_draft` would take a draft for this id right now: a cancel entry of it that holds
/// none yet. A read-only look, so the popup host can skip writing images that nothing would keep;
/// `attach_draft` still decides under the lock.
pub fn accepts_draft(id: &str) -> bool {
    accepts_draft_at(&paths::history_file(), id)
}

/// Take the newest unclaimed draft that an abandoned ask of the same session and question left,
/// and mark it loaded by `request_id` (spec `popup-draft-on-cancel` D6). A draft is loaded at most
/// once; asking again with the request id that already took it hands the same draft out again.
pub fn claim_draft(session_key: &str, fingerprint: &str, request_id: &str) -> Option<HistoryDraft> {
    let _guard = lock();
    claim_draft_at(&paths::history_file(), session_key, fingerprint, request_id)
}

/// Count completed Send entries in a session with `timestamp_ms` strictly after `after_ms`.
pub fn count_sends_for_session_after(agent_kind: &str, session_id: &str, after_ms: i64) -> usize {
    count_sends_after_at(&paths::history_file(), after_ms, |entry| {
        entry.agent_kind.as_deref() == Some(agent_kind)
            && entry.agent_session_id.as_deref() == Some(session_id)
    })
}

/// Count completed Send entries for an MCP instance partition after `after_ms`.
pub fn count_sends_for_mcp_instance_after(
    mcp_instance_id: &str,
    project: &str,
    after_ms: i64,
) -> usize {
    count_sends_after_at(&paths::history_file(), after_ms, |entry| {
        entry.mcp_instance_id.as_deref() == Some(mcp_instance_id) && entry.project == project
    })
}

/// Count completed Send entries for a project after `after_ms`.
pub fn count_sends_for_project_after(project: &str, after_ms: i64) -> usize {
    count_sends_after_at(&paths::history_file(), after_ms, |entry| {
        entry.project == project
    })
}

/// Distinct projects present in history, most recently active first.
pub fn projects() -> Vec<ProjectInfo> {
    projects_at(&paths::history_file())
}

/// Total number of entries.
pub fn count() -> usize {
    read_all_at(&paths::history_file()).len()
}

/// Message attachments recorded for one entry. `None` means the entry does not exist; an entry
/// without attachments yields an empty list. The history window's preview commands use this to
/// decide which files a window may read, so it sits on the command hot path: the parsed index is
/// reused until the file's fingerprint changes and a repeat call costs one `stat`.
pub fn attachment_files(id: &str) -> Option<Vec<FileAttachment>> {
    static INDEX: Mutex<AttachmentIndex> = Mutex::new(AttachmentIndex::new());
    INDEX.lock().ok()?.lookup(&paths::history_file(), id)
}

/// Trim to the most recent `limit` entries (`limit == 0` clears all). Returns the remaining entry
/// count.
pub fn trim(limit: u32) -> usize {
    let _guard = lock();
    trim_at(&paths::history_file(), limit)
}

/// Delete the exact entry ids selected by the history UI. Unlike best-effort recording, this is a
/// user-initiated destructive operation and therefore reports lock/read/write failures.
pub fn delete_ids(ids: &[String]) -> io::Result<usize> {
    if ids.is_empty() {
        return Ok(0);
    }
    let _guard = lock_strict()?;
    delete_ids_at(&paths::history_file(), ids)
}

/// Clear every valid history entry and return how many were removed. The record of how session
/// titles changed goes with them: it is part of the same history.
pub fn clear_all() -> io::Result<usize> {
    let _guard = lock_strict()?;
    let removed = clear_all_at(&paths::history_file())?;
    crate::agents::title_history::clear_all()?;
    Ok(removed)
}

// ===== Core logic (path-parameterized, lock-free; unit-testable) =====

fn record_at(path: &Path, entry: HistoryEntry, limit: u32) {
    let mut entries = read_all_at(path);
    // limit == 0 stops recording new entries, but existing ones are still trimmed to the limit
    // (i.e. cleared) on the same schedule as a positive limit. Skip touching disk when there is
    // nothing to add and nothing to clear.
    if limit > 0 && !entries.iter().any(|saved| saved.id == entry.id) {
        entries.push(entry);
    } else if entries.is_empty() {
        return;
    }
    trim_vec(&mut entries, limit as usize);
    let _ = write_all_at(path, &entries);
}

/// The one rule for who may take a draft: the cancel entry of the abandoned ask, once.
fn takes_draft(entry: &HistoryEntry) -> bool {
    entry.action == ChannelAction::Cancel && entry.draft.is_none()
}

fn accepts_draft_at(path: &Path, id: &str) -> bool {
    read_all_strict_at(path)
        .ok()
        .and_then(|entries| entries.into_iter().find(|entry| entry.id == id))
        .is_some_and(|entry| takes_draft(&entry))
}

fn attach_draft_at(path: &Path, id: &str, draft: HistoryDraft) -> bool {
    if !draft.has_content() {
        return false;
    }
    // A read that fails must not turn into a rewrite of whatever could be read.
    let Ok(mut entries) = read_all_strict_at(path) else {
        return false;
    };
    let Some(entry) = entries.iter_mut().find(|entry| entry.id == id) else {
        return false;
    };
    if !takes_draft(entry) {
        return false;
    }
    entry.draft = Some(draft);
    write_all_at(path, &entries).is_ok()
}

fn claim_draft_at(
    path: &Path,
    session_key: &str,
    fingerprint: &str,
    request_id: &str,
) -> Option<HistoryDraft> {
    let mut entries = read_all_strict_at(path).ok()?;
    let belongs = |draft: &HistoryDraft| {
        draft.key.as_ref().is_some_and(|key| {
            key.session_key.as_deref() == Some(session_key) && key.fingerprint == fingerprint
        })
    };
    // Entries are in append order: the newest one comes last.
    if let Some(draft) = entries
        .iter()
        .rev()
        .filter_map(|entry| entry.draft.as_ref())
        .find(|draft| belongs(draft) && draft.claimed_by.as_deref() == Some(request_id))
    {
        return Some(draft.clone());
    }
    let entry = entries.iter_mut().rev().find(|entry| {
        entry.id != request_id
            && entry
                .draft
                .as_ref()
                .is_some_and(|draft| belongs(draft) && draft.claimed_by.is_none())
    })?;
    let draft = entry.draft.as_mut()?;
    draft.claimed_by = Some(request_id.to_string());
    let claimed = draft.clone();
    write_all_at(path, &entries).ok()?;
    Some(claimed)
}

/// Whether the entry records a reply to one of this Mac's own requests. What another Mac asked and this one only
/// received is listed in the History window like the rest, yet no Agent here got a reply to it: the lookups
/// that stand for what this Mac's Agents received or did leave it out.
pub(crate) fn is_own(entry: &HistoryEntry) -> bool {
    entry.remote.is_none()
}

fn has_agent_origin_at(path: &Path) -> bool {
    read_all_at(path).iter().any(|entry| {
        is_own(entry)
            && entry
                .agent_kind
                .as_deref()
                .is_some_and(|kind| !kind.trim().is_empty())
    })
}

fn load_at(path: &Path, project: Option<&str>, all: bool) -> Vec<HistoryEntry> {
    let mut entries = read_all_at(path);
    if !all {
        let key = project.unwrap_or("");
        entries.retain(|e| e.project == key);
    }
    entries.sort_by_key(|e| std::cmp::Reverse(e.timestamp_ms));
    entries
}

fn recent_sends_at(
    path: &Path,
    n: usize,
    predicate: impl Fn(&HistoryEntry) -> bool,
) -> RecentSends {
    let mut matching: Vec<HistoryEntry> = read_all_at(path)
        .into_iter()
        .filter(|entry| {
            is_own(entry)
                && !entry.r#async
                && entry.action == ChannelAction::Send
                && predicate(entry)
        })
        .collect();
    matching.sort_by_key(|entry| std::cmp::Reverse(entry.timestamp_ms));
    let total = matching.len();
    if n == 0 {
        return RecentSends {
            entries: Vec::new(),
            total,
        };
    }
    matching.truncate(n);
    RecentSends {
        entries: matching,
        total,
    }
}

fn recent_sends_for_session_at(
    path: &Path,
    agent_kind: &str,
    session_id: &str,
    n: usize,
) -> RecentSends {
    recent_sends_at(path, n, |entry| {
        entry.agent_kind.as_deref() == Some(agent_kind)
            && entry.agent_session_id.as_deref() == Some(session_id)
    })
}

fn recent_sends_for_mcp_instance_at(
    path: &Path,
    mcp_instance_id: &str,
    project: &str,
    n: usize,
) -> RecentSends {
    recent_sends_at(path, n, |entry| {
        entry.mcp_instance_id.as_deref() == Some(mcp_instance_id) && entry.project == project
    })
}

fn sends_for_session_before_at(
    path: &Path,
    agent_kind: &str,
    session_id: &str,
    before_ms: i64,
    before_id: Option<&str>,
    limit: usize,
) -> SendsPage {
    sends_before_at(path, before_ms, before_id, limit, |entry| {
        entry.agent_kind.as_deref() == Some(agent_kind)
            && entry.agent_session_id.as_deref() == Some(session_id)
    })
}

fn sends_for_mcp_instance_before_at(
    path: &Path,
    mcp_instance_id: &str,
    project: &str,
    before_ms: i64,
    before_id: Option<&str>,
    limit: usize,
) -> SendsPage {
    sends_before_at(path, before_ms, before_id, limit, |entry| {
        entry.mcp_instance_id.as_deref() == Some(mcp_instance_id) && entry.project == project
    })
}

fn sends_before_at(
    path: &Path,
    before_ms: i64,
    before_id: Option<&str>,
    limit: usize,
    predicate: impl Fn(&HistoryEntry) -> bool,
) -> SendsPage {
    let older = |entry: &HistoryEntry| match before_id {
        Some(id) => (entry.timestamp_ms, entry.id.as_str()) < (before_ms, id),
        None => entry.timestamp_ms < before_ms,
    };
    let mut matching: Vec<HistoryEntry> = read_all_at(path)
        .into_iter()
        .filter(|entry| {
            is_own(entry) && entry.action == ChannelAction::Send && predicate(entry) && older(entry)
        })
        .collect();
    matching.sort_by(|a, b| (b.timestamp_ms, b.id.as_str()).cmp(&(a.timestamp_ms, a.id.as_str())));
    let more = matching.len() > limit;
    matching.truncate(limit);
    SendsPage {
        entries: matching,
        more,
    }
}

fn recent_sends_for_project_at(path: &Path, project: &str, n: usize) -> RecentSends {
    recent_sends_at(path, n, |entry| entry.project == project)
}

fn count_sends_after_at(
    path: &Path,
    after_ms: i64,
    predicate: impl Fn(&HistoryEntry) -> bool,
) -> usize {
    read_all_at(path)
        .into_iter()
        .filter(|entry| {
            is_own(entry)
                && !entry.r#async
                && entry.action == ChannelAction::Send
                && entry.timestamp_ms > after_ms
                && predicate(entry)
        })
        .count()
}

fn projects_at(path: &Path) -> Vec<ProjectInfo> {
    let entries = read_all_at(path);
    let mut map: HashMap<String, (usize, i64)> = HashMap::new();
    // The Mac that asked a remote project, from its newest entry: two Macs may both have an `app`.
    let mut hosts: HashMap<String, (i64, String)> = HashMap::new();
    for e in &entries {
        let slot = map.entry(e.project.clone()).or_insert((0, 0));
        slot.0 += 1;
        if e.timestamp_ms > slot.1 {
            slot.1 = e.timestamp_ms;
        }
        if let Some(remote) = &e.remote {
            let newest = hosts
                .get(&e.project)
                .is_none_or(|(timestamp, _)| e.timestamp_ms >= *timestamp);
            if newest {
                hosts.insert(
                    e.project.clone(),
                    (e.timestamp_ms, remote.host_name.clone()),
                );
            }
        }
    }
    let mut out: Vec<ProjectInfo> = map
        .into_iter()
        .map(|(key, (count, last_ms))| {
            let name = crate::project::display_name(&key);
            ProjectInfo {
                name: match hosts.get(&key) {
                    Some((_, host)) if !host.is_empty() => format!("{name} · {host}"),
                    _ => name,
                },
                key,
                count,
                last_ms,
            }
        })
        .collect();
    out.sort_by_key(|p| std::cmp::Reverse(p.last_ms));
    out
}

fn trim_at(path: &Path, limit: u32) -> usize {
    let mut entries = read_all_at(path);
    trim_vec(&mut entries, limit as usize);
    let _ = write_all_at(path, &entries);
    entries.len()
}

fn delete_ids_at(path: &Path, ids: &[String]) -> io::Result<usize> {
    if ids.is_empty() {
        return Ok(0);
    }
    let ids: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let text = read_text_strict_at(path)?;
    let mut output = String::with_capacity(text.len());
    let mut deleted = 0;
    for line in text.split_inclusive('\n') {
        let json = line.strip_suffix('\n').unwrap_or(line);
        let json = json.strip_suffix('\r').unwrap_or(json);
        let matches = serde_json::from_str::<HistoryEntry>(json)
            .map(|entry| ids.contains(entry.id.as_str()))
            .unwrap_or(false);
        if matches {
            deleted += 1;
        } else {
            output.push_str(line);
        }
    }
    if deleted > 0 {
        write_bytes_at(path, output.as_bytes())?;
    }
    Ok(deleted)
}

fn clear_all_at(path: &Path) -> io::Result<usize> {
    let count = read_all_strict_at(path)?.len();
    match std::fs::remove_file(path) {
        Ok(()) => Ok(count),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(error),
    }
}

/// Keep only the most recent `limit` entries (entries are in append order: oldest first);
/// `limit == 0` drops them all.
fn trim_vec(entries: &mut Vec<HistoryEntry>, limit: usize) {
    if entries.len() > limit {
        let drop = entries.len() - limit;
        entries.drain(0..drop);
    }
}

fn read_all_at(path: &Path) -> Vec<HistoryEntry> {
    read_all_strict_at(path).unwrap_or_default()
}

fn read_all_strict_at(path: &Path) -> io::Result<Vec<HistoryEntry>> {
    let text = read_text_strict_at(path)?;
    Ok(text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<HistoryEntry>(l).ok())
        .collect())
}

fn read_text_strict_at(path: &Path) -> io::Result<String> {
    Ok(match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    })
}

/// What identifies one version of the history file. Writers replace it by rename, so the inode
/// (where the platform has one) catches rewrites that keep both length and mtime.
type Fingerprint = (u64, Option<SystemTime>, u64);

fn fingerprint(path: &Path) -> Option<Fingerprint> {
    let meta = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    let inode = {
        use std::os::unix::fs::MetadataExt;
        meta.ino()
    };
    #[cfg(not(unix))]
    let inode = 0;
    Some((meta.len(), meta.modified().ok(), inode))
}

/// Entry id -> message attachments, rebuilt only when the history file changes.
struct AttachmentIndex {
    source: Option<(PathBuf, Option<Fingerprint>)>,
    entries: Option<HashMap<String, Vec<FileAttachment>>>,
}

impl AttachmentIndex {
    const fn new() -> Self {
        Self {
            source: None,
            entries: None,
        }
    }

    fn lookup(&mut self, path: &Path, id: &str) -> Option<Vec<FileAttachment>> {
        // Fingerprint first, then read: a write in between only makes the next lookup rebuild.
        let print = fingerprint(path);
        let fresh = matches!(&self.source, Some((cached, cached_print))
            if cached == path && *cached_print == print);
        if !fresh {
            self.entries = Some(
                read_all_at(path)
                    .into_iter()
                    .map(|entry| {
                        let mut files = entry.message.files;
                        if let Some(reply) = entry.note_reply {
                            files.extend(reply.attachments);
                        }
                        (entry.id, files)
                    })
                    .collect(),
            );
            self.source = Some((path.to_path_buf(), print));
        }
        self.entries.as_ref()?.get(id).cloned()
    }
}

fn write_all_at(path: &Path, entries: &[HistoryEntry]) -> std::io::Result<()> {
    let mut buf = String::new();
    for e in entries {
        if let Ok(line) = serde_json::to_string(e) {
            buf.push_str(&line);
            buf.push('\n');
        }
    }
    write_bytes_at(path, buf.as_bytes())
}

fn write_bytes_at(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("jsonl.tmp-{}", uuid::Uuid::new_v4()));
    std::fs::write(&tmp, bytes)?;
    harden(&tmp);
    std::fs::rename(&tmp, path)?;
    harden(path);
    Ok(())
}

/// Restrict the history file to owner read/write (0600) on Unix; no-op elsewhere.
#[cfg(unix)]
fn harden(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.permissions().mode() & 0o777 != 0o600 {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
    }
}
#[cfg(not(unix))]
fn harden(_path: &Path) {}

// ===== Cross-process write lock =====

/// Acquire an exclusive (blocking) advisory lock for the duration of a write. Released on drop.
fn lock() -> Option<crate::file_lock::FileLock> {
    lock_strict().ok()
}

fn lock_strict() -> io::Result<crate::file_lock::FileLock> {
    crate::file_lock::FileLock::exclusive(&paths::history_lock())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn entry(id: &str, project: &str, ts: i64) -> HistoryEntry {
        HistoryEntry {
            winner_device: None,
            id: id.to_string(),
            timestamp_ms: ts,
            asked_at_ms: None,
            project: project.to_string(),
            source: "the Loop".to_string(),
            agent_kind: None,
            agent_session_id: None,
            session_title: None,
            mcp_instance_id: None,
            channel: "popup".to_string(),
            action: ChannelAction::Send,
            is_markdown: true,
            message: MessagePrompt::default(),
            questions: Vec::new(),
            answers: Vec::new(),
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            draft: None,
            r#async: false,
            away_report: false,
            note_reply: None,
            remote: None,
        }
    }

    #[test]
    fn asked_at_ms_field_is_additive() {
        let legacy = serde_json::json!({"id": "old", "timestampMs": 200, "action": "send"});
        let parsed: HistoryEntry = serde_json::from_value(legacy).unwrap();
        assert_eq!(parsed.asked_at_ms, None);
        let serialized = serde_json::to_value(&parsed).unwrap();
        assert!(serialized.get("askedAtMs").is_none());

        let mut dated = parsed;
        dated.asked_at_ms = Some(150);
        let serialized = serde_json::to_value(&dated).unwrap();
        assert_eq!(serialized["askedAtMs"], 150);
        let roundtrip: HistoryEntry = serde_json::from_value(serialized).unwrap();
        assert_eq!(roundtrip.asked_at_ms, Some(150));
    }

    #[test]
    fn session_title_field_is_additive() {
        let legacy = serde_json::json!({"id": "old", "timestampMs": 1, "action": "send"});
        let parsed: HistoryEntry = serde_json::from_value(legacy).unwrap();
        assert_eq!(parsed.session_title, None);
        let serialized = serde_json::to_value(&parsed).unwrap();
        assert!(serialized.get("sessionTitle").is_none());

        let mut titled = parsed;
        titled.session_title = Some("Fix push duplicates".into());
        let serialized = serde_json::to_value(&titled).unwrap();
        assert_eq!(serialized["sessionTitle"], "Fix push duplicates");
        let roundtrip: HistoryEntry = serde_json::from_value(serialized).unwrap();
        assert_eq!(
            roundtrip.session_title.as_deref(),
            Some("Fix push duplicates")
        );
    }

    #[test]
    fn away_report_history_field_is_additive() {
        let legacy =
            serde_json::json!({"id": "old", "timestampMs": 1, "action": "send", "async": true});
        let mut note: HistoryEntry = serde_json::from_value(legacy).unwrap();
        assert!(note.r#async);
        assert!(!note.away_report);
        let ordinary = serde_json::to_value(&note).unwrap();
        assert!(ordinary.get("awayReport").is_none());

        note.away_report = true;
        let marked = serde_json::to_value(&note).unwrap();
        assert_eq!(marked["awayReport"], true);
        let read: HistoryEntry = serde_json::from_value(marked).unwrap();
        assert!(read.away_report);
    }

    #[test]
    fn handled_notes_are_visible_in_history_but_skipped_by_show_last() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let ordinary = entry("ask", "/p", 1);
        let legacy = serde_json::to_value(&ordinary).unwrap();
        assert!(legacy.get("async").is_none());
        assert!(legacy.get("noteReply").is_none());
        let back: HistoryEntry = serde_json::from_value(legacy).unwrap();
        assert!(!back.r#async);
        assert!(back.note_reply.is_none());
        record_at(&path, ordinary, 10);
        let mut note = entry("note", "/p", 2);
        note.r#async = true;
        note.note_reply = Some(NoteReply {
            delivery: NoteDelivery::Interject,
            text: "reply".into(),
            attachments: vec![attachment("/tmp/reply.txt")],
            annotations: Vec::new(),
        });
        record_at(&path, note, 10);
        assert_eq!(load_at(&path, Some("/p"), false)[0].id, "note");
        assert_eq!(
            recent_sends_for_project_at(&path, "/p", 1).entries[0].id,
            "ask"
        );
        assert_eq!(count_sends_after_at(&path, 0, |_| true), 1);
        assert_eq!(
            AttachmentIndex::new().lookup(&path, "note").unwrap()[0].path,
            "/tmp/reply.txt"
        );
    }

    #[test]
    fn a_restored_request_does_not_append_its_history_again() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("same", "/project", 1), 200);
        record_at(&path, entry("same", "/project", 2), 200);
        let saved = read_all_at(&path);
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].timestamp_ms, 1);
    }

    #[test]
    fn roundtrip_and_order() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("a", "/p", 1), 200);
        record_at(&path, entry("b", "/p", 2), 200);
        let loaded = load_at(&path, Some("/p"), false);
        assert_eq!(loaded.len(), 2);
        // Most recent first.
        assert_eq!(loaded[0].id, "b");
        assert_eq!(loaded[1].id, "a");
    }

    /// Notes on the message are kept whole next to the answer; entries without notes write no
    /// key, and a line recorded before the field existed still reads (spec message-annotations E1).
    #[test]
    fn annotations_are_stored_whole_and_older_lines_still_read() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let mut with_notes = entry("with", "/p", 1);
        with_notes.annotations = vec![crate::annotations::UserAnnotation {
            quote: "q".repeat(500),
            note: "why?".into(),
        }];
        record_at(&path, with_notes, 200);
        record_at(&path, entry("plain", "/p", 2), 200);

        let loaded = load_at(&path, Some("/p"), false);
        let plain = &loaded[0];
        let with = &loaded[1];
        assert!(plain.annotations.is_empty());
        assert_eq!(with.annotations[0].quote.chars().count(), 500);
        assert_eq!(with.annotations[0].note, "why?");

        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].contains("\"annotations\""));
        assert!(!lines[1].contains("annotations"));

        let legacy = r#"{"id":"old","timestampMs":3,"action":"send"}"#;
        let parsed: HistoryEntry = serde_json::from_str(legacy).unwrap();
        assert!(parsed.annotations.is_empty());
    }

    fn cancel_entry(id: &str, ts: i64) -> HistoryEntry {
        let mut cancelled = entry(id, "/p", ts);
        cancelled.action = ChannelAction::Cancel;
        cancelled.channel = "caller".to_string();
        cancelled
    }

    fn draft_of(session: Option<&str>, fingerprint: &str, text: &str) -> HistoryDraft {
        HistoryDraft {
            key: Some(DraftKey {
                session_key: session.map(str::to_string),
                fingerprint: fingerprint.to_string(),
            }),
            answers: vec![HistoryAnswer {
                user_input: Some(text.to_string()),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn stored_draft(path: &Path, id: &str) -> Option<HistoryDraft> {
        read_all_at(path)
            .into_iter()
            .find(|saved| saved.id == id)?
            .draft
    }

    /// What the user typed rides on the cancel entry of that request and nowhere else: `answers`
    /// keeps meaning "what was sent" (spec popup-draft-on-cancel D3).
    #[test]
    fn a_draft_rides_on_the_cancel_entry_and_leaves_the_answers_alone() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, cancel_entry("gone", 1), 200);

        assert!(attach_draft_at(
            &path,
            "gone",
            draft_of(Some("sid:a"), "f", "half a thought")
        ));

        let saved = read_all_at(&path).remove(0);
        assert!(
            saved.answers.is_empty(),
            "the cancel entry still has no answers"
        );
        let draft = saved.draft.expect("draft");
        assert_eq!(
            draft.answers[0].user_input.as_deref(),
            Some("half a thought")
        );
        assert_eq!(draft.key.unwrap().session_key.as_deref(), Some("sid:a"));
        assert_eq!(draft.claimed_by, None);
    }

    #[test]
    fn a_draft_only_goes_on_a_cancel_entry_that_has_none_and_only_when_it_holds_something() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("sent", "/p", 1), 200);
        record_at(&path, cancel_entry("gone", 2), 200);

        let typed = || draft_of(Some("sid:a"), "f", "x");
        assert!(
            !attach_draft_at(&path, "sent", typed()),
            "a reply that was sent has nothing abandoned"
        );
        assert!(
            !attach_draft_at(&path, "unknown", typed()),
            "no entry: history off, or trimmed away"
        );
        assert!(
            !attach_draft_at(&path, "gone", draft_of(Some("sid:a"), "f", "  ")),
            "nothing typed"
        );
        assert!(attach_draft_at(&path, "gone", typed()));
        assert!(
            !attach_draft_at(&path, "gone", draft_of(Some("sid:a"), "f", "second")),
            "the first draft stays"
        );

        let kept = stored_draft(&path, "gone").unwrap();
        assert_eq!(kept.answers[0].user_input.as_deref(), Some("x"));
        assert!(stored_draft(&path, "sent").is_none());
    }

    /// The host asks before it writes images, with the same rule `attach_draft` applies.
    #[test]
    fn a_draft_is_welcome_only_where_attaching_would_take_it() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        assert!(!accepts_draft_at(&path, "gone"), "no history file");
        record_at(&path, entry("sent", "/p", 1), 200);
        record_at(&path, cancel_entry("gone", 2), 200);
        assert!(!accepts_draft_at(&path, "sent"));
        assert!(!accepts_draft_at(&path, "unknown"));
        assert!(accepts_draft_at(&path, "gone"));
        assert!(attach_draft_at(
            &path,
            "gone",
            draft_of(Some("sid:a"), "f", "x")
        ));
        assert!(!accepts_draft_at(&path, "gone"), "it already holds one");
    }

    #[test]
    fn what_counts_as_something_typed() {
        let mut draft = HistoryDraft::default();
        assert!(!draft.has_content());
        draft.answers = vec![HistoryAnswer::default()];
        assert!(!draft.has_content(), "an untouched question");
        for answer in [
            HistoryAnswer {
                selected_options: vec!["Yes".into()],
                ..Default::default()
            },
            HistoryAnswer {
                user_input: Some("text".into()),
                ..Default::default()
            },
            HistoryAnswer {
                images: vec!["/tmp/a.png".into()],
                ..Default::default()
            },
            HistoryAnswer {
                files: vec!["/tmp/a.txt".into()],
                ..Default::default()
            },
        ] {
            draft.answers = vec![answer];
            assert!(draft.has_content());
        }
        draft.answers = vec![HistoryAnswer {
            user_input: Some(" \n".into()),
            ..Default::default()
        }];
        assert!(!draft.has_content(), "blank text is not something typed");
        draft.annotations = vec![crate::annotations::UserAnnotation {
            quote: "q".into(),
            note: "n".into(),
        }];
        assert!(draft.has_content(), "a note alone is something");
    }

    /// Entries without a draft write no key, later rewrites keep a draft, and a line from before
    /// the field existed still reads.
    #[test]
    fn a_draft_is_written_only_where_there_is_one_and_older_lines_still_read() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, cancel_entry("gone", 1), 200);
        record_at(&path, entry("plain", "/p", 2), 200);
        assert!(attach_draft_at(
            &path,
            "gone",
            draft_of(Some("sid:a"), "f", "x")
        ));
        record_at(&path, entry("later", "/p", 3), 200);
        assert_eq!(trim_at(&path, 200), 3);

        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].contains("\"draft\""));
        assert!(lines[0].contains("\"sessionKey\":\"sid:a\""));
        assert!(!lines[0].contains("claimedBy"), "unclaimed writes no key");
        assert!(!lines[1].contains("draft") && !lines[2].contains("draft"));

        let legacy = r#"{"id":"old","timestampMs":3,"action":"cancel"}"#;
        let parsed: HistoryEntry = serde_json::from_str(legacy).unwrap();
        assert!(parsed.draft.is_none());
    }

    /// Spec popup-draft-on-cancel D6: the newest draft of the same session and question, once.
    #[test]
    fn a_draft_is_claimed_newest_first_and_only_once() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        for (id, ts, text) in [("older", 1, "first try"), ("newer", 2, "second try")] {
            record_at(&path, cancel_entry(id, ts), 200);
            assert!(attach_draft_at(
                &path,
                id,
                draft_of(Some("sid:a"), "f", text)
            ));
        }

        let first = claim_draft_at(&path, "sid:a", "f", "r1").unwrap();
        assert_eq!(first.answers[0].user_input.as_deref(), Some("second try"));
        let second = claim_draft_at(&path, "sid:a", "f", "r2").unwrap();
        assert_eq!(second.answers[0].user_input.as_deref(), Some("first try"));
        assert!(
            claim_draft_at(&path, "sid:a", "f", "r3").is_none(),
            "each draft loads once"
        );

        // The request that already took one gets the same draft again, and nothing else is used up.
        let again = claim_draft_at(&path, "sid:a", "f", "r1").unwrap();
        assert_eq!(again.answers[0].user_input.as_deref(), Some("second try"));
        let newer = stored_draft(&path, "newer").unwrap();
        let older = stored_draft(&path, "older").unwrap();
        assert_eq!(newer.claimed_by.as_deref(), Some("r1"));
        assert_eq!(older.claimed_by.as_deref(), Some("r2"));
    }

    #[test]
    fn a_draft_only_goes_back_to_the_same_session_and_the_same_question() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, cancel_entry("gone", 1), 200);
        assert!(attach_draft_at(
            &path,
            "gone",
            draft_of(Some("sid:a"), "f", "x")
        ));
        record_at(&path, cancel_entry("anonymous", 2), 200);
        assert!(attach_draft_at(
            &path,
            "anonymous",
            draft_of(None, "g", "y")
        ));

        assert!(
            claim_draft_at(&path, "sid:b", "f", "r").is_none(),
            "another session"
        );
        assert!(
            claim_draft_at(&path, "sid:a", "g", "r").is_none(),
            "another question"
        );
        assert!(
            claim_draft_at(&path, "mcp:a", "f", "r").is_none(),
            "another kind of session key"
        );
        assert!(
            claim_draft_at(&path, "", "g", "r").is_none(),
            "a draft without a session key is never handed out"
        );
        assert_eq!(stored_draft(&path, "gone").unwrap().claimed_by, None);
        assert_eq!(stored_draft(&path, "anonymous").unwrap().claimed_by, None);

        assert!(claim_draft_at(&path, "sid:a", "f", "r").is_some());
    }

    #[test]
    fn a_request_never_takes_the_draft_of_its_own_entry() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, cancel_entry("r", 1), 200);
        assert!(attach_draft_at(
            &path,
            "r",
            draft_of(Some("sid:a"), "f", "x")
        ));

        assert!(claim_draft_at(&path, "sid:a", "f", "r").is_none());
        assert!(claim_draft_at(&path, "sid:a", "f", "other").is_some());
    }

    /// Drafts follow the history's own capacity and deletion rules (spec D8): no second store.
    #[test]
    fn the_draft_goes_with_its_entry_when_history_is_trimmed_or_deleted() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        for (id, ts) in [("a", 1), ("b", 2), ("c", 3)] {
            record_at(&path, cancel_entry(id, ts), 200);
            assert!(attach_draft_at(&path, id, draft_of(Some("sid:a"), "f", id)));
        }

        assert_eq!(trim_at(&path, 2), 2);
        assert!(stored_draft(&path, "a").is_none());
        assert_eq!(delete_ids_at(&path, &["b".to_string()]).unwrap(), 1);
        assert!(stored_draft(&path, "b").is_none());

        let left = claim_draft_at(&path, "sid:a", "f", "r1").unwrap();
        assert_eq!(left.answers[0].user_input.as_deref(), Some("c"));
        assert!(claim_draft_at(&path, "sid:a", "f", "r2").is_none());
    }

    /// `--show-last`, the session's recent answers and iOS history read `Send` entries only, so a
    /// draft on a cancel entry can never be mistaken for something the user sent.
    #[test]
    fn a_draft_never_shows_up_as_a_sent_exchange() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let mut gone = in_session(cancel_entry("gone", 1), "codex", "s1");
        gone.draft = Some(draft_of(Some("sid:s1"), "f", "typed"));
        record_at(&path, gone, 200);
        record_at(
            &path,
            in_session(entry("sent", "/p", 2), "codex", "s1"),
            200,
        );

        let recent = recent_sends_for_session_at(&path, "codex", "s1", 10);
        let ids: Vec<&str> = recent.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["sent"]);
        assert!(recent.entries.iter().all(|e| e.draft.is_none()));
    }

    #[test]
    fn agent_origin_needs_a_non_blank_agent_kind() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        assert!(!has_agent_origin_at(&path), "no history file");
        // A question typed by hand in a terminal has no Agent family.
        record_at(&path, entry("manual", "/p", 1), 200);
        assert!(!has_agent_origin_at(&path));
        let mut blank = entry("blank", "/p", 2);
        blank.agent_kind = Some("  ".to_string());
        record_at(&path, blank, 200);
        assert!(
            !has_agent_origin_at(&path),
            "a blank family is not evidence"
        );
        let mut real = entry("real", "/p", 3);
        real.agent_kind = Some("codex".to_string());
        record_at(&path, real, 200);
        assert!(has_agent_origin_at(&path));
    }

    #[test]
    fn agent_binding_fields_roundtrip_and_legacy_lines() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let mut e = entry("a", "/p", 1);
        e.agent_kind = Some("cursor".to_string());
        e.agent_session_id = Some("conversation-1".to_string());
        e.mcp_instance_id = Some("instance-1".to_string());
        record_at(&path, e, 200);
        // Legacy line without the field parses with agent_kind == None.
        record_at(&path, entry("b", "/p", 2), 200);
        let loaded = load_at(&path, Some("/p"), false);
        assert_eq!(loaded[0].agent_kind, None);
        assert_eq!(loaded[0].agent_session_id, None);
        assert_eq!(loaded[0].mcp_instance_id, None);
        assert_eq!(loaded[1].agent_kind.as_deref(), Some("cursor"));
        assert_eq!(
            loaded[1].agent_session_id.as_deref(),
            Some("conversation-1")
        );
        assert_eq!(loaded[1].mcp_instance_id.as_deref(), Some("instance-1"));
        // None is omitted from the serialized line (keeps legacy shape).
        let raw = std::fs::read_to_string(&path).unwrap();
        assert_eq!(raw.matches("agentKind").count(), 1);
        assert_eq!(raw.matches("agentSessionId").count(), 1);
        assert_eq!(raw.matches("mcpInstanceId").count(), 1);
    }

    #[test]
    fn newest_send_queries_use_exact_partitions_and_ignore_cancel() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        // The id of the newest completed Send in a partition, if the partition has one.
        let newest = |sends: RecentSends| sends.entries.first().map(|entry| entry.id.clone());

        let mut first = entry("first", "/p", 1);
        first.agent_kind = Some("codex".into());
        first.agent_session_id = Some("s1".into());
        first.mcp_instance_id = Some("m1".into());
        record_at(&path, first, 200);

        let mut cancelled = entry("cancelled", "/p", 2);
        cancelled.agent_kind = Some("codex".into());
        cancelled.agent_session_id = Some("s1".into());
        cancelled.mcp_instance_id = Some("m1".into());
        cancelled.action = ChannelAction::Cancel;
        record_at(&path, cancelled, 200);

        let mut other_session = entry("other", "/p", 3);
        other_session.agent_kind = Some("codex".into());
        other_session.agent_session_id = Some("s2".into());
        other_session.mcp_instance_id = Some("m1".into());
        record_at(&path, other_session, 200);

        assert_eq!(
            newest(recent_sends_for_session_at(&path, "codex", "s1", 1)).as_deref(),
            Some("first")
        );
        assert_eq!(
            newest(recent_sends_for_mcp_instance_at(&path, "m1", "/p", 1)).as_deref(),
            Some("other")
        );
        assert_eq!(
            newest(recent_sends_for_project_at(&path, "/p", 1)).as_deref(),
            Some("other")
        );

        // Exact Agent partitions include both kind and native session id.
        assert_eq!(
            newest(recent_sends_for_session_at(&path, "cursor", "s1", 1)),
            None
        );
        assert_eq!(
            newest(recent_sends_for_session_at(&path, "codex", "missing", 1)),
            None
        );
        // MCP fallback partitions include both process instance and project.
        assert_eq!(
            newest(recent_sends_for_mcp_instance_at(&path, "m1", "/other", 1)),
            None
        );
        assert_eq!(
            newest(recent_sends_for_mcp_instance_at(&path, "m2", "/p", 1)),
            None
        );
        assert_eq!(
            newest(recent_sends_for_project_at(&path, "/other", 1)),
            None
        );

        // A restarted MCP process in the same project cannot see the previous instance partition.
        let mut restarted = entry("restarted", "/p", 4);
        restarted.mcp_instance_id = Some("m2".into());
        record_at(&path, restarted, 200);
        assert_eq!(
            newest(recent_sends_for_mcp_instance_at(&path, "m1", "/p", 1)).as_deref(),
            Some("other")
        );
        assert_eq!(
            newest(recent_sends_for_mcp_instance_at(&path, "m2", "/p", 1)).as_deref(),
            Some("restarted")
        );
    }

    #[test]
    fn recent_sends_return_newest_first_slice_and_total() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        for i in 1..=5 {
            let mut e = entry(&format!("e{i}"), "/p", i);
            e.agent_kind = Some("codex".into());
            e.agent_session_id = Some("s1".into());
            record_at(&path, e, 200);
        }
        let mut cancelled = entry("cancel", "/p", 6);
        cancelled.agent_kind = Some("codex".into());
        cancelled.agent_session_id = Some("s1".into());
        cancelled.action = ChannelAction::Cancel;
        record_at(&path, cancelled, 200);

        let recent = recent_sends_for_session_at(&path, "codex", "s1", 2);
        assert_eq!(recent.total, 5);
        assert_eq!(recent.entries.len(), 2);
        assert_eq!(recent.entries[0].id, "e5");
        assert_eq!(recent.entries[1].id, "e4");

        let all = recent_sends_for_session_at(&path, "codex", "s1", 100);
        assert_eq!(all.total, 5);
        assert_eq!(all.entries.len(), 5);
        assert_eq!(all.entries[4].id, "e1");
    }

    fn in_session(mut entry: HistoryEntry, kind: &str, session: &str) -> HistoryEntry {
        entry.agent_kind = Some(kind.into());
        entry.agent_session_id = Some(session.into());
        entry
    }

    #[test]
    fn a_session_page_is_newest_first_exact_and_ends_at_the_cursor() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        for i in 1..=5 {
            let e = in_session(entry(&format!("e{i}"), "/p", i * 10), "codex", "s1");
            record_at(&path, e, 200);
        }
        // Not this session: another native id, another family with the same id, a cancel, and one
        // that has no Agent at all.
        record_at(
            &path,
            in_session(entry("other-id", "/p", 25), "codex", "s2"),
            200,
        );
        record_at(
            &path,
            in_session(entry("other-kind", "/p", 25), "claude", "s1"),
            200,
        );
        let mut cancelled = in_session(entry("cancelled", "/p", 35), "codex", "s1");
        cancelled.action = ChannelAction::Cancel;
        record_at(&path, cancelled, 200);
        record_at(&path, entry("manual", "/p", 45), 200);

        let ids = |page: &SendsPage| -> Vec<String> {
            page.entries.iter().map(|e| e.id.clone()).collect()
        };

        // From "now": the two newest, and there is more.
        let first = sends_for_session_before_at(&path, "codex", "s1", i64::MAX, None, 2);
        assert_eq!(ids(&first), ["e5", "e4"]);
        assert!(first.more);

        // A cursor on a timestamp alone is exclusive: the exchange at 40 is not repeated.
        let next = sends_for_session_before_at(&path, "codex", "s1", 40, None, 2);
        assert_eq!(ids(&next), ["e3", "e2"]);
        assert!(next.more);

        // The last page holds what is left and says there is no more, however large the limit.
        let last = sends_for_session_before_at(&path, "codex", "s1", 20, None, 8);
        assert_eq!(ids(&last), ["e1"]);
        assert!(!last.more);

        // Exactly as many as asked for is not "more".
        let exact = sends_for_session_before_at(&path, "codex", "s1", 40, None, 3);
        assert_eq!(ids(&exact), ["e3", "e2", "e1"]);
        assert!(!exact.more);

        // Nothing older than the oldest, and an unknown session has nothing at all.
        let none = sends_for_session_before_at(&path, "codex", "s1", 10, None, 8);
        assert!(none.entries.is_empty() && !none.more);
        let unknown = sends_for_session_before_at(&path, "codex", "nope", i64::MAX, None, 8);
        assert!(unknown.entries.is_empty() && !unknown.more);
    }

    #[test]
    fn answers_in_the_same_millisecond_are_never_skipped_or_repeated_between_pages() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        // Five exchanges share one millisecond, with one older and one newer around them.
        record_at(
            &path,
            in_session(entry("a-old", "/p", 100), "codex", "s1"),
            200,
        );
        for id in ["c", "a", "e", "b", "d"] {
            record_at(&path, in_session(entry(id, "/p", 200), "codex", "s1"), 200);
        }
        record_at(
            &path,
            in_session(entry("z-new", "/p", 300), "codex", "s1"),
            200,
        );

        let mut seen = Vec::new();
        let (mut ms, mut id) = (i64::MAX, None::<String>);
        loop {
            let page = sends_for_session_before_at(&path, "codex", "s1", ms, id.as_deref(), 2);
            for entry in &page.entries {
                seen.push(entry.id.clone());
            }
            if !page.more {
                break;
            }
            let last = page.entries.last().unwrap();
            ms = last.timestamp_ms;
            id = Some(last.id.clone());
        }
        // Newest first; inside one millisecond the larger id comes first.
        assert_eq!(seen, ["z-new", "e", "d", "c", "b", "a", "a-old"]);
    }

    #[test]
    fn trim_keeps_most_recent() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        for i in 0..5 {
            record_at(&path, entry(&format!("e{i}"), "/p", i), 3);
        }
        let loaded = load_at(&path, None, true);
        assert_eq!(loaded.len(), 3);
        // Kept e4,e3,e2 (desc).
        assert_eq!(loaded[0].id, "e4");
        assert_eq!(loaded[2].id, "e2");
    }

    #[test]
    fn limit_zero_records_nothing() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("a", "/p", 1), 0);
        assert_eq!(read_all_at(&path).len(), 0);
    }

    #[test]
    fn limit_zero_clears_existing_but_adds_nothing() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("a", "/p", 1), 200);
        record_at(&path, entry("b", "/p", 2), 200);
        assert_eq!(read_all_at(&path).len(), 2);
        // limit 0: the new entry is not added, and existing entries are trimmed to 0 (cleared).
        record_at(&path, entry("c", "/p", 3), 0);
        assert_eq!(read_all_at(&path).len(), 0);
    }

    #[test]
    fn filter_by_project() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("a", "/p1", 1), 200);
        record_at(&path, entry("b", "/p2", 2), 200);
        assert_eq!(load_at(&path, Some("/p1"), false).len(), 1);
        assert_eq!(load_at(&path, None, true).len(), 2);
        let projects = projects_at(&path);
        assert_eq!(projects.len(), 2);
        // Most recent project first.
        assert_eq!(projects[0].key, "/p2");
    }

    #[test]
    fn delete_ids_removes_only_the_frozen_snapshot() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("a", "/p", 1), 200);
        record_at(&path, entry("b", "/p", 2), 200);
        let frozen = vec!["a".to_string(), "missing".to_string(), "a".to_string()];

        // A matching record arriving after the UI snapshot must survive exact-id deletion.
        record_at(&path, entry("new", "/p", 3), 200);
        assert_eq!(delete_ids_at(&path, &frozen).unwrap(), 1);
        let ids: Vec<String> = read_all_at(&path)
            .into_iter()
            .map(|entry| entry.id)
            .collect();
        assert_eq!(ids, vec!["b", "new"]);
    }

    #[test]
    fn delete_ids_empty_is_a_noop_and_clear_all_reports_count() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("a", "/p", 1), 200);
        assert_eq!(delete_ids_at(&path, &[]).unwrap(), 0);
        assert_eq!(read_all_at(&path).len(), 1);
        assert_eq!(clear_all_at(&path).unwrap(), 1);
        assert!(!path.exists());
        assert_eq!(clear_all_at(&path).unwrap(), 0);
    }

    #[test]
    fn destructive_reads_fail_closed() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        std::fs::create_dir(&path).unwrap();
        assert!(delete_ids_at(&path, &["a".to_string()]).is_err());
        assert!(path.is_dir());
        assert!(clear_all_at(&path).is_err());
        assert!(path.is_dir());
    }

    #[test]
    fn exact_delete_preserves_malformed_lines() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let a = serde_json::to_string(&entry("a", "/p", 1)).unwrap();
        let b = serde_json::to_string(&entry("b", "/p", 2)).unwrap();
        std::fs::write(&path, format!("not json\n{a}\n{{}}\n{b}")).unwrap();

        assert_eq!(delete_ids_at(&path, &["a".to_string()]).unwrap(), 1);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("not json\n{{}}\n{b}")
        );
    }

    #[test]
    fn skips_malformed_lines() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        std::fs::write(&path, "not json\n{}\n").unwrap();
        // Both lines fail to parse into a full entry (missing required fields) → skipped.
        assert_eq!(read_all_at(&path).len(), 0);
    }

    #[test]
    fn trim_zero_clears_all() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        for i in 0..4 {
            record_at(&path, entry(&format!("e{i}"), "/p", i), 200);
        }
        // Trimming to a positive limit keeps the most recent N.
        assert_eq!(trim_at(&path, 2), 2);
        assert_eq!(read_all_at(&path).len(), 2);
        // Trimming to 0 clears everything.
        assert_eq!(trim_at(&path, 0), 0);
        assert_eq!(read_all_at(&path).len(), 0);
    }

    fn attachment(path: &str) -> FileAttachment {
        FileAttachment {
            path: path.to_string(),
            name: path.rsplit('/').next().unwrap().to_string(),
            size: 3,
            is_image: false,
        }
    }

    #[test]
    fn attachment_index_follows_the_history_file() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let mut index = AttachmentIndex::new();
        // A missing file has no entries, and that answer is cached without error.
        assert_eq!(index.lookup(&path, "a"), None);

        let mut with_files = entry("a", "/p", 1);
        with_files.message.files = vec![attachment("/tmp/one.md"), attachment("/tmp/two.png")];
        record_at(&path, with_files.clone(), 200);
        record_at(&path, entry("plain", "/p", 2), 200);
        assert_eq!(index.lookup(&path, "a"), Some(with_files.message.files));
        // An entry without attachments exists; an unknown id does not.
        assert_eq!(index.lookup(&path, "plain"), Some(Vec::new()));
        assert_eq!(index.lookup(&path, "missing"), None);

        // The cache is refreshed when the file changes.
        assert_eq!(delete_ids_at(&path, &["a".to_string()]).unwrap(), 1);
        assert_eq!(index.lookup(&path, "a"), None);
        assert_eq!(index.lookup(&path, "plain"), Some(Vec::new()));
    }

    #[cfg(unix)]
    #[test]
    fn attachment_index_notices_a_same_size_rewrite() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        record_at(&path, entry("a", "/p", 1), 200);
        let mut index = AttachmentIndex::new();
        assert!(index.lookup(&path, "a").is_some());
        // Same byte length and (on a coarse clock) the same mtime; only the rename's inode differs.
        let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
        write_all_at(&path, &[entry("b", "/p", 1)]).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(stamp)
            .unwrap();
        assert_eq!(index.lookup(&path, "a"), None);
        assert!(index.lookup(&path, "b").is_some());
    }

    #[test]
    fn attachment_index_is_not_reused_for_another_file() {
        let dir = tempdir().unwrap();
        let first = dir.path().join("first.jsonl");
        let second = dir.path().join("second.jsonl");
        record_at(&first, entry("only-first", "/p", 1), 200);
        record_at(&second, entry("only-second", "/p", 1), 200);
        let mut index = AttachmentIndex::new();
        assert!(index.lookup(&first, "only-first").is_some());
        assert_eq!(index.lookup(&second, "only-first"), None);
        assert!(index.lookup(&second, "only-second").is_some());
    }

    #[test]
    fn an_entry_is_found_by_its_id_whatever_its_action() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        // No file yet: nothing is found, and nothing breaks.
        assert!(entry_by_id_at(&path, "a").is_none());
        record_at(&path, entry("a", "/p", 1), 200);
        let mut cancelled = entry("b", "/p", 2);
        cancelled.action = ChannelAction::Cancel;
        record_at(&path, cancelled, 200);
        assert_eq!(entry_by_id_at(&path, "a").unwrap().timestamp_ms, 1);
        assert_eq!(
            entry_by_id_at(&path, "b").unwrap().action,
            ChannelAction::Cancel
        );
        assert!(entry_by_id_at(&path, "missing").is_none());
        assert!(entry_by_id_at(&path, "").is_none());
    }

    #[test]
    fn sends_for_mcp_instance_before_paginates_and_skips_remote_and_cancel() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("history.jsonl");
        let make = |id: &str, ts: i64, mcp: Option<&str>, project: &str| {
            let mut e = entry(id, project, ts);
            e.mcp_instance_id = mcp.map(str::to_string);
            e
        };
        record_at(&path, make("e1", 100, Some("mcp-1"), "/work/app"), 200);
        record_at(&path, make("e2", 200, Some("mcp-1"), "/work/app"), 200);
        record_at(&path, make("e3", 200, Some("mcp-1"), "/work/app"), 200);
        let mut note = make("e4", 300, Some("mcp-1"), "/work/app");
        note.r#async = true;
        record_at(&path, note, 200);
        let mut cancel = make("e5", 350, Some("mcp-1"), "/work/app");
        cancel.action = ChannelAction::Cancel;
        record_at(&path, cancel, 200);
        let mut remote = make("e6", 360, Some("mcp-1"), "/work/app");
        remote.remote = Some(RemoteRecord {
            host_id: "mac-b".into(),
            host_name: "Studio".into(),
            host_icon: None,
            outcome: RemoteOutcome::Answered,
            by: None,
        });
        record_at(&path, remote, 200);
        record_at(
            &path,
            make("other-proj", 400, Some("mcp-1"), "/work/other"),
            200,
        );
        record_at(
            &path,
            make("other-mcp", 400, Some("mcp-2"), "/work/app"),
            200,
        );

        let page1 = sends_for_mcp_instance_before_at(&path, "mcp-1", "/work/app", 500, None, 2);
        let ids1: Vec<&str> = page1.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids1, vec!["e4", "e3"]);
        assert!(page1.more);

        let page2 =
            sends_for_mcp_instance_before_at(&path, "mcp-1", "/work/app", 200, Some("e3"), 2);
        let ids2: Vec<&str> = page2.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids2, vec!["e2", "e1"]);
        assert!(!page2.more);
    }
}
