//! Agent 注册表：daemon 内存维护被追踪 agent 的状态，并持久化到 `~/.askhuman/agents.json`。
//!
//! 身份模型（spec D7）：**以 `session_id` 为身份**；`pid` 仅用于存活轮询。同一 pid 出现新
//! `session_id` ⇒ 旧 session 判「已结束」、新 session 复用该 pid（一个 pid 同时至多一个活动 session）。
//!
//! 状态推导（spec D5/D8/D12）：turn-start→工作中、turn-end→空闲；进程存活轮询是权威「已结束」
//! 判据；仅当 **拿不到 pid** 时用 1 小时 TTL 兜底（任意事件 / ask 调用都刷新活动时间）。
//!
//! **无 pid 路径（spec D25/D26）**：Codex 新版经共享 app-server 跑 agent，`detect` 把这类会话的
//! pid 归一成 `None`（walk 只会命中长寿共享守护、拿不到 TUI pid）；此时本注册表**不做 D7 轮换、
//! 不做存活轮询**，纯由 D12 TTL + `working_backstop_sweep` 治理——与 Claude 被 PID-scrub 时**同一
//! 条路径**。打断 / 关窗（Codex 无对应 hook，同 Claude）靠 `working_backstop_sweep` 超时兜底降级。

#[cfg(target_os = "macos")]
use super::codex_cli::ThreadState;
use std::collections::{HashMap, VecDeque};
#[cfg(target_os = "macos")]
use std::sync::Arc;
use std::sync::{Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[cfg(not(test))]
use super::antigravity_presence::inspect as inspect_presence;
use super::antigravity_presence::Ownership;
use super::detect::pid_alive;
#[cfg(not(test))]
use super::detect::pid_alive as presence_pid_alive;
use super::result::{Observation, TurnResult};
use super::title::clean_title;
#[cfg(test)]
use super::title::resolve_list_title;
use super::{AgentKind, LifecycleEvent};
use crate::paths;

/// How long a read of a session's native name is reused before the next snapshot reads it again.
const TITLE_REFRESH_TTL: Duration = Duration::from_secs(10);
/// The same for a session that has no title yet: agents usually name a new session within seconds,
/// so this is checked sooner.
const TITLE_MISSING_TTL: Duration = Duration::from_secs(3);

/// 「已结束」记录的全局保留上限（spec D11）。
const MAX_ENDED: usize = 10;
/// TTL 兜底时长（spec D12）：仅对**无 pid**的活动记录生效。
pub const TTL_SECS: u64 = 3600;

/// 「工作中」兜底超时：某 agent 进程仍在、但距上次活动超过此时长且没有在途 AskHuman 请求，
/// 即把它从「工作中」降级为「空闲」。用于兜底 Claude「用户打断回合」这类**没有任何 hook**
/// 的场景（打断后会一直卡在「工作中」，直到下个回合/进程退出）。设得足够大（30 分钟），
/// 这样正常的长回合（编译/测试/长回复）几乎不会被误判——它只在「真卡住」时才触发。
/// 等待人类回答 AskHuman 期间由 daemon 按在途请求持续刷新活动，故等多久都不会被它降级。
pub const WORKING_BACKSTOP_SECS: u64 = 30 * 60;

/// agent 三态（spec D8，展示用词 工作中 / 空闲 / 已结束）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentState {
    Working,
    Idle,
    Ended,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailureRetention {
    pub result_id: String,
    pub expires_ms: u64,
}

/// 单个被追踪 agent（一条 session）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRecord {
    /// Keeps an unhandled failure addressable without claiming its session is active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_retention: Option<FailureRetention>,
    /// 稳定数字编号：**当前 daemon 生命周期内**单调递增、不复用、从 1 起，供 IM `/status <编号>` 寻址。
    /// 不跨 daemon 重启保留（`load()` 会对还原记录按序重排），故盘上旧值忽略（`serde(default)`）。
    #[serde(default)]
    pub seq: u64,
    pub kind: AgentKind,
    pub session_id: String,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub title: Option<String>,
    /// Explicit title set externally via `AskHuman agents title`. Takes highest priority over
    /// native session titles and desktop pushes until updated, cleared, or superseded by a later
    /// native manual rename.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explicit_title: Option<String>,
    /// Native manual-title baseline captured when `explicit_title` was written (last-writer-wins).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explicit_title_baseline: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    /// Validated transcript path for agents with configurable session storage (currently Pi).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript_path: Option<String>,
    /// Direct parent session when this record was created by AskHuman's native Fork flow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub silent: bool,
    /// Immutable birth parent from a spawn or a silent session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_kind: Option<AgentKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawn_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawn_depth: Option<u8>,
    /// Dynamic hot-swappable AskHuman supervision pointer (`Some` = supervised by that Agent, D3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervisor_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervisor_kind: Option<AgentKind>,
    /// Short terminal placement hint for Console UI (e.g. `Rex · split`, `Terminal.app · tab`, D11).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement_label: Option<String>,
    /// Inherited UUID for a task created through AskHuman's terminal launch bridge. Windows uses
    /// it as the only stable terminal-focus identity; arbitrary lifecycle sessions leave it empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_id: Option<String>,
    pub started_at: u64,
    pub last_activity: u64,
    /// Completed active intervals for this session, excluding time spent in the Idle state.
    #[serde(default)]
    pub active_elapsed_secs: u64,
    /// Start of the current active interval. Present while Working and cleared when activity stops.
    #[serde(default)]
    pub active_since: Option<u64>,
    pub state: AgentState,
    #[serde(default)]
    pub ended_at: Option<u64>,
    /// 所在终端类型（`apple-terminal`/`iterm2`/`vscode`/…/`other`）。由 pid 沿进程链惰性识别并缓存，
    /// 供状态窗口「聚焦终端」按钮按支持度显隐。无 pid / 未解析时为 None。
    #[serde(default)]
    pub terminal: Option<String>,
    /// 实时「当前工具」（PreToolUse 上报置位、PostToolUse/回合结束/会话结束清除）。**不落盘**
    /// （`serde(skip)`：既不入 `agents.json` 也不入默认 snapshot）；由 `snapshot()` 手动注入 `currentTool`，
    /// daemon 重启自然消失。供 `/status <编号>` 无滞后地反映「此刻在跑什么」。
    #[serde(skip)]
    pub current_tool: Option<CurrentTool>,
    /// 本回合累计工具步数（PreToolUse +1；turn-start 清零、turn-end 归零）。**不落盘**，
    /// `snapshot()` 注入 `turnSteps`，供 `/watch` 卡状态行「第 N 步」（依赖生命周期 hook，无则恒 0）。
    #[serde(skip)]
    pub turn_steps: u32,
    /// Current turn start (Unix seconds). Kept for turn-level diagnostics; cumulative active time
    /// uses `active_elapsed_secs` and `active_since` instead.
    #[serde(skip)]
    pub turn_started_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_turn_result: Option<TurnResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_turn_result: Option<TurnResult>,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub closed_turn_ids: VecDeque<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalOwnerSnapshot {
    pub state: AgentState,
    pub pid: Option<u32>,
    pub shares_process: bool,
    pub valid_failure_result: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppliedObservation {
    pub accepted: bool,
    pub changed: bool,
    /// Sessions displaced by PID reuse, with their pre-exit working state.
    pub rotated: Vec<(AgentKind, String, bool)>,
}

/// 实时「当前工具」快照：跨进程只存原始工具名 + 已归一化的短对象 + 上报时间（秒）。
#[derive(Debug, Clone, Serialize)]
pub struct CurrentTool {
    pub name: String,
    pub object: Option<String>,
    pub at: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct Persisted {
    #[serde(default)]
    active: Vec<AgentRecord>,
    #[serde(default)]
    ended: Vec<AgentRecord>,
    #[serde(
        default,
        rename = "codexGuards",
        skip_serializing_if = "HashMap::is_empty"
    )]
    codex_guards: HashMap<String, CodexGuard>,
}

/// Only negative evidence survives a restart. An old check can never authorize a send.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct CodexGuard {
    blocked: bool,
    // Earlier files also blocked ambiguous owners and failed writes without seeing idle.
    #[serde(default, rename = "idleObserved")]
    idle_observed: bool,
    closed: VecDeque<String>,
}

fn remember_closed_turn(ids: &mut VecDeque<String>, id: &str) {
    if !ids.iter().any(|known| known == id) {
        ids.push_back(id.to_owned());
    }
    while ids.len() > 16 {
        ids.pop_front();
    }
}

/// Display fields for a numbered CLI candidate. Only the local Codex server can establish
/// whether its thread is still loaded and available for a Feishu command.
#[cfg(target_os = "macos")]
#[derive(Clone)]
struct RetiredCodexCli {
    seq: u64,
    title: Option<String>,
    cwd: Option<String>,
    forked_from_session_id: Option<String>,
    silent: bool,
    parent_session_id: Option<String>,
    parent_kind: Option<AgentKind>,
    supervisor_session_id: Option<String>,
    supervisor_kind: Option<AgentKind>,
}

#[cfg(target_os = "macos")]
impl RetiredCodexCli {
    fn candidate(record: &AgentRecord) -> Option<Self> {
        (record.kind == AgentKind::Codex
            && record.state == AgentState::Ended
            && record.terminal.as_deref() != Some("codex-app")
            && record.seq != 0
            && !record.session_id.is_empty())
        .then(|| Self {
            seq: record.seq,
            title: record.title.clone(),
            cwd: record.cwd.clone(),
            forked_from_session_id: record.forked_from_session_id.clone(),
            silent: record.silent,
            parent_session_id: record.parent_session_id.clone(),
            parent_kind: record.parent_kind,
            supervisor_session_id: record.supervisor_session_id.clone(),
            supervisor_kind: record.supervisor_kind,
        })
    }
}

/// The first check separates successive work reports, even when their timestamps
/// are equal. Retirement and history trimming do not signal new work.
#[cfg(target_os = "macos")]
struct CodexChecks {
    first: u64,
    // A live turn can survive overlapping active status reads, never an
    // intervening refusal or a new lifecycle report.
    work_floor: u64,
    latest: Option<(u64, ThreadState)>,
    // Only a matching idle observation awaiting history, never a generic veto.
    idle_check: Option<u64>,
}

#[cfg(target_os = "macos")]
impl CodexChecks {
    fn blocks_work(&self) -> bool {
        self.latest
            .is_some_and(|(_, state)| state != ThreadState::Working)
    }
}

// Only the registry owns these lifetimes. Successive polls can share one
// turn, but a delayed response must never replace a newer tool display.
#[cfg(target_os = "macos")]
#[derive(Default)]
struct CodexPolls {
    turn_id: Option<String>,
    turn: Arc<()>,
    display: Arc<()>,
    // A restored interjection can be read before the first tool registers its session.
    receipt_seq: Option<u64>,
    // The first hook response must not wait for a disk write. Its registration
    // saves the cleared guard even if the tool and the old work were anonymous.
    guard_cleared: bool,
}

#[derive(Default)]
struct Inner {
    /// 活动记录（工作中 / 空闲），按 session_id 索引（保持插入顺序用 Vec 即可，量小）。
    active: Vec<AgentRecord>,
    /// 最近结束（最多 MAX_ENDED，队尾最新）。
    ended: VecDeque<AgentRecord>,
    /// 下一个待分配的稳定编号（`seq`）。单调递增、不复用；`Default` 起始 0，`alloc_seq` 兜底从 1 起。
    next_seq: u64,
    /// When each session's native name was last read. Transient (never persisted): after a daemon
    /// restart every record is read again by its first snapshot.
    title_checks: HashMap<(AgentKind, String), Instant>,
    /// Only entries evicted from ordinary history in this daemon run. No transcripts or results.
    #[cfg(target_os = "macos")]
    evicted_codex_cli: HashMap<String, RetiredCodexCli>,
    // Keep observations for registered threads, including retired CLI candidates.
    #[cfg(target_os = "macos")]
    codex_checks: HashMap<String, CodexChecks>,
    #[cfg(target_os = "macos")]
    next_codex_check: u64,
    // Keep only recent closed identities across history eviction or a missed end hook.
    // Feishu inspection must not rewrite or persist the ordinary session record.
    #[cfg(target_os = "macos")]
    closed_codex_turns: HashMap<String, VecDeque<String>>,
    #[cfg(target_os = "macos")]
    codex_polls: HashMap<String, CodexPolls>,
}

impl Inner {
    #[cfg(target_os = "macos")]
    fn begin_codex_work(&mut self, sid: &str) -> bool {
        let Some(checks) = self.codex_checks.remove(sid) else {
            return false;
        };
        // A fresh report after observed idle supersedes the earlier turn even
        // when history failed. Retire it before binding the new tool or ID.
        if checks.idle_check.is_some() {
            self.retire_codex_work(sid);
        }
        checks.blocks_work()
    }

    #[cfg(target_os = "macos")]
    fn codex_guard(&self, record: &AgentRecord) -> Option<CodexGuard> {
        if record.kind != AgentKind::Codex || record.terminal.as_deref() == Some("codex-app") {
            return None;
        }
        let sid = &record.session_id;
        let checks = self.codex_checks.get(sid);
        let blocked = checks.is_some_and(CodexChecks::blocks_work);
        let idle_observed = checks.is_some_and(|c| c.idle_check.is_some());
        let closed = self
            .closed_codex_turns
            .get(sid)
            .cloned()
            .unwrap_or_default();
        (blocked || !closed.is_empty()).then_some(CodexGuard {
            blocked,
            idle_observed,
            closed,
        })
    }

    #[cfg(target_os = "macos")]
    fn end_codex_polls(&mut self, sid: &str) {
        if let Some(id) = self.codex_polls.remove(sid).and_then(|p| p.turn_id) {
            remember_closed_turn(
                self.closed_codex_turns.entry(sid.to_owned()).or_default(),
                &id,
            );
        }
    }

    /// New work supersedes both a waiting poll and any older
    /// identity left on the working record, even if that turn never polled.
    #[cfg(target_os = "macos")]
    fn retire_codex_work(&mut self, sid: &str) {
        self.end_codex_polls(sid);
        if let Some(previous) = self.active_turn(AgentKind::Codex, sid).map(str::to_owned) {
            remember_closed_turn(
                self.closed_codex_turns.entry(sid.to_owned()).or_default(),
                &previous,
            );
        }
    }

    /// A history read can identify a new turn before either lifecycle hook arrives.
    /// Replace only the poll identity, leaving the shared session record unchanged.
    #[cfg(target_os = "macos")]
    fn observe_running_codex_turn(&mut self, sid: &str, id: &str) {
        if self.active_turn(AgentKind::Codex, sid) == Some(id) {
            return;
        }
        self.retire_codex_work(sid);
        self.codex_polls.entry(sid.to_owned()).or_default().turn_id = Some(id.to_owned());
    }

    fn record(&self, kind: AgentKind, session_id: &str) -> Option<&AgentRecord> {
        self.active
            .iter()
            .chain(self.ended.iter())
            .find(|r| r.kind == kind && r.session_id == session_id)
    }

    #[cfg(target_os = "macos")]
    fn codex_turn_closed(&self, sid: &str, id: &str) -> bool {
        self.closed_codex_turns
            .get(sid)
            .is_some_and(|ids| ids.iter().any(|known| known == id))
    }

    // A missed end hook can leave the last ID on a working record. A server
    // read can retire that identity without changing the shared record.
    fn recorded_turn<'a>(&self, record: &'a AgentRecord) -> Option<&'a str> {
        let id = record.active_turn_id.as_ref()?;
        #[cfg(target_os = "macos")]
        if record.kind == AgentKind::Codex && self.codex_turn_closed(&record.session_id, id) {
            return None;
        }
        Some(id)
    }

    // The first tool may have answered the client before its registration
    // has finished. Its identity is already authoritative for end events.
    fn active_turn(&self, kind: AgentKind, sid: &str) -> Option<&str> {
        #[cfg(target_os = "macos")]
        if kind == AgentKind::Codex {
            if let Some(id) = self.codex_polls.get(sid).and_then(|p| p.turn_id.as_deref()) {
                return Some(id);
            }
        }
        self.record(kind, sid).and_then(|r| self.recorded_turn(r))
    }

    /// A tool can be the first report of a turn. Check the same evidence
    /// when taking a queued message and when applying the event later.
    fn accepts_work(
        &self,
        kind: AgentKind,
        event: LifecycleEvent,
        session_id: &str,
        observation: &Observation,
    ) -> bool {
        if session_id.is_empty() || observation.subagent {
            return false;
        }
        let existing = self.record(kind, session_id);
        if let Some(id) = &observation.turn_id {
            #[cfg(target_os = "macos")]
            if kind == AgentKind::Codex && self.codex_turn_closed(session_id, id) {
                return false;
            }
            if existing.is_some_and(|record| record.closed_turn_ids.contains(id)) {
                return false;
            }
        }
        let active = existing.and_then(|record| self.recorded_turn(record));
        match effective_turn_id(kind, event, observation) {
            Some(id) if event == LifecycleEvent::TurnStart => active != Some(id),
            Some(id) => self
                .active_turn(kind, session_id)
                .is_none_or(|current| current == id),
            // Anonymous or non-authoritative post-tool events can only sustain work.
            None => {
                event != LifecycleEvent::Activity
                    || !observation.tool_finished
                    || active.is_some()
                    || existing.is_some_and(|record| record.state == AgentState::Working)
            }
        }
    }

    /// 分配一个稳定编号（从 1 起、单调、不复用）。
    fn alloc_seq(&mut self, kind: AgentKind, session_id: &str) -> u64 {
        #[cfg(target_os = "macos")]
        if kind == AgentKind::Codex {
            if let Some(previous) = self.evicted_codex_cli.remove(session_id) {
                return previous.seq;
            }
            if let Some(seq) = self.codex_polls.get(session_id).and_then(|p| p.receipt_seq) {
                return seq;
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (kind, session_id);
        if self.next_seq < 1 {
            self.next_seq = 1;
        }
        let s = self.next_seq;
        self.next_seq += 1;
        s
    }
}

/// daemon 内唯一的 agent 注册表（线程安全）。
pub struct AgentRegistry {
    inner: Mutex<Inner>,
    // An in-memory registry must never write into the account running a test.
    file: Option<std::path::PathBuf>,
    // Serialize checkpoint and lifecycle writes, independently of hook admission.
    saved_guards: Mutex<HashMap<String, CodexGuard>>,
    /// PID 缓存：(session_id, hint_pid) → 已解析的 agent PID。
    /// hook 发 ppid 来，daemon 从 ppid 向上 walk 找到 agent PID 后缓存，避免重复 walk。
    pid_cache: Mutex<std::collections::HashMap<(String, u32), Option<u32>>>,
}

#[cfg(test)]
fn inspect_presence(_: u32, _: &str) -> Ownership {
    Ownership::Unknown
}

#[cfg(test)]
fn presence_pid_alive(_: u32) -> bool {
    false
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// One line in the daemon log about a session the registry ended, revived or let go idle, with the reason. A session that
/// is missing from the Agents list of a phone or of the console, or shown as ended while its chat is still open, is
/// diagnosed from the reason given here: the lists show what the registry says and nothing records why it said it.
fn note(line: std::fmt::Arguments<'_>) {
    eprintln!("[askhuman-daemon {}] agents: {line}", now_secs());
}

/// `{kind}:{first 8 characters of the session id}`, enough to tell sessions apart in the daemon log.
fn tag(rec: &AgentRecord) -> String {
    format!(
        "{}:{}",
        rec.kind.as_str(),
        rec.session_id.chars().take(8).collect::<String>()
    )
}

/// Start an active interval if the record is not already accumulating time.
fn start_active(rec: &mut AgentRecord, now: u64) -> bool {
    if rec.active_since.is_some() {
        return false;
    }
    rec.active_since = Some(now);
    true
}

/// Freeze the current active interval at `end`, preserving the accumulated total.
fn stop_active(rec: &mut AgentRecord, end: u64) -> bool {
    let Some(start) = rec.active_since.take() else {
        return false;
    };
    rec.active_elapsed_secs = rec
        .active_elapsed_secs
        .saturating_add(end.saturating_sub(start));
    true
}

/// Clears transient per-turn display fields when a session stops working or ends.
/// Authoritative turn identity (`active_turn_id`, `pending_turn_result`) is preserved so inferred
/// timeouts and manual force-idle keep deduplicating and correlating the underlying turn.
fn clear_turn_display(rec: &mut AgentRecord) {
    rec.current_tool = None;
    rec.turn_steps = 0;
    rec.turn_started_at = None;
}

/// Cursor Molten tool hooks supply a root session or retry ID, not the
/// generation ID from beforeSubmitPrompt / stop. Only check it for closure.
fn effective_turn_id(
    kind: AgentKind,
    event: LifecycleEvent,
    observation: &Observation,
) -> Option<&str> {
    observation
        .turn_id
        .as_deref()
        .filter(|_| !(kind == AgentKind::Cursor && event == LifecycleEvent::Activity))
}

/// Whether `kind` supplies authoritative native turn IDs on `TurnStart` and `TurnEnd`.
/// Anonymous activity or missing-start events for these agents must not synthesize a random
/// `active_turn_id`, which would later reject the real `TurnEnd` as a mismatch.
fn uses_native_turn_ids(kind: AgentKind) -> bool {
    matches!(
        kind,
        AgentKind::Cursor | AgentKind::Codex | AgentKind::Grok | AgentKind::Pi | AgentKind::Dsh
    )
}

/// Clears process-derived terminal metadata while keeping explicit launch or app identities.
fn clear_process_terminal(rec: &mut AgentRecord) {
    if rec.launch_id.is_none() && rec.terminal.as_deref() != Some("codex-app") {
        rec.terminal = None;
    }
}

#[derive(Clone, Copy)]
enum PidBinding {
    Keep(Option<u32>),
    Strip,
}

impl PidBinding {
    fn pid(self) -> Option<u32> {
        match self {
            Self::Keep(pid) => pid,
            Self::Strip => None,
        }
    }

    // Activity and tool reports can fill a missing PID, but only lifecycle events
    // transfer a session from one process to another.
    fn fill_or_strip(self, record: &mut AgentRecord) -> bool {
        match self {
            Self::Keep(Some(pid)) if record.pid.is_none() => record.pid = Some(pid),
            Self::Strip if record.pid.is_some() => {
                record.pid = None;
                clear_process_terminal(record);
            }
            _ => return false,
        }
        true
    }
}

/// Revives an ended `(kind, session_id)` record into `active`, sanitizing its PID so revival never
/// keeps a dead process or one exclusively owned by another session.
#[allow(clippy::too_many_arguments)]
fn revive_ended(
    inner: &mut Inner,
    kind: AgentKind,
    session_id: &str,
    binding: PidBinding,
    cwd: Option<String>,
    now: u64,
    reason: &str,
    overwrite_cwd: bool,
    reuse_pid: impl Fn(u32) -> bool,
) -> Option<usize> {
    let pos = inner
        .ended
        .iter()
        .position(|r| r.session_id == session_id && r.kind == kind)?;
    let mut r = inner.ended.remove(pos).expect("position is valid");
    note(format_args!("{} came back: {reason}", tag(&r)));
    r.state = AgentState::Idle;
    r.ended_at = None;
    r.active_since = None;
    let prev_pid = r.pid;
    if let Some(new_pid) = binding.pid() {
        r.pid = Some(new_pid);
    } else if let Some(old_pid) = r.pid {
        // DeepSeek Harness shares one host PID across live sessions; other agents own one PID.
        let owned_elsewhere = kind != AgentKind::Dsh
            && inner
                .active
                .iter()
                .any(|active| active.pid == Some(old_pid) && active.session_id != session_id);
        if matches!(binding, PidBinding::Strip) || owned_elsewhere || !reuse_pid(old_pid) {
            r.pid = None;
        }
    }
    if r.pid != prev_pid {
        clear_process_terminal(&mut r);
    }
    if let Some(cwd) = cwd {
        if overwrite_cwd || r.cwd.is_none() {
            r.cwd = Some(cwd);
        }
    }
    r.last_activity = now;
    inner.active.push(r);
    Some(inner.active.len() - 1)
}

/// 「已结束孪生」并账（spec agent-lifecycle-tracking 2026-07-25）：历史版本在 resume 前不继承
/// 累计时长，同一会话被拆成多条记录、时长归零重计（用户实证：跑一上午只显示 30 分钟）。
/// 活动记录吸收全部同 (kind, session) 孪生的时长与最早起点；纯已结束的孪生合并到最新一条。
/// 幂等，仅影响累计展示与列表去重。
fn merge_ended_twins(active: &mut [AgentRecord], ended: &mut VecDeque<AgentRecord>) {
    for a in active.iter_mut() {
        ended.retain(|e| {
            if e.session_id == a.session_id && e.kind == a.kind {
                a.active_elapsed_secs = a.active_elapsed_secs.saturating_add(e.active_elapsed_secs);
                a.started_at = a.started_at.min(e.started_at);
                if a.explicit_title.is_none() && e.explicit_title.is_some() {
                    a.explicit_title = e.explicit_title.clone();
                    a.explicit_title_baseline = e.explicit_title_baseline.clone();
                    if let Some(explicit) = &a.explicit_title {
                        a.title = Some(clean_title(explicit));
                    }
                }
                if a.transcript_path.is_none() {
                    a.transcript_path = e.transcript_path.clone();
                }
                false
            } else {
                true
            }
        });
    }
    let drained: Vec<AgentRecord> = ended.drain(..).collect();
    for e in drained {
        if let Some(m) = ended
            .iter_mut()
            .find(|m| m.session_id == e.session_id && m.kind == e.kind)
        {
            m.active_elapsed_secs = m.active_elapsed_secs.saturating_add(e.active_elapsed_secs);
            m.started_at = m.started_at.min(e.started_at);
            if e.ended_at > m.ended_at {
                m.ended_at = e.ended_at;
                m.last_activity = m.last_activity.max(e.last_activity);
                if e.explicit_title.is_some() {
                    m.explicit_title = e.explicit_title;
                    m.explicit_title_baseline = e.explicit_title_baseline;
                    if let Some(explicit) = &m.explicit_title {
                        m.title = Some(clean_title(explicit));
                    }
                } else if m.explicit_title.is_none() && e.title.is_some() {
                    m.title = e.title;
                }
                if e.transcript_path.is_some() {
                    m.transcript_path = e.transcript_path;
                }
            } else if m.explicit_title.is_none() && e.explicit_title.is_some() {
                m.explicit_title = e.explicit_title;
                m.explicit_title_baseline = e.explicit_title_baseline;
                if let Some(explicit) = &m.explicit_title {
                    m.title = Some(clean_title(explicit));
                }
            }
        } else {
            ended.push_back(e);
        }
    }
}

/// Effective cumulative active time at `now`, including the current Working interval.
fn active_elapsed_at(rec: &AgentRecord, now: u64) -> u64 {
    rec.active_elapsed_secs.saturating_add(
        rec.active_since
            .map(|start| now.saturating_sub(start))
            .unwrap_or(0),
    )
}

impl AgentRegistry {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            file: None,
            saved_guards: Mutex::default(),
            pid_cache: Mutex::new(std::collections::HashMap::new()),
        }
    }

    /// 从 `~/.askhuman/agents.json` 还原，并对每条活动记录用 kill-0 复核存活、剔除已死（spec D18）。
    pub fn load(retention: &[(AgentKind, String, String, u64)]) -> Self {
        Self::load_file(&paths::agents_file(), retention)
    }

    fn load_file(file: &std::path::Path, retention: &[(AgentKind, String, String, u64)]) -> Self {
        let reg = Self {
            file: Some(file.to_owned()),
            ..Self::new()
        };
        let Ok(text) = std::fs::read_to_string(file) else {
            return reg;
        };
        let Ok(mut parsed) = serde_json::from_str::<Persisted>(&text) else {
            return reg;
        };
        let now = now_secs();
        // Versions that did not know draft composers registered them as sessions; they have no
        // turns to show and nobody to message, so they are not restored.
        parsed
            .active
            .retain(|rec| !rec.kind.is_draft_session(&rec.session_id));
        parsed
            .ended
            .retain(|rec| !rec.kind.is_draft_session(&rec.session_id));
        // The card journal is authoritative, including a crash after writing the card but
        // before persisting its registry lease. Apply it before any history trimming.
        for record in parsed.active.iter_mut().chain(parsed.ended.iter_mut()) {
            record.failure_retention = retention_for(record, retention, now.saturating_mul(1000));
        }
        let mut inner = reg.inner.lock().unwrap();
        for mut rec in parsed.active {
            // Legacy records have no active-time fields. Start them at daemon restore instead of
            // approximating from `started_at`, which would reintroduce historical idle time.
            match rec.state {
                AgentState::Working => {
                    start_active(&mut rec, now);
                }
                AgentState::Idle | AgentState::Ended => {
                    let end = rec.ended_at.unwrap_or(rec.last_activity).min(now);
                    stop_active(&mut rec, end);
                }
            }
            // 复核存活：有 pid 且已死 → 结束；无 pid 留给 TTL。
            if let Some(pid) = rec.pid {
                if !pid_alive(pid) {
                    note(format_args!(
                        "{} ended at start: its process {pid} is gone",
                        tag(&rec)
                    ));
                    stop_active(&mut rec, now);
                    rec.state = AgentState::Ended;
                    rec.ended_at = Some(now);
                    push_ended(&mut inner, rec);
                    continue;
                }
            }
            // Re-probe previously unrecognized terminals on daemon restart so newly supported
            // terminals take effect for live sessions without losing in-memory caching.
            if rec.terminal.as_deref() == Some("other") {
                rec.terminal = None;
            }
            inner.active.push(rec);
        }
        for mut rec in parsed.ended {
            let end = rec.ended_at.unwrap_or(rec.last_activity).min(now);
            stop_active(&mut rec, end);
            push_ended(&mut inner, rec);
        }
        // 「已结束孪生」并账治愈（spec agent-lifecycle-tracking 2026-07-25）。
        let mut ended = std::mem::take(&mut inner.ended);
        merge_ended_twins(&mut inner.active, &mut ended);
        inner.ended = ended;
        // 盘上旧 seq 一律忽略：按序（活动在前、已结束在后）重排，保证「当前 daemon 生命周期内」稳定、从 1 起。
        let mut seq = 1u64;
        for r in inner.active.iter_mut() {
            r.seq = seq;
            seq += 1;
        }
        for r in inner.ended.iter_mut() {
            r.seq = seq;
            seq += 1;
        }
        inner.next_seq = seq;
        #[cfg(target_os = "macos")]
        for (sid, guard) in &parsed.codex_guards {
            if inner.record(AgentKind::Codex, sid).is_none() {
                continue;
            }
            if !guard.closed.is_empty() {
                inner
                    .closed_codex_turns
                    .insert(sid.clone(), guard.closed.clone());
            }
            if guard.blocked {
                // Check zero predates every check issued by this daemon. Restore the
                // veto, never an idle result or an in-flight operation from the old one.
                let state = if guard.idle_observed {
                    // No history reply can still confirm the previous turn after restart.
                    inner.retire_codex_work(sid);
                    ThreadState::HistoryUnavailable
                } else {
                    ThreadState::Unverified
                };
                inner.codex_checks.insert(
                    sid.clone(),
                    CodexChecks {
                        first: 0,
                        work_floor: 0,
                        latest: Some((0, state)),
                        idle_check: None,
                    },
                );
            }
        }
        let Inner { active, ended, .. } = &mut *inner;
        for record in active.iter_mut().chain(ended.iter_mut()) {
            if let Some(entry) = super::session_titles::get_entry(record.kind, &record.session_id) {
                record.title = Some(clean_title(&entry.title));
                record.explicit_title = Some(entry.title);
                record.explicit_title_baseline = entry.baseline_native_title;
            } else if let Some(explicit) = record.explicit_title.as_deref() {
                record.title = Some(clean_title(explicit));
            }
            if let Some(path) = record.transcript_path.as_deref() {
                let _ = super::session_paths::register(
                    record.kind,
                    &record.session_id,
                    path,
                    record.cwd.as_deref(),
                );
            }
        }
        drop(inner);
        *reg.saved_guards.lock().unwrap() = parsed.codex_guards;
        reg
    }

    /// 从 hint_pid（hook 的 ppid）解析 agent PID，按 (session_id, hint_pid) 缓存。
    /// Agent 可 resume 同一 session（session_id 不变但进程不同），hint_pid 变化触发重解析。
    pub fn resolve_pid(
        &self,
        session_id: &str,
        kind: AgentKind,
        hint_pid: Option<u32>,
    ) -> Option<u32> {
        let hint = hint_pid?;
        let key = (session_id.to_string(), hint);
        {
            let cache = self.pid_cache.lock().unwrap();
            if let Some(&cached) = cache.get(&key) {
                return cached;
            }
        }
        let resolved = super::detect::walk_agent_pid(kind, hint);
        let mut cache = self.pid_cache.lock().unwrap();
        cache.insert(key, resolved);
        resolved
    }

    /// 清除某 session 的所有 PID 缓存条目。
    pub fn clear_pid_cache(&self, session_id: &str) {
        let mut cache = self.pid_cache.lock().unwrap();
        cache.retain(|(sid, _), _| sid != session_id);
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn has_cached_pid_lookup(&self, session_id: &str, hint: u32) -> bool {
        self.pid_cache
            .lock()
            .unwrap()
            .contains_key(&(session_id.to_owned(), hint))
    }

    /// The sessions this registry lists, running or idle and the few that ended last ([`MAX_ENDED`]): the sessions the
    /// Agents list of a phone or of the console shows. Cheap (no title is read), for a caller that asks every few
    /// hundred milliseconds.
    pub fn listed_sessions(&self) -> Vec<(AgentKind, String)> {
        let inner = self.inner.lock().unwrap();
        inner
            .active
            .iter()
            .chain(inner.ended.iter())
            .map(|record| (record.kind, record.session_id.clone()))
            .collect()
    }

    /// Whether a hook has reported this session with the path of its transcript. A record made
    /// ahead of the first hook (a task an app just created) has not been reported yet.
    pub fn has_transcript(&self, kind: AgentKind, session_id: &str) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.active.iter().chain(inner.ended.iter()).any(|record| {
            record.kind == kind
                && record.session_id == session_id
                && record.transcript_path.is_some()
        })
    }

    /// Retain an already validated transcript path and invalidate the lazily cached title.
    pub fn set_transcript_path(&self, kind: AgentKind, session_id: &str, path: String) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let record = if let Some(record) = inner
            .active
            .iter_mut()
            .find(|record| record.kind == kind && record.session_id == session_id)
        {
            record
        } else if let Some(record) = inner
            .ended
            .iter_mut()
            .find(|record| record.kind == kind && record.session_id == session_id)
        {
            record
        } else {
            return false;
        };
        if record.transcript_path.as_deref() == Some(path.as_str()) {
            return false;
        }
        record.transcript_path = Some(path);
        if record.explicit_title.is_none() {
            record.title = None;
        }
        true
    }

    /// 处理一次生命周期事件（spec D5/D6/D7）。返回是否有状态变化（供广播）。
    pub fn apply_event(
        &self,
        kind: AgentKind,
        event: LifecycleEvent,
        session_id: &str,
        pid: Option<u32>,
        cwd: Option<String>,
        ts: u64,
    ) -> bool {
        self.apply_observed(kind, event, session_id, pid, cwd, ts, None)
            .changed
    }

    /// Classify and reject stale observations under the same lock as the state transition.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_observed(
        &self,
        kind: AgentKind,
        event: LifecycleEvent,
        session_id: &str,
        pid: Option<u32>,
        cwd: Option<String>,
        ts: u64,
        observation: Option<&Observation>,
    ) -> AppliedObservation {
        self.apply_observed_after_poll(kind, event, session_id, pid, cwd, ts, observation, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_observed_after_poll(
        &self,
        kind: AgentKind,
        event: LifecycleEvent,
        session_id: &str,
        pid: Option<u32>,
        cwd: Option<String>,
        ts: u64,
        observation: Option<&Observation>,
        display: Option<&Weak<()>>,
    ) -> AppliedObservation {
        self.apply_observed_with_presence(
            kind,
            event,
            session_id,
            pid,
            cwd,
            ts,
            observation,
            display,
            inspect_presence,
            presence_pid_alive,
        )
    }

    // Keep the guard on the common path so the binding cannot change before the update.
    // Only ambiguous Antigravity bindings need OS inspection, always outside the lock.
    fn lock_for_event(
        &self,
        kind: AgentKind,
        session_id: &str,
        pid: Option<u32>,
        inspect_presence: impl Fn(u32, &str) -> Ownership,
        pid_alive: impl Fn(u32) -> bool,
    ) -> Option<(MutexGuard<'_, Inner>, PidBinding)> {
        let mut inner = self.inner.lock().unwrap();
        let keep = PidBinding::Keep(pid);
        let Some(event_pid) = pid.filter(|_| kind == AgentKind::Antigravity) else {
            return Some((inner, keep));
        };
        let current_pid = |inner: &Inner| {
            inner
                .active
                .iter()
                .find(|r| r.kind == kind && r.session_id == session_id)
                .and_then(|r| r.pid)
        };
        let others_on_pid = |inner: &Inner| {
            inner
                .active
                .iter()
                .filter(|r| r.pid == pid && (r.kind != kind || r.session_id != session_id))
                .map(|r| (r.kind, r.session_id.clone()))
                .collect::<Vec<_>>()
        };
        let short_id = || session_id.chars().take(8).collect::<String>();
        for _ in 0..4 {
            let before_self = current_pid(&inner);
            let before_others = others_on_pid(&inner);
            if before_self == pid && before_others.is_empty() {
                return Some((inner, keep));
            }
            drop(inner);
            let ownership = inspect_presence(event_pid, session_id);
            let previous_alive = matches!(
                ownership,
                Ownership::PidOwnsOther {
                    session_locked_elsewhere: false,
                    ..
                } | Ownership::OwnedBySharedServer(_)
            ) && before_self
                .filter(|&p| p != event_pid)
                .is_some_and(&pid_alive);

            inner = self.inner.lock().unwrap();
            if current_pid(&inner) != before_self || others_on_pid(&inner) != before_others {
                continue;
            }
            return match ownership {
                Ownership::OwnedByPid | Ownership::Unknown => Some((inner, keep)),
                Ownership::OwnedBySharedServer(_) => {
                    if before_others.is_empty() && !previous_alive {
                        Some((inner, keep))
                    } else if previous_alive {
                        drop(inner);
                        note(format_args!(
                            "antigravity:{} split_brain_detected: shared-server event from process {event_pid} ignored while session belongs to another live process",
                            short_id()
                        ));
                        None
                    } else {
                        note(format_args!(
                            "antigravity:{} split_brain_detected: shared-server event from process {event_pid} stripped of process binding to protect active session(s) on that PID",
                            short_id()
                        ));
                        Some((inner, PidBinding::Strip))
                    }
                }
                Ownership::LockedByOther => {
                    drop(inner);
                    note(format_args!(
                        "antigravity:{} split_brain_detected: event from process {event_pid} ignored because another process holds its presence lock",
                        short_id()
                    ));
                    None
                }
                Ownership::PidOwnsOther {
                    others,
                    session_locked_elsewhere,
                } => {
                    if session_locked_elsewhere || previous_alive {
                        drop(inner);
                        note(format_args!(
                            "antigravity:{} split_brain_detected: event from process {event_pid} (foreground {others:?}) ignored while session belongs to another live process",
                            short_id()
                        ));
                        return None;
                    }
                    note(format_args!(
                        "antigravity:{} split_brain_detected: event from process {event_pid} (foreground {others:?}) stripped of process binding",
                        short_id()
                    ));
                    Some((inner, PidBinding::Strip))
                }
            };
        }
        // Repeated handoffs invalidated every inspection. Never rotate on stale evidence.
        None
    }

    fn reusable_ended_pid(
        &self,
        kind: AgentKind,
        session_id: &str,
        pid: Option<u32>,
    ) -> Option<u32> {
        if pid.is_some() {
            return None;
        }
        // Release the registry lock before checking the process.
        let old = self
            .inner
            .lock()
            .unwrap()
            .ended
            .iter()
            .find(|r| r.kind == kind && r.session_id == session_id)
            .and_then(|r| r.pid);
        old.filter(|&p| pid_alive(p))
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_observed_with_presence(
        &self,
        kind: AgentKind,
        event: LifecycleEvent,
        session_id: &str,
        event_pid: Option<u32>,
        cwd: Option<String>,
        ts: u64,
        observation: Option<&Observation>,
        display: Option<&Weak<()>>,
        inspect_presence: impl Fn(u32, &str) -> Ownership,
        pid_alive: impl Fn(u32) -> bool,
    ) -> AppliedObservation {
        if session_id.is_empty() {
            return AppliedObservation::default();
        }
        let now = if ts == 0 { now_secs() } else { ts };
        let pid = event_pid.filter(|_| observation.is_none_or(|o| !o.subagent));
        let reusable_pid = self.reusable_ended_pid(kind, session_id, pid);
        let Some((mut inner, binding)) =
            self.lock_for_event(kind, session_id, pid, inspect_presence, pid_alive)
        else {
            return AppliedObservation::default();
        };

        // A hook may have answered before resolving its PID. Recheck its ticket
        // under the same lock that protects PID rotation and lifecycle changes.
        if display.is_some_and(|ticket| ticket.strong_count() == 0) {
            return AppliedObservation::default();
        }

        if let Some(observation) = observation {
            if observation.subagent {
                // A sub-agent is not a session of its own: its events never change the session's
                // state, turn or current tool. One thing they do prove is that the session's work
                // is alive. A Claude background sub-agent keeps running after the main agent's
                // `Stop`, and its tool calls are then the only sign of life, so they feed the
                // working backstop (only while the session is working, they never wake it up).
                // A DeepSeek Harness sub-agent works while its parent waits inside the delegating
                // tool call, so its tool calls are the parent's only sign of life too.
                // Codex Multi-Agent V2 workers also keep a waiting root alive.
                // Grok sub-agent events stay entirely out of the session.
                if matches!(kind, AgentKind::Claude | AgentKind::Codex | AgentKind::Dsh)
                    && event == LifecycleEvent::Activity
                {
                    if let Some(record) = inner.active.iter_mut().find(|r| {
                        r.kind == kind
                            && r.session_id == session_id
                            && r.state == AgentState::Working
                    }) {
                        record.last_activity = record.last_activity.max(now);
                    }
                }
                return AppliedObservation::default();
            }
            // A second source may complete the same result with notification intent. Enrich
            // that result in place; it is not a new turn or a new completion receipt.
            if event == LifecycleEvent::TurnEnd {
                if let Some(new) = observation
                    .result
                    .as_ref()
                    .filter(|result| result.notify.is_some())
                {
                    let state = &mut *inner;
                    if let Some(old) = state
                        .active
                        .iter_mut()
                        .chain(state.ended.iter_mut())
                        .find(|record| record.kind == kind && record.session_id == session_id)
                        .and_then(|record| record.last_turn_result.as_mut())
                        .filter(|old| {
                            old.turn_id.is_some()
                                && old.turn_id == observation.turn_id
                                && old.outcome == new.outcome
                                && old.notify.is_none()
                        })
                    {
                        old.notify = new.notify;
                        return AppliedObservation {
                            accepted: true,
                            changed: true,
                            rotated: Vec::new(),
                        };
                    }
                }
            }
            if matches!(event, LifecycleEvent::TurnStart | LifecycleEvent::Activity) {
                if !inner.accepts_work(kind, event, session_id, observation) {
                    return AppliedObservation::default();
                }
            } else if event == LifecycleEvent::TurnEnd {
                let active = inner.active_turn(kind, session_id);
                if let Some(turn_id) = observation.turn_id.as_deref() {
                    if active.is_some_and(|current| current != turn_id) {
                        return AppliedObservation::default();
                    }
                    // A first tool can be anonymous until a later hook names its turn.
                    // A delayed end for a known closed turn cannot release that tool.
                    #[cfg(target_os = "macos")]
                    if kind == AgentKind::Codex
                        && inner.codex_polls.contains_key(session_id)
                        && inner.codex_turn_closed(session_id, turn_id)
                    {
                        return AppliedObservation::default();
                    }
                }
                if let Some(record) = inner.record(kind, session_id) {
                    if observation.turn_id.is_none()
                        && active.is_none()
                        && record.last_turn_result.is_some()
                        && observation.result.as_ref().is_none_or(|new| {
                            !new.outcome
                                .supersedes(record.last_turn_result.as_ref().unwrap().outcome)
                        })
                    {
                        return AppliedObservation::default();
                    }
                    if let Some(turn_id) = observation.turn_id.as_deref() {
                        if active.is_none()
                            && record
                                .last_turn_result
                                .as_ref()
                                .and_then(|result| result.turn_id.as_deref())
                                .is_some_and(|last| last != turn_id)
                        {
                            // An unstarted terminal cannot displace a known later round, even after
                            // its old ID has fallen outside the bounded terminal-before-start cache.
                            return AppliedObservation::default();
                        }
                        if record.closed_turn_ids.iter().any(|id| id == turn_id) {
                            // Reject duplicate closed terminals even after a newer round cleared
                            // `last_turn_result`; allow only a same-turn outcome upgrade while idle.
                            let allow_upgrade = active.is_none()
                                && record.state != AgentState::Working
                                && record.last_turn_result.as_ref().is_some_and(|old| {
                                    old.turn_id.as_deref() == Some(turn_id)
                                        && observation
                                            .result
                                            .as_ref()
                                            .is_some_and(|new| new.outcome.supersedes(old.outcome))
                                });
                            if !allow_upgrade {
                                return AppliedObservation::default();
                            }
                        }
                    }
                }
            }
        }

        // 轮换（spec D7）：同一 pid 上若已有「另一个 session」活动 → 旧的判结束。
        // A DeepSeek Harness host runs many live sessions in one process, so a shared pid says
        // nothing about one session replacing another; the host's exit still ends them all
        // through the liveness check.
        let mut changed = false;
        let pid = binding.pid();
        let mut rotated = Vec::new();
        if let Some(pid) = pid.filter(|_| kind != AgentKind::Dsh) {
            for mut r in drain_where(&mut inner.active, |r| {
                r.pid == Some(pid) && r.session_id != session_id
            }) {
                rotated.push((r.kind, r.session_id.clone(), r.state == AgentState::Working));
                note(format_args!(
                    "{} ended: process {pid} now belongs to {}:{}",
                    tag(&r),
                    kind.as_str(),
                    session_id.chars().take(8).collect::<String>()
                ));
                stop_active(&mut r, now);
                clear_turn_display(&mut r);
                r.state = AgentState::Ended;
                r.ended_at = Some(now);
                push_ended(&mut inner, r);
                changed = true;
            }
        }

        // 幂等登记 + 更新（任何事件都能建，不依赖 session-start）。
        let idx = inner
            .active
            .iter()
            .position(|r| r.kind == kind && r.session_id == session_id);
        let (idx, created) = match idx {
            Some(i) => {
                let r = &mut inner.active[i];
                if pid.is_some() {
                    if r.pid != pid {
                        note(format_args!(
                            "{} watched through process {:?} instead of {:?}",
                            tag(r),
                            pid,
                            r.pid
                        ));
                    }
                    r.pid = pid;
                } else {
                    changed |= binding.fill_or_strip(r);
                }
                if cwd.is_some() {
                    r.cwd = cwd;
                }
                r.last_activity = now;
                (i, false)
            }
            None => {
                // Resume（spec agent-lifecycle-tracking 2026-07-25）：同 (kind, session) 的已结束
                // 记录 → **复活并继承**累计工作时长/起点/编号。此前每次「结束→事件再来」都新建
                // 零时长记录，重启存活复核 + pid 误判会把同一会话拆成多条、累计时长归零重计
                // （用户实证：跑一上午只显示 30 分钟）。
                let idx = if let Some(idx) = revive_ended(
                    &mut inner,
                    kind,
                    session_id,
                    binding,
                    cwd.clone(),
                    now,
                    "an event arrived after it had ended",
                    true,
                    |old| Some(old) == reusable_pid,
                ) {
                    idx
                } else {
                    note(format_args!(
                        "{}:{} begins, watched through process {:?}",
                        kind.as_str(),
                        session_id.chars().take(8).collect::<String>(),
                        pid
                    ));
                    let seq = inner.alloc_seq(kind, session_id);
                    let explicit_entry =
                        crate::development::session::native_binding_allowed(kind, session_id)
                            .then(|| super::session_titles::get_entry(kind, session_id))
                            .flatten();
                    let title = explicit_entry.as_ref().map(|e| clean_title(&e.title));
                    let explicit_title_baseline = explicit_entry
                        .as_ref()
                        .and_then(|e| e.baseline_native_title.clone());
                    let explicit_title = explicit_entry.map(|e| e.title);
                    inner.active.push(AgentRecord {
                        failure_retention: None,
                        seq,
                        kind,
                        session_id: session_id.to_string(),
                        pid,
                        title,
                        explicit_title,
                        explicit_title_baseline,
                        cwd,
                        transcript_path: None,
                        forked_from_session_id: None,
                        silent: false,
                        parent_session_id: None,
                        parent_kind: None,
                        spawn_label: None,
                        spawn_depth: None,
                        supervisor_session_id: None,
                        supervisor_kind: None,
                        placement_label: None,
                        launch_id: None,
                        started_at: now,
                        last_activity: now,
                        active_elapsed_secs: 0,
                        active_since: None,
                        state: AgentState::Idle,
                        ended_at: None,
                        terminal: None,
                        current_tool: None,
                        turn_steps: 0,
                        turn_started_at: None,
                        active_turn_id: None,
                        last_turn_result: None,
                        pending_turn_result: None,
                        closed_turn_ids: VecDeque::new(),
                    });
                    inner.active.len() - 1
                };
                (idx, true)
            }
        };
        changed |= created;

        // 事件 → 状态。`changed` 决定是否持久化 + 广播：**Activity（工具心跳）在状态不变时返回
        // false**，避免长回合里每次工具调用都落盘/广播（last_activity 仍已在内存刷新，喂兜底超时；
        // 相对时间由前端 ticker + 15s 轮询广播兜底）。
        let prev = inner.active[idx].state;
        // An anonymous post-tool event can only sustain existing work. A delayed
        // report for the same identified turn cannot establish a new one either.
        #[cfg(target_os = "macos")]
        let same_turn_report = display.is_some()
            || observation.is_some_and(|report| match report.turn_id.as_deref() {
                Some(id) => inner.active_turn(kind, session_id) == Some(id),
                None => event == LifecycleEvent::Activity && report.tool_finished,
            });
        #[cfg(target_os = "macos")]
        if kind == AgentKind::Codex
            && matches!(event, LifecycleEvent::TurnStart | LifecycleEvent::Activity)
            && !same_turn_report
        {
            changed |= inner.begin_codex_work(session_id);
        }
        // A missing end hook can leave a closed ID on the record. A first tool
        // poll may also identify its turn before the registration arrives.
        let unbound_activity =
            event == LifecycleEvent::Activity && inner.recorded_turn(&inner.active[idx]).is_none();
        let ending_turn = if event == LifecycleEvent::TurnEnd
            && observation.is_some_and(|o| o.turn_id.is_none())
        {
            inner.active_turn(kind, session_id).map(str::to_owned)
        } else {
            None
        };
        let record = &mut inner.active[idx];
        let new_local_id =
            || (!uses_native_turn_ids(kind)).then(|| uuid::Uuid::new_v4().to_string());
        match (event, observation) {
            (LifecycleEvent::TurnStart, obs) => {
                changed |= record.last_turn_result.take().is_some();
                changed |= record.pending_turn_result.take().is_some();
                let id = obs.and_then(|o| o.turn_id.clone()).or_else(new_local_id);
                if record.active_turn_id != id {
                    // Codex does not poll at tool start. If TurnEnd was missed,
                    // this may be the only record of the displaced turn. Retire
                    // it even when the new TurnStart has no ID of its own.
                    #[cfg(target_os = "macos")]
                    if kind == AgentKind::Codex {
                        if let Some(previous) = record.active_turn_id.as_deref() {
                            remember_closed_turn(&mut record.closed_turn_ids, previous);
                        }
                    }
                    record.active_turn_id = id;
                    changed = true;
                }
            }
            (LifecycleEvent::Activity, obs) => {
                if obs.is_some_and(|o| o.tool_started) {
                    changed |= record.pending_turn_result.take().is_some();
                }
                if unbound_activity {
                    let id = obs.and_then(|o| effective_turn_id(kind, event, o));
                    // Activity can be the first sign of a turn when its start was missed.
                    if id.is_some() || obs.is_none_or(|o| !o.tool_finished) {
                        changed |= record.last_turn_result.take().is_some();
                        changed |= record.pending_turn_result.take().is_some();
                        let id = id.map(str::to_owned).or_else(new_local_id);
                        changed |= record.active_turn_id != id;
                        record.active_turn_id = id;
                    }
                }
            }
            (LifecycleEvent::TurnEnd, None) => {
                changed |= record.pending_turn_result.take().is_some();
                if let Some(id) = record.active_turn_id.take() {
                    changed = true;
                    if cfg!(target_os = "macos") && kind == AgentKind::Codex {
                        remember_closed_turn(&mut record.closed_turn_ids, &id);
                    }
                }
            }
            (LifecycleEvent::TurnEnd, Some(observation)) => {
                if observation.provisional {
                    if record.pending_turn_result != observation.result {
                        record.pending_turn_result = observation.result.clone();
                        changed = true;
                    }
                    return AppliedObservation {
                        accepted: false,
                        changed,
                        rotated,
                    };
                }
                let mut result = observation.result.clone();
                if result
                    .as_ref()
                    .is_some_and(|result| result.reason.as_deref() == Some("idle_observed"))
                {
                    result = record.pending_turn_result.take().or_else(|| {
                        record
                            .last_turn_result
                            .is_none()
                            .then(|| observation.result.clone())
                            .flatten()
                    });
                } else {
                    record.pending_turn_result = None;
                }
                if let Some(mut result) = result {
                    result.id = uuid::Uuid::new_v4().to_string();
                    result.at = now.saturating_mul(1000);
                    if result.turn_id.is_none() {
                        result.turn_id =
                            observation.turn_id.clone().or(ending_turn).or_else(|| {
                                record
                                    .last_turn_result
                                    .as_ref()
                                    .and_then(|previous| previous.turn_id.clone())
                            });
                    }
                    if let Some(id) = result.turn_id.as_ref() {
                        remember_closed_turn(&mut record.closed_turn_ids, id);
                    }
                    changed |= record.last_turn_result.as_ref() != Some(&result);
                    record.last_turn_result = Some(result);
                } else if cfg!(target_os = "macos") && kind == AgentKind::Codex {
                    if let Some(id) = observation.turn_id.as_deref().or(ending_turn.as_deref()) {
                        remember_closed_turn(&mut record.closed_turn_ids, id);
                    }
                }
                record.active_turn_id = None;
            }
            _ => {}
        }
        #[cfg(target_os = "macos")]
        if kind == AgentKind::Codex {
            if let Some(polls) = inner.codex_polls.get_mut(session_id) {
                changed |= std::mem::take(&mut polls.guard_cleared);
            }
            match event {
                LifecycleEvent::TurnEnd | LifecycleEvent::SessionEnd => {
                    inner.end_codex_polls(session_id);
                }
                LifecycleEvent::TurnStart => {
                    let current = inner.active[idx].active_turn_id.as_ref();
                    if current.is_none()
                        || inner
                            .codex_polls
                            .get(session_id)
                            .is_some_and(|p| p.turn_id.as_ref() != current)
                    {
                        inner.end_codex_polls(session_id);
                    }
                }
                // A guarded PostToolUse already replaced the display ticket.
                // PreToolUse does not poll. Invalidate a previous tool's late
                // clear without revoking the current turn's delivery rights.
                LifecycleEvent::Activity
                    if display.is_none()
                        && observation.is_some_and(|o| o.tool_started || o.tool_finished) =>
                {
                    if let Some(polls) = inner.codex_polls.get_mut(session_id) {
                        polls.display = Arc::new(());
                    }
                }
                _ => {}
            }
        }
        match event {
            LifecycleEvent::SessionStart => { /* 已确保登记，保持 Idle */ }
            LifecycleEvent::TurnStart => {
                inner.active[idx].state = AgentState::Working;
                changed |= start_active(&mut inner.active[idx], now);
                // Reset turn-local diagnostics without resetting the session's active total.
                inner.active[idx].turn_steps = 0;
                inner.active[idx].turn_started_at = Some(now);
                changed |= prev != AgentState::Working;
            }
            LifecycleEvent::Activity => {
                inner.active[idx].state = AgentState::Working;
                changed |= start_active(&mut inner.active[idx], now);
                // turn-start 缺失（hook 竞态 / 半装）时以首个心跳兜底记回合开始。
                if inner.active[idx].turn_started_at.is_none() {
                    inner.active[idx].turn_started_at = Some(now);
                }
                changed |= prev != AgentState::Working;
            }
            LifecycleEvent::TurnEnd => {
                changed |= stop_active(&mut inner.active[idx], now);
                inner.active[idx].state = AgentState::Idle;
                inner.active[idx].current_tool = None; // 回合结束不应残留在跑工具
                inner.active[idx].turn_steps = 0;
                inner.active[idx].turn_started_at = None;
                changed |= prev != AgentState::Idle;
            }
            LifecycleEvent::SessionEnd => {
                let mut r = inner.active.remove(idx);
                note(format_args!(
                    "{} ended: the agent said its session ended",
                    tag(&r)
                ));
                r.pending_turn_result = None;
                if let Some(turn_id) = r.active_turn_id.take() {
                    // SessionEnd can precede the last tool hook or even replace TurnEnd.
                    #[cfg(target_os = "macos")]
                    if kind == AgentKind::Codex {
                        remember_closed_turn(&mut r.closed_turn_ids, &turn_id);
                    }
                    if r.last_turn_result.is_none() {
                        r.last_turn_result = Some(TurnResult {
                            notify: None,
                            source: None,
                            id: uuid::Uuid::new_v4().to_string(),
                            outcome: super::result::TurnOutcome::Unknown,
                            turn_id: Some(turn_id),
                            reason: Some("session_closed".into()),
                            summary: None,
                            at: now.saturating_mul(1000),
                        });
                    }
                }
                stop_active(&mut r, now);
                r.state = AgentState::Ended;
                r.ended_at = Some(now);
                r.current_tool = None; // 会话结束清除
                r.turn_steps = 0;
                r.turn_started_at = None;
                push_ended(&mut inner, r);
                changed = true;
            }
        }
        AppliedObservation {
            accepted: true,
            changed,
            rotated,
        }
    }

    /// ask 调用顺带刷新活动 + 重置 TTL（spec D21）：仅刷新已存在的同家族 session，不新建。
    pub fn last_turn_result(&self, kind: AgentKind, session_id: &str) -> Option<TurnResult> {
        let inner = self.inner.lock().unwrap();
        inner
            .active
            .iter()
            .chain(inner.ended.iter())
            .find(|r| r.kind == kind && r.session_id == session_id)
            .and_then(|r| r.last_turn_result.clone())
    }

    /// Drops a conversation's record. A conversation that turned out to belong to another one (a
    /// sub-agent that reported before its parent said so, spec D17) is not a session of its own.
    /// Returns whether a record existed.
    pub fn forget_session(&self, kind: AgentKind, session_id: &str) -> bool {
        let mut inner = self.inner.lock().unwrap();
        #[cfg(target_os = "macos")]
        if kind == AgentKind::Codex {
            inner.evicted_codex_cli.remove(session_id);
            inner.codex_checks.remove(session_id);
            inner.closed_codex_turns.remove(session_id);
            inner.codex_polls.remove(session_id);
        }
        let before = inner.active.len() + inner.ended.len();
        inner
            .active
            .retain(|record| !(record.kind == kind && record.session_id == session_id));
        inner
            .ended
            .retain(|record| !(record.kind == kind && record.session_id == session_id));
        inner.active.len() + inner.ended.len() != before
    }

    /// Whether the session is tracked, active or recently ended. Read-only: unlike an observation it
    /// never creates a record, so a source with no hook of its own cannot invent sessions.
    pub fn knows_session(&self, kind: AgentKind, session_id: &str) -> bool {
        let inner = self.inner.lock().unwrap();
        inner
            .active
            .iter()
            .chain(inner.ended.iter())
            .any(|r| r.kind == kind && r.session_id == session_id)
    }

    /// Remove orphaned leases after a crash between updating the two persistent stores.
    pub fn reconcile_failure_retention(&self, pending: &[(AgentKind, String, String, u64)]) {
        let mut inner = self.inner.lock().unwrap();
        let Inner { active, ended, .. } = &mut *inner;
        for record in active.iter_mut().chain(ended.iter_mut()) {
            record.failure_retention =
                retention_for(record, pending, now_secs().saturating_mul(1000));
        }
        trim_ended(&mut inner, now_secs().saturating_mul(1000));
    }

    /// A card's lease protects its result from history eviction, never from session TTL.
    pub fn retain_failure(&self, kind: AgentKind, sid: &str, result: &str, expires_ms: u64) {
        let mut inner = self.inner.lock().unwrap();
        let Inner { active, ended, .. } = &mut *inner;
        if let Some(record) = active.iter_mut().chain(ended.iter_mut()).find(|r| {
            r.kind == kind
                && r.session_id == sid
                && r.last_turn_result
                    .as_ref()
                    .is_some_and(|last| last.id == result)
        }) {
            record.failure_retention = Some(FailureRetention {
                result_id: result.into(),
                expires_ms,
            });
        }
    }

    pub fn release_failure(&self, kind: AgentKind, sid: &str, result: &str) {
        let mut inner = self.inner.lock().unwrap();
        let Inner { active, ended, .. } = &mut *inner;
        for record in active.iter_mut().chain(ended.iter_mut()) {
            if record.kind == kind
                && record.session_id == sid
                && record
                    .failure_retention
                    .as_ref()
                    .is_some_and(|r| r.result_id == result)
            {
                record.failure_retention = None;
            }
        }
        trim_ended(&mut inner, now_secs().saturating_mul(1000));
    }

    /// Refresh activity without creating a new tracked session.
    pub fn touch_activity(&self, kind: AgentKind, session_id: &str, pid: Option<u32>) -> bool {
        self.touch_existing(kind, session_id, pid, false)
    }

    /// Auto-activation can be disabled after the CLI was registered. A fresh
    /// shell ask supersedes older observations only for that existing CLI.
    pub(crate) fn touch_existing(
        &self,
        kind: AgentKind,
        session_id: &str,
        pid: Option<u32>,
        fresh_shell_ask: bool,
    ) -> bool {
        #[cfg(not(target_os = "macos"))]
        let _ = fresh_shell_ask;
        if session_id.is_empty() {
            return false;
        }
        let now = now_secs();
        let Some((mut inner, binding)) =
            self.lock_for_event(kind, session_id, pid, inspect_presence, presence_pid_alive)
        else {
            return false;
        };
        if let Some(r) = inner
            .active
            .iter_mut()
            .find(|r| r.session_id == session_id && r.kind == kind)
        {
            r.last_activity = now;
            binding.fill_or_strip(r);
            #[cfg(target_os = "macos")]
            if fresh_shell_ask
                && kind == AgentKind::Codex
                && r.terminal.as_deref() != Some("codex-app")
            {
                inner.begin_codex_work(session_id);
            }
            true
        } else {
            false
        }
    }

    /// 拿不到 `session_id` 时按 **pid** 刷新活动（典型为 **MCP 模式**：agent 把 MCP server 的 env
    /// 清空，子进程只能靠进程树 walk 拿到 `(kind, pid)`，取不到会话 ID）。在活动记录里按 `(kind, pid)`
    /// 匹配**已存在**的 session 并刷新 `last_activity`；**只更新、绝不新建**——pid 是当次现取、真实存活的，
    /// 天然规避长寿 MCP server 旧 `session_id` 造成的「幽灵会话」。返回是否命中（供广播刷新相对时间）。
    pub fn touch_activity_by_pid(&self, kind: AgentKind, pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        let now = now_secs();
        let mut inner = self.inner.lock().unwrap();
        let mut hit = false;
        for r in inner
            .active
            .iter_mut()
            .filter(|r| r.kind == kind && r.pid == Some(pid))
        {
            r.last_activity = now;
            hit = true;
        }
        hit
    }

    /// PreToolUse 实时上报：置「当前工具」。命中已存在的同家族 session（daemon 已先 `apply_event` 登记）；
    /// 顺带置工作中 + 刷新活动 + 补 pid。**不落盘、不广播**（current_tool 仅内存 + snapshot，IM `/status`
    /// 拉取时现取；避免每次工具调用都持久化/广播）。找不到记录则 no-op。
    #[cfg(test)]
    pub fn set_current_tool(
        &self,
        kind: AgentKind,
        session_id: &str,
        pid: Option<u32>,
        name: String,
        object: Option<String>,
    ) {
        self.set_current_tool_after_poll(kind, session_id, pid, name, object, None);
    }

    pub(crate) fn set_current_tool_after_poll(
        &self,
        kind: AgentKind,
        session_id: &str,
        pid: Option<u32>,
        name: String,
        object: Option<String>,
        display: Option<&Weak<()>>,
    ) {
        if session_id.is_empty() {
            return;
        }
        let now = now_secs();
        let Some((mut inner, binding)) =
            self.lock_for_event(kind, session_id, pid, inspect_presence, presence_pid_alive)
        else {
            return;
        };
        if display.is_some_and(|ticket| ticket.strong_count() == 0) {
            return;
        }
        // The lifecycle event already advanced work identity before this display update.
        if let Some(r) = inner
            .active
            .iter_mut()
            .find(|r| r.session_id == session_id && r.kind == kind)
        {
            if r.state != AgentState::Working && r.active_turn_id.is_none() {
                r.last_turn_result = None;
                r.pending_turn_result = None;
            }
            r.state = AgentState::Working;
            r.last_activity = now;
            start_active(r, now);
            binding.fill_or_strip(r);
            r.current_tool = Some(CurrentTool {
                name,
                object,
                at: now,
            });
            // 每次 PreToolUse 记一步（回合内单调递增，turn-start/turn-end 清零）。
            r.turn_steps = r.turn_steps.saturating_add(1);
            if r.turn_started_at.is_none() {
                r.turn_started_at = Some(now);
            }
        }
    }

    /// PostToolUse 实时上报：清除「当前工具」（工具已跑完）。找不到记录则 no-op。
    #[cfg(test)]
    pub fn clear_current_tool(&self, kind: AgentKind, session_id: &str) {
        self.clear_current_tool_after_poll(kind, session_id, None);
    }

    pub(crate) fn clear_current_tool_after_poll(
        &self,
        kind: AgentKind,
        session_id: &str,
        display: Option<&Weak<()>>,
    ) {
        if session_id.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().unwrap();
        if display.is_some_and(|ticket| ticket.strong_count() == 0) {
            return;
        }
        if let Some(r) = inner
            .active
            .iter_mut()
            .find(|r| r.session_id == session_id && r.kind == kind)
        {
            r.current_tool = None;
        }
    }

    /// 「IM 会话期自动激活」无 hook 兜底：提问时把对应 session 标记为「工作中」。
    /// 不存在则新建；已存在则置为 Working 并刷新活动 / 补 pid（在途提问必然处于「工作中」turn 内）。
    /// 返回是否有状态变化（供广播）。
    pub fn upsert_working(
        &self,
        kind: AgentKind,
        session_id: &str,
        pid: Option<u32>,
        cwd: Option<String>,
    ) -> bool {
        if session_id.is_empty() {
            return false;
        }
        let now = now_secs();
        let reusable_pid = self.reusable_ended_pid(kind, session_id, pid);
        let Some((mut inner, binding)) =
            self.lock_for_event(kind, session_id, pid, inspect_presence, presence_pid_alive)
        else {
            return false;
        };
        #[cfg(target_os = "macos")]
        let resumed = kind == AgentKind::Codex && inner.begin_codex_work(session_id);
        #[cfg(not(target_os = "macos"))]
        let resumed = false;
        let existing = inner
            .active
            .iter()
            .position(|r| r.session_id == session_id && r.kind == kind)
            .map(|idx| (idx, false))
            .or_else(|| {
                revive_ended(
                    &mut inner,
                    kind,
                    session_id,
                    binding,
                    cwd.clone(),
                    now,
                    "an AskHuman request arrived after it had ended",
                    false,
                    |old| Some(old) == reusable_pid,
                )
                .map(|idx| (idx, true))
            });
        if let Some((idx, revived)) = existing {
            let r = &mut inner.active[idx];
            let was_working = r.state == AgentState::Working;
            r.state = AgentState::Working;
            r.last_activity = now;
            let timing_changed = start_active(r, now);
            // Retiring the previous round's result lets an anonymous working turn end cleanly
            // under its real TurnEnd ID without weakening stale-terminal guards.
            if !was_working && r.active_turn_id.is_none() {
                r.last_turn_result = None;
                r.pending_turn_result = None;
            }
            let binding_changed = !revived && binding.fill_or_strip(r);
            if !revived && r.cwd.is_none() && cwd.is_some() {
                r.cwd = cwd;
            }
            resumed || revived || binding_changed || !was_working || timing_changed
        } else {
            let pid = binding.pid();
            let seq = inner.alloc_seq(kind, session_id);
            let explicit_entry =
                crate::development::session::native_binding_allowed(kind, session_id)
                    .then(|| super::session_titles::get_entry(kind, session_id))
                    .flatten();
            let title = explicit_entry.as_ref().map(|e| clean_title(&e.title));
            let explicit_title_baseline = explicit_entry
                .as_ref()
                .and_then(|e| e.baseline_native_title.clone());
            let explicit_title = explicit_entry.map(|e| e.title);
            inner.active.push(AgentRecord {
                failure_retention: None,
                seq,
                kind,
                session_id: session_id.to_string(),
                pid,
                title,
                explicit_title,
                explicit_title_baseline,
                cwd,
                transcript_path: None,
                forked_from_session_id: None,
                silent: false,
                parent_session_id: None,
                parent_kind: None,
                spawn_label: None,
                spawn_depth: None,
                supervisor_session_id: None,
                supervisor_kind: None,
                placement_label: None,
                launch_id: None,
                started_at: now,
                last_activity: now,
                active_elapsed_secs: 0,
                active_since: Some(now),
                state: AgentState::Working,
                ended_at: None,
                terminal: None,
                current_tool: None,
                turn_steps: 0,
                turn_started_at: None,
                active_turn_id: None,
                last_turn_result: None,
                pending_turn_result: None,
                closed_turn_ids: VecDeque::new(),
            });
            true
        }
    }

    /// 进程存活轮询（spec D5）：有 pid 且已死 → 结束。返回是否有变化。
    pub fn poll_liveness(&self, ended: &mut Vec<(AgentKind, String, bool)>) -> bool {
        let now = now_secs();
        let mut inner = self.inner.lock().unwrap();
        let dead: Vec<AgentRecord> = drain_where(&mut inner.active, |r| {
            r.pid.map(|p| !pid_alive(p)).unwrap_or(false)
        });
        let changed = !dead.is_empty();
        for mut r in dead {
            ended.push((r.kind, r.session_id.clone(), r.state == AgentState::Working));
            note(format_args!(
                "{} ended: its process {} is gone (it was {})",
                tag(&r),
                r.pid.unwrap_or(0),
                if r.state == AgentState::Working {
                    "working"
                } else {
                    "idle"
                }
            ));
            stop_active(&mut r, now);
            clear_turn_display(&mut r);
            r.state = AgentState::Ended;
            r.ended_at = Some(now);
            push_ended(&mut inner, r);
        }
        changed
    }

    /// TTL 兜底（spec D12）：仅对**无 pid**的活动记录，超 TTL 无活动 → 结束。返回是否有变化。
    pub fn ttl_sweep(&self, ended: &mut Vec<(AgentKind, String, bool)>) -> bool {
        let now = now_secs();
        let mut inner = self.inner.lock().unwrap();
        let before = inner.ended.len();
        trim_ended(&mut inner, now.saturating_mul(1000));
        let expired: Vec<AgentRecord> = drain_where(&mut inner.active, |r| {
            r.pid.is_none() && now.saturating_sub(r.last_activity) > TTL_SECS
        });
        let changed = !expired.is_empty() || before != inner.ended.len();
        for mut r in expired {
            ended.push((r.kind, r.session_id.clone(), r.state == AgentState::Working));
            note(format_args!(
                "{} ended: nothing from it for {} s and it has no process to watch",
                tag(&r),
                now.saturating_sub(r.last_activity)
            ));
            let active_end = r.last_activity.min(now);
            stop_active(&mut r, active_end);
            clear_turn_display(&mut r);
            r.state = AgentState::Ended;
            r.ended_at = Some(now);
            push_ended(&mut inner, r);
        }
        changed
    }

    /// 在途 AskHuman 请求豁免：给「pid 命中在途请求集合」的活动记录刷新活动时间。
    /// daemon 每个轮询 tick 先调它（用所有在途请求的 agent pid），这样「等待人类回答 AskHuman」
    /// 期间对应 agent 的活动时间一直新鲜，`working_backstop_sweep` 永远不会把它降级为空闲。
    /// 返回是否命中（仅用于调试，不触发广播——刷新活动不改变状态）。
    pub fn refresh_by_pids(&self, pids: &[u32]) -> bool {
        if pids.is_empty() {
            return false;
        }
        let now = now_secs();
        let mut inner = self.inner.lock().unwrap();
        let mut hit = false;
        for r in inner.active.iter_mut() {
            if let Some(pid) = r.pid {
                if pids.contains(&pid) {
                    r.last_activity = now;
                    hit = true;
                }
            }
        }
        hit
    }

    /// 在途 AskHuman 豁免（**session_id 版**，与 `refresh_by_pids` 并列）：给「正等待人类回答」的
    /// **无 pid** agent（典型 Codex 共享 app-server / Claude 被 PID-scrub）按 `session_id` 刷新活动，
    /// 使其在等待期间不被 `working_backstop_sweep` 降级为空闲（有 pid 的由 `refresh_by_pids` 覆盖）。
    /// `session_id` 全局唯一，故不分家族匹配。返回是否命中（仅调试用，不触发广播——刷新不改状态）。
    pub fn refresh_by_session_ids(&self, session_ids: &[String]) -> bool {
        if session_ids.is_empty() {
            return false;
        }
        let now = now_secs();
        let mut inner = self.inner.lock().unwrap();
        let mut hit = false;
        for r in inner.active.iter_mut() {
            if session_ids.iter().any(|s| s == &r.session_id) {
                r.last_activity = now;
                hit = true;
            }
        }
        hit
    }

    /// 「工作中」兜底超时扫描：把「工作中」且距上次活动超过 `timeout_secs` 的记录降级为「空闲」。
    /// 兜底 Claude「用户打断回合」这类无 hook 场景（见 `WORKING_BACKSTOP_SECS`）。调用前应先用
    /// `refresh_by_pids` 豁免在途 AskHuman 的 agent。返回是否有变化（供广播）。
    pub fn working_backstop_sweep(&self, timeout_secs: u64) -> bool {
        let now = now_secs();
        let mut inner = self.inner.lock().unwrap();
        let mut changed = false;
        for r in inner.active.iter_mut() {
            if r.state == AgentState::Working && now.saturating_sub(r.last_activity) > timeout_secs
            {
                note(format_args!(
                    "{} idle: it was working but silent for {} s",
                    tag(r),
                    now.saturating_sub(r.last_activity)
                ));
                let active_end = r.last_activity.min(now);
                stop_active(r, active_end);
                clear_turn_display(r);
                r.state = AgentState::Idle;
                changed = true;
            }
        }
        changed
    }

    /// 手动把指定 session 的「工作中」记录置为「空闲」（状态窗口用户纠正漏 hook 卡死场景）。
    /// 仅当该记录存在且为「工作中」时生效；置空闲后刷新活动时间（避免下个 tick 立即被兜底重扫，
    /// 行为上即「已纠正」）。不动 pid/会话、不结束。返回是否有变化（供广播）。
    pub fn force_idle(&self, session_id: &str) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if let Some(r) = inner
            .active
            .iter_mut()
            .find(|r| r.session_id == session_id && r.state == AgentState::Working)
        {
            let now = now_secs();
            let active_end = r.last_activity.min(now);
            stop_active(r, active_end);
            clear_turn_display(r);
            r.state = AgentState::Idle;
            r.last_activity = now;
            return true;
        }
        false
    }

    /// 工作中 agent 数（spec D18：仅它与窗口连接阻止 daemon 空闲退出；空闲 agent 不算）。
    pub fn working_count(&self) -> usize {
        let inner = self.inner.lock().unwrap();
        inner
            .active
            .iter()
            .filter(|r| r.state == AgentState::Working)
            .count()
    }

    /// Whether any session of `kind` is working. Read-only and cheap: unlike [`Self::snapshot`] it
    /// refreshes no native titles and detects no terminals, so a background watcher can ask it
    /// without reading any agent's own files.
    pub fn has_working(&self, kind: AgentKind) -> bool {
        let inner = self.inner.lock().unwrap();
        inner
            .active
            .iter()
            .any(|r| r.kind == kind && r.state == AgentState::Working)
    }

    /// 空闲 agent 数（菜单栏状态展示用；不参与空闲退出判定）。
    pub fn idle_count(&self) -> usize {
        let inner = self.inner.lock().unwrap();
        inner
            .active
            .iter()
            .filter(|r| r.state == AgentState::Idle)
            .count()
    }

    /// 活动（工作中 / 空闲）会话的 session_id 集合（插话队列兜底清理用：不在此集合的会话
    /// 视为已结束，其待送达条目应清空）。
    pub fn active_session_ids(&self) -> Vec<String> {
        let inner = self.inner.lock().unwrap();
        inner.active.iter().map(|r| r.session_id.clone()).collect()
    }

    /// A PID-less CLI can age out while its loaded thread is still reachable.
    /// Preserve unread numbered text for that registration across history eviction.
    /// SessionEnd clears ordinary entries. On macOS the original Codex thread
    /// can retain unread numbered input even after its terminal closes.
    pub(crate) fn prune_interjections(&self, store: &super::interject::InterjectStore) -> bool {
        let inner = self.inner.lock().unwrap();
        store.retain_sessions_for(|sid, _unread| {
            #[cfg(target_os = "macos")]
            if _unread
                && (inner.evicted_codex_cli.contains_key(sid)
                    || inner
                        .ended
                        .iter()
                        .any(|r| r.session_id == sid && RetiredCodexCli::candidate(r).is_some()))
            {
                return true;
            }
            inner.active.iter().any(|r| r.session_id == sid)
        })
    }

    /// Session ids the registry tracked and saw end (it keeps the recent ones). A session that is
    /// active again under the same id is not over, and one the registry never tracked is not here:
    /// callers that act on "ended" must not mistake "unknown" for it.
    pub fn ended_session_ids(&self) -> Vec<String> {
        let inner = self.inner.lock().unwrap();
        let mut ids: Vec<String> = inner
            .ended
            .iter()
            .filter(|record| {
                !inner
                    .active
                    .iter()
                    .any(|active| active.session_id == record.session_id)
            })
            .map(|record| record.session_id.clone())
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// 弹窗 → Agent 状态窗口的严格寻址门控：只有家族与会话 ID 同时命中活动记录才算匹配。
    /// 不按 pid / cwd / 家族单独猜测，避免并发会话时把快捷入口指向错误 Agent。
    pub fn has_active_session(&self, kind: AgentKind, session_id: &str) -> bool {
        if !crate::development::session::native_binding_allowed(kind, session_id) {
            return false;
        }
        if session_id.is_empty() {
            return false;
        }
        self.inner
            .lock()
            .unwrap()
            .active
            .iter()
            .any(|record| record.kind == kind && record.session_id == session_id)
    }

    /// Narrow single-lock view used to validate Rex terminal ownership right before typing and
    /// pressing Enter, without refreshing titles or serializing the full registry.
    pub fn terminal_owner(
        &self,
        kind: AgentKind,
        session_id: &str,
        expected_result_id: Option<&str>,
    ) -> Option<TerminalOwnerSnapshot> {
        if !crate::development::session::native_binding_allowed(kind, session_id) {
            return None;
        }
        let inner = self.inner.lock().unwrap();
        let rec = inner
            .active
            .iter()
            .chain(inner.ended.iter())
            .find(|r| r.kind == kind && r.session_id == session_id)?;
        let shares_process = rec.pid.is_some_and(|pid| {
            inner.active.iter().any(|other| {
                other.pid == Some(pid)
                    && !(other.kind == rec.kind && other.session_id == rec.session_id)
                    && other.state != AgentState::Ended
                    && crate::development::session::native_binding_allowed(
                        other.kind,
                        &other.session_id,
                    )
            })
        });
        let valid_failure_result = expected_result_id.is_none_or(|id| {
            !id.is_empty()
                && rec.last_turn_result.as_ref().is_some_and(|res| {
                    res.id == id
                        && matches!(
                            res.outcome,
                            crate::agents::result::TurnOutcome::Failed
                                | crate::agents::result::TurnOutcome::Incomplete
                        )
                })
        });
        Some(TerminalOwnerSnapshot {
            state: rec.state,
            pid: rec.pid,
            shares_process,
            valid_failure_result,
        })
    }

    /// Persist the direct parent of a newly matched fork. The child may have already ended by the
    /// time the lifecycle event is processed, so both active and retained ended records are valid.
    pub fn set_fork_parent(&self, session_id: &str, parent_session_id: &str) -> bool {
        if session_id.is_empty() || parent_session_id.is_empty() || session_id == parent_session_id
        {
            return false;
        }
        let mut inner = self.inner.lock().unwrap();
        let Inner { active, ended, .. } = &mut *inner;
        let Some(record) = active
            .iter_mut()
            .chain(ended.iter_mut())
            .find(|record| record.session_id == session_id)
        else {
            return false;
        };
        if record.forked_from_session_id.as_deref() == Some(parent_session_id) {
            return false;
        }
        record.forked_from_session_id = Some(parent_session_id.to_string());
        true
    }

    /// Maximum graph traversal hops for lineage and supervision cycle checks (D7).
    pub const MAX_GRAPH_DEPTH: usize = 16;

    pub fn set_silent(&self, kind: AgentKind, session_id: &str, silent: bool) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let Inner { active, ended, .. } = &mut *inner;
        let Some(record) = active
            .iter_mut()
            .chain(ended.iter_mut())
            .find(|r| r.kind == kind && r.session_id == session_id)
        else {
            return false;
        };
        std::mem::replace(&mut record.silent, silent) != silent
    }

    pub fn is_silent(&self, kind: AgentKind, session_id: &str) -> bool {
        let inner = self.inner.lock().unwrap();
        inner
            .active
            .iter()
            .chain(inner.ended.iter())
            .any(|r| r.kind == kind && r.session_id == session_id && r.silent)
    }

    pub fn attach_silent_parent(
        &self,
        kind: AgentKind,
        session_id: &str,
        parent_session_id: &str,
        sub_label: Option<&str>,
    ) -> bool {
        if session_id == parent_session_id || parent_session_id.trim().is_empty() {
            return false;
        }
        let (parent_kind, parent_depth) = {
            let inner = self.inner.lock().unwrap();
            let mut records = inner.active.iter().chain(inner.ended.iter());
            let Some(child) = records
                .clone()
                .find(|r| r.kind == kind && r.session_id == session_id)
            else {
                return false;
            };
            if child.parent_session_id.is_some() || child.supervisor_session_id.is_some() {
                return false;
            }
            let Some(parent) = records.find(|r| r.session_id == parent_session_id) else {
                return false;
            };
            (parent.kind, parent.spawn_depth.unwrap_or(0))
        };
        self.set_spawn_lineage(
            kind,
            session_id,
            parent_kind,
            parent_session_id,
            sub_label,
            parent_depth.saturating_add(1),
            None,
            None,
        )
    }

    /// Bind immutable spawn birth lineage and optional initial supervisor to a session (D3).
    /// Rejects self-parenting or cycles exceeding `MAX_GRAPH_DEPTH`.
    #[allow(clippy::too_many_arguments)]
    pub fn set_spawn_lineage(
        &self,
        kind: AgentKind,
        session_id: &str,
        parent_kind: AgentKind,
        parent_session_id: &str,
        spawn_label: Option<&str>,
        spawn_depth: u8,
        supervisor: Option<(AgentKind, &str)>,
        placement_label: Option<&str>,
    ) -> bool {
        if session_id.trim().is_empty()
            || parent_session_id.trim().is_empty()
            || session_id == parent_session_id
        {
            return false;
        }
        let mut inner = self.inner.lock().unwrap();
        let Inner { active, ended, .. } = &mut *inner;
        // Cycle check: walking parent links from `parent_session_id` must not reach `session_id`.
        {
            let mut cursor = Some(parent_session_id.to_string());
            let mut hops = 0usize;
            while let Some(id) = cursor {
                if id == session_id || hops >= Self::MAX_GRAPH_DEPTH {
                    return false;
                }
                cursor = active
                    .iter()
                    .chain(ended.iter())
                    .find(|r| r.session_id == id)
                    .and_then(|r| r.parent_session_id.clone());
                hops += 1;
            }
        }
        let Some(record) = active
            .iter_mut()
            .chain(ended.iter_mut())
            .find(|r| r.kind == kind && r.session_id == session_id)
        else {
            return false;
        };
        if record.parent_session_id.is_some() {
            return false;
        }
        record.parent_session_id = Some(parent_session_id.to_string());
        record.parent_kind = Some(parent_kind);
        record.spawn_label = spawn_label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(64).collect());
        record.spawn_depth = Some(spawn_depth.min(Self::MAX_GRAPH_DEPTH as u8));
        if let Some((sup_kind, sup_id)) = supervisor {
            if sup_id != session_id {
                record.supervisor_kind = Some(sup_kind);
                record.supervisor_session_id = Some(sup_id.to_string());
            }
        }
        if let Some(label) = placement_label.map(str::trim).filter(|s| !s.is_empty()) {
            record.placement_label = Some(label.to_string());
        }
        true
    }

    /// Count active (non-ended) children directly spawned by `parent_session_id`.
    pub fn active_children_count(&self, parent_session_id: &str) -> usize {
        let inner = self.inner.lock().unwrap();
        inner
            .active
            .iter()
            .filter(|r| {
                r.state != AgentState::Ended
                    && r.parent_session_id.as_deref() == Some(parent_session_id)
            })
            .count()
    }

    /// Compute the nesting depth of `session_id` along `parent_session_id` links (0 = root).
    pub fn spawn_depth_of(&self, session_id: &str) -> u8 {
        let inner = self.inner.lock().unwrap();
        if let Some(depth) = inner
            .active
            .iter()
            .chain(inner.ended.iter())
            .find(|r| r.session_id == session_id)
            .and_then(|r| r.spawn_depth)
        {
            return depth;
        }
        let mut depth = 0u8;
        let mut cursor = Some(session_id.to_string());
        while let Some(id) = cursor {
            if (depth as usize) >= Self::MAX_GRAPH_DEPTH {
                return Self::MAX_GRAPH_DEPTH as u8;
            }
            let next = inner
                .active
                .iter()
                .chain(inner.ended.iter())
                .find(|r| r.session_id == id)
                .and_then(|r| r.parent_session_id.clone());
            if next.is_some() {
                depth = depth.saturating_add(1);
            }
            cursor = next;
        }
        depth
    }

    pub fn session_working(&self, kind: AgentKind, id: &str) -> bool {
        self.inner
            .lock()
            .unwrap()
            .active
            .iter()
            .any(|r| r.kind == kind && r.session_id == id && r.state == AgentState::Working)
    }

    /// Return active child session IDs supervised by `supervisor_session_id`.
    pub fn supervised_children_of(&self, supervisor_session_id: &str) -> Vec<(AgentKind, String)> {
        self.supervised_children(supervisor_session_id, false)
    }

    pub fn working_supervised_children_of(
        &self,
        supervisor_session_id: &str,
    ) -> Vec<(AgentKind, String)> {
        self.supervised_children(supervisor_session_id, true)
    }

    fn supervised_children(
        &self,
        supervisor_session_id: &str,
        working_only: bool,
    ) -> Vec<(AgentKind, String)> {
        let inner = self.inner.lock().unwrap();
        inner
            .active
            .iter()
            .filter(|r| {
                r.state != AgentState::Ended
                    && (!working_only || r.state == AgentState::Working)
                    && r.supervisor_session_id.as_deref() == Some(supervisor_session_id)
            })
            .map(|r| (r.kind, r.session_id.clone()))
            .collect()
    }

    /// Read the active supervisor `(kind, session_id)` of a session if any.
    pub fn supervisor_of(&self, kind: AgentKind, session_id: &str) -> Option<(AgentKind, String)> {
        let inner = self.inner.lock().unwrap();
        let rec = inner
            .active
            .iter()
            .find(|r| r.kind == kind && r.session_id == session_id)?;
        Some((rec.supervisor_kind?, rec.supervisor_session_id.clone()?))
    }

    /// Dynamically attach `supervisor` to `target` (cycle-checked, D3).
    pub fn set_supervisor(
        &self,
        target_kind: AgentKind,
        target_session_id: &str,
        supervisor_kind: AgentKind,
        supervisor_session_id: &str,
    ) -> Result<bool, &'static str> {
        if target_session_id == supervisor_session_id {
            return Err("supervisionCycle");
        }
        let mut inner = self.inner.lock().unwrap();
        // Verify supervisor is live and walking its supervisor chain never reaches target.
        let sup_live = inner.active.iter().any(|r| {
            r.kind == supervisor_kind
                && r.session_id == supervisor_session_id
                && r.state != AgentState::Ended
        });
        if !sup_live {
            return Err("supervisorNotActive");
        }
        let mut cursor = Some(supervisor_session_id.to_string());
        let mut hops = 0usize;
        while let Some(id) = cursor {
            if id == target_session_id || hops >= Self::MAX_GRAPH_DEPTH {
                return Err("supervisionCycle");
            }
            cursor = inner
                .active
                .iter()
                .find(|r| r.session_id == id)
                .and_then(|r| r.supervisor_session_id.clone());
            hops += 1;
        }
        let Some(rec) = inner
            .active
            .iter_mut()
            .find(|r| r.kind == target_kind && r.session_id == target_session_id)
        else {
            return Err("sessionNotFound");
        };
        if rec.supervisor_kind == Some(supervisor_kind)
            && rec.supervisor_session_id.as_deref() == Some(supervisor_session_id)
        {
            return Ok(false);
        }
        rec.supervisor_kind = Some(supervisor_kind);
        rec.supervisor_session_id = Some(supervisor_session_id.to_string());
        Ok(true)
    }

    /// Clear dynamic supervision on a session, returning previous supervisor if present (D3).
    pub fn clear_supervisor(
        &self,
        target_kind: AgentKind,
        target_session_id: &str,
    ) -> Option<(AgentKind, String)> {
        let mut inner = self.inner.lock().unwrap();
        let Inner { active, ended, .. } = &mut *inner;
        let rec = active
            .iter_mut()
            .chain(ended.iter_mut())
            .find(|r| r.kind == target_kind && r.session_id == target_session_id)?;
        let prev = rec.supervisor_kind.zip(rec.supervisor_session_id.clone());
        rec.supervisor_kind = None;
        rec.supervisor_session_id = None;
        prev
    }

    /// Clear supervision pointers referencing an ended supervisor; returns affected child sessions.
    pub fn detach_children_of_supervisor(
        &self,
        supervisor_session_id: &str,
    ) -> Vec<(AgentKind, String)> {
        let mut inner = self.inner.lock().unwrap();
        let mut detached = Vec::new();
        for rec in inner.active.iter_mut() {
            if rec.supervisor_session_id.as_deref() == Some(supervisor_session_id) {
                rec.supervisor_kind = None;
                rec.supervisor_session_id = None;
                detached.push((rec.kind, rec.session_id.clone()));
            }
        }
        detached
    }

    /// Bind an inherited AskHuman launch UUID to a lifecycle session. Invalid values are ignored;
    /// callers may invoke this on every hook event so daemon restarts can recover the association.
    pub fn set_launch_id(&self, session_id: &str, launch_id: &str) -> bool {
        let Ok(id) = uuid::Uuid::parse_str(launch_id) else {
            return false;
        };
        let id = id.hyphenated().to_string();
        let mut inner = self.inner.lock().unwrap();
        let Inner { active, ended, .. } = &mut *inner;
        let Some(record) = active
            .iter_mut()
            .chain(ended.iter_mut())
            .find(|record| record.session_id == session_id)
        else {
            return false;
        };
        if record.launch_id.is_some() {
            // A session keeps the identity inherited at launch. A later hook must not retarget it.
            return false;
        }
        record.launch_id = Some(id);
        #[cfg(target_os = "windows")]
        {
            record.terminal =
                Some(crate::integrations::terminal_focus::windows_terminal_kind().to_string());
        }
        true
    }

    /// The terminal a test says a session runs in, instead of the one found from its process.
    #[cfg(test)]
    pub fn set_terminal_for_test(&self, session_id: &str, terminal: &str) {
        let mut inner = self.inner.lock().unwrap();
        let Inner { active, ended, .. } = &mut *inner;
        for record in active
            .iter_mut()
            .chain(ended.iter_mut())
            .filter(|record| record.session_id == session_id)
        {
            record.terminal = Some(terminal.into());
        }
    }

    /// Resolve a unique active session owned by `pid` (optionally filtered by `kind`).
    /// Returns `None` when zero or multiple active sessions share `pid`.
    pub fn active_session_by_pid(
        &self,
        kind: Option<AgentKind>,
        pid: u32,
    ) -> Option<(AgentKind, String)> {
        if pid == 0 {
            return None;
        }
        let inner = self.inner.lock().unwrap();
        let mut matches = inner.active.iter().filter(|record| {
            record.pid == Some(pid)
                && kind.is_none_or(|k| record.kind == k)
                && crate::development::session::native_binding_allowed(
                    record.kind,
                    &record.session_id,
                )
        });
        let first = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        Some((first.kind, first.session_id.clone()))
    }

    /// Set or clear an explicit external title on any tracked record for `(kind, session_id)`.
    /// Stores `baseline_native_title` alongside the title so a later manual rename in the native
    /// Agent supersedes it (last-writer-wins). On clear, a known native name replaces the
    /// override immediately. Returns `true` when at least one record changed.
    pub fn set_explicit_title(
        &self,
        kind: AgentKind,
        session_id: &str,
        title: Option<&str>,
        baseline_native_title: Option<&str>,
    ) -> bool {
        if session_id.trim().is_empty() {
            return false;
        }
        let next_explicit = match title {
            Some(raw) => match super::session_titles::sanitize(raw) {
                Some(clean) => Some(clean),
                None => return false,
            },
            None => None,
        };
        let next_baseline = next_explicit
            .as_ref()
            .and_then(|_| baseline_native_title.and_then(super::session_titles::normalize_native));
        let next_list = next_explicit
            .as_deref()
            .or(baseline_native_title)
            .map(clean_title);
        let mut inner = self.inner.lock().unwrap();
        let Inner {
            active,
            ended,
            title_checks,
            ..
        } = &mut *inner;
        let mut changed = false;
        for record in active.iter_mut().chain(ended.iter_mut()) {
            if record.kind != kind || record.session_id != session_id {
                continue;
            }
            match (&next_explicit, &next_list) {
                (Some(explicit), Some(list)) => {
                    if record.explicit_title.as_deref() != Some(explicit.as_str())
                        || record.explicit_title_baseline != next_baseline
                        || record.title.as_deref() != Some(list.as_str())
                    {
                        record.explicit_title = Some(explicit.clone());
                        record.explicit_title_baseline = next_baseline.clone();
                        record.title = Some(list.clone());
                        changed = true;
                    }
                }
                _ => {
                    if record.explicit_title.is_some()
                        || record.explicit_title_baseline.is_some()
                        || (next_list.is_some() && record.title != next_list)
                    {
                        record.explicit_title = None;
                        record.explicit_title_baseline = None;
                        record.title = next_list.clone();
                        title_checks.remove(&(kind, session_id.to_string()));
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    /// Check tracked sessions that currently hold an explicit title against their live native
    /// manual title. Any session whose manual title changed since its baseline snapshot yields
    /// to the manual title, clears the stale explicit override, and is returned as
    /// `(kind, session_id, new_full_title)` so the daemon can persist and refresh all surfaces.
    pub fn reconcile_explicit_titles(
        &self,
        codex_config: &crate::codex_desktop::Config,
    ) -> Vec<(AgentKind, String, String)> {
        self.reconcile_explicit_titles_with(None, None, |kind, session_id| {
            super::title::manual_native_title(kind, session_id, codex_config)
        })
    }

    fn reconcile_explicit_titles_with(
        &self,
        only_session: Option<&str>,
        throttle_now: Option<Instant>,
        read_manual: impl Fn(AgentKind, &str) -> Option<String>,
    ) -> Vec<(AgentKind, String, String)> {
        let candidates = {
            let mut guard = self.inner.lock().unwrap();
            let Inner {
                active,
                ended,
                title_checks,
                ..
            } = &mut *guard;
            let mut list = Vec::new();
            for record in active.iter().chain(ended.iter()) {
                if only_session.is_some_and(|id| record.session_id != id) {
                    continue;
                }
                let Some(explicit) = record.explicit_title.as_ref() else {
                    continue;
                };
                if let Some(now) = throttle_now {
                    let key = (record.kind, record.session_id.clone());
                    if title_checks
                        .get(&key)
                        .is_some_and(|at| now.saturating_duration_since(*at) < TITLE_REFRESH_TTL)
                    {
                        continue;
                    }
                    title_checks.insert(key, now);
                }
                list.push((
                    record.kind,
                    record.session_id.clone(),
                    explicit.clone(),
                    record.explicit_title_baseline.clone(),
                ));
            }
            list
        };
        if candidates.is_empty() {
            return Vec::new();
        }
        let mut matches = Vec::new();
        for (kind, session_id, held_explicit, held_baseline) in candidates {
            let current_manual = read_manual(kind, &session_id);
            if let Some(superseded) = super::session_titles::manual_title_supersedes(
                kind,
                &held_explicit,
                held_baseline.as_deref(),
                current_manual.as_deref(),
            ) {
                matches.push((kind, session_id, held_explicit, held_baseline, superseded));
            }
        }
        if matches.is_empty() {
            return Vec::new();
        }
        let mut applied = Vec::new();
        {
            let mut guard = self.inner.lock().unwrap();
            let Inner {
                active,
                ended,
                title_checks,
                ..
            } = &mut *guard;
            for (kind, session_id, held_explicit, held_baseline, new_title) in matches {
                let list_title = clean_title(&new_title);
                let mut hit = false;
                for record in active.iter_mut().chain(ended.iter_mut()) {
                    // Only supersede if a newer `agents title` call did not replace the entry
                    // while we were reading disk.
                    if record.kind == kind
                        && record.session_id == session_id
                        && record.explicit_title.as_deref() == Some(held_explicit.as_str())
                        && record.explicit_title_baseline == held_baseline
                    {
                        record.explicit_title = None;
                        record.explicit_title_baseline = None;
                        record.title = Some(list_title.clone());
                        hit = true;
                    }
                }
                if hit {
                    title_checks.remove(&(kind, session_id.clone()));
                    applied.push((kind, session_id, new_title));
                }
            }
        }
        for (kind, session_id, new_title) in &applied {
            let _ = super::session_titles::clear(*kind, session_id);
            // The user renamed the session in the Agent, over a title it was given from here.
            super::title_history::observe(
                *kind,
                session_id,
                new_title,
                super::title_history::TitleSource::Manual,
                self.cwd_of(*kind, session_id).as_deref(),
            );
        }
        applied
    }

    /// Read an already-known title, including explicit and desktop-provided names, for an exact session.
    pub fn cached_session_title(&self, kind: AgentKind, session_id: &str) -> Option<String> {
        if crate::development::session::native_binding_allowed(kind, session_id) {
            if let Some(explicit) = super::session_titles::get(kind, session_id) {
                return Some(explicit);
            }
        }
        let inner = self.inner.lock().unwrap();
        inner
            .active
            .iter()
            .chain(inner.ended.iter())
            .find(|record| record.kind == kind && record.session_id == session_id)
            .and_then(|record| {
                record
                    .explicit_title
                    .clone()
                    .or_else(|| record.title.clone())
            })
            .filter(|title| !title.trim().is_empty())
    }

    /// Re-reads the native name of each requested session whose last read is older than
    /// [`TITLE_REFRESH_TTL`] ([`TITLE_MISSING_TTL`] while it has no title), so a rename — or a name
    /// the agent only generated after the first read — reaches the status window, tray, IM and
    /// phone lists built from this registry. Nothing runs on a timer: this is called when such a
    /// list is built, and the throttle keeps frequent callers (watch ticks) from re-reading files.
    fn refresh_titles(&self, only_session: Option<&str>) {
        let codex_config = std::cell::OnceCell::new();
        let now = Instant::now();
        let _ = self.reconcile_explicit_titles_with(only_session, Some(now), |kind, session_id| {
            let config = codex_config.get_or_init(|| {
                crate::codex_desktop::shared()
                    .config
                    .lock()
                    .unwrap()
                    .clone()
            });
            super::title::manual_native_title(kind, session_id, config)
        });
        self.refresh_titles_with(only_session, now, |kind, session_id, cached| {
            let config = codex_config.get_or_init(|| {
                crate::codex_desktop::shared()
                    .config
                    .lock()
                    .unwrap()
                    .clone()
            });
            // The read runs outside the registry lock, so the project can be looked up in it here.
            let project = self.cwd_of(kind, session_id);
            super::title_history::resolve_list_title_recorded(
                kind,
                session_id,
                cached,
                config,
                project.as_deref(),
            )
        });
    }

    /// The working directory a tracked session was last seen in.
    pub fn cwd_of(&self, kind: AgentKind, session_id: &str) -> Option<String> {
        let inner = self.inner.lock().unwrap();
        inner
            .active
            .iter()
            .chain(inner.ended.iter())
            .find(|record| record.kind == kind && record.session_id == session_id)
            .and_then(|record| record.cwd.clone())
            .filter(|cwd| !cwd.trim().is_empty())
    }

    /// The process that reported a tracked session; for DeepSeek Harness, the host it runs in.
    pub fn pid_of(&self, kind: AgentKind, session_id: &str) -> Option<u32> {
        let inner = self.inner.lock().unwrap();
        inner
            .active
            .iter()
            .chain(inner.ended.iter())
            .find(|record| record.kind == kind && record.session_id == session_id)
            .and_then(|record| record.pid)
    }

    /// The process of a session that is still being tracked as running, `None` once it ended or
    /// when the process is gone. A pid of an ended session may belong to another program by now,
    /// so anything that acts on the process must use this rather than [`Self::pid_of`].
    pub fn live_pid_of(&self, kind: AgentKind, session_id: &str) -> Option<u32> {
        let pid = {
            let inner = self.inner.lock().unwrap();
            inner
                .active
                .iter()
                .find(|record| record.kind == kind && record.session_id == session_id)
                .and_then(|record| record.pid)?
        };
        super::detect::pid_alive(pid).then_some(pid)
    }

    /// [`Self::refresh_titles`] with the clock and the reader injected. `read` gets the title the
    /// record holds now and returns the one it should hold; the files are read outside the lock.
    fn refresh_titles_with(
        &self,
        only_session: Option<&str>,
        now: Instant,
        read: impl Fn(AgentKind, &str, Option<String>) -> Option<String>,
    ) {
        let stale = {
            let mut guard = self.inner.lock().unwrap();
            let Inner {
                active,
                ended,
                title_checks,
                ..
            } = &mut *guard;
            let mut stale = Vec::new();
            for record in active.iter().chain(ended.iter()) {
                if only_session.is_some_and(|id| record.session_id != id) {
                    continue;
                }
                // Explicit external titles take highest priority and are never overwritten by native reads.
                if record.explicit_title.is_some() {
                    continue;
                }
                // The Codex desktop bridge pushes these titles itself (`update_desktop`).
                // Only re-read from disk if the title was cleared.
                if record.terminal.as_deref() == Some("codex-app") && record.title.is_some() {
                    continue;
                }
                let ttl = if record.title.is_some() {
                    TITLE_REFRESH_TTL
                } else {
                    TITLE_MISSING_TTL
                };
                let key = (record.kind, record.session_id.clone());
                if title_checks
                    .get(&key)
                    .is_some_and(|at| now.saturating_duration_since(*at) < ttl)
                {
                    continue;
                }
                stale.push((record.kind, record.session_id.clone(), record.title.clone()));
            }
            if !stale.is_empty() {
                // Marked before reading, so a concurrent snapshot does not read the same files.
                for (kind, session_id, _) in &stale {
                    title_checks.insert((*kind, session_id.clone()), now);
                }
                title_checks.retain(|(kind, session_id), _| {
                    active
                        .iter()
                        .chain(ended.iter())
                        .any(|r| r.kind == *kind && &r.session_id == session_id)
                });
            }
            stale
        };
        if stale.is_empty() {
            return;
        }
        let read_titles: Vec<_> = stale
            .into_iter()
            .map(|(kind, session_id, held)| {
                let found = read(kind, &session_id, held.clone());
                (kind, session_id, held, found)
            })
            .collect();
        let mut guard = self.inner.lock().unwrap();
        let inner = &mut *guard;
        for (kind, session_id, held, found) in read_titles {
            let Some(found) = found else { continue };
            let Inner { active, ended, .. } = &mut *inner;
            for record in active.iter_mut().chain(ended.iter_mut()) {
                // A record whose title changed while the files were read (an explicit title, a
                // desktop push, or a new transcript path) keeps what it got.
                if record.kind == kind
                    && record.session_id == session_id
                    && record.explicit_title.is_none()
                    && record.title == held
                {
                    record.title = Some(found.clone());
                }
            }
        }
    }

    /// Resolve only daemon-registered focus fields for a live session.
    pub fn focus_identity(
        &self,
        session_id: &str,
    ) -> Option<(AgentKind, Option<u32>, Option<String>)> {
        let inner = self.inner.lock().unwrap();
        let record = inner
            .active
            .iter()
            .find(|record| record.session_id == session_id)?;
        if !crate::development::session::native_binding_allowed(record.kind, session_id) {
            return None;
        }
        Some((record.kind, record.pid, record.launch_id.clone()))
    }

    /// 权限授权管理面板的分组增强（spec codex-permission-remember §6.3）：按 session_id 在
    /// 活动与已结束记录中查标题 / 项目名（标题按 TTL 重读原生名，见 `refresh_titles`）。
    /// 不在册返回 None，面板回退显示缩短的 session id。
    pub fn session_display(&self, session_id: &str) -> Option<(String, String)> {
        self.refresh_titles(None);
        let inner = self.inner.lock().unwrap();
        let record = inner
            .active
            .iter()
            .chain(inner.ended.iter())
            .find(|r| r.session_id == session_id)?;
        let project = record
            .cwd
            .as_deref()
            .map(crate::project::display_name)
            .unwrap_or_default();
        Some((record.title.clone().unwrap_or_default(), project))
    }

    /// 托盘「Agent 状态」子菜单摘要（spec agent-interject D7）：仅活动会话，**工作中在前**、
    /// 组内按最近活动倒序；ended 不含。`pending_interject` 恒 false，由 daemon 按插话队列注入。
    #[cfg(test)]
    pub fn tray_agent_infos(&self) -> Vec<crate::ipc::TrayAgentInfo> {
        self.tray_agent_entries()
            .into_iter()
            .map(|(info, _)| info)
            .collect()
    }

    /// Pair each active summary with the inputs needed by AgentMessenger.
    pub fn tray_agent_entries(&self) -> Vec<(crate::ipc::TrayAgentInfo, serde_json::Value)> {
        // Refresh titles once for both views.
        self.refresh_titles(None);
        let mut inner = self.inner.lock().unwrap();
        // 终端类型惰性补齐（与 snapshot 同口径）：终端决定「聚焦终端」显隐。
        for r in inner.active.iter_mut() {
            if r.terminal.is_none() {
                if let Some(pid) = r.pid {
                    r.terminal = Some(
                        super::detect::terminal_kind(pid)
                            .unwrap_or("other")
                            .to_string(),
                    );
                }
            }
        }
        let mut list: Vec<AgentRecord> = inner.active.clone();
        let session_seqs: std::collections::HashMap<String, u64> = inner
            .active
            .iter()
            .chain(inner.ended.iter())
            .map(|record| (record.session_id.clone(), record.seq))
            .collect();
        list.sort_by(|a, b| {
            let rank = |r: &AgentRecord| match r.state {
                AgentState::Working => 0u8,
                _ => 1u8,
            };
            rank(a)
                .cmp(&rank(b))
                .then(b.last_activity.cmp(&a.last_activity))
        });
        drop(inner);
        list.into_iter()
            .map(|r| {
                let info = crate::ipc::TrayAgentInfo {
                    session_id: r.session_id.clone(),
                    seq: r.seq,
                    kind: r.kind.as_str().to_string(),
                    title: r.title.clone().unwrap_or_default(),
                    forked_from_seq: r
                        .forked_from_session_id
                        .as_ref()
                        .and_then(|parent_id| session_seqs.get(parent_id).copied()),
                    project_name: r
                        .cwd
                        .as_deref()
                        .map(crate::project::display_name)
                        .unwrap_or_default(),
                    cwd: r.cwd.clone(),
                    state: match r.state {
                        AgentState::Working => "working",
                        _ => "idle",
                    }
                    .to_string(),
                    can_send: None,
                    pending_interject: false,
                    focusable: match r.terminal.as_deref() {
                        Some("apple-terminal") | Some("iterm2") | Some("rex") => r.pid.is_some(),
                        Some("windows-terminal") => r.launch_id.is_some(),
                        _ => false,
                    },
                    forkable: r
                        .cwd
                        .as_deref()
                        .is_some_and(|cwd| std::path::Path::new(cwd).is_dir())
                        && crate::integrations::agent_launch::fork_readiness(r.kind).ready
                        && crate::agents::transcript_full::transcript_mtime(r.kind, &r.session_id)
                            .is_some(),
                    pid: r.pid,
                    launch_id: r.launch_id.clone(),
                    // Filled in by the daemon from the away engine.
                    mode: None,
                };
                let mut rec = serde_json::json!({
                    "kind": info.kind, "sessionId": info.session_id, "state": info.state,
                    "silent": r.silent,
                    "pid": r.pid, "terminal": r.terminal, "transcriptPath": r.transcript_path,
                });
                if r.terminal.as_deref() == Some("codex-app") {
                    let connected = crate::codex_desktop::shared()
                        .session(&r.session_id)
                        .is_some_and(|s| s.connected);
                    rec["desktop"] = serde_json::json!({"connected": connected});
                }
                (info, rec)
            })
            .collect()
    }

    /// 构造全量快照（解析缺失标题并缓存）。返回 agents 列表 Value（前端按类型分组、按状态排序）。
    /// Merge desktop and hook observations under the real session id.
    pub fn update_desktop(&self, id: &str, title: &str, cwd: &str, active: bool) {
        let unchanged = self
            .inner
            .lock()
            .unwrap()
            .active
            .iter()
            .any(|r| r.session_id == id && (r.state == AgentState::Working) == active);
        if !unchanged || active {
            self.apply_event(
                AgentKind::Codex,
                if active {
                    LifecycleEvent::Activity
                } else {
                    LifecycleEvent::TurnEnd
                },
                id,
                None,
                Some(cwd.into()),
                0,
            );
        }
        self.annotate_desktop(id, title, cwd);
    }

    pub fn annotate_desktop(&self, id: &str, title: &str, cwd: &str) {
        let _ = self.annotate_desktop_manual(id, title, None, cwd);
    }

    /// Update desktop metadata for a Codex App session, yielding an active explicit title when
    /// `manual_title` (`threads.name`) changed since its baseline snapshot. Returns
    /// `Some(superseded_full_title)` when an explicit title was superseded so callers can clear
    /// persisted state and refresh all surfaces.
    pub fn annotate_desktop_manual(
        &self,
        id: &str,
        title: &str,
        manual_title: Option<&str>,
        cwd: &str,
    ) -> Option<String> {
        let mut superseded = None;
        let mut plain_title = false;
        if let Some(r) = self
            .inner
            .lock()
            .unwrap()
            .active
            .iter_mut()
            .find(|r| r.session_id == id)
        {
            if let Some(explicit) = r.explicit_title.as_deref() {
                if let Some(new_manual) = super::session_titles::manual_title_supersedes(
                    AgentKind::Codex,
                    explicit,
                    r.explicit_title_baseline.as_deref(),
                    manual_title,
                ) {
                    r.explicit_title = None;
                    r.explicit_title_baseline = None;
                    r.title = Some(clean_title(&new_manual));
                    superseded = Some(new_manual);
                }
            } else {
                r.title = Some(title.into());
                plain_title = true;
            }
            r.cwd = Some(cwd.into());
            r.terminal = Some("codex-app".into());
        }
        let project = Some(cwd).filter(|cwd| !cwd.trim().is_empty());
        if let Some(new_manual) = &superseded {
            let _ = super::session_titles::clear(AgentKind::Codex, id);
            super::title_history::observe(
                AgentKind::Codex,
                id,
                new_manual,
                super::title_history::TitleSource::Manual,
                project,
            );
        } else if plain_title {
            // The name the App shows: the user's own, Codex's, or the first request it files as
            // the thread title until the session is named.
            super::title_history::observe_saved(AgentKind::Codex, id, title, project, || {
                crate::codex_desktop::shared()
                    .config
                    .lock()
                    .unwrap()
                    .clone()
            });
        }
        superseded
    }

    /// Only the fields a watch frame consumes, without terminal detection or fork probes.
    pub(crate) fn watch_record(&self, session_id: &str) -> Option<Value> {
        self.refresh_titles(Some(session_id));
        let inner = self.inner.lock().unwrap();
        let candidates: Vec<_> = inner
            .active
            .iter()
            .chain(&inner.ended)
            .filter(|r| r.session_id == session_id)
            .cloned()
            .collect();
        drop(inner);
        let r = candidates
            .iter()
            .find(|r| crate::development::session::native_binding_allowed(r.kind, session_id))?;
        Some(serde_json::json!({
            "seq": r.seq,
            "kind": r.kind,
            "sessionId": r.session_id,
            "state": r.state,
            "title": r.title,
            "cwd": r.cwd,
            "forkedFromSessionId": r.forked_from_session_id,
            "currentTool": r.current_tool,
            "activeElapsedSecs": active_elapsed_at(r, now_secs()),
            "lastActivity": r.last_activity,
        }))
    }

    /// A status card and a text command may inspect one registration concurrently.
    /// Number the checks before doing I/O. New work removes the entire entry.
    #[cfg(target_os = "macos")]
    pub(crate) fn begin_codex_check(&self, sid: &str) -> Option<u64> {
        let mut inner = self.inner.lock().unwrap();
        let registered = inner.evicted_codex_cli.contains_key(sid)
            || inner
                .active
                .iter()
                .chain(&inner.ended)
                .any(|r| r.kind == AgentKind::Codex && r.session_id == sid);
        if !registered {
            return None;
        }
        inner.next_codex_check += 1;
        let check = inner.next_codex_check;
        inner
            .codex_checks
            .entry(sid.to_owned())
            .or_insert(CodexChecks {
                first: check,
                work_floor: check,
                latest: None,
                idle_check: None,
            });
        Some(check)
    }

    /// New work invalidates every check for the prior work report. Within one
    /// report, an older reply can agree with the latest state without replacing it.
    /// A newer check can block submission while it is still reading history.
    #[cfg(target_os = "macos")]
    pub(crate) fn record_codex_check(
        &self,
        sid: &str,
        check: u64,
        state: ThreadState,
        turn_id: Option<&str>,
    ) -> bool {
        let mut inner = self.inner.lock().unwrap();
        // A terminal hook may have arrived while the history response was in flight.
        if let (ThreadState::Working, Some(id)) = (state, turn_id) {
            if inner.codex_turn_closed(sid, id)
                || inner
                    .record(AgentKind::Codex, sid)
                    .is_some_and(|r| r.closed_turn_ids.iter().any(|closed| closed == id))
            {
                return false;
            }
        }
        let Some(checks) = inner.codex_checks.get_mut(sid) else {
            return false;
        };
        if check < checks.first {
            return false;
        }
        if let Some((last, current)) = checks.latest {
            if check < last {
                if current != state {
                    return false;
                }
                // A status card can report active without reading the turn ID.
                // Fill a missing ID from the command's history, but never replace
                // newer evidence or give a retired row a borrowed identity.
                if state == ThreadState::Working && check >= checks.work_floor {
                    if let Some(id) = turn_id {
                        if inner
                            .record(AgentKind::Codex, sid)
                            .is_some_and(|r| r.state == AgentState::Working)
                            && inner.active_turn(AgentKind::Codex, sid).is_none()
                        {
                            inner.observe_running_codex_turn(sid, id);
                        }
                    }
                }
                return true;
            }
            if current != ThreadState::Working {
                checks.work_floor = check;
            }
        }
        let after_idle = checks.idle_check.is_some_and(|idle| idle < check);
        match state {
            ThreadState::Unverified => checks.idle_check = Some(check),
            ThreadState::Working
            | ThreadState::Idle
            | ThreadState::HistoryUnavailable
            | ThreadState::Unloaded => checks.idle_check = None,
            ThreadState::Ambiguous | ThreadState::Mismatched => {}
        }
        checks.latest = Some((check, state));
        match (state, turn_id) {
            (ThreadState::Working, Some(id)) => inner.observe_running_codex_turn(sid, id),
            // A later active reply without history starts new work after idle.
            // The same check's history can instead confirm the existing tool.
            (ThreadState::Working, None) if after_idle => inner.retire_codex_work(sid),
            // An idle owner without usable history or an explicit unload ends the
            // old work even if it never polled. A mismatched thread proves neither.
            (ThreadState::HistoryUnavailable | ThreadState::Unloaded, _) => {
                inner.retire_codex_work(sid);
            }
            (ThreadState::Idle, Some(id)) => {
                inner.retire_codex_work(sid);
                remember_closed_turn(
                    inner.closed_codex_turns.entry(sid.to_owned()).or_default(),
                    id,
                );
            }
            (ThreadState::Idle, None) => inner.end_codex_polls(sid),
            _ => {}
        }
        // A daemon can exit before its next lifecycle save. Commit the observation
        // before returning to the caller, without keeping the registry locked for I/O.
        drop(inner);
        if let Err(error) = self.save(Some(sid)) {
            eprintln!("askhuman: cannot persist Codex work evidence: {error}");
            let mut inner = self.inner.lock().unwrap();
            if let Some(checks) = inner.codex_checks.get_mut(sid) {
                if checks.latest == Some((check, state)) {
                    checks.latest = Some((check, ThreadState::Unverified));
                }
            }
            return false;
        }
        true
    }

    /// A live registration can still receive ordinary working input if its
    /// shared service was unavailable and no newer observation contradicts it.
    #[cfg(target_os = "macos")]
    pub(crate) fn with_codex_work<T>(
        &self,
        sid: &str,
        run: impl FnOnce() -> T,
    ) -> Result<T, ThreadState> {
        self.with_codex_native_work(sid, None, run)
    }

    /// A silent session may receive native input but cannot consume a hook message.
    #[cfg(target_os = "macos")]
    pub(crate) fn with_codex_native_work<T>(
        &self,
        sid: &str,
        observed: Option<(u64, &str)>,
        run: impl FnOnce() -> T,
    ) -> Result<T, ThreadState> {
        self.with_current_codex_work(sid, observed, false, false, run)
    }

    /// Reserve a hook append against the same working record as the final
    /// check. Persist and broadcast after releasing the registry lock.
    #[cfg(target_os = "macos")]
    pub(crate) fn with_codex_interjection<T>(
        &self,
        sid: &str,
        observed: Option<(u64, &str)>,
        append: impl FnOnce() -> T,
    ) -> Result<T, ThreadState> {
        self.with_current_codex_work(sid, observed, true, false, append)
    }

    /// An unanswered request owned by this CLI can precede its TurnStart
    /// hook. It permits a hook append only, never a wake or a native steer.
    #[cfg(target_os = "macos")]
    pub(crate) fn with_waiting_codex<T>(
        &self,
        sid: &str,
        observed: Option<(u64, &str)>,
        append: impl FnOnce() -> T,
    ) -> Result<T, ThreadState> {
        self.with_current_codex_work(sid, observed, true, true, append)
    }

    #[cfg(target_os = "macos")]
    fn with_current_codex_work<T>(
        &self,
        sid: &str,
        observed: Option<(u64, &str)>,
        hook: bool,
        waiting: bool,
        run: impl FnOnce() -> T,
    ) -> Result<T, ThreadState> {
        let inner = self.inner.lock().unwrap();
        let latest = inner.codex_checks.get(sid).and_then(|c| c.latest);
        if let Some((_, status)) = latest {
            if status != ThreadState::Working {
                return Err(status);
            }
        }
        let record = inner.record(AgentKind::Codex, sid);
        let silent = if let Some(record) = record {
            if record.terminal.as_deref() == Some("codex-app") {
                return Err(ThreadState::Mismatched);
            }
            record.silent
        } else if let Some(retired) = inner.evicted_codex_cli.get(sid) {
            retired.silent
        } else {
            return Err(ThreadState::Idle);
        };
        if hook && silent {
            return Err(ThreadState::Mismatched);
        }
        // A retired registration needs an identified running turn from the
        // current command's preflight, even before its working hook arrives.
        if let Some((check, id)) = observed {
            let current = latest == Some((check, ThreadState::Working))
                || (record.is_some_and(|r| r.state == AgentState::Working)
                    && inner.codex_checks.get(sid).is_some_and(|checks| {
                        checks.work_floor <= check
                            && matches!(checks.latest, Some((last, ThreadState::Working)) if check < last)
                    }));
            // A new AskHuman request may refresh the registration while
            // the native read is in flight. Only its hook can use that
            // refresh and it must still match the original running turn.
            let refreshed = waiting
                && latest.is_none()
                && record.is_some_and(|r| r.state == AgentState::Working);
            if (!current && !refreshed)
                || inner.active_turn(AgentKind::Codex, sid) != Some(id)
                || inner.codex_turn_closed(sid, id)
                || record.is_some_and(|r| r.closed_turn_ids.iter().any(|closed| closed == id))
            {
                return Err(ThreadState::Idle);
            }
        } else if record.is_none_or(|r| {
            r.state != AgentState::Working && !(waiting && r.state == AgentState::Idle)
        }) {
            return Err(ThreadState::Idle);
        }
        Ok(run())
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn with_codex_poll<T>(
        &self,
        sid: &str,
        observation: &Observation,
        take: impl FnOnce(Weak<()>, Weak<()>) -> T,
    ) -> Option<T> {
        self.with_codex_poll_for(sid, observation, false, take)
    }

    /// A delayed tool or Stop poll must not consume a different turn's interjections.
    /// Take from the in-memory queue here and answer the hook after unlocking.
    #[cfg(target_os = "macos")]
    pub(crate) fn with_codex_poll_for<T>(
        &self,
        sid: &str,
        observation: &Observation,
        stop_drain: bool,
        take: impl FnOnce(Weak<()>, Weak<()>) -> T,
    ) -> Option<T> {
        let mut inner = self.inner.lock().unwrap();
        // An anonymous completion is not evidence of new work after a server
        // check has invalidated the previous turn.
        if (stop_drain || observation.tool_finished)
            && observation.turn_id.is_none()
            && inner
                .codex_checks
                .get(sid)
                .is_some_and(CodexChecks::blocks_work)
        {
            return None;
        }
        if !inner.accepts_work(AgentKind::Codex, LifecycleEvent::Activity, sid, observation) {
            return None;
        }
        let current = inner.active_turn(AgentKind::Codex, sid);
        // A duplicate anonymous Stop cannot reopen an already finished turn.
        if stop_drain
            && observation.turn_id.is_none()
            && current.is_none()
            && (inner.evicted_codex_cli.contains_key(sid)
                || inner
                    .record(AgentKind::Codex, sid)
                    .is_some_and(|r| r.state != AgentState::Working))
        {
            return None;
        }
        let turn_id = observation
            .turn_id
            .as_deref()
            .or(current)
            .map(str::to_owned);
        // A status read begun before this turn cannot close its waiting hook.
        // Another poll on the same turn must leave newer checks intact.
        let cleared = current.is_none()
            && (turn_id.is_some() || !inner.codex_polls.contains_key(sid))
            && inner.begin_codex_work(sid);
        let polls = inner.codex_polls.entry(sid.to_owned()).or_default();
        polls.guard_cleared |= cleared;
        if turn_id.is_some() {
            polls.turn_id = turn_id;
        }
        polls.display = Arc::new(());
        Some(take(
            Arc::downgrade(&polls.turn),
            Arc::downgrade(&polls.display),
        ))
    }

    /// Use the current daemon's number for confirmed reads. After history eviction and a
    /// restart, only an admitted tool poll can reserve one ahead of registration. A number
    /// on the poll alone never makes the session visible or eligible for commands.
    #[cfg(target_os = "macos")]
    pub(crate) fn codex_read_seq(&self, sid: &str) -> Option<u64> {
        if !crate::development::session::native_binding_allowed(AgentKind::Codex, sid) {
            return None;
        }
        let mut inner = self.inner.lock().unwrap();
        if let Some(record) = inner.record(AgentKind::Codex, sid) {
            return Some(record.seq);
        }
        if let Some(previous) = inner.evicted_codex_cli.get(sid) {
            return Some(previous.seq);
        }
        inner.codex_polls.get(sid)?;
        let seq = inner.alloc_seq(AgentKind::Codex, sid);
        inner.codex_polls.get_mut(sid)?.receipt_seq = Some(seq);
        Some(seq)
    }

    /// A concurrent operation can supersede a result before display or submission.
    #[cfg(target_os = "macos")]
    pub(crate) fn codex_check_state(&self, sid: &str, check: u64) -> Option<ThreadState> {
        let inner = self.inner.lock().unwrap();
        let checks = inner.codex_checks.get(sid)?;
        let (last, state) = checks.latest?;
        (checks.first <= check && check <= last).then_some(state)
    }

    /// A numbered queue can still be addressed before the idle CLI ages out.
    /// Check the sender's queue outside the registry lock.
    #[cfg(target_os = "macos")]
    pub(crate) fn codex_queue_control(
        &self,
        seq: u64,
        has_unread: impl FnOnce(&str) -> bool,
    ) -> bool {
        let inner = self.inner.lock().unwrap();
        if inner
            .ended
            .iter()
            .any(|row| row.seq == seq && RetiredCodexCli::candidate(row).is_some())
            || inner.evicted_codex_cli.values().any(|row| row.seq == seq)
        {
            return true;
        }
        let idle = inner
            .active
            .iter()
            .find(|row| {
                row.seq == seq
                    && row.kind == AgentKind::Codex
                    && row.state == AgentState::Idle
                    && row.terminal.as_deref() != Some("codex-app")
            })
            .map(|row| row.session_id.clone());
        drop(inner);
        idle.as_deref().is_some_and(has_unread)
    }

    /// Capture both halves of the Feishu view in one critical section. No profile
    /// or server I/O runs under the registry lock.
    #[cfg(target_os = "macos")]
    pub(crate) fn feishu_snapshot(&self) -> (Value, Vec<Value>) {
        let (snapshot, candidates) = self.snapshot_with(|inner| {
            let mut candidates = inner.evicted_codex_cli.clone();
            for record in &inner.ended {
                if let Some(candidate) = RetiredCodexCli::candidate(record) {
                    candidates.insert(record.session_id.clone(), candidate);
                }
            }
            for record in &inner.active {
                if record.kind == AgentKind::Codex {
                    candidates.remove(&record.session_id);
                }
            }
            candidates
        });

        let mut rows: Vec<_> = candidates
            .into_iter()
            .filter(|(sid, _)| {
                crate::development::session::native_binding_allowed(AgentKind::Codex, sid)
            })
            .map(|(sid, record)| {
                serde_json::json!({
                    "seq": record.seq,
                    "sessionId": sid,
                    "kind": AgentKind::Codex,
                    "state": AgentState::Ended,
                    "title": record.title,
                    "cwd": record.cwd,
                    "forkedFromSessionId": record.forked_from_session_id,
                    "silent": record.silent,
                    "parentSessionId": record.parent_session_id,
                    "parentKind": record.parent_kind,
                    "supervisorSessionId": record.supervisor_session_id,
                    "supervisorKind": record.supervisor_kind,
                })
            })
            .collect();
        rows.sort_unstable_by_key(|row| row["seq"].as_u64());
        (snapshot, rows)
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn retired_codex_cli(&self) -> Vec<Value> {
        self.feishu_snapshot().1
    }

    pub fn snapshot(&self) -> Value {
        self.snapshot_with(|_| ()).0
    }

    fn snapshot_with<T>(&self, read: impl FnOnce(&Inner) -> T) -> (Value, T) {
        // Refresh native titles after the TTL to pick up renames and late titles.
        // Include ended sessions whose files are still on disk.
        self.refresh_titles(None);
        let mut inner = self.inner.lock().unwrap();
        for r in inner.active.iter_mut() {
            // Detect the terminal once per active process. Cache misses as "other".
            if r.terminal.is_none() {
                if let Some(pid) = r.pid {
                    r.terminal = Some(
                        super::detect::terminal_kind(pid)
                            .unwrap_or("other")
                            .to_string(),
                    );
                }
            }
        }
        let mut list: Vec<AgentRecord> = inner.active.clone();
        for r in inner.ended.iter() {
            list.push(r.clone());
        }
        let extra = read(&inner);
        drop(inner);
        // Inject transient turn/tool state and replace persisted completed time with the effective
        // cumulative value for the current snapshot.
        let now = now_secs();
        let arr: Vec<Value> = list
            .iter()
            .filter(|record| {
                crate::development::session::native_binding_allowed(record.kind, &record.session_id)
            })
            .map(|r| {
                let mut v = serde_json::to_value(r).unwrap_or(Value::Null);
                if let Some(obj) = v.as_object_mut() {
                    if r.terminal.as_deref() == Some("codex-app") {
                        let native = crate::codex_desktop::shared().session(&r.session_id);
                        let connected = native.as_ref().is_some_and(|s| s.connected);
                        obj.insert(
                            "desktop".into(),
                            serde_json::json!({
                                "connected": connected,
                                "canInterrupt": connected,
                                "error": native.and_then(|s| s.error),
                            }),
                        );
                    }
                    obj.insert(
                        "activeElapsedSecs".to_string(),
                        serde_json::json!(active_elapsed_at(r, now)),
                    );
                    if let Some(ct) = &r.current_tool {
                        obj.insert("currentTool".to_string(), serde_json::json!(ct));
                    }
                    if r.turn_steps > 0 {
                        obj.insert("turnSteps".to_string(), serde_json::json!(r.turn_steps));
                    }
                    if let Some(ts) = r.turn_started_at {
                        obj.insert("turnStartedAt".to_string(), serde_json::json!(ts));
                    }
                    let fork_ready = r.terminal.as_deref() != Some("codex-app")
                        && r.state != AgentState::Ended
                        && r.cwd
                            .as_deref()
                            .is_some_and(|cwd| std::path::Path::new(cwd).is_dir())
                        && crate::integrations::agent_launch::fork_readiness(r.kind).ready
                        && crate::agents::transcript_full::transcript_mtime(r.kind, &r.session_id)
                            .is_some();
                    obj.insert("forkReady".to_string(), serde_json::json!(fork_ready));
                }
                v
            })
            .collect();
        (Value::Array(arr), extra)
    }

    /// Save ordinary records and their Codex guards in the same atomic replacement.
    pub fn persist(&self) {
        if let Err(error) = self.save(None) {
            eprintln!("askhuman: cannot persist agent registry: {error}");
        }
    }

    fn save(&self, observed: Option<&str>) -> std::io::Result<()> {
        let Some(path) = &self.file else {
            return Ok(());
        };
        let mut saved = self.saved_guards.lock().unwrap();
        let inner = self.inner.lock().unwrap();
        let mut data = Persisted::default();
        #[cfg(target_os = "macos")]
        if let Some(sid) = observed {
            // A new turn may be waiting for its lifecycle save. Only its own
            // observation may update the protection on the last saved record.
            let Some(record) = inner.record(AgentKind::Codex, sid) else {
                return Ok(());
            };
            let guard = inner.codex_guard(record);
            if inner.codex_checks.get(sid).and_then(|c| c.latest).is_none()
                || saved.get(sid) == guard.as_ref()
            {
                return Ok(());
            }
            data.codex_guards.clone_from(&saved);
            if let Some(guard) = guard {
                data.codex_guards.insert(sid.to_owned(), guard);
            } else {
                data.codex_guards.remove(sid);
            }
        } else {
            data.codex_guards = inner
                .active
                .iter()
                .chain(&inner.ended)
                .filter_map(|r| {
                    inner
                        .codex_guard(r)
                        .map(|guard| (r.session_id.clone(), guard))
                })
                .collect();
        }
        if observed.is_none() {
            data.active.clone_from(&inner.active);
            data.ended.extend(inner.ended.iter().cloned());
        }
        drop(inner);
        let json = if observed.is_some() {
            // Inspection must not flush an unsaved heartbeat, title or history change.
            // Keep even legacy records exactly as they were in the last ordinary save.
            let mut current: serde_json::Map<String, Value> = match std::fs::read(path) {
                Ok(bytes) => serde_json::from_slice(&bytes)?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Default::default(),
                Err(error) => return Err(error),
            };
            if data.codex_guards.is_empty() {
                current.remove("codexGuards");
            } else {
                current.insert(
                    "codexGuards".into(),
                    serde_json::to_value(&data.codex_guards)?,
                );
            }
            serde_json::to_vec_pretty(&current)?
        } else {
            serde_json::to_vec_pretty(&data)?
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension(format!("json.tmp-{}", uuid::Uuid::new_v4()));
        if let Err(error) = std::fs::write(&tmp, json).and_then(|()| std::fs::rename(&tmp, path)) {
            let _ = std::fs::remove_file(&tmp);
            return Err(error);
        }
        *saved = data.codex_guards;
        Ok(())
    }
}

impl Default for AgentRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// 把记录压入「已结束」队列，超出 MAX_ENDED 则从队首淘汰。
fn retention_for(
    record: &AgentRecord,
    pending: &[(AgentKind, String, String, u64)],
    now_ms: u64,
) -> Option<FailureRetention> {
    pending
        .iter()
        .find(|(kind, sid, result, expires)| {
            *kind == record.kind
                && sid == &record.session_id
                && *expires > now_ms
                && record
                    .last_turn_result
                    .as_ref()
                    .is_some_and(|r| &r.id == result)
        })
        .map(|(_, _, result, expires)| FailureRetention {
            result_id: result.clone(),
            expires_ms: *expires,
        })
}

fn failure_retained(rec: &AgentRecord, now_ms: u64) -> bool {
    rec.failure_retention.as_ref().is_some_and(|lease| {
        lease.expires_ms > now_ms
            && rec
                .last_turn_result
                .as_ref()
                .is_some_and(|r| r.id == lease.result_id)
    })
}

fn trim_ended(inner: &mut Inner, now_ms: u64) {
    let ended = &mut inner.ended;
    let mut ordinary = 0;
    let mut retained = 0;
    let keep: Vec<bool> = ended
        .iter()
        .rev()
        .map(|rec| {
            if failure_retained(rec, now_ms) {
                retained += 1;
                retained <= 256
            } else {
                ordinary += 1;
                ordinary <= MAX_ENDED
            }
        })
        .collect();
    let mut index = keep.len();
    ended.retain(|_record| {
        index -= 1;
        // Loading trims old history before assigning fresh daemon-local numbers. Never
        // import the previous daemon's sequence space into this run.
        #[cfg(target_os = "macos")]
        if !keep[index] && inner.next_seq != 0 {
            if let Some(candidate) = RetiredCodexCli::candidate(_record) {
                for id in &_record.closed_turn_ids {
                    let ids = inner
                        .closed_codex_turns
                        .entry(_record.session_id.clone())
                        .or_default();
                    remember_closed_turn(ids, id);
                }
                inner
                    .evicted_codex_cli
                    .insert(_record.session_id.clone(), candidate);
            }
        }
        keep[index]
    });
}

fn push_ended(inner: &mut Inner, rec: AgentRecord) {
    #[cfg(target_os = "macos")]
    if rec.kind == AgentKind::Codex {
        inner.codex_polls.remove(&rec.session_id);
    }
    inner.ended.push_back(rec);
    trim_ended(inner, now_secs().saturating_mul(1000));
}

/// 从 Vec 中取出满足谓词的元素（保留其余），返回被取出的。
fn drain_where<T>(v: &mut Vec<T>, pred: impl Fn(&T) -> bool) -> Vec<T> {
    let mut taken = Vec::new();
    let mut i = 0;
    while i < v.len() {
        if pred(&v[i]) {
            taken.push(v.remove(i));
        } else {
            i += 1;
        }
    }
    taken
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg() -> AgentRegistry {
        AgentRegistry::new()
    }

    fn observed(turn: &str, outcome: Option<super::super::result::TurnOutcome>) -> Observation {
        Observation {
            turn_id: Some(turn.into()),
            result: outcome.map(|outcome| TurnResult {
                notify: None,
                source: None,
                id: String::new(),
                outcome,
                turn_id: Some(turn.into()),
                reason: None,
                summary: None,
                at: 0,
            }),
            ..Observation::default()
        }
    }

    #[test]
    fn heartbeat_intent_enriches_the_same_result_without_a_new_receipt() {
        use super::super::result::TurnOutcome;
        let r = reg();
        r.apply_observed(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            "s",
            None,
            None,
            100,
            Some(&observed("t", None)),
        );
        let mut end = observed("t", Some(TurnOutcome::Completed));
        r.apply_observed(
            AgentKind::Codex,
            LifecycleEvent::TurnEnd,
            "s",
            None,
            None,
            101,
            Some(&end),
        );
        let before = r.last_turn_result(AgentKind::Codex, "s").unwrap();
        end.result.as_mut().unwrap().notify = Some(false);
        assert!(
            r.apply_observed(
                AgentKind::Codex,
                LifecycleEvent::TurnEnd,
                "s",
                None,
                None,
                102,
                Some(&end)
            )
            .accepted
        );
        let after = r.last_turn_result(AgentKind::Codex, "s").unwrap();
        assert_eq!(after.id, before.id);
        assert_eq!(after.at, before.at);
        assert_eq!(after.notify, Some(false));
        end.result.as_mut().unwrap().notify = None;
        assert!(
            !r.apply_observed(
                AgentKind::Codex,
                LifecycleEvent::TurnEnd,
                "s",
                None,
                None,
                103,
                Some(&end)
            )
            .accepted
        );
        assert_eq!(
            r.last_turn_result(AgentKind::Codex, "s").unwrap().notify,
            Some(false)
        );
        r.apply_observed(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            "s",
            None,
            None,
            104,
            Some(&observed("next", None)),
        );
        assert!(r.last_turn_result(AgentKind::Codex, "s").is_none());
    }

    #[test]
    fn late_end_cannot_stop_a_new_turn_or_replace_its_result() {
        use super::super::result::TurnOutcome;
        let r = reg();
        for (id, at) in [("first", 100), ("second", 200)] {
            r.apply_observed(
                AgentKind::Grok,
                LifecycleEvent::TurnStart,
                "s",
                None,
                None,
                at,
                Some(&observed(id, None)),
            );
        }
        let late = r.apply_observed(
            AgentKind::Grok,
            LifecycleEvent::TurnEnd,
            "s",
            None,
            None,
            210,
            Some(&observed("first", Some(TurnOutcome::Interrupted))),
        );
        assert!(!late.accepted);
        assert_eq!(r.working_count(), 1);
        assert!(r.last_turn_result(AgentKind::Grok, "s").is_none());
    }

    #[test]
    fn antigravity_activity_opens_a_turn_after_a_missed_start() {
        use super::super::result::{observation, TurnOutcome};
        use LifecycleEvent::*;
        let r = reg();
        let kind = AgentKind::Antigravity;
        let apply = |event, input| {
            let obs = observation(kind, event, Some(&input));
            assert!(obs.turn_id.is_none() && !obs.tool_started);
            assert!(
                r.apply_observed(kind, event, "s", None, None, 0, Some(&obs))
                    .accepted
            );
        };
        apply(TurnEnd, serde_json::json!({"terminationReason":"ERROR"}));
        assert_eq!(
            r.last_turn_result(kind, "s").unwrap().outcome,
            TurnOutcome::Failed
        );
        apply(Activity, serde_json::json!({"invocationNum": 2}));
        assert!(r.last_turn_result(kind, "s").is_none());
        let id = r.inner.lock().unwrap().active[0]
            .active_turn_id
            .clone()
            .unwrap();
        apply(
            TurnEnd,
            serde_json::json!({"terminationReason":"NO_TOOL_CALL"}),
        );
        let result = r.last_turn_result(kind, "s").unwrap();
        assert_eq!(result.outcome, TurnOutcome::Completed);
        assert_eq!(result.turn_id, Some(id));
        assert_eq!(r.idle_count(), 1);
    }

    fn after_failure(kind: AgentKind) -> AgentRegistry {
        let r = reg();
        let failure = observed("previous", Some(super::super::result::TurnOutcome::Failed));
        assert!(
            r.apply_observed(
                kind,
                LifecycleEvent::TurnEnd,
                "s",
                None,
                None,
                0,
                Some(&failure)
            )
            .accepted
        );
        r
    }

    #[test]
    fn desktop_activity_retires_failure_and_desktop_end_closes_a_native_turn() {
        let kind = AgentKind::Codex;
        let r = after_failure(kind);
        r.update_desktop("s", "Task", "/repo", true);
        assert!(r.last_turn_result(kind, "s").is_none());
        assert!(r.inner.lock().unwrap().active[0].active_turn_id.is_none());
        r.apply_observed(
            kind,
            LifecycleEvent::TurnStart,
            "s",
            None,
            None,
            0,
            Some(&observed("next", None)),
        );
        assert_eq!(
            r.inner.lock().unwrap().active[0].active_turn_id.as_deref(),
            Some("next")
        );
        r.update_desktop("s", "Task", "/repo", false);
        assert!(r.inner.lock().unwrap().active[0].active_turn_id.is_none());
        assert_eq!(r.idle_count(), 1);
    }

    #[test]
    fn unobserved_start_and_end_manage_local_turn_identity() {
        let kind = AgentKind::Claude;
        let r = after_failure(kind);
        assert!(r.apply_event(kind, LifecycleEvent::TurnStart, "s", None, None, 0));
        assert!(r.last_turn_result(kind, "s").is_none());
        assert!(r.inner.lock().unwrap().active[0].active_turn_id.is_some());
        assert!(r.apply_event(kind, LifecycleEvent::TurnEnd, "s", None, None, 0));
        assert!(r.inner.lock().unwrap().active[0].active_turn_id.is_none());
    }

    #[test]
    fn inferred_post_tool_activity_cannot_reopen_a_failed_turn() {
        use super::super::result::observation;
        let kind = AgentKind::Claude;
        let r = after_failure(kind);
        let failure = r.last_turn_result(kind, "s").unwrap();
        let event = LifecycleEvent::Activity;
        let post = observation(
            kind,
            event,
            Some(&serde_json::json!({"tool_name":"Bash","tool_response":"ok"})),
        );
        assert!(post.tool_finished);
        assert!(
            !r.apply_observed(kind, event, "s", None, None, 0, Some(&post))
                .accepted
        );
        assert_eq!(r.last_turn_result(kind, "s"), Some(failure));
        assert_eq!(r.idle_count(), 1);

        let named = observation(
            kind,
            event,
            Some(&serde_json::json!({"hook_event_name":"Notification","output":"ok"})),
        );
        assert!(!named.tool_finished);
    }

    #[test]
    fn first_tool_after_idle_retires_the_previous_failure() {
        let kind = AgentKind::Claude;
        let r = after_failure(kind);
        r.set_current_tool(kind, "s", None, "Read".into(), None);
        assert!(r.last_turn_result(kind, "s").is_none());
        assert_eq!(r.working_count(), 1);
    }

    #[test]
    fn a_failed_idle_turn_survives_session_end_and_serialization() {
        use super::super::result::TurnOutcome;
        let r = reg();
        let result = observed("t", Some(TurnOutcome::Failed));
        r.apply_observed(
            AgentKind::Cursor,
            LifecycleEvent::TurnEnd,
            "s",
            None,
            None,
            120,
            Some(&result),
        );
        assert_eq!(r.idle_count(), 1);
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::SessionEnd,
            "s",
            None,
            None,
            125,
        );
        let inner = r.inner.lock().unwrap();
        let saved = serde_json::to_vec(&inner.ended[0]).unwrap();
        let restored: AgentRecord = serde_json::from_slice(&saved).unwrap();
        assert_eq!(restored.state, AgentState::Ended);
        assert_eq!(
            restored.last_turn_result.unwrap().outcome,
            TurnOutcome::Failed
        );
    }

    #[test]
    fn silent_lineage_is_immutable_cycle_checked_and_unsupervised() {
        let r = reg();
        let kind = AgentKind::Codex;
        for id in ["parent", "child", "leaf"] {
            r.apply_event(kind, LifecycleEvent::SessionStart, id, None, None, 100);
        }
        assert!(r.set_silent(kind, "child", true));
        assert!(!r.set_silent(kind, "child", true));
        assert!(r.is_silent(kind, "child"));
        assert!(!r.attach_silent_parent(kind, "child", "missing", None));
        assert!(r.attach_silent_parent(kind, "child", "parent", Some("job")));
        assert!(!r.attach_silent_parent(kind, "child", "leaf", None));
        assert!(!r.attach_silent_parent(kind, "parent", "child", None));
        assert_eq!(r.supervisor_of(kind, "child"), None);
        r.apply_event(kind, LifecycleEvent::SessionEnd, "child", None, None, 110);
        assert!(r.is_silent(kind, "child"));
        assert!(r.attach_silent_parent(kind, "leaf", "child", None));
        assert_eq!(r.spawn_depth_of("leaf"), 2);
        assert!(r.set_silent(kind, "child", false));
        assert!(!r.is_silent(kind, "child"));
    }

    #[test]
    fn knowing_a_session_covers_ended_records_and_never_creates_one() {
        let r = reg();
        assert!(!r.knows_session(AgentKind::Cursor, "s"));
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::SessionStart,
            "s",
            None,
            None,
            100,
        );
        assert!(r.knows_session(AgentKind::Cursor, "s"));
        assert!(!r.knows_session(AgentKind::Claude, "s"));
        assert!(!r.knows_session(AgentKind::Cursor, "other"));
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::SessionEnd,
            "s",
            None,
            None,
            110,
        );
        assert!(r.knows_session(AgentKind::Cursor, "s"));
        assert!(!r.knows_session(AgentKind::Cursor, "other"));
        assert_eq!(r.inner.lock().unwrap().active.len(), 0);
        assert_eq!(r.inner.lock().unwrap().ended.len(), 1);
    }

    #[test]
    fn only_a_session_seen_to_end_is_listed_as_ended() {
        let r = reg();
        let event = |event, session: &str, at| {
            r.apply_event(AgentKind::Cursor, event, session, None, None, at);
        };
        // Never tracked, running, and ended: only the last is "ended"; an unknown one is not.
        event(LifecycleEvent::SessionStart, "running", 100);
        event(LifecycleEvent::SessionStart, "gone", 101);
        event(LifecycleEvent::SessionEnd, "gone", 110);
        assert_eq!(r.ended_session_ids(), vec!["gone".to_string()]);
        // Resumed under the same id: it is running again, so it is not over.
        event(LifecycleEvent::SessionStart, "gone", 120);
        assert!(r.ended_session_ids().is_empty());
        event(LifecycleEvent::SessionEnd, "gone", 130);
        assert_eq!(r.ended_session_ids(), vec!["gone".to_string()]);
    }

    #[test]
    fn terminal_before_start_and_duplicate_terminal_do_not_revive_a_turn() {
        use super::super::result::TurnOutcome;
        let r = reg();
        let result = observed("t", Some(TurnOutcome::Interrupted));
        assert!(
            r.apply_observed(
                AgentKind::Codex,
                LifecycleEvent::TurnEnd,
                "s",
                None,
                None,
                100,
                Some(&result)
            )
            .accepted
        );
        assert!(
            !r.apply_observed(
                AgentKind::Codex,
                LifecycleEvent::TurnStart,
                "s",
                None,
                None,
                101,
                Some(&observed("t", None))
            )
            .accepted
        );
        assert!(
            !r.apply_observed(
                AgentKind::Codex,
                LifecycleEvent::TurnEnd,
                "s",
                None,
                None,
                102,
                Some(&result)
            )
            .accepted
        );
        assert_eq!(r.idle_count(), 1);
        assert!(
            r.apply_observed(
                AgentKind::Codex,
                LifecycleEvent::TurnStart,
                "s",
                None,
                None,
                103,
                Some(&observed("next", None))
            )
            .accepted
        );
        assert!(r.last_turn_result(AgentKind::Codex, "s").is_none());
    }

    #[test]
    fn a_stop_candidate_does_not_finish_until_the_idle_backstop_confirms_it() {
        use super::super::result::TurnOutcome;
        let r = reg();
        r.apply_observed(
            AgentKind::Grok,
            LifecycleEvent::TurnStart,
            "s",
            None,
            None,
            100,
            Some(&observed("t", None)),
        );
        let mut candidate = observed("t", Some(TurnOutcome::Completed));
        candidate.provisional = true;
        assert!(
            !r.apply_observed(
                AgentKind::Grok,
                LifecycleEvent::TurnEnd,
                "s",
                None,
                None,
                101,
                Some(&candidate)
            )
            .accepted
        );
        assert_eq!(r.working_count(), 1);
        assert!(r.last_turn_result(AgentKind::Grok, "s").is_none());
        let input = serde_json::json!({"hook_event_name":"Notification"});
        let idle = super::super::result::observation(
            AgentKind::Grok,
            LifecycleEvent::TurnEnd,
            Some(&input),
        );
        assert!(
            r.apply_observed(
                AgentKind::Grok,
                LifecycleEvent::TurnEnd,
                "s",
                None,
                None,
                160,
                Some(&idle)
            )
            .accepted
        );
        assert_eq!(
            r.last_turn_result(AgentKind::Grok, "s").unwrap().outcome,
            TurnOutcome::Completed
        );
        assert_eq!(r.idle_count(), 1);
    }

    #[test]
    fn a_blocked_stop_candidate_is_invalidated_by_new_tool_work() {
        use super::super::result::TurnOutcome;
        let r = reg();
        r.apply_observed(
            AgentKind::Grok,
            LifecycleEvent::TurnStart,
            "s",
            None,
            None,
            100,
            Some(&observed("t", None)),
        );
        let mut candidate = observed("t", Some(TurnOutcome::Completed));
        candidate.provisional = true;
        r.apply_observed(
            AgentKind::Grok,
            LifecycleEvent::TurnEnd,
            "s",
            None,
            None,
            101,
            Some(&candidate),
        );
        let mut work = observed("t", None);
        work.tool_started = true;
        r.apply_observed(
            AgentKind::Grok,
            LifecycleEvent::Activity,
            "s",
            None,
            None,
            102,
            Some(&work),
        );
        let idle = super::super::result::observation(
            AgentKind::Grok,
            LifecycleEvent::TurnEnd,
            Some(&serde_json::json!({"hook_event_name":"Notification"})),
        );
        r.apply_observed(
            AgentKind::Grok,
            LifecycleEvent::TurnEnd,
            "s",
            None,
            None,
            160,
            Some(&idle),
        );
        assert_eq!(
            r.last_turn_result(AgentKind::Grok, "s").unwrap().outcome,
            TurnOutcome::Unknown
        );
    }

    #[test]
    fn a_very_old_terminal_cannot_replace_the_latest_idle_result() {
        use super::super::result::TurnOutcome;
        let r = reg();
        for index in 0..20 {
            let id = format!("turn-{index}");
            r.apply_observed(
                AgentKind::Grok,
                LifecycleEvent::TurnStart,
                "s",
                None,
                None,
                100 + index * 2,
                Some(&observed(&id, None)),
            );
            r.apply_observed(
                AgentKind::Grok,
                LifecycleEvent::TurnEnd,
                "s",
                None,
                None,
                101 + index * 2,
                Some(&observed(&id, Some(TurnOutcome::Completed))),
            );
        }
        assert!(
            !r.apply_observed(
                AgentKind::Grok,
                LifecycleEvent::TurnEnd,
                "s",
                None,
                None,
                200,
                Some(&observed("turn-0", Some(TurnOutcome::Interrupted)))
            )
            .accepted
        );
        assert_eq!(
            r.last_turn_result(AgentKind::Grok, "s")
                .unwrap()
                .turn_id
                .as_deref(),
            Some("turn-19")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn ending_before_the_first_tool_report_cannot_reopen_work() {
        for event in [LifecycleEvent::TurnEnd, LifecycleEvent::SessionEnd] {
            let r = reg();
            let kind = AgentKind::Codex;
            let sid = "first-poll";
            let mut report = observed("first", None);
            report.tool_started = true;
            r.upsert_working(kind, sid, None, None);
            let (turn, update) = r.with_codex_poll(sid, &report, |t, u| (t, u)).unwrap();
            r.apply_event(kind, event, sid, None, None, 0);
            assert_eq!(turn.strong_count(), 0);
            assert!(
                !r.apply_observed_after_poll(
                    kind,
                    LifecycleEvent::Activity,
                    sid,
                    None,
                    None,
                    0,
                    Some(&report),
                    Some(&update)
                )
                .accepted
            );
            assert!(r.with_codex_poll(sid, &report, |_, _| ()).is_none());
            assert_eq!(r.working_count(), 0);
            assert!(
                r.apply_observed(
                    kind,
                    LifecycleEvent::TurnStart,
                    sid,
                    None,
                    None,
                    0,
                    Some(&observed("next", None))
                )
                .accepted
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn turn_end_can_identify_an_in_flight_first_tool_after_a_previous_result() {
        use super::super::result::TurnOutcome;

        let r = reg();
        let kind = AgentKind::Codex;
        let sid = "first-after-idle";
        let finish = |id| {
            r.apply_observed(
                kind,
                LifecycleEvent::TurnEnd,
                sid,
                None,
                None,
                0,
                Some(&observed(id, Some(TurnOutcome::Completed))),
            )
            .accepted
        };
        assert!(finish("previous"));
        let (turn, display) = r
            .with_codex_poll(sid, &observed("current", None), |t, d| (t, d))
            .unwrap();
        assert!(!finish("different"));
        assert!(finish("current"));
        assert_eq!(turn.strong_count(), 0);
        assert_eq!(display.strong_count(), 0);
        assert!(r
            .with_codex_poll(sid, &observed("current", None), |_, _| ())
            .is_none());
    }

    #[cfg(target_os = "macos")]
    fn load_legacy_codex_work(file: &std::path::Path) -> AgentRegistry {
        let active = ["stale", "standalone"].map(|sid| {
            serde_json::json!({
                "kind": "codex", "sessionId": sid, "state": "working",
                "activeTurnId": "prior", "startedAt": 100, "lastActivity": 101, "activeSince": 100
            })
        });
        std::fs::write(file, serde_json::json!({"active": active}).to_string()).unwrap();
        AgentRegistry::load_file(file, &[])
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn restart_before_shutdown_preserves_only_disproved_codex_work() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("agents.json");
        for state in [
            ThreadState::Unverified,
            ThreadState::Idle,
            ThreadState::Unloaded,
            ThreadState::Mismatched,
            ThreadState::Ambiguous,
        ] {
            let r = load_legacy_codex_work(&file);
            let sid = "stale";
            let check = r.begin_codex_check(sid).unwrap();
            let finished = (state == ThreadState::Idle).then_some("prior");
            assert!(r.record_codex_check(sid, check, state, finished));
            assert!(r.with_codex_work(sid, || ()).is_err());
            // No shutdown or lifecycle save between the observation and the restart.
            drop(r);
            let restored = AgentRegistry::load_file(&file, &[]);
            assert!(restored.with_codex_work("standalone", || ()).is_ok());
            assert!(restored.with_codex_work(sid, || ()).is_err(), "{state:?}");
            let fresh = restored.begin_codex_check(sid).unwrap();
            assert!(restored.codex_check_state(sid, fresh).is_none());
            assert!(restored.with_codex_work(sid, || ()).is_err());
            assert!(restored.record_codex_check(sid, fresh, ThreadState::Working, None));
            assert!(restored.with_codex_work(sid, || ()).is_ok());
            drop(restored);
            let next = AgentRegistry::load_file(&file, &[]);
            assert!(next.with_codex_work(sid, || ()).is_ok());
            // A queue veto alone does not prove that the old turn finished.
            let retired = matches!(
                state,
                ThreadState::Unverified | ThreadState::Idle | ThreadState::Unloaded
            );
            assert_eq!(
                next.with_codex_poll(sid, &observed("prior", None), |_, _| ())
                    .is_none(),
                retired,
                "{state:?}"
            );
            assert_eq!(
                next.with_codex_poll(sid, &observed("new", None), |_, _| ())
                    .is_some(),
                retired,
                "{state:?}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_legacy_queue_veto_does_not_prove_a_codex_turn_ended() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("agents.json");
        drop(load_legacy_codex_work(&file));
        let mut data: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        data["codexGuards"] = serde_json::json!({"stale": {"blocked": true, "closed": []}});
        std::fs::write(&file, data.to_string()).unwrap();

        let r = AgentRegistry::load_file(&file, &[]);
        let sid = "stale";
        assert!(r.with_codex_work(sid, || ()).is_err());
        let check = r.begin_codex_check(sid).unwrap();
        assert!(r.record_codex_check(sid, check, ThreadState::Working, None));
        assert!(r
            .with_codex_poll(sid, &observed("prior", None), |_, _| ())
            .is_some());
        assert!(r
            .with_codex_poll(sid, &observed("other", None), |_, _| ())
            .is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_mismatched_thread_cannot_retire_the_original_hook() {
        let r = reg();
        let sid = "cli";
        r.upsert_working(AgentKind::Codex, sid, None, None);
        let prior = observed("prior", None);
        let turn = r.with_codex_poll(sid, &prior, |turn, _| turn).unwrap();
        let check = r.begin_codex_check(sid).unwrap();
        assert!(r.record_codex_check(sid, check, ThreadState::Mismatched, None));
        assert_eq!(r.with_codex_work(sid, || ()), Err(ThreadState::Mismatched));
        let fresh = r.begin_codex_check(sid).unwrap();
        assert!(r.record_codex_check(sid, fresh, ThreadState::Unverified, None));
        assert!(r.record_codex_check(sid, fresh, ThreadState::Working, Some("prior")));
        let current = r.with_codex_poll(sid, &prior, |turn, _| turn).unwrap();
        assert!(turn.ptr_eq(&current));
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn an_unloaded_turn_cannot_claim_input_after_an_unidentified_active_reply() {
        use crate::agents::codex_cli::{
            active_target_fixture, inspect_threads, missing_target_fixture, submit_idle,
            SubmitOutcome,
        };
        use crate::agents::interject::{InterjectStore, PollOutcome};

        for (polled, restart) in [(false, false), (true, false), (false, true), (true, true)] {
            let (home, server, sid) = missing_target_fixture(true);
            let file = home.path().join("agents.json");
            let mut r = AgentRegistry::load_file(&file, &[]);
            let queue = InterjectStore::load_from(&home.path().join("queue.json"));
            let prior = observed("prior", None);
            assert!(
                r.apply_observed(
                    AgentKind::Codex,
                    LifecycleEvent::TurnStart,
                    sid,
                    None,
                    None,
                    0,
                    Some(&prior)
                )
                .accepted
            );
            r.persist();
            let previous = polled.then(|| r.with_codex_poll(sid, &prior, |turn, _| turn).unwrap());

            inspect_threads(
                &[home.path().to_owned()],
                &[sid.to_owned()],
                |id| r.begin_codex_check(id).unwrap(),
                |id, check, state, turn| assert!(r.record_codex_check(id, check, state, turn)),
            )
            .await;
            server.await.unwrap();
            assert_eq!(r.with_codex_work(sid, || ()), Err(ThreadState::Unloaded));
            if let Some(turn) = previous {
                assert_eq!(turn.strong_count(), 0);
            }
            if restart {
                r = AgentRegistry::load_file(&file, &[]);
                assert!(r.with_codex_work(sid, || ()).is_err());
            }

            // Both lifecycle hooks were lost. The active reply supplies no turn ID.
            let (active, server, _) = active_target_fixture();
            let outcome = submit_idle(
                &[active.path().to_owned()],
                sid,
                "test-operation",
                "queued",
                |_| r.begin_codex_check(sid).unwrap(),
                |check, state, turn| {
                    assert_eq!((state, turn), (ThreadState::Working, None));
                    assert!(r.record_codex_check(sid, check, state, turn));
                    Ok(())
                },
                |_, _| panic!("an active thread cannot start an idle submission"),
            )
            .await;
            server.await.unwrap();
            assert!(matches!(outcome, Err(SubmitOutcome::Working)));
            let append = r
                .with_codex_work(sid, || queue.reserve_feishu_append())
                .unwrap();
            assert_eq!(append(sid, "queued", "owner", "test-operation").unwrap(), 1);
            let poll = |report: &Observation| {
                r.with_codex_poll(sid, report, |turn, _| queue.poll_for_turn(sid, turn, false))
            };
            assert!(poll(&prior).is_none());
            let mut next = observed("next", None);
            next.tool_started = true;
            let Some(PollOutcome::Message { delivery, .. }) = poll(&next) else {
                panic!("the new first tool should receive the input");
            };
            assert_eq!(delivery.text, "queued");
            assert!(queue.checkpoint_hook(sid, &delivery));
            queue.commit_hook(sid, delivery);
            assert!(matches!(poll(&next), Some(PollOutcome::None)));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_restart_finishes_an_interrupted_idle_check_without_authorizing_input() {
        for state in [ThreadState::Unverified, ThreadState::HistoryUnavailable] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("agents.json");
            let r = load_legacy_codex_work(&file);
            let sid = "stale";
            let check = r.begin_codex_check(sid).unwrap();
            assert!(r.record_codex_check(sid, check, state, None));
            drop(r);

            let restored = AgentRegistry::load_file(&file, &[]);
            let poll = |id| restored.with_codex_poll(sid, &observed(id, None), |_, _| ());
            assert!(restored.with_codex_work(sid, || ()).is_err());
            assert!(poll("prior").is_none(), "{state:?}");
            assert!(restored.with_codex_work(sid, || ()).is_err());
            assert!(poll("current").is_some());
            assert!(restored.with_codex_work(sid, || ()).is_ok());
            assert!(poll("prior").is_none());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn codex_checks_do_not_flush_activity_and_shutdown_keeps_the_latest_work() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("agents.json");
        let r = load_legacy_codex_work(&file);
        let sid = "stale";
        let rows = || serde_json::from_slice::<Value>(&std::fs::read(&file).unwrap()).unwrap();
        let before = rows();
        r.inner.lock().unwrap().active[0].last_activity += 1;
        let check = r.begin_codex_check(sid).unwrap();
        assert!(r.record_codex_check(sid, check, ThreadState::Unverified, None));
        assert!(r.record_codex_check(sid, check, ThreadState::Idle, Some("prior")));
        assert_eq!(rows()["active"], before["active"]);
        r.persist();
        drop(r);
        let restored = AgentRegistry::load_file(&file, &[]);
        assert!(restored.with_codex_work(sid, || ()).is_err());
        assert_eq!(rows()["active"][0]["lastActivity"], 102);
        assert_eq!(rows()["active"][0]["activeTurnId"], "prior");
        assert_eq!(rows()["active"][0]["state"], "working");
        assert!(restored.upsert_working(AgentKind::Codex, sid, None, None));
        restored.persist();
        drop(restored);
        let next = AgentRegistry::load_file(&file, &[]);
        assert!(next.with_codex_work(sid, || ()).is_ok());
        assert!(next
            .with_codex_poll(sid, &observed("prior", None), |_, _| ())
            .is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn another_check_cannot_clear_a_guard_before_its_new_turn_is_saved() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("agents.json");
        let r = load_legacy_codex_work(&file);
        let sid = "stale";
        let check = r.begin_codex_check(sid).unwrap();
        assert!(r.record_codex_check(sid, check, ThreadState::Idle, Some("prior")));
        let new_turn = observed("next", None);
        assert!(
            r.apply_observed(
                AgentKind::Codex,
                LifecycleEvent::TurnStart,
                sid,
                None,
                None,
                101,
                Some(&new_turn)
            )
            .changed
        );
        assert!(r.with_codex_work(sid, || ()).is_ok());
        // A status check for another session races the lifecycle save of the new turn.
        let other = r.begin_codex_check("standalone").unwrap();
        assert!(r.record_codex_check("standalone", other, ThreadState::Unloaded, None));
        let before_save = AgentRegistry::load_file(&file, &[]);
        assert!(before_save.with_codex_work(sid, || ()).is_err());
        r.persist();
        let after_save = AgentRegistry::load_file(&file, &[]);
        assert!(after_save.with_codex_work(sid, || ()).is_ok());
        assert!(after_save.with_codex_work("standalone", || ()).is_err());
        assert!(after_save
            .with_codex_poll(sid, &new_turn, |_, _| ())
            .is_some());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn failed_codex_guard_write_withholds_permission_until_a_successful_checkpoint() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("agents.json");
        let r = load_legacy_codex_work(&file);
        let sid = "stale";
        let check = r.begin_codex_check(sid).unwrap();
        let backup = directory.path().join("backup.json");
        std::fs::rename(&file, &backup).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(!r.record_codex_check(sid, check, ThreadState::Idle, Some("prior")));
        assert_eq!(
            r.codex_check_state(sid, check),
            Some(ThreadState::Unverified)
        );
        assert!(r.with_codex_work(sid, || ()).is_err());
        std::fs::remove_dir(&file).unwrap();
        std::fs::rename(&backup, &file).unwrap();
        let fresh = r.begin_codex_check(sid).unwrap();
        assert!(r.record_codex_check(sid, fresh, ThreadState::Idle, Some("prior")));
        drop(r);
        assert!(AgentRegistry::load_file(&file, &[])
            .with_codex_work(sid, || ())
            .is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_anonymous_first_tool_marks_a_restored_guard_for_saving_after_its_reply() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("agents.json");
        let r = AgentRegistry::load_file(&file, &[]);
        let sid = "anonymous";
        assert!(r.upsert_working(AgentKind::Codex, sid, None, None));
        r.persist();
        let check = r.begin_codex_check(sid).unwrap();
        assert!(r.record_codex_check(sid, check, ThreadState::Idle, Some("prior")));
        drop(r);
        let restored = AgentRegistry::load_file(&file, &[]);
        let tool = Observation {
            tool_started: true,
            ..Observation::default()
        };
        let display = restored
            .with_codex_poll(sid, &tool, |_, display| display)
            .unwrap();
        assert!(
            restored
                .apply_observed_after_poll(
                    AgentKind::Codex,
                    LifecycleEvent::Activity,
                    sid,
                    None,
                    None,
                    0,
                    Some(&tool),
                    Some(&display)
                )
                .changed
        );
        restored.persist();
        assert!(AgentRegistry::load_file(&file, &[])
            .with_codex_work(sid, || ())
            .is_ok());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn restored_closed_codex_turn_admits_only_a_new_first_tool() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("agents.json");
        let r = load_legacy_codex_work(&file);
        let sid = "stale";
        let check = r.begin_codex_check(sid).unwrap();
        assert!(r.record_codex_check(sid, check, ThreadState::Idle, Some("prior")));
        drop(r);
        let restored = AgentRegistry::load_file(&file, &[]);
        let poll = |id| restored.with_codex_poll(sid, &observed(id, None), |_, _| ());
        assert!(poll("prior").is_none());
        assert!(poll("current").is_some());
        assert!(restored.with_codex_work(sid, || ()).is_ok());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_later_finished_turn_retires_the_recorded_turn_even_without_a_poll() {
        for held in [true, false] {
            let directory = tempfile::tempdir().unwrap();
            let file = directory.path().join("agents.json");
            let r = load_legacy_codex_work(&file);
            let sid = "stale";
            let waiting = held.then(|| {
                r.with_codex_poll(sid, &observed("prior", None), |turn, _| turn)
                    .unwrap()
            });
            let check = r.begin_codex_check(sid).unwrap();
            assert!(r.record_codex_check(sid, check, ThreadState::Unverified, None));
            assert!(r
                .with_codex_poll(sid, &observed("next", None), |_, _| ())
                .is_none());
            assert!(r.record_codex_check(sid, check, ThreadState::Idle, Some("intervening")));
            if let Some(waiting) = waiting {
                assert_eq!(waiting.strong_count(), 0);
            }
            drop(r);
            let restored = AgentRegistry::load_file(&file, &[]);
            let check = restored.begin_codex_check(sid).unwrap();
            assert!(restored.record_codex_check(sid, check, ThreadState::Working, None));
            let mut queued = restored.with_codex_work(sid, || Some("pending")).unwrap();
            let mut poll =
                |id| restored.with_codex_poll(sid, &observed(id, None), |_, _| queued.take());
            assert_eq!(
                (poll("prior"), poll("intervening"), poll("next")),
                (None, None, Some(Some("pending"))),
                "held={held}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn another_agent_with_the_same_id_cannot_hide_a_retired_cli_number() {
        let r = reg();
        let sid = "shared-id";
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::SessionEnd,
            sid,
            None,
            None,
            0,
        );
        let before = r.retired_codex_cli();
        assert_eq!(before.len(), 1);
        assert!(r.upsert_working(AgentKind::Claude, sid, None, None));
        assert_eq!(r.retired_codex_cli(), before);
        assert!(r.upsert_working(AgentKind::Codex, sid, None, None));
        assert!(r.retired_codex_cli().is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn codex_first_tool_reads_queued_input_after_a_missed_end_and_start() {
        use crate::agents::interject::{InterjectStore, PollOutcome};

        let r = reg();
        let kind = AgentKind::Codex;
        let sid = "missed-hooks";
        let dir = tempfile::tempdir().unwrap();
        let queue = InterjectStore::load_from(&dir.path().join("queue.json"));
        let apply = |event, report: &Observation| {
            r.apply_observed(kind, event, sid, None, None, 100, Some(report))
        };
        let poll = |report: &Observation| {
            r.with_codex_poll(sid, report, |turn, display| {
                (queue.poll_for_turn(sid, turn, false), display)
            })
        };
        let record =
            || serde_json::to_value(r.inner.lock().unwrap().record(kind, sid).unwrap()).unwrap();
        let prior = observed("prior", None);
        let mut current = observed("current", None);
        current.tool_started = true;
        assert!(apply(LifecycleEvent::TurnStart, &prior).accepted);
        let before = record();
        // Only proof that the recorded turn finished can release its identity.
        let check = r.begin_codex_check(sid).unwrap();
        assert!(r.record_codex_check(sid, check, ThreadState::Unverified, None));
        assert!(poll(&current).is_none());
        assert!(r.record_codex_check(sid, check, ThreadState::Idle, Some("prior")));
        assert_eq!(record(), before);
        assert_eq!(r.with_codex_work(sid, || ()), Err(ThreadState::Idle));

        let working = r.begin_codex_check(sid).unwrap();
        assert!(r.record_codex_check(sid, working, ThreadState::Working, None));
        let count = r
            .with_codex_work(sid, || queue.append_feishu(sid, "new input", "owner"))
            .unwrap();
        assert_eq!(count, 1);
        assert!(poll(&prior).is_none());
        let Some((
            PollOutcome::Message {
                delivery,
                receipt_channels,
            },
            display,
        )) = poll(&current)
        else {
            panic!("the next turn's first tool must receive the queued input");
        };
        assert_eq!(delivery.text, "new input");
        assert_eq!(receipt_channels, ["feishu"]);
        drop(delivery);
        assert_eq!(queue.pending_count(sid), 0);
        assert!(!r.record_codex_check(sid, working, ThreadState::Idle, Some("prior")));
        let fresh = r.begin_codex_check(sid).unwrap();
        let applied = r.apply_observed_after_poll(
            kind,
            LifecycleEvent::Activity,
            sid,
            None,
            None,
            101,
            Some(&current),
            Some(&display),
        );
        assert!(applied.accepted && applied.changed);
        assert_eq!(record()["activeTurnId"], "current");
        assert!(!apply(LifecycleEvent::TurnStart, &current).accepted);
        for event in [
            LifecycleEvent::TurnStart,
            LifecycleEvent::Activity,
            LifecycleEvent::TurnEnd,
        ] {
            assert!(!apply(event, &prior).accepted);
        }
        assert!(poll(&observed("unrelated", None)).is_none());
        assert!(matches!(poll(&current), Some((PollOutcome::None, _))));
        assert!(r.record_codex_check(sid, fresh, ThreadState::Idle, Some("current")));
        assert!(poll(&current).is_none());
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn unavailable_history_retires_the_old_hook_before_the_next_first_tool() {
        use crate::agents::codex_cli::{incomplete_idle_fixture, inspect_threads};
        use crate::agents::interject::{InterjectStore, PollOutcome};

        for (polled, malformed) in [(false, false), (true, false), (true, true)] {
            let (home, server, sid) = incomplete_idle_fixture(malformed);
            let r = reg();
            let queue = InterjectStore::load_from(&home.path().join("queue.json"));
            let prior = observed("prior", None);
            let mut next = observed("next", None);
            next.tool_started = true;
            assert!(
                r.apply_observed(
                    AgentKind::Codex,
                    LifecycleEvent::TurnStart,
                    sid,
                    None,
                    None,
                    0,
                    Some(&prior)
                )
                .accepted
            );
            let poll = |report: &Observation| {
                r.with_codex_poll(sid, report, |turn, _| queue.poll_for_turn(sid, turn, false))
            };
            let previous = polled.then(|| r.with_codex_poll(sid, &prior, |turn, _| turn).unwrap());
            let append = r
                .with_codex_work(sid, || queue.reserve_feishu_append())
                .unwrap();
            assert_eq!(append(sid, "queued", "owner", "test-operation").unwrap(), 1);

            inspect_threads(
                &[home.path().to_owned()],
                &[sid.to_owned()],
                |id| r.begin_codex_check(id).unwrap(),
                |id, check, state, turn| {
                    assert!(r.record_codex_check(id, check, state, turn));
                    if state == ThreadState::Unverified {
                        assert!(poll(&next).is_none());
                    }
                },
            )
            .await;
            server.await.unwrap();
            assert!(matches!(
                r.with_codex_work(sid, || ()),
                Err(ThreadState::HistoryUnavailable)
            ));
            if let Some(turn) = previous {
                assert_eq!(turn.strong_count(), 0);
            }
            assert!(poll(&prior).is_none());
            assert!(r.with_codex_work(sid, || ()).is_err());
            let Some(PollOutcome::Message { delivery, .. }) = poll(&next) else {
                panic!("the next tool should receive the old input");
            };
            assert_eq!(delivery.text, "queued");
            assert!(queue.checkpoint_hook(sid, &delivery));
            queue.commit_hook(sid, delivery);
            assert!(matches!(poll(&next), Some(PollOutcome::None)));
            assert!(poll(&prior).is_none());
            assert!(r.with_codex_work(sid, || ()).is_ok());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn intervening_work_retires_the_old_hook_even_if_both_turn_events_are_missing() {
        use crate::agents::interject::{InterjectStore, PollOutcome};

        for (polled, identified) in [(true, true), (false, true), (true, false), (false, false)] {
            let r = reg();
            let sid = "intervening-turn";
            let dir = tempfile::tempdir().unwrap();
            let queue = InterjectStore::load_from(&dir.path().join("queue.json"));
            let poll = |id| {
                r.with_codex_poll(sid, &observed(id, None), |turn, _| {
                    queue.poll_for_turn(sid, turn, false)
                })
            };
            assert!(
                r.apply_observed(
                    AgentKind::Codex,
                    LifecycleEvent::TurnStart,
                    sid,
                    None,
                    None,
                    0,
                    Some(&observed("old", None)),
                )
                .accepted
            );
            let old = polled.then(|| {
                r.with_codex_poll(sid, &observed("old", None), |turn, _| turn)
                    .unwrap()
            });
            let check = r.begin_codex_check(sid).unwrap();
            assert!(r.record_codex_check(sid, check, ThreadState::Unverified, None));
            assert!(r.with_codex_work(sid, || ()).is_err());
            if identified {
                assert!(r.record_codex_check(sid, check, ThreadState::Working, Some("new")));
            } else {
                // The first history read failed. A later active reply carries no turn ID.
                let next = r.begin_codex_check(sid).unwrap();
                assert!(r.record_codex_check(sid, next, ThreadState::Working, None));
            }
            for (count, body) in [(1, "one"), (2, "two")] {
                assert_eq!(
                    r.with_codex_work(sid, || queue.append_feishu(sid, body, "owner")),
                    Ok(count)
                );
            }
            if let Some(turn) = old {
                assert_eq!(turn.strong_count(), 0);
            }
            assert!(poll("old").is_none());
            if identified {
                assert!(poll("unrelated").is_none());
            }
            let Some(PollOutcome::Message { delivery, .. }) = poll("new") else {
                panic!("only the new turn may read the batch");
            };
            assert_eq!(delivery.text, "one\n\ntwo");
            drop(delivery);
            assert!(matches!(poll("new"), Some(PollOutcome::None)));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_new_ask_after_idle_retires_the_old_turn_before_queueing() {
        use crate::agents::interject::{InterjectStore, PollOutcome};

        for polled in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("agents.json");
            let r = load_legacy_codex_work(&file);
            let sid = "stale";
            let queue = InterjectStore::load_from(&dir.path().join("queue.json"));
            let poll = |id| {
                r.with_codex_poll(sid, &observed(id, None), |turn, _| {
                    queue.poll_for_turn(sid, turn, false)
                })
            };
            let old = polled.then(|| {
                r.with_codex_poll(sid, &observed("prior", None), |turn, _| turn)
                    .unwrap()
            });
            let check = r.begin_codex_check(sid).unwrap();
            assert!(r.record_codex_check(sid, check, ThreadState::Unverified, None));
            assert!(r.upsert_working(AgentKind::Codex, sid, None, None));
            assert!(!r.record_codex_check(sid, check, ThreadState::Working, Some("prior")));
            assert_eq!(
                r.with_codex_work(sid, || queue.append_feishu(sid, "pending", "owner")),
                Ok(1)
            );
            if let Some(turn) = old {
                assert_eq!(turn.strong_count(), 0);
            }
            assert!(poll("prior").is_none());
            let Some(PollOutcome::Message { delivery, .. }) = poll("new") else {
                panic!("the new turn must receive the queued input");
            };
            assert_eq!(delivery.text, "pending");
            r.persist();
            let restored = AgentRegistry::load_file(&file, &[]);
            assert!(restored
                .with_codex_poll(sid, &observed("prior", None), |_, _| ())
                .is_none());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_late_poll_cannot_rotate_a_foreground_pid_or_overwrite_a_newer_tool() {
        let r = reg();
        let kind = AgentKind::Codex;
        let sid = "cli";
        let foreground = AgentKind::Claude;
        r.upsert_working(kind, sid, Some(46001), None);
        r.upsert_working(foreground, "foreground", Some(46002), None);
        let report = observed("current", None);
        let poll = || {
            r.with_codex_poll(sid, &report, |_, display| display)
                .unwrap()
        };
        let stale = poll();
        let current = poll();
        r.set_current_tool_after_poll(kind, sid, None, "Read".into(), None, Some(&current));
        let applied = r.apply_observed_after_poll(
            kind,
            LifecycleEvent::Activity,
            sid,
            Some(46002),
            None,
            101,
            Some(&report),
            Some(&stale),
        );
        assert_eq!(applied, AppliedObservation::default());
        r.set_current_tool_after_poll(kind, sid, Some(46002), "Stale".into(), None, Some(&stale));
        assert_eq!(r.pid_of(kind, sid), Some(46001));
        assert_eq!(r.pid_of(foreground, "foreground"), Some(46002));
        assert!(r.session_working(foreground, "foreground"));
        let inner = r.inner.lock().unwrap();
        let record = inner.record(kind, sid).unwrap();
        assert_eq!(record.current_tool.as_ref().unwrap().name, "Read");
        assert_eq!(record.turn_steps, 1);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_the_latest_post_poll_can_clear_a_tool_display() {
        let r = reg();
        let sid = "post-poll";
        let kind = AgentKind::Codex;
        let turn = observed("current", None);
        let pre = Observation {
            tool_started: true,
            ..turn.clone()
        };
        let post = Observation {
            tool_finished: true,
            ..turn.clone()
        };
        r.apply_observed(
            kind,
            LifecycleEvent::TurnStart,
            sid,
            None,
            None,
            1,
            Some(&turn),
        );
        let begin = |name: &str| {
            assert!(
                r.apply_observed(
                    kind,
                    LifecycleEvent::Activity,
                    sid,
                    None,
                    None,
                    0,
                    Some(&pre)
                )
                .accepted
            );
            r.set_current_tool_after_poll(kind, sid, None, name.to_owned(), None, None);
        };
        let finish = || {
            let (turn, display) = r
                .with_codex_poll(sid, &post, |turn, display| (turn, display))
                .unwrap();
            assert!(
                r.apply_observed_after_poll(
                    kind,
                    LifecycleEvent::Activity,
                    sid,
                    None,
                    None,
                    0,
                    Some(&post),
                    Some(&display)
                )
                .accepted
            );
            (turn, display)
        };
        let displayed = || {
            r.inner.lock().unwrap().active[0]
                .current_tool
                .as_ref()
                .map(|tool| tool.name.clone())
        };
        begin("Read");
        let (turn, late) = finish();
        begin("Write");
        assert_eq!(late.strong_count(), 0);
        assert!(turn.strong_count() > 0);
        r.clear_current_tool_after_poll(kind, sid, Some(&late));
        assert_eq!(displayed().as_deref(), Some("Write"));
        let (next, current) = finish();
        assert!(turn.ptr_eq(&next));
        r.clear_current_tool_after_poll(kind, sid, Some(&current));
        assert!(displayed().is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn codex_stop_and_post_polls_cannot_reopen_disproved_work() {
        let r = reg();
        let kind = AgentKind::Codex;
        let sid = "cli";
        let prior = observed("prior", None);
        assert!(
            r.apply_observed(
                kind,
                LifecycleEvent::TurnStart,
                sid,
                None,
                None,
                1,
                Some(&prior)
            )
            .accepted
        );
        let check = r.begin_codex_check(sid).unwrap();
        assert!(r.record_codex_check(sid, check, ThreadState::Idle, Some("prior")));
        let post = Observation {
            tool_finished: true,
            ..Observation::default()
        };
        for (stop, report) in [
            (true, &Observation::default()),
            (false, &post),
            (true, &prior),
            (true, &subagent_activity()),
        ] {
            assert!(r
                .with_codex_poll_for(sid, report, stop, |_, _| ())
                .is_none());
        }
        assert_eq!(r.codex_check_state(sid, check), Some(ThreadState::Idle));

        let current = observed("current", None);
        assert!(
            r.apply_observed(
                kind,
                LifecycleEvent::TurnStart,
                sid,
                None,
                None,
                2,
                Some(&current)
            )
            .accepted
        );
        assert!(r
            .with_codex_poll_for(sid, &prior, true, |_, _| ())
            .is_none());
        assert!(r
            .with_codex_poll_for(sid, &current, true, |_, _| ())
            .is_some());
        assert!(r.apply_event(kind, LifecycleEvent::TurnEnd, sid, None, None, 3));
        assert!(r
            .with_codex_poll_for(sid, &current, true, |_, _| ())
            .is_none());
        assert!(r
            .with_codex_poll_for(sid, &Observation::default(), true, |_, _| ())
            .is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_named_tool_replaces_an_anonymous_poll_only_after_idle() {
        for idle in [true, false] {
            let r = reg();
            let sid = "anonymous-poll";
            assert!(r.upsert_working(AgentKind::Codex, sid, None, None));
            let poll = |report: &Observation| {
                r.with_codex_poll(sid, report, |turn, display| (turn, display))
                    .unwrap()
            };
            let (prior, first_display) = poll(&Observation::default());
            if idle {
                let check = r.begin_codex_check(sid).unwrap();
                assert!(r.record_codex_check(sid, check, ThreadState::Unverified, None));
            }
            let (current, second_display) = poll(&observed("named", None));
            assert_eq!(prior.ptr_eq(&current), !idle);
            assert_eq!(prior.upgrade().is_none(), idle);
            assert!(current.upgrade().is_some());
            assert!(first_display.upgrade().is_none());
            assert!(second_display.upgrade().is_some());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn idle_evidence_retires_only_the_turn_before_a_new_lifecycle_report() {
        for event in [LifecycleEvent::Activity, LifecycleEvent::TurnStart] {
            let r = reg();
            let sid = "new-lifecycle-work";
            let apply = |event, report: &Observation| {
                r.apply_observed(AgentKind::Codex, event, sid, None, None, 100, Some(report))
            };
            let prior = observed("prior", None);
            assert!(apply(LifecycleEvent::TurnStart, &prior).accepted);
            let check = r.begin_codex_check(sid).unwrap();
            assert!(r.record_codex_check(sid, check, ThreadState::Unverified, None));
            apply(LifecycleEvent::Activity, &prior);
            assert!(r.with_codex_work(sid, || ()).is_err());
            let current = observed("current", None);
            let anonymous = Observation {
                tool_started: true,
                ..Default::default()
            };
            let report = if event == LifecycleEvent::Activity {
                &anonymous
            } else {
                &current
            };
            assert!(apply(event, report).accepted);
            assert!(r.with_codex_work(sid, || ()).is_ok());
            assert!(r.with_codex_poll(sid, &prior, |_, _| ()).is_none());
            assert!(r.with_codex_poll(sid, &current, |_, _| ()).is_some());
            assert!(apply(LifecycleEvent::TurnEnd, &current).accepted);
            assert!(r.with_codex_poll(sid, &prior, |_, _| ()).is_none());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_matching_history_read_preserves_a_live_hook_but_cannot_reopen_it() {
        let r = reg();
        let sid = "current-hook";
        let current = observed("current", None);
        r.upsert_working(AgentKind::Codex, sid, None, None);
        let (turn, display) = r.with_codex_poll(sid, &current, |t, d| (t, d)).unwrap();
        let check = r.begin_codex_check(sid).unwrap();
        assert!(r.record_codex_check(sid, check, ThreadState::Unverified, None));
        assert!(r.record_codex_check(sid, check, ThreadState::Working, Some("current")));
        assert_ne!(turn.strong_count(), 0);
        assert_ne!(display.strong_count(), 0);
        let next = r.begin_codex_check(sid).unwrap();
        assert!(r.record_codex_check(sid, next, ThreadState::Unverified, None));
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnEnd,
            sid,
            None,
            None,
            0,
        );
        assert!(!r.record_codex_check(sid, next, ThreadState::Working, Some("current")));
        assert_eq!(turn.strong_count(), 0);
        assert!(r.with_codex_poll(sid, &current, |_, _| ()).is_none());
        assert!(r
            .with_codex_poll(sid, &observed("next", None), |_, _| ())
            .is_some());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn codex_closed_turn_does_not_label_anonymous_or_in_flight_tools() {
        use super::super::result::TurnOutcome;

        let r = reg();
        let kind = AgentKind::Codex;
        let sid = "anonymous-first";
        let apply = |event, report: &Observation| {
            r.apply_observed(kind, event, sid, None, None, 100, Some(report))
        };
        let prior = observed("prior", None);
        assert!(apply(LifecycleEvent::TurnStart, &prior).accepted);
        let check = r.begin_codex_check(sid).unwrap();
        assert!(r.record_codex_check(sid, check, ThreadState::Idle, Some("prior")));
        let tool = Observation {
            tool_started: true,
            ..Observation::default()
        };
        let (turn, display) = r.with_codex_poll(sid, &tool, |t, d| (t, d)).unwrap();
        assert!(!apply(LifecycleEvent::TurnEnd, &prior).accepted);
        assert!(
            r.apply_observed_after_poll(
                kind,
                LifecycleEvent::Activity,
                sid,
                None,
                None,
                100,
                Some(&tool),
                Some(&display),
            )
            .accepted
        );
        assert!(r.inner.lock().unwrap().active_turn(kind, sid).is_none());
        assert!(!apply(LifecycleEvent::TurnEnd, &prior).accepted);
        let current = observed("current", None);
        let (same_turn, display) = r.with_codex_poll(sid, &current, |t, d| (t, d)).unwrap();
        assert!(turn.ptr_eq(&same_turn));
        assert!(!apply(LifecycleEvent::TurnEnd, &prior).accepted);
        let fresh = r.begin_codex_check(sid).unwrap();
        assert!(apply(LifecycleEvent::TurnStart, &current).accepted);
        assert!(r.record_codex_check(sid, fresh, ThreadState::Working, None));
        assert_ne!(turn.strong_count(), 0);
        let mut stop = observed("current", Some(TurnOutcome::Completed));
        stop.turn_id = None;
        stop.result.as_mut().unwrap().turn_id = None;
        assert!(apply(LifecycleEvent::TurnEnd, &stop).accepted);
        assert_eq!(
            r.last_turn_result(kind, sid).unwrap().turn_id.as_deref(),
            Some("current")
        );
        assert_eq!(turn.strong_count(), 0);
        assert_eq!(display.strong_count(), 0);
        assert!(r.with_codex_poll(sid, &current, |_, _| ()).is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_new_tool_turn_invalidates_an_older_check_before_its_first_reply() {
        let r = reg();
        let kind = AgentKind::Codex;
        let sid = "first-after-check";
        r.upsert_working(kind, sid, None, None);
        let old = r.begin_codex_check(sid).unwrap();
        let report = observed("current", None);
        let (turn, _) = r.with_codex_poll(sid, &report, |t, d| (t, d)).unwrap();
        assert!(!r.record_codex_check(sid, old, ThreadState::Idle, Some("previous")));
        assert_ne!(turn.strong_count(), 0);
        let current = r.begin_codex_check(sid).unwrap();
        assert!(r.with_codex_poll(sid, &report, |_, _| ()).is_some());
        assert!(r.record_codex_check(sid, current, ThreadState::Idle, Some("current")));
        assert_eq!(turn.strong_count(), 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn anonymous_completion_uses_the_first_tool_instead_of_the_previous_result() {
        use super::super::result::TurnOutcome;
        let r = reg();
        let kind = AgentKind::Codex;
        let sid = "completion-after-poll";
        let finish = |report| {
            assert!(
                r.apply_observed(
                    kind,
                    LifecycleEvent::TurnEnd,
                    sid,
                    None,
                    None,
                    0,
                    Some(&report)
                )
                .accepted
            );
        };
        finish(observed("previous", Some(TurnOutcome::Completed)));
        r.with_codex_poll(sid, &observed("new", None), |_, _| ())
            .unwrap();
        let mut end = observed("new", Some(TurnOutcome::Completed));
        end.turn_id = None;
        end.result.as_mut().unwrap().turn_id = None;
        finish(end);
        let inner = r.inner.lock().unwrap();
        let result = inner
            .record(kind, sid)
            .unwrap()
            .last_turn_result
            .as_ref()
            .unwrap();
        assert_eq!(result.turn_id.as_deref(), Some("new"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_anonymous_tool_updates_check_order_once_at_admission() {
        let r = reg();
        let kind = AgentKind::Codex;
        let sid = "anonymous-tool";
        r.upsert_working(kind, sid, None, None);
        let before = r.begin_codex_check(sid).unwrap();
        let report = Observation {
            tool_started: true,
            ..Observation::default()
        };
        let display = r.with_codex_poll(sid, &report, |_, d| d).unwrap();
        assert!(!r.record_codex_check(sid, before, ThreadState::Idle, Some("previous")));
        let after = r.begin_codex_check(sid).unwrap();
        assert!(
            r.apply_observed_after_poll(
                kind,
                LifecycleEvent::Activity,
                sid,
                None,
                None,
                0,
                Some(&report),
                Some(&display)
            )
            .accepted
        );
        assert!(r.record_codex_check(sid, after, ThreadState::Idle, Some("current")));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_codex_tool_can_supply_the_first_turn_id_before_metadata_is_known() {
        let r = reg();
        let kind = AgentKind::Codex;
        let mut report = observed("first", None);
        report.tool_started = true;
        for sid in ["new", "anonymous"] {
            if sid == "anonymous" {
                r.upsert_working(kind, sid, None, None);
            }
            let taken = r.with_codex_poll(sid, &report, |_, _| {
                assert!(
                    r.inner.try_lock().is_err(),
                    "turn can change before dequeue"
                );
            });
            assert!(taken.is_some());
            assert!(
                r.apply_observed(
                    kind,
                    LifecycleEvent::Activity,
                    sid,
                    None,
                    None,
                    0,
                    Some(&report)
                )
                .accepted
            );
            r.apply_event(kind, LifecycleEvent::SessionEnd, sid, None, None, 0);
            assert!(r.with_codex_poll(sid, &report, |_, _| ()).is_none());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn session_end_does_not_let_late_work_reopen_the_closed_turn() {
        for event in [LifecycleEvent::TurnStart, LifecycleEvent::Activity] {
            let r = reg();
            let sid = "closed";
            let start = |event, id| {
                let mut report = observed(id, None);
                report.tool_finished = event == LifecycleEvent::Activity;
                r.apply_observed(AgentKind::Codex, event, sid, None, None, 100, Some(&report))
            };
            assert!(start(LifecycleEvent::TurnStart, "prior").accepted);
            r.apply_event(
                AgentKind::Codex,
                LifecycleEvent::SessionEnd,
                sid,
                None,
                None,
                100,
            );
            let check = r.begin_codex_check(sid).unwrap();
            assert!(r.record_codex_check(sid, check, ThreadState::Unloaded, None));
            assert!(!start(event, "prior").accepted);
            for i in 0..MAX_ENDED {
                r.apply_event(
                    AgentKind::Claude,
                    LifecycleEvent::SessionEnd,
                    &format!("other-{i}"),
                    None,
                    None,
                    0,
                );
            }
            assert!(!r.knows_session(AgentKind::Codex, sid));
            assert!(!start(event, "prior").accepted);
            assert!(r
                .with_codex_poll(sid, &observed("prior", None), |_, _| ())
                .is_none());
            assert!(r.with_codex_work(sid, || ()).is_err());
            assert!(start(LifecycleEvent::TurnStart, "new").accepted);
            assert!(r.with_codex_work(sid, || ()).is_ok());
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_finished_server_turn_cannot_revive_an_anonymous_work_report() {
        let r = reg();
        let (home, server, sid) = crate::agents::codex_cli::preflight_fixture();
        r.upsert_working(AgentKind::Codex, sid, None, None);
        crate::agents::codex_cli::inspect_threads(
            &[home.path().to_owned()],
            &[sid.to_owned()],
            |id| r.begin_codex_check(id).unwrap(),
            |id, check, status, finished| {
                assert!(r.record_codex_check(id, check, status, finished));
            },
        )
        .await;
        server.await.unwrap();
        let apply = |event, id| {
            let mut report = observed(id, None);
            report.tool_finished = event == LifecycleEvent::Activity;
            r.apply_observed(AgentKind::Codex, event, sid, None, None, 100, Some(&report))
        };
        assert!(!apply(LifecycleEvent::Activity, "previous").accepted);
        assert!(!apply(LifecycleEvent::TurnStart, "previous").accepted);
        assert!(r.with_codex_work(sid, || ()).is_err());
        assert!(apply(LifecycleEvent::TurnStart, "new").accepted);
        assert!(!apply(LifecycleEvent::Activity, "previous").accepted);
        assert!(r.with_codex_work(sid, || ()).is_ok());
        let poll = |id| r.with_codex_poll(sid, &observed(id, None), |_, _| 1);
        assert!(poll("previous").is_none());
        assert_eq!(poll("new"), Some(1));
        assert!(apply(LifecycleEvent::TurnEnd, "new").accepted);
        assert!(!apply(LifecycleEvent::Activity, "new").accepted);
        assert!(poll("new").is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn codex_turn_start_retires_an_unpolled_turn_even_when_its_end_was_missed() {
        use crate::agents::interject::{InterjectStore, PollOutcome};
        use crate::agents::result::TurnOutcome;
        use LifecycleEvent::{Activity, TurnEnd, TurnStart};

        for start in [
            Some(observed("b", None)),
            Some(Observation::default()),
            None,
        ] {
            let r = reg();
            let queue = InterjectStore::new();
            let sid = "missed-end";
            let kind = AgentKind::Codex;
            let apply = |event, report: Option<&Observation>| {
                r.apply_observed(kind, event, sid, None, None, 0, report)
                    .accepted
            };
            let poll = |id| {
                let mut post = observed(id, None);
                post.tool_finished = true;
                r.with_codex_poll(sid, &post, |turn, _| queue.poll_for_turn(sid, turn, false))
            };

            let first = observed("a", None);
            let pre = Observation {
                tool_started: true,
                ..first.clone()
            };
            assert!(apply(TurnStart, Some(&first)));
            assert!(apply(Activity, Some(&pre)));
            assert!(!r.inner.lock().unwrap().codex_polls.contains_key(sid));

            // The first tool still has not returned when a new prompt arrives.
            assert!(apply(TurnStart, start.as_ref()));
            assert_eq!(
                r.with_codex_interjection(sid, None, || queue
                    .append_feishu(sid, "pending", "owner")),
                Ok(1)
            );
            assert!(poll("a").is_none());
            assert!(!apply(TurnEnd, Some(&first)));
            assert!(r.session_working(kind, sid));

            let mut interrupted = observed("b", Some(TurnOutcome::Interrupted));
            if start.as_ref().is_none_or(|report| report.turn_id.is_none()) {
                interrupted.turn_id = None;
                interrupted.result.as_mut().unwrap().turn_id = None;
            }
            assert!(apply(TurnEnd, Some(&interrupted)));
            let result = r.last_turn_result(kind, sid).unwrap();
            assert_eq!(result.turn_id, interrupted.turn_id);
            assert!(poll("a").is_none());
            assert!(!apply(TurnStart, Some(&first)));
            assert!(!apply(Activity, Some(&pre)));
            assert!(!r.session_working(kind, sid));
            assert_eq!(queue.view_numbered_feishu(sid, "owner").1, "pending");

            assert!(apply(TurnStart, Some(&observed("c", None))));
            let Some(PollOutcome::Message { delivery, .. }) = poll("c") else {
                panic!("only a current tool can take the pending input");
            };
            assert_eq!(delivery.text, "pending");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn matching_start_and_anonymous_activity_preserve_the_codex_turn() {
        let r = reg();
        let kind = AgentKind::Codex;
        let sid = "matching-start";
        let current = observed("current", None);
        let apply = |event, report: &Observation| {
            r.apply_observed(kind, event, sid, None, None, 0, Some(report))
                .accepted
        };
        // A tool poll can identify a turn before its own start hook registers it.
        let turn = r.with_codex_poll(sid, &current, |turn, _| turn).unwrap();
        assert!(apply(LifecycleEvent::TurnStart, &current));
        assert!(!apply(LifecycleEvent::TurnStart, &current));
        assert!(apply(LifecycleEvent::Activity, &Observation::default()));
        let continued = r.with_codex_poll(sid, &current, |turn, _| turn).unwrap();
        assert!(turn.ptr_eq(&continued));
        assert_eq!(
            r.inner.lock().unwrap().active_turn(kind, sid),
            Some("current")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_late_tool_report_for_the_same_turn_cannot_restore_disproved_work() {
        let r = reg();
        let sid = "delayed-hook";
        let apply = |event, observation: &Observation| {
            r.apply_observed(
                AgentKind::Codex,
                event,
                sid,
                None,
                None,
                100,
                Some(observation),
            )
        };
        assert!(apply(LifecycleEvent::TurnStart, &observed("prior", None)).accepted);
        let check = r.begin_codex_check(sid).unwrap();
        assert!(r.record_codex_check(sid, check, ThreadState::Idle, None));
        let mut late = observed("prior", None);
        late.tool_finished = true;
        for turn in [Some("prior".to_owned()), None] {
            late.turn_id = turn;
            apply(LifecycleEvent::Activity, &late);
            assert!(r.with_codex_work(sid, || ()).is_err());
        }
        assert!(apply(LifecycleEvent::TurnStart, &observed("new", None)).accepted);
        assert!(r.with_codex_work(sid, || ()).is_ok());
        assert!(!r.record_codex_check(sid, check, ThreadState::Idle, None));
    }

    #[test]
    fn turn_events_toggle_working_idle() {
        let r = reg();
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::SessionStart,
            "s1",
            Some(111),
            None,
            100,
        );
        assert_eq!(r.working_count(), 0);
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "s1",
            Some(111),
            None,
            110,
        );
        assert_eq!(r.working_count(), 1);
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnEnd,
            "s1",
            Some(111),
            None,
            120,
        );
        assert_eq!(r.working_count(), 0);
    }

    #[test]
    fn has_working_is_per_kind_and_ignores_idle_and_ended_sessions() {
        let r = reg();
        assert!(!r.has_working(AgentKind::Cursor));
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "claude",
            Some(111),
            None,
            100,
        );
        assert!(r.has_working(AgentKind::Claude));
        assert!(
            !r.has_working(AgentKind::Cursor),
            "another kind's work does not count"
        );
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::SessionStart,
            "cursor",
            Some(222),
            None,
            100,
        );
        assert!(
            !r.has_working(AgentKind::Cursor),
            "an idle session is not working"
        );
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            "cursor",
            Some(222),
            None,
            110,
        );
        assert!(r.has_working(AgentKind::Cursor));
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::TurnEnd,
            "cursor",
            Some(222),
            None,
            120,
        );
        assert!(!r.has_working(AgentKind::Cursor));
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            "cursor",
            Some(222),
            None,
            130,
        );
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::SessionEnd,
            "cursor",
            Some(222),
            None,
            140,
        );
        assert!(
            !r.has_working(AgentKind::Cursor),
            "an ended session is not working"
        );
    }

    #[test]
    fn desktop_snapshot_can_interrupt_only_when_the_native_session_is_connected() {
        let r = reg();
        let sid = "desktop-interrupt-snapshot";
        r.update_desktop(sid, "Task", "/repo", true);
        let bridge = crate::codex_desktop::shared();
        for connected in [false, true] {
            bridge.sessions.lock().unwrap().insert(
                sid.into(),
                crate::codex_desktop::Session {
                    connected,
                    ..Default::default()
                },
            );
            let snapshot = r.snapshot();
            assert_eq!(snapshot[0]["desktop"]["connected"], connected);
            assert_eq!(snapshot[0]["desktop"]["canInterrupt"], connected);
        }
        bridge.sessions.lock().unwrap().remove(sid);
    }

    #[test]
    fn cached_title_preserves_desktop_task_name_and_requires_exact_identity() {
        let r = reg();
        r.update_desktop("desktop-session", "Task name from Codex App", "/repo", true);
        assert_eq!(
            r.cached_session_title(AgentKind::Codex, "desktop-session")
                .as_deref(),
            Some("Task name from Codex App")
        );
        assert!(r
            .cached_session_title(AgentKind::Claude, "desktop-session")
            .is_none());
        assert!(r
            .cached_session_title(AgentKind::Codex, "another-session")
            .is_none());
        r.update_desktop("desktop-session", "  ", "/repo", true);
        assert!(r
            .cached_session_title(AgentKind::Codex, "desktop-session")
            .is_none());
    }
    #[test]
    fn active_session_match_requires_exact_kind_for_every_agent_family() {
        let r = reg();
        for (index, kind) in [
            AgentKind::Claude,
            AgentKind::Codex,
            AgentKind::Cursor,
            AgentKind::Grok,
            AgentKind::Pi,
        ]
        .into_iter()
        .enumerate()
        {
            let session_id = format!("session-{index}");
            r.apply_event(
                kind,
                LifecycleEvent::SessionStart,
                &session_id,
                None,
                None,
                100 + index as u64,
            );
            assert!(r.has_active_session(kind, &session_id));
            assert!(!r.has_active_session(AgentKind::Codex, "missing"));
            let other_kind = if kind == AgentKind::Claude {
                AgentKind::Codex
            } else {
                AgentKind::Claude
            };
            assert!(!r.has_active_session(other_kind, &session_id));
        }
        assert!(!r.has_active_session(AgentKind::Codex, ""));
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::SessionEnd,
            "session-1",
            None,
            None,
            200,
        );
        assert!(!r.has_active_session(AgentKind::Codex, "session-1"));
    }

    #[test]
    fn active_time_accumulates_across_turns_without_idle_gaps() {
        let r = reg();
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            "s1",
            None,
            None,
            100,
        );
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnEnd,
            "s1",
            None,
            None,
            160,
        );
        let idle = r.snapshot();
        let idle = idle
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["sessionId"] == "s1")
            .unwrap();
        assert_eq!(idle["activeElapsedSecs"].as_u64(), Some(60));

        // A one-day Idle gap contributes nothing; the second active interval resumes the total.
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            "s1",
            None,
            None,
            86_560,
        );
        {
            let inner = r.inner.lock().unwrap();
            let rec = inner
                .active
                .iter()
                .find(|item| item.session_id == "s1")
                .unwrap();
            assert_eq!(rec.active_elapsed_secs, 60);
            assert_eq!(rec.active_since, Some(86_560));
            assert_eq!(active_elapsed_at(rec, 86_590), 90);
        }
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnEnd,
            "s1",
            None,
            None,
            86_590,
        );
        let idle = r.snapshot();
        let idle = idle
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["sessionId"] == "s1")
            .unwrap();
        assert_eq!(idle["activeElapsedSecs"].as_u64(), Some(90));
    }

    #[test]
    fn session_end_freezes_active_time_for_ended_snapshots() {
        let _env = crate::development::testkit::process_env_lock();
        let r = reg();
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            "s1",
            None,
            None,
            10,
        );
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::SessionEnd,
            "s1",
            None,
            None,
            70,
        );
        let snapshot = r.snapshot();
        let ended = snapshot
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["sessionId"] == "s1")
            .unwrap();
        assert_eq!(ended["state"], "ended");
        assert_eq!(ended["activeElapsedSecs"].as_u64(), Some(60));
        assert!(ended["activeSince"].is_null());
        let watched = r.watch_record("s1").unwrap();
        assert_eq!(watched["state"], "ended");
        assert_eq!(watched["activeElapsedSecs"], 60);
    }

    #[test]
    fn legacy_records_default_active_time_to_zero() {
        let rec: AgentRecord = serde_json::from_value(serde_json::json!({
            "kind": "codex",
            "sessionId": "legacy",
            "startedAt": 10,
            "lastActivity": 20,
            "state": "idle"
        }))
        .unwrap();
        assert_eq!(rec.active_elapsed_secs, 0);
        assert_eq!(rec.active_since, None);
    }

    #[test]
    fn active_time_fields_round_trip_for_daemon_restore() {
        let r = reg();
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "s1",
            None,
            None,
            50,
        );
        let rec = r.inner.lock().unwrap().active[0].clone();
        let restored: AgentRecord =
            serde_json::from_value(serde_json::to_value(rec).unwrap()).unwrap();
        assert_eq!(restored.active_elapsed_secs, 0);
        assert_eq!(restored.active_since, Some(50));
    }

    #[test]
    fn activity_keeps_working_and_refreshes() {
        // Pre/PostToolUse → Activity：置工作中 + 刷新活动，不结束回合。
        let r = reg();
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "s1",
            Some(111),
            None,
            100,
        );
        assert_eq!(r.working_count(), 1);
        // 时间推进后来一次 Activity：仍工作中，且活动时间被刷新。
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::Activity,
            "s1",
            Some(111),
            None,
            500,
        );
        assert_eq!(r.working_count(), 1);
    }

    #[test]
    fn working_backstop_demotes_stale_working() {
        let r = reg();
        // 工作中、活动时间停在 t=1。
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "stuck",
            Some(std::process::id()),
            None,
            1,
        );
        assert_eq!(r.working_count(), 1);
        // 超时阈值很小 → 应被降级为空闲。
        assert!(r.working_backstop_sweep(10));
        assert_eq!(r.working_count(), 0);
        assert_eq!(r.idle_count(), 1);
        let snapshot = r.snapshot();
        let stuck = snapshot
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["sessionId"] == "stuck")
            .unwrap();
        // The backstop grace period is not counted as active work.
        assert_eq!(stuck["activeElapsedSecs"].as_u64(), Some(0));
        // 再扫一次无变化（已是空闲）。
        assert!(!r.working_backstop_sweep(10));
    }

    fn subagent_activity() -> Observation {
        Observation {
            subagent: true,
            tool_started: true,
            ..Observation::default()
        }
    }

    #[test]
    fn codex_subagent_activity_refreshes_working_backstop_without_touching_tool_or_waking_idle() {
        use LifecycleEvent::{Activity, SessionEnd, TurnEnd, TurnStart};
        let r = reg();
        let kind = AgentKind::Codex;
        let sid = "00000000-0000-4000-8000-000000000001";
        let unknown = "00000000-0000-4000-8000-000000000002";
        r.apply_event(kind, TurnStart, sid, None, None, 1);
        r.set_current_tool(kind, sid, None, "Shell".into(), Some("ls".into()));
        let tool = r.snapshot()[0]["currentTool"].clone();
        assert_eq!(tool["name"], "Shell");
        let now = now_secs();
        r.inner.lock().unwrap().active[0].last_activity = now - WORKING_BACKSTOP_SECS - 1;

        let applied = r.apply_observed(
            kind,
            Activity,
            sid,
            None,
            None,
            now,
            Some(&subagent_activity()),
        );
        assert!(!applied.accepted && !applied.changed);
        assert_eq!(r.snapshot()[0]["lastActivity"], now);
        assert_eq!(r.snapshot()[0]["currentTool"], tool);
        assert!(!r.working_backstop_sweep(WORKING_BACKSTOP_SECS));
        assert_eq!(r.working_count(), 1);

        for event in [TurnEnd, SessionEnd] {
            let applied = r.apply_observed(
                kind,
                event,
                sid,
                None,
                None,
                now,
                Some(&subagent_activity()),
            );
            assert!(!applied.accepted && !applied.changed);
            assert_eq!(r.working_count(), 1);
            assert_eq!(r.snapshot()[0]["currentTool"], tool);
        }

        r.apply_event(kind, TurnEnd, sid, None, None, now + 1);
        assert_eq!(r.idle_count(), 1);
        subagent_event(&r, kind, sid, now + 2);
        subagent_event(&r, kind, unknown, now + 2);
        assert_eq!(r.working_count(), 0);
        assert_eq!(r.idle_count(), 1);
        let snapshot = r.snapshot();
        assert_eq!(snapshot.as_array().unwrap().len(), 1);
        assert_eq!(snapshot[0]["sessionId"], sid);
        assert_eq!(snapshot[0]["lastActivity"], now + 1);
    }

    #[test]
    fn claude_subagent_activity_keeps_a_working_session_from_the_backstop() {
        let r = reg();
        // Working since t=1; the main agent stopped reporting when its Stop left a sub-agent running.
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "s",
            None,
            None,
            1,
        );
        let applied = r.apply_observed(
            AgentKind::Claude,
            LifecycleEvent::Activity,
            "s",
            None,
            None,
            now_secs(),
            Some(&subagent_activity()),
        );
        // The event is still not the session's own: nothing taken, nothing to broadcast.
        assert!(!applied.accepted && !applied.changed);
        assert!(!r.working_backstop_sweep(10));
        assert_eq!(r.working_count(), 1);
    }

    fn subagent_event(r: &AgentRegistry, kind: AgentKind, session: &str, ts: u64) {
        r.apply_observed(
            kind,
            LifecycleEvent::Activity,
            session,
            None,
            None,
            ts,
            Some(&subagent_activity()),
        );
    }

    #[test]
    fn a_straggling_claude_subagent_event_neither_wakes_nor_creates_a_session() {
        let r = reg();
        // A session that went idle is not woken by a straggling sub-agent event, and a session
        // nobody has heard of is not created by one.
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "idle",
            None,
            None,
            1,
        );
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnEnd,
            "idle",
            None,
            None,
            2,
        );
        subagent_event(&r, AgentKind::Claude, "idle", now_secs());
        subagent_event(&r, AgentKind::Claude, "unknown", now_secs());
        assert_eq!(r.working_count(), 0);
        assert_eq!(r.idle_count(), 1);
        let snapshot = r.snapshot();
        let sessions = snapshot.as_array().unwrap();
        assert_eq!(sessions.len(), 1);
        // The idle session's own clock (it orders the list and ages the record) is left alone too.
        assert_eq!(sessions[0]["lastActivity"], 2);
    }

    #[test]
    fn grok_subagent_events_stay_out_of_the_session_entirely() {
        // Agent-lifecycle spec: a Grok sub-agent's events do not even refresh the working backstop.
        let r = reg();
        r.apply_event(
            AgentKind::Grok,
            LifecycleEvent::TurnStart,
            "grok",
            None,
            None,
            1,
        );
        subagent_event(&r, AgentKind::Grok, "grok", now_secs());
        assert!(r.working_backstop_sweep(10));
        assert_eq!(r.working_count(), 0);
    }

    #[test]
    fn a_claude_session_stays_working_while_its_background_subagent_runs() {
        use super::super::result::{observation, stop_leaves_subagents_running, TurnOutcome};
        use serde_json::json;
        let r = reg();
        let hook = |event: LifecycleEvent, input: serde_json::Value, ts: u64| {
            let observation = observation(AgentKind::Claude, event, Some(&input));
            r.apply_observed(
                AgentKind::Claude,
                event,
                "s",
                None,
                None,
                ts,
                Some(&observation),
            )
        };
        let stop = |tasks: serde_json::Value| json!({"hook_event_name": "Stop", "session_id": "s", "background_tasks": tasks});
        let now = now_secs();

        // The order Claude Code 2.1.321 sent the hooks in (issue #30).
        hook(
            LifecycleEvent::TurnStart,
            json!({"hook_event_name": "UserPromptSubmit", "session_id": "s"}),
            1,
        );
        hook(
            LifecycleEvent::Activity,
            json!({"hook_event_name": "PreToolUse", "session_id": "s", "tool_name": "Agent"}),
            2,
        );
        // The main agent stops while its sub-agent runs. The Stop hook reports that as activity.
        let first_stop = stop(json!([{"id": "ab68", "type": "subagent", "status": "running"}]));
        assert!(stop_leaves_subagents_running(
            AgentKind::Claude,
            &first_stop
        ));
        hook(LifecycleEvent::Activity, first_stop, 3);
        assert_eq!(r.working_count(), 1);

        // From here only the sub-agent reports. Its tool calls neither end the turn nor become the
        // session's tool, and they keep a long-running sub-agent from being timed out.
        let applied = hook(
            LifecycleEvent::Activity,
            json!({"hook_event_name": "PreToolUse", "session_id": "s", "agent_id": "ab68",
                "tool_name": "Bash"}),
            now,
        );
        assert!(!applied.accepted);
        assert!(!r.working_backstop_sweep(10));
        assert_eq!(r.working_count(), 1);

        // The sub-agent hands its result back. That starts a new turn, and the Stop that ends it,
        // with nothing left running, ends the session's work.
        hook(
            LifecycleEvent::TurnStart,
            json!({"hook_event_name": "UserPromptSubmit", "session_id": "s"}),
            now + 1,
        );
        let last_stop = stop(json!([]));
        assert!(!stop_leaves_subagents_running(
            AgentKind::Claude,
            &last_stop
        ));
        hook(LifecycleEvent::TurnEnd, last_stop, now + 2);
        assert_eq!(r.working_count(), 0);
        assert_eq!(
            r.last_turn_result(AgentKind::Claude, "s").unwrap().outcome,
            TurnOutcome::Completed
        );
    }

    #[test]
    fn force_idle_demotes_only_working() {
        let r = reg();
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "s1",
            Some(111),
            None,
            1,
        );
        assert_eq!(r.working_count(), 1);
        // 命中工作中 → 置空闲。
        assert!(r.force_idle("s1"));
        assert_eq!(r.working_count(), 0);
        assert_eq!(r.idle_count(), 1);
        // 已空闲再置无变化；未知 session 无变化。
        assert!(!r.force_idle("s1"));
        assert!(!r.force_idle("nope"));
    }

    #[test]
    fn refresh_by_pids_exempts_inflight_from_backstop() {
        // 场景1：在途 ask（pid 命中）→ 刷新活动 → 不被兜底降级。
        let r = reg();
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "asking",
            Some(4242),
            None,
            1, // 活动时间停在很久以前
        );
        assert!(r.refresh_by_pids(&[4242])); // 刷新到 now
        assert!(!r.working_backstop_sweep(10)); // 新鲜 → 不降级
        assert_eq!(r.working_count(), 1);

        // 场景2：pid 不在在途集合 → 不刷新 → 陈旧 → 被降级。
        let r2 = reg();
        r2.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "stale",
            Some(4242),
            None,
            1,
        );
        assert!(!r2.refresh_by_pids(&[9999])); // pid 不匹配，未刷新
        assert!(r2.working_backstop_sweep(10)); // 陈旧 → 降级
        assert_eq!(r2.working_count(), 0);
    }

    #[test]
    fn refresh_by_session_ids_exempts_pidless_from_backstop() {
        // 无 pid agent（Codex app-server / Claude scrubbed）等人回答期间靠 session_id 豁免，不被降级。
        let r = reg();
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            "asking",
            None, // 无 pid（共享 app-server 归一）
            None,
            1, // 活动时间停在很久以前
        );
        assert_eq!(r.working_count(), 1);
        // 命中在途 session → 刷新到 now → 不被兜底降级。
        assert!(r.refresh_by_session_ids(&["asking".to_string()]));
        assert!(!r.working_backstop_sweep(10));
        assert_eq!(r.working_count(), 1);

        // 不在在途集合 → 不刷新 → 陈旧 → 被降级。
        let r2 = reg();
        r2.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            "stale",
            None,
            None,
            1,
        );
        assert!(!r2.refresh_by_session_ids(&["other".to_string()]));
        assert!(r2.working_backstop_sweep(10));
        assert_eq!(r2.working_count(), 0);
        // 空集合 → 未命中。
        assert!(!r2.refresh_by_session_ids(&[]));
    }

    #[test]
    fn turn_start_without_session_start_registers() {
        // spec D6：缺 session-start 也能登记。
        let r = reg();
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            "s1",
            Some(7),
            None,
            100,
        );
        assert_eq!(r.working_count(), 1);
    }

    const AGY: AgentKind = AgentKind::Antigravity;

    fn agy_start(r: &AgentRegistry, sid: &str, pid: u32) {
        r.apply_event(AGY, LifecycleEvent::SessionStart, sid, Some(pid), None, 100);
    }

    fn agy_other(session_locked_elsewhere: bool) -> Ownership {
        Ownership::PidOwnsOther {
            others: vec!["7bab4aea".into()],
            session_locked_elsewhere,
        }
    }

    fn agy_turn(
        r: &AgentRegistry,
        sid: &str,
        pid: u32,
        ownership: Ownership,
        live: Option<u32>,
    ) -> AppliedObservation {
        r.apply_observed_with_presence(
            AGY,
            LifecycleEvent::TurnStart,
            sid,
            Some(pid),
            None,
            200,
            None,
            None,
            |p, id| {
                assert_eq!((p, id), (pid, sid));
                assert!(r.inner.try_lock().is_ok());
                ownership.clone()
            },
            |prev| {
                assert!(r.inner.try_lock().is_ok());
                assert_eq!(Some(prev), live);
                true
            },
        )
    }

    fn assert_agy_active(
        r: &AgentRegistry,
        sid: &str,
        pid: Option<u32>,
        state: AgentState,
        ts: u64,
    ) {
        let inner = r.inner.lock().unwrap();
        let record = inner.active.iter().find(|r| r.session_id == sid).unwrap();
        assert_eq!(
            (record.pid, record.state, record.last_activity),
            (pid, state, ts)
        );
    }

    #[test]
    fn antigravity_ghost_cannot_rotate_foreground_or_change_live_session() {
        for (ownership, live) in [
            (agy_other(true), None),
            (agy_other(false), Some(15229)),
            (Ownership::LockedByOther, None),
        ] {
            let r = reg();
            agy_start(&r, "7bab4aea", 16184);
            agy_start(&r, "8d6b04cd", 15229);
            let applied = agy_turn(&r, "8d6b04cd", 16184, ownership, live);
            assert_eq!(applied, AppliedObservation::default());
            assert_agy_active(&r, "7bab4aea", Some(16184), AgentState::Idle, 100);
            assert_agy_active(&r, "8d6b04cd", Some(15229), AgentState::Idle, 100);
        }
    }

    #[test]
    fn antigravity_rechecks_new_foreground_binding_before_rotation() {
        let r = reg();
        let calls = std::cell::Cell::new(0);
        let applied = r.apply_observed_with_presence(
            AGY,
            LifecycleEvent::TurnStart,
            "4872d752",
            Some(16184),
            None,
            200,
            None,
            None,
            |pid, _| {
                calls.set(calls.get() + 1);
                if calls.get() == 1 {
                    agy_start(&r, "7bab4aea", pid);
                    Ownership::OwnedByPid
                } else {
                    agy_other(false)
                }
            },
            |_| panic!("no previous owner"),
        );
        assert_eq!(calls.get(), 2);
        assert!(applied.accepted && applied.rotated.is_empty());
        assert_agy_active(&r, "7bab4aea", Some(16184), AgentState::Idle, 100);
        assert_agy_active(&r, "4872d752", None, AgentState::Working, 200);
    }

    #[test]
    fn antigravity_drops_stale_event_after_repeated_session_handoffs() {
        let r = reg();
        let calls = std::cell::Cell::new(0);
        let applied = r.apply_observed_with_presence(
            AGY,
            LifecycleEvent::TurnStart,
            "8d6b04cd",
            Some(16184),
            None,
            200,
            None,
            None,
            |_, sid| {
                calls.set(calls.get() + 1);
                agy_start(&r, sid, 20000 + calls.get());
                Ownership::OwnedByPid
            },
            |_| panic!("confirmed ownership needs no liveness check"),
        );
        assert_eq!(calls.get(), 4);
        assert_eq!(applied, AppliedObservation::default());
        assert_agy_active(&r, "8d6b04cd", Some(20004), AgentState::Idle, 100);
    }

    #[test]
    fn antigravity_headless_turn_clears_dead_active_pid() {
        let r = reg();
        agy_start(&r, "7bab4aea", 16184);
        agy_start(&r, "8d6b04cd", 15229);
        let applied = r.apply_observed_with_presence(
            AGY,
            LifecycleEvent::TurnStart,
            "8d6b04cd",
            Some(16184),
            None,
            200,
            None,
            None,
            |_, _| agy_other(false),
            |prev| {
                assert_eq!(prev, 15229);
                false
            },
        );
        assert!(applied.accepted && applied.changed && applied.rotated.is_empty());
        assert_agy_active(&r, "7bab4aea", Some(16184), AgentState::Idle, 100);
        assert_agy_active(&r, "8d6b04cd", None, AgentState::Working, 200);
    }

    #[test]
    fn antigravity_shared_server_binds_thin_client_pid_without_hijacking_other_sessions() {
        let r = reg();
        let applied = agy_turn(
            &r,
            "8d6b04cd",
            15229,
            Ownership::OwnedBySharedServer(300),
            None,
        );
        assert!(applied.accepted && applied.rotated.is_empty());
        assert_agy_active(&r, "8d6b04cd", Some(15229), AgentState::Working, 200);

        // An unrelated thin client hosting another session must neither rotate that foreground
        // session nor steal 8d6b04cd's live PID.
        agy_start(&r, "7bab4aea", 16184);
        let ignored = agy_turn(
            &r,
            "8d6b04cd",
            16184,
            Ownership::OwnedBySharedServer(300),
            Some(15229),
        );
        assert_eq!(ignored, AppliedObservation::default());
        assert_agy_active(&r, "7bab4aea", Some(16184), AgentState::Idle, 100);
        assert_agy_active(&r, "8d6b04cd", Some(15229), AgentState::Working, 200);

        // Even when a session has no prior PID, OwnedBySharedServer must not rotate an active
        // session already bound to event_pid; it strips the process binding instead.
        let stripped = agy_turn(
            &r,
            "4872d752",
            16184,
            Ownership::OwnedBySharedServer(300),
            None,
        );
        assert!(stripped.accepted && stripped.rotated.is_empty());
        assert_agy_active(&r, "7bab4aea", Some(16184), AgentState::Idle, 100);
        assert_agy_active(&r, "4872d752", None, AgentState::Working, 200);
    }

    #[test]
    fn antigravity_headless_turn_has_no_process_binding_even_on_revival() {
        for ended in [false, true] {
            let r = reg();
            agy_start(&r, "7bab4aea", 16184);
            if ended {
                agy_start(&r, "4872d752", 15229);
                r.apply_event(
                    AGY,
                    LifecycleEvent::SessionEnd,
                    "4872d752",
                    Some(15229),
                    None,
                    110,
                );
            }
            let applied = agy_turn(&r, "4872d752", 16184, agy_other(false), None);
            assert!(applied.accepted && applied.rotated.is_empty());
            assert_agy_active(&r, "7bab4aea", Some(16184), AgentState::Idle, 100);
            assert_agy_active(&r, "4872d752", None, AgentState::Working, 200);
        }
    }

    #[test]
    fn antigravity_fork_rotates_with_confirmed_or_unknown_presence() {
        for ownership in [Ownership::OwnedByPid, Ownership::Unknown] {
            let r = reg();
            agy_start(&r, "4872d752", 16184);
            let applied = agy_turn(&r, "7bab4aea", 16184, ownership, None);
            assert_eq!(applied.rotated, [(AGY, "4872d752".into(), false)]);
            assert_eq!(
                r.inner.lock().unwrap().ended.back().unwrap().state,
                AgentState::Ended
            );
            assert_agy_active(&r, "7bab4aea", Some(16184), AgentState::Working, 200);
        }
    }

    #[test]
    fn antigravity_resume_transfers_pid_and_subsequent_hooks_skip_inspection() {
        let r = reg();
        agy_start(&r, "8d6b04cd", 15229);
        let applied = agy_turn(&r, "8d6b04cd", 20000, Ownership::OwnedByPid, None);
        assert!(applied.accepted && applied.rotated.is_empty());
        assert_agy_active(&r, "8d6b04cd", Some(20000), AgentState::Working, 200);
        r.apply_observed_with_presence(
            AGY,
            LifecycleEvent::Activity,
            "8d6b04cd",
            Some(20000),
            None,
            210,
            None,
            None,
            |_, _| panic!("stable binding should skip inspection"),
            |_| panic!("stable binding should skip liveness check"),
        );
        assert_agy_active(&r, "8d6b04cd", Some(20000), AgentState::Working, 210);
    }

    #[test]
    fn pid_rotation_ends_previous_session() {
        // spec D7：同一 pid 新 session ⇒ 旧的判结束。
        let r = reg();
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::SessionStart,
            "old",
            Some(42),
            None,
            100,
        );
        let applied = r.apply_observed(
            AgentKind::Codex,
            LifecycleEvent::SessionStart,
            "new",
            Some(42),
            None,
            200,
            None,
        );
        assert_eq!(applied.rotated, [(AgentKind::Codex, "old".into(), false)]);
        let snap = r.snapshot();
        let arr = snap.as_array().unwrap();
        let old = arr.iter().find(|x| x["sessionId"] == "old").unwrap();
        let new = arr.iter().find(|x| x["sessionId"] == "new").unwrap();
        assert_eq!(old["state"], "ended");
        assert_eq!(new["state"], "idle");
    }

    #[test]
    fn session_end_moves_to_ended() {
        let r = reg();
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::SessionStart,
            "s1",
            Some(1),
            None,
            100,
        );
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::SessionEnd,
            "s1",
            Some(1),
            None,
            110,
        );
        let arr = r.snapshot();
        let arr = arr.as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["state"], "ended");
    }

    #[test]
    fn ttl_only_affects_pidless_records() {
        let r = reg();
        // 有 pid 的不受 TTL 影响（但本测试进程 pid 一般存活，poll 不杀它）。
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "withpid",
            Some(std::process::id()),
            None,
            1,
        );
        // 无 pid 且活动很久以前 → TTL 结束。
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "nopid",
            None,
            None,
            1,
        );
        let mut ended = Vec::new();
        let changed = r.ttl_sweep(&mut ended);
        assert_eq!(ended, vec![(AgentKind::Claude, "nopid".into(), true)]);
        assert!(changed);
        let arr = r.snapshot();
        let arr = arr.as_array().unwrap();
        let nopid = arr.iter().find(|x| x["sessionId"] == "nopid").unwrap();
        assert_eq!(nopid["state"], "ended");
        let withpid = arr.iter().find(|x| x["sessionId"] == "withpid").unwrap();
        assert_ne!(withpid["state"], "ended");
    }

    /// Resume 继承（spec agent-lifecycle-tracking 2026-07-25）：结束后同 session 事件再来 →
    /// 复活原记录并延续累计时长/起点，不产生零时长新记录与已结束孪生。
    #[test]
    fn resumed_session_inherits_active_total() {
        let r = reg();
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            "s",
            None,
            None,
            100,
        );
        // 结束：冻结 100→400 = 300s。
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::SessionEnd,
            "s",
            None,
            None,
            400,
        );
        // 事件再来（resume）：复活原记录。
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            "s",
            None,
            None,
            1000,
        );
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::TurnEnd,
            "s",
            None,
            None,
            1600,
        );
        let arr = r.snapshot();
        let arr = arr.as_array().unwrap();
        assert_eq!(arr.len(), 1, "复活而非孪生");
        assert_eq!(arr[0]["state"], "idle");
        assert_eq!(arr[0]["startedAt"], 100);
        assert_eq!(arr[0]["activeElapsedSecs"], 900); // 300 + 600
    }

    /// 「已结束孪生」并账：活动记录吸收全部孪生；纯已结束孪生合并到最新一条。
    #[test]
    fn merge_ended_twins_folds_totals() {
        let mk = |sid: &str, elapsed: u64, started: u64, ended_at: u64| AgentRecord {
            failure_retention: None,
            seq: 0,
            kind: AgentKind::Cursor,
            session_id: sid.into(),
            pid: None,
            title: None,
            explicit_title: None,
            explicit_title_baseline: None,
            cwd: None,
            transcript_path: None,
            forked_from_session_id: None,
            silent: false,
            parent_session_id: None,
            parent_kind: None,
            spawn_label: None,
            spawn_depth: None,
            supervisor_session_id: None,
            supervisor_kind: None,
            placement_label: None,
            launch_id: None,
            started_at: started,
            last_activity: ended_at,
            active_elapsed_secs: elapsed,
            active_since: None,
            state: AgentState::Ended,
            ended_at: Some(ended_at),
            terminal: None,
            current_tool: None,
            turn_steps: 0,
            turn_started_at: None,
            active_turn_id: None,
            last_turn_result: None,
            pending_turn_result: None,
            closed_turn_ids: VecDeque::new(),
        };
        let mut active = vec![AgentRecord {
            state: AgentState::Working,
            ended_at: None,
            active_elapsed_secs: 500,
            started_at: 5_000,
            ..mk("a", 0, 5_000, 0)
        }];
        let mut ended: VecDeque<AgentRecord> = VecDeque::from(vec![
            mk("a", 1_000, 1_000, 2_000),
            mk("a", 2_000, 2_500, 4_000),
            mk("b", 700, 100, 900),
            mk("b", 300, 1_000, 2_000),
        ]);
        merge_ended_twins(&mut active, &mut ended);
        // 活动记录吸收两条 a 孪生：500+1000+2000，起点取最早。
        assert_eq!(active[0].active_elapsed_secs, 3_500);
        assert_eq!(active[0].started_at, 1_000);
        // b 的两条合并为一条：时长求和、结束时刻取最新。
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0].active_elapsed_secs, 1_000);
        assert_eq!(ended[0].started_at, 100);
        assert_eq!(ended[0].ended_at, Some(2_000));
    }

    #[test]
    fn ended_capped_at_ten() {
        let r = reg();
        for i in 0..15 {
            let s = format!("s{i}");
            r.apply_event(
                AgentKind::Codex,
                LifecycleEvent::SessionStart,
                &s,
                None,
                None,
                1,
            );
            r.apply_event(
                AgentKind::Codex,
                LifecycleEvent::SessionEnd,
                &s,
                None,
                None,
                2,
            );
        }
        let arr = r.snapshot();
        let ended: Vec<_> = arr
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["state"] == "ended")
            .collect();
        assert_eq!(ended.len(), MAX_ENDED);
        // 最早的应被淘汰，保留最近 10（s5..s14）。
        assert!(ended.iter().any(|x| x["sessionId"] == "s14"));
        assert!(!ended.iter().any(|x| x["sessionId"] == "s0"));
    }

    #[test]
    fn pruning_keeps_ordinary_interjections_only_for_active_sessions() {
        let r = reg();
        let store = crate::agents::interject::InterjectStore::new();
        for (sid, event) in [
            ("working", LifecycleEvent::TurnStart),
            ("idle", LifecycleEvent::TurnEnd),
            ("ended", LifecycleEvent::SessionStart),
            ("ended", LifecycleEvent::SessionEnd),
        ] {
            r.apply_event(AgentKind::Codex, event, sid, None, None, 1);
        }
        for sid in ["working", "idle", "ended", "unknown"] {
            store.submit(sid, "ordinary", vec![]);
        }

        assert!(r.prune_interjections(&store));
        assert_eq!(store.pending_count("working"), 1);
        assert_eq!(store.pending_count("idle"), 1);
        assert_eq!(store.pending_count("ended"), 0);
        assert_eq!(store.pending_count("unknown"), 0);
        assert!(!r.prune_interjections(&store));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn idle_cli_number_survives_history_turnover_without_keeping_the_record_alive() {
        let r = reg();
        let sid = "idle-cli";
        let old = now_secs().saturating_sub(TTL_SECS + 1);
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnEnd,
            sid,
            None,
            Some("/example/project".into()),
            old,
        );
        r.inner.lock().unwrap().active[0].title = Some("Example".into());
        assert!(r.retired_codex_cli().is_empty());
        let before_expiry = r.begin_codex_check(sid).unwrap();
        let store = crate::agents::interject::InterjectStore::new();
        store.append_feishu(sid, "earlier", "owner");
        assert!(r.ttl_sweep(&mut Vec::new()));
        assert!(!r.prune_interjections(&store));
        assert_eq!(store.view_numbered_feishu(sid, "owner").1, "earlier");
        assert!(r.record_codex_check(sid, before_expiry, ThreadState::Idle, None));
        let candidates = r.retired_codex_cli();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0]["kind"], "codex");
        assert_eq!(candidates[0]["sessionId"], sid);
        assert_eq!(candidates[0]["seq"], 1);
        assert_eq!(candidates[0]["state"], "ended");
        assert_eq!(candidates[0]["title"], "Example");
        assert_eq!(candidates[0]["cwd"], "/example/project");
        assert!(r.knows_session(AgentKind::Codex, sid));
        assert_eq!(r.idle_count(), 0);
        for i in 0..MAX_ENDED {
            r.apply_event(
                AgentKind::Claude,
                LifecycleEvent::SessionEnd,
                &format!("other-{i}"),
                None,
                None,
                0,
            );
        }
        assert!(!r.knows_session(AgentKind::Codex, sid));
        assert_eq!(r.retired_codex_cli(), candidates);
        assert!(!r.prune_interjections(&store));
        assert_eq!(store.view_numbered_feishu(sid, "owner").1, "earlier");
        assert_eq!(
            r.codex_check_state(sid, before_expiry),
            Some(ThreadState::Idle)
        );
        let earlier = r.begin_codex_check(sid).unwrap();
        let newer = r.begin_codex_check(sid).unwrap();
        assert!(r.record_codex_check(sid, newer, ThreadState::Unloaded, None));
        assert!(!r.record_codex_check(sid, earlier, ThreadState::Idle, None));
        assert!(r.with_codex_work(sid, || ()).is_err());
        assert_eq!(r.working_count(), 0);
        assert_eq!(r.idle_count(), 0);
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            sid,
            None,
            None,
            0,
        );
        assert!(r.retired_codex_cli().is_empty());
        assert_eq!(r.inner.lock().unwrap().active[0].seq, 1);
        assert_eq!(r.working_count(), 1);
        let fresh = r.begin_codex_check(sid).unwrap();
        assert!(r.with_codex_work(sid, || ()).is_ok());
        assert!(!r.record_codex_check(sid, newer, ThreadState::Unloaded, None));
        assert!(r.record_codex_check(sid, fresh, ThreadState::Idle, None));
        assert_eq!(r.codex_check_state(sid, earlier), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn concurrent_active_status_preserves_only_the_same_live_codex_turn() {
        let kind = AgentKind::Codex;
        let sid = "overlap";
        for known in [true, false] {
            for status_first in [true, false] {
                let r = reg();
                if known {
                    let start = observed("t", None);
                    r.apply_observed(
                        kind,
                        LifecycleEvent::TurnStart,
                        sid,
                        None,
                        None,
                        0,
                        Some(&start),
                    );
                } else {
                    r.upsert_working(kind, sid, None, None);
                }
                let send = r.begin_codex_check(sid).unwrap();
                let status = r.begin_codex_check(sid).unwrap();
                let active =
                    || assert!(r.record_codex_check(sid, status, ThreadState::Working, None));
                if status_first {
                    active();
                }
                assert!(r.record_codex_check(sid, send, ThreadState::Working, Some("t")));
                if !status_first {
                    active();
                }
                let verified = Some((send, "t"));
                assert!(r.with_codex_native_work(sid, verified, || ()).is_ok());
                assert!(r.with_codex_interjection(sid, verified, || ()).is_ok());
                assert!(r
                    .with_codex_native_work(sid, Some((send, "other")), || ())
                    .is_err());

                let refused = r.begin_codex_check(sid).unwrap();
                assert!(r.record_codex_check(sid, refused, ThreadState::Ambiguous, None));
                assert!(r.with_codex_native_work(sid, verified, || ()).is_err());
                let later = r.begin_codex_check(sid).unwrap();
                assert!(r.record_codex_check(sid, later, ThreadState::Working, Some("t")));
                assert!(r.with_codex_interjection(sid, verified, || ()).is_err());
                assert!(r
                    .with_codex_native_work(sid, Some((later, "t")), || ())
                    .is_ok());
                let next = r.begin_codex_check(sid).unwrap();
                assert!(r.record_codex_check(sid, next, ThreadState::Working, Some("next")));
                assert!(r
                    .with_codex_native_work(sid, Some((later, "t")), || ())
                    .is_err());
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn retired_silent_cli_requires_current_native_evidence_and_never_a_hook() {
        let r = reg();
        let kind = AgentKind::Codex;
        let sid = "silent-cli";
        r.upsert_working(AgentKind::Claude, "parent", None, None);
        r.upsert_working(kind, sid, None, None);
        assert!(r.set_silent(kind, sid, true));
        assert!(r.attach_silent_parent(kind, sid, "parent", None));
        assert!(r.with_codex_work(sid, || ()).is_ok());
        assert!(r.with_codex_interjection(sid, None, || ()).is_err());
        r.apply_event(kind, LifecycleEvent::SessionEnd, sid, None, None, 0);
        let candidates = r.retired_codex_cli();
        assert_eq!(candidates[0]["silent"], true);
        assert_eq!(candidates[0]["parentSessionId"], "parent");
        assert_eq!(candidates[0]["parentKind"], "claude");
        for index in 0..MAX_ENDED {
            r.apply_event(
                AgentKind::Claude,
                LifecycleEvent::SessionEnd,
                &format!("other-{index}"),
                None,
                None,
                0,
            );
        }
        assert!(!r.knows_session(kind, sid));
        assert_eq!(r.retired_codex_cli(), candidates);
        let check = r.begin_codex_check(sid).unwrap();
        assert!(r.record_codex_check(sid, check, ThreadState::Working, Some("running")));
        let verified = Some((check, "running"));
        assert!(r.with_codex_work(sid, || ()).is_err());
        assert!(r.with_codex_native_work(sid, verified, || ()).is_ok());
        assert!(r.with_codex_interjection(sid, verified, || ()).is_err());
        assert!(r
            .with_codex_native_work(sid, Some((check, "other")), || ())
            .is_err());
        let newer = r.begin_codex_check(sid).unwrap();
        assert!(r.record_codex_check(sid, newer, ThreadState::Working, Some("running")));
        assert!(r.with_codex_native_work(sid, verified, || ()).is_err());
        assert!(r
            .with_codex_native_work(sid, Some((newer, "running")), || ())
            .is_ok());
        assert_eq!(r.retired_codex_cli(), candidates);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn closed_cli_candidates_exclude_desktop_other_agents_and_forgotten_sessions() {
        let r = reg();
        let codex = AgentKind::Codex;
        r.apply_event(
            codex,
            LifecycleEvent::SessionStart,
            "desktop",
            None,
            None,
            1,
        );
        r.set_terminal_for_test("desktop", "codex-app");
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnEnd,
            "other",
            None,
            None,
            1,
        );
        assert!(r.ttl_sweep(&mut Vec::new()));
        assert!(r.retired_codex_cli().is_empty());
        for i in 0..MAX_ENDED + 2 {
            r.apply_event(
                codex,
                LifecycleEvent::SessionEnd,
                &format!("cli-{i}"),
                None,
                None,
                0,
            );
        }
        assert_eq!(r.retired_codex_cli().len(), MAX_ENDED + 2);
        assert!(!r.knows_session(codex, "desktop"));
        assert!(!r.knows_session(AgentKind::Claude, "other"));
        r.forget_session(codex, "cli-0");
        assert!(r.upsert_working(codex, "cli-1", None, None));
        assert_eq!(r.inner.lock().unwrap().active[0].seq, 4);
        assert_eq!(r.retired_codex_cli().len(), MAX_ENDED);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn trimming_during_restore_cannot_alias_a_new_cli_number() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("agents.json");
        let ended = (0..=MAX_ENDED)
            .map(|i| AgentRecord {
                kind: AgentKind::Codex,
                state: AgentState::Ended,
                seq: i as u64 + 1,
                ..failed_record(&format!("previous-{i}"))
            })
            .collect();
        std::fs::write(
            &file,
            serde_json::to_vec(&Persisted {
                active: vec![],
                ended,
                ..Default::default()
            })
            .unwrap(),
        )
        .unwrap();
        let restored = AgentRegistry::load_file(&file, &[]);
        let candidates = restored.retired_codex_cli();
        assert_eq!(candidates.len(), MAX_ENDED);
        assert_eq!(candidates[0]["seq"], 1);
        assert_eq!(candidates[0]["sessionId"], "previous-1");
        assert!(candidates
            .iter()
            .all(|row| row.get("lastTurnResult").is_none()));
    }

    #[test]
    fn touch_activity_only_existing() {
        let r = reg();
        assert!(!r.touch_activity(AgentKind::Claude, "missing", None));
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::SessionStart,
            "s1",
            None,
            None,
            1,
        );
        assert!(r.touch_activity(AgentKind::Claude, "s1", Some(9)));
    }

    #[test]
    fn fork_parent_is_persisted_in_child_snapshot() {
        let r = reg();
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "child-session",
            None,
            None,
            1,
        );
        assert!(r.set_fork_parent("child-session", "parent-session"));
        assert!(!r.set_fork_parent("child-session", "parent-session"));
        assert!(!r.set_fork_parent("child-session", "child-session"));
        let snapshot = r.snapshot();
        assert_eq!(
            snapshot[0]["forkedFromSessionId"],
            serde_json::json!("parent-session")
        );
    }

    #[test]
    fn launch_identity_is_validated_stable_and_exposed_for_focus() {
        let r = reg();
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            "launched-session",
            Some(42),
            None,
            1,
        );
        assert!(!r.set_launch_id("launched-session", "not-a-uuid"));
        let launch_id = "123e4567-e89b-12d3-a456-426614174000";
        assert!(r.set_launch_id("launched-session", launch_id));
        assert!(!r.set_launch_id("launched-session", launch_id));
        assert!(!r.set_launch_id("launched-session", "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee"));
        assert_eq!(
            r.focus_identity("launched-session"),
            Some((AgentKind::Codex, Some(42), Some(launch_id.to_string())))
        );
        let snapshot = r.snapshot();
        assert_eq!(snapshot[0]["launchId"], serde_json::json!(launch_id));
    }

    #[test]
    fn touch_activity_by_pid_matches_existing_only() {
        // MCP 模式兜底：拿不到 session_id，按 (kind, pid) 匹配已存在 session 刷新。
        let r = reg();
        // 无记录 → 未命中。
        assert!(!r.touch_activity_by_pid(AgentKind::Codex, 4242));
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            "s1",
            Some(4242),
            None,
            1,
        );
        // 命中并刷新 last_activity。
        assert!(r.touch_activity_by_pid(AgentKind::Codex, 4242));
        // 家族不匹配 → 未命中（不跨家族污染）。
        assert!(!r.touch_activity_by_pid(AgentKind::Claude, 4242));
        // pid=0 / 不存在的 pid → 未命中。
        assert!(!r.touch_activity_by_pid(AgentKind::Codex, 0));
        assert!(!r.touch_activity_by_pid(AgentKind::Codex, 9999));
        // 只刷新、不新建 session。
        let arr = r.snapshot();
        assert_eq!(arr.as_array().unwrap().len(), 1);
    }

    #[test]
    fn seq_is_monotonic_and_exposed_in_snapshot() {
        let r = reg();
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            "s1",
            None,
            None,
            1,
        );
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "s2",
            None,
            None,
            2,
        );
        let arr = r.snapshot();
        let arr = arr.as_array().unwrap();
        let s1 = arr.iter().find(|x| x["sessionId"] == "s1").unwrap();
        let s2 = arr.iter().find(|x| x["sessionId"] == "s2").unwrap();
        assert_eq!(s1["seq"], 1);
        assert_eq!(s2["seq"], 2);
        // 结束一个再新建：编号不复用（单调）。
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::SessionEnd,
            "s1",
            None,
            None,
            3,
        );
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            "s3",
            None,
            None,
            4,
        );
        let arr = r.snapshot();
        let arr = arr.as_array().unwrap();
        let s3 = arr.iter().find(|x| x["sessionId"] == "s3").unwrap();
        assert_eq!(s3["seq"], 3);
    }

    #[test]
    fn current_tool_set_clear_and_snapshot_injection() {
        let r = reg();
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            "s1",
            None,
            None,
            1,
        );
        // set：snapshot 注入 currentTool。
        r.set_current_tool(
            AgentKind::Cursor,
            "s1",
            None,
            "Shell".into(),
            Some("cargo test".into()),
        );
        let snap = r.snapshot();
        let s1 = snap
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["sessionId"] == "s1")
            .unwrap()
            .clone();
        assert_eq!(s1["currentTool"]["name"], "Shell");
        assert_eq!(s1["currentTool"]["object"], "cargo test");
        assert!(s1["currentTool"]["at"].as_u64().is_some());
        // clear：currentTool 消失。
        r.clear_current_tool(AgentKind::Cursor, "s1");
        let snap = r.snapshot();
        let s1 = snap
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["sessionId"] == "s1")
            .unwrap()
            .clone();
        assert!(s1.get("currentTool").is_none());
    }

    #[test]
    fn turn_steps_count_and_reset() {
        let r = reg();
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            "s1",
            None,
            None,
            10,
        );
        // 两次 PreToolUse → 第 2 步；turnStartedAt 为 turn-start 时刻。
        r.set_current_tool(AgentKind::Cursor, "s1", None, "Read".into(), None);
        r.set_current_tool(AgentKind::Cursor, "s1", None, "Shell".into(), None);
        let snap = r.snapshot();
        let s1 = snap
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["sessionId"] == "s1")
            .unwrap()
            .clone();
        assert_eq!(s1["turnSteps"].as_u64(), Some(2));
        assert_eq!(s1["turnStartedAt"].as_u64(), Some(10));
        // turn-end 清零；再 turn-start 重新起算。
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::TurnEnd,
            "s1",
            None,
            None,
            20,
        );
        let snap = r.snapshot();
        let s1 = snap
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["sessionId"] == "s1")
            .unwrap()
            .clone();
        assert!(s1.get("turnSteps").is_none());
        assert!(s1.get("turnStartedAt").is_none());
        r.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            "s1",
            None,
            None,
            30,
        );
        r.set_current_tool(AgentKind::Cursor, "s1", None, "Write".into(), None);
        let snap = r.snapshot();
        let s1 = snap
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["sessionId"] == "s1")
            .unwrap()
            .clone();
        assert_eq!(s1["turnSteps"].as_u64(), Some(1));
        assert_eq!(s1["turnStartedAt"].as_u64(), Some(30));
    }

    #[test]
    fn current_tool_cleared_on_turn_end_and_not_persisted() {
        let r = reg();
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "s1",
            None,
            None,
            1,
        );
        r.set_current_tool(
            AgentKind::Claude,
            "s1",
            None,
            "Read".into(),
            Some("a.rs".into()),
        );
        // 回合结束清除。
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnEnd,
            "s1",
            None,
            None,
            2,
        );
        let snap = r.snapshot();
        let s1 = snap
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["sessionId"] == "s1")
            .unwrap()
            .clone();
        assert!(s1.get("currentTool").is_none());
        // 不落盘：Persisted 序列化不含 current_tool。
        r.set_current_tool(AgentKind::Claude, "s1", None, "Write".into(), None);
        let inner = r.inner.lock().unwrap();
        let data = Persisted {
            active: inner.active.clone(),
            ended: inner.ended.iter().cloned().collect(),
            ..Default::default()
        };
        drop(inner);
        let json = serde_json::to_string(&data).unwrap();
        assert!(!json.contains("currentTool"));
        assert!(!json.contains("current_tool"));
    }

    fn failed_record(sid: &str) -> AgentRecord {
        serde_json::from_value(serde_json::json!({
            "kind":"cursor", "sessionId":sid, "startedAt":1, "lastActivity":1,
            "state":"idle", "endedAt":null,
            "lastTurnResult":{"id":"result", "outcome":"failed", "at":1}
        }))
        .unwrap()
    }

    #[test]
    fn unhandled_failure_survives_ttl_history_eviction_and_persistence() {
        let registry = AgentRegistry::new();
        registry
            .inner
            .lock()
            .unwrap()
            .active
            .push(failed_record("failed"));
        let deadline = now_secs().saturating_mul(1000) + 86_400_000;
        registry.retain_failure(AgentKind::Cursor, "failed", "result", deadline);
        assert!(registry.ttl_sweep(&mut Vec::new()));
        let mut inner = registry.inner.lock().unwrap();
        assert_eq!(inner.ended.front().unwrap().state, AgentState::Ended);
        for i in 0..30 {
            push_ended(&mut inner, failed_record(&format!("ordinary-{i}")));
        }
        assert_eq!(inner.ended.len(), MAX_ENDED + 1);
        let saved = serde_json::to_vec(&Persisted {
            active: inner.active.clone(),
            ended: inner.ended.iter().cloned().collect(),
            ..Default::default()
        })
        .unwrap();
        let restored: Persisted = serde_json::from_slice(&saved).unwrap();
        assert!(restored
            .ended
            .iter()
            .any(|r| r.session_id == "failed" && failure_retained(r, deadline - 1)));
        assert!(!failure_retained(
            restored
                .ended
                .iter()
                .find(|r| r.session_id == "failed")
                .unwrap(),
            deadline
        ));
        drop(inner);
        registry.release_failure(AgentKind::Cursor, "failed", "result");
        assert!(!registry.knows_session(AgentKind::Cursor, "failed"));
    }

    #[test]
    fn cold_load_applies_the_card_journal_before_trimming_unpinned_history() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("agents.json");
        let mut failed = failed_record("failed-before-lease-was-written");
        failed.state = AgentState::Ended;
        let mut ended = vec![failed];
        for i in 0..25 {
            let mut newer = failed_record(&format!("newer-{i}"));
            newer.state = AgentState::Ended;
            ended.push(newer);
        }
        std::fs::write(
            &file,
            serde_json::to_vec(&Persisted {
                active: vec![],
                ended,
                ..Default::default()
            })
            .unwrap(),
        )
        .unwrap();
        let lease = (
            AgentKind::Cursor,
            "failed-before-lease-was-written".into(),
            "result".into(),
            now_secs().saturating_mul(1000) + 86_400_000,
        );
        let restored = AgentRegistry::load_file(&file, &[lease]);
        assert!(restored.knows_session(AgentKind::Cursor, "failed-before-lease-was-written"));
        assert_eq!(restored.inner.lock().unwrap().ended.len(), MAX_ENDED + 1);
        assert!(!AgentRegistry::load_file(&file, &[])
            .knows_session(AgentKind::Cursor, "failed-before-lease-was-written"));
    }

    #[test]
    fn cold_load_drops_the_draft_composers_older_versions_registered() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("agents.json");
        let real = "123e4567-e89b-12d3-a456-426614174000";
        let mut ended_draft = failed_record("empty-state-draft");
        ended_draft.state = AgentState::Ended;
        let mut ended_real = failed_record(real);
        ended_real.state = AgentState::Ended;
        std::fs::write(
            &file,
            serde_json::to_vec(&Persisted {
                active: vec![failed_record("tile-draft-1")],
                ended: vec![ended_draft, ended_real],
                ..Default::default()
            })
            .unwrap(),
        )
        .unwrap();
        let restored = AgentRegistry::load_file(&file, &[]);
        assert!(!restored.knows_session(AgentKind::Cursor, "empty-state-draft"));
        assert!(!restored.knows_session(AgentKind::Cursor, "tile-draft-1"));
        assert!(restored.knows_session(AgentKind::Cursor, real));
    }

    #[test]
    fn stale_result_or_removed_card_does_not_pin_history() {
        let registry = AgentRegistry::new();
        registry
            .inner
            .lock()
            .unwrap()
            .active
            .push(failed_record("failed"));
        let deadline = now_secs().saturating_mul(1000) + 86_400_000;
        registry.retain_failure(AgentKind::Cursor, "failed", "old", deadline);
        assert!(registry.inner.lock().unwrap().active[0]
            .failure_retention
            .is_none());
        registry.retain_failure(AgentKind::Cursor, "failed", "result", deadline);
        registry.reconcile_failure_retention(&[]);
        assert!(registry.inner.lock().unwrap().active[0]
            .failure_retention
            .is_none());
    }

    // ── Title refresh: the native session name is re-read on a TTL ──

    /// A name source the test can change, counting how often it is asked and what the registry
    /// held at that moment.
    struct FakeNames {
        name: std::cell::RefCell<Option<String>>,
        reads: std::cell::Cell<usize>,
        held: std::cell::RefCell<Vec<Option<String>>>,
    }

    impl FakeNames {
        fn new(name: Option<&str>) -> Self {
            Self {
                name: std::cell::RefCell::new(name.map(str::to_string)),
                reads: std::cell::Cell::new(0),
                held: std::cell::RefCell::new(Vec::new()),
            }
        }

        fn set(&self, name: Option<&str>) {
            *self.name.borrow_mut() = name.map(str::to_string);
        }

        fn read(&self, _: AgentKind, _: &str, held: Option<String>) -> Option<String> {
            self.reads.set(self.reads.get() + 1);
            self.held.borrow_mut().push(held);
            self.name.borrow().clone()
        }
    }

    fn start(r: &AgentRegistry, kind: AgentKind, session_id: &str) {
        r.apply_event(
            kind,
            LifecycleEvent::SessionStart,
            session_id,
            Some(111),
            None,
            100,
        );
    }

    fn secs(base: Instant, n: u64) -> Instant {
        base + Duration::from_secs(n)
    }

    #[test]
    fn a_session_made_ahead_of_its_first_hook_has_no_transcript_until_one_reports() {
        let r = reg();
        // An app created the conversation: registered under its id before any hook ran.
        r.apply_event(
            AgentKind::Antigravity,
            LifecycleEvent::TurnStart,
            "conv-1",
            None,
            Some("/work/app".into()),
            0,
        );
        assert!(!r.has_transcript(AgentKind::Antigravity, "conv-1"));
        assert!(r.set_transcript_path(AgentKind::Antigravity, "conv-1", "/t/transcript".into()));
        assert!(r.has_transcript(AgentKind::Antigravity, "conv-1"));
        // Another family's session of the same id, and an unknown one, have none.
        assert!(!r.has_transcript(AgentKind::Codex, "conv-1"));
        assert!(!r.has_transcript(AgentKind::Antigravity, "other"));
    }

    fn title_of(r: &AgentRegistry, kind: AgentKind, session_id: &str) -> Option<String> {
        r.cached_session_title(kind, session_id)
    }

    #[test]
    fn title_refresh_reads_the_native_name_again_only_after_the_ttl() {
        let r = reg();
        start(&r, AgentKind::Grok, "g1");
        let names = FakeNames::new(Some("first prompt"));
        let read = |kind, id: &str, held| names.read(kind, id, held);
        let t0 = Instant::now();
        r.refresh_titles_with(None, t0, read);
        assert_eq!(
            title_of(&r, AgentKind::Grok, "g1").as_deref(),
            Some("first prompt")
        );
        assert_eq!(names.reads.get(), 1);

        // A name the agent generated (or the user typed) later is picked up once the throttle
        // has expired, and not before.
        names.set(Some("Generated name"));
        r.refresh_titles_with(None, secs(t0, 9), read);
        assert_eq!(names.reads.get(), 1);
        assert_eq!(
            title_of(&r, AgentKind::Grok, "g1").as_deref(),
            Some("first prompt")
        );
        r.refresh_titles_with(None, secs(t0, 10), read);
        assert_eq!(names.reads.get(), 2);
        assert_eq!(
            title_of(&r, AgentKind::Grok, "g1").as_deref(),
            Some("Generated name")
        );
        // The reader is told which title the record holds.
        assert_eq!(
            names.held.borrow().as_slice(),
            [None, Some("first prompt".to_string())]
        );
    }

    #[test]
    fn title_refresh_keeps_the_held_title_when_the_read_finds_nothing() {
        let r = reg();
        start(&r, AgentKind::Claude, "c1");
        let names = FakeNames::new(Some("Held name"));
        let read = |kind, id: &str, held| names.read(kind, id, held);
        let t0 = Instant::now();
        r.refresh_titles_with(None, t0, read);
        names.set(None);
        r.refresh_titles_with(None, secs(t0, 10), read);
        assert_eq!(names.reads.get(), 2);
        assert_eq!(
            title_of(&r, AgentKind::Claude, "c1").as_deref(),
            Some("Held name")
        );
    }

    #[test]
    fn title_refresh_looks_for_a_missing_title_sooner() {
        let r = reg();
        start(&r, AgentKind::Cursor, "u1");
        let names = FakeNames::new(None);
        let read = |kind, id: &str, held| names.read(kind, id, held);
        let t0 = Instant::now();
        r.refresh_titles_with(None, t0, read);
        assert_eq!(names.reads.get(), 1);
        assert!(title_of(&r, AgentKind::Cursor, "u1").is_none());

        // An untitled session is not re-read on every snapshot either.
        r.refresh_titles_with(None, secs(t0, 2), read);
        assert_eq!(names.reads.get(), 1);
        names.set(Some("Late name"));
        r.refresh_titles_with(None, secs(t0, 3), read);
        assert_eq!(names.reads.get(), 2);
        assert_eq!(
            title_of(&r, AgentKind::Cursor, "u1").as_deref(),
            Some("Late name")
        );

        // Once it has a title the longer throttle applies.
        r.refresh_titles_with(None, secs(t0, 12), read);
        assert_eq!(names.reads.get(), 2);
        r.refresh_titles_with(None, secs(t0, 13), read);
        assert_eq!(names.reads.get(), 3);
    }

    #[test]
    fn title_refresh_covers_ended_records_and_leaves_codex_app_titles_alone() {
        let r = reg();
        start(&r, AgentKind::Claude, "done");
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::SessionEnd,
            "done",
            Some(111),
            None,
            110,
        );
        r.update_desktop("desktop", "Name from Codex App", "/repo", true);
        let names = FakeNames::new(Some("Name on disk"));
        r.refresh_titles_with(None, Instant::now(), |kind, id, held| {
            names.read(kind, id, held)
        });
        // The finished session is still on disk, so it follows renames too; the desktop bridge
        // owns the title of a Codex App session.
        assert_eq!(names.reads.get(), 1);
        assert_eq!(
            title_of(&r, AgentKind::Claude, "done").as_deref(),
            Some("Name on disk")
        );
        assert_eq!(
            title_of(&r, AgentKind::Codex, "desktop").as_deref(),
            Some("Name from Codex App")
        );
    }

    #[test]
    fn title_refresh_forgets_sessions_the_registry_dropped() {
        let r = reg();
        let names = FakeNames::new(Some("name"));
        let read = |kind, id: &str, held| names.read(kind, id, held);
        let t0 = Instant::now();
        start(&r, AgentKind::Claude, "gone");
        r.refresh_titles_with(None, t0, read);
        r.inner.lock().unwrap().active.clear();
        start(&r, AgentKind::Claude, "kept");
        r.refresh_titles_with(None, secs(t0, 1), read);
        let checked: Vec<_> = r
            .inner
            .lock()
            .unwrap()
            .title_checks
            .keys()
            .cloned()
            .collect();
        assert_eq!(checked, [(AgentKind::Claude, "kept".to_string())]);
    }

    #[test]
    fn title_refresh_reads_outside_the_lock_and_yields_to_a_newer_title() {
        let r = reg();
        start(&r, AgentKind::Cursor, "u1");
        r.refresh_titles_with(None, Instant::now(), |_, _, _| {
            // Another thread can take the registry while the files are read; what it stores
            // meanwhile (a desktop push, a new transcript path) is not overwritten.
            let mut inner = r
                .inner
                .try_lock()
                .expect("the registry lock must be free while the names are read");
            inner.active[0].title = Some("Stored meanwhile".into());
            Some("Read from disk".into())
        });
        assert_eq!(
            title_of(&r, AgentKind::Cursor, "u1").as_deref(),
            Some("Stored meanwhile")
        );
    }

    /// Writes a Pi session file whose name can be changed afterwards, registered like Pi's hook.
    fn pi_session(dir: &std::path::Path, session_id: &str) -> std::path::PathBuf {
        let path = dir.join(format!("{session_id}.jsonl"));
        let lines = [
            serde_json::json!({"type":"session","version":3,"id":session_id,"cwd":dir}),
            serde_json::json!({"type":"message","message":{"role":"user","content":[{"type":"text","text":"first prompt"}]}}),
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
        crate::agents::session_paths::register(
            AgentKind::Pi,
            session_id,
            &path.to_string_lossy(),
            Some(&dir.to_string_lossy()),
        )
        .unwrap();
        path
    }

    fn name_pi_session(path: &std::path::Path, name: &str) {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        writeln!(
            file,
            "\n{}",
            serde_json::json!({"type":"session_info","name":name})
        )
        .unwrap();
    }

    #[test]
    fn title_refresh_follows_a_renamed_session_through_the_real_reader() {
        let dir = tempfile::tempdir().unwrap();
        let sid = "registry-title-refresh-pi";
        let path = pi_session(dir.path(), sid);
        let r = reg();
        start(&r, AgentKind::Pi, sid);
        let read =
            |kind, id: &str, held| super::resolve_list_title(kind, id, held, &Default::default());
        let t0 = Instant::now();
        r.refresh_titles_with(None, t0, read);
        assert_eq!(
            title_of(&r, AgentKind::Pi, sid).as_deref(),
            Some("first prompt")
        );

        name_pi_session(&path, "Renamed Pi session");
        r.refresh_titles_with(None, secs(t0, 10), read);
        assert_eq!(
            title_of(&r, AgentKind::Pi, sid).as_deref(),
            Some("Renamed Pi session")
        );

        // Clearing the name drops it again instead of keeping the stale one.
        name_pi_session(&path, "");
        r.refresh_titles_with(None, secs(t0, 20), read);
        assert_eq!(
            title_of(&r, AgentKind::Pi, sid).as_deref(),
            Some("first prompt")
        );
    }

    #[test]
    fn watch_record_only_refreshes_the_selected_session() {
        let _env = crate::development::testkit::process_env_lock();
        let dir = tempfile::tempdir().unwrap();
        let sid = "registry-watch-pi";
        name_pi_session(&pi_session(dir.path(), sid), "Watched session");
        let r = reg();
        r.upsert_working(AgentKind::Dsh, "other", None, None);
        start(&r, AgentKind::Pi, sid);
        let record = r.watch_record(sid).unwrap();
        assert_eq!(record["title"], "Watched session");
        assert_eq!(record["lastActivity"], 100);
        assert!(record.get("forkReady").is_none());
        let inner = r.inner.lock().unwrap();
        assert_eq!(inner.title_checks.len(), 1);
        assert!(inner
            .title_checks
            .contains_key(&(AgentKind::Pi, sid.into())));
    }

    #[test]
    fn every_list_builder_resolves_the_title_of_a_new_record() {
        let dir = tempfile::tempdir().unwrap();
        let sid = "registry-title-refresh-lists";
        let path = pi_session(dir.path(), sid);
        name_pi_session(&path, "Named Pi session");
        let r = reg();
        start(&r, AgentKind::Pi, sid);
        assert_eq!(
            r.session_display(sid).map(|(title, _)| title).as_deref(),
            Some("Named Pi session")
        );

        let r = reg();
        start(&r, AgentKind::Pi, sid);
        let snap = r.snapshot();
        let entry = snap
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["sessionId"] == sid)
            .unwrap();
        assert_eq!(entry["title"], "Named Pi session");

        let r = reg();
        start(&r, AgentKind::Pi, sid);
        let tray = r.tray_agent_infos();
        assert_eq!(tray.len(), 1);
        assert_eq!(tray[0].title, "Named Pi session");
    }

    #[test]
    fn explicit_title_wins_over_native_refresh_desktop_and_transcript_reset_until_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("session-titles.json");
        super::super::session_titles::with_test_file(&store, || {
            let r = reg();
            r.update_desktop("codex-1", "Desktop Name", "/repo", true);
            assert!(r.set_explicit_title(
                AgentKind::Codex,
                "codex-1",
                Some("Explicit Task 1"),
                None,
            ));
            assert_eq!(
                title_of(&r, AgentKind::Codex, "codex-1").as_deref(),
                Some("Explicit Task 1")
            );

            // Desktop auto-title updates, transcript path updates, and native refreshes must not overwrite it.
            r.annotate_desktop("codex-1", "New Desktop Auto Name", "/repo");
            assert_eq!(
                title_of(&r, AgentKind::Codex, "codex-1").as_deref(),
                Some("Explicit Task 1")
            );
            r.set_transcript_path(AgentKind::Codex, "codex-1", "/tmp/rollout.jsonl".into());
            assert_eq!(
                title_of(&r, AgentKind::Codex, "codex-1").as_deref(),
                Some("Explicit Task 1")
            );
            let names = FakeNames::new(Some("Native Name"));
            let t0 = Instant::now();
            r.refresh_titles_with(None, t0, |kind, id, held| names.read(kind, id, held));
            assert_eq!(names.reads.get(), 0);
            assert_eq!(
                title_of(&r, AgentKind::Codex, "codex-1").as_deref(),
                Some("Explicit Task 1")
            );

            // Clearing restores refresh eligibility immediately.
            assert!(r.set_explicit_title(AgentKind::Codex, "codex-1", None, None));
            assert_eq!(title_of(&r, AgentKind::Codex, "codex-1"), None);
            r.refresh_titles_with(None, t0, |kind, id, held| names.read(kind, id, held));
            assert_eq!(names.reads.get(), 1);
            assert_eq!(
                title_of(&r, AgentKind::Codex, "codex-1").as_deref(),
                Some("Native Name")
            );
        });
    }

    #[test]
    fn manual_rename_supersedes_explicit_title_in_registry_and_desktop() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("session-titles.json");
        super::super::session_titles::with_test_file(&store, || {
            let r = reg();
            r.update_desktop("codex-d", "Auto Desktop", "/repo", true);
            super::super::session_titles::set_with_baseline(
                AgentKind::Codex,
                "codex-d",
                "Agent Task 1",
                None,
            )
            .unwrap();
            assert!(r.set_explicit_title(AgentKind::Codex, "codex-d", Some("Agent Task 1"), None));

            // Desktop push without a manual name (threads.name IS NULL) keeps explicit title.
            assert_eq!(
                r.annotate_desktop_manual("codex-d", "Async Auto Title", None, "/repo"),
                None
            );
            assert_eq!(
                title_of(&r, AgentKind::Codex, "codex-d").as_deref(),
                Some("Agent Task 1")
            );

            // Desktop push with a new manual name supersedes explicit title.
            assert_eq!(
                r.annotate_desktop_manual("codex-d", "User Renamed", Some("User Renamed"), "/repo"),
                Some("User Renamed".into())
            );
            assert_eq!(
                title_of(&r, AgentKind::Codex, "codex-d").as_deref(),
                Some("User Renamed")
            );

            // Re-applying explicit title with refreshed baseline wins again; same manual name
            // does NOT supersede, while a second manual rename DOES supersede via reconcile.
            super::super::session_titles::set_with_baseline(
                AgentKind::Codex,
                "codex-d",
                "Agent Task 2",
                Some("User Renamed"),
            )
            .unwrap();
            assert!(r.set_explicit_title(
                AgentKind::Codex,
                "codex-d",
                Some("Agent Task 2"),
                Some("User Renamed"),
            ));
            assert!(r
                .reconcile_explicit_titles_with(None, None, |_, _| Some("User Renamed".into()))
                .is_empty());
            assert_eq!(
                title_of(&r, AgentKind::Codex, "codex-d").as_deref(),
                Some("Agent Task 2")
            );

            let superseded = r.reconcile_explicit_titles_with(None, None, |_, _| {
                Some("User Second Rename".into())
            });
            assert_eq!(
                superseded,
                vec![(
                    AgentKind::Codex,
                    "codex-d".into(),
                    "User Second Rename".into()
                )]
            );
            assert_eq!(
                title_of(&r, AgentKind::Codex, "codex-d").as_deref(),
                Some("User Second Rename")
            );
            assert_eq!(
                super::super::session_titles::get_entry(AgentKind::Codex, "codex-d"),
                None
            );
        });
    }

    #[test]
    fn a_rename_by_hand_over_an_explicit_title_is_filed_in_the_title_history() {
        let dir = tempfile::tempdir().unwrap();
        let history = dir.path().join("history");
        let r = reg();
        // Before the history is watching: the App's own first name is not what is under test.
        r.update_desktop("codex-h", "Auto Desktop", "/repo", true);
        super::super::session_titles::with_test_file(&dir.path().join("titles.json"), || {
            super::super::session_titles::set_with_baseline(
                AgentKind::Codex,
                "codex-h",
                "Agent Task",
                None,
            )
            .unwrap();
            assert!(r.set_explicit_title(AgentKind::Codex, "codex-h", Some("Agent Task"), None));
            super::super::title_history::with_test_store(&history, true, || {
                // A rename in the Codex App takes the title over from the Agent's.
                assert_eq!(
                    r.annotate_desktop_manual(
                        "codex-h",
                        "Auto Desktop",
                        Some("Renamed in the app"),
                        "/repo"
                    ),
                    Some("Renamed in the app".into())
                );
                // The Agent titles the session again; a second rename is noticed on a refresh.
                super::super::session_titles::set_with_baseline(
                    AgentKind::Codex,
                    "codex-h",
                    "Agent Task 2",
                    Some("Renamed in the app"),
                )
                .unwrap();
                assert!(r.set_explicit_title(
                    AgentKind::Codex,
                    "codex-h",
                    Some("Agent Task 2"),
                    Some("Renamed in the app"),
                ));
                assert_eq!(
                    r.reconcile_explicit_titles_with(None, None, |_, _| Some(
                        "Renamed again".into()
                    ))
                    .len(),
                    1
                );
            });
        });
        let filed: Vec<_> =
            super::super::title_history::recorded_events(&history, "codex", "codex-h")
                .into_iter()
                .map(|event| (event.title, event.src, event.p))
                .collect();
        let by_hand = |title: &str| {
            (
                title.to_string(),
                super::super::title_history::TitleSource::Manual,
                Some("/repo".to_string()),
            )
        };
        assert_eq!(
            filed,
            vec![by_hand("Renamed in the app"), by_hand("Renamed again")]
        );
    }

    #[test]
    fn active_session_by_pid_matches_only_unique_active_owner() {
        let r = reg();
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::SessionStart,
            "c1",
            Some(5001),
            None,
            100,
        );
        assert_eq!(
            r.active_session_by_pid(Some(AgentKind::Claude), 5001),
            Some((AgentKind::Claude, "c1".into()))
        );
        assert_eq!(
            r.active_session_by_pid(None, 5001),
            Some((AgentKind::Claude, "c1".into()))
        );
        assert_eq!(r.active_session_by_pid(Some(AgentKind::Codex), 5001), None);
        assert_eq!(r.active_session_by_pid(None, 0), None);
        assert_eq!(r.active_session_by_pid(None, 9999), None);
    }

    #[test]
    fn cursor_molten_tool_hooks_with_session_or_retry_generation_sustain_working_and_close() {
        use super::super::result::{observation, TurnOutcome};
        let r = reg();
        let sid = "4c45aa68-df3e-46b5-916d-427475f1c037";
        let turn_a = "326186bf-12d6-4db8-8d45-473296f1599b";
        let retry_req = "cf9aa5e3-abde-4371-8790-ae196d8c0952";

        let submit = observation(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            Some(&serde_json::json!({
                "hook_event_name": "beforeSubmitPrompt",
                "conversation_id": sid,
                "generation_id": turn_a,
                "model": "claude-sonnet-5-5"
            })),
        );
        assert!(
            r.apply_observed(
                AgentKind::Cursor,
                LifecycleEvent::TurnStart,
                sid,
                None,
                None,
                100,
                Some(&submit),
            )
            .accepted
        );

        // Molten headless tool hooks carry `rootSessionId` as `generation_id`, and retried
        // window-hook streams carry a fresh `requestId`. Both must refresh activity without
        // displacing the authoritative turn ID.
        for (gen_id, pre_ts, post_ts) in [(sid, 200, 210), (retry_req, 300, 310)] {
            let pre = observation(
                AgentKind::Cursor,
                LifecycleEvent::Activity,
                Some(&serde_json::json!({
                    "hook_event_name": "preToolUse",
                    "conversation_id": sid,
                    "generation_id": gen_id,
                    "model": "headless",
                    "tool_name": "Shell"
                })),
            );
            assert!(
                r.apply_observed(
                    AgentKind::Cursor,
                    LifecycleEvent::Activity,
                    sid,
                    None,
                    None,
                    pre_ts,
                    Some(&pre),
                )
                .accepted
            );
            let post = observation(
                AgentKind::Cursor,
                LifecycleEvent::Activity,
                Some(&serde_json::json!({
                    "hook_event_name": "postToolUse",
                    "conversation_id": sid,
                    "generation_id": gen_id,
                    "model": "headless",
                    "tool_name": "Shell"
                })),
            );
            assert!(
                r.apply_observed(
                    AgentKind::Cursor,
                    LifecycleEvent::Activity,
                    sid,
                    None,
                    None,
                    post_ts,
                    Some(&post),
                )
                .accepted
            );
        }

        {
            let inner = r.inner.lock().unwrap();
            assert_eq!(inner.active.len(), 1);
            assert_eq!(inner.active[0].last_activity, 310);
            assert_eq!(inner.active[0].active_turn_id.as_deref(), Some(turn_a));
        }

        let stop = observation(
            AgentKind::Cursor,
            LifecycleEvent::TurnEnd,
            Some(&serde_json::json!({
                "hook_event_name": "stop",
                "conversation_id": sid,
                "generation_id": turn_a,
                "status": "completed"
            })),
        );
        assert!(
            r.apply_observed(
                AgentKind::Cursor,
                LifecycleEvent::TurnEnd,
                sid,
                None,
                None,
                400,
                Some(&stop),
            )
            .accepted
        );
        assert_eq!(r.idle_count(), 1);
        assert_eq!(
            r.last_turn_result(AgentKind::Cursor, sid).unwrap().outcome,
            TurnOutcome::Completed
        );

        // Late IDE preToolUse carrying the closed native turn ID is still rejected.
        let late_pre_closed = observation(
            AgentKind::Cursor,
            LifecycleEvent::Activity,
            Some(&serde_json::json!({
                "hook_event_name": "preToolUse",
                "conversation_id": sid,
                "generation_id": turn_a,
                "tool_name": "Shell"
            })),
        );
        assert!(
            !r.apply_observed(
                AgentKind::Cursor,
                LifecycleEvent::Activity,
                sid,
                None,
                None,
                405,
                Some(&late_pre_closed),
            )
            .accepted
        );

        // Late Molten postToolUse carrying rootSessionId or retry requestId is also rejected.
        for gen_id in [sid, retry_req] {
            let late_post = observation(
                AgentKind::Cursor,
                LifecycleEvent::Activity,
                Some(&serde_json::json!({
                    "hook_event_name": "postToolUse",
                    "conversation_id": sid,
                    "generation_id": gen_id,
                    "tool_name": "Shell"
                })),
            );
            assert!(
                !r.apply_observed(
                    AgentKind::Cursor,
                    LifecycleEvent::Activity,
                    sid,
                    None,
                    None,
                    410,
                    Some(&late_post),
                )
                .accepted
            );
        }
        assert_eq!(r.idle_count(), 1);
        assert_eq!(
            r.last_turn_result(AgentKind::Cursor, sid)
                .unwrap()
                .turn_id
                .as_deref(),
            Some(turn_a)
        );
    }

    #[test]
    fn cursor_anonymous_round_without_turn_start_runs_tools_and_closes_under_real_stop() {
        use super::super::result::{observation, TurnOutcome};
        let r = reg();
        let sid = "cursor-anon";
        let pre = |ts| {
            let obs = observation(
                AgentKind::Cursor,
                LifecycleEvent::Activity,
                Some(&serde_json::json!({
                    "hook_event_name": "preToolUse",
                    "conversation_id": sid,
                    "generation_id": sid,
                    "tool_name": "Shell"
                })),
            );
            r.apply_observed(
                AgentKind::Cursor,
                LifecycleEvent::Activity,
                sid,
                None,
                None,
                ts,
                Some(&obs),
            )
        };
        let post = |ts| {
            let obs = observation(
                AgentKind::Cursor,
                LifecycleEvent::Activity,
                Some(&serde_json::json!({
                    "hook_event_name": "postToolUse",
                    "conversation_id": sid,
                    "generation_id": sid,
                    "tool_name": "Shell"
                })),
            );
            r.apply_observed(
                AgentKind::Cursor,
                LifecycleEvent::Activity,
                sid,
                None,
                None,
                ts,
                Some(&obs),
            )
        };
        let stop = |turn_id: &str, status: &str, ts| {
            let obs = observation(
                AgentKind::Cursor,
                LifecycleEvent::TurnEnd,
                Some(&serde_json::json!({
                    "hook_event_name": "stop",
                    "conversation_id": sid,
                    "generation_id": turn_id,
                    "status": status
                })),
            );
            r.apply_observed(
                AgentKind::Cursor,
                LifecycleEvent::TurnEnd,
                sid,
                None,
                None,
                ts,
                Some(&obs),
            )
        };

        // Round 1 starts without beforeSubmitPrompt: pre must not poison active_turn_id.
        assert!(pre(100).accepted);
        assert!(r.inner.lock().unwrap().active[0].active_turn_id.is_none());
        assert!(post(110).accepted);
        assert!(stop("turn-a", "completed", 120).accepted);
        assert_eq!(r.idle_count(), 1);

        // Round 2 starts via anonymous pre after End(A): retires A's result so post passes,
        // while closed turn-a (even upgraded to error) cannot terminate the new working round.
        assert!(pre(200).accepted);
        assert!(r.last_turn_result(AgentKind::Cursor, sid).is_none());
        assert!(post(210).accepted);
        assert!(!stop("turn-a", "completed", 215).accepted);
        assert!(!stop("turn-a", "error", 216).accepted);
        assert_eq!(r.working_count(), 1);
        assert!(stop("turn-b", "completed", 220).accepted);
        assert_eq!(r.idle_count(), 1);
        assert_eq!(
            r.last_turn_result(AgentKind::Cursor, sid)
                .unwrap()
                .turn_id
                .as_deref(),
            Some("turn-b")
        );
        assert_eq!(
            r.last_turn_result(AgentKind::Cursor, sid).unwrap().outcome,
            TurnOutcome::Completed
        );

        // Late TurnStart binding an already-working anonymous round marks changed for persistence.
        assert!(pre(300).accepted);
        let start_c = observation(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            Some(&serde_json::json!({
                "hook_event_name": "beforeSubmitPrompt",
                "conversation_id": sid,
                "generation_id": "turn-c"
            })),
        );
        let applied = r.apply_observed(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            sid,
            None,
            None,
            305,
            Some(&start_c),
        );
        assert!(applied.accepted && applied.changed);
        assert_eq!(
            r.inner.lock().unwrap().active[0].active_turn_id.as_deref(),
            Some("turn-c")
        );
    }

    #[test]
    fn anonymous_post_never_creates_or_revives_finished_session_but_revives_timed_out_turn() {
        use super::super::result::observation;
        let r = reg();
        let make_post = |sid: &str| {
            observation(
                AgentKind::Cursor,
                LifecycleEvent::Activity,
                Some(&serde_json::json!({
                    "hook_event_name": "postToolUse",
                    "conversation_id": sid,
                    "generation_id": sid,
                    "tool_name": "Shell"
                })),
            )
        };

        // Unknown session: anonymous post must not create a record.
        assert!(
            !r.apply_observed(
                AgentKind::Cursor,
                LifecycleEvent::Activity,
                "ghost",
                None,
                None,
                100,
                Some(&make_post("ghost")),
            )
            .accepted
        );
        assert!(!r.knows_session(AgentKind::Cursor, "ghost"));

        // Finished session with no last_turn_result: anonymous post must still be rejected.
        let sid = "cursor-timed";
        let start = observation(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            Some(&serde_json::json!({
                "hook_event_name": "beforeSubmitPrompt",
                "conversation_id": sid,
                "generation_id": "turn-1"
            })),
        );
        r.apply_observed(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            sid,
            None,
            None,
            100,
            Some(&start),
        );
        r.apply_observed(
            AgentKind::Cursor,
            LifecycleEvent::TurnEnd,
            sid,
            None,
            None,
            110,
            Some(&Observation::default()),
        );
        assert!(r.last_turn_result(AgentKind::Cursor, sid).is_none());
        assert!(
            !r.apply_observed(
                AgentKind::Cursor,
                LifecycleEvent::Activity,
                sid,
                None,
                None,
                115,
                Some(&make_post(sid)),
            )
            .accepted
        );
        assert_eq!(r.idle_count(), 1);

        // Open turn demoted by working_backstop_sweep preserves active_turn_id so a long tool's
        // postToolUse revives it cleanly, and TTL expiry followed by preToolUse revives without
        // dropping the active turn ID.
        let start2 = observation(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            Some(&serde_json::json!({
                "hook_event_name": "beforeSubmitPrompt",
                "conversation_id": sid,
                "generation_id": "turn-2"
            })),
        );
        r.apply_observed(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            sid,
            None,
            None,
            120,
            Some(&start2),
        );
        r.set_current_tool(AgentKind::Cursor, sid, None, "Shell".into(), None);
        {
            let mut inner = r.inner.lock().unwrap();
            inner.active[0].last_activity = now_secs().saturating_sub(WORKING_BACKSTOP_SECS + 10);
        }
        assert!(r.working_backstop_sweep(WORKING_BACKSTOP_SECS));
        {
            let inner = r.inner.lock().unwrap();
            assert_eq!(inner.active[0].state, AgentState::Idle);
            assert!(inner.active[0].current_tool.is_none());
            assert_eq!(inner.active[0].turn_steps, 0);
            assert_eq!(inner.active[0].active_turn_id.as_deref(), Some("turn-2"));
        }
        assert!(
            r.apply_observed(
                AgentKind::Cursor,
                LifecycleEvent::Activity,
                sid,
                None,
                None,
                now_secs(),
                Some(&make_post(sid)),
            )
            .accepted
        );
        assert_eq!(r.working_count(), 1);

        // After TTL expiry, Molten preToolUse revives the ended record and keeps active_turn_id.
        {
            let mut inner = r.inner.lock().unwrap();
            inner.active[0].last_activity = now_secs().saturating_sub(TTL_SECS + 10);
        }
        assert!(r.ttl_sweep(&mut Vec::new()));
        assert_eq!(r.ended_session_ids(), vec![sid.to_string()]);
        let pre = observation(
            AgentKind::Cursor,
            LifecycleEvent::Activity,
            Some(&serde_json::json!({
                "hook_event_name": "preToolUse",
                "conversation_id": sid,
                "generation_id": sid,
                "tool_name": "Shell"
            })),
        );
        assert!(
            r.apply_observed(
                AgentKind::Cursor,
                LifecycleEvent::Activity,
                sid,
                None,
                None,
                now_secs(),
                Some(&pre),
            )
            .accepted
        );
        assert_eq!(r.working_count(), 1);
        assert!(r.ended_session_ids().is_empty());
        assert_eq!(
            r.inner.lock().unwrap().active[0].active_turn_id.as_deref(),
            Some("turn-2")
        );
    }

    #[test]
    fn pidless_lifecycle_revival_keeps_only_live_process_bindings() {
        let live = std::process::id();
        for (pid, expected_pid, terminal) in [
            (i32::MAX as u32, None, None),
            (live, Some(live), Some("iterm2")),
        ] {
            let r = reg();
            let kind = AgentKind::Codex;
            let sid = "shared-server";
            r.apply_event(
                kind,
                LifecycleEvent::SessionStart,
                sid,
                Some(pid),
                None,
                100,
            );
            r.set_terminal_for_test(sid, "iterm2");
            r.apply_event(kind, LifecycleEvent::SessionEnd, sid, Some(pid), None, 110);
            let seq = {
                let inner = r.inner.lock().unwrap();
                let ended = inner.ended.back().unwrap();
                assert_eq!(ended.pid, Some(pid));
                assert_eq!(ended.terminal.as_deref(), Some("iterm2"));
                ended.seq
            };
            r.apply_event(kind, LifecycleEvent::TurnStart, sid, None, None, 120);
            let inner = r.inner.lock().unwrap();
            let revived = &inner.active[0];
            assert_eq!(revived.seq, seq);
            assert_eq!(revived.pid, expected_pid);
            assert_eq!(revived.terminal.as_deref(), terminal);
        }
    }

    #[test]
    fn upsert_working_revives_ended_session_retires_result_and_sanitizes_pid() {
        use super::super::result::observation;
        let r = reg();
        let sid = "cursor-upsert";
        let start = observation(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            Some(&serde_json::json!({
                "hook_event_name": "beforeSubmitPrompt",
                "conversation_id": sid,
                "generation_id": "turn-1"
            })),
        );
        let end = observation(
            AgentKind::Cursor,
            LifecycleEvent::TurnEnd,
            Some(&serde_json::json!({
                "hook_event_name": "stop",
                "conversation_id": sid,
                "generation_id": "turn-1",
                "status": "completed"
            })),
        );
        r.apply_observed(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            sid,
            None,
            Some("/repo".into()),
            100,
            Some(&start),
        );
        r.apply_observed(
            AgentKind::Cursor,
            LifecycleEvent::TurnEnd,
            sid,
            None,
            None,
            160,
            Some(&end),
        );
        let original_seq = r.inner.lock().unwrap().active[0].seq;
        {
            let mut inner = r.inner.lock().unwrap();
            inner.active[0].last_activity = now_secs().saturating_sub(TTL_SECS + 10);
        }
        assert!(r.ttl_sweep(&mut Vec::new()));
        assert_eq!(r.ended_session_ids(), vec![sid.to_string()]);

        // Upsert revives the ended record in place instead of spawning a twin, and retires the
        // completed turn-1 result so turn-2's Stop is accepted cleanly.
        assert!(r.upsert_working(AgentKind::Cursor, sid, None, None));
        {
            let inner = r.inner.lock().unwrap();
            assert_eq!(inner.active.len(), 1);
            assert!(inner.ended.is_empty());
            assert_eq!(inner.active[0].seq, original_seq);
            assert_eq!(inner.active[0].active_elapsed_secs, 60);
            assert_eq!(inner.active[0].state, AgentState::Working);
            assert!(inner.active[0].last_turn_result.is_none());
        }
        let end2 = observation(
            AgentKind::Cursor,
            LifecycleEvent::TurnEnd,
            Some(&serde_json::json!({
                "hook_event_name": "stop",
                "conversation_id": sid,
                "generation_id": "turn-2",
                "status": "completed"
            })),
        );
        assert!(
            r.apply_observed(
                AgentKind::Cursor,
                LifecycleEvent::TurnEnd,
                sid,
                None,
                None,
                now_secs(),
                Some(&end2),
            )
            .accepted
        );

        // Revival without an incoming PID drops a dead or rotated PID, while preserving a shared
        // DeepSeek Harness host PID and non-process terminal identities.
        let own_pid = std::process::id();
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::SessionStart,
            "rot-old",
            Some(own_pid),
            None,
            100,
        );
        r.set_terminal_for_test("rot-old", "iterm2");
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::SessionStart,
            "rot-new",
            Some(own_pid),
            None,
            110,
        );
        assert!(r.upsert_working(AgentKind::Codex, "rot-old", None, None));
        {
            let inner = r.inner.lock().unwrap();
            let old = inner
                .active
                .iter()
                .find(|rec| rec.session_id == "rot-old")
                .unwrap();
            assert_eq!(old.pid, None);
            assert_eq!(old.terminal, None);
        }

        // Shared Dsh host PID stays intact across revival.
        r.apply_event(
            AgentKind::Dsh,
            LifecycleEvent::SessionStart,
            "dsh-a",
            Some(own_pid),
            None,
            100,
        );
        r.apply_event(
            AgentKind::Dsh,
            LifecycleEvent::SessionStart,
            "dsh-b",
            Some(own_pid),
            None,
            105,
        );
        r.apply_event(
            AgentKind::Dsh,
            LifecycleEvent::SessionEnd,
            "dsh-a",
            Some(own_pid),
            None,
            110,
        );
        assert!(r.upsert_working(AgentKind::Dsh, "dsh-a", None, None));
        {
            let inner = r.inner.lock().unwrap();
            let dsh_a = inner
                .active
                .iter()
                .find(|rec| rec.session_id == "dsh-a")
                .unwrap();
            assert_eq!(dsh_a.pid, Some(own_pid));
        }
    }

    #[test]
    fn force_idle_and_backstop_preserve_turn_identity_and_provisional_stop() {
        use super::super::result::TurnOutcome;
        let r = reg();

        // Codex Desktop force_idle clears display fields but keeps active_turn_id so the 2-second
        // refresh observing the same in-progress turn stays deduplicated.
        r.apply_observed(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            "codex-1",
            None,
            None,
            100,
            Some(&observed("t-codex", None)),
        );
        r.set_current_tool(AgentKind::Codex, "codex-1", None, "Shell".into(), None);
        assert!(r.force_idle("codex-1"));
        {
            let inner = r.inner.lock().unwrap();
            let rec = &inner.active[0];
            assert_eq!(rec.state, AgentState::Idle);
            assert!(rec.current_tool.is_none());
            assert_eq!(rec.turn_steps, 0);
            assert_eq!(rec.active_turn_id.as_deref(), Some("t-codex"));
        }
        assert!(
            !r.apply_observed(
                AgentKind::Codex,
                LifecycleEvent::TurnStart,
                "codex-1",
                None,
                None,
                102,
                Some(&observed("t-codex", None)),
            )
            .accepted
        );
        assert_eq!(r.working_count(), 0);

        // Grok provisional Stop survives working_backstop_sweep until idle_observed settles it.
        r.apply_observed(
            AgentKind::Grok,
            LifecycleEvent::TurnStart,
            "grok-1",
            None,
            None,
            100,
            Some(&observed("t-grok", None)),
        );
        let mut provisional = observed("t-grok", Some(TurnOutcome::Completed));
        provisional.provisional = true;
        r.apply_observed(
            AgentKind::Grok,
            LifecycleEvent::TurnEnd,
            "grok-1",
            None,
            None,
            101,
            Some(&provisional),
        );
        {
            let mut inner = r.inner.lock().unwrap();
            let rec = inner
                .active
                .iter_mut()
                .find(|rec| rec.session_id == "grok-1")
                .unwrap();
            rec.last_activity = now_secs().saturating_sub(WORKING_BACKSTOP_SECS + 10);
        }
        assert!(r.working_backstop_sweep(WORKING_BACKSTOP_SECS));
        let idle = super::super::result::observation(
            AgentKind::Grok,
            LifecycleEvent::TurnEnd,
            Some(&serde_json::json!({"hook_event_name": "Notification"})),
        );
        assert!(
            r.apply_observed(
                AgentKind::Grok,
                LifecycleEvent::TurnEnd,
                "grok-1",
                None,
                None,
                now_secs(),
                Some(&idle),
            )
            .accepted
        );
        let result = r.last_turn_result(AgentKind::Grok, "grok-1").unwrap();
        assert_eq!(result.outcome, TurnOutcome::Completed);
        assert_eq!(result.turn_id.as_deref(), Some("t-grok"));
    }

    #[test]
    fn claude_anonymous_pre_after_end_synthesizes_fresh_turn_id() {
        use super::super::result::observation;
        let r = reg();
        let sid = "claude-anon";
        let start = observation(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            Some(&serde_json::json!({"hook_event_name": "UserPromptSubmit"})),
        );
        let stop = observation(
            AgentKind::Claude,
            LifecycleEvent::TurnEnd,
            Some(&serde_json::json!({"hook_event_name": "Stop"})),
        );
        let pre = observation(
            AgentKind::Claude,
            LifecycleEvent::Activity,
            Some(&serde_json::json!({"hook_event_name": "PreToolUse", "tool_name": "Bash"})),
        );
        let post = observation(
            AgentKind::Claude,
            LifecycleEvent::Activity,
            Some(&serde_json::json!({"hook_event_name": "PostToolUse", "tool_name": "Bash"})),
        );
        r.apply_observed(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            sid,
            None,
            None,
            100,
            Some(&start),
        );
        r.apply_observed(
            AgentKind::Claude,
            LifecycleEvent::TurnEnd,
            sid,
            None,
            None,
            110,
            Some(&stop),
        );
        let first_turn = r
            .last_turn_result(AgentKind::Claude, sid)
            .unwrap()
            .turn_id
            .unwrap();

        assert!(
            r.apply_observed(
                AgentKind::Claude,
                LifecycleEvent::Activity,
                sid,
                None,
                None,
                200,
                Some(&pre),
            )
            .accepted
        );
        assert!(
            r.apply_observed(
                AgentKind::Claude,
                LifecycleEvent::Activity,
                sid,
                None,
                None,
                205,
                Some(&post),
            )
            .accepted
        );
        assert!(
            r.apply_observed(
                AgentKind::Claude,
                LifecycleEvent::TurnEnd,
                sid,
                None,
                None,
                210,
                Some(&stop),
            )
            .accepted
        );
        let second_turn = r
            .last_turn_result(AgentKind::Claude, sid)
            .unwrap()
            .turn_id
            .unwrap();
        assert_ne!(first_turn, second_turn);
    }
}
