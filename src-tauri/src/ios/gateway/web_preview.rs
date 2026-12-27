//! The phone authorizes each port in its authenticated preview proxy. Only a port
//! crosses the wire: the destination on this side is always the loopback interface.
use super::{crypto, t, wire, Actor, Cmd, Duration, Msg, UnboundedSender};
use std::{
    collections::HashMap,
    io,
    net::{Ipv4Addr, Ipv6Addr},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::{mpsc, oneshot},
    time::timeout,
};
use tokio_util::task::AbortOnDropHandle;

pub(crate) enum Delivery {
    Broker,
    Direct(mpsc::Sender<Vec<u8>>, Vec<u8>),
}

const HEADER: usize = 10;
const READ: usize = 32 * 1024;
const MAX_STREAMS: usize = 64;

pub(super) struct Page {
    id: String,
    pub(super) broker: bool,
    next: u64,
    streams: HashMap<u32, Stream>,
    output: mpsc::Sender<Part>,
    _worker: AbortOnDropHandle<()>,
}
struct Stream {
    write: mpsc::Sender<Vec<u8>>,
    _task: AbortOnDropHandle<()>,
}
struct Part {
    stream: u32,
    data: Vec<u8>,
}

impl Part {
    fn append(self, buf: &mut Vec<u8>) {
        buf.extend(self.stream.to_be_bytes());
        buf.extend(0u16.to_be_bytes());
        buf.extend((self.data.len() as u32).to_be_bytes());
        buf.extend(self.data);
    }
}

async fn forward(
    port: u16,
    mut input: mpsc::Receiver<Vec<u8>>,
    id: u32,
    tx: &mpsc::Sender<Part>,
) -> io::Result<()> {
    let targets = [
        (Ipv4Addr::LOCALHOST, port).into(),
        (Ipv6Addr::LOCALHOST, port).into(),
    ];
    let socket = timeout(Duration::from_secs(5), TcpStream::connect(&targets[..])).await??;
    socket.set_nodelay(true)?;
    let (mut reader, mut writer) = socket.into_split();
    let upload = async {
        while let Some(bytes) = input.recv().await {
            writer.write_all(&bytes).await?;
        }
        Ok(())
    };
    let download = async {
        let mut buf = vec![0; READ];
        loop {
            let n = reader.read(&mut buf).await?;
            if n == 0
                || tx
                    .send(Part {
                        stream: id,
                        data: buf[..n].to_vec(),
                    })
                    .await
                    .is_err()
            {
                return Ok(());
            }
        }
    };
    tokio::select! {result=upload=>result,result=download=>result}
}

impl Page {
    fn new(
        phone: String,
        start: wire::PreviewStart,
        cmd: UnboundedSender<Cmd>,
        outbox: super::Outbox,
    ) -> Self {
        let (output, mut rx) = mpsc::channel::<Part>(64);
        let broker = start.broker;
        let id = start.id.clone();
        let worker = tokio::spawn(async move {
            let mut seq = 0;
            while let Some(part) = rx.recv().await {
                let mut bytes = Vec::new();
                part.append(&mut bytes);
                // Batch only what is already waiting. Do not make a small response wait for a timer.
                while bytes.len() + HEADER + READ <= wire::ASSET_CHUNK_BYTES {
                    let Ok(part) = rx.try_recv() else { break };
                    part.append(&mut bytes);
                }
                let head = wire::PreviewData {
                    id: id.clone(),
                    seq,
                };
                let (done, wait) = oneshot::channel();
                if cmd
                    .send(Cmd::PageOutput(phone.clone(), head, bytes, done))
                    .is_err()
                {
                    break;
                }
                // Keep the actor responsive while a socket or the broker is backpressured.
                match wait.await {
                    Ok(Delivery::Broker) => outbox.flush().await,
                    Ok(Delivery::Direct(sender, packet)) => {
                        if sender.send(packet).await.is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
                seq += 1;
            }
        });
        Self {
            id: start.id,
            broker,
            next: 0,
            streams: HashMap::new(),
            output,
            _worker: AbortOnDropHandle::new(worker),
        }
    }

    fn open(&mut self, stream: u32, port: u16) -> bool {
        if self.streams.len() >= MAX_STREAMS || self.streams.contains_key(&stream) {
            return false;
        }
        let (write, rx) = mpsc::channel(32);
        let tx = self.output.clone();
        let task = tokio::spawn(async move {
            let _ = forward(port, rx, stream, &tx).await;
            let _ = tx
                .send(Part {
                    stream,
                    data: vec![],
                })
                .await;
        });
        self.streams.insert(
            stream,
            Stream {
                write,
                _task: AbortOnDropHandle::new(task),
            },
        );
        true
    }

    // Each record is [stream:u32, openPort:u16, size:u32, bytes...] in network order.
    // Port zero continues an existing stream. Zero payload with port zero closes it.
    fn receive(&mut self, seq: u64, mut bytes: &[u8]) -> bool {
        if seq < self.next {
            return true;
        }
        if seq > self.next {
            return false;
        }
        self.next += 1;
        while bytes.len() >= HEADER {
            let stream = u32::from_be_bytes(bytes[..4].try_into().unwrap());
            let port = u16::from_be_bytes(bytes[4..6].try_into().unwrap());
            let len = u32::from_be_bytes(bytes[6..10].try_into().unwrap()) as usize;
            bytes = &bytes[HEADER..];
            if stream == 0 || len > bytes.len() {
                return false;
            }
            if port != 0 && !self.open(stream, port) {
                return false;
            }
            if len == 0 && port == 0 {
                self.streams.remove(&stream);
            }
            if len != 0 {
                if let Some(s) = self.streams.get(&stream) {
                    if s.write.try_send(bytes[..len].to_vec()).is_err() {
                        return false;
                    }
                }
            }
            bytes = &bytes[len..];
        }
        bytes.is_empty()
    }
}

impl Actor {
    pub(super) fn start_page(&mut self, phone: &str, mut start: wire::PreviewStart) {
        if self.cfg.mode.is_direct() {
            start.broker = false;
        }
        if !self.phone_takes_binary(phone)
            || self.mac_receiver(phone).is_some()
            || !crypto::is_valid_id(&start.id)
        {
            return;
        }
        if !start.broker && self.direct_sender(phone).is_none() {
            self.send(phone, &wire::PreviewEnd { id: start.id });
            return;
        }
        self.end_page(phone);
        let ready = wire::PreviewReady {
            id: start.id.clone(),
        };
        let page = Page::new(
            phone.to_owned(),
            start,
            self.cmd_tx.clone(),
            self.outbox.clone(),
        );
        self.rt.get_mut(phone).unwrap().page = Some(page);
        self.send(phone, &ready);
    }

    pub(super) fn page_input(
        &mut self,
        phone: &str,
        head: wire::PreviewData,
        bytes: &[u8],
        broker: bool,
    ) {
        let Some(page) = self.rt.get_mut(phone).and_then(|rt| rt.page.as_mut()) else {
            return;
        };
        if page.id == head.id && (page.broker != broker || !page.receive(head.seq, bytes)) {
            self.end_page(phone)
        }
    }

    fn send_broker_preview(&mut self, phone: &str, head: &wire::PreviewData, bytes: &[u8]) -> bool {
        self.sealed_blob(phone, t::PREVIEW_DATA, head.to_value(), bytes)
            .is_some_and(|(topic, frame)| self.queue_down(topic, t::PREVIEW_DATA, frame, None))
    }

    pub(super) fn page_output(
        &mut self,
        phone: &str,
        head: wire::PreviewData,
        bytes: Vec<u8>,
        done: oneshot::Sender<Delivery>,
    ) {
        let Some(page) = self.rt.get(phone).and_then(|rt| rt.page.as_ref()) else {
            return;
        };
        if page.id != head.id {
            return;
        }
        if page.broker {
            if self.send_broker_preview(phone, &head, &bytes) {
                let _ = done.send(Delivery::Broker);
                return;
            }
        } else if let Some(sender) = self.direct_sender(phone) {
            if let Some((_, packet)) =
                self.sealed_blob(phone, t::PREVIEW_DATA, head.to_value(), &bytes)
            {
                let _ = done.send(Delivery::Direct(sender.stream_sender(), packet));
                return;
            }
        }
        self.end_page(phone);
    }

    pub(super) fn close_page(&mut self, phone: &str, end: wire::PreviewEnd) {
        if let Some(rt) = self.rt.get_mut(phone) {
            if rt.page.as_ref().is_some_and(|p| p.id == end.id) {
                rt.page = None;
            }
        }
    }
    pub(super) fn end_page(&mut self, phone: &str) {
        if let Some(page) = self.rt.get_mut(phone).and_then(|rt| rt.page.take()) {
            self.send(
                phone,
                &wire::PreviewEnd {
                    id: page.id.clone(),
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testkit::Fixture;
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn broker_redelivery_is_ignored_but_a_sequence_gap_ends_the_page() {
        use super::super::testkit::{BASE_MS, USER};
        use crate::ios::envelope::{self, Plain, Scope};

        let fx = Fixture::new().await;
        let mut phone = fx.live_phone_with(|p| p.binary = true).await;
        let id = crypto::new_id();
        phone
            .send(&wire::PreviewStart {
                id: id.clone(),
                broker: true,
            })
            .await;
        phone.recv(t::PREVIEW_READY).await;
        let topic = wire::topic_up(USER, &fx.mac_id);
        for seq in [0, 0, 1, 3] {
            let keys = phone.keys.as_ref().unwrap();
            let head = Plain::new(
                t::PREVIEW_DATA,
                wire::PreviewData {
                    id: id.clone(),
                    seq,
                }
                .to_value(),
                BASE_MS,
            );
            let packet = envelope::seal_blob(
                &keys.p2m,
                Scope::Topic(&topic),
                &phone.phone_id,
                keys.kid,
                &head,
                &[0, 0, 0, 1, 0, 0, 0, 0, 0, 0],
            )
            .unwrap();
            phone.send_raw_up(packet).await;
            if seq != 3 {
                assert!(!phone.gets(t::PREVIEW_END, Duration::from_millis(20)).await);
            }
        }
        assert_eq!(phone.recv(t::PREVIEW_END).await.b["id"], id);
    }

    #[tokio::test(start_paused = true)]
    async fn a_missing_direct_link_never_becomes_a_broker_page() {
        let fx = Fixture::new().await;
        let mut phone = fx.live_phone_with(|p| p.binary = true).await;
        let start = wire::PreviewStart {
            id: crypto::new_id(),
            broker: false,
        };
        phone.send(&start).await;
        let end: wire::PreviewEnd = phone.recv_body(t::PREVIEW_END).await;
        assert_eq!(end.id, start.id);

        let page = wire::PreviewStart {
            id: crypto::new_id(),
            broker: true,
        };
        phone.send(&page).await;
        let ready: wire::PreviewReady = phone.recv_body(t::PREVIEW_READY).await;
        assert_eq!(ready.id, page.id);
        phone.send(&wire::PreviewEnd { id: start.id }).await;
        let next = wire::PreviewStart {
            id: crypto::new_id(),
            broker: true,
        };
        phone.send(&next).await;
        let end: wire::PreviewEnd = phone.recv_body(t::PREVIEW_END).await;
        assert_eq!(end.id, page.id);
        let ready: wire::PreviewReady = phone.recv_body(t::PREVIEW_READY).await;
        assert_eq!(ready.id, next.id);
    }
}
