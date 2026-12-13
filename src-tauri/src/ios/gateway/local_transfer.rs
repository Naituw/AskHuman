//! A single-use listener per paired phone. MQTT carries the rendezvous secret over the
//! authenticated session. The socket only carries sealed transfer frames, never raw URLs.
use super::{crypto, t, wire, Actor, Cmd, Duration, PhoneState, UnboundedSender};
use std::{io, net::Ipv4Addr};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot},
    time::timeout,
};
use tokio_util::task::AbortOnDropHandle;

pub(super) struct Direct {
    id: String,
    sender: Option<mpsc::Sender<Vec<u8>>>,
    _task: AbortOnDropHandle<()>,
}

pub(crate) enum Event {
    Offer(wire::DirectOffer),
    Connected(mpsc::Sender<Vec<u8>>),
    Frame(Vec<u8>, oneshot::Sender<()>),
    Closed,
}

#[cfg(unix)]
fn addresses() -> Vec<String> {
    let mut list = std::ptr::null_mut();
    let mut hosts = Vec::new();
    // SAFETY: getifaddrs owns the linked list until freeifaddrs. Only IPv4 socket
    // addresses have the sockaddr_in layout. Copy the addresses before releasing it.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return hosts;
        }
        let mut node = list;
        while !node.is_null() {
            let iface = &*node;
            let addr = iface.ifa_addr;
            if !addr.is_null()
                && (*addr).sa_family as i32 == libc::AF_INET
                && iface.ifa_flags as i32 & libc::IFF_UP != 0
            {
                let ip = Ipv4Addr::from(
                    (*addr.cast::<libc::sockaddr_in>())
                        .sin_addr
                        .s_addr
                        .to_ne_bytes(),
                );
                if ip.is_private()
                    || ip.is_link_local()
                    || ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1])
                {
                    hosts.push(ip.to_string());
                }
            }
            node = iface.ifa_next;
        }
        libc::freeifaddrs(list);
    }
    hosts.sort();
    hosts.dedup();
    hosts
}

#[cfg(not(unix))]
fn addresses() -> Vec<String> {
    // Connecting a UDP socket selects the outbound interface without sending a packet.
    let addr = std::net::UdpSocket::bind("0.0.0.0:0").and_then(|s| {
        s.connect("192.0.2.1:9")?;
        s.local_addr()
    });
    addr.into_iter()
        .filter_map(|a| match a.ip() {
            std::net::IpAddr::V4(ip) if ip.is_private() => Some(ip.to_string()),
            _ => None,
        })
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
    let hosts = addresses();
    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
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
    let socket = timeout(Duration::from_secs(6), accept(listener, &secret, id)).await??;
    let (mut reader, mut writer) = socket.into_split();
    let (send, mut recv) = mpsc::channel::<Vec<u8>>(16);
    if !emit(Event::Connected(send)) {
        return Ok(());
    }
    writer.write_all(&proof(&secret, id, 1)).await?;
    let incoming = async {
        loop {
            let n = reader.read_u32().await? as usize;
            if n == 0 || n > wire::MAX_ENVELOPE_BYTES {
                return Ok(());
            }
            let mut data = vec![0; n];
            reader.read_exact(&mut data).await?;
            let (done, wait) = oneshot::channel();
            if !emit(Event::Frame(data, done)) || wait.await.is_err() {
                return Ok(());
            }
        }
    };
    let outgoing = async {
        while let Some(frame) = recv.recv().await {
            writer.write_u32(frame.len() as u32).await?;
            writer.write_all(&frame).await?;
        }
        Ok(())
    };
    tokio::select! { result=incoming=>result, result=outgoing=>result }
}

impl Actor {
    pub(super) fn request_direct(&mut self, phone: &str, req: wire::DirectRequest) {
        if !self.phone_takes_binary(phone)
            || self.mac_receiver(phone).is_some()
            || !crypto::is_valid_id(&req.id)
        {
            return;
        }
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
            _task: AbortOnDropHandle::new(task),
        });
    }

    pub(super) fn direct_sender(&self, phone: &str) -> Option<&mpsc::Sender<Vec<u8>>> {
        self.rt.get(phone)?.direct.as_ref()?.sender.as_ref()
    }

    pub(super) fn on_direct(&mut self, phone: &str, id: &str, event: Event) {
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
                rt.direct = None;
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
                } else if rt.page.as_ref().is_some_and(|p| !p.broker) {
                    self.end_page(phone);
                }
            }
            Event::Frame(bytes, done) => {
                let topic = wire::topic_up(&self.user, &self.mac_id);
                if let Some((sender, PhoneState::Active, head, Some(data))) =
                    self.open_up(&topic, &bytes)
                {
                    let now = self.now();
                    if sender == phone
                        && head.ts.abs_diff(now) <= wire::CLOCK_SKEW_MS as u64
                        && self.rt.get_mut(phone).unwrap().dedup.insert(&head.i, now)
                    {
                        match head.t.as_str() {
                            t::UPLOAD_CHUNK => {
                                if let Ok(msg) = serde_json::from_value(head.b) {
                                    self.on_upload_chunk(phone, msg, Some(data));
                                }
                            }
                            t::PREVIEW_DATA => {
                                if let Ok(msg) = serde_json::from_value(head.b) {
                                    self.page_input(phone, msg, &data, false);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                let _ = done.send(());
            }
        }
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
}
