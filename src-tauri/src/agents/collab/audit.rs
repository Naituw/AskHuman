use super::PeerAuditEntry;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::ErrorKind,
    path::PathBuf,
    sync::Mutex,
};

#[derive(Clone)]
struct HookConsumed {
    at: u64,
    hook_event: Option<String>,
    thread_id: Option<String>,
}

impl HookConsumed {
    fn apply(&self, row: &mut PeerAuditEntry) {
        row.consumed_at = Some(self.at);
        row.consumed_hook_event.clone_from(&self.hook_event);
        row.consumed_thread_id.clone_from(&self.thread_id);
    }
}

struct History {
    path: PathBuf,
    // A hook can drain a queued send before the sender appends its audit row.
    pending_consumed: HashMap<String, HookConsumed>,
    pending_order: VecDeque<String>,
}

impl History {
    fn save(&self, rows: &[PeerAuditEntry]) -> anyhow::Result<()> {
        crate::integrations::hook_edit::atomic_write_private(&self.path, &serde_json::to_vec(rows)?)
    }
}

pub struct PeerAuditStore(Mutex<History>);

impl Default for PeerAuditStore {
    fn default() -> Self {
        Self::at(crate::paths::state_dir().join("agent-collab-history.json"))
    }
}

fn load(path: &std::path::Path) -> anyhow::Result<Vec<PeerAuditEntry>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    Ok(serde_json::from_slice(&bytes).unwrap_or_else(|e| {
        eprintln!("Ignoring corrupt collaboration history: {e}");
        vec![]
    }))
}

impl PeerAuditStore {
    fn at(path: PathBuf) -> Self {
        Self(Mutex::new(History {
            path,
            pending_consumed: HashMap::new(),
            pending_order: VecDeque::new(),
        }))
    }

    #[cfg(test)]
    pub(crate) fn for_test(dir: &std::path::Path) -> Self {
        Self::at(dir.join("agent-collab-history.json"))
    }

    pub fn append(&self, mut entry: PeerAuditEntry) -> anyhow::Result<()> {
        let mut history = self.0.lock().unwrap();
        let mut rows = load(&history.path)?;
        if let Some(consumed) = history.pending_consumed.get(&entry.id) {
            consumed.apply(&mut entry);
        }
        rows.insert(0, entry);
        rows.truncate(500);
        history.save(&rows)?;
        let id = &rows[0].id;
        if history.pending_consumed.remove(id).is_some() {
            history.pending_order.retain(|pending| pending != id);
        }
        Ok(())
    }

    pub fn record_hook_consumed(
        &self,
        operation_ids: &[String],
        at: u64,
        hook_event: Option<&str>,
        thread_id: Option<&str>,
    ) -> anyhow::Result<usize> {
        let mut history = self.0.lock().unwrap();
        let mut rows = load(&history.path)?;
        let consumed = HookConsumed {
            at,
            hook_event: hook_event.map(str::to_owned),
            thread_id: thread_id.map(str::to_owned),
        };
        let mut recorded = HashSet::new();
        for row in &mut rows {
            if !row.id.is_empty() && operation_ids.contains(&row.id) {
                consumed.apply(row);
                recorded.insert(row.id.clone());
            }
        }
        if !recorded.is_empty() {
            history.save(&rows)?;
        }
        for id in operation_ids {
            if id.is_empty() || !recorded.insert(id.clone()) {
                continue;
            }
            if history
                .pending_consumed
                .insert(id.clone(), consumed.clone())
                .is_none()
            {
                history.pending_order.push_back(id.clone());
            }
            if history.pending_order.len() > 128 {
                let oldest = history.pending_order.pop_front().unwrap();
                history.pending_consumed.remove(&oldest);
            }
        }
        Ok(recorded.len())
    }

    pub fn query(
        &self,
        session: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<Vec<PeerAuditEntry>> {
        Ok(load(&self.0.lock().unwrap().path)?
            .into_iter()
            .filter(|row| {
                session.is_none_or(|id| {
                    row.from_session_id.as_deref() == Some(id) || row.to_session_id == id
                })
            })
            .take(limit.min(200))
            .collect())
    }

    /// Deduplicated `(kind, session_id)` pairs seen across stored collaboration audit entries,
    /// used to resolve evicted session prefixes fail-closed for `CollabAction::History`.
    pub fn known_sessions(&self) -> Vec<(Option<crate::agents::AgentKind>, String)> {
        let Ok(rows) = load(&self.0.lock().unwrap().path) else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for row in rows {
            if let Some(from_id) = row.from_session_id.filter(|s| !s.trim().is_empty()) {
                if seen.insert((row.from_kind, from_id.clone())) {
                    out.push((row.from_kind, from_id));
                }
            }
            if !row.to_session_id.trim().is_empty()
                && seen.insert((Some(row.to_kind), row.to_session_id.clone()))
            {
                out.push((Some(row.to_kind), row.to_session_id));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_history_preserves_outcomes_and_reasons_for_both_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let store = PeerAuditStore::for_test(dir.path());
        let mut expected = Vec::new();
        for (outcome, reason) in [
            ("denied", Some("notSupervisor")),
            ("error", Some("deliveryInProgress")),
            ("partial", Some("wrapperAccepted")),
            ("closed", None),
        ] {
            let row: PeerAuditEntry = serde_json::from_value(serde_json::json!({
                "id":format!("close-{outcome}"), "at":1, "fromLabel":"parent",
                "fromKind":"codex", "fromSessionId":"parent", "toKind":"pi",
                "toSessionId":"child", "action":"close", "summary":"Close child",
                "outcome":outcome, "reason":reason
            }))
            .unwrap();
            store.append(row.clone()).unwrap();
            expected.insert(0, row);
        }
        let reopened = PeerAuditStore::for_test(dir.path());
        for id in ["parent", "child"] {
            assert_eq!(reopened.query(Some(id), 10).unwrap(), expected);
        }
    }

    #[test]
    fn record_hook_consumed_backfills_before_and_after_append() {
        let dir = tempfile::tempdir().unwrap();
        let store = PeerAuditStore::for_test(dir.path());
        let entry: PeerAuditEntry = serde_json::from_value(serde_json::json!({
            "id":"op-1","at":1,"fromLabel":"a","toKind":"codex","toSessionId":"thread-root",
            "action":"send","summary":"hello","outcome":"accepted","transport":"losslessHook"
        }))
        .unwrap();
        assert_eq!(entry.consumed_at, None);
        assert_eq!(entry.consumed_hook_event, None);
        assert_eq!(entry.consumed_thread_id, None);

        store.append(entry.clone()).unwrap();
        let updated = store
            .record_hook_consumed(
                &["op-1".into()],
                12345,
                Some("PostToolUse"),
                Some("thread-root"),
            )
            .unwrap();
        assert_eq!(updated, 1);
        let pending = store
            .record_hook_consumed(
                &["op-2".into(), "op-2".into(), String::new()],
                23456,
                Some("Stop"),
                Some("thread-root"),
            )
            .unwrap();
        assert_eq!(pending, 1);
        store
            .append(PeerAuditEntry {
                id: "op-2".into(),
                ..entry
            })
            .unwrap();

        let rows = store.query(None, 2).unwrap();
        for (id, at, event) in [("op-1", 12345, "PostToolUse"), ("op-2", 23456, "Stop")] {
            let row = rows.iter().find(|row| row.id == id).unwrap();
            assert_eq!(row.consumed_at, Some(at));
            assert_eq!(row.consumed_hook_event.as_deref(), Some(event));
            assert_eq!(row.consumed_thread_id.as_deref(), Some("thread-root"));
        }
    }

    #[test]
    fn history_recovers_and_filters_both_directions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audit.json");
        let store = PeerAuditStore::at(path.clone());
        assert!(store.query(None, 30).unwrap().is_empty());
        std::fs::write(&path, "{").unwrap();
        let entry: PeerAuditEntry = serde_json::from_value(serde_json::json!({
            "id":"1","at":1,"fromLabel":"a","fromSessionId":"a","toKind":"pi",
            "toSessionId":"b","action":"send","summary":"hello","outcome":"accepted"
        }))
        .unwrap();
        store.append(entry.clone()).unwrap();
        for id in ["a", "b"] {
            assert_eq!(store.query(Some(id), 30).unwrap().len(), 1);
        }
        assert!(store.query(Some("c"), 30).unwrap().is_empty());
        std::fs::write(
            &path,
            serde_json::to_vec(&vec![entry.clone(); 500]).unwrap(),
        )
        .unwrap();
        store
            .append(PeerAuditEntry {
                id: "newest".into(),
                ..entry
            })
            .unwrap();
        assert_eq!(load(&path).unwrap().len(), 500);
        let rows = store.query(None, 501).unwrap();
        assert_eq!(rows.len(), 200);
        assert_eq!(rows[0].id, "newest");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
    }
}
