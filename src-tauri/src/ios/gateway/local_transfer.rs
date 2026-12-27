//! Shared framing for broker-negotiated links and the standalone listener.
use super::{crypto, t, wire, Actor, Cmd, Duration, PhoneState, UnboundedSender};
use std::{
    io,
    net::{IpAddr, Ipv4Addr},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot},
    time::timeout,
};
use tokio_util::task::AbortOnDropHandle;

pub(super) struct Direct {
    id: String,
    pub(super) sender: Option<DirectSender>,
    _task: Option<AbortOnDropHandle<()>>,
}

impl Direct {
    pub(super) fn is_connected(&self) -> bool {
        self.sender.is_some()
    }
}

pub(crate) enum Event {
    Offer(wire::DirectOffer),
    Connected(DirectSender),
    Frame(Vec<u8>, oneshot::Sender<()>),
    Closed,
}

#[cfg(unix)]
fn dual_listener(port: u16) -> io::Result<TcpListener> {
    use std::os::fd::{AsRawFd, FromRawFd};
    // SAFETY: transfer the new descriptor immediately to its sole owner. The option
    // and address pointers remain valid for each call and match the supplied sizes.
    let listener = unsafe {
        let fd = libc::socket(libc::AF_INET6, libc::SOCK_STREAM, 0);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let listener = std::net::TcpListener::from_raw_fd(fd);
        let fd = listener.as_raw_fd();
        let off: libc::c_int = 0;
        let mut addr: libc::sockaddr_in6 = std::mem::zeroed();
        addr.sin6_port = port.to_be();
        addr.sin6_family = libc::AF_INET6 as _;
        #[cfg(target_vendor = "apple")]
        {
            addr.sin6_len = size_of_val(&addr) as _;
        }
        if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) < 0
            || libc::setsockopt(
                fd,
                libc::IPPROTO_IPV6,
                libc::IPV6_V6ONLY,
                (&off as *const libc::c_int).cast(),
                size_of_val(&off) as _,
            ) < 0
            || libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_REUSEADDR,
                (&1 as *const libc::c_int).cast(),
                size_of::<libc::c_int>() as _,
            ) < 0
            || libc::bind(
                fd,
                (&addr as *const libc::sockaddr_in6).cast(),
                size_of_val(&addr) as _,
            ) < 0
            || libc::listen(fd, libc::SOMAXCONN) < 0
        {
            return Err(io::Error::last_os_error());
        }
        listener
    };
    listener.set_nonblocking(true)?;
    TcpListener::from_std(listener)
}

pub(crate) async fn bind_direct_port(preferred: u16) -> io::Result<TcpListener> {
    if preferred != 0 {
        for port in (preferred..=u16::MAX).take(16) {
            if let Ok(listener) = bind_listener(port).await {
                return Ok(listener);
            }
        }
    }
    bind_listener(0).await
}

async fn bind_listener(port: u16) -> io::Result<TcpListener> {
    #[cfg(unix)]
    if let Ok(listener) = dual_listener(port) {
        return Ok(listener);
    }
    TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).await
}

fn advertise(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            ip.is_private()
                || ip.is_link_local()
                || ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1])
        }
        IpAddr::V6(ip) => ip.segments()[0] & 0xfe00 == 0xfc00,
    }
}

#[cfg(unix)]
pub(crate) fn addresses(dual_stack: bool) -> Vec<String> {
    let mut list = std::ptr::null_mut();
    let mut hosts = Vec::new();
    // SAFETY: copy addresses according to their family while the list is alive.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return hosts;
        }
        let mut node = list;
        while !node.is_null() {
            let iface = &*node;
            node = iface.ifa_next;
            let addr = iface.ifa_addr;
            if addr.is_null()
                || iface.ifa_flags as i32 & (libc::IFF_UP | libc::IFF_LOOPBACK) != libc::IFF_UP
            {
                continue;
            }
            let ip = match (*addr).sa_family as i32 {
                libc::AF_INET => IpAddr::from(
                    (*addr.cast::<libc::sockaddr_in>())
                        .sin_addr
                        .s_addr
                        .to_ne_bytes(),
                ),
                libc::AF_INET6 if dual_stack => {
                    IpAddr::from((*addr.cast::<libc::sockaddr_in6>()).sin6_addr.s6_addr)
                }
                _ => continue,
            };
            if advertise(ip) {
                hosts.push(ip.to_string());
            }
        }
        libc::freeifaddrs(list);
    }
    hosts.sort();
    hosts.dedup();
    hosts
}

#[cfg(not(unix))]
pub(crate) fn addresses(_dual_stack: bool) -> Vec<String> {
    // Connecting a UDP socket selects the outbound interface without sending a packet.
    let addr = std::net::UdpSocket::bind("0.0.0.0:0").and_then(|s| {
        s.connect("192.0.2.1:9")?;
        s.local_addr()
    });
    addr.into_iter()
        .filter(|a| advertise(a.ip()))
        .map(|a| a.ip().to_string())
        .collect()
}

fn proof(secret: &[u8; 32], id: &str, side: u8) -> Vec<u8> {
    crypto::aead_seal(secret, &[side; 12], id.as_bytes(), &[])
}

async fn accept(listener: TcpListener, secret: &[u8; 32], id: &str) -> io::Result<TcpStream> {
    let expected = proof(secret, id, 0);
    loop {
        let (mut socket, _) = listener.accept().await?;
        let mut tag = [0u8; 16];
        if matches!(
            timeout(Duration::from_secs(1), socket.read_exact(&mut tag)).await,
            Ok(Ok(_))
        ) && crypto::ct_eq(&tag, &expected)
        {
            socket.set_nodelay(true)?;
            return Ok(socket);
        }
    }
}

async fn serve(phone: &str, id: &str, tx: &UnboundedSender<Cmd>) -> io::Result<()> {
    let emit = |event| {
        tx.send(Cmd::Direct(phone.to_owned(), id.to_owned(), event))
            .is_ok()
    };
    let secret = crypto::random_bytes::<32>();
    let listener = bind_listener(0).await?;
    let hosts = addresses(listener.local_addr()?.is_ipv6());
    let port = listener.local_addr()?.port();
    if hosts.is_empty() {
        return Ok(());
    }
    if !emit(Event::Offer(wire::DirectOffer {
        id: id.to_owned(),
        hosts,
        port,
        secret: crypto::b64u(&secret),
    })) {
        return Ok(());
    }
    let mut socket = timeout(Duration::from_secs(6), accept(listener, &secret, id)).await??;
    socket.write_all(&proof(&secret, id, 1)).await?;
    run_connection(
        socket,
        emit,
        Duration::from_secs(10),
        Duration::from_secs(25),
    )
    .await
}

pub(crate) struct DirectSender {
    high: mpsc::Sender<Interactive>,
    bulk: mpsc::Sender<Vec<u8>>,
    stream: mpsc::Sender<Vec<u8>>,
}

enum Interactive {
    Frame(Vec<u8>),
    Flush(oneshot::Sender<()>),
}

pub(crate) struct Lanes {
    interactive: mpsc::Receiver<Interactive>,
    chunks: mpsc::Receiver<Vec<u8>>,
    preview: mpsc::Receiver<Vec<u8>>,
}

impl DirectSender {
    fn channels() -> (Self, Lanes) {
        let (high, interactive) = mpsc::channel(256);
        let (bulk, chunks) = mpsc::channel(256);
        let (stream, preview) = mpsc::channel(16);
        (
            Self { high, bulk, stream },
            Lanes {
                interactive,
                chunks,
                preview,
            },
        )
    }

    pub(super) async fn send_terminal(&self, frame: Vec<u8>) -> bool {
        let (done, wait) = oneshot::channel();
        timeout(Duration::from_secs(2), async {
            self.high.send(Interactive::Frame(frame)).await.is_ok()
                && self.high.send(Interactive::Flush(done)).await.is_ok()
                && wait.await.is_ok()
        })
        .await
        .unwrap_or(false)
    }

    pub(super) fn try_send_high(&self, frame: Vec<u8>) -> Result<(), Vec<u8>> {
        match self.high.try_reserve() {
            Ok(slot) => {
                slot.send(Interactive::Frame(frame));
                Ok(())
            }
            Err(_) => Err(frame),
        }
    }
    pub(super) fn try_send_bulk(&self, frame: Vec<u8>) -> Result<(), Vec<u8>> {
        self.bulk.try_send(frame).map_err(|err| err.into_inner())
    }
    pub(super) fn stream_sender(&self) -> mpsc::Sender<Vec<u8>> {
        self.stream.clone()
    }
}

// Restart the idle timeout on partial reads too, including large envelopes.
async fn read_idle(
    reader: &mut (impl AsyncRead + Unpin),
    mut buf: &mut [u8],
    idle: Duration,
) -> io::Result<bool> {
    while !buf.is_empty() {
        match timeout(idle, reader.read(buf)).await {
            Ok(Ok(0)) | Err(_) => return Ok(false),
            Ok(Ok(n)) => buf = &mut buf[n..],
            Ok(Err(err)) => return Err(err),
        }
    }
    Ok(true)
}

async fn run_connection(
    socket: impl AsyncRead + AsyncWrite,
    emit: impl Fn(Event) -> bool,
    keepalive_interval: Duration,
    read_timeout: Duration,
) -> io::Result<()> {
    let (sender, lanes) = DirectSender::channels();
    if !emit(Event::Connected(sender)) {
        return Ok(());
    }
    drive_connection(
        socket,
        lanes,
        |frame, done| emit(Event::Frame(frame, done)),
        keepalive_interval,
        read_timeout,
    )
    .await
}

async fn drive_connection(
    socket: impl AsyncRead + AsyncWrite,
    lanes: Lanes,
    emit: impl Fn(Vec<u8>, oneshot::Sender<()>) -> bool,
    keepalive_interval: Duration,
    read_timeout: Duration,
) -> io::Result<()> {
    let (mut reader, mut writer) = tokio::io::split(socket);
    let Lanes {
        mut interactive,
        mut chunks,
        mut preview,
    } = lanes;
    let incoming = async {
        let mut header = [0; 4];
        while read_idle(&mut reader, &mut header, read_timeout).await? {
            let n = u32::from_be_bytes(header) as usize;
            if n == 0 {
                continue;
            }
            if n > wire::MAX_ENVELOPE_BYTES {
                break;
            }
            let mut data = vec![0; n];
            if !read_idle(&mut reader, &mut data, read_timeout).await? {
                break;
            }
            let (done, wait) = oneshot::channel();
            if !emit(data, done) || wait.await.is_err() {
                break;
            }
        }
        Ok(())
    };
    let outgoing = async {
        loop {
            let frame = tokio::select! {
                biased;
                frame = interactive.recv() => match frame {
                    Some(Interactive::Frame(bytes)) => Some(bytes),
                    Some(Interactive::Flush(done)) => {
                        writer.flush().await?;
                        let _ = done.send(());
                        continue;
                    }
                    None => None,
                },
                frame = chunks.recv() => frame,
                frame = preview.recv() => frame,
                _ = tokio::time::sleep(keepalive_interval) => Some(Vec::new()),
            };
            let Some(frame) = frame else { return Ok(()) };
            writer.write_u32(frame.len() as u32).await?;
            writer.write_all(&frame).await?;
        }
    };
    tokio::select! { result=incoming=>result, result=outgoing=>result }
}

impl Actor {
    pub(super) fn request_direct(&mut self, phone: &str, req: wire::DirectRequest) {
        if self.cfg.mode.is_direct() {
            return;
        }
        if req.close {
            if self
                .rt
                .get(phone)
                .and_then(|rt| rt.direct.as_ref())
                .is_some_and(|link| link.id == req.id)
            {
                self.drop_direct_link(phone);
            }
            return;
        }
        if !self.phone_takes_binary(phone)
            || self.mac_receiver(phone).is_some()
            || !crypto::is_valid_id(&req.id)
        {
            return;
        }
        self.drop_direct_link(phone);
        let tx = self.cmd_tx.clone();
        let peer = phone.to_owned();
        let id = req.id;
        let token = id.clone();
        let task = tokio::spawn(async move {
            let _ = serve(&peer, &token, &tx).await;
            let _ = tx.send(Cmd::Direct(peer, token, Event::Closed));
        });
        let rt = self.rt.get_mut(phone).unwrap();
        rt.direct = Some(Direct {
            id,
            sender: None,
            _task: Some(AbortOnDropHandle::new(task)),
        });
    }

    pub(super) fn direct_sender(&self, phone: &str) -> Option<&DirectSender> {
        self.rt
            .get(phone)?
            .direct
            .as_ref()
            .and_then(|link| link.sender.as_ref())
    }

    pub(super) fn drop_direct_link(&mut self, phone: &str) {
        if let Some(rt) = self.rt.get_mut(phone) {
            if self.cfg.mode.is_direct() {
                rt.peer_offline();
                self.refresh_status();
                return;
            }
            rt.direct = None;
            if rt.page.as_ref().is_some_and(|p| !p.broker) {
                self.end_page(phone);
            }
        }
    }

    pub(super) async fn on_direct(&mut self, phone: &str, id: &str, event: Event) {
        let Some(rt) = self.rt.get_mut(phone) else {
            return;
        };
        let Some(link) = rt.direct.as_mut().filter(|l| l.id == id) else {
            return;
        };
        match event {
            Event::Offer(offer) => {
                self.send(phone, &offer);
            }
            Event::Connected(sender) => link.sender = Some(sender),
            Event::Closed => {
                let pending = link.sender.is_none();
                self.drop_direct_link(phone);
                if pending {
                    self.send(
                        phone,
                        &wire::DirectOffer {
                            id: id.to_owned(),
                            hosts: vec![],
                            port: 0,
                            secret: String::new(),
                        },
                    );
                }
            }
            Event::Frame(bytes, done) => {
                let topic = wire::topic_up(&self.user, &self.mac_id);
                if let Some((sender, PhoneState::Active, plain, blob)) =
                    self.open_up(&topic, &bytes)
                {
                    if sender == phone
                        && !matches!(
                            plain.t.as_str(),
                            t::HELLO | t::DIRECT_REQUEST | t::PAIR_DONE
                        )
                        && self.accept_up(phone, &plain, PhoneState::Active)
                    {
                        self.dispatch(phone, plain, blob, 0, false).await;
                    }
                }
                let _ = done.send(());
            }
        }
    }
}

pub(super) struct Server {
    pub port: u16,
    pub bonjour: bool,
    dual_stack: bool,
    task: AbortOnDropHandle<()>,
}

impl Server {
    #[cfg(test)]
    pub(super) fn in_memory() -> Self {
        Self {
            port: 48791,
            bonjour: false,
            dual_stack: true,
            task: AbortOnDropHandle::new(tokio::spawn(std::future::pending())),
        }
    }

    pub(super) fn hosts(&self) -> Vec<String> {
        addresses(self.dual_stack)
    }
    pub(super) async fn stop(mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }
}

pub(super) async fn inbound(
    mut socket: impl AsyncRead + AsyncWrite + Unpin,
    tx: UnboundedSender<Cmd>,
) -> io::Result<()> {
    let id = crypto::new_id();
    let first = timeout(Duration::from_secs(2), async {
        let len = socket.read_u32().await? as usize;
        if !(1..=wire::MAX_ENVELOPE_BYTES).contains(&len) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut frame = vec![0; len];
        socket.read_exact(&mut frame).await?;
        Ok::<_, io::Error>(frame)
    })
    .await??;
    let (reply, wait) = oneshot::channel();
    if tx
        .send(Cmd::DirectInbound(id.clone(), first, reply))
        .is_err()
    {
        return Ok(());
    }
    let Ok(Ok(lanes)) = wait.await else {
        return Ok(());
    };
    let emit = |frame, done| {
        tx.send(Cmd::DirectPeerFrame(id.clone(), frame, done))
            .is_ok()
    };
    let result = drive_connection(
        socket,
        lanes,
        emit,
        Duration::from_secs(10),
        Duration::from_secs(25),
    )
    .await;
    let _ = tx.send(Cmd::DirectPeerClosed(id));
    result
}

async fn listen(listener: TcpListener, tx: UnboundedSender<Cmd>) {
    let mut peers = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            socket = listener.accept() => match socket {
                Ok((socket, _)) => {
                    if socket.set_nodelay(true).is_ok() {
                        peers.spawn(inbound(socket, tx.clone()));
                    }
                }
                Err(err) => {
                    let _ = tx.send(Cmd::DirectFailed(err.to_string()));
                    return;
                }
            },
            _ = peers.join_next(), if !peers.is_empty() => {}
        }
    }
}

impl Actor {
    pub(super) async fn start_direct(&mut self) {
        let preferred = self.cfg.effective_direct_port();
        #[cfg(test)]
        let preferred = if self.cfg.direct_port == 0 {
            0
        } else {
            preferred
        };
        let result = bind_direct_port(preferred)
            .await
            .and_then(|listener| Ok((listener.local_addr()?, listener)));
        let (addr, listener) = match result {
            Ok(pair) => pair,
            Err(err) => return self.direct_failed(err.to_string()),
        };
        let port = addr.port();
        let guard = if cfg!(test) {
            None
        } else {
            crate::ios::bonjour::BonjourGuard::register(&self.mac_id, port)
        };
        let tx = self.cmd_tx.clone();
        self.server = Some(Server {
            port,
            dual_stack: addr.is_ipv6(),
            bonjour: guard.is_some(),
            task: AbortOnDropHandle::new(tokio::spawn(async move {
                let _guard = guard;
                listen(listener, tx).await;
            })),
        });
        self.connected = true;
        self.via = Some("direct".into());
        self.last_error = None;
        self.direct_retry = None;
        self.refresh_status();
    }

    pub(super) fn direct_failed(&mut self, error: String) {
        self.server = None;
        self.last_error = Some(error);
        self.connected = false;
        let delay = self
            .direct_retry
            .map_or(1, |(_, delay)| (delay * 2).min(30));
        self.direct_retry = Some((self.now() + delay * 1000, delay));
        for rt in self.rt.values_mut() {
            rt.peer_offline();
        }
        self.refresh_status();
    }

    pub(super) async fn direct_inbound(&mut self, id: String, frame: Vec<u8>) -> Result<Lanes, ()> {
        let (sender, lanes) = DirectSender::channels();
        let link = Direct {
            id,
            sender: Some(sender),
            _task: None,
        };
        let topic = wire::topic_up(&self.user, &self.mac_id);
        if let Some((phone, PhoneState::Active, plain, _)) = self.open_up(&topic, &frame) {
            if plain.t != t::HELLO {
                return Err(());
            }
            let hello: wire::Hello = serde_json::from_value(plain.b.clone()).map_err(|_| ())?;
            if hello.proto != wire::PROTO || !self.accept_up(&phone, &plain, PhoneState::Active) {
                return Err(());
            }
            let rt = self.rt.get_mut(&phone).unwrap();
            rt.page = None;
            rt.direct = Some(link);
            self.on_hello(&phone, hello).await;
        } else {
            self.direct_knock(link, &frame).await?;
        }
        Ok(lanes)
    }

    pub(super) async fn direct_frame(&mut self, id: &str, frame: &[u8]) {
        let topic = wire::topic_up(&self.user, &self.mac_id);
        let Some((phone, state, plain, blob)) = self.open_up(&topic, frame) else {
            return;
        };
        let allowed = match state {
            PhoneState::Active => {
                self.rt.get(&phone).is_some_and(|rt| rt.owns(id))
                    && !matches!(plain.t.as_str(), t::DIRECT_REQUEST | t::PAIR_DONE)
            }
            PhoneState::PendingConfirm => self
                .pairing
                .as_ref()
                .is_some_and(|p| p.accepted_link(&phone).is_some_and(|link| link.id == id)),
        };
        if allowed && self.accept_up(&phone, &plain, state) {
            self.dispatch(&phone, plain, blob, 0, false).await;
        }
    }

    pub(super) async fn peer_closed(&mut self, id: &str) {
        if self
            .pairing
            .as_ref()
            .and_then(|p| p.direct.as_ref())
            .is_some_and(|link| link.id == id)
        {
            // Approval names the ticket, so it must never outlive the socket that showed the SAS.
            self.pair_cancel().await;
            return;
        }
        if let Some(rt) = self.rt.values_mut().find(|rt| rt.owns(id)) {
            rt.peer_offline();
            self.refresh_status();
        }
    }
}

impl super::PhoneRt {
    fn owns(&self, id: &str) -> bool {
        self.direct.as_ref().is_some_and(|link| link.id == id)
    }
    pub(super) fn attach(&mut self, link: Direct) {
        self.direct = Some(link);
        self.online = true;
        self.foreground = true;
    }
    pub(super) fn peer_offline(&mut self) {
        self.direct = None;
        self.page = None;
        self.watches.clear();
        self.online = false;
        self.foreground = false;
        self.hello_at = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_listener_rejects_another_session_and_the_wrong_direction() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let key = [7; 32];
        let task = tokio::spawn(async move { accept(listener, &key, "current").await });
        for bad in [proof(&key, "other", 0), proof(&key, "current", 1)] {
            let mut peer = TcpStream::connect(addr).await.unwrap();
            peer.write_all(&bad).await.unwrap();
            assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
        }
        let mut peer = TcpStream::connect(addr).await.unwrap();
        peer.write_all(&proof(&key, "current", 0)).await.unwrap();
        let socket = task.await.unwrap().unwrap();
        assert_eq!(socket.peer_addr().unwrap(), peer.local_addr().unwrap());
    }
    use std::net::Ipv6Addr;

    #[test]
    fn only_local_routes_are_advertised() {
        assert!(advertise(Ipv4Addr::new(10, 0, 0, 1).into()));
        for ip in [
            "169.254.1.2",
            "100.64.0.1",
            "100.127.255.255",
            "fc00::1",
            "fd7a:115c:a1e0::1",
            "fdff::1",
        ] {
            assert!(advertise(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "192.0.2.1",
            "127.0.0.1",
            "100.63.255.255",
            "100.128.0.1",
            "::",
            "::1",
            "fe80::1",
            "2001:db8::1",
        ] {
            assert!(!advertise(ip.parse().unwrap()), "{ip}");
        }
    }

    #[tokio::test]
    async fn one_listener_serves_both_families() {
        let listener = bind_listener(0).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let _v4 = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        listener.accept().await.unwrap();
        if cfg!(unix) && TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).await.is_ok() {
            let _v6 = TcpStream::connect((Ipv6Addr::LOCALHOST, port))
                .await
                .unwrap();
            listener.accept().await.unwrap();
        }
    }

    async fn sockets() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (socket, _) = listener.accept().await.unwrap();
        (socket, peer)
    }

    #[tokio::test]
    async fn interactive_preempts_chunks_and_streams() {
        let (socket, mut peer) = tokio::io::duplex(64);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(run_connection(
            socket,
            move |event| {
                let Event::Connected(sender) = event else {
                    panic!()
                };
                sender.stream_sender().try_send(vec![3]).unwrap();
                sender.try_send_bulk(vec![2]).unwrap();
                sender.try_send_high(vec![1]).unwrap();
                tx.send(sender).is_ok()
            },
            Duration::from_secs(10),
            Duration::from_secs(25),
        ));
        let sender = rx.recv().await.unwrap();
        for expected in 1..=3 {
            assert_eq!(peer.read_u32().await.unwrap(), 1);
            assert_eq!(peer.read_u8().await.unwrap(), expected);
        }
        drop(sender);
        task.await.unwrap().unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn idle_heartbeats_are_skipped_and_silence_closes_the_link() {
        let (socket, mut peer) = tokio::io::duplex(4096);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(run_connection(
            socket,
            move |event| tx.send(event).is_ok(),
            Duration::from_millis(10),
            Duration::from_millis(250),
        ));
        let Some(Event::Connected(_sender)) = rx.recv().await else {
            panic!()
        };
        assert_eq!(peer.read_u32().await.unwrap(), 0);
        peer.write_all(&[0, 0, 0, 0, 0, 0, 0, 1, 42]).await.unwrap();
        let Some(Event::Frame(frame, done)) = rx.recv().await else {
            panic!()
        };
        assert_eq!(frame, [42]);
        done.send(()).unwrap();
        timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let mut remaining = vec![];
        peer.read_to_end(&mut remaining).await.unwrap();
        assert!(!remaining.is_empty() && remaining.iter().all(|b| *b == 0));
    }

    use super::super::{
        testkit::{Fixture, TestPhone, BASE_MS, USER},
        web_preview::Delivery,
        AssetPart,
    };
    use crate::ios::envelope::{self, Format, Opened, Plain, Scope};
    use serde_json::json;

    async fn run(
        fx: &Fixture,
        phone: &TestPhone,
        action: impl FnOnce(&mut Actor, &str) + Send + 'static,
    ) {
        let id = phone.phone_id.clone();
        let (tx, rx) = oneshot::channel();
        fx.gateway
            .cmd
            .send(Cmd::Run(Box::new(move |actor| {
                action(actor, &id);
                tx.send(()).unwrap();
            })))
            .unwrap();
        rx.await.unwrap();
    }

    // Bypass interface discovery so the actor can be tested on an offline machine.
    async fn connect<S: AsyncRead + AsyncWrite + Send + 'static>(
        fx: &Fixture,
        phone: &TestPhone,
        (socket, peer): (S, S),
    ) -> S {
        let (ready, mut wait) = mpsc::unbounded_channel();
        run(fx, phone, move |actor, phone| {
            let tx = actor.cmd_tx.clone();
            let id = phone.to_owned();
            let task = tokio::spawn(async move {
                let emit = |event| {
                    tx.send(Cmd::Direct(id.clone(), "test".into(), event))
                        .is_ok()
                };
                let _ = run_connection(
                    socket,
                    |event| {
                        let connected = matches!(event, Event::Connected(_));
                        let sent = emit(event);
                        if connected {
                            ready.send(()).unwrap();
                        }
                        sent
                    },
                    Duration::from_secs(10),
                    Duration::from_secs(25),
                )
                .await;
                emit(Event::Closed);
            });
            actor.rt.get_mut(phone).unwrap().direct = Some(Direct {
                id: "test".into(),
                sender: None,
                _task: Some(AbortOnDropHandle::new(task)),
            });
        })
        .await;
        wait.recv().await.unwrap();
        run(fx, phone, |actor, phone| {
            assert!(actor.direct_sender(phone).is_some())
        })
        .await;
        peer
    }

    async fn receive(
        peer: &mut (impl AsyncRead + Unpin),
        phone: &TestPhone,
        expected: &str,
    ) -> Plain {
        let packet = timeout(Duration::from_secs(3), async {
            let mut bytes = vec![0; peer.read_u32().await.unwrap() as usize];
            peer.read_exact(&mut bytes).await.unwrap();
            bytes
        })
        .await
        .expect(expected);
        let frame = envelope::parse_frame(&packet).unwrap();
        let topic = wire::topic_down(USER, &phone.phone_id);
        let opened = envelope::open_message(
            &phone.keys.as_ref().unwrap().m2p,
            Scope::Topic(&topic),
            &frame,
        )
        .unwrap();
        let plain = match opened {
            Opened::Message(plain) => plain,
            Opened::Blob { head, bytes } => {
                assert_eq!(bytes, [head.b["index"].as_u64().unwrap() as u8]);
                head
            }
        };
        assert_eq!(plain.t, expected);
        plain
    }

    #[test]
    fn direct_request_without_close_keeps_the_original_wire_shape() {
        let body = json!({"id": "test"});
        let request: wire::DirectRequest = serde_json::from_value(body.clone()).unwrap();
        assert!(!request.close);
        assert_eq!(serde_json::to_value(request).unwrap(), body);
    }

    #[tokio::test(start_paused = true)]
    async fn mqtt_close_targets_only_the_current_link_and_restores_broker_replies() {
        let fx = Fixture::new().await;
        let mut phone = fx.live_phone_with(|p| p.binary = true).await;
        let mut peer = connect(&fx, &phone, tokio::io::duplex(8192)).await;
        assert!(fx.gateway.state().await.unwrap().phones[0].direct);
        let page = wire::PreviewStart {
            id: crypto::new_id(),
            broker: false,
        };
        phone.send(&page).await;
        receive(&mut peer, &phone, t::PREVIEW_READY).await;

        phone
            .send(&wire::DirectRequest {
                id: crypto::new_id(),
                close: true,
            })
            .await;
        assert!(fx.gateway.state().await.unwrap().phones[0].direct);
        phone.send(&wire::Ping { t: 1 }).await;
        assert_eq!(receive(&mut peer, &phone, t::PONG).await.b["t"], 1);

        phone
            .send(&wire::DirectRequest {
                id: "test".into(),
                close: true,
            })
            .await;
        assert_eq!(phone.recv(t::PREVIEW_END).await.b["id"], page.id);
        assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
        let state = fx.gateway.state().await.unwrap();
        assert!(!state.phones[0].direct);
        assert!(serde_json::to_value(&state.phones[0])
            .unwrap()
            .get("direct")
            .is_none());
        phone.send(&wire::Ping { t: 2 }).await;
        assert_eq!(phone.recv(t::PONG).await.b["t"], 2);
    }

    #[tokio::test(start_paused = true)]
    async fn direct_takeover_suppresses_html_requests_and_pending_results() {
        use super::super::tests_assets::{asset_file, deliver_with_assets};

        let fx = Fixture::new().await;
        let mut phone = fx.live_phone_with(|p| p.binary = true).await;
        let mut asset = asset_file(fx.dir.path(), "page.html", b"<p>test</p>");
        asset.mime = "text/html".into();
        let get = wire::HtmlGet {
            asset_id: asset.asset_id.clone(),
            ticket: crypto::new_id(),
            ranges: vec![],
        };
        deliver_with_assets(&fx, "html", vec![asset]);
        phone.recv(t::REQUEST_NEW).await;

        // Hold both completions until the direct link takes over. The second range
        // runs past EOF, so preparation returns "changed" instead of a window.
        let (tx, mut pending) = mpsc::unbounded_channel();
        let mut request = get.clone();
        run(&fx, &phone, move |actor, phone| {
            let original = std::mem::replace(&mut actor.cmd_tx, tx);
            actor.on_html_get(phone, request.clone(), 100);
            request.ranges.push(wire::HtmlRange {
                start: 0,
                size: 100,
            });
            actor.on_html_get(phone, request, 100);
            actor.cmd_tx = original;
        })
        .await;
        let results = [pending.recv().await.unwrap(), pending.recv().await.unwrap()];
        let mut peer = connect(&fx, &phone, tokio::io::duplex(8192)).await;
        let before = fx.gateway.state().await.unwrap();
        fx.broker.record_trace();
        run(&fx, &phone, move |actor, phone| {
            actor.on_html_get(phone, get, 100);
            for cmd in results {
                let Cmd::Run(complete) = cmd else { panic!() };
                complete(actor);
            }
        })
        .await;
        fx.settle().await;
        peer.shutdown().await.unwrap();
        let mut bytes = Vec::new();
        peer.read_to_end(&mut bytes).await.unwrap();
        assert!(bytes.is_empty());
        assert!(fx.broker.trace().is_empty());
        assert_eq!(
            fx.gateway.state().await.unwrap().traffic_breakdown,
            before.traffic_breakdown
        );
    }

    #[tokio::test]
    async fn tcp_round_trip() {
        round_trip(sockets().await).await;
    }

    #[tokio::test(start_paused = true)]
    async fn encrypted_rpc_and_a_chunk_burst_leave_the_broker_untouched() {
        round_trip(tokio::io::duplex(8192)).await;
    }

    async fn round_trip<S: AsyncRead + AsyncWrite + Send + Unpin + 'static>(pair: (S, S)) {
        let fx = Fixture::new().await;
        let phone = fx.live_phone_with(|p| p.binary = true).await;
        let mut peer = connect(&fx, &phone, pair).await;
        fx.settle().await;
        let before = fx.gateway.state().await.unwrap();
        fx.broker.record_trace();
        let keys = phone.keys.as_ref().unwrap();
        let topic = wire::topic_up(USER, &fx.mac_id);
        for (ty, body, reply) in [
            (t::HELLO, json!({}), ""),
            (t::PAIR_DONE, json!({}), ""),
            (t::DIRECT_REQUEST, json!({}), ""),
            (
                t::ANSWER_SUBMIT,
                json!({"clientMsgId":"answer","requestId":"missing","action":"send"}),
                t::ANSWER_ACK,
            ),
            (
                t::NOTE_ACK_BATCH,
                json!({"clientMsgId":"batch","requestIds":["missing"]}),
                t::NOTE_ACK_BATCH_ACK,
            ),
            (
                t::UPLOAD_CHUNK,
                json!({"uploadId":"missing","index":0}),
                t::UPLOAD_ACK,
            ),
            (
                t::ASSET_GET,
                json!({"assetId":"missing","from":0,"count":1}),
                t::ASSET_ERROR,
            ),
            (t::ASSET_GET, json!({}), t::ERROR),
            (t::PING, json!({"t":0}), t::ERROR),
            (t::PING, json!({"t":42}), t::PONG),
        ] {
            let skewed = ty == t::PING && reply == t::ERROR;
            let plain = Plain::new(ty, body, if skewed { 0 } else { BASE_MS });
            let scope = Scope::Topic(&topic);
            let packet = if ty == t::UPLOAD_CHUNK {
                envelope::seal_blob(
                    &keys.p2m,
                    scope,
                    &phone.phone_id,
                    keys.kid,
                    &plain,
                    &[1, 2, 3],
                )
                .unwrap()
            } else {
                envelope::seal_plain_as(
                    &keys.p2m,
                    scope,
                    &phone.phone_id,
                    keys.kid,
                    &plain,
                    false,
                    Format::Binary,
                )
            };
            for _ in 0..if skewed { 1 } else { 2 } {
                peer.write_u32(packet.len() as u32).await.unwrap();
                peer.write_all(&packet).await.unwrap();
            }
            if !reply.is_empty() {
                let response = receive(&mut peer, &phone, reply).await;
                if skewed {
                    assert_eq!(response.b["code"], "clock_skew");
                }
            }
        }
        run(&fx, &phone, |actor, phone| {
            for i in 0..40 {
                assert!(actor.send_blob(
                    phone,
                    t::ASSET_CHUNK,
                    json!({"index":i}),
                    &[i],
                    Some(AssetPart::OriginalChunk)
                ));
            }
            assert!(actor.send_value(phone, t::REQUEST_NEW, json!({})));
            assert!(actor.send_value(phone, t::WATCH_FRAME, json!({})));
        })
        .await;
        receive(&mut peer, &phone, t::REQUEST_NEW).await;
        receive(&mut peer, &phone, t::WATCH_FRAME).await;
        for i in 0..40 {
            assert_eq!(
                receive(&mut peer, &phone, t::ASSET_CHUNK).await.b["index"],
                i
            );
        }
        let after = fx.gateway.state().await.unwrap();
        assert_eq!(before.traffic, after.traffic);
        assert_eq!(before.traffic_breakdown, after.traffic_breakdown);
        assert!(fx.broker.trace().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn sustained_preview_leaves_room_for_business_messages() {
        let fx = Fixture::new().await;
        let phone = fx.live_phone_with(|p| p.binary = true).await;
        let mut peer = connect(&fx, &phone, tokio::io::duplex(8192)).await;
        run(&fx, &phone, |actor, phone| {
            actor.start_page(
                phone,
                wire::PreviewStart {
                    id: crypto::new_id(),
                    broker: false,
                },
            );
        })
        .await;
        let ready = receive(&mut peer, &phone, t::PREVIEW_READY).await;
        let keys = phone.keys.as_ref().unwrap();
        let topic = wire::topic_up(USER, &fx.mac_id);
        for seq in 0..8193 {
            let head = Plain::new(
                t::PREVIEW_DATA,
                json!({"id": ready.b["id"], "seq": seq}),
                BASE_MS,
            );
            // Close a distinct stream on each frame without opening any local sockets.
            let mut record = [0; 10];
            record[..4].copy_from_slice(&(seq + 1u32).to_be_bytes());
            let packet = envelope::seal_blob(
                &keys.p2m,
                Scope::Topic(&topic),
                &phone.phone_id,
                keys.kid,
                &head,
                &record,
            )
            .unwrap();
            peer.write_u32(packet.len() as u32).await.unwrap();
            peer.write_all(&packet).await.unwrap();
        }
        let ping = Plain::new(t::PING, json!({"t":42}), BASE_MS);
        let packet = envelope::seal_plain(
            &keys.p2m,
            Scope::Topic(&topic),
            &phone.phone_id,
            keys.kid,
            &ping,
        );
        peer.write_u32(packet.len() as u32).await.unwrap();
        peer.write_all(&packet).await.unwrap();
        assert_eq!(receive(&mut peer, &phone, t::PONG).await.b["t"], 42);
        run(&fx, &phone, |actor, phone| {
            assert!(actor.rt[phone].page.is_some());
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn revoke_flushes_unpaired_over_mqtt_with_a_connected_direct_link() {
        let fx = Fixture::new().await;
        let mut phone = fx.live_phone_with(|p| p.binary = true).await;
        let mut peer = connect(&fx, &phone, tokio::io::duplex(8192)).await;
        assert!(fx.gateway.revoke(&phone.phone_id).await);
        phone.recv(t::UNPAIRED).await;
        assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
        assert!(fx.gateway.state().await.unwrap().phones.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn eof_ends_only_the_direct_session() {
        let fx = Fixture::new().await;
        let mut phone = fx.live_phone_with(|p| p.binary = true).await;
        let mut peer = connect(&fx, &phone, tokio::io::duplex(8192)).await;
        run(&fx, &phone, |actor, phone| {
            actor.start_page(
                phone,
                wire::PreviewStart {
                    id: crypto::new_id(),
                    broker: false,
                },
            );
        })
        .await;
        receive(&mut peer, &phone, t::PREVIEW_READY).await;
        peer.shutdown().await.unwrap();
        phone.recv(t::PREVIEW_END).await;
        phone.send(&wire::Ping { t: 42 }).await;
        assert_eq!(phone.recv(t::PONG).await.b["t"], 42);
        run(&fx, &phone, |actor, phone| {
            let rt = &actor.rt[phone];
            assert!(rt.direct.is_none() && rt.page.is_none() && actor.is_live(phone));
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn full_lane_ends_direct_preview_and_falls_back_without_going_offline() {
        let fx = Fixture::new().await;
        let mut phone = fx.live_phone_with(|p| p.binary = true).await;
        let _peer = connect(&fx, &phone, tokio::io::duplex(8192)).await;
        run(&fx, &phone, |actor, phone| {
            actor.start_page(
                phone,
                wire::PreviewStart {
                    id: crypto::new_id(),
                    broker: false,
                },
            );
            let sender = actor.direct_sender(phone).unwrap();
            for _ in 0..256 {
                sender.try_send_bulk(vec![1]).unwrap();
            }
            assert!(actor.send_value(phone, t::ASSET_CHUNK, json!({"index":256})));
            let rt = &actor.rt[phone];
            assert!(rt.direct.is_none() && rt.page.is_none() && actor.is_live(phone));
        })
        .await;
        phone.recv(t::PREVIEW_END).await;
        assert_eq!(phone.recv(t::ASSET_CHUNK).await.b["index"], 256);
    }

    #[tokio::test(start_paused = true)]
    async fn broker_page_data_stays_on_mqtt_and_hello_resets_both_transports() {
        let fx = Fixture::new().await;
        let mut phone = fx.live_phone_with(|p| p.binary = true).await;
        let _peer = connect(&fx, &phone, tokio::io::duplex(8192)).await;
        let (done, wait) = oneshot::channel();
        run(&fx, &phone, move |actor, phone| {
            let id = crypto::new_id();
            actor.start_page(
                phone,
                wire::PreviewStart {
                    id: id.clone(),
                    broker: true,
                },
            );
            actor.page_output(phone, wire::PreviewData { id, seq: 0 }, vec![42], done);
        })
        .await;
        assert!(matches!(wait.await, Ok(Delivery::Broker)));
        assert_eq!(phone.recv(t::PREVIEW_DATA).await.b["seq"], 0);
        phone.hello().await;
        run(&fx, &phone, |actor, phone| {
            let rt = &actor.rt[phone];
            assert!(rt.direct.is_none() && rt.page.is_none() && actor.is_live(phone));
        })
        .await;
    }
}
