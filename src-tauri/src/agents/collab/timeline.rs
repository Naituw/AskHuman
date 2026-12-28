use super::{ActivityEntry, ActivityKind as Kind, ActivityStatus as Status, AgentKind};
use crate::{
    agents::{activity, LifecycleEvent},
    ipc::{ToolPhase, ToolReport},
};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};
use tokio::sync::Notify;

#[derive(Default)]
struct Timeline {
    revision: u64,
    // The visible tail can be evicted or cleared between supervised handoffs.
    last_progress: u64,
    entries: VecDeque<ActivityEntry>,
    // Maps a `consumed` entry's unique seq to the operation IDs it delivered.
    consumed_ops: HashMap<u64, Vec<String>>,
}

impl Timeline {
    fn pop_if_full(&mut self) -> bool {
        if self.entries.len() == 20 {
            if let Some(evicted) = self.entries.pop_front() {
                self.consumed_ops.remove(&evicted.seq);
            }
            true
        } else {
            false
        }
    }

    fn push(
        &mut self,
        at: u64,
        kind: Kind,
        name: &str,
        target: Option<String>,
        status: Status,
        brief: &str,
    ) {
        self.pop_if_full();
        self.entries.push_back(ActivityEntry {
            seq: self.revision,
            at,
            kind,
            name: name.into(),
            target,
            status,
            duration_ms: None,
            brief: brief.into(),
            count: 1,
        });
    }

    fn tool(&mut self, at: u64, tool: &ToolReport, status: Status) {
        let name = tool.name.as_str();
        if tool.phase == ToolPhase::Post {
            if let Some(step) = self.entries.iter_mut().rev().find(|e| {
                e.kind == Kind::Tool
                    && e.status == Status::Running
                    && (name.is_empty() || e.name == name)
                    && (tool.object.is_none() || tool.object == e.target)
            }) {
                finish(step, at, status);
                return;
            }
            if status != Status::Error {
                return;
            }
        }
        if activity::is_progress_tool_name(name)
            && tool
                .object
                .as_deref()
                .is_none_or(|cmd| !activity::is_askhuman_command(cmd))
        {
            self.last_progress = self.revision;
        }
        if tool.phase == ToolPhase::Post {
            self.push(at, Kind::Tool, name, tool.object.clone(), status, name);
            return;
        }
        if let Some(prev) = self.entries.back_mut() {
            if prev.kind == Kind::Tool
                && prev.status != Status::Error
                && prev.name == name
                && prev.target.is_some()
                && prev.target == tool.object
                && matches!(
                    name.to_ascii_lowercase().as_str(),
                    "read_file"
                        | "read"
                        | "readfile"
                        | "cat"
                        | "rg"
                        | "grep"
                        | "glob"
                        | "ls"
                        | "list_dir"
                        | "search_files"
                        | "view_file"
                )
            {
                prev.count += 1;
                prev.seq = self.revision;
                prev.at = at;
                prev.status = Status::Running;
                prev.duration_ms = None;
                return;
            }
        }
        self.push(
            at,
            Kind::Tool,
            name,
            tool.object.clone(),
            Status::Running,
            name,
        );
    }
}

fn finish(step: &mut ActivityEntry, at: u64, status: Status) {
    step.status = status;
    step.duration_ms = Some(at.saturating_sub(step.at));
}

pub struct ActivityTimelineStore {
    sessions: Mutex<HashMap<(AgentKind, String), Timeline>>,
    notify_change: Arc<Notify>,
}

impl ActivityTimelineStore {
    pub fn new(notify_change: Arc<Notify>) -> Self {
        Self {
            sessions: Mutex::default(),
            notify_change,
        }
    }
    fn update(&self, kind: AgentKind, id: &str, f: impl FnOnce(&mut Timeline)) {
        let mut sessions = self.sessions.lock().unwrap();
        let timeline = sessions.entry((kind, id.into())).or_default();
        timeline.revision += 1;
        f(timeline);
        drop(sessions);
        self.notify_change.notify_waiters();
    }

    pub fn record(
        &self,
        kind: AgentKind,
        id: &str,
        ev: LifecycleEvent,
        tool: Option<&ToolReport>,
        failed: bool,
        at: u64,
    ) {
        let status = if failed { Status::Error } else { Status::Ok };
        self.update(kind, id, |t| {
            if ev == LifecycleEvent::TurnStart {
                t.entries.clear();
                t.consumed_ops.clear();
                t.push(
                    at,
                    Kind::Turn,
                    "TurnStart",
                    None,
                    Status::Ok,
                    "Turn started",
                );
            }
            if let Some(tool) = tool {
                t.tool(at, tool, status);
            }
            if matches!(ev, LifecycleEvent::TurnEnd | LifecycleEvent::SessionEnd) {
                for step in t.entries.iter_mut().filter(|e| e.status == Status::Running) {
                    finish(step, at, status);
                }
                let name = if ev == LifecycleEvent::TurnEnd {
                    "TurnEnd"
                } else {
                    "SessionEnd"
                };
                t.push(at, Kind::Turn, name, None, status, name);
            }
        });
    }

    pub fn message(
        &self,
        kind: AgentKind,
        id: &str,
        direction: &str,
        peer: String,
        brief: &str,
        at: u64,
    ) {
        self.collaboration_action((kind, id), direction, peer, brief, Status::Ok, at);
    }

    /// Keep the action and peer visible even for denied or partially completed requests.
    pub fn collaboration_action(
        &self,
        session: (AgentKind, &str),
        action: &str,
        peer: String,
        brief: &str,
        status: Status,
        at: u64,
    ) {
        self.update(session.0, session.1, |t| {
            t.push(at, Kind::Message, action, Some(peer), status, brief)
        });
    }

    /// Records a `received` step, inserting before a concurrently recorded `consumed` step only
    /// when that step actually delivered `operation_id`.
    pub fn message_received(
        &self,
        kind: AgentKind,
        id: &str,
        peer: String,
        brief: &str,
        at: u64,
        operation_id: &str,
    ) {
        self.update(kind, id, |t| {
            if !operation_id.is_empty() {
                if let Some(mut pos) = t.entries.iter().position(|e| {
                    e.kind == Kind::Message
                        && e.name == "consumed"
                        && t.consumed_ops
                            .get(&e.seq)
                            .is_some_and(|ops| ops.iter().any(|op| op == operation_id))
                }) {
                    if t.pop_if_full() {
                        pos = pos.saturating_sub(1);
                    }
                    t.entries.insert(
                        pos,
                        ActivityEntry {
                            seq: t.revision,
                            at,
                            kind: Kind::Message,
                            name: "received".into(),
                            target: Some(peer),
                            status: Status::Ok,
                            duration_ms: None,
                            brief: brief.into(),
                            count: 1,
                        },
                    );
                    return;
                }
            }
            t.push(at, Kind::Message, "received", Some(peer), Status::Ok, brief)
        });
    }

    pub fn message_consumed(
        &self,
        kind: AgentKind,
        id: &str,
        hook: String,
        brief: &str,
        at: u64,
        operation_ids: &[String],
    ) {
        self.update(kind, id, |t| {
            let seq = t.revision;
            t.push(at, Kind::Message, "consumed", Some(hook), Status::Ok, brief);
            if !operation_ids.is_empty() {
                t.consumed_ops.insert(seq, operation_ids.to_vec());
            }
        });
    }

    pub fn ask(&self, kind: AgentKind, id: &str, request: &str, status: Status, at: u64) {
        self.update(kind, id, |t| {
            if status != Status::Running {
                if let Some(step) = t
                    .entries
                    .iter_mut()
                    .find(|e| e.kind == Kind::Ask && e.target.as_deref() == Some(request))
                {
                    finish(step, at, status);
                    return;
                }
            }
            t.push(
                at,
                Kind::Ask,
                "AskHuman",
                Some(request.into()),
                status,
                "AskHuman",
            );
        });
    }

    pub fn recent(&self, kind: AgentKind, id: &str, limit: usize) -> Vec<ActivityEntry> {
        let sessions = self.sessions.lock().unwrap();
        let Some(t) = sessions.get(&(kind, id.into())) else {
            return vec![];
        };
        t.entries
            .iter()
            .skip(t.entries.len().saturating_sub(limit))
            .cloned()
            .collect()
    }

    pub(super) fn last_progress(&self, kind: AgentKind, id: &str) -> u64 {
        self.sessions
            .lock()
            .unwrap()
            .get(&(kind, id.into()))
            .map_or(0, |t| t.last_progress)
    }

    pub fn signature(&self, kind: AgentKind, id: &str) -> u64 {
        self.sessions
            .lock()
            .unwrap()
            .get(&(kind, id.into()))
            .map_or(0, |t| t.revision)
    }

    pub fn retain(&self, listed: &[(AgentKind, String)]) {
        self.sessions
            .lock()
            .unwrap()
            .retain(|key, _| listed.contains(key));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_receipts_keep_their_status_and_reason() {
        let store = ActivityTimelineStore::new(Arc::default());
        let session = (AgentKind::Codex, "parent");
        for (at, brief, status) in [
            (1, "denied", Status::Error),
            (2, "deliveryInProgress", Status::Error),
            (3, "partial", Status::Error),
            (4, "closed", Status::Ok),
        ] {
            store.collaboration_action(session, "close", "pi:child".into(), brief, status, at);
            let entries = store.recent(session.0, session.1, 1);
            let step = &entries[0];
            assert_eq!(step.kind, Kind::Message);
            assert_eq!(step.name, "close");
            assert_eq!(step.target.as_deref(), Some("pi:child"));
            assert_eq!(step.status, status);
            assert_eq!(step.brief, brief);
            assert_eq!(step.at, at);
        }
        assert_eq!(store.recent(session.0, session.1, 20).len(), 4);
    }

    #[tokio::test]
    async fn probes_fold_without_hiding_errors_and_wake_waiters() {
        let signal = Arc::new(Notify::new());
        let store = ActivityTimelineStore::new(signal.clone());
        let k = AgentKind::Pi;
        let record = |phase, failed, at| {
            store.record(
                k,
                "a",
                LifecycleEvent::Activity,
                Some(&ToolReport {
                    name: "Read".into(),
                    object: Some("file".into()),
                    phase,
                }),
                failed,
                at,
            )
        };
        let notified = signal.notified();
        record(ToolPhase::Pre, false, 10);
        notified.await;
        record(ToolPhase::Post, false, 20);
        let revision = store.signature(k, "a");
        record(ToolPhase::Pre, false, 30);
        record(ToolPhase::Post, true, 45);
        record(ToolPhase::Pre, false, 50);
        let entries = store.recent(k, "a", 10);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].duration_ms, Some(15));
        assert_eq!(entries[0].count, 2);
        assert!(entries[0].seq > revision);
        assert_eq!(entries[0].status, Status::Error);
        assert!(store.signature(k, "a") > revision);
        store.record(k, "a", LifecycleEvent::TurnEnd, None, false, 60);
        assert_eq!(store.recent(k, "a", 2)[0].status, Status::Ok);
    }
    #[test]
    fn answers_and_parallel_tools_close_the_matching_step() {
        let store = ActivityTimelineStore::new(Arc::default());
        let kind = AgentKind::Pi;
        for (name, phase, at) in [
            ("Write", ToolPhase::Pre, 1),
            ("Read", ToolPhase::Pre, 2),
            ("Write", ToolPhase::Post, 4),
        ] {
            store.record(
                kind,
                "a",
                LifecycleEvent::Activity,
                Some(&ToolReport {
                    name: name.into(),
                    object: None,
                    phase,
                }),
                false,
                at,
            );
        }
        store.ask(kind, "a", "q1", Status::Running, 5);
        store.ask(kind, "a", "q2", Status::Running, 6);
        store.ask(kind, "a", "q1", Status::Ok, 15);
        let steps = store.recent(kind, "a", 20);
        assert_eq!(steps.len(), 4);
        assert_eq!(steps[0].duration_ms, Some(3));
        assert_eq!(steps[1].status, Status::Running);
        assert_eq!(steps[2].duration_ms, Some(10));
        assert_eq!(steps[3].status, Status::Running);
    }

    #[test]
    fn bounded_independent_sessions() {
        let store = ActivityTimelineStore::new(Arc::default());
        for i in 0..25 {
            store.message(AgentKind::Pi, "s", "sent", "peer".into(), "hello", i);
        }
        assert_eq!(store.recent(AgentKind::Pi, "s", 30)[0].at, 5);
        assert!(store.recent(AgentKind::Codex, "s", 10).is_empty());
        store.record(
            AgentKind::Pi,
            "s",
            LifecycleEvent::TurnStart,
            None,
            false,
            30,
        );
        assert_eq!(store.recent(AgentKind::Pi, "s", 10).len(), 1);
    }

    #[test]
    fn received_reorders_only_before_its_own_consumed_operation() {
        let store = ActivityTimelineStore::new(Arc::new(Notify::new()));
        // Message A is consumed while message B is still in flight on native fallback.
        store.message_consumed(
            AgentKind::Codex,
            "s",
            "PostToolUse".into(),
            "PostToolUse thread=s count=1",
            200,
            &["op-a".into()],
        );
        // Message B arrives later: must NOT jump ahead of unrelated message A's consumption.
        store.message_received(AgentKind::Codex, "s", "peer".into(), "msg-b", 150, "op-b");
        // Message A's own receipt arrives late: MUST sort right before op-a's consumption.
        store.message_received(AgentKind::Codex, "s", "peer".into(), "msg-a", 100, "op-a");
        let recent = store.recent(AgentKind::Codex, "s", 10);
        let summary: Vec<(&str, &str)> = recent
            .iter()
            .map(|e| (e.name.as_str(), e.brief.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                ("received", "msg-a"),
                ("consumed", "PostToolUse thread=s count=1"),
                ("received", "msg-b"),
            ]
        );
    }
}
