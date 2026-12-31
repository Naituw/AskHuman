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
mod tests;
