//! Private launch credentials and the one-shot channel from the daemon to a terminal wrapper.

use crate::paths;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
struct TokenStore(HashMap<String, String>);

impl TokenStore {
    fn read(path: &Path) -> Result<Self> {
        match fs::read(path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    fn update(
        path: &Path,
        change: impl FnOnce(&mut HashMap<String, String>) -> bool,
    ) -> Result<()> {
        // Only the daemon writes this store. Serialize concurrent spawns and removals.
        static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = WRITER.lock().unwrap();
        let mut store = Self::read(path)?;
        if !change(&mut store.0) {
            return Ok(());
        }
        super::hook_edit::atomic_write_private(path, &serde_json::to_vec(&store)?)
    }
}

pub fn generate_token() -> String {
    use std::fmt::Write;
    let mut bytes = [0; 32];
    getrandom::getrandom(&mut bytes).expect("OS random source unavailable");
    let mut token = String::with_capacity(64);
    for byte in bytes {
        write!(token, "{byte:02x}").unwrap();
    }
    token
}

pub fn save_token(launch_id: &str, token: &str) -> Result<()> {
    TokenStore::update(&paths::agent_launch_ctrl_tokens_path(), |tokens| {
        tokens.insert(launch_id.into(), token.into());
        true
    })
    .inspect_err(|e| eprintln!("Cannot save launch control token: {e:#}"))
}

pub fn load_token(launch_id: &str) -> Option<String> {
    TokenStore::read(&paths::agent_launch_ctrl_tokens_path())
        .inspect_err(|e| eprintln!("Cannot read launch control tokens: {e:#}"))
        .ok()?
        .0
        .remove(launch_id)
}

pub fn remove_token(launch_id: &str) {
    if let Err(e) = TokenStore::update(&paths::agent_launch_ctrl_tokens_path(), |tokens| {
        tokens.remove(launch_id).is_some()
    }) {
        eprintln!("Cannot remove launch control token: {e:#}");
    }
}

pub fn prune_tokens(keep_launch_ids: &HashSet<String>) {
    if let Err(e) = TokenStore::update(&paths::agent_launch_ctrl_tokens_path(), |tokens| {
        let before = tokens.len();
        tokens.retain(|id, _| keep_launch_ids.contains(id));
        tokens.len() != before
    }) {
        eprintln!("Cannot prune launch control tokens: {e:#}");
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum WrapperCloseResult {
    Closed {
        forced: bool,
        target_exited: bool,
    },
    Rejected(String),
    Unavailable(String),
    Indeterminate(String),
    #[cfg(not(unix))]
    Unsupported,
}

#[cfg(not(unix))]
pub async fn request_wrapper_close(
    _socket_path: &Path,
    _launch_id: &str,
    _token: &str,
    _target_pid: Option<u32>,
    _grace_ms: u64,
    _on_accepted: impl FnOnce() + Send,
) -> WrapperCloseResult {
    WrapperCloseResult::Unsupported
}

#[cfg(unix)]
pub(super) use unix::ExitWatch;
#[cfg(unix)]
pub use unix::{
    bind_ctrl_socket, request_wrapper_close, run_managed_child, sweep_stale_ctrl_sockets,
    BoundCtrlSocket, ManagedExit,
};

#[cfg(unix)]
mod unix {
    use super::*;
    use crate::{agents::detect, daemon::lifecycle, ipc::transport};
    use anyhow::{ensure, Context};
    use serde_json::{json, Value};
    use std::io;
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
    use std::path::PathBuf;
    use std::process::ExitStatus;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{UnixListener, UnixStream};
    use tokio::process::{Child, Command};
    use tokio::time::{timeout, timeout_at, Instant};

    const IO_TIMEOUT: Duration = Duration::from_secs(2);
    const MAX_LINE: u64 = 4096;

    pub struct BoundCtrlSocket {
        listener: UnixListener,
        path: PathBuf,
    }

    impl Drop for BoundCtrlSocket {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.path);
        }
    }

    fn remove_dead_socket(path: &Path) -> io::Result<()> {
        use socket2::{Domain, SockAddr, Socket, Type};
        if !fs::symlink_metadata(path)?.file_type().is_socket() {
            return Ok(());
        }
        // Set nonblocking before connect so a full listen backlog cannot stall daemon startup.
        let probe = Socket::new(Domain::UNIX, Type::STREAM, None)?;
        probe.set_nonblocking(true)?;
        if let Err(e) = probe.connect(&SockAddr::unix(path)?) {
            if matches!(
                e.kind(),
                io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
            ) {
                fs::remove_file(path)?;
            }
        }
        Ok(())
    }

    fn sweep_dir(dir: &Path) {
        if !fs::symlink_metadata(dir)
            .is_ok_and(|meta| meta.is_dir() && meta.uid() == unsafe { libc::geteuid() })
        {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "sock") {
                let _ = remove_dead_socket(&path);
            }
        }
    }

    pub fn sweep_stale_ctrl_sockets() {
        sweep_dir(&paths::agent_launch_ctrl_runtime_dir());
    }

    fn bind_at(path: PathBuf) -> Result<BoundCtrlSocket> {
        let dir = path.parent().unwrap();
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let meta = fs::symlink_metadata(dir)?;
        ensure!(
            meta.is_dir() && meta.uid() == unsafe { libc::geteuid() },
            "invalid control directory"
        );
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        if let Err(e) = remove_dead_socket(&path) {
            if e.kind() != io::ErrorKind::NotFound {
                return Err(e.into());
            }
        }
        let bound = BoundCtrlSocket {
            listener: UnixListener::bind(&path)?,
            path,
        };
        fs::set_permissions(&bound.path, fs::Permissions::from_mode(0o600))?;
        Ok(bound)
    }

    pub fn bind_ctrl_socket(launch_id: &str) -> Result<BoundCtrlSocket> {
        bind_at(paths::agent_launch_ctrl_socket_path(launch_id))
    }

    #[cfg(target_os = "linux")]
    fn parent_pid(pid: u32) -> Option<u32> {
        // Read just the parent, without invoking ps for every ancestor on the wrapper thread.
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let (_, fields) = stat.rsplit_once(')')?;
        let mut fields = fields.split_whitespace();
        if fields.next()? == "Z" {
            return None;
        }
        fields.next()?.parse().ok()
    }

    #[cfg(not(target_os = "linux"))]
    use detect::parent_pid;

    fn descendant_of(mut pid: u32, ancestor: u32) -> Option<bool> {
        while pid > 1 {
            pid = parent_pid(pid)?;
            if pid == ancestor {
                return Some(true);
            }
        }
        Some(false)
    }

    fn daemon_peer(pid: u32, child_pid: u32) -> bool {
        if pid == child_pid
            || lifecycle::read_meta().is_none_or(|meta| meta.pid != pid)
            || !matches!(lifecycle::acquire_lock(), Ok(None))
            || !detect::pid_alive(pid)
            || descendant_of(pid, child_pid) != Some(false)
        {
            return false;
        }
        let Ok(daemon_stream) = std::os::unix::net::UnixStream::connect(transport::socket_path())
            .and_then(transport::Stream::from_std_unix)
        else {
            return false;
        };
        if daemon_stream.peer_pid().ok() != Some(pid) {
            return false;
        }
        let Some(executable) = detect::inspect_process(pid).and_then(|p| p.executable) else {
            return false;
        };
        let expected_path = crate::executable::launch_path()
            .or_else(|_| std::env::current_exe())
            .ok();
        expected_path.is_some_and(|expected| {
            let actual = Path::new(&executable);
            actual == expected
                || fs::canonicalize(actual)
                    .ok()
                    .zip(fs::canonicalize(&expected).ok())
                    .is_some_and(|(a, b)| a == b)
        })
    }

    async fn read_line(reader: &mut BufReader<UnixStream>) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        reader.take(MAX_LINE).read_until(b'\n', &mut bytes).await?;
        ensure!(
            bytes.last() == Some(&b'\n'),
            "incomplete or oversized control line"
        );
        Ok(bytes)
    }

    async fn write_line(stream: &mut UnixStream, value: Value) -> io::Result<()> {
        let mut bytes = value.to_string().into_bytes();
        bytes.push(b'\n');
        timeout(IO_TIMEOUT, async {
            stream.write_all(&bytes).await?;
            stream.flush().await
        })
        .await?
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CloseRequest {
        op: String,
        launch_id: String,
        token: String,
        grace_ms: u64,
        target_pid: Option<u32>,
    }

    type PeerVerifier = Arc<dyn Fn(u32, u32) -> bool + Send + Sync>;

    struct Auth {
        launch_id: String,
        token: String,
        verify_peer: PeerVerifier,
    }

    async fn receive(
        stream: UnixStream,
        auth: Arc<Auth>,
        child_pid: u32,
    ) -> Option<(UnixStream, CloseRequest)> {
        let mut reader = BufReader::new(stream);
        let bytes = timeout(IO_TIMEOUT, read_line(&mut reader))
            .await
            .ok()?
            .ok()?;
        let mut stream = reader.into_inner();
        let request = serde_json::from_slice::<CloseRequest>(&bytes).ok()?;
        let peer = stream
            .peer_cred()
            .ok()
            .filter(|cred| cred.uid() == unsafe { libc::geteuid() })
            .and_then(|cred| u32::try_from(cred.pid()?).ok());
        if request.op != "close"
            || request.launch_id != auth.launch_id
            || request.token != auth.token
            || !peer.is_some_and(|pid| (auth.verify_peer)(pid, child_pid))
        {
            let _ = write_line(
                &mut stream,
                json!({"accepted":false, "error":"unauthorized"}),
            )
            .await;
            return None;
        }
        Some((stream, request))
    }

    // A non-child cannot be waitpid'd. Subscribe before TERM so an intermediate launcher
    // exiting (and reparenting the Agent) cannot make us miss the Agent's exit.
    pub(crate) struct ExitWatch {
        pid: libc::pid_t,
        event: tokio::io::unix::AsyncFd<OwnedFd>,
    }

    #[cfg(target_os = "macos")]
    fn exit_fd(pid: libc::pid_t) -> io::Result<OwnedFd> {
        use std::os::fd::AsRawFd;
        let raw = unsafe { libc::kqueue() };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: kqueue returned a fresh descriptor and kevent copies the change on registration.
        let queue = unsafe { OwnedFd::from_raw_fd(raw) };
        let change = libc::kevent {
            ident: pid as usize,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_ONESHOT,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        let fd = queue.as_raw_fd();
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0
            || unsafe { libc::kevent(fd, &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) }
                < 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(queue)
    }

    #[cfg(target_os = "linux")]
    fn exit_fd(pid: libc::pid_t) -> io::Result<OwnedFd> {
        let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: pidfd_open returned a new descriptor owned by this watch.
        Ok(unsafe { OwnedFd::from_raw_fd(raw as i32) })
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn exit_fd(_pid: libc::pid_t) -> io::Result<OwnedFd> {
        Err(io::ErrorKind::Unsupported.into())
    }

    impl ExitWatch {
        pub(crate) fn new(pid: u32) -> io::Result<Self> {
            let pid = libc::pid_t::try_from(pid)
                .ok()
                .filter(|&p| p > 1)
                .ok_or(io::ErrorKind::InvalidInput)?;
            // SAFETY: exit_fd returns a freshly created OwnedFd owned exclusively by this AsyncFd.
            let event = unsafe {
                tokio::io::unix::AsyncFd::register_with_interest(
                    exit_fd(pid)?,
                    tokio::io::Interest::READABLE,
                )
            }?;
            Ok(Self { pid, event })
        }

        fn signal(&self, signal: i32) -> io::Result<()> {
            if unsafe { libc::kill(self.pid, signal) } == 0 {
                return Ok(());
            }
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ESRCH) {
                return Ok(());
            }
            Err(err)
        }

        /// Returns (forced, exited). The only wait after escalation is for kernel confirmation.
        pub(crate) async fn terminate(
            &self,
            deadline: Instant,
            force: bool,
        ) -> io::Result<(bool, bool)> {
            self.signal(libc::SIGTERM)?;
            if let Ok(ready) = timeout_at(deadline, self.event.readable()).await {
                drop(ready?);
                return Ok((false, true));
            }
            if !detect::pid_alive(self.pid as u32) {
                return Ok((false, true));
            }
            if !force {
                return Ok((false, false));
            }
            self.signal(libc::SIGKILL)?;
            let exited = timeout(Duration::from_secs(1), self.event.readable())
                .await
                .is_ok_and(|r| r.is_ok());
            Ok((true, exited))
        }
    }

    #[derive(Debug)]
    pub enum ManagedExit {
        Natural(ExitStatus),
        ControlledShutdown,
    }

    async fn shutdown(
        child: &mut Child,
        child_pid: u32,
        target: Option<ExitWatch>,
        grace_ms: u64,
    ) -> (bool, bool) {
        let deadline = Instant::now() + Duration::from_millis(grace_ms.clamp(100, 15_000));
        let child_exit = async {
            // The wrapper owns this unreaped child, so its PID cannot be reused.
            unsafe { libc::kill(child_pid as libc::pid_t, libc::SIGTERM) };
            if let Ok(status) = timeout_at(deadline, child.wait()).await {
                return (false, status.is_ok());
            }
            let _ = child.start_kill();
            (true, child.wait().await.is_ok())
        };
        let target_exit = async {
            match target {
                Some(watch) => watch
                    .terminate(deadline, true)
                    .await
                    .unwrap_or((false, false)),
                None => (false, true),
            }
        };
        let ((forced, reaped), (target_forced, target_exited)) =
            tokio::join!(child_exit, target_exit);
        (forced || target_forced, reaped && target_exited)
    }

    async fn supervise(
        bound: BoundCtrlSocket,
        mut child: Child,
        auth: Auth,
    ) -> io::Result<ManagedExit> {
        let child_pid = child.id().expect("newly spawned child");
        let auth = Arc::new(auth);
        let mut connections = tokio::task::JoinSet::<Option<(UnixStream, CloseRequest)>>::new();
        loop {
            tokio::select! {
                biased;
                status = child.wait() => return status.map(ManagedExit::Natural),
                result = connections.join_next(), if !connections.is_empty() => {
                    let Some(Ok(Some((mut stream, request)))) = result else { continue };
                    let target = if let Some(pid) = request.target_pid.filter(|&pid| pid != child_pid) {
                        let watch = ExitWatch::new(pid).ok().filter(|_| {
                            detect::pid_alive(pid) && descendant_of(pid, child_pid) == Some(true)
                        });
                        if watch.is_none() {
                            let _ = write_line(&mut stream, json!({"accepted":false, "error":"invalidTargetPid"})).await;
                            continue;
                        }
                        watch
                    } else {
                        None
                    };
                    if write_line(&mut stream, json!({"accepted":true,"childPid":child_pid})).await.is_err() {
                        continue;
                    }
                    drop(connections);
                    let (forced, target_exited) = shutdown(&mut child, child_pid, target, request.grace_ms).await;
                    drop(bound);
                    let _ = write_line(&mut stream, json!({"exited":true,"forced":forced,"targetExited":target_exited})).await;
                    return Ok(ManagedExit::ControlledShutdown);
                }
                result = bound.listener.accept(), if connections.len() < 32 => {
                    let Ok((stream, _)) = result else {
                        drop(bound);
                        return child.wait().await.map(ManagedExit::Natural);
                    };
                    connections.spawn(receive(stream, auth.clone(), child_pid));
                }
            }
        }
    }

    /// The launcher has already bound the socket on its current-thread runtime.
    pub async fn run_managed_child(
        bound: BoundCtrlSocket,
        command: std::process::Command,
        launch_id: &str,
        token: &str,
    ) -> io::Result<ManagedExit> {
        let child = Command::from(command).spawn()?;
        supervise(
            bound,
            child,
            Auth {
                launch_id: launch_id.into(),
                token: token.into(),
                verify_peer: Arc::new(daemon_peer),
            },
        )
        .await
    }

    async fn read_response(reader: &mut BufReader<UnixStream>, limit: Duration) -> Result<Value> {
        let line = timeout(limit, read_line(reader))
            .await
            .context("control response timed out")??;
        Ok(serde_json::from_slice(&line)?)
    }

    pub async fn request_wrapper_close(
        socket_path: &Path,
        launch_id: &str,
        token: &str,
        target_pid: Option<u32>,
        grace_ms: u64,
        on_accepted: impl FnOnce() + Send,
    ) -> WrapperCloseResult {
        use WrapperCloseResult::*;
        let mut stream = match timeout(IO_TIMEOUT, UnixStream::connect(socket_path)).await {
            Ok(Ok(stream)) => stream,
            Ok(Err(e)) => return Unavailable(e.to_string()),
            Err(_) => return Unavailable("control connection timed out".into()),
        };
        let request = json!({"op":"close","launchId":launch_id,"token":token,"graceMs":grace_ms,"targetPid":target_pid});
        if let Err(e) = write_line(&mut stream, request).await {
            return Unavailable(e.to_string());
        }
        let mut reader = BufReader::new(stream);
        let ack = match read_response(&mut reader, IO_TIMEOUT).await {
            Ok(ack) => ack,
            Err(e) => return Indeterminate(e.to_string()),
        };
        match ack["accepted"].as_bool() {
            Some(true) => on_accepted(),
            Some(false) => return Rejected(ack["error"].as_str().unwrap_or("rejected").into()),
            None => return Indeterminate("invalid control acknowledgement".into()),
        }
        let limit = Duration::from_millis(grace_ms.saturating_add(2500));
        match read_response(&mut reader, limit).await {
            Ok(done) => match (
                done["exited"].as_bool(),
                done["forced"].as_bool(),
                done["targetExited"].as_bool(),
            ) {
                (Some(true), Some(forced), Some(target_exited)) => Closed {
                    forced,
                    target_exited,
                },
                _ => Indeterminate("invalid control exit response".into()),
            },
            Err(e) => Indeterminate(e.to_string()),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::process::Stdio;
        use std::sync::atomic::{AtomicBool, Ordering};

        #[cfg(any(target_os = "macos", target_os = "linux"))]
        #[tokio::test]
        async fn daemon_peer_requires_the_live_socket_owner_even_with_matching_metadata() {
            use crate::onboarding::testutil;
            if !testutil::in_child() {
                return testutil::run_in_child(
                    module_path!(),
                    "daemon_peer_requires_the_live_socket_owner_even_with_matching_metadata",
                );
            }
            testutil::throwaway_home();
            let _lock = lifecycle::acquire_lock().unwrap().unwrap();
            let socket = transport::socket_path();
            let _listener = UnixListener::bind(&socket).unwrap();
            let pid = std::process::id();
            let mut meta = lifecycle::DaemonMeta {
                pid,
                version: "test".into(),
                protocol_version: crate::ipc::PROTOCOL_VERSION,
                started_at: 1,
                socket: socket.display().to_string(),
                fingerprint: lifecycle::Fingerprint::UNKNOWN,
            };
            lifecycle::write_meta(&meta).unwrap();
            assert!(daemon_peer(pid, u32::MAX));

            // The parent runs this same test binary, but it does not own the listener.
            meta.pid = parent_pid(pid).unwrap();
            lifecycle::write_meta(&meta).unwrap();
            assert!(!daemon_peer(meta.pid, u32::MAX));
        }

        fn auth() -> Auth {
            Auth {
                launch_id: "test-launch".into(),
                token: generate_token(),
                verify_peer: Arc::new(|pid, _| pid == std::process::id()),
            }
        }

        fn socket() -> (tempfile::TempDir, BoundCtrlSocket) {
            let dir = tempfile::tempdir_in("/tmp").unwrap();
            let bound = bind_at(dir.path().join("launch.sock")).unwrap();
            assert_eq!(fs::metadata(&bound.path).unwrap().mode() & 0o777, 0o600);
            (dir, bound)
        }

        async fn stub(script: &str) -> (Child, tokio::process::ChildStdin, u32) {
            let mut child = Command::new("/bin/sh")
                .args(["-c", script])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            // Keep stdin open across child.wait(). A PID on stdout means the traps are installed.
            let input = child.stdin.take().unwrap();
            let mut line = String::new();
            let mut reader = BufReader::new(child.stdout.take().unwrap());
            timeout(Duration::from_secs(5), reader.read_line(&mut line))
                .await
                .unwrap()
                .unwrap();
            (child, input, line.trim().parse().unwrap())
        }

        async fn controlled(script: &str, forced: bool, intermediate: bool) {
            let (_dir, bound) = socket();
            let path = bound.path.clone();
            let auth = auth();
            let token = auth.token.clone();
            let (child, _input, pid) = stub(script).await;
            assert_eq!(Some(pid) != child.id(), intermediate);
            let watch = ExitWatch::new(pid).unwrap();
            let mut accepted = false;
            let client =
                request_wrapper_close(&path, "test-launch", &token, Some(pid), 300, || {
                    accepted = true;
                });
            let (exit, result) = timeout(Duration::from_secs(10), async {
                tokio::join!(supervise(bound, child, auth), client)
            })
            .await
            .unwrap();
            assert!(accepted);
            assert_eq!(
                result,
                WrapperCloseResult::Closed {
                    forced,
                    target_exited: true
                }
            );
            assert!(matches!(exit.unwrap(), ManagedExit::ControlledShutdown));
            drop(
                timeout(IO_TIMEOUT, watch.event.readable())
                    .await
                    .unwrap()
                    .unwrap(),
            );
            assert!(!path.exists());
        }

        #[tokio::test]
        async fn graceful_term_exits_cleanly_and_unlinks() {
            controlled("trap 'exit 0' TERM; echo $$; read -r line", false, false).await;
        }

        #[tokio::test]
        async fn ignored_term_escalates_and_unlinks() {
            controlled("trap '' TERM; echo $$; read -r line", true, false).await;
        }

        #[tokio::test]
        async fn reaps_launcher_and_waits_for_stubborn_descendant() {
            controlled(
                r#"exec 3<&0
                trap 'exit 0' TERM
                /bin/sh -c 'trap "" TERM; echo $$; read -r line <&3' &
                wait"#,
                true,
                true,
            )
            .await;
        }

        #[tokio::test]
        async fn rejects_wrong_token_instance_and_target_without_stopping_child() {
            let (_dir, bound) = socket();
            let path = bound.path.clone();
            let mut auth = auth();
            let token = auth.token.clone();
            let same_instance = Arc::new(AtomicBool::new(false));
            let verified = same_instance.clone();
            auth.verify_peer = Arc::new(move |peer, _| {
                peer == std::process::id() && verified.load(Ordering::SeqCst)
            });
            let (child, _input, pid) = stub("echo $$; read -r line").await;
            let client = async {
                let _slow_client = UnixStream::connect(&path).await.unwrap();
                for (valid_instance, id, secret, target, reason) in [
                    (false, "test-launch", token.as_str(), None, "unauthorized"),
                    (true, "test-launch", "wrong", None, "unauthorized"),
                    (true, "wrong", &token, None, "unauthorized"),
                    (
                        true,
                        "test-launch",
                        &token,
                        Some(std::process::id()),
                        "invalidTargetPid",
                    ),
                ] {
                    same_instance.store(valid_instance, Ordering::SeqCst);
                    let result =
                        request_wrapper_close(&path, id, secret, target, 300, || panic!()).await;
                    assert_eq!(result, WrapperCloseResult::Rejected(reason.into()));
                    assert!(detect::pid_alive(pid));
                }
                request_wrapper_close(&path, "test-launch", &token, None, 300, || {}).await
            };
            let (exit, result) = timeout(Duration::from_secs(10), async {
                tokio::join!(supervise(bound, child, auth), client)
            })
            .await
            .unwrap();
            assert!(matches!(
                result,
                WrapperCloseResult::Closed {
                    target_exited: true,
                    ..
                }
            ));
            assert!(matches!(exit.unwrap(), ManagedExit::ControlledShutdown));
        }

        #[tokio::test]
        async fn crash_unlinks_before_returning_the_failure_status() {
            let (_dir, bound) = socket();
            let path = bound.path.clone();
            let child = Command::new("/bin/sh")
                .args(["-c", "exit 9"])
                .spawn()
                .unwrap();
            let _silent_client = UnixStream::connect(&path).await.unwrap();
            let exit = supervise(bound, child, auth()).await.unwrap();
            assert!(matches!(exit, ManagedExit::Natural(status) if status.code() == Some(9)));
            assert!(!path.exists());
        }

        #[tokio::test]
        async fn spawn_failure_drops_the_bound_socket() {
            let (dir, bound) = socket();
            let path = bound.path.clone();
            let missing = std::process::Command::new(dir.path().join("missing"));
            assert!(run_managed_child(bound, missing, "launch", "secret")
                .await
                .is_err());
            assert!(!path.exists());
        }

        #[tokio::test]
        async fn disconnect_after_acceptance_still_finishes_shutdown() {
            let (_dir, bound) = socket();
            let path = bound.path.clone();
            let auth = auth();
            let token = auth.token.clone();
            let (child, _input, pid) = stub("trap '' TERM; echo $$; read -r line").await;
            let client = async {
                let mut stream = UnixStream::connect(&path).await.unwrap();
                write_line(
                    &mut stream,
                    json!({
                        "op":"close","launchId":"test-launch","token":token,"graceMs":300
                    }),
                )
                .await
                .unwrap();
                let ack = read_response(&mut BufReader::new(stream), IO_TIMEOUT)
                    .await
                    .unwrap();
                assert_eq!(ack, json!({"accepted":true,"childPid":pid}));
            };
            let (exit, ()) = timeout(Duration::from_secs(10), async {
                tokio::join!(supervise(bound, child, auth), client)
            })
            .await
            .unwrap();
            assert!(matches!(exit.unwrap(), ManagedExit::ControlledShutdown));
            assert!(!detect::pid_alive(pid) && !path.exists());
        }

        #[tokio::test]
        async fn an_oversized_line_is_rejected_without_waiting_for_a_newline() {
            let (mut sender, receiver) = UnixStream::pair().unwrap();
            sender.write_all(&[b' '; MAX_LINE as usize]).await.unwrap();
            let mut reader = BufReader::new(receiver);
            assert!(timeout(IO_TIMEOUT, read_line(&mut reader))
                .await
                .unwrap()
                .is_err());
        }

        #[tokio::test]
        async fn lost_ack_and_lost_final_response_are_indeterminate() {
            for ack in [false, true] {
                let (_dir, bound) = socket();
                let server = async {
                    let (stream, _) = bound.listener.accept().await.unwrap();
                    let mut reader = BufReader::new(stream);
                    read_line(&mut reader).await.unwrap();
                    if ack {
                        write_line(reader.get_mut(), json!({"accepted":true,"childPid":42}))
                            .await
                            .unwrap();
                    }
                };
                let mut accepted = false;
                let (_, result) = tokio::join!(
                    server,
                    request_wrapper_close(&bound.path, "test-launch", "secret", None, 300, || {
                        accepted = true
                    })
                );
                assert_eq!(ack, accepted);
                assert!(matches!(result, WrapperCloseResult::Indeterminate(_)));
            }
        }

        #[tokio::test]
        async fn sweep_and_bind_preserve_live_sockets() {
            let (dir, live) = socket();
            let dead = dir.path().join("dead.sock");
            drop(UnixListener::bind(&dead).unwrap());
            assert!(bind_at(live.path.clone()).is_err());
            sweep_dir(dir.path());
            assert!(!dead.exists());
            assert!(UnixStream::connect(&live.path).await.is_ok());
        }

        #[test]
        fn private_store_replaces_atomically_and_keeps_other_tokens() {
            use crate::onboarding::testutil;
            if !testutil::in_child() {
                return testutil::run_in_child(
                    module_path!(),
                    "private_store_replaces_atomically_and_keeps_other_tokens",
                );
            }
            testutil::throwaway_home();
            let path = paths::agent_launch_ctrl_tokens_path();
            let first = generate_token();
            assert_eq!(first.len(), 64);
            assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
            save_token("one", &first).unwrap();
            save_token("two", &generate_token()).unwrap();
            assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
            let snapshot = fs::File::open(&path).unwrap();
            prune_tokens(&HashSet::from(["one".into()]));
            assert_eq!(
                serde_json::from_reader::<_, TokenStore>(snapshot)
                    .unwrap()
                    .0
                    .len(),
                2
            );
            assert_eq!(load_token("one"), Some(first));
            assert_eq!(load_token("two"), None);
            remove_token("one");
            assert_eq!(load_token("one"), None);
        }
    }
}
