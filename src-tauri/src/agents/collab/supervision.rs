//! Session-local supervision state. Pending questions live only in RequestRegistry.
use super::{timeline::ActivityTimelineStore, AgentKind};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Mutex,
    time::{Duration, Instant},
};

pub type Session = (AgentKind, String);
pub const MAX_STALL_ASKS: u8 = 5;
pub const STALL_LIMIT: &str =
    "5 repeated questions without intervening tool progress. Please review.";
const HANDOFF_STALL: &str = "5 repeated handoffs without intervening tool progress. Please review.";
pub const INBOX_TAG: &str = "supervisor-inbox";

pub enum AskProgress {
    Timeline,
    Transcript {
        earliest_step: u64,
        latest_step: u64,
        latest_non_askhuman_tool_step: Option<u64>,
    },
    Unavailable,
}

#[derive(Clone, Copy)]
enum ProgressMark {
    Timeline(u64),
    Transcript(u64),
}

#[derive(Default)]
struct Child {
    rework_rounds: u32,
    rework: Vec<String>,
    asks: Stall,
    handoffs: Stall,
}

#[derive(Default)]
struct Stall {
    count: u8,
    mark: Option<ProgressMark>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NoticeKind {
    TurnEnd,
    Failed,
    ChildNote,
    ChildExitedError,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChildNotice {
    pub id: String,
    pub at: u64,
    pub child_kind: AgentKind,
    pub child_session_id: String,
    pub child_title: Option<String>,
    pub kind: NoticeKind,
    pub summary: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorNoticesCheckpoint {
    pub kind: AgentKind,
    pub session_id: String,
    pub notices: Vec<ChildNotice>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ClosedReason {
    ChildExited,
    CallerDisconnected,
    AnsweredByHuman,
    Detached,
    Escalated,
    Replied,
}

#[derive(Default)]
struct Closed {
    order: VecDeque<String>,
    reasons: HashMap<String, ClosedReason>,
}

const MAX_SEEN_CONFIRMS_PER_SUPERVISOR: usize = 256;

#[derive(Default)]
struct SeenConfirms {
    order: VecDeque<String>,
    ids: HashSet<String>,
}

impl SeenConfirms {
    fn insert(&mut self, confirm_id: &str) -> bool {
        if self.ids.contains(confirm_id) {
            return false;
        }
        if self.order.len() == MAX_SEEN_CONFIRMS_PER_SUPERVISOR {
            if let Some(oldest) = self.order.pop_front() {
                self.ids.remove(&oldest);
            }
        }
        self.order.push_back(confirm_id.to_owned());
        self.ids.insert(confirm_id.to_owned());
        true
    }
}

pub(crate) struct WakeRetry {
    pub attempts: u32,
    pub next_at: Instant,
    pub waiting_control: bool,
}

#[derive(Default)]
pub(crate) struct Routing {
    pub in_flight: HashSet<Session>,
    pub retries: HashMap<Session, WakeRetry>,
    pub wakes_frozen: bool,
    pub defer_restore_pointers: bool,
    pub seq: u64,
    stop_holds: HashMap<Session, usize>,
    enqueued_gen: HashMap<Session, u64>,
    consumed_gen: HashMap<Session, u64>,
}

impl Routing {
    pub fn begin_stop_hold(&mut self, sup: &Session) {
        *self.stop_holds.entry(sup.clone()).or_default() += 1;
    }

    pub fn end_stop_hold(&mut self, sup: &Session) {
        let count = self.stop_holds.get_mut(sup).unwrap();
        *count -= 1;
        if *count == 0 {
            self.stop_holds.remove(sup);
        }
    }

    pub fn is_stop_held(&self, sup: &Session) -> bool {
        self.stop_holds.contains_key(sup)
    }

    pub fn enqueued(&mut self, sup: &Session) {
        self.seq += 1;
        self.enqueued_gen.insert(sup.clone(), self.seq);
    }

    pub fn consumed(&mut self, sup: &Session) {
        self.seq += 1;
        self.consumed_gen.insert(sup.clone(), self.seq);
        self.retries.remove(sup);
    }

    pub fn consumed_since(&self, sup: &Session, removed_gen: u64) -> bool {
        self.consumed_gen.get(sup).is_some_and(|&consumed| {
            consumed > removed_gen && self.enqueued_gen.get(sup).is_none_or(|&g| g <= consumed)
        })
    }

    pub fn forget(&mut self, sup: &Session) {
        self.retries.remove(sup);
        self.enqueued_gen.remove(sup);
        self.consumed_gen.remove(sup);
    }

    pub fn clear_pointers(&mut self) {
        self.retries.clear();
        self.enqueued_gen.clear();
        self.consumed_gen.clear();
    }

    pub fn retry(&mut self, sup: &Session, waiting_control: bool) -> Duration {
        let now = Instant::now();
        let retry = self.retries.entry(sup.clone()).or_insert(WakeRetry {
            attempts: 0,
            next_at: now,
            waiting_control,
        });
        let delay = if waiting_control {
            // The other operation may have finished just before we recorded the rejection.
            Duration::from_secs(5)
        } else {
            let delay = Duration::from_secs(15 << retry.attempts.min(2));
            retry.attempts += 1;
            delay
        };
        retry.waiting_control = waiting_control;
        retry.next_at = now + delay;
        delay
    }
}

#[derive(Default)]
pub struct SupervisionStore {
    /// Serialize ownership changes with submission and pointer updates. Never held across await.
    pub(crate) routing: Mutex<Routing>,
    children: Mutex<HashMap<Session, Child>>,
    request_gens: Mutex<HashMap<String, (u64, u64)>>,
    notices: Mutex<HashMap<Session, Vec<ChildNotice>>>,
    closed: Mutex<Closed>,
    /// Per-supervisor bounded FIFO of seen confirmation IDs for edge-triggered `agents wait`.
    seen_confirms: Mutex<HashMap<Session, SeenConfirms>>,
}

impl SupervisionStore {
    pub fn record_request_gen(&self, request_id: &str, process_gen: u64, turn_gen: u64) {
        self.request_gens
            .lock()
            .unwrap()
            .insert(request_id.into(), (process_gen, turn_gen));
    }

    pub fn request_gen(&self, request_id: &str) -> Option<(u64, u64)> {
        self.request_gens.lock().unwrap().get(request_id).copied()
    }

    pub fn guard(
        &self,
        child: &Session,
        next: bool,
        timeline: &ActivityTimelineStore,
        progress: AskProgress,
    ) -> Option<String> {
        let mut children = self.children.lock().unwrap();
        let c = children.entry(child.clone()).or_default();
        let stall = if next { &mut c.handoffs } else { &mut c.asks };
        let (mark, progressed) = match progress {
            AskProgress::Unavailable => return None,
            AskProgress::Timeline => {
                let sig = timeline.last_progress(child.0, &child.1);
                let progressed =
                    !matches!(stall.mark, Some(ProgressMark::Timeline(prev)) if prev == sig);
                (ProgressMark::Timeline(sig), progressed)
            }
            AskProgress::Transcript {
                earliest_step,
                latest_step,
                latest_non_askhuman_tool_step,
            } => {
                let progressed = match stall.mark {
                    Some(ProgressMark::Transcript(prev)) => {
                        // A gap in the bounded tail can hide intervening tools.
                        latest_non_askhuman_tool_step.is_some_and(|step| step > prev)
                            || earliest_step > prev.saturating_add(1)
                    }
                    _ => true,
                };
                (ProgressMark::Transcript(latest_step), progressed)
            }
        };
        stall.mark = Some(mark);
        stall.count = if progressed {
            0
        } else {
            stall.count.saturating_add(1)
        };
        (stall.count >= MAX_STALL_ASKS).then(|| {
            if next {
                with_instructions(c, HANDOFF_STALL)
            } else {
                STALL_LIMIT.into()
            }
        })
    }

    pub fn rounds(&self, child: &Session) -> u32 {
        self.children
            .lock()
            .unwrap()
            .get(child)
            .map_or(0, |c| c.rework_rounds)
    }

    pub fn handoff_note(&self, child: &Session, reason: &str) -> String {
        self.children
            .lock()
            .unwrap()
            .get(child)
            .map_or_else(|| reason.to_owned(), |c| with_instructions(c, reason))
    }

    pub fn rework(&self, child: &Session, instruction: &str) -> u32 {
        let mut children = self.children.lock().unwrap();
        let c = children.entry(child.clone()).or_default();
        c.rework_rounds = c.rework_rounds.saturating_add(1);
        if c.rework.len() == usize::from(MAX_STALL_ASKS) {
            c.rework.remove(0);
        }
        c.rework.push(format!(
            "{}. {}",
            c.rework_rounds,
            one_line(instruction, 200)
        ));
        c.rework_rounds
    }

    pub fn reset_child(&self, child: &Session) {
        self.children.lock().unwrap().remove(child);
    }

    pub fn turn_started(&self, child: &Session) {
        self.routing.lock().unwrap().retries.remove(child);
    }

    /// The request registry supplies the child's outstanding IDs under the routing lock.
    pub fn forget<'a>(&self, child: &Session, request_ids: impl IntoIterator<Item = &'a str>) {
        self.reset_child(child);
        let mut gens = self.request_gens.lock().unwrap();
        for id in request_ids {
            gens.remove(id);
        }
    }

    pub fn push_notice(&self, supervisor: &Session, notice: ChildNotice) {
        self.notices
            .lock()
            .unwrap()
            .entry(supervisor.clone())
            .or_default()
            .push(notice);
    }

    pub fn notices(&self, supervisor: &Session) -> Vec<ChildNotice> {
        self.notices
            .lock()
            .unwrap()
            .get(supervisor)
            .cloned()
            .unwrap_or_default()
    }

    pub fn checkpoint_notices(&self) -> Vec<SupervisorNoticesCheckpoint> {
        self.notices
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, notices)| !notices.is_empty())
            .map(
                |((kind, session_id), notices)| SupervisorNoticesCheckpoint {
                    kind: *kind,
                    session_id: session_id.clone(),
                    notices: notices.clone(),
                },
            )
            .collect()
    }

    pub fn restore_notices(
        &self,
        saved: Vec<SupervisorNoticesCheckpoint>,
        is_active: impl Fn(AgentKind, &str) -> bool,
    ) {
        let mut notices = self.notices.lock().unwrap();
        for mut entry in saved {
            if entry.notices.is_empty() || !is_active(entry.kind, &entry.session_id) {
                continue;
            }
            let current = notices.entry((entry.kind, entry.session_id)).or_default();
            entry.notices.append(current);
            let mut seen = HashSet::new();
            entry.notices.retain(|n| seen.insert(n.id.clone()));
            *current = entry.notices;
        }
    }

    pub fn drain_notices(&self, kind: AgentKind, id: &str) -> Vec<ChildNotice> {
        self.notices
            .lock()
            .unwrap()
            .remove(&(kind, id.into()))
            .unwrap_or_default()
    }

    pub fn clear_child_notices(
        &self,
        kind: AgentKind,
        id: &str,
        keep_crash_error: Option<(&Session, ChildNotice)>,
    ) {
        self.clear_child_notices_inner(kind, id, false, keep_crash_error);
    }

    /// An intentional close can precede the supervisor reading the completed turn.
    pub fn clear_child_notices_preserving_turn_end(&self, kind: AgentKind, session_id: &str) {
        self.clear_child_notices_inner(kind, session_id, true, None);
    }

    fn clear_child_notices_inner(
        &self,
        kind: AgentKind,
        id: &str,
        preserve_turn_end: bool,
        keep_crash_error: Option<(&Session, ChildNotice)>,
    ) {
        let mut notices = self.notices.lock().unwrap();
        notices.retain(|_, list| {
            list.retain(|n| {
                n.child_kind != kind
                    || n.child_session_id != id
                    || (preserve_turn_end && n.kind == NoticeKind::TurnEnd)
            });
            !list.is_empty()
        });
        if let Some((supervisor, error)) = keep_crash_error {
            // A crash can be the first event the supervisor hears from this child.
            notices.entry(supervisor.clone()).or_default().push(error);
        }
    }

    pub fn clear_supervisor_notices(&self, sid: &str) {
        self.notices.lock().unwrap().retain(|(_, id), _| id != sid);
    }

    pub fn clear_notices(&self) {
        self.notices.lock().unwrap().clear();
    }

    /// Records `confirm_id` as seen by `supervisor` in its independent bounded FIFO (up to 256
    /// UUIDv4 IDs). Returns `true` only on the first observation so repeated `agents wait` calls
    /// do not busy-spin on the same pending human approval and supervisors never evict each other.
    pub fn mark_confirm_seen_if_new(&self, supervisor: &Session, confirm_id: &str) -> bool {
        self.seen_confirms
            .lock()
            .unwrap()
            .entry(supervisor.clone())
            .or_default()
            .insert(confirm_id)
    }

    /// Clears all seen confirmation IDs tracked for a supervisor that has ended.
    pub fn clear_supervisor_seen_confirms(&self, sid: &str) {
        self.seen_confirms
            .lock()
            .unwrap()
            .retain(|(_, id), _| id != sid);
    }

    /// Clears all seen confirmation IDs (for example when collaboration is disabled).
    pub fn clear_seen_confirms(&self) {
        self.seen_confirms.lock().unwrap().clear();
    }

    pub fn close(&self, id: &str, reason: ClosedReason) {
        self.request_gens.lock().unwrap().remove(id);
        let mut closed = self.closed.lock().unwrap();
        if closed.reasons.contains_key(id) {
            return;
        }
        if closed.order.len() == 256 {
            let oldest = closed.order.pop_front().unwrap();
            closed.reasons.remove(&oldest);
        }
        closed.order.push_back(id.into());
        closed.reasons.insert(id.into(), reason);
    }

    pub fn reason(&self, id: &str) -> Option<ClosedReason> {
        self.closed.lock().unwrap().reasons.get(id).copied()
    }
}

fn with_instructions(c: &Child, reason: &str) -> String {
    if c.rework.is_empty() {
        reason.to_owned()
    } else {
        format!("{reason}\nPrevious instructions:\n{}", c.rework.join("\n"))
    }
}

fn one_line(text: &str, max: usize) -> String {
    let text: String = text
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
                ' '
            } else {
                c
            }
        })
        .collect();
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max)
        .collect()
}

pub struct PointerItem {
    pub id: String,
    pub child: Session,
    pub title: Option<String>,
    pub kind: String,
    pub summary: String,
}

pub fn format_inbox_pointer(items: &[PointerItem]) -> String {
    let mut text = format!("[AskHuman Inbox] {} pending item(s) from supervised children (run `AskHuman agents inbox` or MCP `agents(action=\"inbox\")`):", items.len());
    for (index, item) in items.iter().take(4).enumerate() {
        let title = item
            .title
            .as_deref()
            .map(|t| format!(" ({})", one_line(t, 40)))
            .unwrap_or_default();
        text.push_str(if index == 3 { "  |  " } else { "\n" });
        text.push_str(&format!(
            "- {} · {}:{}{} · {} · \"{}\"",
            one_line(&item.id, 64),
            item.child.0.as_str(),
            one_line(&item.child.1, 8),
            title,
            item.kind,
            one_line(&item.summary, 100)
        ));
    }
    if items.len() > 4 {
        text.push_str(&format!(" ... and {} more", items.len() - 4));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::LifecycleEvent;
    use crate::ipc::{ToolPhase, ToolReport};

    #[test]
    fn restored_notices_precede_live_notices_once_for_active_supervisors() {
        let previous = SupervisionStore::default();
        let sup = (AgentKind::Claude, "parent".into());
        let inactive = (AgentKind::Codex, "gone".into());
        let notice = |id: &str, kind| ChildNotice {
            id: id.into(),
            at: 1,
            child_kind: AgentKind::Pi,
            child_session_id: "child".into(),
            child_title: None,
            kind,
            summary: "Update".into(),
        };
        previous.push_notice(&sup, notice("first", NoticeKind::ChildNote));
        previous.push_notice(&sup, notice("second", NoticeKind::TurnEnd));
        previous.push_notice(&inactive, notice("other", NoticeKind::Failed));
        let saved = previous.checkpoint_notices();
        assert_eq!(saved.len(), 2);

        let restored = SupervisionStore::default();
        restored.push_notice(&sup, notice("new", NoticeKind::ChildExitedError));
        restored.push_notice(&sup, notice("first", NoticeKind::ChildNote));
        let active = |kind, id: &str| kind == sup.0 && id == sup.1;
        restored.restore_notices(saved.clone(), active);
        restored.restore_notices(saved, active);
        assert!(restored.notices(&inactive).is_empty());
        let notices = restored.notices(&sup);
        assert_eq!(
            notices.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(),
            ["first", "second", "new"]
        );
    }

    #[test]
    fn asks_with_real_progress_have_no_limit_and_wrapped_questions_do_not_count() {
        let store = SupervisionStore::default();
        let timeline = ActivityTimelineStore::new(Default::default());
        let child = (AgentKind::Claude, "child".into());
        let ask = || store.guard(&child, false, &timeline, AskProgress::Timeline);
        let tool = |name: &str, object: &str| {
            for phase in [ToolPhase::Pre, ToolPhase::Post] {
                timeline.record(
                    child.0,
                    &child.1,
                    LifecycleEvent::Activity,
                    Some(&ToolReport {
                        phase,
                        name: name.into(),
                        object: Some(object.into()),
                    }),
                    false,
                    1,
                );
            }
        };
        for _ in 0..20 {
            tool("Write", "main.rs");
            assert_eq!(ask(), None);
        }
        for (name, target) in [
            ("mcp__askhuman__ask", "question"),
            ("Shell", "AskHuman ask another"),
            ("Shell", "env FOO=1 AskHuman ask another"),
            ("Shell", "cd x && AskHuman ask another"),
        ] {
            tool(name, target);
            assert_eq!(ask(), None);
        }
        assert_eq!(ask().as_deref(), Some(STALL_LIMIT));
        tool("Edit", "AskHuman.rs");
        assert_eq!(ask(), None);
        tool("Read", "main.rs");
        assert_eq!(ask(), None);
        for _ in 0..4 {
            assert_eq!(ask(), None);
        }
        tool("Read", "main.rs");
        assert_eq!(ask(), None);
    }

    #[test]
    fn each_new_phase_gets_five_supervised_asks() {
        let store = SupervisionStore::default();
        let timeline = ActivityTimelineStore::new(Default::default());
        let child = (AgentKind::Pi, "child".into());
        let ask = || store.guard(&child, false, &timeline, AskProgress::Timeline);
        let phase = || {
            for _ in 0..5 {
                assert_eq!(ask(), None);
            }
            assert_eq!(ask().as_deref(), Some(STALL_LIMIT));
        };
        phase();
        store.reset_child(&child);
        phase();
        store.forget(&child, []);
        phase();
    }

    #[test]
    fn transcript_gaps_and_source_changes_reset_stalls_but_missing_data_preserves_them() {
        let store = SupervisionStore::default();
        let timeline = ActivityTimelineStore::new(Default::default());
        let child = (AgentKind::Antigravity, "child".into());
        let ask = |progress| store.guard(&child, false, &timeline, progress);
        let step = |index| AskProgress::Transcript {
            earliest_step: index,
            latest_step: index,
            latest_non_askhuman_tool_step: None,
        };
        for i in 1..=5 {
            assert_eq!(ask(step(i)), None);
        }
        assert_eq!(ask(AskProgress::Unavailable), None);
        assert_eq!(ask(step(6)).as_deref(), Some(STALL_LIMIT));
        assert_eq!(ask(step(8)), None);
        for _ in 0..4 {
            assert_eq!(ask(step(8)), None);
        }
        assert_eq!(ask(AskProgress::Timeline), None);
        for _ in 0..4 {
            assert_eq!(ask(AskProgress::Timeline), None);
        }
        assert_eq!(ask(step(8)), None);
    }

    #[test]
    fn progress_survives_turn_changes_and_eviction_between_handoffs() {
        let store = SupervisionStore::default();
        let timeline = ActivityTimelineStore::new(Default::default());
        let child = (AgentKind::Claude, "child".into());
        let handoff = || store.guard(&child, true, &timeline, AskProgress::Timeline);
        for cleared in [false, true] {
            for _ in 0..MAX_STALL_ASKS {
                assert_eq!(handoff(), None);
            }
            timeline.record(
                child.0,
                &child.1,
                LifecycleEvent::Activity,
                Some(&ToolReport {
                    phase: ToolPhase::Pre,
                    name: "Edit".into(),
                    object: Some("main.rs".into()),
                }),
                false,
                1,
            );
            if cleared {
                timeline.record(child.0, &child.1, LifecycleEvent::TurnStart, None, false, 2);
            } else {
                for at in 2..=21 {
                    timeline.ask(
                        child.0,
                        &child.1,
                        "ask",
                        super::super::ActivityStatus::Running,
                        at,
                    );
                }
            }
        }
        for _ in 0..MAX_STALL_ASKS {
            timeline.record(child.0, &child.1, LifecycleEvent::TurnStart, None, false, 3);
            assert_eq!(handoff(), None);
        }
        assert!(handoff().unwrap().starts_with(HANDOFF_STALL));
    }

    #[test]
    fn handoffs_count_stalls_separately_and_keep_only_recent_instructions() {
        let store = SupervisionStore::default();
        let timeline = ActivityTimelineStore::new(Default::default());
        let child = (AgentKind::Pi, "child".into());
        let handoff = || store.guard(&child, true, &timeline, AskProgress::Timeline);
        for n in 1..=260 {
            timeline.record(
                child.0,
                &child.1,
                LifecycleEvent::Activity,
                Some(&ToolReport {
                    phase: ToolPhase::Pre,
                    name: "Write".into(),
                    object: Some("main.rs".into()),
                }),
                false,
                n,
            );
            assert_eq!(handoff(), None);
            assert_eq!(store.rework(&child, &format!("fix {n}")), n as u32);
        }
        for _ in 0..4 {
            assert_eq!(
                store.guard(&child, false, &timeline, AskProgress::Timeline),
                None
            );
            assert_eq!(handoff(), None);
        }
        let reason = handoff().unwrap();
        assert!(reason.starts_with(HANDOFF_STALL));
        assert!(!reason.contains("fix 255"));
        for n in 256..=260 {
            assert!(reason.contains(&format!("{n}. fix {n}")));
        }
        store.reset_child(&child);
        assert_eq!(store.rounds(&child), 0);
        assert_eq!(store.handoff_note(&child, "review"), "review");
        assert_eq!(
            store.guard(&child, true, &timeline, AskProgress::Timeline),
            None
        );
        assert_eq!(store.rework(&child, "work"), 1);
        store.forget(&child, []);
        assert_eq!(store.rounds(&child), 0);
        assert_eq!(store.handoff_note(&child, "review"), "review");
    }

    #[test]
    fn closing_or_forgetting_requests_only_drops_their_own_generations() {
        let store = SupervisionStore::default();
        let child = (AgentKind::Pi, "child".into());
        store.record_request_gen("first", 1, 2);
        store.record_request_gen("second", 3, 4);
        store.forget(&child, ["first"]);
        assert_eq!(store.request_gen("first"), None);
        assert_eq!(store.request_gen("second"), Some((3, 4)));
        store.close("second", ClosedReason::Replied);
        assert_eq!(store.request_gen("second"), None);
    }

    #[test]
    fn intentional_close_preserves_unread_turn_end_and_other_children() {
        let store = SupervisionStore::default();
        let supervisor = (AgentKind::Codex, "parent".into());
        let notice = |child_kind, id: &str, kind| ChildNotice {
            id: format!("{child_kind:?}-{id}-{kind:?}"),
            at: 1,
            child_kind,
            child_session_id: id.into(),
            child_title: None,
            kind,
            summary: "summary".into(),
        };
        for kind in [
            NoticeKind::TurnEnd,
            NoticeKind::ChildNote,
            NoticeKind::Failed,
        ] {
            store.push_notice(&supervisor, notice(AgentKind::Pi, "child", kind));
        }
        store.push_notice(
            &supervisor,
            notice(AgentKind::Claude, "child", NoticeKind::Failed),
        );
        store.push_notice(
            &supervisor,
            notice(AgentKind::Pi, "other", NoticeKind::ChildNote),
        );

        store.clear_child_notices_preserving_turn_end(AgentKind::Pi, "child");
        let pending = store.notices(&supervisor);
        assert_eq!(pending.len(), 3);
        assert_eq!(pending[0].kind, NoticeKind::TurnEnd);
        assert_eq!(pending[1].child_kind, AgentKind::Claude);
        assert_eq!(pending[2].child_session_id, "other");

        store.clear_child_notices(AgentKind::Pi, "child", None);
        assert_eq!(store.drain_notices(supervisor.0, &supervisor.1).len(), 2);
    }

    #[test]
    fn closed_reasons_preserve_the_first_transition_and_evict_in_order() {
        let store = SupervisionStore::default();
        for id in 0..=256 {
            store.close(&id.to_string(), ClosedReason::Detached);
        }
        store.close("1", ClosedReason::CallerDisconnected);
        assert_eq!(store.reason("1"), Some(ClosedReason::Detached));
        assert_eq!(store.reason("0"), None);
        assert_eq!(store.reason("256"), Some(ClosedReason::Detached));
    }

    #[test]
    fn pointer_is_safe_for_terminals_and_lists_at_most_four_items() {
        let items = (1..=6)
            .map(|i| PointerItem {
                id: format!("req_{i}"),
                child: (AgentKind::Pi, "child-session".into()),
                title: Some("title\n\u{1b}[2J".into()),
                kind: "ask".into(),
                summary: "question\r\nwith\tcontrols\u{202e}".repeat(100),
            })
            .collect::<Vec<_>>();
        let text = format_inbox_pointer(&items);
        assert_eq!(text.lines().count(), 4);
        assert!(!text.contains(['\r', '\t', '\u{1b}', '\u{202e}']));
        assert!(text.contains("req_4") && !text.contains("req_5"));
        assert!(text.contains("... and 2 more"));
        assert!(text.len() < 2000);
    }

    #[test]
    fn native_question_tools_do_not_reset_stall_progress_guard() {
        let store = SupervisionStore::default();
        let timeline = ActivityTimelineStore::new(Default::default());
        let child = (AgentKind::Claude, "child-native".into());
        let ask = || store.guard(&child, false, &timeline, AskProgress::Timeline);
        let tool = |name: &str| {
            for phase in [ToolPhase::Pre, ToolPhase::Post] {
                timeline.record(
                    child.0,
                    &child.1,
                    LifecycleEvent::Activity,
                    Some(&ToolReport {
                        phase,
                        name: name.into(),
                        object: None,
                    }),
                    false,
                    1,
                );
            }
        };
        for name in [
            "AskUserQuestion",
            "askuserquestion",
            "ask_user_question",
            "request_user_input",
            "requestUserInput",
            "requestuserinput",
        ] {
            assert!(
                !crate::agents::activity::is_progress_tool_name(name),
                "{name} must not count as progress"
            );
        }
        for name in [
            "AskUserQuestion",
            "ask_user_question",
            "request_user_input",
            "requestUserInput",
            "AskUserQuestion",
        ] {
            tool(name);
            assert_eq!(ask(), None);
        }
        tool("request_user_input");
        assert_eq!(ask().as_deref(), Some(STALL_LIMIT));
    }

    #[test]
    fn seen_confirms_are_independent_bounded_fifos_per_supervisor() {
        let store = SupervisionStore::default();
        let sup_a = (AgentKind::Claude, "sup-a".into());
        let sup_b = (AgentKind::Codex, "sup-b".into());
        assert!(store.mark_confirm_seen_if_new(&sup_a, "c1"));
        assert!(!store.mark_confirm_seen_if_new(&sup_a, "c1"));
        assert!(store.mark_confirm_seen_if_new(&sup_b, "c1"));
        assert!(!store.mark_confirm_seen_if_new(&sup_b, "c1"));

        // Filling sup_a past MAX_SEEN_CONFIRMS_PER_SUPERVISOR evicts only sup_a's oldest entries
        // in FIFO order and never evicts sup_b's seen confirmations.
        for i in 0..MAX_SEEN_CONFIRMS_PER_SUPERVISOR {
            assert!(store.mark_confirm_seen_if_new(&sup_a, &format!("a-{i}")));
        }
        assert!(
            !store.mark_confirm_seen_if_new(&sup_b, "c1"),
            "activity on sup_a must never evict sup_b's seen confirms"
        );
        // "c1" was evicted from sup_a after 256 newer IDs, while "a-0" is still retained.
        assert!(!store.mark_confirm_seen_if_new(&sup_a, "a-0"));
        assert!(store.mark_confirm_seen_if_new(&sup_a, "c1"));
        // Inserting "c1" evicted "a-0" from sup_a, while "a-1" remains retained.
        assert!(!store.mark_confirm_seen_if_new(&sup_a, "a-1"));
        assert!(store.mark_confirm_seen_if_new(&sup_a, "a-0"));

        store.clear_supervisor_seen_confirms("sup-a");
        assert!(store.mark_confirm_seen_if_new(&sup_a, "c1"));
        assert!(!store.mark_confirm_seen_if_new(&sup_b, "c1"));

        store.clear_seen_confirms();
        assert!(store.mark_confirm_seen_if_new(&sup_b, "c1"));
    }
}
