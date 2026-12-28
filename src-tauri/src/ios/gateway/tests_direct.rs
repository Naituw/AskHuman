use super::testkit::{sample_ask, FakeAsk, FakePusher, TestHost, BASE_MS};
use super::*;
use crate::ios::store::PhoneKeys;
use crate::ios::wire::DIRECT_USER;
use serde_json::json;
use std::sync::atomic::AtomicUsize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

#[derive(Default)]
struct Calls(AtomicUsize);

#[async_trait]
impl BrokerTransport for Calls {
    async fn publish(&self, _: &str, _: Vec<u8>, _: bool) -> Result<(), String> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    async fn subscribe(&self, _: &str) -> Result<(), String> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    async fn unsubscribe(&self, _: &str) -> Result<(), String> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    async fn disconnect(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
    fn is_connected(&self) -> bool {
        false
    }
}

trait Stream: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Stream for T {}
type Socket = Box<dyn Stream>;

struct Server {
    memory: bool,
    gateway: IosGateway,
    calls: Arc<Calls>,
    pusher: Arc<FakePusher>,
    dir: tempfile::TempDir,
    port: u16,
}

impl Server {
    async fn start(memory: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let calls = Arc::new(Calls::default());
        let pusher = Arc::new(FakePusher::default());
        let gateway = IosGateway::start(GatewayDeps {
            cfg: IosChannelConfig {
                enabled: true,
                mode: if memory {
                    crate::config::IosTransportMode::Broker
                } else {
                    crate::config::IosTransportMode::Direct
                },
                direct_host: "mac.example".into(),
                relay_url: "https://relay.example".into(),
                ..Default::default()
            },
            store: Store::open_with(dir.path().into(), false),
            host: TestHost::new(),
            transport: calls.clone(),
            events: unbounded_channel().1,
            pusher: pusher.clone(),
        });
        if memory {
            gateway
                .cmd
                .send(Cmd::Run(Box::new(|actor| {
                    actor.cfg.mode = crate::config::IosTransportMode::Direct;
                    actor.user = DIRECT_USER.into();
                    actor.server = Some(local_transfer::Server::in_memory());
                    actor.connected = true;
                    actor.via = Some("direct".into());
                    actor.refresh_status();
                })))
                .unwrap();
        }
        let state = gateway.state().await.unwrap();
        assert!(state.connected, "{:?}", state.last_error);
        assert_eq!(state.via.as_deref(), Some("direct"));
        Self {
            memory,
            pusher,
            gateway,
            calls,
            dir,
            port: state.direct_port.unwrap(),
        }
    }
    async fn inspect<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Actor) -> T + Send + 'static,
    ) -> T {
        let (tx, rx) = oneshot::channel();
        self.gateway
            .cmd
            .send(Cmd::Run(Box::new(move |a| {
                let _ = tx.send(f(a));
            })))
            .unwrap();
        rx.await.unwrap()
    }
    async fn connect(&self) -> Socket {
        if self.memory {
            let (peer, socket) = tokio::io::duplex(8192);
            tokio::spawn(local_transfer::inbound(socket, self.gateway.cmd.clone()));
            Box::new(peer)
        } else {
            Box::new(TcpStream::connect(("127.0.0.1", self.port)).await.unwrap())
        }
    }
    async fn stop(self) {
        let state = self.gateway.state().await.unwrap();
        assert_eq!((state.traffic.bytes_in, state.traffic.bytes_out), (0, 0));
        assert!(state.traffic_breakdown.kinds.is_empty());
        self.gateway.shutdown().await;
        assert_eq!(self.calls.0.load(Ordering::Relaxed), 0);
    }
}

async fn write(socket: &mut Socket, bytes: &[u8]) {
    socket.write_u32(bytes.len() as u32).await.unwrap();
    socket.write_all(bytes).await.unwrap();
}
async fn read(socket: &mut Socket, key: &[u8; 32], topic: &str) -> (Plain, Vec<u8>) {
    let len = socket.read_u32().await.unwrap();
    let mut data = vec![0; len as usize];
    socket.read_exact(&mut data).await.unwrap();
    let frame = envelope::parse_frame(&data).unwrap();
    match envelope::open_message(key, Scope::Topic(topic), &frame).unwrap() {
        Opened::Message(p) => (p, vec![]),
        Opened::Blob { head, bytes } => (head, bytes),
    }
}

struct Phone {
    id: String,
    code: wire::PairCode,
    keys: PhoneKeys,
    ticket: [u8; 32],
    socket: Socket,
}
impl Phone {
    async fn knock(server: &Server) -> Self {
        let code =
            wire::PairCode::decode(&server.gateway.pair_start().await.unwrap().code).unwrap();
        Self::scan(server, code, crypto::new_id()).await
    }
    async fn scan(server: &Server, code: wire::PairCode, id: String) -> Self {
        let mut phone = Self::request(server, code, id).await;
        let topic = wire::topic_pair(DIRECT_USER, &phone.code.t);
        assert_eq!(
            read(&mut phone.socket, &phone.ticket, &topic).await.0.t,
            t::PAIR_PENDING
        );
        phone
    }
    async fn disconnect(&mut self) {
        self.socket.shutdown().await.unwrap();
        assert_eq!(self.socket.read(&mut [0]).await.unwrap(), 0);
    }
    async fn request(server: &Server, code: wire::PairCode, id: String) -> Self {
        assert!(code.dm && code.h.is_empty() && code.pw.is_empty());
        assert_eq!(code.u, DIRECT_USER);
        assert_eq!((code.p, code.w, code.dp), (0, 0, server.port));
        assert_eq!(code.df.as_deref(), Some("mac.example"));
        let secret = crypto::b64u_decode(&code.ts).unwrap().try_into().unwrap();
        let mac = crypto::b64u_decode(&code.ek).unwrap().try_into().unwrap();
        let pair = crypto::KeyPair::generate();
        let keys = crypto::derive_pair_keys(
            &pair.diffie_hellman(&mac).unwrap(),
            &crypto::PairContext {
                mac_id: &code.m,
                phone_id: &id,
                ticket_id: &code.t,
                ticket_secret: &secret,
                mac_public: &mac,
                phone_public: &pair.public,
            },
        );
        let ticket = crypto::ticket_key(&secret, &code.t);
        let topic = wire::topic_pair(DIRECT_USER, &code.t);
        let request = Plain::new(
            t::PAIR_REQUEST,
            json!({"phoneId":id,"name":"Phone","ek":crypto::b64u(&pair.public),"appVer":"1","proto":PROTO}),
            BASE_MS,
        );
        let mut socket = server.connect().await;
        write(
            &mut socket,
            &envelope::seal_plain(
                &ticket,
                Scope::Topic(&topic),
                &id,
                wire::KID_TICKET,
                &request,
            ),
        )
        .await;
        Self {
            id,
            code,
            keys: PhoneKeys::from_pair_keys(&keys),
            ticket,
            socket,
        }
    }
    async fn approve(&mut self, server: &Server) {
        server
            .gateway
            .pair_decision(&self.code.t, true)
            .await
            .unwrap();
        self.receive(t::PAIR_ACCEPT).await;
    }
    async fn paired(server: &Server) -> Self {
        let mut phone = Self::knock(server).await;
        phone.approve(server).await;
        phone
            .send(
                t::PAIR_DONE,
                json!({"name":"Phone","env":"dev","handle":"test","expiresAt":BASE_MS/1000+86400}),
                None,
            )
            .await;
        phone.hello().await;
        phone
    }
    async fn send(&mut self, ty: &str, body: Value, blob: Option<&[u8]>) {
        let plain = Plain::new(ty, body, BASE_MS);
        let topic = wire::topic_up(DIRECT_USER, &self.code.m);
        let scope = Scope::Topic(&topic);
        let bytes = match blob {
            Some(data) => {
                envelope::seal_blob(&self.keys.p2m, scope, &self.id, self.keys.kid, &plain, data)
                    .unwrap()
            }
            None => envelope::seal_plain(&self.keys.p2m, scope, &self.id, self.keys.kid, &plain),
        };
        write(&mut self.socket, &bytes).await;
    }
    async fn receive(&mut self, ty: &str) -> (Value, Vec<u8>) {
        let topic = wire::topic_down(DIRECT_USER, &self.id);
        loop {
            let (plain, data) = read(&mut self.socket, &self.keys.m2p, &topic).await;
            assert_ne!(plain.t, "traffic.usage");
            if plain.t == ty {
                return (plain.b, data);
            }
        }
    }
    async fn hello(&mut self) {
        self.hello_with(json!({})).await;
    }
    async fn hello_with(&mut self, extra: Value) {
        let nonce = crypto::new_msg_id();
        let mut body =
            json!({"nonce":nonce,"appVer":"1","proto":PROTO,"deviceName":"Phone","binary":true});
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        self.send(t::HELLO, body, None).await;
        let (ack, _) = self.receive(t::HELLO_ACK).await;
        assert_eq!(ack["nonce"], nonce);
        assert!(ack["caps"].get("trafficUsage").is_none());
        assert_eq!(ack["directPort"], self.code.dp);
        assert!(ack["directHosts"].is_array());
        assert_eq!(ack["directFixedHost"], "mac.example");
        for ty in [
            t::INBOX_SNAPSHOT,
            t::AGENTS_SNAPSHOT,
            t::FOLLOW_STATE,
            t::SLOT_STATE,
        ] {
            self.receive(ty).await;
        }
    }
}

#[tokio::test]
async fn tcp_invalid_first_frames_are_silent() {
    let server = Server::start(false).await;
    let fallback = local_transfer::bind_direct_port(server.port).await.unwrap();
    assert_ne!(fallback.local_addr().unwrap().port(), server.port);
    for len in [0, 4, wire::MAX_ENVELOPE_BYTES as u32 + 1] {
        let mut peer = server.connect().await;
        peer.write_u32(len).await.unwrap();
        if len == 4 {
            peer.write_all(b"junk").await.unwrap();
        }
        assert_eq!(
            timeout(Duration::from_secs(3), peer.read(&mut [0]))
                .await
                .unwrap()
                .unwrap(),
            0
        );
    }
    server.stop().await;
}

#[tokio::test]
async fn tcp_rejection_and_cancellation_drain_the_ticket_reply() {
    rejects(false).await;
}

async fn rejects(memory: bool) {
    timeout(Duration::from_secs(5), async {
        let server = Server::start(memory).await;
        for cancel in [false, true] {
            let mut phone = Phone::knock(&server).await;
            if cancel {
                server.gateway.pair_cancel();
            } else {
                server
                    .gateway
                    .pair_decision(&phone.code.t, false)
                    .await
                    .unwrap();
            }
            let topic = wire::topic_pair(DIRECT_USER, &phone.code.t);
            assert_eq!(
                read(&mut phone.socket, &phone.ticket, &topic).await.0.t,
                t::PAIR_REJECT
            );
            assert_eq!(phone.socket.read(&mut [0]).await.unwrap(), 0);
        }
        server.stop().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn tcp_pairing_reconnect_rpc_preview_and_revoke_without_mqtt() {
    round_trip(false).await;
}

#[tokio::test]
async fn direct_session_in_memory() {
    rejects(true).await;
    round_trip(true).await;
}

#[tokio::test(start_paused = true)]
async fn incomplete_first_frame_has_one_two_second_deadline() {
    let (mut peer, socket) = tokio::io::duplex(32);
    let (tx, mut rx) = unbounded_channel();
    let task = tokio::spawn(local_transfer::inbound(socket, tx));
    peer.write_u32(4).await.unwrap();
    tokio::task::yield_now().await;
    let start = tokio::time::Instant::now();
    tokio::time::advance(Duration::from_secs(1)).await;
    peer.write_u8(0).await.unwrap();
    let err = task.await.unwrap().unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
    assert!(start.elapsed() < Duration::from_secs(3));
    assert!(rx.recv().await.is_none());
    assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
}

async fn round_trip(memory: bool) {
    timeout(Duration::from_secs(10), async {
        let server = Server::start(memory).await;
        let mut peer = server.connect().await;
        write(&mut peer, b"invalid").await;
        assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
        let mut phone = Phone::knock(&server).await;
        let gateway = &server.gateway;
        phone.approve(&server).await;
        phone
            .send(t::PAIR_DONE, json!({"name":"Phone"}), None)
            .await;
        phone.hello().await;
        let state = gateway.state().await.unwrap();
        assert!(state.pairing.is_none() && state.phones[0].direct && state.phones[0].online);
        assert_eq!(state.phones[0].state, "active");
        let mut stranger = server.connect().await;
        let up = wire::topic_up(DIRECT_USER, &phone.code.m);
        let bad = envelope::seal_plain(
            &[0; 32],
            Scope::Topic(&up),
            &phone.id,
            phone.keys.kid,
            &Plain::new(t::HELLO, json!({}), BASE_MS),
        );
        write(&mut stranger, &bad).await;
        assert_eq!(stranger.read(&mut [0]).await.unwrap(), 0);
        let mut old = std::mem::replace(&mut phone.socket, server.connect().await);
        phone.hello().await;
        let mut remaining = Vec::new();
        old.read_to_end(&mut remaining).await.unwrap();
        phone.hello().await;
        assert!(gateway.state().await.unwrap().phones[0].online);
        for (ty, body, reply) in [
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
        ] {
            phone.send(ty, body, None).await;
            phone.receive(reply).await;
        }
        let asset = tests_assets::asset_file(server.dir.path(), "data.bin", b"payload");
        let (ask, view) = sample_ask("req");
        gateway.deliver(DeliverRequest {
            view,
            sink: requests::Sink::Ask(FakeAsk::new()),
            ask: Some(ask),
            deadline_ms: None,
            assets: vec![asset.clone()],
        });
        phone.receive(t::REQUEST_NEW).await;
        phone
            .send(
                t::ASSET_GET,
                json!({"assetId":asset.asset_id,"from":0,"count":1}),
                None,
            )
            .await;
        assert_eq!(phone.receive(t::ASSET_CHUNK).await.1, b"payload");
        let id = crypto::new_id();
        phone
            .send(t::PREVIEW_START, json!({"id":id,"broker":false}), None)
            .await;
        phone.receive(t::PREVIEW_READY).await;
        if !memory {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut data = 1u32.to_be_bytes().to_vec();
            data.extend(listener.local_addr().unwrap().port().to_be_bytes());
            data.extend(3u32.to_be_bytes());
            data.extend(b"GET");
            phone
                .send(t::PREVIEW_DATA, json!({"id":id,"seq":0}), Some(&data))
                .await;
            let (mut web, _) = listener.accept().await.unwrap();
            let mut request = [0; 3];
            web.read_exact(&mut request).await.unwrap();
            assert_eq!(&request, b"GET");
            web.write_all(b"OK").await.unwrap();
            assert_eq!(&phone.receive(t::PREVIEW_DATA).await.1[10..], b"OK");
        } else {
            phone
                .send(t::PREVIEW_DATA, json!({"id":id,"seq":1}), Some(b"gap"))
                .await;
            phone.receive(t::PREVIEW_END).await;
        }
        assert!(gateway.revoke(&phone.id).await);
        phone.receive(t::UNPAIRED).await;
        assert!(gateway.state().await.unwrap().phones.is_empty());
        server.stop().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn disconnected_pending_ticket_rejects_another_phone_and_stale_approval() {
    let server = Server::start(true).await;
    let mut first = Phone::knock(&server).await;
    first.disconnect().await;
    assert!(server.gateway.state().await.unwrap().pairing.is_none());
    let mut other = Phone::request(&server, first.code.clone(), crypto::new_id()).await;
    assert_eq!(other.socket.read(&mut [0]).await.unwrap(), 0);
    assert!(server
        .gateway
        .pair_decision(&first.code.t, true)
        .await
        .is_err());
    let state = server.gateway.state().await.unwrap();
    assert!(state.pairing.is_none() && state.phones.is_empty());
    server.stop().await;
}

#[tokio::test]
async fn accepted_disconnect_immediately_removes_the_unconfirmed_phone() {
    let server = Server::start(true).await;
    let mut phone = Phone::knock(&server).await;
    phone.approve(&server).await;
    assert_eq!(
        server.gateway.state().await.unwrap().phones[0].state,
        "pendingConfirm"
    );
    phone.disconnect().await;
    let state = server.gateway.state().await.unwrap();
    assert!(state.pairing.is_none() && state.phones.is_empty());
    server
        .inspect(move |a| assert!(a.store.keys(&phone.id).is_none()))
        .await;
    server.stop().await;
}

async fn replacement(server: &Server, old: &Phone) -> Phone {
    let info = server.gateway.pair_start().await.unwrap();
    let mut new = Phone::scan(
        server,
        wire::PairCode::decode(&info.code).unwrap(),
        old.id.clone(),
    )
    .await;
    new.approve(server).await;
    new
}

#[tokio::test(start_paused = true)]
async fn interrupted_repair_preserves_active_record_and_keys() {
    let server = Server::start(true).await;
    let mut old = Phone::paired(&server).await;
    let snapshot = |a: &mut Actor| {
        let phone = a.store.state.active_phones().next().unwrap();
        (
            phone.clone(),
            a.store.keys(&phone.phone_id).unwrap().clone(),
        )
    };
    let before = server.inspect(snapshot).await;
    for cancel in [true, false] {
        let mut new = replacement(&server, &old).await;
        assert_ne!(new.keys, old.keys);
        assert_eq!(server.inspect(snapshot).await, before);
        if cancel {
            server.gateway.pair_cancel();
        } else {
            new.disconnect().await;
        }
        assert!(server.gateway.state().await.unwrap().pairing.is_none());
        assert_eq!(server.inspect(snapshot).await, before);
    }
    old.socket = server.connect().await;
    old.hello().await;
    server.stop().await;
}

#[tokio::test]
async fn repair_restores_missing_keys_for_an_active_record() {
    let server = Server::start(true).await;
    let old = Phone::paired(&server).await;
    let id = old.id.clone();
    server
        .inspect(move |a| {
            a.store.delete_keys(&id);
            assert!(a.store.keys(&id).is_none());
            assert_eq!(a.store.state.phone(&id).unwrap().state, PhoneState::Active);
        })
        .await;
    let mut new = replacement(&server, &old).await;
    new.send(t::PAIR_DONE, json!({"name":"Recovered"}), None)
        .await;
    new.hello().await;
    server
        .inspect(move |a| {
            assert_eq!(a.store.keys(&new.id), Some(&new.keys));
            assert_eq!(
                a.store.state.phone(&new.id).unwrap().state,
                PhoneState::Active
            );
        })
        .await;
    server.stop().await;
}

#[tokio::test]
async fn preview_survives_a_hello_update_but_not_socket_replacement() {
    let server = Server::start(true).await;
    let mut phone = Phone::paired(&server).await;
    phone
        .send(
            t::PREVIEW_START,
            json!({"id":crypto::new_id(),"broker":false}),
            None,
        )
        .await;
    phone.receive(t::PREVIEW_READY).await;
    phone.hello_with(json!({"foreground":false})).await;
    let id = phone.id.clone();
    assert!(server.inspect(move |a| a.rt[&id].page.is_some()).await);
    let _old = std::mem::replace(&mut phone.socket, server.connect().await);
    phone.hello().await;
    assert!(
        server
            .inspect(move |a| a.rt[&phone.id].page.is_none())
            .await
    );
    server.stop().await;
}

#[tokio::test]
async fn repaired_phone_keeps_customization_and_reports_the_completed_ticket() {
    let server = Server::start(true).await;
    let old = Phone::paired(&server).await;
    server
        .inspect(|a| {
            let p = &mut a.store.state.phones[0];
            p.alias_name = Some("Travel".into());
            p.icon = Some("iphone".into());
            p.icon_override = Some("ipad".into());
            p.created_at = 123;
            a.store.save_state();
        })
        .await;
    let mut new = replacement(&server, &old).await;
    let before = server.gateway.state().await.unwrap();
    assert_eq!(before.last_paired_ticket.as_ref(), Some(&old.code.t));
    new.send(t::PAIR_DONE, json!({"name":"New phone"}), None)
        .await;
    new.hello().await;
    let state = server.gateway.state().await.unwrap();
    assert_eq!(state.phones.len(), 1);
    let p = &state.phones[0];
    assert_eq!(p.alias_name.as_deref(), Some("Travel"));
    assert_eq!(p.icon.as_deref(), Some("iphone"));
    assert_eq!(p.icon_override.as_deref(), Some("ipad"));
    assert_eq!(p.created_at, 123);
    let json = serde_json::to_value(state).unwrap();
    assert_eq!(json["lastPairedTicket"], new.code.t);
    assert_eq!(json["lastPairedPhoneName"], "New phone");
    server.stop().await;
}

#[tokio::test]
async fn direct_hello_cannot_read_a_saved_broker_ledger() {
    let server = Server::start(true).await;
    server
        .inspect(|a| {
            a.cfg.host = "broker.example".into();
            a.prepare_traffic();
            a.count_traffic(true, 1234, true);
            assert!(!a.traffic_records().is_empty());
        })
        .await;
    let mut phone = Phone::knock(&server).await;
    phone.approve(&server).await;
    phone
        .send(t::PAIR_DONE, json!({"name":"Phone"}), None)
        .await;
    phone.hello_with(json!({"trafficUsage":true})).await;
    phone
        .send("traffic.usage", json!({"records":[],"want":true}), None)
        .await;
    // The pong follows both the hello snapshots and any reply to the usage request.
    phone.send(t::PING, json!({"t":1}), None).await;
    phone.receive(t::PONG).await;
    assert_eq!(server.gateway.state().await.unwrap().traffic.bytes_in, 1234);
    server.gateway.shutdown().await;
    assert_eq!(server.calls.0.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn background_export_serves_assets_and_keeps_push_enabled() {
    let server = Server::start(true).await;
    let mut phone = Phone::paired(&server).await;
    phone.hello_with(json!({"foreground":false})).await;
    let id = phone.id.clone();
    server
        .inspect(move |a| {
            assert!(a.rt[&id].online && !a.rt[&id].foreground && !a.is_live(&id));
        })
        .await;
    let asset = tests_assets::asset_file(server.dir.path(), "export.bin", b"payload");
    let (ask, view) = sample_ask("background");
    server.gateway.deliver(DeliverRequest {
        view,
        sink: requests::Sink::Ask(FakeAsk::new()),
        ask: Some(ask),
        deadline_ms: None,
        assets: vec![asset.clone()],
    });
    phone
        .send(
            t::ASSET_GET,
            json!({"assetId":asset.asset_id,"from":0,"count":1}),
            None,
        )
        .await;
    assert_eq!(phone.receive(t::ASSET_CHUNK).await.1, b"payload");
    assert_eq!(server.pusher.count(), 1);
    phone.hello().await;
    assert!(server.gateway.state().await.unwrap().phones[0].foreground);
    server.stop().await;
}

#[tokio::test(start_paused = true)]
async fn blocked_writer_cannot_prevent_local_revocation() {
    let server = Server::start(true).await;
    let phone = Phone::paired(&server).await;
    let id = phone.id.clone();
    server
        .inspect(move |a| {
            // Exceed the duplex buffer without reading from the peer.
            a.direct_sender(&id)
                .unwrap()
                .try_send_high(vec![1; 16384])
                .unwrap();
        })
        .await;
    let start = tokio::time::Instant::now();
    assert!(server.gateway.revoke(&phone.id).await);
    assert!(start.elapsed() >= Duration::from_secs(2) && start.elapsed() < Duration::from_secs(3));
    assert!(server.gateway.state().await.unwrap().phones.is_empty());
    server.stop().await;
}

#[tokio::test]
async fn saturated_writer_delivers_unpaired_before_eof() {
    saturated_revoke(true).await;
}

#[tokio::test]
async fn tcp_saturated_writer_delivers_unpaired_before_eof() {
    saturated_revoke(false).await;
}

async fn saturated_revoke(memory: bool) {
    let server = Server::start(memory).await;
    let mut phone = Phone::paired(&server).await;
    phone.send(t::PING, json!({"t":0}), None).await;
    phone.receive(t::PONG).await;
    let id = phone.id.clone();
    // Queue both commands before the current-thread runtime can schedule the writer.
    server
        .gateway
        .cmd
        .send(Cmd::Run(Box::new(move |a| {
            for i in 0..256 {
                assert!(a.send(&id, &wire::Pong { t: i }));
            }
            assert!(a
                .direct_sender(&id)
                .unwrap()
                .try_send_high(vec![0])
                .is_err());
        })))
        .unwrap();
    let id = phone.id.clone();
    let (removed, ()) = tokio::join!(biased; server.gateway.revoke(&id), async {
        for i in 0..256 {
            assert_eq!(phone.receive(t::PONG).await.0["t"], i);
        }
        phone.receive(t::UNPAIRED).await;
        assert_eq!(phone.socket.read(&mut [0]).await.unwrap(), 0);
    });
    assert!(removed && server.gateway.state().await.unwrap().phones.is_empty());
    server.stop().await;
}

#[tokio::test(start_paused = true)]
async fn direct_background_push_delivers_and_adapts_idle_timeout() {
    let server = Server::start(true).await;
    let mut phone = Phone::paired(&server).await;

    // Transition into deferred background push mode over the existing direct link.
    let nonce = crypto::new_msg_id();
    phone
        .send(
            t::HELLO,
            json!({
                "nonce": nonce,
                "appVer": "1",
                "proto": PROTO,
                "deviceName": "Android",
                "platform": "android",
                "foreground": false,
                "bgMqttPush": true,
                "deferSync": true,
                "binary": true
            }),
            None,
        )
        .await;
    let (ack, _) = phone.receive(t::HELLO_ACK).await;
    assert_eq!(ack["nonce"], nonce);
    assert_eq!(ack["syncDeferred"], true);
    assert_eq!(ack["caps"]["bgMqttPush"], true);

    // Stay silent for 100s (well beyond the 25s foreground timeout) and verify the link stays alive.
    tokio::time::advance(Duration::from_secs(100)).await;
    tokio::task::yield_now().await;
    assert!(server.gateway.state().await.unwrap().phones[0].online);

    // A new Ask request notifies over the direct background connection via push.deliver.
    let (ask, view) = sample_ask("bg-direct");
    server.gateway.deliver(DeliverRequest {
        view,
        sink: requests::Sink::Ask(FakeAsk::new()),
        ask: Some(ask),
        deadline_ms: None,
        assets: vec![],
    });
    let (deliver, _) = phone.receive(t::PUSH_DELIVER).await;
    assert_eq!(deliver["payload"]["rid"], "bg-direct");
    let event_id = deliver["eventId"].as_str().unwrap().to_string();
    phone
        .send(t::PUSH_ACK, json!({"eventId": event_id}), None)
        .await;

    // Returning to foreground restores full sync and tightens idle timeout back to 25s.
    phone
        .hello_with(json!({"foreground": true, "bgMqttPush": true, "deferSync": false}))
        .await;
    // Drain trailing snapshots (away/marks) before testing the silent foreground read timeout.
    phone.send(t::PING, json!({"t": 1}), None).await;
    phone.receive(t::PONG).await;
    assert!(server.gateway.state().await.unwrap().phones[0].foreground);
    tokio::time::advance(Duration::from_secs(30)).await;
    // Drain any 10s keepalive headers until EOF confirms the 25s foreground read timeout fired.
    let mut buf = Vec::new();
    phone.socket.read_to_end(&mut buf).await.unwrap();
    assert!(buf.iter().all(|&b| b == 0));
    server.stop().await;
}

#[tokio::test]
async fn direct_foreground_to_background_pushes_unacked_request() {
    let server = Server::start(true).await;
    let mut phone = Phone::paired(&server).await;

    // Receive a request while in foreground without sending request.ack.
    let (ask, view) = sample_ask("unacked-fg");
    server.gateway.deliver(DeliverRequest {
        view,
        sink: requests::Sink::Ask(FakeAsk::new()),
        ask: Some(ask),
        deadline_ms: None,
        assets: vec![],
    });
    phone.receive(t::REQUEST_NEW).await;

    // Move to background persistent direct mode; the unacked request should push immediately.
    let nonce = crypto::new_msg_id();
    phone
        .send(
            t::HELLO,
            json!({
                "nonce": nonce,
                "appVer": "1",
                "proto": PROTO,
                "deviceName": "Android",
                "platform": "android",
                "foreground": false,
                "bgMqttPush": true,
                "deferSync": true,
                "binary": true
            }),
            None,
        )
        .await;
    let (ack, _) = phone.receive(t::HELLO_ACK).await;
    assert_eq!(ack["syncDeferred"], true);
    let (deliver, _) = phone.receive(t::PUSH_DELIVER).await;
    assert_eq!(deliver["payload"]["rid"], "unacked-fg");
    server.stop().await;
}
