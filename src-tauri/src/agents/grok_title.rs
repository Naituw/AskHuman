//! Unified Grok CLI keeps the active session's owner in its lease, separate
//! from Cursor Desktop's shared daemon. Only the owner updates the open TUI.

use super::native_title::{Outcome, Request};
use super::{session_titles, AgentKind};
use crate::cursor_desktop::molten_rpc;
use std::fs;
use std::io::{self, Read};
use std::path::PathBuf;
use std::time::Duration;

pub(super) struct Session {
    root: PathBuf,
    dir: PathBuf,
}

impl Session {
    pub(super) fn find(id: &str) -> Option<Self> {
        uuid::Uuid::parse_str(id).ok()?;
        if crate::development::session::requires_test_profile() {
            let profile = crate::development::session::for_native(AgentKind::Grok, id)?;
            return Self::in_home(profile.directory, id);
        }
        Self::in_home(crate::paths::grok_dir(), id).or_else(|| {
            crate::integrations::agent_profiles::enabled_roots(AgentKind::Grok)
                .into_iter()
                .find_map(|home| Self::in_home(home, id))
        })
    }

    fn in_home(home: PathBuf, id: &str) -> Option<Self> {
        let root = home.join("agent-host");
        let dir = root.join("sessions").join(id);
        dir.join("meta.json")
            .is_file()
            .then_some(Self { root, dir })
    }

    pub(super) fn title(&self) -> io::Result<Option<String>> {
        let file = fs::File::open(self.dir.join("meta.json"))?;
        let meta: serde_json::Value = serde_json::from_reader(file.take(1024 * 1024))?;
        Ok(meta["title"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned))
    }

    pub(super) fn manual(&self) -> io::Result<Option<String>> {
        match fs::read_to_string(self.dir.join("grok-manual-title")) {
            Ok(name) => Ok(session_titles::normalize_native(&name)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub(super) fn socket(&self, id: &str) -> Option<PathBuf> {
        // The lease names the pager PID and its socket. Derive the path from
        // the configured Grok home, never dial an arbitrary path from a file.
        let lease =
            fs::read_to_string(self.root.join("session-leases").join(format!("{id}.lock"))).ok()?;
        let mut lines = lease.lines();
        let pid = lines.next()?.parse::<u32>().ok()?;
        let socket = self.root.join(format!("daemon-{pid}.sock"));
        let recorded = std::path::Path::new(lines.next()?);
        (recorded.canonicalize().ok()? == socket.canonicalize().ok()?).then_some(socket)
    }

    fn prepare(&self, id: &str, title: &str) -> Result<PathBuf, Outcome> {
        let socket = self
            .socket(id)
            .ok_or_else(|| Outcome::Skipped("no Grok CLI owns the session".into()))?;
        let entry = session_titles::get_entry(AgentKind::Grok, id)
            .filter(|entry| entry.title == title)
            .ok_or_else(|| Outcome::Skipped("the title was changed or cleared".into()))?;
        let failed = |err: io::Error| Outcome::Failed(format!("cannot read Grok title: {err}"));
        if let Some(name) = self.manual().map_err(failed)? {
            if entry.native_synced_title.as_deref() != Some(&name) {
                return Err(Outcome::Skipped("preserving a manual Grok title".into()));
            }
        }
        if self.title().map_err(failed)?.as_deref() == Some(title) {
            return Err(Outcome::Skipped("Grok already shows the title".into()));
        }
        Ok(socket)
    }
}

pub(super) async fn write(request: Request) -> Outcome {
    let Request {
        session_id, title, ..
    } = request;
    let prepared = tokio::task::spawn_blocking(move || {
        let session = Session::find(&session_id)
            .ok_or_else(|| Outcome::Skipped("no unified Grok CLI session".into()))?;
        let socket = session.prepare(&session_id, &title)?;
        Ok((socket, session_id, title))
    })
    .await;
    let (socket, id, name) = match prepared {
        Ok(Ok(target)) => target,
        Ok(Err(outcome)) => return outcome,
        Err(e) => return Outcome::Failed(e.to_string()),
    };
    match molten_rpc::write_host_title(&socket, &id, &name, Duration::from_millis(1500)).await {
        Ok(_) => Outcome::Written,
        Err(reason) => Outcome::Failed(reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grok_titles_use_the_leased_host_and_only_replace_confirmed_names() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let root = home.join("agent-host");
        let id = "bf362dcc-31c7-4f96-bad5-3cbec23f20cd";
        let dir = root.join("sessions").join(id);
        let kind = AgentKind::Grok;
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("meta.json"), r#"{"title":"Generated"}"#).unwrap();
        let host = Session::in_home(home.to_owned(), id).unwrap();
        let marker = dir.join("grok-manual-title");
        let socket = root.join("daemon-4321.sock");
        let lease = root.join("session-leases").join(format!("{id}.lock"));
        fs::create_dir_all(lease.parent().unwrap()).unwrap();
        fs::write(&socket, "").unwrap();
        fs::write(&lease, format!("1234\n{}\n", socket.display())).unwrap();
        assert_eq!(host.socket(id), None);
        fs::write(&lease, format!("4321\n{}\n5678\n", socket.display())).unwrap();
        let set = |title| {
            session_titles::set_with_baseline(kind, id, title, host.manual().unwrap().as_deref())
        };
        session_titles::with_test_file(&home.join("titles.json"), || {
            set("Generated").unwrap();
            assert!(matches!(
                host.prepare(id, "Generated"),
                Err(Outcome::Skipped(_))
            ));
            set("First").unwrap();
            assert_eq!(host.prepare(id, "First"), Ok(socket.clone()));
            fs::write(&marker, "First").unwrap();
            assert!(matches!(
                set("First"),
                Err(session_titles::SetError::Manual(_))
            ));
            session_titles::mark_native_synced(kind, id, "First");
            assert_eq!(
                set("First").unwrap().native_synced_title.as_deref(),
                Some("First")
            );
            set("Second").unwrap();
            assert_eq!(host.prepare(id, "Second"), Ok(socket));
            fs::write(&marker, "My project").unwrap();
            assert!(matches!(
                host.prepare(id, "Second"),
                Err(Outcome::Skipped(_))
            ));
            assert!(matches!(
                set("Third"),
                Err(session_titles::SetError::Manual(_))
            ));
            fs::remove_file(&marker).unwrap();
            assert!(set("Third").is_ok());
            session_titles::clear(kind, id);
            assert!(matches!(
                host.prepare(id, "Third"),
                Err(Outcome::Skipped(_))
            ));
            fs::create_dir(&marker).unwrap();
            assert!(host.manual().is_err());
        });
    }
}
