//! Antigravity CLI (`agy`) foreground-session presence lock inspection.
//!
//! Each live `agy` CLI process holds an open file descriptor and exclusive `flock` on
//! `~/.gemini/antigravity-cli/presence/<active_session_id>.lock` for its foreground TUI session.
//! Inspecting a candidate PID's open files and the target lock prevents cross-process DB loading
//! in `ls_rpc` and prevents stray headless events from corrupting `AgentRegistry` PID ownership.

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Observed foreground ownership of an `agy` CLI process relative to a target session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ownership {
    /// `pid` holds `presence/<session_id>.lock` open.
    OwnedByPid,
    /// `pid` holds no conflicting presence lock or local DB, and the live shared CLI server
    /// (`antigravity-cli/daemon/cli-server.json`) with this PID holds `presence/<session_id>.lock`.
    OwnedBySharedServer(u32),
    /// `pid` holds other foreground `presence/*.lock` file(s) open, and not `<session_id>.lock`.
    /// `session_locked_elsewhere` is true when another process holds an active lock on
    /// `<session_id>.lock`.
    PidOwnsOther {
        others: Vec<String>,
        session_locked_elsewhere: bool,
    },
    /// `pid` holds no presence lock, and another process holds an active lock on `<session_id>.lock`.
    LockedByOther,
    /// No conflict or positive lock observed (missing directory, unsupported OS, or unlocked).
    Unknown,
}

impl Ownership {
    /// Whether `pid` conflicts with owning the target session (for Rex and registry checks).
    pub(crate) fn is_conflict(&self) -> bool {
        matches!(self, Self::PidOwnsOther { .. } | Self::LockedByOther)
    }
}

fn valid_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && session_id.len() <= 128
        && !session_id.contains(['/', '\\'])
        && !session_id.contains("..")
        && !session_id.chars().any(char::is_control)
}

fn gemini_root() -> PathBuf {
    crate::paths::integration_home().join(".gemini")
}

/// Inspect foreground presence ownership for `(pid, session_id)` under the configured home.
pub(crate) fn inspect(pid: u32, session_id: &str) -> Ownership {
    inspect_in(&gemini_root(), pid, session_id)
}

/// Inspect foreground presence ownership for `(pid, session_id)` under `gemini_root`.
pub(crate) fn inspect_in(gemini_root: &Path, pid: u32, session_id: &str) -> Ownership {
    PresenceProbe::new(gemini_root).inspect(pid, session_id)
}

/// A list may need the same process's open files for Rex, embedded LS and the shared server.
/// Keep those observations local to that list. The registry and delivery take fresh observations.
pub(crate) struct PresenceProbe {
    root: PathBuf,
    dir: OnceCell<Option<PathBuf>>,
    server: OnceCell<Option<u32>>,
    paths: RefCell<HashMap<u32, Vec<PathBuf>>>,
}

impl PresenceProbe {
    pub(crate) fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            dir: OnceCell::new(),
            server: OnceCell::new(),
            paths: RefCell::default(),
        }
    }

    fn with_paths<T>(&self, pid: u32, f: impl FnOnce(&[PathBuf]) -> T) -> T {
        let mut paths = self.paths.borrow_mut();
        f(paths.entry(pid).or_insert_with(|| open_vnode_paths(pid)))
    }

    pub(crate) fn inspect(&self, pid: u32, session_id: &str) -> Ownership {
        if !valid_session_id(session_id) {
            return Ownership::Unknown;
        }
        let Some(canonical_dir) = self.dir.get_or_init(|| {
            let dir = self.root.join("antigravity-cli/presence");
            dir.is_dir().then(|| fs::canonicalize(&dir).unwrap_or(dir))
        }) else {
            return Ownership::Unknown;
        };
        let open_sessions =
            self.with_paths(pid, |paths| open_presence_sessions(paths, canonical_dir));
        if open_sessions.iter().any(|id| id == session_id) {
            return Ownership::OwnedByPid;
        }
        let locked_elsewhere =
            is_file_exclusively_locked(&canonical_dir.join(format!("{session_id}.lock")));
        if !open_sessions.is_empty() {
            return Ownership::PidOwnsOther {
                others: open_sessions,
                session_locked_elsewhere: locked_elsewhere,
            };
        }
        if locked_elsewhere {
            if let Some(server_pid) = *self.server.get_or_init(|| shared_server_pid_in(&self.root))
            {
                if self
                    .with_paths(server_pid, |paths| {
                        open_presence_sessions(paths, canonical_dir)
                    })
                    .iter()
                    .any(|id| id == session_id)
                    && (pid == server_pid || !self.holds_db(pid, session_id))
                {
                    return Ownership::OwnedBySharedServer(server_pid);
                }
            }
            Ownership::LockedByOther
        } else {
            Ownership::Unknown
        }
    }

    pub(crate) fn holds_db(&self, pid: u32, session_id: &str) -> bool {
        if !valid_session_id(session_id) {
            return false;
        }
        let db_path = self
            .root
            .join("antigravity-cli/conversations")
            .join(format!("{session_id}.db"));
        let Ok(canonical_db) = fs::canonicalize(&db_path) else {
            return false;
        };
        self.with_paths(pid, |paths| paths.contains(&canonical_db))
    }
}

fn shared_server_pid_in(gemini_root: &Path) -> Option<u32> {
    let path = gemini_root.join("antigravity-cli/daemon/cli-server.json");
    let meta = fs::metadata(&path).ok()?;
    if !meta.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return None;
        }
    }
    let bytes = fs::read(path).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let pid = value.get("pid")?.as_i64()?;
    let pid = u32::try_from(pid).ok().filter(|&p| p > 0)?;
    crate::agents::detect::pid_alive(pid).then_some(pid)
}

/// Whether `pid` directly holds `antigravity-cli/conversations/<session_id>.db` open.
///
/// An embedded `agy` process opens the SQLite conversation DB itself, whereas a thin CLI client
/// attached to `agy server` (`cli-server.json`) does not.
pub(crate) fn pid_holds_conversation_db_in(gemini_root: &Path, pid: u32, session_id: &str) -> bool {
    PresenceProbe::new(gemini_root).holds_db(pid, session_id)
}

fn open_presence_sessions(paths: &[PathBuf], canonical_presence_dir: &Path) -> Vec<String> {
    let mut sessions = Vec::new();
    for path in paths {
        if path.parent() != Some(canonical_presence_dir) {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".lock") else {
            continue;
        };
        if !stem.is_empty() && !sessions.iter().any(|existing| existing == stem) {
            sessions.push(stem.to_owned());
        }
    }
    sessions.sort();
    sessions
}

#[cfg(unix)]
fn is_file_exclusively_locked(path: &Path) -> bool {
    use std::os::unix::io::AsRawFd;

    let Ok(file) = fs::OpenOptions::new().read(true).open(path) else {
        return false;
    };
    let fd = file.as_raw_fd();
    // Non-blocking shared lock fails with EWOULDBLOCK iff another descriptor holds LOCK_EX,
    // without interfering with concurrent readers or writing to the file.
    let rc = unsafe { libc::flock(fd, libc::LOCK_SH | libc::LOCK_NB) };
    if rc == 0 {
        let _ = unsafe { libc::flock(fd, libc::LOCK_UN) };
        return false;
    }
    matches!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::EWOULDBLOCK)
    )
}

#[cfg(not(unix))]
fn is_file_exclusively_locked(_path: &Path) -> bool {
    false
}

/// XNU `struct vnode_fdinfowithpath` from `<sys/proc_info.h>`: 1200 bytes, 8-byte aligned,
/// `pvip.vip_path` (`[c_char; MAXPATHLEN=1024]`) at byte offset 176.
#[cfg(target_os = "macos")]
#[repr(C, align(8))]
struct VnodeFdInfoWithPath {
    _head: [u8; 176],
    vip_path: [u8; 1024],
}

#[cfg(target_os = "macos")]
const PROC_PIDFDVNODEPATHINFO: libc::c_int = 2;

#[cfg(target_os = "macos")]
fn open_vnode_paths(pid: u32) -> Vec<PathBuf> {
    if pid == 0 || pid > i32::MAX as u32 {
        return Vec::new();
    }
    let pid = pid as libc::c_int;
    let bytes_needed =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    if bytes_needed <= 0 {
        return Vec::new();
    }
    let fd_size = std::mem::size_of::<libc::proc_fdinfo>();
    // Add modest headroom for FDs opened between the size query and the read, capped defensively.
    let capacity = ((bytes_needed as usize / fd_size) + 32).min(8192);
    let mut fds = vec![
        libc::proc_fdinfo {
            proc_fd: 0,
            proc_fdtype: 0,
        };
        capacity
    ];
    let bytes_read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDLISTFDS,
            0,
            fds.as_mut_ptr().cast(),
            (fds.len() * fd_size) as libc::c_int,
        )
    };
    if bytes_read <= 0 {
        return Vec::new();
    }
    let count = (bytes_read as usize) / fd_size;
    let info_size = std::mem::size_of::<VnodeFdInfoWithPath>() as libc::c_int;
    let mut paths = Vec::new();
    for entry in &fds[..count] {
        if entry.proc_fdtype != libc::PROX_FDTYPE_VNODE as u32 {
            continue;
        }
        let mut info = std::mem::MaybeUninit::<VnodeFdInfoWithPath>::uninit();
        let read = unsafe {
            libc::proc_pidfdinfo(
                pid,
                entry.proc_fd,
                PROC_PIDFDVNODEPATHINFO,
                info.as_mut_ptr().cast(),
                info_size,
            )
        };
        if read != info_size {
            continue;
        }
        let info = unsafe { info.assume_init() };
        let len = info
            .vip_path
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(info.vip_path.len());
        if len == 0 {
            continue;
        }
        if let Ok(path) = std::str::from_utf8(&info.vip_path[..len]) {
            paths.push(PathBuf::from(path));
        }
    }
    paths
}

#[cfg(target_os = "linux")]
fn open_vnode_paths(pid: u32) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(format!("/proc/{pid}/fd")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| fs::read_link(entry.path()).ok())
        .collect()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn open_vnode_paths(_pid: u32) -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn vnode_fdinfowithpath_layout_matches_xnu_abi() {
        assert_eq!(std::mem::size_of::<VnodeFdInfoWithPath>(), 1200);
        assert_eq!(std::mem::offset_of!(VnodeFdInfoWithPath, vip_path), 176);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn inspects_open_presence_locks_and_flock_exclusivity() {
        use std::os::unix::io::AsRawFd;

        let root = tempfile::tempdir().unwrap();
        let presence = root.path().join("antigravity-cli/presence");
        let convs = root.path().join("antigravity-cli/conversations");
        fs::create_dir_all(&presence).unwrap();
        fs::create_dir_all(&convs).unwrap();

        let self_pid = std::process::id();
        let own_lock = presence.join("session-a.lock");
        let other_lock = presence.join("session-b.lock");
        let db_file = convs.join("session-a.db");
        fs::write(&own_lock, b"").unwrap();
        fs::write(&other_lock, b"").unwrap();
        fs::write(&db_file, b"").unwrap();

        // Before opening anything, ownership is unknown.
        assert_eq!(
            inspect_in(root.path(), self_pid, "session-a"),
            Ownership::Unknown
        );
        assert!(!pid_holds_conversation_db_in(
            root.path(),
            self_pid,
            "session-a"
        ));

        // Opening session-a.lock in this process marks self_pid as the owner of session-a
        // and as owning another session when asked about session-b.
        let own_fd = fs::OpenOptions::new().read(true).open(&own_lock).unwrap();
        let db_fd = fs::OpenOptions::new().read(true).open(&db_file).unwrap();
        assert_eq!(
            inspect_in(root.path(), self_pid, "session-a"),
            Ownership::OwnedByPid
        );
        assert!(pid_holds_conversation_db_in(
            root.path(),
            self_pid,
            "session-a"
        ));
        assert_eq!(
            inspect_in(root.path(), self_pid, "session-b"),
            Ownership::PidOwnsOther {
                others: vec!["session-a".into()],
                session_locked_elsewhere: false,
            }
        );

        // Acquiring LOCK_EX on session-b.lock (simulating another process locking session-b)
        // reports LockedByOther for an unrelated PID and sets session_locked_elsewhere for self_pid
        // if queried via an independent descriptor.
        let lock_fd = fs::OpenOptions::new().read(true).open(&other_lock).unwrap();
        assert_eq!(
            unsafe { libc::flock(lock_fd.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        // PID 1 does not hold session-b.lock open, so it observes LockedByOther.
        assert_eq!(
            inspect_in(root.path(), 1, "session-b"),
            Ownership::LockedByOther
        );

        // When cli-server.json names self_pid (which holds session-b.lock), an attached
        // thin client (PID 1, not holding session-b.db) resolves to OwnedBySharedServer.
        let daemon = root.path().join("antigravity-cli/daemon");
        fs::create_dir_all(&daemon).unwrap();
        let shared_path = daemon.join("cli-server.json");
        fs::write(
            &shared_path,
            serde_json::json!({"pid": self_pid, "port": 5555, "csrfToken": "tok"}).to_string(),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&shared_path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        assert_eq!(
            inspect_in(root.path(), 1, "session-b"),
            Ownership::OwnedBySharedServer(self_pid)
        );

        drop(lock_fd);
        drop(db_fd);
        drop(own_fd);
    }

    #[test]
    fn rejects_invalid_session_ids_without_touching_filesystem() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            inspect_in(root.path(), std::process::id(), "../escape"),
            Ownership::Unknown
        );
        assert!(!pid_holds_conversation_db_in(
            root.path(),
            std::process::id(),
            ""
        ));
    }
}
