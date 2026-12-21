//! Which DeepSeek Harness hosts are connected, for the processes that are not the daemon
//! (docs/specs/deepseek-harness-integration.md §6.8).
//!
//! Hosts connect to the daemon, so only the daemon knows them. Settings, `doctor` and the New Task
//! window run in other processes and need to know whether a task can be created on a host right
//! now, so the daemon writes the table down whenever it changes and they read it. A reader trusts
//! the file only while the daemon that wrote it and the host a row names are still running: a
//! daemon that was killed cannot clear it, and nothing else would.

use super::{LinkInfo, Manager};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Mutex;

/// One connected host, as Settings and `doctor` show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostRow {
    pub id: String,
    pub pid: u32,
    pub profile: Option<String>,
    pub dsh_version: Option<String>,
    pub home: Option<String>,
    pub launch_id: Option<String>,
    pub send: bool,
    #[serde(default)]
    pub steer: bool,
    pub create: bool,
    pub catalog: bool,
    pub title: bool,
    /// What the host cannot do and why.
    pub missing: Vec<String>,
    pub connected_at: u64,
}

impl From<&LinkInfo> for HostRow {
    fn from(info: &LinkInfo) -> Self {
        Self {
            id: info.id.clone(),
            pid: info.pid,
            profile: info.profile.clone(),
            dsh_version: info.dsh_version.clone(),
            home: info.home.clone(),
            launch_id: info.launch_id.clone(),
            send: info.abilities.send,
            steer: info.abilities.steer,
            create: info.abilities.create,
            catalog: info.abilities.catalog,
            title: info.abilities.title,
            missing: info.abilities.missing.clone(),
            connected_at: info.connected_at,
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Snapshot {
    /// The daemon that wrote the table. A table of a daemon that has gone describes nobody.
    daemon_pid: u32,
    hosts: Vec<HostRow>,
}

/// Writes the daemon's table of hosts where the other processes read it. Called after every
/// check-in and every disconnect, and once when the daemon starts (which clears what a daemon
/// before it left behind). Best effort: a table that cannot be written leaves readers with the
/// older one, which they check for liveness anyway.
pub fn publish(manager: &Manager) {
    publish_to(&crate::paths::dsh_hosts_file(), manager);
}

fn publish_to(path: &Path, manager: &Manager) {
    // Two changes right after each other must not write their tables in the wrong order, so the
    // table is read under the same lock the write is made under.
    static WRITING: Mutex<()> = Mutex::new(());
    let _writing = WRITING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let snapshot = Snapshot {
        daemon_pid: std::process::id(),
        hosts: manager.online().iter().map(HostRow::from).collect(),
    };
    if let Ok(bytes) = serde_json::to_vec(&snapshot) {
        let _ = crate::integrations::hook_edit::atomic_write_private(path, &bytes);
    }
}

/// The hosts that are connected right now, as the daemon last published them and as far as their
/// processes are still running.
pub fn live() -> Vec<HostRow> {
    live_from(
        &crate::paths::dsh_hosts_file(),
        crate::agents::detect::pid_alive,
    )
}

fn live_from(path: &Path, alive: impl Fn(u32) -> bool) -> Vec<HostRow> {
    let Some(snapshot) = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Snapshot>(&bytes).ok())
    else {
        return Vec::new();
    };
    if !alive(snapshot.daemon_pid) {
        return Vec::new();
    }
    snapshot
        .hosts
        .into_iter()
        .filter(|host| alive(host.pid))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsh_host::{Abilities, CheckIn, LINK_VERSION};

    fn check_in(id: &str, pid: u32, create: bool) -> CheckIn {
        CheckIn {
            id: id.to_string(),
            link_version: LINK_VERSION,
            version: "1.0.0".into(),
            pid,
            bridge_pid: pid + 1,
            profile: Some("web".into()),
            dsh_version: Some("0.2.2-rc.5".into()),
            home: Some("/home/u/.dsh".into()),
            launch_id: Some("launch-1".into()),
            abilities: Abilities {
                send: true,
                steer: true,
                create,
                catalog: true,
                title: true,
                missing: if create {
                    Vec::new()
                } else {
                    vec!["create: the host cannot create a session".into()]
                },
            },
        }
    }

    fn table(directory: &Path) -> (std::path::PathBuf, Manager) {
        let manager = Manager::new();
        assert!(manager.attach(&check_in("host-a", 100, true), 1).is_some());
        assert!(manager.attach(&check_in("host-b", 200, false), 2).is_some());
        (directory.join("state/dsh/hosts.json"), manager)
    }

    #[test]
    fn what_the_daemon_publishes_is_what_another_process_reads() {
        let directory = tempfile::tempdir().unwrap();
        let (path, manager) = table(directory.path());
        publish_to(&path, &manager);
        let rows = live_from(&path, |_| true);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "host-a");
        assert!(rows[0].create && !rows[1].create);
        assert_eq!(rows[0].launch_id.as_deref(), Some("launch-1"));
        assert_eq!(rows[1].missing.len(), 1);
    }

    #[test]
    fn a_host_that_is_gone_is_not_listed() {
        let directory = tempfile::tempdir().unwrap();
        let (path, manager) = table(directory.path());
        publish_to(&path, &manager);
        let own = std::process::id();
        let rows = live_from(&path, |pid| pid != 100 && (pid == own || pid == 200));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "host-b");
    }

    #[test]
    fn a_table_of_a_daemon_that_is_gone_describes_nobody() {
        let directory = tempfile::tempdir().unwrap();
        let (path, manager) = table(directory.path());
        publish_to(&path, &manager);
        let own = std::process::id();
        assert!(live_from(&path, |pid| pid != own).is_empty());
    }

    #[test]
    fn a_missing_or_unreadable_file_is_an_empty_table() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hosts.json");
        assert!(live_from(&path, |_| true).is_empty());
        std::fs::write(&path, "not json").unwrap();
        assert!(live_from(&path, |_| true).is_empty());
    }

    #[test]
    fn publishing_after_the_last_host_left_empties_the_table() {
        let directory = tempfile::tempdir().unwrap();
        let (path, manager) = table(directory.path());
        publish_to(&path, &manager);
        assert_eq!(live_from(&path, |_| true).len(), 2);
        // Both connections ended: the daemon publishes the table it has now.
        publish_to(&path, &Manager::new());
        assert!(live_from(&path, |_| true).is_empty());
    }
}
