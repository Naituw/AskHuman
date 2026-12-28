//! Session-local supervision state. Pending questions live only in RequestRegistry.
use super::{timeline::ActivityTimelineStore, ActivityKind, AgentKind};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Mutex,
    time::{Duration, Instant},
};

pub type Session = (AgentKind, String);
pub const MAX_REWORK_ROUNDS: u8 = 3;
pub const REWORK_LIMIT: &str = "Rework limit reached after 3 rounds.";
pub const INBOX_TAG: &str = "supervisor-inbox";

#[derive(Default)]
struct Child {
    rework_rounds: u8,
    rework: Vec<String>,
    stall_asks: u8,
    last_ask_timeline_seq: u64,
    total_asks: u8,
    approved: bool,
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
    enqueued_gen: HashMap<Session, u64>,
    consumed_gen: HashMap<Session, u64>,
}

impl Routing {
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
    notices: Mutex<HashMap<Session, Vec<ChildNotice>>>,
    closed: Mutex<Closed>,
}

impl SupervisionStore {
    pub fn guard(
        &self,
        child: &Session,
        next: bool,
        timeline: &ActivityTimelineStore,
    ) -> Option<String> {
        let mut children = self.children.lock().unwrap();
        let c = children.entry(child.clone()).or_default();
        c.approved = false;
        if next {
            return (c.rework_rounds >= MAX_REWORK_ROUNDS)
                .then(|| with_instructions(c, REWORK_LIMIT));
        }
        if c.total_asks > 0 {
            let progress = timeline.recent(child.0, &child.1, 20).iter().any(|e| {
                if e.seq <= c.last_ask_timeline_seq || e.kind != ActivityKind::Tool {
                    return false;
                }
                let name = e.name.to_ascii_lowercase();
                !name.is_empty()
                    && !name.contains("askhuman")
                    && !matches!(name.as_str(), "ask" | "whats_next" | "ask_user_question")
                    && !e
                        .target
                        .as_deref()
                        .and_then(|s| s.split_whitespace().next())
                        .and_then(|cmd| cmd.rsplit(['/', '\\']).next())
                        .is_some_and(|cmd| {
                            cmd.eq_ignore_ascii_case("askhuman")
                                || cmd.eq_ignore_ascii_case("askhuman.exe")
                        })
            });
            c.stall_asks = if progress {
                0
            } else {
                c.stall_asks.saturating_add(1)
            };
        }
        c.last_ask_timeline_seq = timeline.signature(child.0, &child.1);
        c.total_asks = c.total_asks.saturating_add(1);
        if c.total_asks >= 12 {
            Some(format!(
                "{} questions in this supervised session. Please review.",
                c.total_asks
            ))
        } else if c.stall_asks >= 2 {
            Some("Two repeated questions without intervening tool progress. Please review.".into())
        } else {
            None
        }
    }

    pub fn rounds(&self, child: &Session) -> u8 {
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

    pub fn rework(&self, child: &Session, instruction: &str) -> u8 {
        let mut children = self.children.lock().unwrap();
        let c = children.entry(child.clone()).or_default();
        c.approved = false;
        c.rework_rounds += 1;
        c.rework.push(format!(
            "{}. {}",
            c.rework_rounds,
            one_line(instruction, 200)
        ));
        c.rework_rounds
    }

    pub fn approve(&self, child: &Session) {
        let mut children = self.children.lock().unwrap();
        let c = children.entry(child.clone()).or_default();
        c.rework_rounds = 0;
        c.rework.clear();
        c.approved = true;
    }

    pub fn human_resolved(&self, child: &Session) {
        if let Some(c) = self.children.lock().unwrap().get_mut(child) {
            c.rework_rounds = 0;
            c.rework.clear();
            c.stall_asks = 0;
        }
    }

    pub fn turn_started(&self, child: &Session) {
        self.routing.lock().unwrap().retries.remove(child);
        if let Some(c) = self.children.lock().unwrap().get_mut(child) {
            c.approved = false;
        }
    }

    pub fn forget(&self, child: &Session) -> bool {
        self.children
            .lock()
            .unwrap()
            .remove(child)
            .is_some_and(|c| c.approved)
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
        let mut notices = self.notices.lock().unwrap();
        notices.retain(|_, list| {
            list.retain(|n| n.child_kind != kind || n.child_session_id != id);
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

    pub fn close(&self, id: &str, reason: ClosedReason) {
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
    fn asks_require_real_tool_progress_and_have_an_absolute_limit() {
        let store = SupervisionStore::default();
        let timeline = ActivityTimelineStore::new(Default::default());
        let child = (AgentKind::Claude, "child".into());
        let ask = || store.guard(&child, false, &timeline);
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
        assert_eq!(ask(), None);
        tool("mcp__askhuman__ask", "question");
        assert_eq!(ask(), None);
        tool("Shell", "AskHuman ask another");
        assert!(ask().unwrap().contains("without intervening"));
        tool("Edit", "AskHuman.rs");
        assert_eq!(ask(), None);
        assert_eq!(ask(), None);
        for i in 6..=12 {
            tool("Write", "main.rs");
            let result = ask();
            if i == 12 {
                assert!(result.unwrap().contains("12 questions"));
            } else {
                assert_eq!(result, None);
            }
        }
        store.forget(&child);
        assert_eq!(ask(), None);
    }

    #[test]
    fn rework_summary_resets_after_approval_and_detach() {
        let store = SupervisionStore::default();
        let timeline = ActivityTimelineStore::new(Default::default());
        let child = (AgentKind::Pi, "child".into());
        for n in 1..=3 {
            assert!(store.guard(&child, true, &timeline).is_none());
            assert_eq!(store.rework(&child, &format!("fix {n}")), n);
        }
        let reason = store.guard(&child, true, &timeline).unwrap();
        for n in 1..=3 {
            assert!(reason.contains(&format!("fix {n}")));
        }
        store.approve(&child);
        assert_eq!(store.rounds(&child), 0);
        assert!(store.forget(&child));
        store.rework(&child, "work");
        assert!(!store.forget(&child));
        assert_eq!(store.rounds(&child), 0);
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
}
