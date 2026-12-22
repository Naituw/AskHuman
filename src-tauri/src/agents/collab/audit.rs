use super::PeerAuditEntry;
use std::{io::ErrorKind, path::PathBuf, sync::Mutex};

pub struct PeerAuditStore(Mutex<PathBuf>);

impl Default for PeerAuditStore {
    fn default() -> Self {
        Self(Mutex::new(
            crate::paths::state_dir().join("agent-collab-history.json"),
        ))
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
    #[cfg(test)]
    pub(crate) fn for_test(dir: &std::path::Path) -> Self {
        Self(Mutex::new(dir.join("agent-collab-history.json")))
    }

    pub fn append(&self, entry: PeerAuditEntry) -> anyhow::Result<()> {
        let path = self.0.lock().unwrap();
        let mut rows = load(&path)?;
        rows.insert(0, entry);
        rows.truncate(500);
        crate::integrations::hook_edit::atomic_write_private(&path, &serde_json::to_vec(&rows)?)
    }

    pub fn query(
        &self,
        session: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<Vec<PeerAuditEntry>> {
        Ok(load(&self.0.lock().unwrap())?
            .into_iter()
            .filter(|row| {
                session.is_none_or(|id| {
                    row.from_session_id.as_deref() == Some(id) || row.to_session_id == id
                })
            })
            .take(limit.min(200))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_recovers_and_filters_both_directions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audit.json");
        let store = PeerAuditStore(Mutex::new(path.clone()));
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
