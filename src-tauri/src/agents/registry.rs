//! Agent 注册表：daemon 内存维护被追踪 agent 的状态，并持久化到 `~/.askhuman/agents.json`。
//!
//! 身份模型（spec D7）：**以 `session_id` 为身份**；`pid` 仅用于存活轮询。同一 pid 出现新
//! `session_id` ⇒ 旧 session 判「已结束」、新 session 复用该 pid（一个 pid 同时至多一个活动 session）。
//!
//! 状态推导（spec D5/D8/D12）：turn-start→工作中、turn-end→空闲；进程存活轮询是权威「已结束」
//! 判据；仅当 **拿不到 pid** 时用 1 小时 TTL 兜底（任意事件 / ask 调用都刷新活动时间）。
//!
//! A shared Codex app-server is never a thread's PID. At TTL, a loaded
//! idle CLI stays registered while its server connection witnesses its lifetime.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, MutexGuard};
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
const MAX_ENDED_PER_ACTIVE_PARENT: usize = 64;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EndReason {
    Exit { abnormal: bool },
    InactivityTtl,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailureRetention {
    pub result_id: String,
    pub expires_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnedRexBlock {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    pub session_id: String,
    pub window_id: String,
    pub block_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_window_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_block_id: Option<String>,
    #[serde(default)]
    pub dedicated_window: bool,
    pub launch_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchProcessOwnership {
    pub launch_id: String,
    pub has_wrapper: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ctrl_socket_path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SupervisionSource {
    Spawn,
    Adopt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovedEndState {
    pub turn_gen: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    pub approved_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_result_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_at: Option<u64>,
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spawned_by_collab: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_open: bool,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervision_source: Option<SupervisionSource>,
    /// Short terminal placement hint for Console UI (e.g. `Rex · split`, `Terminal.app · tab`, D11).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement_label: Option<String>,
    /// Inherited UUID for a task created through AskHuman's terminal launch bridge. Windows uses
    /// it as the only stable terminal-focus identity; arbitrary lifecycle sessions leave it empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_id: Option<String>,
    #[serde(default)]
    pub process_gen: u64,
    /// Current process only. A main-session hook overrides the initial spawn preset.
    #[serde(skip)]
    session_yolo: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_ownership: Option<LaunchProcessOwnership>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owned_rex_block: Option<OwnedRexBlock>,
    pub started_at: u64,
    pub last_activity: u64,
    /// A live app-server connection only vouches for this idle registration.
    #[serde(skip)]
    pub(crate) codex_host: Option<super::codex_cli::Hosted>,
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub synthetic_turn_id: bool,
    #[serde(default)]
    pub turn_gen: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_end: Option<ApprovedEndState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_turn_result: Option<TurnResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_turn_result: Option<TurnResult>,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub closed_turn_ids: VecDeque<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_prompt_sha256: Option<String>,
}

impl AgentRecord {
    fn forkable(&self, ready: &mut impl FnMut(AgentKind) -> bool) -> bool {
        self.cwd
            .as_deref()
            .is_some_and(|cwd| std::path::Path::new(cwd).is_dir())
            && ready(self.kind)
            && super::transcript_full::transcript_mtime(self.kind, &self.session_id).is_some()
    }

    fn resolve_terminal(&mut self) {
        if self.terminal.is_none() {
            if let Some(pid) = self.pid {
                self.terminal = Some(
                    super::detect::terminal_kind(pid)
                        .unwrap_or("other")
                        .to_string(),
                );
            }
        }
    }

    fn message_record(&self) -> Value {
        let mut rec = serde_json::json!({
            "kind": self.kind, "sessionId": self.session_id, "state": self.state,
            "silent": self.silent,
            "pid": self.pid, "terminal": self.terminal, "transcriptPath": self.transcript_path,
        });
        if self.terminal.as_deref() == Some("codex-app") {
            let connected = crate::codex_desktop::shared()
                .session(&self.session_id)
                .is_some_and(|s| s.connected);
            rec["desktop"] = serde_json::json!({"connected": connected});
        }
        rec
    }

    fn new(
        kind: AgentKind,
        session_id: &str,
        pid: Option<u32>,
        cwd: Option<String>,
        seq: u64,
        now: u64,
    ) -> Self {
        let explicit_entry = crate::development::session::native_binding_allowed(kind, session_id)
            .then(|| super::session_titles::get_entry(kind, session_id))
            .flatten();
        let title = explicit_entry.as_ref().map(|e| clean_title(&e.title));
        let explicit_title_baseline = explicit_entry
            .as_ref()
            .and_then(|e| e.baseline_native_title.clone());
        let explicit_title = explicit_entry.map(|e| e.title);
        Self {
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
            spawned_by_collab: false,
            keep_open: false,
            parent_session_id: None,
            parent_kind: None,
            spawn_label: None,
            spawn_depth: None,
            supervisor_session_id: None,
            supervisor_kind: None,
            supervision_source: None,
            placement_label: None,
            launch_id: None,
            process_gen: 0,
            session_yolo: None,
            process_ownership: None,
            owned_rex_block: None,
            started_at: now,
            last_activity: now,
            codex_host: None,
            active_elapsed_secs: 0,
            active_since: None,
            state: AgentState::Idle,
            ended_at: None,
            terminal: None,
            current_tool: None,
            turn_steps: 0,
            turn_started_at: None,
            active_turn_id: None,
            synthetic_turn_id: false,
            turn_gen: 0,
            approved_end: None,
            last_turn_result: None,
            pending_turn_result: None,
            closed_turn_ids: VecDeque::new(),
            last_prompt_sha256: None,
        }
    }

    fn expired(&self, now: u64) -> bool {
        self.pid.is_none() && now.saturating_sub(self.last_activity) > TTL_SECS
    }

    fn open_turn(&mut self) {
        self.codex_host = None;
        self.turn_gen += 1;
        self.approved_end = None;
        self.last_turn_result = None;
        self.pending_turn_result = None;
    }

    fn resolve_approval(&mut self, now: u64) -> bool {
        let Some(approval) = self
            .approved_end
            .as_mut()
            .filter(|a| a.turn_gen == self.turn_gen)
        else {
            return false;
        };
        let Some(result) = &self.last_turn_result else {
            return false;
        };
        if result.outcome != super::result::TurnOutcome::Completed {
            self.approved_end = None;
        } else if approval.completed_at.is_none() {
            approval.completed_at = Some(now);
            approval.completed_result_id = Some(result.id.clone());
        } else {
            return false;
        }
        true
    }

    fn revoke_process(&mut self) {
        self.process_gen += 1;
        self.session_yolo = None;
        self.process_ownership = None;
        self.owned_rex_block = None;
        self.approved_end = None;
        self.last_prompt_sha256 = None;
    }

    fn detach(&mut self) -> Option<(AgentKind, String)> {
        self.supervision_source = None;
        self.approved_end = None;
        self.supervisor_kind
            .take()
            .zip(self.supervisor_session_id.take())
    }

    fn set_birth(
        &mut self,
        parent: Option<(AgentKind, String)>,
        spawn_label: Option<&str>,
        spawn_depth: u8,
        placement_label: Option<&str>,
    ) {
        (self.parent_kind, self.parent_session_id) = parent.unzip();
        self.spawn_label = spawn_label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(64).collect());
        self.spawn_depth = Some(spawn_depth.min(AgentRegistry::MAX_GRAPH_DEPTH as u8));
        self.placement_label = placement_label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
    }

    fn set_spawn_supervisor(&mut self, supervisor: Option<(AgentKind, String)>) {
        if self.supervisor_session_id.is_some()
            && self.supervision_source == Some(SupervisionSource::Adopt)
        {
            return;
        }
        if let Some((kind, id)) = supervisor {
            self.supervisor_kind = Some(kind);
            self.supervisor_session_id = Some(id);
            self.supervision_source = Some(SupervisionSource::Spawn);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalOwnerSnapshot {
    pub state: AgentState,
    pub active_turn_id: Option<String>,
    pub turn_gen: u64,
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
}

#[derive(Default)]
struct Inner {
    /// 活动记录（工作中 / 空闲），按 session_id 索引（保持插入顺序用 Vec 即可，量小）。
    active: Vec<AgentRecord>,
    /// Oldest first, with separate budgets for failures and active parents.
    ended: VecDeque<AgentRecord>,
    /// 下一个待分配的稳定编号（`seq`）。单调递增、不复用；`Default` 起始 0，`alloc_seq` 兜底从 1 起。
    next_seq: u64,
    /// When each session's native name was last read. Transient (never persisted): after a daemon
    /// restart every record is read again by its first snapshot.
    title_checks: HashMap<(AgentKind, String), Instant>,
}

impl Inner {
    fn trim_history(&mut self, now_ms: u64) {
        trim_ended(&self.active, &mut self.ended, now_ms);
    }

    fn finish_ended_batch(&mut self, now_ms: u64) {
        merge_ended_twins(&mut self.active, &mut self.ended);
        self.trim_history(now_ms);
    }

    fn push_ended(&mut self, record: AgentRecord) {
        self.ended.push_back(record);
        self.trim_history(now_secs().saturating_mul(1000));
    }

    fn active_record(&self, kind: AgentKind, session_id: &str) -> Option<&AgentRecord> {
        self.active
            .iter()
            .find(|r| r.kind == kind && r.session_id == session_id)
    }

    fn active_record_mut(&mut self, kind: AgentKind, session_id: &str) -> Option<&mut AgentRecord> {
        self.active
            .iter_mut()
            .find(|r| r.kind == kind && r.session_id == session_id)
    }

    fn record_mut(&mut self, kind: AgentKind, session_id: &str) -> Option<&mut AgentRecord> {
        self.active
            .iter_mut()
            .chain(&mut self.ended)
            .find(|r| r.kind == kind && r.session_id == session_id)
    }

    fn valid_parent(&self, session_id: &str, parent_kind: AgentKind, parent_id: &str) -> bool {
        if session_id.trim().is_empty() || parent_id.trim().is_empty() {
            return false;
        }
        let mut cursor = Some((parent_kind, parent_id));
        for _ in 0..AgentRegistry::MAX_GRAPH_DEPTH {
            let Some((kind, id)) = cursor else {
                return true;
            };
            if id == session_id {
                return false;
            }
            cursor = self
                .active
                .iter()
                .chain(&self.ended)
                .find(|r| r.kind == kind && r.session_id == id)
                .and_then(|r| r.parent_kind.zip(r.parent_session_id.as_deref()));
        }
        cursor.is_none()
    }

    fn check_supervisor(
        &self,
        target: &str,
        kind: AgentKind,
        supervisor: &str,
    ) -> Result<(), &'static str> {
        if target == supervisor {
            return Err("supervisionCycle");
        }
        if self.active_record(kind, supervisor).is_none() {
            return Err("supervisorNotActive");
        }
        let mut cursor = Some((kind, supervisor));
        let mut hops = 0;
        while let Some((kind, id)) = cursor {
            if id == target || hops >= AgentRegistry::MAX_GRAPH_DEPTH {
                return Err("supervisionCycle");
            }
            cursor = self
                .active_record(kind, id)
                .and_then(|r| r.supervisor_kind.zip(r.supervisor_session_id.as_deref()));
            hops += 1;
        }
        Ok(())
    }

    /// 分配一个稳定编号（从 1 起、单调、不复用）。
    fn alloc_seq(&mut self) -> u64 {
        if self.next_seq < 1 {
            self.next_seq = 1;
        }
        let s = self.next_seq;
        self.next_seq += 1;
        s
    }
}

/// Snapshot of active-session metadata needed to safely bind a pending spawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpawnCandidate {
    pub process_gen: u64,
    pub seq: u64,
    pub turn_gen: u64,
    pub already_bound: bool,
}

/// daemon 内唯一的 agent 注册表（线程安全）。
pub struct AgentRegistry {
    inner: Mutex<Inner>,
    persist_lock: Mutex<()>,
    /// PID cache: `(session_id, hint_pid)` -> resolved Agent process status.
    /// Hooks send ppid so the daemon walks the process chain once per `(session_id, hint_pid)`.
    pid_cache: Mutex<std::collections::HashMap<(String, u32), super::detect::PidResolution>>,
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
            Self::Keep(Some(pid)) if record.pid.is_none() => {
                record.codex_host = None;
                record.pid = Some(pid);
            }
            Self::Strip
                if record.pid.is_some()
                    || record.process_ownership.is_some()
                    || record.owned_rex_block.is_some() =>
            {
                record.pid = None;
                record.revoke_process();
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
    r.revoke_process();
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
            persist_lock: Mutex::new(()),
            pid_cache: Mutex::new(std::collections::HashMap::new()),
        }
    }

    /// 从 `~/.askhuman/agents.json` 还原，并对每条活动记录用 kill-0 复核存活、剔除已死（spec D18）。
    pub fn load(retention: &[(AgentKind, String, String, u64)]) -> Self {
        Self::load_file(&paths::agents_file(), retention)
    }

    fn load_file(file: &std::path::Path, retention: &[(AgentKind, String, String, u64)]) -> Self {
        let reg = Self::new();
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
                    rec.detach();
                    rec.state = AgentState::Ended;
                    rec.ended_at = Some(now);
                    inner.ended.push_back(rec);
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
            inner.ended.push_back(rec);
        }
        // 「已结束孪生」并账治愈（spec agent-lifecycle-tracking 2026-07-25）。
        inner.finish_ended_batch(now.saturating_mul(1000));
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
        reg
    }

    /// Resolve the Agent process status from `hint_pid` (hook ppid), cached per `(session_id, hint_pid)`.
    pub fn resolve_pid_status(
        &self,
        session_id: &str,
        kind: AgentKind,
        hint_pid: Option<u32>,
    ) -> super::detect::PidResolution {
        let Some(hint) = hint_pid else {
            return super::detect::PidResolution::None;
        };
        let key = (session_id.to_string(), hint);
        {
            let cache = self.pid_cache.lock().unwrap();
            if let Some(&cached) = cache.get(&key) {
                return cached;
            }
        }
        let resolved = super::detect::resolve_agent_pid(kind, hint);
        let mut cache = self.pid_cache.lock().unwrap();
        cache.insert(key, resolved);
        resolved
    }

    /// Resolve the Agent PID from `hint_pid` (hook ppid), cached by `(session_id, hint_pid)`.
    /// Resuming a session in a new process changes `hint_pid` and triggers a fresh walk.
    pub fn resolve_pid(
        &self,
        session_id: &str,
        kind: AgentKind,
        hint_pid: Option<u32>,
    ) -> Option<u32> {
        self.resolve_pid_status(session_id, kind, hint_pid).pid()
    }

    #[cfg(test)]
    pub fn cache_pid_resolution_for_test(
        &self,
        session_id: &str,
        hint_pid: u32,
        resolution: super::detect::PidResolution,
    ) {
        self.pid_cache
            .lock()
            .unwrap()
            .insert((session_id.to_string(), hint_pid), resolution);
    }

    /// 清除某 session 的所有 PID 缓存条目。
    pub fn clear_pid_cache(&self, session_id: &str) {
        let mut cache = self.pid_cache.lock().unwrap();
        cache.retain(|(sid, _), _| sid != session_id);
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
        self.apply_observed_with_presence(
            kind,
            event,
            session_id,
            pid,
            cwd,
            ts,
            observation,
            inspect_presence,
            presence_pid_alive,
        )
    }

    /// Checks whether an Antigravity process event passes ownership / split-brain validation
    /// without mutating registry state.
    pub fn allows_antigravity_event(&self, session_id: &str, pid: Option<u32>) -> bool {
        self.allows_antigravity_event_with(session_id, pid, inspect_presence, presence_pid_alive)
    }

    fn allows_antigravity_event_with(
        &self,
        session_id: &str,
        pid: Option<u32>,
        inspect_presence: impl Fn(u32, &str) -> Ownership,
        pid_alive: impl Fn(u32) -> bool,
    ) -> bool {
        self.lock_for_event(
            AgentKind::Antigravity,
            session_id,
            pid,
            inspect_presence,
            pid_alive,
        )
        .is_some()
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

        // Cursor Molten tool hooks emit `rootSessionId` (when hooks run in the daemon) or a
        // per-retry `requestId` as `generation_id`, neither of which equals the turn ID emitted by
        // `beforeSubmitPrompt` / `stop`. Treat it only as a weak hint for rejecting closed turns.
        let authoritative_turn_id =
            !(kind == AgentKind::Cursor && event == LifecycleEvent::Activity);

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
            let effective_turn_id = authoritative_turn_id
                .then_some(())
                .and(observation.turn_id.as_deref());
            let existing = inner
                .active
                .iter()
                .chain(inner.ended.iter())
                .find(|r| r.kind == kind && r.session_id == session_id);

            // An anonymous or non-authoritative post-tool event can only sustain an open turn or
            // an already-working round; it must never create a session or revive a finished one.
            if event == LifecycleEvent::Activity
                && observation.tool_finished
                && effective_turn_id.is_none()
                && existing.is_none_or(|record| {
                    record.active_turn_id.is_none() && record.state != AgentState::Working
                })
            {
                return AppliedObservation::default();
            }

            if let Some(record) = existing {
                if effective_turn_id.is_none()
                    && record.active_turn_id.is_none()
                    && record.last_turn_result.is_some()
                    && event == LifecycleEvent::TurnEnd
                    && observation.result.as_ref().is_none_or(|new| {
                        !new.outcome
                            .supersedes(record.last_turn_result.as_ref().unwrap().outcome)
                    })
                {
                    return AppliedObservation::default();
                }
                if let Some(raw_turn_id) = observation.turn_id.as_deref() {
                    let closed = record.closed_turn_ids.iter().any(|id| id == raw_turn_id);
                    if closed
                        && matches!(event, LifecycleEvent::TurnStart | LifecycleEvent::Activity)
                    {
                        return AppliedObservation::default();
                    }
                    if let Some(turn_id) = effective_turn_id {
                        if event == LifecycleEvent::TurnEnd
                            && record.active_turn_id.is_none()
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
                        if matches!(event, LifecycleEvent::Activity | LifecycleEvent::TurnEnd)
                            && record
                                .active_turn_id
                                .as_deref()
                                .is_some_and(|id| id != turn_id)
                        {
                            return AppliedObservation::default();
                        }
                        if event == LifecycleEvent::TurnStart
                            && record.active_turn_id.as_deref() == Some(turn_id)
                        {
                            return AppliedObservation::default();
                        }
                        if event == LifecycleEvent::TurnEnd && closed {
                            // Reject duplicate closed terminals even after a newer round cleared
                            // `last_turn_result`; allow only a same-turn outcome upgrade while idle.
                            let allow_upgrade = record.active_turn_id.is_none()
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
                r.revoke_process();
                r.state = AgentState::Ended;
                r.ended_at = Some(now);
                inner.ended.push_back(r);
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
                if pid.is_some() && r.pid.is_some() && r.pid != pid {
                    note(format_args!(
                        "{} watched through process {:?} instead of {:?}",
                        tag(r),
                        pid,
                        r.pid
                    ));
                    r.revoke_process();
                    clear_process_terminal(r);
                    r.pid = pid;
                    changed = true;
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
                    let seq = inner.alloc_seq();
                    inner
                        .active
                        .push(AgentRecord::new(kind, session_id, pid, cwd, seq, now));
                    inner.active.len() - 1
                };
                (idx, true)
            }
        };
        changed |= created;
        if !rotated.is_empty() && event != LifecycleEvent::SessionEnd {
            inner.trim_history(now_secs().saturating_mul(1000));
        }

        // 事件 → 状态。`changed` 决定是否持久化 + 广播：**Activity（工具心跳）在状态不变时返回
        // false**，避免长回合里每次工具调用都落盘/广播（last_activity 仍已在内存刷新，喂兜底超时；
        // 相对时间由前端 ticker + 15s 轮询广播兜底）。
        let prev = inner.active[idx].state;
        let record = &mut inner.active[idx];
        let new_local_id =
            || (!uses_native_turn_ids(kind)).then(|| uuid::Uuid::new_v4().to_string());
        match (event, observation) {
            (LifecycleEvent::TurnStart, obs) => {
                record.open_turn();
                let id = obs.and_then(|o| o.turn_id.clone()).or_else(new_local_id);
                record.synthetic_turn_id = id.is_some() && obs.is_some_and(|o| o.synthetic_turn_id);
                record.active_turn_id = id;
                changed = true;
            }
            (LifecycleEvent::Activity, obs) => {
                if obs.is_some_and(|o| o.tool_started) {
                    changed |= record.pending_turn_result.take().is_some();
                }
                if record.active_turn_id.is_none() {
                    let id = obs
                        .filter(|_| authoritative_turn_id)
                        .and_then(|o| o.turn_id.as_ref());
                    // Activity can be the first sign of a turn when its start was missed.
                    if id.is_some() || obs.is_none_or(|o| !o.tool_finished) {
                        // A working round can stay anonymous through many tool and Stop polls.
                        if prev != AgentState::Working || record.last_turn_result.is_some() {
                            record.open_turn();
                            changed = true;
                        }
                        record.synthetic_turn_id =
                            id.is_some() && obs.is_some_and(|o| o.synthetic_turn_id);
                        record.active_turn_id = id.cloned().or_else(new_local_id);
                        changed |= record.active_turn_id.is_some();
                    }
                }
            }
            (LifecycleEvent::TurnEnd, None) => {
                changed |= record.pending_turn_result.take().is_some();
                changed |= record.active_turn_id.take().is_some();
                record.synthetic_turn_id = false;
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
                        result.turn_id = observation
                            .turn_id
                            .clone()
                            .or_else(|| record.active_turn_id.clone())
                            .or_else(|| {
                                record
                                    .last_turn_result
                                    .as_ref()
                                    .and_then(|previous| previous.turn_id.clone())
                            });
                    }
                    if let Some(id) = result.turn_id.as_ref() {
                        if !record.closed_turn_ids.contains(id) {
                            record.closed_turn_ids.push_back(id.clone());
                        }
                        while record.closed_turn_ids.len() > 16 {
                            record.closed_turn_ids.pop_front();
                        }
                    }
                    changed |= record.last_turn_result.as_ref() != Some(&result);
                    record.last_turn_result = Some(result);
                }
                record.active_turn_id = None;
                record.synthetic_turn_id = false;
            }
            _ => {}
        }
        if let Some(yolo) = observation.and_then(|obs| obs.session_yolo) {
            record.session_yolo = Some(yolo);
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
                // Only a settled result can authorize closing. A provisional Stop returned above.
                changed |= inner.active[idx].resolve_approval(now);
                changed |= stop_active(&mut inner.active[idx], now);
                inner.active[idx].state = AgentState::Idle;
                inner.active[idx].current_tool = None; // 回合结束不应残留在跑工具
                inner.active[idx].turn_steps = 0;
                inner.active[idx].turn_started_at = None;
                changed |= prev != AgentState::Idle;
            }
            LifecycleEvent::SessionEnd => {
                let mut r = inner.active.remove(idx);
                r.codex_host = None;
                note(format_args!(
                    "{} ended: the agent said its session ended",
                    tag(&r)
                ));
                r.pending_turn_result = None;
                r.synthetic_turn_id = false;
                if let Some(turn_id) = r.active_turn_id.take() {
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
                inner.push_ended(r);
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
        let before = inner.active.len() + inner.ended.len();
        inner
            .active
            .retain(|record| !(record.kind == kind && record.session_id == session_id));
        inner
            .ended
            .retain(|record| !(record.kind == kind && record.session_id == session_id));
        let removed = inner.active.len() + inner.ended.len() != before;
        if removed {
            inner.trim_history(now_secs().saturating_mul(1000));
        }
        removed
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
        let now_ms = now_secs().saturating_mul(1000);
        for record in active.iter_mut().chain(ended.iter_mut()) {
            record.failure_retention = retention_for(record, pending, now_ms);
        }
        trim_ended(active, ended, now_ms);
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
        trim_ended(active, ended, now_secs().saturating_mul(1000));
    }

    /// Refresh activity without creating a new tracked session.
    pub fn touch_activity(&self, kind: AgentKind, session_id: &str, pid: Option<u32>) -> bool {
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
    pub fn set_current_tool(
        &self,
        kind: AgentKind,
        session_id: &str,
        pid: Option<u32>,
        name: String,
        object: Option<String>,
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
        if let Some(r) = inner
            .active
            .iter_mut()
            .find(|r| r.session_id == session_id && r.kind == kind)
        {
            if r.state != AgentState::Working && r.active_turn_id.is_none() {
                r.open_turn();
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
    pub fn clear_current_tool(&self, kind: AgentKind, session_id: &str) {
        if session_id.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().unwrap();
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
                r.open_turn();
            }
            let binding_changed = !revived && binding.fill_or_strip(r);
            if !revived && r.cwd.is_none() && cwd.is_some() {
                r.cwd = cwd;
            }
            revived || binding_changed || !was_working || timing_changed
        } else {
            let pid = binding.pid();
            let seq = inner.alloc_seq();
            let mut record = AgentRecord::new(kind, session_id, pid, cwd, seq, now);
            record.open_turn();
            record.state = AgentState::Working;
            start_active(&mut record, now);
            inner.active.push(record);
            true
        }
    }

    /// 进程存活轮询（spec D5）：有 pid 且已死 → 结束。返回是否有变化。
    pub fn poll_liveness(&self, ended: &mut Vec<(AgentKind, String, EndReason)>) -> bool {
        let now = now_secs();
        let mut inner = self.inner.lock().unwrap();
        let dead: Vec<AgentRecord> = drain_where(&mut inner.active, |r| {
            r.pid.map(|p| !pid_alive(p)).unwrap_or(false)
        });
        let changed = !dead.is_empty();
        for mut r in dead {
            ended.push((
                r.kind,
                r.session_id.clone(),
                EndReason::Exit {
                    abnormal: r.state == AgentState::Working,
                },
            ));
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
            inner.ended.push_back(r);
        }
        if changed {
            inner.finish_ended_batch(now.saturating_mul(1000));
        }
        changed
    }

    pub(crate) fn codex_host(&self, sid: &str) -> Option<super::codex_cli::Hosted> {
        self.inner
            .lock()
            .unwrap()
            .active_record(AgentKind::Codex, sid)?
            .codex_host
            .clone()
    }

    pub(crate) fn expiring_codex(&self, now: u64) -> Vec<AgentRecord> {
        self.inner
            .lock()
            .unwrap()
            .active
            .iter()
            .filter(|r| {
                r.kind == AgentKind::Codex
                    && r.state == AgentState::Idle
                    && r.terminal.as_deref() != Some("codex-app")
                    && r.codex_host.is_none()
                    && r.expired(now)
            })
            .cloned()
            .collect()
    }

    #[cfg(test)]
    pub fn age_for_test(&self, seconds: u64) {
        for rec in &mut self.inner.lock().unwrap().active {
            rec.last_activity = rec.last_activity.saturating_sub(seconds);
        }
    }

    #[cfg(test)]
    pub fn ttl_sweep(&self, ended: &mut Vec<(AgentKind, String, EndReason)>) -> bool {
        self.ttl_sweep_at(now_secs(), Vec::new(), ended)
    }

    pub(crate) fn ttl_sweep_at(
        &self,
        now: u64,
        hosted: Vec<(AgentRecord, super::codex_cli::Hosted)>,
        ended: &mut Vec<(AgentKind, String, EndReason)>,
    ) -> bool {
        let mut inner = self.inner.lock().unwrap();
        for (candidate, host) in hosted {
            if let Some(r) = inner.active_record_mut(AgentKind::Codex, &candidate.session_id) {
                if r.seq == candidate.seq
                    && r.turn_gen == candidate.turn_gen
                    && r.last_activity == candidate.last_activity
                    && r.state == AgentState::Idle
                    && r.expired(now)
                {
                    r.codex_host = Some(host);
                }
            }
        }
        let before = inner.ended.len();
        let expired: Vec<AgentRecord> = drain_where(&mut inner.active, |r| {
            r.expired(now) && !r.codex_host.as_ref().is_some_and(|host| host.live())
        });
        let changed = !expired.is_empty();
        for mut r in expired {
            r.codex_host = None;
            ended.push((r.kind, r.session_id.clone(), EndReason::InactivityTtl));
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
            inner.ended.push_back(r);
        }
        if changed {
            inner.finish_ended_batch(now.saturating_mul(1000));
        } else {
            inner.trim_history(now.saturating_mul(1000));
        }
        changed || before != inner.ended.len()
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
            active_turn_id: rec.active_turn_id.clone(),
            turn_gen: rec.turn_gen,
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

    pub fn active_record(&self, kind: AgentKind, session_id: &str) -> Option<AgentRecord> {
        self.inner
            .lock()
            .unwrap()
            .active_record(kind, session_id)
            .cloned()
    }

    pub(crate) fn ended_wrapper_launch_id(
        &self,
        kind: AgentKind,
        session_id: &str,
    ) -> Option<String> {
        self.inner
            .lock()
            .unwrap()
            .ended
            .iter()
            .find(|r| r.kind == kind && r.session_id == session_id)?
            .process_ownership
            .as_ref()
            .filter(|owner| owner.has_wrapper)
            .map(|owner| owner.launch_id.clone())
    }

    pub fn process_gen_of(&self, kind: AgentKind, session_id: &str) -> Option<u64> {
        self.inner
            .lock()
            .unwrap()
            .active_record(kind, session_id)
            .map(|r| r.process_gen)
    }

    /// Next monotonic sequence number that will be assigned to a newly created session record.
    pub fn next_seq(&self) -> u64 {
        self.inner.lock().unwrap().next_seq.max(1)
    }

    /// Read active-session fields needed for pending-spawn matching and binding.
    pub fn spawn_candidate(&self, kind: AgentKind, session_id: &str) -> Option<SpawnCandidate> {
        let inner = self.inner.lock().unwrap();
        let rec = inner.active_record(kind, session_id)?;
        Some(SpawnCandidate {
            process_gen: rec.process_gen,
            seq: rec.seq,
            turn_gen: rec.turn_gen,
            already_bound: rec.spawned_by_collab || rec.launch_id.is_some(),
        })
    }

    pub fn owned_rex_blocks_in_window(
        &self,
        server: Option<&str>,
        session_id: &str,
        window_id: &str,
    ) -> Vec<(AgentKind, String, OwnedRexBlock)> {
        self.inner
            .lock()
            .unwrap()
            .active
            .iter()
            .filter_map(|rec| {
                let block = rec.owned_rex_block.as_ref()?;
                (block.server.as_deref() == server
                    && block.session_id == session_id
                    && block.window_id == window_id)
                    .then(|| (rec.kind, rec.session_id.clone(), block.clone()))
            })
            .collect()
    }

    pub fn approve_end(
        &self,
        kind: AgentKind,
        session_id: &str,
        now: u64,
        expected: Option<(u64, u64)>,
    ) -> Option<ApprovedEndState> {
        let mut inner = self.inner.lock().unwrap();
        let rec = inner.active_record_mut(kind, session_id)?;
        if expected.is_some_and(|gens| gens != (rec.process_gen, rec.turn_gen)) {
            return None;
        }
        let approval = ApprovedEndState {
            turn_gen: rec.turn_gen,
            turn_id: rec.active_turn_id.clone(),
            approved_at: now,
            completed_at: None,
            completed_result_id: None,
            due_at: None,
        };
        rec.approved_end = Some(approval.clone());
        Some(approval)
    }

    /// An approval can arrive just after the same turn settled.
    pub(crate) fn resolve_idle_approval(&self, kind: AgentKind, id: &str) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(rec) = inner.active_record_mut(kind, id) {
            if let Some(result) = rec
                .last_turn_result
                .as_ref()
                .filter(|_| rec.state == AgentState::Idle)
            {
                rec.resolve_approval(result.at / 1000);
            }
        }
    }

    pub fn clear_approved_end(&self, kind: AgentKind, session_id: &str) -> bool {
        self.inner
            .lock()
            .unwrap()
            .record_mut(kind, session_id)
            .and_then(|rec| rec.approved_end.take())
            .is_some()
    }

    pub fn is_approved_end(&self, kind: AgentKind, session_id: &str) -> bool {
        // Exit handling reads approval after the session has moved to history.
        let inner = self.inner.lock().unwrap();
        inner
            .active
            .iter()
            .chain(&inner.ended)
            .find(|r| r.kind == kind && r.session_id == session_id)
            .is_some_and(|rec| {
                rec.approved_end
                    .as_ref()
                    .is_some_and(|a| a.turn_gen == rec.turn_gen)
            })
    }

    pub fn set_auto_close_due_at(
        &self,
        kind: AgentKind,
        session_id: &str,
        expected_process_gen: u64,
        due_at: Option<u64>,
    ) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let Some(rec) = inner
            .active_record_mut(kind, session_id)
            .filter(|rec| rec.process_gen == expected_process_gen)
        else {
            return false;
        };
        let Some(approval) = rec.approved_end.as_mut() else {
            return false;
        };
        if due_at.is_some()
            && (approval.turn_gen != rec.turn_gen || approval.completed_at.is_none())
        {
            return false;
        }
        std::mem::replace(&mut approval.due_at, due_at) != due_at
    }

    pub fn static_auto_close_eligible(rec: &AgentRecord, enabled: bool, grace_secs: u64) -> bool {
        enabled
            && grace_secs > 0
            && rec.spawned_by_collab
            && !rec.silent
            && !rec.keep_open
            && rec.supervision_source == Some(SupervisionSource::Spawn)
            && rec.supervisor_session_id.is_some()
            && rec.kind != AgentKind::Dsh
            && rec
                .process_ownership
                .as_ref()
                .is_some_and(|o| o.has_wrapper && o.ctrl_socket_path.is_some())
            && rec.owned_rex_block.is_some()
    }

    pub fn arm_due_at_if_eligible(
        &self,
        kind: AgentKind,
        session_id: &str,
        enabled: bool,
        grace_secs: u64,
        now: u64,
    ) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let Some(rec) = inner
            .active_record_mut(kind, session_id)
            .filter(|r| Self::static_auto_close_eligible(r, enabled, grace_secs))
        else {
            return false;
        };
        let Some(approval) = rec.approved_end.as_mut().filter(|a| {
            a.turn_gen == rec.turn_gen && a.completed_at.is_some() && a.due_at.is_none()
        }) else {
            return false;
        };
        approval.due_at = Some(now.saturating_add(grace_secs));
        true
    }

    pub fn reconcile_auto_close_schedules(
        &self,
        enabled: bool,
        grace_secs: u64,
        was_disabled: bool,
        now: u64,
    ) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let Inner { active, ended, .. } = &mut *inner;
        let mut changed = false;
        for rec in active.iter_mut().chain(ended) {
            let eligible = rec.state != AgentState::Ended
                && Self::static_auto_close_eligible(rec, enabled, grace_secs);
            let Some(approval) = rec.approved_end.as_mut() else {
                continue;
            };
            let due_at = approval
                .completed_at
                .filter(|_| eligible && approval.turn_gen == rec.turn_gen)
                .map(|completed| {
                    let due = completed.saturating_add(grace_secs);
                    if was_disabled {
                        due.max(now.saturating_add(grace_secs.min(60)))
                    } else {
                        due
                    }
                });
            changed |= std::mem::replace(&mut approval.due_at, due_at) != due_at;
        }
        changed
    }

    pub fn has_pending_auto_close_deadline(&self, enabled: bool, grace_secs: u64) -> bool {
        self.inner.lock().unwrap().active.iter().any(|rec| {
            Self::static_auto_close_eligible(rec, enabled, grace_secs)
                && rec
                    .approved_end
                    .as_ref()
                    .is_some_and(|a| a.due_at.is_some())
        })
    }

    pub fn due_auto_close_candidates(
        &self,
        enabled: bool,
        grace_secs: u64,
        now: u64,
    ) -> Vec<AgentRecord> {
        let mut due: Vec<_> = self
            .inner
            .lock()
            .unwrap()
            .active
            .iter()
            .filter(|rec| {
                Self::static_auto_close_eligible(rec, enabled, grace_secs)
                    && rec
                        .approved_end
                        .as_ref()
                        .and_then(|a| a.due_at)
                        .is_some_and(|at| at <= now)
            })
            .cloned()
            .collect();
        due.sort_by_key(|rec| rec.approved_end.as_ref().and_then(|a| a.due_at));
        due
    }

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

    pub fn set_last_prompt_sha256(&self, kind: AgentKind, session_id: &str, sha: &str) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let Some(record) = inner
            .active
            .iter_mut()
            .find(|r| r.kind == kind && r.session_id == session_id)
        else {
            return false;
        };
        if record.last_prompt_sha256.as_deref() == Some(sha) {
            return false;
        }
        record.last_prompt_sha256 = Some(sha.to_string());
        true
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
        let mut inner = self.inner.lock().unwrap();
        if !inner.valid_parent(session_id, parent_kind, parent_session_id) {
            return false;
        }
        let Some(record) = inner.record_mut(kind, session_id) else {
            return false;
        };
        if record.parent_session_id.is_some() {
            return false;
        }
        record.set_birth(
            Some((parent_kind, parent_session_id.to_string())),
            spawn_label,
            spawn_depth,
            placement_label,
        );
        record.set_spawn_supervisor(
            supervisor
                .filter(|(_, id)| *id != session_id)
                .map(|(kind, id)| (kind, id.to_string())),
        );
        true
    }

    /// Bind the launch only to the process observed by the spawn hook. The parent may
    /// already have exited, or the person may have assigned a different supervisor.
    #[allow(clippy::too_many_arguments)]
    pub fn bind_collab_spawn(
        &self,
        kind: AgentKind,
        session_id: &str,
        expected_process_gen: Option<u64>,
        parent: Option<(AgentKind, String)>,
        spawn_label: Option<String>,
        spawn_depth: u8,
        supervisor: Option<(AgentKind, String)>,
        placement_label: Option<String>,
        terminal: Option<String>,
        keep_open: bool,
        permission: super::collab::SpawnPermission,
        process_ownership: Option<LaunchProcessOwnership>,
        owned_rex_block: Option<OwnedRexBlock>,
    ) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if parent
            .as_ref()
            .is_some_and(|(kind, id)| !inner.valid_parent(session_id, *kind, id))
        {
            return false;
        }
        let supervisor =
            supervisor.filter(|(kind, id)| inner.check_supervisor(session_id, *kind, id).is_ok());
        let Some(rec) = inner.active_record_mut(kind, session_id) else {
            return false;
        };
        if expected_process_gen.is_some_and(|g| rec.process_gen != g) {
            return false;
        }
        if rec.parent_session_id.is_none() && !rec.spawned_by_collab {
            rec.set_birth(
                parent,
                spawn_label.as_deref(),
                spawn_depth,
                placement_label.as_deref(),
            );
        }
        rec.spawned_by_collab = true;
        rec.keep_open = keep_open;
        // The first hook can report a newer mode before terminal placement completes.
        rec.session_yolo
            .get_or_insert(permission == super::collab::SpawnPermission::Yolo);
        rec.process_ownership = process_ownership;
        rec.owned_rex_block = owned_rex_block;
        if rec.terminal.is_none() {
            rec.terminal = terminal.or_else(|| rec.owned_rex_block.as_ref().map(|_| "rex".into()));
        }
        rec.set_spawn_supervisor(supervisor);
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

    /// Dynamic supervision also belongs to an inactive, resumable conversation.
    pub fn supervisor_of(&self, kind: AgentKind, session_id: &str) -> Option<(AgentKind, String)> {
        let inner = self.inner.lock().unwrap();
        let rec = inner
            .active
            .iter()
            .chain(&inner.ended)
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
        let mut inner = self.inner.lock().unwrap();
        inner.check_supervisor(target_session_id, supervisor_kind, supervisor_session_id)?;
        let rec = inner
            .active_record_mut(target_kind, target_session_id)
            .ok_or("sessionNotFound")?;
        if rec.supervisor_kind == Some(supervisor_kind)
            && rec.supervisor_session_id.as_deref() == Some(supervisor_session_id)
            && rec.supervision_source == Some(SupervisionSource::Adopt)
            && rec.approved_end.is_none()
        {
            return Ok(false);
        }
        rec.supervisor_kind = Some(supervisor_kind);
        rec.supervisor_session_id = Some(supervisor_session_id.to_string());
        rec.supervision_source = Some(SupervisionSource::Adopt);
        rec.approved_end = None;
        Ok(true)
    }

    /// Clear dynamic supervision on a session, returning previous supervisor if present (D3).
    pub fn clear_supervisor(
        &self,
        target_kind: AgentKind,
        target_session_id: &str,
    ) -> Option<(AgentKind, String)> {
        self.inner
            .lock()
            .unwrap()
            .record_mut(target_kind, target_session_id)?
            .detach()
    }

    pub fn compare_and_detach(
        &self,
        kind: AgentKind,
        session_id: &str,
        expected_supervisor: &str,
        expected_source: SupervisionSource,
        expected_process_gen: u64,
    ) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let Some(rec) = inner.active_record_mut(kind, session_id) else {
            return false;
        };
        if rec.supervisor_session_id.as_deref() != Some(expected_supervisor)
            || rec.supervision_source != Some(expected_source)
            || rec.process_gen != expected_process_gen
        {
            return false;
        }
        rec.detach();
        true
    }

    /// Clear supervision pointers referencing an ended supervisor and return affected children.
    #[cfg(test)]
    pub fn detach_children_of_supervisor(
        &self,
        supervisor_session_id: &str,
    ) -> Vec<(AgentKind, String)> {
        self.detach_children_except(supervisor_session_id, &[])
    }

    pub fn detach_children_except(
        &self,
        supervisor_id: &str,
        skip: &[(AgentKind, String)],
    ) -> Vec<(AgentKind, String)> {
        let mut inner = self.inner.lock().unwrap();
        let mut detached = Vec::new();
        let Inner { active, ended, .. } = &mut *inner;
        for rec in active.iter_mut().chain(ended) {
            if rec.supervisor_session_id.as_deref() == Some(supervisor_id)
                && !skip
                    .iter()
                    .any(|(kind, id)| *kind == rec.kind && *id == rec.session_id)
            {
                rec.detach();
                detached.push((rec.kind, rec.session_id.clone()));
            }
        }
        detached
    }

    pub fn active_children_supervised_by(&self, supervisor_id: &str) -> Vec<AgentRecord> {
        self.inner
            .lock()
            .unwrap()
            .active
            .iter()
            .filter(|rec| rec.supervisor_session_id.as_deref() == Some(supervisor_id))
            .cloned()
            .collect()
    }

    /// Report orphaned children for the same selective detach policy used on a live parent exit.
    pub fn reconcile_dead_supervisors(&self) -> Vec<(AgentKind, String, String)> {
        let inner = self.inner.lock().unwrap();
        inner
            .active
            .iter()
            .chain(&inner.ended)
            .filter_map(|rec| {
                let id = rec.supervisor_session_id.as_ref()?;
                let live = inner.active.iter().any(|parent| {
                    parent.session_id == *id
                        && rec.supervisor_kind.is_none_or(|kind| parent.kind == kind)
                });
                (!live).then(|| (rec.kind, rec.session_id.clone(), id.clone()))
            })
            .collect()
    }

    /// Bind an inherited AskHuman launch UUID to a lifecycle session. Invalid values are ignored;
    /// callers may invoke this on every hook event so daemon restarts can recover the association.
    /// A one-shot launch UUID may belong to at most one session.
    pub fn set_launch_id(&self, session_id: &str, launch_id: &str) -> bool {
        let Ok(id) = uuid::Uuid::parse_str(launch_id) else {
            return false;
        };
        let id = id.hyphenated().to_string();
        let mut inner = self.inner.lock().unwrap();
        let Inner { active, ended, .. } = &mut *inner;
        if active.iter().chain(ended.iter()).any(|record| {
            record.session_id != session_id && record.launch_id.as_deref() == Some(id.as_str())
        }) {
            return false;
        }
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
            record.terminal.get_or_insert_with(|| {
                crate::integrations::terminal_focus::windows_terminal_kind().to_string()
            });
        }
        true
    }

    /// Return the bound launch UUID for a session (active or ended).
    pub fn launch_id_of(&self, session_id: &str) -> Option<String> {
        let inner = self.inner.lock().unwrap();
        inner
            .active
            .iter()
            .chain(inner.ended.iter())
            .find(|record| record.session_id == session_id)
            .and_then(|record| record.launch_id.clone())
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

    /// Called after collaboration authentication has bound the caller to this active session.
    pub(crate) fn session_yolo(&self, kind: AgentKind, session_id: &str) -> bool {
        let pid = {
            let inner = self.inner.lock().unwrap();
            let Some(record) = inner.active_record(kind, session_id) else {
                return false;
            };
            if let Some(yolo) = record.session_yolo {
                return yolo;
            }
            record.pid
        };
        pid.is_some_and(|pid| super::detect::cli_yolo(kind, pid))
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

    /// Look up one message target without refreshing titles or probing fork support.
    pub(crate) fn message_record(&self, kind: Option<AgentKind>, sid: &str) -> Option<Value> {
        let mut inner = self.inner.lock().unwrap();
        let Inner { active, ended, .. } = &mut *inner;
        let record = active
            .iter_mut()
            .chain(ended)
            .find(|r| r.session_id == sid && kind.is_none_or(|kind| r.kind == kind))?;
        if record.state != AgentState::Ended {
            record.resolve_terminal();
        }
        let record = record.clone();
        drop(inner);
        Some(record.message_record())
    }

    /// Pair each active summary with the inputs needed by AgentMessenger.
    pub fn tray_agent_entries(&self) -> Vec<(crate::ipc::TrayAgentInfo, serde_json::Value)> {
        // Refresh titles once for both views.
        self.refresh_titles(None);
        let mut inner = self.inner.lock().unwrap();
        // 终端类型惰性补齐（与 snapshot 同口径）：终端决定「聚焦终端」显隐。
        for r in inner.active.iter_mut() {
            r.resolve_terminal();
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
        let mut ready = crate::integrations::agent_launch::fork_probe();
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
                        Some("apple-terminal") | Some("iterm2") => r.pid.is_some(),
                        Some("rex") => {
                            r.pid.is_some()
                                || (r.owned_rex_block.is_some() && r.launch_id.is_some())
                        }
                        Some("windows-terminal") => r.launch_id.is_some(),
                        _ => false,
                    },
                    forkable: r.forkable(&mut ready),
                    pid: r.pid,
                    launch_id: r.launch_id.clone(),
                    // Filled in by the daemon from the away engine.
                    mode: None,
                };
                (info, r.message_record())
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

    pub fn snapshot(&self) -> Value {
        let mut ready = crate::integrations::agent_launch::fork_probe();
        self.snapshot_with_forks(|r| {
            Some(
                r.terminal.as_deref() != Some("codex-app")
                    && r.state != AgentState::Ended
                    && r.forkable(&mut ready),
            )
        })
    }

    /// The phone's AgentView has no fork action. Skip even the per-session transcript lookup.
    pub(crate) fn snapshot_without_forks(&self) -> Value {
        self.snapshot_with_forks(|_| None)
    }

    /// Lightweight read-only clone of active and retained ended records without terminal or fork probes.
    pub fn records_snapshot(&self) -> Vec<AgentRecord> {
        let inner = self.inner.lock().unwrap();
        inner
            .active
            .iter()
            .chain(inner.ended.iter())
            .filter(|r| crate::development::session::native_binding_allowed(r.kind, &r.session_id))
            .cloned()
            .collect()
    }

    /// Read persisted records from `agents.json` without mutating state or starting the daemon.
    pub fn read_persisted_records() -> Vec<AgentRecord> {
        Self::read_persisted_records_from(&paths::agents_file())
    }

    pub(crate) fn read_persisted_records_from(file: &std::path::Path) -> Vec<AgentRecord> {
        let Ok(text) = std::fs::read_to_string(file) else {
            return Vec::new();
        };
        let Ok(parsed) = serde_json::from_str::<Persisted>(&text) else {
            return Vec::new();
        };
        parsed
            .active
            .into_iter()
            .chain(parsed.ended)
            .filter(|r| {
                !r.kind.is_draft_session(&r.session_id)
                    && crate::development::session::native_binding_allowed(r.kind, &r.session_id)
            })
            .collect()
    }

    fn snapshot_with_forks(&self, mut fork: impl FnMut(&AgentRecord) -> Option<bool>) -> Value {
        // 标题按 TTL 重读原生名：改名、或 agent 稍后才生成的名字都会在下一次快照里出现；
        // ended 记录的会话文件依然在盘上，同样处理。
        self.refresh_titles(None);
        let mut inner = self.inner.lock().unwrap();
        for r in inner.active.iter_mut() {
            // 惰性识别终端类型（活动记录、有 pid 时）；找不到记 "other"，避免每次快照重算。
            r.resolve_terminal();
        }
        let mut list: Vec<AgentRecord> = inner.active.clone();
        for r in inner.ended.iter() {
            list.push(r.clone());
        }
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
                    // Keep wrapper control paths and Rex ownership local to the daemon.
                    obj.remove("processOwnership");
                    obj.remove("ownedRexBlock");
                    obj.insert("spawnedByCollab".into(), Value::Bool(r.spawned_by_collab));
                    obj.insert("keepOpen".into(), Value::Bool(r.keep_open));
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
                    if let Some(ready) = fork(r) {
                        obj.insert("forkReady".into(), Value::Bool(ready));
                    }
                }
                v
            })
            .collect();
        Value::Array(arr)
    }

    pub fn persist(&self) {
        if let Err(error) = self.persist_checked() {
            note(format_args!("cannot persist agents.json: {error}"));
        }
    }

    pub fn persist_checked(&self) -> Result<(), String> {
        self.persist_with(|json| {
            crate::integrations::hook_edit::atomic_write(&paths::agents_file(), json)
        })
    }

    fn persist_with(&self, write: impl FnOnce(&[u8]) -> anyhow::Result<()>) -> Result<(), String> {
        // Take the snapshot in writer order so an older image cannot overwrite a newer one.
        let _writer = self.persist_lock.lock().unwrap();
        let data = {
            let inner = self.inner.lock().unwrap();
            Persisted {
                active: inner.active.clone(),
                ended: inner.ended.iter().cloned().collect(),
            }
        };
        let json = serde_json::to_vec_pretty(&data).map_err(|err| err.to_string())?;
        write(&json).map_err(|err| err.to_string())
    }
}

impl Default for AgentRegistry {
    fn default() -> Self {
        Self::new()
    }
}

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

fn trim_ended(active: &[AgentRecord], ended: &mut VecDeque<AgentRecord>, now_ms: u64) {
    ended.make_contiguous().sort_by_key(|r| r.ended_at);
    if ended.len() <= MAX_ENDED {
        return;
    }

    let roots: HashSet<_> = active
        .iter()
        .map(|r| (r.kind, r.session_id.as_str()))
        .collect();
    let mut by_id = HashMap::new();
    let mut keep = vec![false; ended.len()];
    let mut failures = 0;
    for (index, rec) in ended.iter().enumerate().rev() {
        if failure_retained(rec, now_ms) {
            failures += 1;
            if failures > 256 {
                continue;
            }
            keep[index] = true;
        }
        by_id.insert((rec.kind, rec.session_id.as_str()), index);
    }

    // Admit a descendant and its entire missing path together. Otherwise the next
    // trim would classify it as ordinary history after losing a connecting parent.
    let mut per_root = HashMap::new();
    let mut ordinary = 0;
    let mut path = Vec::with_capacity(AgentRegistry::MAX_GRAPH_DEPTH);
    for (index, rec) in ended.iter().enumerate().rev() {
        if keep[index] || failure_retained(rec, now_ms) {
            continue;
        }
        path.clear();
        let mut current = index;
        let mut root = None;
        for _ in 0..AgentRegistry::MAX_GRAPH_DEPTH {
            if !keep[current] {
                path.push(current);
            }
            let node = &ended[current];
            // An adopted conversation may have no birth parent in this tree.
            if let Some(supervisor) = node
                .supervisor_kind
                .zip(node.supervisor_session_id.as_deref())
                .filter(|sup| roots.contains(sup))
            {
                root = Some(supervisor);
                break;
            }
            let Some(parent) = node.parent_kind.zip(node.parent_session_id.as_deref()) else {
                break;
            };
            if roots.contains(&parent) {
                root = Some(parent);
                break;
            }
            let Some(&next) = by_id.get(&parent) else {
                break;
            };
            current = next;
        }
        if let Some(root) = root {
            let count = per_root.entry(root).or_insert(0);
            if *count + path.len() <= MAX_ENDED_PER_ACTIVE_PARENT {
                *count += path.len();
                for &ancestor in &path {
                    keep[ancestor] = true;
                }
            }
        } else if ordinary < MAX_ENDED {
            ordinary += 1;
            keep[index] = true;
        }
    }
    let mut keep = keep.into_iter();
    ended.retain(|_| keep.next().unwrap());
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

    fn bind_spawn(r: &AgentRegistry, kind: AgentKind, sid: &str, generation: u64) -> bool {
        let parent = (AgentKind::Claude, "parent".to_owned());
        r.bind_collab_spawn(
            kind,
            sid,
            Some(generation),
            Some(parent.clone()),
            Some("worker".into()),
            1,
            Some(parent),
            Some("split".into()),
            Some("rex".into()),
            false,
            crate::agents::collab::SpawnPermission::AgentDefault,
            Some(LaunchProcessOwnership {
                launch_id: "launch".into(),
                has_wrapper: true,
                ctrl_socket_path: Some("wrapper.sock".into()),
            }),
            Some(OwnedRexBlock {
                server: None,
                session_id: "rex".into(),
                window_id: "window".into(),
                block_id: sid.into(),
                parent_window_id: Some("window".into()),
                parent_block_id: Some("main".into()),
                dedicated_window: false,
                launch_id: "launch".into(),
            }),
        )
    }

    fn approved_child(kind: AgentKind) -> AgentRegistry {
        let r = reg();
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::SessionStart,
            "parent",
            None,
            None,
            90,
        );
        r.apply_observed(
            kind,
            LifecycleEvent::TurnStart,
            "s",
            None,
            None,
            100,
            Some(&observed("t", None)),
        );
        assert!(bind_spawn(&r, kind, "s", 0));
        let approval = r.approve_end(kind, "s", 101, None).unwrap();
        assert_eq!(approval.turn_gen, 1);
        assert_eq!(approval.turn_id.as_deref(), Some("t"));
        assert_eq!(approval.approved_at, 101);
        r
    }

    #[test]
    fn anonymous_activity_preserves_approval_until_an_actual_turn_boundary() {
        use LifecycleEvent::*;
        let kind = AgentKind::Codex;
        let r = reg();
        assert!(r.upsert_working(kind, "s", None, None));
        let first = r.approve_end(kind, "s", 101, None).unwrap();
        assert_eq!(first.turn_gen, 1);
        assert!(first.turn_id.is_none());
        for tool_finished in [false, true] {
            let poll = Observation {
                tool_finished,
                ..Observation::default()
            };
            let applied = r.apply_observed(kind, Activity, "s", None, None, 102, Some(&poll));
            assert!(applied.accepted && !applied.changed);
        }
        r.set_current_tool(kind, "s", None, "Read".into(), None);
        assert!(!r.upsert_working(kind, "s", None, None));
        assert_eq!(
            r.active_record(kind, "s").unwrap().approved_end,
            Some(first)
        );
        assert!(r.apply_event(kind, TurnStart, "s", None, None, 103));
        assert!(!r.is_approved_end(kind, "s"));
        assert_eq!(r.approve_end(kind, "s", 104, None).unwrap().turn_gen, 2);
        for use_tool in [true, false] {
            r.apply_event(kind, TurnEnd, "s", None, None, 105);
            let before = r.approve_end(kind, "s", 106, None).unwrap();
            if use_tool {
                r.set_current_tool(kind, "s", None, "Read".into(), None);
            } else {
                assert!(r.upsert_working(kind, "s", None, None));
            }
            let rec = r.active_record(kind, "s").unwrap();
            assert_eq!(rec.turn_gen, before.turn_gen + 1);
            assert!(rec.approved_end.is_none());
        }
    }

    #[test]
    fn inferred_idle_and_non_completed_results_cannot_arm_approval() {
        use super::super::result::TurnOutcome::*;
        let kind = AgentKind::Codex;
        for outcome in [Failed, Incomplete, Interrupted, Unknown] {
            let r = approved_child(kind);
            if outcome == Failed {
                assert!(r.force_idle("s"));
            } else {
                assert!(r.working_backstop_sweep(WORKING_BACKSTOP_SECS));
            }
            let approval = r.active_record(kind, "s").unwrap().approved_end.unwrap();
            assert_eq!((approval.completed_at, approval.due_at), (None, None));
            assert!(!r.arm_due_at_if_eligible(kind, "s", true, 30, 110));
            assert!(!r.reconcile_auto_close_schedules(true, 30, false, 110));
            let result = observed("t", Some(outcome));
            assert!(
                r.apply_observed(
                    kind,
                    LifecycleEvent::TurnEnd,
                    "s",
                    None,
                    None,
                    120,
                    Some(&result)
                )
                .accepted
            );
            assert!(!r.is_approved_end(kind, "s"));
            assert!(!r.arm_due_at_if_eligible(kind, "s", true, 30, 120));
            assert!(!r.has_pending_auto_close_deadline(true, 30));
        }
    }

    #[test]
    fn enriched_completion_preserves_the_deadline_but_outcome_upgrade_revokes_it() {
        use super::super::result::TurnOutcome;
        let kind = AgentKind::Codex;
        let r = approved_child(kind);
        let apply = |obs: &Observation, ts| {
            assert!(
                r.apply_observed(
                    kind,
                    LifecycleEvent::TurnEnd,
                    "s",
                    None,
                    None,
                    ts,
                    Some(obs)
                )
                .accepted
            );
        };
        let mut completed = observed("t", Some(TurnOutcome::Completed));
        apply(&completed, 110);
        assert!(r.arm_due_at_if_eligible(kind, "s", true, 30, 110));
        let before = r.active_record(kind, "s").unwrap().approved_end.unwrap();
        assert_eq!((before.completed_at, before.due_at), (Some(110), Some(140)));
        assert_eq!(
            before.completed_result_id,
            Some(r.last_turn_result(kind, "s").unwrap().id)
        );
        completed.result.as_mut().unwrap().notify = Some(true);
        apply(&completed, 115);
        assert!(!r.arm_due_at_if_eligible(kind, "s", true, 30, 115));
        assert_eq!(
            r.active_record(kind, "s").unwrap().approved_end,
            Some(before)
        );
        apply(&observed("t", Some(TurnOutcome::Interrupted)), 120);
        assert!(!r.is_approved_end(kind, "s"));
        assert!(!r.has_pending_auto_close_deadline(true, 30));
    }

    #[test]
    fn scheduling_recomputes_from_completion_and_excludes_degraded_wrappers() {
        use super::super::result::TurnOutcome;
        let kind = AgentKind::Codex;
        let r = approved_child(kind);
        let completed = observed("t", Some(TurnOutcome::Completed));
        r.apply_observed(
            kind,
            LifecycleEvent::TurnEnd,
            "s",
            None,
            None,
            120,
            Some(&completed),
        );
        let approval = || r.active_record(kind, "s").unwrap().approved_end.unwrap();
        assert!(!r.arm_due_at_if_eligible(kind, "s", false, 30, 120));
        assert!(!r.arm_due_at_if_eligible(kind, "s", true, 0, 120));
        assert!(r.reconcile_auto_close_schedules(true, 30, false, 125));
        assert_eq!(approval().due_at, Some(150));
        assert!(r.has_pending_auto_close_deadline(true, 30));
        assert!(!r.has_pending_auto_close_deadline(false, 30));
        assert!(!r.has_pending_auto_close_deadline(true, 0));
        assert!(r.reconcile_auto_close_schedules(false, 30, false, 130));
        assert_eq!(approval().due_at, None);
        assert!(r.reconcile_auto_close_schedules(true, 600, true, 1000));
        assert_eq!(approval().due_at, Some(1060));
        assert!(r.reconcile_auto_close_schedules(true, 0, false, 1010));
        assert_eq!(approval().due_at, None);
        assert!(r.reconcile_auto_close_schedules(true, 15, true, 1020));
        assert_eq!(approval().due_at, Some(1035));
        assert!(!r.set_auto_close_due_at(kind, "s", 1, Some(1200)));
        assert_eq!(approval().due_at, Some(1035));
        r.inner
            .lock()
            .unwrap()
            .active_record_mut(kind, "s")
            .unwrap()
            .process_ownership
            .as_mut()
            .unwrap()
            .ctrl_socket_path = None;
        assert!(!r.has_pending_auto_close_deadline(true, 15));
        assert!(r.due_auto_close_candidates(true, 15, 2000).is_empty());
        assert!(r.reconcile_auto_close_schedules(true, 15, false, 1100));
        assert!(!r.arm_due_at_if_eligible(kind, "s", true, 15, 1100));
        assert_eq!(
            (approval().completed_at, approval().due_at),
            (Some(120), None)
        );
    }

    #[test]
    fn only_due_active_children_are_returned_in_deadline_order() {
        use super::super::result::TurnOutcome;
        let kind = AgentKind::Codex;
        let r = reg();
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::SessionStart,
            "parent",
            None,
            None,
            90,
        );
        for (sid, due) in [
            ("last", 150),
            ("first", 130),
            ("later", 200),
            ("cleared", 120),
        ] {
            r.apply_event(kind, LifecycleEvent::TurnStart, sid, None, None, 100);
            assert!(bind_spawn(&r, kind, sid, 0));
            r.approve_end(kind, sid, 101, None).unwrap();
            let end = observed("t", Some(TurnOutcome::Completed));
            r.apply_observed(
                kind,
                LifecycleEvent::TurnEnd,
                sid,
                None,
                None,
                110,
                Some(&end),
            );
            assert!(r.set_auto_close_due_at(kind, sid, 0, Some(due)));
        }
        assert!(r.clear_approved_end(kind, "cleared"));
        assert!(!r.clear_approved_end(kind, "cleared"));
        let due = r.due_auto_close_candidates(true, 30, 150);
        assert_eq!(
            due.iter()
                .map(|r| r.session_id.as_str())
                .collect::<Vec<_>>(),
            ["first", "last"]
        );
        assert!(r.due_auto_close_candidates(false, 30, 150).is_empty());
        r.apply_event(kind, LifecycleEvent::SessionEnd, "first", None, None, 140);
        assert!(r.is_approved_end(kind, "first"));
        assert!(r.due_auto_close_candidates(true, 30, 140).is_empty());
    }

    #[test]
    fn snapshot_exposes_spawn_and_approval_but_only_persistence_carries_wrapper_paths() {
        let kind = AgentKind::Codex;
        let r = approved_child(kind);
        let snapshot = r.snapshot();
        let child = &snapshot[1];
        assert_eq!(child["spawnedByCollab"], true);
        assert_eq!(child["keepOpen"], false);
        assert_eq!(child["supervisionSource"], "spawn");
        assert_eq!(child["processGen"], 0);
        assert_eq!(child["approvedEnd"]["turnId"], "t");
        assert!(child.get("processOwnership").is_none());
        assert!(child.get("ownedRexBlock").is_none());
        let rec = r.active_record(kind, "s").unwrap();
        let restored: AgentRecord =
            serde_json::from_value(serde_json::to_value(&rec).unwrap()).unwrap();
        assert_eq!(restored.process_ownership, rec.process_ownership);
        assert_eq!(restored.owned_rex_block, rec.owned_rex_block);
        assert_eq!(restored.approved_end, rec.approved_end);
        assert_eq!(
            r.owned_rex_blocks_in_window(None, "rex", "window"),
            [(kind, "s".into(), rec.owned_rex_block.unwrap())]
        );
        assert!(r
            .owned_rex_blocks_in_window(Some("other"), "rex", "window")
            .is_empty());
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
        let previous = r.approve_end(kind, "s", 100, None).unwrap();
        apply(Activity, serde_json::json!({"invocationNum": 2}));
        assert!(!r.is_approved_end(kind, "s"));
        assert_eq!(
            r.active_record(kind, "s").unwrap().turn_gen,
            previous.turn_gen + 1
        );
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
        assert!(!r.active_record(kind, "child").unwrap().spawned_by_collab);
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
        let r = approved_child(AgentKind::Grok);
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
        assert!(r.is_approved_end(AgentKind::Grok, "s"));
        assert!(!r.arm_due_at_if_eligible(AgentKind::Grok, "s", true, 30, 101));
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
        let approval = r
            .active_record(AgentKind::Grok, "s")
            .unwrap()
            .approved_end
            .unwrap();
        assert_eq!(approval.completed_at, Some(160));
        assert!(r.arm_due_at_if_eligible(AgentKind::Grok, "s", true, 30, 160));
        assert_eq!(r.idle_count(), 2);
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
        assert_eq!((rec.process_gen, rec.turn_gen), (0, 0));
        assert!(!rec.spawned_by_collab && !rec.keep_open);
        assert!(rec.supervision_source.is_none() && rec.approved_end.is_none());
        assert!(rec.process_ownership.is_none() && rec.owned_rex_block.is_none());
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
    fn revival_strip_rebind_and_rotation_revoke_launch_authority() {
        use LifecycleEvent::*;
        let assert_revoked = |rec: &AgentRecord| {
            assert_eq!(rec.process_gen, 1);
            assert!(rec.process_ownership.is_none() && rec.owned_rex_block.is_none());
            assert!(rec.approved_end.is_none());
            assert!(rec.spawned_by_collab);
            assert_eq!(rec.parent_session_id.as_deref(), Some("parent"));
        };
        let kind = AgentKind::Codex;
        let r = approved_child(kind);
        r.apply_event(kind, SessionEnd, "s", None, None, 105);
        assert!(!bind_spawn(&r, kind, "s", 0));
        assert!(r.is_approved_end(kind, "s"));
        r.apply_event(kind, SessionStart, "s", None, None, 110);
        assert_revoked(&r.active_record(kind, "s").unwrap());
        assert!(!bind_spawn(&r, kind, "s", 0));
        assert!(r
            .owned_rex_blocks_in_window(None, "rex", "window")
            .is_empty());

        for has_pid in [true, false] {
            let r = approved_child(AGY);
            if has_pid {
                agy_start(&r, "s", 111);
            }
            assert_eq!(r.process_gen_of(AGY, "s"), Some(0));
            let stripped = r.apply_observed_with_presence(
                AGY,
                SessionStart,
                "s",
                Some(222),
                None,
                110,
                None,
                |_, _| agy_other(false),
                |_| false,
            );
            assert!(stripped.changed);
            let rec = r.active_record(AGY, "s").unwrap();
            assert_eq!(rec.pid, None);
            assert_revoked(&rec);
        }

        let r = approved_child(kind);
        for _ in 0..2 {
            r.apply_event(kind, SessionStart, "s", Some(111), None, 105);
            assert!(r.is_approved_end(kind, "s"));
            assert_eq!(r.process_gen_of(kind, "s"), Some(0));
        }
        assert!(r.apply_event(kind, SessionStart, "s", Some(222), None, 110));
        assert_revoked(&r.active_record(kind, "s").unwrap());

        let r = approved_child(kind);
        r.apply_event(kind, SessionStart, "s", Some(111), None, 105);
        r.apply_event(kind, SessionStart, "other", Some(111), None, 110);
        assert_revoked(r.inner.lock().unwrap().ended.back().unwrap());
    }

    #[test]
    fn late_spawn_binding_checks_generation_supervisor_liveness_and_adoption() {
        let r = reg();
        let kind = AgentKind::Codex;
        let parent = AgentKind::Claude;
        assert!(!bind_spawn(&r, kind, "missing", 0));
        r.apply_event(
            kind,
            LifecycleEvent::SessionStart,
            "s",
            Some(111),
            None,
            100,
        );
        let generation = r.process_gen_of(kind, "s").unwrap();
        r.apply_event(
            kind,
            LifecycleEvent::SessionStart,
            "s",
            Some(222),
            None,
            105,
        );
        assert!(!bind_spawn(&r, kind, "s", generation));
        let rec = r.active_record(kind, "s").unwrap();
        assert!(rec.process_ownership.is_none() && rec.owned_rex_block.is_none());

        r.apply_event(
            parent,
            LifecycleEvent::SessionStart,
            "parent",
            None,
            None,
            110,
        );
        r.apply_event(
            parent,
            LifecycleEvent::SessionEnd,
            "parent",
            None,
            None,
            115,
        );
        assert!(bind_spawn(&r, kind, "s", rec.process_gen));
        let orphan = r.active_record(kind, "s").unwrap();
        assert_eq!(orphan.parent_session_id.as_deref(), Some("parent"));
        assert_eq!(orphan.supervision_source, None);
        assert!(r.supervisor_of(kind, "s").is_none());

        r.apply_event(
            parent,
            LifecycleEvent::SessionStart,
            "parent",
            None,
            None,
            120,
        );
        r.apply_event(
            parent,
            LifecycleEvent::SessionStart,
            "adopter",
            None,
            None,
            120,
        );
        r.apply_event(
            kind,
            LifecycleEvent::SessionStart,
            "adopted",
            None,
            None,
            120,
        );
        assert_eq!(
            r.set_supervisor(kind, "adopted", parent, "adopter"),
            Ok(true)
        );
        assert!(bind_spawn(&r, kind, "adopted", 0));
        let rec = r.active_record(kind, "adopted").unwrap();
        assert_eq!(rec.parent_session_id.as_deref(), Some("parent"));
        assert_eq!(rec.supervisor_session_id.as_deref(), Some("adopter"));
        assert_eq!(rec.supervision_source, Some(SupervisionSource::Adopt));
        assert!(!AgentRegistry::static_auto_close_eligible(&rec, true, 30));
    }

    #[test]
    fn detach_requires_the_observed_supervisor_source_and_process() {
        let kind = AgentKind::Codex;
        let r = approved_child(kind);
        let detach = || r.compare_and_detach(kind, "s", "parent", SupervisionSource::Spawn, 0);
        assert!(!r.compare_and_detach(kind, "s", "other", SupervisionSource::Spawn, 0));
        assert!(!r.compare_and_detach(kind, "s", "parent", SupervisionSource::Adopt, 0));
        assert!(r.is_approved_end(kind, "s"));
        assert!(detach());
        assert!(!detach());
        let rec = r.active_record(kind, "s").unwrap();
        assert!(rec.approved_end.is_none() && rec.supervision_source.is_none());
        assert!(rec.supervisor_kind.is_none() && rec.supervisor_session_id.is_none());

        let r = approved_child(kind);
        let parent = AgentKind::Claude;
        r.apply_event(
            parent,
            LifecycleEvent::SessionStart,
            "other",
            None,
            None,
            110,
        );
        assert_eq!(r.set_supervisor(kind, "s", parent, "other"), Ok(true));
        assert!(!r.is_approved_end(kind, "s"));
        assert!(!r.compare_and_detach(kind, "s", "parent", SupervisionSource::Spawn, 0));
        assert_eq!(r.supervisor_of(kind, "s"), Some((parent, "other".into())));
        r.approve_end(kind, "s", 111, None).unwrap();
        assert_eq!(
            r.clear_supervisor(kind, "s"),
            Some((parent, "other".into()))
        );
        assert!(!r.is_approved_end(kind, "s"));
        assert_eq!(r.active_record(kind, "s").unwrap().supervision_source, None);

        let r = approved_child(kind);
        for pid in [111, 222] {
            r.apply_event(
                kind,
                LifecycleEvent::SessionStart,
                "s",
                Some(pid),
                None,
                110,
            );
        }
        assert!(!r.compare_and_detach(kind, "s", "parent", SupervisionSource::Spawn, 0));
        assert!(r.compare_and_detach(kind, "s", "parent", SupervisionSource::Spawn, 1));
    }

    #[test]
    fn parent_exit_can_preserve_a_scheduled_child_for_startup_reconciliation() {
        let kind = AgentKind::Codex;
        let r = approved_child(kind);
        r.apply_event(kind, LifecycleEvent::SessionStart, "other", None, None, 100);
        assert!(bind_spawn(&r, kind, "other", 0));
        assert_eq!(r.active_children_supervised_by("parent").len(), 2);
        assert!(r.reconcile_dead_supervisors().is_empty());
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::SessionEnd,
            "parent",
            None,
            None,
            120,
        );
        assert_eq!(
            r.detach_children_except("parent", &[(kind, "s".into())]),
            [(kind, "other".into())]
        );
        assert_eq!(
            r.reconcile_dead_supervisors(),
            [(kind, "s".into(), "parent".into())]
        );
        assert!(r.is_approved_end(kind, "s"));
        assert_eq!(
            r.detach_children_of_supervisor("parent"),
            [(kind, "s".into())]
        );
        assert!(!r.is_approved_end(kind, "s"));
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
        assert_eq!(
            ended,
            vec![(AgentKind::Claude, "nopid".into(), EndReason::InactivityTtl)]
        );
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
            spawned_by_collab: false,
            keep_open: false,
            parent_session_id: None,
            parent_kind: None,
            spawn_label: None,
            spawn_depth: None,
            supervisor_session_id: None,
            supervisor_kind: None,
            supervision_source: None,
            placement_label: None,
            launch_id: None,
            process_gen: 0,
            session_yolo: None,
            process_ownership: None,
            owned_rex_block: None,
            started_at: started,
            last_activity: ended_at,
            codex_host: None,
            active_elapsed_secs: elapsed,
            active_since: None,
            state: AgentState::Ended,
            ended_at: Some(ended_at),
            terminal: None,
            current_tool: None,
            turn_steps: 0,
            turn_started_at: None,
            active_turn_id: None,
            synthetic_turn_id: false,
            turn_gen: 0,
            approved_end: None,
            last_turn_result: None,
            pending_turn_result: None,
            closed_turn_ids: VecDeque::new(),
            last_prompt_sha256: None,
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

        // A one-shot launch UUID already owned by one session cannot be stamped onto another.
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            "later-session",
            None,
            None,
            2,
        );
        assert!(!r.set_launch_id("later-session", launch_id));
        assert_eq!(
            r.focus_identity("later-session"),
            Some((AgentKind::Codex, None, None))
        );
    }

    #[test]
    fn pidless_collab_spawn_records_terminal_and_focusable_honestly() {
        let r = reg();
        r.apply_event(
            AgentKind::Claude,
            LifecycleEvent::SessionStart,
            "parent",
            None,
            None,
            1,
        );
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            "rex-child",
            None,
            None,
            2,
        );
        r.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            "term-child",
            None,
            None,
            3,
        );
        let rex_launch = "33333333-3333-4333-8333-333333333333";
        let term_launch = "44444444-4444-4444-8444-444444444444";
        assert!(r.bind_collab_spawn(
            AgentKind::Codex,
            "rex-child",
            Some(0),
            Some((AgentKind::Claude, "parent".into())),
            Some("rex".into()),
            1,
            Some((AgentKind::Claude, "parent".into())),
            Some("Rex · split".into()),
            Some("rex".into()),
            false,
            crate::agents::collab::SpawnPermission::AgentDefault,
            None,
            Some(OwnedRexBlock {
                server: None,
                session_id: "rex".into(),
                window_id: "win".into(),
                block_id: "blk".into(),
                parent_window_id: Some("win".into()),
                parent_block_id: Some("master".into()),
                dedicated_window: false,
                launch_id: rex_launch.into(),
            }),
        ));
        assert!(r.set_launch_id("rex-child", rex_launch));

        assert!(r.bind_collab_spawn(
            AgentKind::Codex,
            "term-child",
            Some(0),
            Some((AgentKind::Claude, "parent".into())),
            Some("term".into()),
            1,
            Some((AgentKind::Claude, "parent".into())),
            Some("Terminal.app · tab".into()),
            Some("apple-terminal".into()),
            false,
            crate::agents::collab::SpawnPermission::AgentDefault,
            None,
            None,
        ));
        assert!(r.set_launch_id("term-child", term_launch));

        let rex_rec = r.active_record(AgentKind::Codex, "rex-child").unwrap();
        assert_eq!(rex_rec.terminal.as_deref(), Some("rex"));
        let term_rec = r.active_record(AgentKind::Codex, "term-child").unwrap();
        assert_eq!(term_rec.terminal.as_deref(), Some("apple-terminal"));

        let tray = r.tray_agent_infos();
        let rex_tray = tray.iter().find(|i| i.session_id == "rex-child").unwrap();
        let term_tray = tray.iter().find(|i| i.session_id == "term-child").unwrap();
        assert!(rex_tray.focusable);
        assert!(!term_tray.focusable);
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

    fn history_child(sid: &str, parent: AgentKind, id: &str, at: u64) -> AgentRecord {
        let mut rec = failed_record(sid);
        rec.parent_kind = Some(parent);
        rec.parent_session_id = Some(id.into());
        rec.last_activity = at;
        rec.state = AgentState::Ended;
        rec.ended_at = Some(at);
        rec
    }

    #[test]
    fn restore_reserves_connecting_ancestors_per_active_identity_across_reloads() {
        use AgentKind::{Claude, Codex, Cursor, Pi};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("agents.json");
        let mut data = Persisted::default();
        for kind in [Claude, Codex] {
            let mut root = failed_record("root");
            root.kind = kind;
            data.active.push(root);
        }
        // Newest leaves arrive first. The oldest record is their only link to the live root.
        for i in (0..70).rev() {
            data.ended.push(history_child(
                &format!("leaf-{i}"),
                Cursor,
                "bridge",
                100 + i,
            ));
            data.ended.push(history_child(
                &format!("direct-{i}"),
                Codex,
                "root",
                200 + i,
            ));
        }
        for i in 0..15 {
            data.ended
                .push(history_child(&format!("ordinary-{i}"), Pi, "root", 300 + i));
        }
        data.ended.push(history_child("pinned", Claude, "root", 2));
        data.ended.push(history_child("bridge", Claude, "root", 1));
        std::fs::write(&file, serde_json::to_vec(&data).unwrap()).unwrap();
        let lease = (Cursor, "pinned".to_owned(), "result".to_owned(), u64::MAX);
        let mut r = AgentRegistry::load_file(&file, &[lease]);
        let total = 2 * MAX_ENDED_PER_ACTIVE_PARENT + MAX_ENDED;
        assert_eq!(r.ended_session_ids().len(), total + 1);
        assert!(r.knows_session(Cursor, "pinned"));
        r.release_failure(Cursor, "pinned", "result");
        assert!(!r.knows_session(Cursor, "pinned"));
        let expected = r.ended_session_ids();
        assert_eq!(expected.len(), total);
        for id in ["bridge", "leaf-7", "direct-6", "ordinary-5"] {
            assert!(r.knows_session(Cursor, id), "{id}");
        }
        for id in ["leaf-6", "direct-5", "ordinary-4"] {
            assert!(!r.knows_session(Cursor, id), "{id}");
        }
        for _ in 0..3 {
            r.persist_with(|json| crate::integrations::hook_edit::atomic_write(&file, json))
                .unwrap();
            r = AgentRegistry::load_file(&file, &[]);
            assert_eq!(r.ended_session_ids(), expected);
            let inner = r.inner.lock().unwrap();
            assert!(inner.ended.iter().map(|rec| rec.ended_at).is_sorted());
        }
        r.apply_event(Claude, LifecycleEvent::SessionEnd, "root", None, None, 400);
        assert_eq!(
            r.inner.lock().unwrap().ended.len(),
            MAX_ENDED_PER_ACTIVE_PARENT + MAX_ENDED
        );
        r.apply_event(Codex, LifecycleEvent::SessionEnd, "root", None, None, 401);
        assert_eq!(r.inner.lock().unwrap().ended.len(), MAX_ENDED);
        assert!(!r.knows_session(Cursor, "bridge"));
    }

    #[cfg(unix)]
    #[test]
    fn issue45_review_cold_start_detaches_dead_pid_with_live_supervisor() {
        use AgentKind::{Claude, Codex};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("agents.json");
        let r = reg();
        let child = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        let pid = child.id();
        child.wait_with_output().unwrap();
        r.upsert_working(Claude, "lead", Some(std::process::id()), None);
        r.upsert_working(Codex, "dead", Some(pid), None);
        r.set_supervisor(Codex, "dead", Claude, "lead").unwrap();
        r.persist_with(|json| crate::integrations::hook_edit::atomic_write(&file, json))
            .unwrap();

        let restored = AgentRegistry::load_file(&file, &[]);
        assert!(restored.has_active_session(Claude, "lead"));
        assert!(restored.knows_session(Codex, "dead"));
        assert!(!restored.has_active_session(Codex, "dead"));
        assert_eq!(restored.supervisor_of(Codex, "dead"), None);
        restored.upsert_working(Codex, "dead", None, None);
        assert_eq!(
            restored
                .active_record(Codex, "dead")
                .unwrap()
                .supervision_source,
            None
        );
    }

    #[test]
    fn issue45_adoptions_share_the_active_supervisors_bounded_history_budget() {
        let root = failed_record("supervisor");
        let mut ended = VecDeque::new();
        for i in 0..=MAX_ENDED_PER_ACTIVE_PARENT {
            let mut rec = history_child(
                &format!("adopted-{i}"),
                AgentKind::Claude,
                "previous",
                i as u64,
            );
            rec.kind = AgentKind::Codex;
            rec.supervisor_kind = Some(root.kind);
            rec.supervisor_session_id = Some(root.session_id.clone());
            rec.supervision_source = Some(SupervisionSource::Adopt);
            ended.push_back(rec);
        }
        for i in 0..12 {
            ended.push_back(history_child(
                &format!("other-{i}"),
                AgentKind::Claude,
                "unrelated",
                100 + i,
            ));
        }
        trim_ended(&[root], &mut ended, 0);
        assert_eq!(ended.len(), MAX_ENDED_PER_ACTIVE_PARENT + MAX_ENDED);
        assert_eq!(ended[0].session_id, "adopted-1");
        trim_ended(&[], &mut ended, 0);
        assert_eq!(ended.len(), MAX_ENDED);
    }

    #[test]
    fn batch_sweeps_wait_for_the_last_connecting_parent_before_trimming() {
        for by_pid in [true, false] {
            let r = reg();
            {
                let mut inner = r.inner.lock().unwrap();
                let mut root = failed_record("root");
                root.last_activity = now_secs();
                inner.active.push(root);
                for i in 0..20 {
                    inner.active.push(history_child(
                        &format!("leaf-{i}"),
                        AgentKind::Cursor,
                        "bridge",
                        1,
                    ));
                }
                inner
                    .active
                    .push(history_child("bridge", AgentKind::Cursor, "root", 1));
                for child in &mut inner.active[1..] {
                    child.state = AgentState::Idle;
                    child.ended_at = None;
                    child.pid = by_pid.then_some(0);
                }
            }
            let mut ended = Vec::new();
            if by_pid {
                assert!(r.poll_liveness(&mut ended));
            } else {
                assert!(r.ttl_sweep(&mut ended));
            }
            assert_eq!(ended.len(), 21);
            assert_eq!(r.ended_session_ids().len(), 21);
            assert!(!r.ttl_sweep(&mut Vec::new()));
        }
    }

    #[test]
    fn retained_failures_have_an_independent_cap_and_cycles_use_ordinary_history() {
        let mut ended = VecDeque::new();
        for i in 0..260 {
            let mut rec = history_child(&format!("failure-{i}"), AgentKind::Cursor, "root", i);
            rec.failure_retention = Some(FailureRetention {
                result_id: "result".into(),
                expires_ms: 1000,
            });
            ended.push_back(rec);
        }
        for i in 0..15 {
            let parent = format!("loop-{}", (i + 1) % 15);
            ended.push_back(history_child(
                &format!("loop-{i}"),
                AgentKind::Cursor,
                &parent,
                300 + i,
            ));
        }
        trim_ended(&[failed_record("root")], &mut ended, 500);
        assert_eq!(ended.len(), 256 + MAX_ENDED);
        assert_eq!(ended.front().unwrap().session_id, "failure-4");
        trim_ended(&[failed_record("root")], &mut ended, 1000);
        assert_eq!(ended.len(), MAX_ENDED_PER_ACTIVE_PARENT + MAX_ENDED);
    }

    #[test]
    fn concurrent_persistence_orders_snapshots_and_releases_the_registry_during_io() {
        use crate::integrations::hook_edit::atomic_write;
        let r = reg();
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("agents.json");
        let barrier = std::sync::Barrier::new(2);
        let kind = AgentKind::Codex;
        r.apply_event(kind, LifecycleEvent::SessionStart, "s", None, None, 100);
        std::thread::scope(|scope| {
            r.persist_with(|first| {
                assert!(r.persist_lock.try_lock().is_err());
                assert!(r.inner.try_lock().is_ok());
                r.apply_event(kind, LifecycleEvent::TurnStart, "s", None, None, 110);
                scope.spawn(|| {
                    barrier.wait();
                    r.persist_with(|second| {
                        let saved: Persisted = serde_json::from_slice(&std::fs::read(&file)?)?;
                        assert_eq!(saved.active[0].turn_gen, 0);
                        atomic_write(&file, second)
                    })
                    .unwrap();
                });
                barrier.wait();
                atomic_write(&file, first)
            })
            .unwrap();
        });
        let saved: Persisted = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved.active[0].turn_gen, 1);
        let error = r
            .persist_with(|_| anyhow::bail!("write failed"))
            .unwrap_err();
        assert_eq!(error, "write failed");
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
            let mut record = failed_record(&format!("ordinary-{i}"));
            record.state = AgentState::Ended;
            record.ended_at = Some(now_secs());
            inner.push_ended(record);
        }
        assert_eq!(inner.ended.len(), MAX_ENDED + 1);
        let saved = serde_json::to_vec(&Persisted {
            active: inner.active.clone(),
            ended: inner.ended.iter().cloned().collect(),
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

    #[test]
    fn allows_antigravity_event_checks_presence_without_mutating_state() {
        let r = AgentRegistry::new();
        r.upsert_working(AgentKind::Antigravity, "s1", Some(100), None);
        assert!(r.force_idle("s1"));
        assert!(r.allows_antigravity_event_with(
            "s1",
            Some(100),
            |_, _| Ownership::Unknown,
            |_| true
        ));
        assert!(!r.allows_antigravity_event_with(
            "s1",
            Some(200),
            |_, _| Ownership::LockedByOther,
            |_| true,
        ));
        assert!(r.allows_antigravity_event_with(
            "s1",
            Some(200),
            |_, _| Ownership::OwnedByPid,
            |_| true,
        ));
        assert!(!r.session_working(AgentKind::Antigravity, "s1"));
        assert_eq!(r.pid_of(AgentKind::Antigravity, "s1"), Some(100));
    }
}
