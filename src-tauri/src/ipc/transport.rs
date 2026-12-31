//! Cross-platform local IPC transport.
//!
//! Unix uses a private domain socket. Windows uses a byte-mode named pipe partitioned by
//! the current user identity and AskHuman config directory. The daemon protocol above this
//! module remains NDJSON on every platform.

use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

pub type OwnedReadHalf = tokio::io::ReadHalf<Stream>;
pub type OwnedWriteHalf = tokio::io::WriteHalf<Stream>;

/// Human-readable local endpoint included in daemon metadata and diagnostics.
pub fn socket_path() -> PathBuf {
    endpoint_path("daemon")
}

/// Human-readable endpoint for one local IPC role.
pub fn endpoint_path(role: &str) -> PathBuf {
    #[cfg(unix)]
    if role == "gui-host" {
        return crate::paths::gui_host_sock();
    }
    endpoint_path_for(&crate::paths::config_dir(), role)
}

/// Resolve diagnostics for an explicit instance without changing process environment.
pub fn endpoint_path_for(home: &std::path::Path, role: &str) -> PathBuf {
    #[cfg(unix)]
    {
        home.join(format!("{role}.sock"))
    }
    #[cfg(windows)]
    {
        PathBuf::from(windows_endpoint_in(role, home))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = role;
        home.join("daemon.unsupported")
    }
}

pub struct Stream {
    inner: StreamInner,
}

impl Stream {
    #[cfg(unix)]
    pub(crate) fn from_std_unix(socket: std::os::unix::net::UnixStream) -> io::Result<Self> {
        socket.set_nonblocking(true)?;
        Ok(Self {
            inner: StreamInner::Unix(tokio::net::UnixStream::from_std(socket)?),
        })
    }

    /// The OS identifies the connecting process independently of the IPC payload.
    pub(crate) fn peer_pid(&self) -> io::Result<u32> {
        #[cfg(unix)]
        {
            let StreamInner::Unix(socket) = &self.inner;
            if let Some(pid) = socket.peer_cred()?.pid() {
                return u32::try_from(pid).map_err(|_| io::Error::from(io::ErrorKind::InvalidData));
            }
        }
        #[cfg(windows)]
        if let StreamInner::Server(pipe) = &self.inner {
            use std::os::windows::io::{AsRawHandle, RawHandle};
            #[link(name = "kernel32")]
            extern "system" {
                fn GetNamedPipeClientProcessId(pipe: RawHandle, pid: *mut u32) -> i32;
            }
            let mut pid = 0;
            // SAFETY: the connected pipe and the output slot live through the synchronous call.
            if unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut pid) } == 0 {
                return Err(io::Error::last_os_error());
            }
            return Ok(pid);
        }
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn into_split(self) -> (OwnedReadHalf, OwnedWriteHalf) {
        tokio::io::split(self)
    }
}

#[cfg(unix)]
enum StreamInner {
    Unix(tokio::net::UnixStream),
}

#[cfg(windows)]
enum StreamInner {
    Client(tokio::net::windows::named_pipe::NamedPipeClient),
    Server(tokio::net::windows::named_pipe::NamedPipeServer),
}

#[cfg(not(any(unix, windows)))]
enum StreamInner {}

impl AsyncRead for Stream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        #[cfg(unix)]
        match &mut self.get_mut().inner {
            StreamInner::Unix(stream) => Pin::new(stream).poll_read(cx, buf),
        }
        #[cfg(windows)]
        match &mut self.get_mut().inner {
            StreamInner::Client(stream) => Pin::new(stream).poll_read(cx, buf),
            StreamInner::Server(stream) => Pin::new(stream).poll_read(cx, buf),
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (self, cx, buf);
            Poll::Ready(Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "local IPC is unsupported on this platform",
            )))
        }
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<Result<usize, io::Error>> {
        #[cfg(unix)]
        match &mut self.get_mut().inner {
            StreamInner::Unix(stream) => Pin::new(stream).poll_write(cx, buf),
        }
        #[cfg(windows)]
        match &mut self.get_mut().inner {
            StreamInner::Client(stream) => Pin::new(stream).poll_write(cx, buf),
            StreamInner::Server(stream) => Pin::new(stream).poll_write(cx, buf),
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (self, cx, buf);
            Poll::Ready(Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "local IPC is unsupported on this platform",
            )))
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), io::Error>> {
        #[cfg(unix)]
        match &mut self.get_mut().inner {
            StreamInner::Unix(stream) => Pin::new(stream).poll_flush(cx),
        }
        #[cfg(windows)]
        match &mut self.get_mut().inner {
            StreamInner::Client(stream) => Pin::new(stream).poll_flush(cx),
            StreamInner::Server(stream) => Pin::new(stream).poll_flush(cx),
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (self, cx);
            Poll::Ready(Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "local IPC is unsupported on this platform",
            )))
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), io::Error>> {
        #[cfg(unix)]
        match &mut self.get_mut().inner {
            StreamInner::Unix(stream) => Pin::new(stream).poll_shutdown(cx),
        }
        #[cfg(windows)]
        match &mut self.get_mut().inner {
            StreamInner::Client(stream) => Pin::new(stream).poll_shutdown(cx),
            StreamInner::Server(stream) => Pin::new(stream).poll_shutdown(cx),
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (self, cx);
            Poll::Ready(Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "local IPC is unsupported on this platform",
            )))
        }
    }
}

#[cfg(unix)]
pub struct Listener(tokio::net::UnixListener);

#[cfg(windows)]
pub struct Listener {
    endpoint: String,
    next: tokio::sync::Mutex<Option<tokio::net::windows::named_pipe::NamedPipeServer>>,
}

#[cfg(not(any(unix, windows)))]
pub struct Listener;

impl Listener {
    pub async fn accept(&self) -> io::Result<(Stream, ())> {
        #[cfg(unix)]
        {
            let (stream, _) = self.0.accept().await?;
            Ok((
                Stream {
                    inner: StreamInner::Unix(stream),
                },
                (),
            ))
        }
        #[cfg(windows)]
        {
            // Keep the pending pipe instance inside `self.next` across `connect().await` so
            // `tokio::select!` cancellation in `serve()` never drops the sole listening pipe.
            let mut slot = self.next.lock().await;
            if slot.is_none() {
                *slot = Some(create_windows_server(&self.endpoint, false)?);
            }
            if let Err(error) = slot.as_ref().unwrap().connect().await {
                *slot = Some(create_windows_server(&self.endpoint, false)?);
                return Err(error);
            }
            let server = slot.take().unwrap();
            // Pre-create the next instance before handing the connected pipe to a task.
            *slot = Some(create_windows_server(&self.endpoint, false)?);
            Ok((
                Stream {
                    inner: StreamInner::Server(server),
                },
                (),
            ))
        }
        #[cfg(not(any(unix, windows)))]
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "local IPC is unsupported on this platform",
        ))
    }
}

pub async fn connect() -> io::Result<Stream> {
    connect_role("daemon").await
}

/// Connect to a local IPC service by role.
pub async fn connect_role(role: &str) -> io::Result<Stream> {
    #[cfg(unix)]
    {
        tokio::net::UnixStream::connect(endpoint_path(role))
            .await
            .map(|stream| Stream {
                inner: StreamInner::Unix(stream),
            })
    }
    #[cfg(windows)]
    {
        use tokio::net::windows::named_pipe::ClientOptions;
        use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;

        let endpoint = windows_endpoint(role);
        for attempt in 0..40u64 {
            match ClientOptions::new().open(&endpoint) {
                Ok(stream) => {
                    return Ok(Stream {
                        inner: StreamInner::Client(stream),
                    })
                }
                Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    tokio::time::sleep(std::time::Duration::from_millis(10 + attempt * 5)).await;
                }
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "named pipe remained busy",
        ))
    }
    #[cfg(not(any(unix, windows)))]
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "local IPC is unsupported on this platform",
    ))
}

pub fn bind() -> io::Result<Listener> {
    bind_role("daemon")
}

/// Bind a local IPC service by role.
pub fn bind_role(role: &str) -> io::Result<Listener> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = endpoint_path(role);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let _ = std::fs::remove_file(&path);
        let listener = tokio::net::UnixListener::bind(&path)?;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        Ok(Listener(listener))
    }
    #[cfg(windows)]
    {
        let endpoint = windows_endpoint(role);
        let first = create_windows_server(&endpoint, true)?;
        Ok(Listener {
            endpoint,
            next: tokio::sync::Mutex::new(Some(first)),
        })
    }
    #[cfg(not(any(unix, windows)))]
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "local IPC is unsupported on this platform",
    ))
}

#[cfg(windows)]
fn create_windows_server(
    endpoint: &str,
    first: bool,
) -> io::Result<tokio::net::windows::named_pipe::NamedPipeServer> {
    use tokio::net::windows::named_pipe::ServerOptions;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};

    let sid = current_user_sid()?;
    let sddl: Vec<u16> = pipe_sddl(&sid).encode_utf16().chain(Some(0)).collect();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    };
    if converted == 0 {
        return Err(io::Error::last_os_error());
    }

    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let result = unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(endpoint, (&mut attributes as *mut _) as *mut _)
    };
    unsafe {
        LocalFree(descriptor);
    }
    result
}

#[cfg(windows)]
fn pipe_sddl(sid: &str) -> String {
    // Protected DACL: the current logon user and LocalSystem are the only principals
    // allowed to open the pipe. Remote clients are rejected separately by pipe mode.
    format!("D:P(A;;GA;;;SY)(A;;GA;;;{sid})")
}

#[cfg(windows)]
fn current_user_sid() -> io::Result<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }

    let result = (|| {
        let mut required = 0u32;
        unsafe {
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut required);
        }
        if required == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0u8; required as usize];
        if unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                required,
                &mut required,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }

        let user = unsafe { &*(buffer.as_ptr().cast::<TOKEN_USER>()) };
        let mut sid_text = std::ptr::null_mut();
        if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut sid_text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut len = 0usize;
        unsafe {
            while *sid_text.add(len) != 0 {
                len += 1;
            }
        }
        let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(sid_text, len) });
        unsafe {
            LocalFree(sid_text.cast());
        }
        Ok(sid)
    })();

    unsafe {
        CloseHandle(token);
    }
    result
}

#[cfg(windows)]
pub(crate) fn role_server_pid(role: &str) -> io::Result<u32> {
    pipe_server_pid(&windows_endpoint(role))
}

#[cfg(windows)]
fn pipe_server_pid(endpoint: &str) -> io::Result<u32> {
    use std::os::windows::io::{AsRawHandle, RawHandle};
    use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetNamedPipeServerProcessId(pipe: RawHandle, pid: *mut u32) -> i32;
    }

    let mut file = None;
    for attempt in 0..40u64 {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(endpoint)
        {
            Ok(opened) => {
                file = Some(opened);
                break;
            }
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                std::thread::sleep(std::time::Duration::from_millis(10 + attempt * 5));
            }
            Err(error) => return Err(error),
        }
    }
    let file =
        file.ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "named pipe remained busy"))?;
    let mut pid = 0;
    // SAFETY: the open pipe handle and output slot remain valid through the synchronous call.
    if unsafe { GetNamedPipeServerProcessId(file.as_raw_handle(), &mut pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(pid)
}

#[cfg(windows)]
pub(crate) fn windows_endpoint(role: &str) -> String {
    windows_endpoint_in(role, &crate::paths::config_dir())
}

#[cfg(windows)]
fn windows_endpoint_in(role: &str, home: &std::path::Path) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;

    let mut session_id = u32::MAX;
    unsafe {
        ProcessIdToSessionId(GetCurrentProcessId(), &mut session_id);
    }
    let identity = format!(
        "{}|{session_id}|{}",
        current_user_sid().unwrap_or_else(|_| {
            format!(
                "{}\\{}",
                std::env::var("USERDOMAIN").unwrap_or_default(),
                std::env::var("USERNAME").unwrap_or_default()
            )
        }),
        home.to_string_lossy()
    );
    let digest = Sha256::digest(identity.as_bytes());
    let mut suffix = String::with_capacity(24);
    for byte in &digest[..12] {
        write!(&mut suffix, "{byte:02x}").expect("writing to String cannot fail");
    }
    format!(r"\\.\pipe\AskHuman-{suffix}-{role}")
}

#[cfg(test)]
mod tests {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn collab_peer_pid_comes_from_the_socket() {
        let (socket, _client) = tokio::net::UnixStream::pair().unwrap();
        let stream = super::Stream {
            inner: super::StreamInner::Unix(socket),
        };
        assert_eq!(stream.peer_pid().unwrap(), std::process::id());
    }

    #[test]
    fn endpoint_is_partitioned_by_config_dir() {
        let _lock = crate::development::testkit::process_env_lock();
        let home = tempfile::tempdir().unwrap();
        let _target = crate::development::testkit::pin_isolated_target(home.path());
        let path = super::socket_path();
        assert!(!path.as_os_str().is_empty());
        assert!(path.to_string_lossy().contains("daemon"));
        assert!(super::endpoint_path("gui-host")
            .to_string_lossy()
            .contains("gui-host"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_pipe_acl_names_only_system_and_current_user() {
        let sid = super::current_user_sid().unwrap();
        assert!(sid.starts_with("S-1-"));
        assert_eq!(
            super::pipe_sddl(&sid),
            format!("D:P(A;;GA;;;SY)(A;;GA;;;{sid})")
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_pipe_server_pid_identifies_live_owner() {
        let home = tempfile::tempdir().unwrap();
        let endpoint = super::windows_endpoint_in("test-server-pid", home.path());
        let _server = super::create_windows_server(&endpoint, true).unwrap();
        assert_eq!(
            super::pipe_server_pid(&endpoint).unwrap(),
            std::process::id()
        );
    }

    #[cfg(any(unix, windows))]
    async fn exchange(listener: &super::Listener, client: super::Stream, byte: u8) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (server, ()) = listener.accept().await.unwrap();
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        assert_eq!(server.peer_pid().unwrap(), std::process::id());
        #[cfg(windows)]
        assert_eq!(
            client.peer_pid().unwrap_err().kind(),
            std::io::ErrorKind::Unsupported
        );
        let (mut cr, mut cw) = client.into_split();
        let (mut sr, mut sw) = server.into_split();
        cw.write_u8(byte).await.unwrap();
        assert_eq!(sr.read_u8().await.unwrap(), byte);
        sw.write_u8(!byte).await.unwrap();
        assert_eq!(cr.read_u8().await.unwrap(), !byte);
        drop((cr, cw));
        #[cfg(unix)]
        assert_eq!(sr.read(&mut [0]).await.unwrap(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn unix_roles_and_homes_keep_private_socket_traffic_separate() {
        use crate::development::testkit::{pin_isolated_target, process_env_lock};
        use std::os::unix::fs::PermissionsExt;
        let _lock = process_env_lock();
        let a = tempfile::tempdir_in("/tmp").unwrap();
        let b = tempfile::tempdir_in("/tmp").unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut endpoints = Vec::new();
        for (home, role) in [
            (a.path(), "daemon"),
            (b.path(), "daemon"),
            (a.path(), "gui-host"),
        ] {
            let _target = pin_isolated_target(home);
            let path = super::endpoint_path_for(home, role);
            assert_eq!(path, super::endpoint_path(role));
            assert!(endpoints.iter().all(|(other, _, _)| other != &path));
            let listener = runtime.block_on(async { super::bind_role(role).unwrap() });
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
            let client = runtime.block_on(super::connect_role(role)).unwrap();
            endpoints.push((path, listener, client));
        }
        for (index, (_, listener, client)) in endpoints.into_iter().enumerate() {
            runtime.block_on(exchange(&listener, client, index as u8));
        }
    }

    #[cfg(unix)]
    #[test]
    fn unix_listener_reconnects_and_replaces_a_stale_socket() {
        use crate::development::testkit::{pin_isolated_target, process_env_lock};
        let _lock = process_env_lock();
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let _target = pin_isolated_target(home.path());
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let listener = super::bind_role("daemon").unwrap();
                for n in 1..=2 {
                    exchange(&listener, super::connect_role("daemon").await.unwrap(), n).await;
                }
                drop(listener);
                let path = super::socket_path();
                assert!(path.exists());
                let listener = super::bind_role("daemon").unwrap();
                exchange(&listener, super::connect_role("daemon").await.unwrap(), 3).await;
                let socket = std::os::unix::net::UnixStream::connect(path).unwrap();
                exchange(&listener, super::Stream::from_std_unix(socket).unwrap(), 4).await;
            });
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_pipe_survives_cancelled_accept_and_client_reconnect() {
        use tokio::net::windows::named_pipe::ClientOptions;
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let endpoint = super::windows_endpoint_in("daemon", a.path());
        let other = super::windows_endpoint_in("daemon", b.path());
        let gui = super::windows_endpoint_in("gui-host", a.path());
        assert_ne!(endpoint, other);
        assert_ne!(endpoint, gui);
        assert_ne!(other, gui);
        let first = super::create_windows_server(&endpoint, true).unwrap();
        let listener = super::Listener {
            endpoint: endpoint.clone(),
            next: tokio::sync::Mutex::new(Some(first)),
        };
        tokio::select! {
            biased;
            _ = listener.accept() => panic!("no client yet"),
            _ = std::future::ready(()) => {}
        }
        for n in 1..=2 {
            let pipe = ClientOptions::new().open(&endpoint).unwrap();
            let client = super::Stream {
                inner: super::StreamInner::Client(pipe),
            };
            exchange(&listener, client, n).await;
        }
    }
}
