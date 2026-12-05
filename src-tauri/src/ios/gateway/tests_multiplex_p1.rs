use super::{testkit::*, Cmd, Host, IosGateway};
use crate::ios::{
    crypto,
    envelope::{self, Plain, Scope},
    multiplex::{invite::*, store::*, wire::*},
    store::{PhoneKeys, Store},
    transport::{BrokerTransport, LoopbackBroker},
    wire::{self, Msg, CLOCK_SKEW_MS, KID_PAIR, KID_TICKET},
};
use std::{collections::BTreeMap, time::Duration};
use tokio::time::Instant;

/// Real gateway actors with separate disks, one broker and one virtual wall clock.
struct TestMultiplex {
    start: Instant,
    broker: LoopbackBroker,
    nodes: BTreeMap<String, Fixture>,
    phones: BTreeMap<String, TestPhone>,
    prior_output: String,
}

impl TestMultiplex {
    async fn new(names: &[&str]) -> Self {
        Self::new_with_network(names, true).await
    }
    async fn new_with_network(names: &[&str], online: bool) -> Self {
        let mut net = Self {
            start: Instant::now(),
            broker: LoopbackBroker::new(),
            nodes: BTreeMap::new(),
            phones: BTreeMap::new(),
            prior_output: String::new(),
        };
        net.broker.record_trace();
        for name in names {
            net.add(name, None, online).await;
        }
        net
    }

    async fn add(&mut self, name: &str, identity: Option<&str>, online: bool) {
        let dir = tempfile::tempdir().unwrap();
        if let Some(id) = identity {
            let mut store = Store::open_with(dir.path().to_owned(), false);
            store.state.mac_id = id.into();
            store.save_state_checked().unwrap();
        }
        self.nodes.insert(
            name.into(),
            Fixture::build_with_network(
                dir,
                self.broker.clone(),
                TestHost::at(name, self.start),
                online,
            )
            .await,
        );
    }

    async fn phone(&mut self, name: &str, mac: &str) {
        self.phones
            .insert(name.into(), self.nodes[mac].live_phone().await);
    }

    fn mac(&self, name: &str) -> &IosGateway {
        &self.nodes[name].gateway
    }

    fn disk(&self, name: &str) -> Store {
        Store::open_with(self.nodes[name].dir.path().to_owned(), false)
    }

    async fn settle(&self) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    async fn settle_until(&self, ready: impl Fn() -> bool) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !ready() {
                self.settle().await;
            }
        })
        .await
        .expect("broker deliveries settled before virtual deadline");
    }

    fn offline(&self, name: &str) {
        let client = if let Some(phone) = self.phones.get(name) {
            format!("phone-{}", phone.phone_id)
        } else {
            format!("mac-{}", self.nodes[name].mac_id)
        };
        self.broker.drop_connection(&client);
    }
    async fn online(&self, name: &str) {
        if let Some(phone) = self.phones.get(name) {
            phone.reconnect().await;
        } else {
            self.nodes[name].transport.reconnect();
        }
    }
    async fn only_online(&self, name: &str) {
        for other in self
            .nodes
            .keys()
            .chain(self.phones.keys())
            .filter(|n| *n != name)
        {
            self.offline(other);
        }
        self.online(name).await;
        self.settle().await;
    }

    /// Discard the actor and the entire host. Only its private directory survives.
    async fn restart(&mut self, name: &str) {
        let was_online = self.nodes[name].transport.is_connected();
        self.offline(name);
        let old = self.nodes.remove(name).unwrap();
        self.prior_output.push_str(&Self::public_output(&old).await);
        old.gateway.cmd.send(Cmd::Crash).unwrap();
        old.gateway.cmd.closed().await;
        let fresh = Fixture::build_with_network(
            old.dir,
            self.broker.clone(),
            TestHost::at(name, self.start),
            was_online,
        )
        .await;
        self.nodes.insert(name.into(), fresh);
    }

    fn retained(&self, ticket: &str, phase: MacPairPhase, claim: &str) -> Option<Vec<u8>> {
        self.broker
            .retained(&topic_mac_pair(USER, ticket, phase, claim))
    }

    async fn public_output(node: &Fixture) -> String {
        let mut output = format!("{:?}", node.gateway.state().await.unwrap());
        output.push_str(&std::fs::read_to_string(node.dir.path().join("state.json")).unwrap());
        if let Ok(state) = std::fs::read_to_string(node.dir.path().join("multiplex_state.json")) {
            output.push_str(&state);
        }
        output.push_str(&format!("{:?}", node.host.traces.lock().unwrap()));
        output
    }

    async fn assert_private(&self, code: &InviteCode, keys: &[PhoneKeys], private: &[[u8; 32]]) {
        let mut public = format!("{code:?}{}", self.prior_output);
        for node in self.nodes.values() {
            public.push_str(&Self::public_output(node).await);
        }
        for (topic, body) in self.broker.trace() {
            public.push_str(&topic);
            public.push_str(&String::from_utf8_lossy(&body));
        }
        assert!(
            !public.contains(&code.encode()),
            "invite code in public output"
        );
        let secret = key_bytes(&code.ts).unwrap();
        for bytes in std::iter::once(&secret)
            .chain(private.iter())
            .chain(keys.iter().flat_map(|k| [&k.m2p, &k.p2m]))
        {
            for encoding in [
                crypto::b64u(bytes),
                crypto::hex_lower(bytes),
                format!("{bytes:?}"),
                serde_json::to_string(bytes).unwrap(),
            ] {
                assert!(
                    !public.contains(&encoding),
                    "secret in public state or trace"
                );
            }
        }
    }

    async fn request(&self, h: &str, o: &str) -> (InviteCode, JoinRecord) {
        let code = self.mac(h).mac_invite_start().await.unwrap();
        let join = self.mac(o).mac_join(&code.encode()).await.unwrap();
        self.settle_until(|| self.disk(h).mesh.invites[&code.t].stage == InviteStage::Requested)
            .await;
        (code, join)
    }
    async fn pair(&self, h: &str, o: &str) -> (InviteCode, JoinRecord) {
        let (code, join) = self.request(h, o).await;
        self.mac(h)
            .mac_decide(&code.t, &join.claim_id, true)
            .await
            .unwrap();
        self.settle_until(|| self.disk(h).mesh.invites[&code.t].stage == InviteStage::Done)
            .await;
        (code, join)
    }
}

#[tokio::test(start_paused = true)]
async fn alternating_zero_phone_pairing_survives_fresh_daemons_and_cleans_every_leaf() {
    let mut net = TestMultiplex::new_with_network(&["Home", "Office"], false).await;
    net.only_online("Home").await;
    let code = net.mac("Home").mac_invite_start().await.unwrap();
    net.restart("Home").await;
    assert!(net.mac("Home").has_active_peers_or_pending_pairing());
    net.only_online("Office").await;
    let join = net.mac("Office").mac_join(&code.encode()).await.unwrap();
    let private = ["Home", "Office"].map(|n| {
        net.disk(n)
            .keys(&crate::secrets::ios_mesh_ticket_account(&code.t))
            .unwrap()
            .m2p
    });
    net.restart("Office").await;
    assert_eq!(
        net.mac("Office").mac_join(&code.encode()).await.unwrap(),
        join
    );
    let req = net
        .retained(&code.t, MacPairPhase::Req, &join.claim_id)
        .unwrap();
    tokio::time::advance(Duration::from_secs(3 * 3600)).await;
    net.only_online("Home").await;
    let invite = net.disk("Home").mesh.invites[&code.t].clone();
    assert_eq!(invite.stage, InviteStage::Requested);
    assert_eq!(invite.claims[&join.claim_id].sas, join.sas);
    net.restart("Home").await;
    let requests = net.nodes["Home"].host.mac_requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].mac_name, "Office");
    assert_eq!(requests[0].claim_id, join.claim_id);
    net.mac("Home")
        .mac_decide(&code.t, &join.claim_id, true)
        .await
        .unwrap();
    net.restart("Home").await;
    let o = net.nodes["Office"].mac_id.clone();
    assert_eq!(
        net.disk("Home").mesh.peers[&o].state,
        PeerState::PendingConfirm
    );
    tokio::time::advance(Duration::from_secs(2 * 3600)).await;
    net.only_online("Office").await;
    net.restart("Office").await;
    let office = net.disk("Office");
    assert_eq!(office.mesh.joins[&code.t].stage, JoinStage::Done);
    assert!(office.mesh_ticket(&code.t).is_err());
    assert!(net
        .retained(&code.t, MacPairPhase::Done, &join.claim_id)
        .is_some());
    assert!(net
        .retained(&code.t, MacPairPhase::Req, &join.claim_id)
        .is_none());
    net.only_online("Home").await;
    net.restart("Home").await;
    let home = net.disk("Home");
    assert_eq!(home.mesh.invites[&code.t].stage, InviteStage::Done);
    assert!(home.mesh.terminal_tickets.contains_key(&code.t));
    assert!(home.mesh.invites[&code.t].awaits_late_claims());
    assert_eq!(home.mesh.peers[&o].state, PeerState::Active);
    assert_eq!(home.mesh_peer_keys(&o), office.mesh_host_keys(&code.m));
    assert_eq!(home.mesh_host_keys(&o), office.mesh_peer_keys(&code.m));
    assert!(home.state.phones.is_empty() && office.state.phones.is_empty());
    for phase in [MacPairPhase::Req, MacPairPhase::Res, MacPairPhase::Done] {
        assert!(net.retained(&code.t, phase, &join.claim_id).is_none());
    }
    // Deliver a previously valid request directly, bypassing broker unsubscription to test the state guard.
    let topic = topic_mac_pair(USER, &code.t, MacPairPhase::Req, &join.claim_id);
    net.nodes["Home"].transport.subscribe(&topic).await.unwrap();
    net.nodes["Home"]
        .transport
        .publish(&topic, req, false)
        .await
        .unwrap();
    net.settle().await;
    assert!(net.nodes["Home"]
        .host
        .mac_requests
        .lock()
        .unwrap()
        .is_empty());
    assert_eq!(
        net.disk("Home").mesh.invites[&code.t].stage,
        InviteStage::Done
    );
    assert!(net.mac("Office").mac_join(&code.encode()).await.is_err());
    net.assert_private(
        &code,
        &[
            home.mesh_peer_keys(&o).unwrap().clone(),
            home.mesh_host_keys(&o).unwrap().clone(),
        ],
        &private,
    )
    .await;
}

async fn competition(same_id: bool) {
    let mut net = TestMultiplex::new(&["H", "O"]).await;
    net.only_online("H").await;
    let code = net.mac("H").mac_invite_start().await.unwrap();
    net.only_online("O").await;
    let first = net.mac("O").mac_join(&code.encode()).await.unwrap();
    net.settle().await;
    net.offline("O");
    let o = net.nodes["O"].mac_id.clone();
    net.add("Other", same_id.then_some(o.as_str()), true).await;
    let second = net.mac("Other").mac_join(&code.encode()).await.unwrap();
    assert_ne!(first.claim_id, second.claim_id);
    net.settle().await;
    net.only_online("H").await;
    let state = net.disk("H");
    let invite = &state.mesh.invites[&code.t];
    assert_eq!(invite.stage, InviteStage::Contested);
    assert_eq!(invite.claims.len(), 2);
    assert_eq!(
        invite.claims[&first.claim_id].mac_id == invite.claims[&second.claim_id].mac_id,
        same_id
    );
    assert!(state.mesh.peers.is_empty());
    for (node, join) in [("O", &first), ("Other", &second)] {
        let topic = topic_mac_join_filter(USER, &code.t, &join.claim_id);
        let payload = net.broker.retained(&topic).unwrap();
        let (pair, secret) = net.disk(node).mesh_ticket(&code.t).unwrap();
        let public = key_bytes(&code.ek).unwrap();
        let key = crypto::derive_multiplex_keys(
            &secret,
            &code.m,
            &net.nodes[node].mac_id,
            &code.t,
            &public,
            &pair.public,
            &pair.diffie_hellman(&public).unwrap(),
        )
        .inviter_host_m2p;
        let plain = envelope::open_plain(
            &key,
            Scope::Topic(&topic),
            &envelope::parse(&payload).unwrap(),
        )
        .unwrap();
        assert_eq!(plain.t, PeerReject::TYPE);
        assert_eq!(plain.b["reason"], "contested");
    }
    for other in ["O", "Other"] {
        net.only_online(other).await;
        let join = net.disk(other).mesh.joins[&code.t].clone();
        assert_eq!(join.stage, JoinStage::Rejected);
        assert_eq!(join.reason.as_deref(), Some("contested"));
    }
    assert!(net
        .mac("H")
        .mac_decide(&code.t, &first.claim_id, true)
        .await
        .is_err());
}

#[tokio::test(start_paused = true)]
async fn offline_distinct_mac_claimants_are_both_rejected() {
    competition(false).await;
}

#[tokio::test(start_paused = true)]
async fn offline_same_mac_with_distinct_ephemeral_keys_is_contested() {
    competition(true).await;
}

#[tokio::test(start_paused = true)]
async fn bad_fingerprint_or_expired_invite_cannot_publish_or_create_a_join() {
    let net = TestMultiplex::new(&["H", "O"]).await;
    let code = net.mac("H").mac_invite_start().await.unwrap();
    net.settle().await;
    for bf in [
        broker_fingerprint("other", 8883, USER),
        broker_fingerprint("broker.test", 8883, "other"),
    ] {
        let invalid = InviteCode { bf, ..code.clone() };
        let n = net.broker.trace().len();
        assert!(net.mac("O").mac_join(&invalid.encode()).await.is_err());
        net.settle().await;
        assert_eq!(n, net.broker.trace().len());
        assert!(net.disk("O").mesh.joins.is_empty());
    }
    tokio::time::advance(Duration::from_secs(INVITE_TTL_SECS as u64 + 1)).await;
    net.settle().await;
    assert!(net.mac("O").mac_join(&code.encode()).await.is_err());
    assert_eq!(
        net.disk("H").mesh.invites[&code.t].stage,
        InviteStage::Expired
    );
    assert!(!net.mac("H").has_active_peers_or_pending_pairing());
}

#[tokio::test(start_paused = true)]
async fn invite_limit_denial_cancellation_and_expiry_release_their_slots_and_secrets() {
    let net = TestMultiplex::new(&["H", "O"]).await;
    let mut codes = vec![];
    for _ in 0..MAX_ACTIVE_INVITES {
        codes.push(net.mac("H").mac_invite_start().await.unwrap());
    }
    assert!(net.mac("H").mac_invite_start().await.is_err());
    for (index, expected) in [(0, "denied"), (1, "cancelled")] {
        let c = &codes[index];
        let join = net.mac("O").mac_join(&c.encode()).await.unwrap();
        net.settle().await;
        if index == 0 {
            net.mac("H")
                .mac_decide(&c.t, &join.claim_id, false)
                .await
                .unwrap();
        } else {
            net.mac("H").mac_invite_cancel(&c.t).await.unwrap();
        }
        net.settle().await;
        let o = net.disk("O");
        assert_eq!(o.mesh.joins[&c.t].reason.as_deref(), Some(expected));
        for node in ["H", "O"] {
            assert!(net.disk(node).mesh.terminal_tickets.contains_key(&c.t));
            assert!(
                !std::fs::read_to_string(net.nodes[node].dir.path().join("keys.json"))
                    .unwrap()
                    .contains(&c.ts)
            );
        }
        assert!(net.mac("O").mac_join(&c.encode()).await.is_err());
    }
    net.only_online("O").await;
    let c = &codes[2];
    let join = net.mac("O").mac_join(&c.encode()).await.unwrap();
    net.mac("O").mac_join_cancel(&c.t).await.unwrap();
    net.settle().await;
    assert_eq!(net.disk("O").mesh.joins[&c.t].stage, JoinStage::Cancelled);
    assert!(net
        .retained(&c.t, MacPairPhase::Req, &join.claim_id)
        .is_none());
    let c = &codes[3];
    net.mac("O").mac_join(&c.encode()).await.unwrap();
    tokio::time::advance(Duration::from_secs(INVITE_TTL_SECS as u64 + 1)).await;
    net.settle().await;
    assert_eq!(net.disk("O").mesh.joins[&c.t].stage, JoinStage::Expired);
    assert_eq!(net.disk("H").mesh.invites[&c.t].stage, InviteStage::Expired);
    assert!(net.mac("H").mac_invite_start().await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn eighth_peer_fills_last_slot_without_overwriting_existing_trust() {
    let mut net = TestMultiplex::new(&["H", "Overflow"]).await;
    let incoming = net.mac("Overflow").mac_invite_start().await.unwrap();
    let outgoing = net.mac("H").mac_invite_start().await.unwrap();
    for n in 0..MAX_MAC_PEERS {
        let name = format!("O{n}");
        net.add(&name, None, true).await;
        net.pair("H", &name).await;
    }
    assert!(net.mac("H").mac_invite_start().await.is_err());
    assert!(net.mac("H").mac_join(&incoming.encode()).await.is_err());
    net.mac("Overflow")
        .mac_join(&outgoing.encode())
        .await
        .unwrap();
    net.settle_until(|| net.disk("Overflow").mesh.joins[&outgoing.t].stage == JoinStage::Rejected)
        .await;
    assert_eq!(net.disk("H").mesh.peers.len(), 8);
}

#[tokio::test(start_paused = true)]
async fn revoke_removes_both_keys_and_old_unpair_cannot_revoke_a_new_pairing() {
    let net = TestMultiplex::new(&["H", "O", "Third"]).await;
    net.pair("H", "O").await;
    net.pair("H", "Third").await;
    let o = &net.nodes["O"].mac_id;
    let h = &net.nodes["H"].mac_id;
    let old = net.disk("H").mesh_host_keys(o).unwrap().clone();
    let up = wire::topic_up(USER, o);
    let unpair = Plain::new(
        wire::Unpair::TYPE,
        wire::Unpair {}.to_value(),
        net.nodes["H"].host.now_ms(),
    );
    let replay = envelope::seal_plain(&old.p2m, Scope::Topic(&up), h, KID_PAIR, &unpair);
    net.mac("H").mac_revoke(o).await.unwrap();
    net.settle().await;
    for (name, id) in [("H", o), ("O", h)] {
        let disk = net.disk(name);
        assert!(!disk.mesh.peers.contains_key(id));
        assert!(disk.mesh_host_keys(id).is_none() && disk.mesh_peer_keys(id).is_none());
        let file = std::fs::read_to_string(disk.dir().join("keys.json")).unwrap();
        assert!(!file.contains(id));
    }
    assert!(net
        .disk("H")
        .mesh
        .peers
        .contains_key(&net.nodes["Third"].mac_id));
    net.pair("H", "O").await;
    net.nodes["H"]
        .transport
        .publish(&up, replay, false)
        .await
        .unwrap();
    net.settle().await;
    assert!(net.disk("O").mesh.has_paired_macs());
    let down = wire::topic_down(USER, o);
    let host_key = net.disk("H").mesh_peer_keys(o).unwrap().m2p;
    let now = net.nodes["H"].host.now_ms();
    for (ts, still_paired) in [(now - CLOCK_SKEW_MS - 1, true), (now, false)] {
        let msg = Plain::new(wire::Unpair::TYPE, wire::Unpair {}.to_value(), ts);
        let data = envelope::seal_plain(&host_key, Scope::Topic(&down), h, KID_PAIR, &msg);
        net.nodes["H"]
            .transport
            .publish(&down, data, false)
            .await
            .unwrap();
        net.settle().await;
        assert_eq!(net.disk("O").mesh.has_paired_macs(), still_paired);
    }
}

#[tokio::test(start_paused = true)]
async fn a_legacy_phone_state_rewrite_preserves_mac_trust_and_preferences() {
    let mut net = TestMultiplex::new(&["H", "O"]).await;
    net.phone("Phone", "H").await;
    net.pair("H", "O").await;
    let id = net.nodes["O"].mac_id.clone();
    net.mac("H").mac_rename(&id, "Office").await.unwrap();
    net.mac("H")
        .mac_set_receive_paused(&id, true)
        .await
        .unwrap();
    let path = net.nodes["H"].dir.path().join("state.json");
    let bytes = std::fs::read(&path).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains(&id));
    let legacy: crate::ios::store::IosState = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(legacy.phones.len(), 1);
    assert_eq!(legacy.phones[0].phone_id, net.phones["Phone"].phone_id);
    crate::ios::store::write_private(&path, &serde_json::to_vec(&legacy).unwrap()).unwrap();
    net.restart("H").await;
    let view = net.mac("H").state().await.unwrap();
    assert_eq!(view.mac_peers.len(), 1);
    assert_eq!(view.mac_peers[0].alias.as_deref(), Some("Office"));
    assert!(view.mac_peers[0].receive_paused);
    assert_eq!(view.phones.len(), 1);
    assert_eq!(view.phones[0].phone_id, net.phones["Phone"].phone_id);
    assert!(net.disk("H").mesh_peer_keys(&id).is_some());
}

#[tokio::test(start_paused = true)]
async fn pairing_binds_the_leaf_sender_time_and_key_before_changing_trust() {
    let net = TestMultiplex::new(&["H", "O"]).await;
    let code = net.mac("H").mac_invite_start().await.unwrap();
    let o = &net.nodes["O"];
    let pair = crypto::KeyPair::generate();
    let claim = claim_id(&o.mac_id, &pair.public);
    let ticket_key = crypto::ticket_key(&key_bytes(&code.ts).unwrap(), &code.t);
    let now = o.host.now_ms();
    let req = PeerRequest {
        mac_id: o.mac_id.clone(),
        name: "Office".into(),
        ek: crypto::b64u(&pair.public),
    };
    let other = claim_id(&o.mac_id, &[3; 32]);
    for (id, sender, ts) in [
        (&other, &o.mac_id, now),
        (&claim, &other, now),
        (&claim, &o.mac_id, now - CLOCK_SKEW_MS - 1),
        (&claim, &o.mac_id, now + CLOCK_SKEW_MS + 60000),
    ] {
        let topic = topic_mac_pair(USER, &code.t, MacPairPhase::Req, id);
        let packet = envelope::seal_plain(
            &ticket_key,
            Scope::Topic(&topic),
            sender,
            KID_TICKET,
            &Plain::new(PeerRequest::TYPE, req.to_value(), ts),
        );
        o.transport.publish(&topic, packet, true).await.unwrap();
    }
    net.settle().await;
    assert_eq!(
        net.disk("H").mesh.invites[&code.t].stage,
        InviteStage::Waiting
    );
    let join = net.mac("O").mac_join(&code.encode()).await.unwrap();
    net.settle().await;
    net.offline("O");
    net.mac("H")
        .mac_decide(&code.t, &join.claim_id, true)
        .await
        .unwrap();
    let topic = topic_mac_pair(USER, &code.t, MacPairPhase::Done, &join.claim_id);
    let msg = Plain::new(
        PeerDone::TYPE,
        PeerDone {
            ticket_id: code.t.clone(),
            claim_id: join.claim_id.clone(),
        }
        .to_value(),
        now,
    );
    for (key, kid) in [(ticket_key, KID_TICKET), (ticket_key, KID_PAIR)] {
        let packet = envelope::seal_plain(&key, Scope::Topic(&topic), &o.mac_id, kid, &msg);
        net.nodes["H"]
            .transport
            .publish(&topic, packet, false)
            .await
            .unwrap();
    }
    net.settle().await;
    assert_eq!(
        net.disk("H").mesh.peers[&o.mac_id].state,
        PeerState::PendingConfirm
    );
}

#[tokio::test(start_paused = true)]
async fn offline_decision_and_join_survive_a_crash_before_the_first_publish() {
    let mut net = TestMultiplex::new(&["H", "O"]).await;
    let code = net.mac("H").mac_invite_start().await.unwrap();
    net.offline("O");
    net.settle().await;
    let join = net.mac("O").mac_join(&code.encode()).await.unwrap();
    assert!(net
        .retained(&code.t, MacPairPhase::Req, &join.claim_id)
        .is_none());
    assert!(net.disk("O").mesh.has_pending_mac_pairing());
    net.restart("O").await;
    net.online("O").await;
    net.settle().await;
    net.offline("H");
    net.settle().await;
    net.mac("H")
        .mac_decide(&code.t, &join.claim_id, true)
        .await
        .unwrap();
    assert!(net
        .retained(&code.t, MacPairPhase::Res, &join.claim_id)
        .is_none());
    net.broker.disconnect_before_publish(topic_mac_pair(
        USER,
        &code.t,
        MacPairPhase::Done,
        &join.claim_id,
    ));
    net.restart("H").await;
    net.online("H").await;
    net.settle().await;
    assert_eq!(net.disk("O").mesh.joins[&code.t].stage, JoinStage::Accepted);
    assert!(net
        .retained(&code.t, MacPairPhase::Done, &join.claim_id)
        .is_none());
    net.restart("O").await;
    net.online("O").await;
    net.settle().await;
    net.settle().await;
    for mac in ["H", "O"] {
        let disk = net.disk(mac);
        assert!(disk.mesh.has_paired_macs());
        assert!(disk.mesh.publications.is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn abandoned_claims_release_their_retained_broker_leaves_after_expiry() {
    let mut net = TestMultiplex::new(&["H", "O"]).await;
    let (code, join) = net.request("H", "O").await;
    net.only_online("H").await;
    net.mac("H")
        .mac_decide(&code.t, &join.claim_id, false)
        .await
        .unwrap();
    net.settle().await;
    assert!(net
        .retained(&code.t, MacPairPhase::Res, &join.claim_id)
        .is_some());
    net.restart("H").await;
    tokio::time::advance(Duration::from_secs(INVITE_TTL_SECS as u64 + 1)).await;
    net.settle_until(|| {
        net.retained(&code.t, MacPairPhase::Res, &join.claim_id)
            .is_none()
    })
    .await;
    assert!(net
        .retained(&code.t, MacPairPhase::Req, &join.claim_id)
        .is_none());
    assert!(net.disk("H").mesh.retained_until.is_empty());
}

#[tokio::test(start_paused = true)]
async fn ticket_material_cannot_authorize_a_pairing_response() {
    let net = TestMultiplex::new(&["H", "O"]).await;
    let (code, join) = net.request("H", "O").await;
    let topic = topic_mac_join_filter(USER, &code.t, &join.claim_id);
    // A holder of the shared invitation has only the request key.
    let request_key = crypto::ticket_key(&key_bytes(&code.ts).unwrap(), &code.t);
    for (ty, body) in [
        (
            PeerAccept::TYPE,
            PeerAccept {
                ticket_id: code.t.clone(),
                claim_id: join.claim_id.clone(),
            }
            .to_value(),
        ),
        (
            PeerReject::TYPE,
            PeerReject {
                reason: "denied".into(),
            }
            .to_value(),
        ),
    ] {
        for kid in [KID_TICKET, KID_PAIR] {
            let data = envelope::seal_plain(
                &request_key,
                Scope::Topic(&topic),
                &code.m,
                kid,
                &Plain::new(ty, body.clone(), net.nodes["H"].host.now_ms()),
            );
            net.nodes["H"]
                .transport
                .publish(&topic, data, false)
                .await
                .unwrap();
        }
    }
    net.settle().await;
    let state = net.disk("O").mesh;
    assert_eq!(state.joins[&code.t].stage, JoinStage::Joining);
    assert!(state.peers.is_empty());
}

#[tokio::test(start_paused = true)]
async fn every_claimant_of_a_contested_invite_receives_a_private_denial() {
    let mut net = TestMultiplex::new(&["H", "A", "B", "C"]).await;
    let code = net.mac("H").mac_invite_start().await.unwrap();
    net.offline("H");
    for n in ["A", "B", "C"] {
        net.mac(n).mac_join(&code.encode()).await.unwrap();
    }
    net.settle().await;
    net.online("H").await;
    net.settle_until(|| {
        ["A", "B", "C"]
            .iter()
            .all(|n| net.disk(n).mesh.joins[&code.t].reason.as_deref() == Some("contested"))
    })
    .await;
    let invite = net.disk("H").mesh.invites.remove(&code.t).unwrap();
    assert_eq!(invite.claims.len(), 3);
    assert_eq!(invite.stage, InviteStage::Contested);
    net.restart("H").await;
    net.add("D", None, true).await;
    net.mac("D").mac_join(&code.encode()).await.unwrap();
    net.settle_until(|| net.disk("D").mesh.joins[&code.t].reason.as_deref() == Some("contested"))
        .await;
    tokio::time::advance(Duration::from_secs(INVITE_TTL_SECS as u64 + 2)).await;
    net.settle().await;
    assert!(net.disk("H").mesh_ticket(&code.t).is_err());
}

async fn approved_claim_on_reconnect(reverse: bool) {
    let net = TestMultiplex::new(&["H", "A", "B"]).await;
    let (code, a) = net.request("H", "A").await;
    net.only_online("H").await;
    net.mac("H")
        .mac_decide(&code.t, &a.claim_id, true)
        .await
        .unwrap();
    net.only_online("A").await;
    net.only_online("B").await;
    let b = net.mac("B").mac_join(&code.encode()).await.unwrap();
    net.settle().await;
    assert!(net
        .retained(&code.t, MacPairPhase::Req, &b.claim_id)
        .is_some());
    assert!(net
        .retained(&code.t, MacPairPhase::Done, &a.claim_id)
        .is_some());
    if reverse {
        net.broker.reverse_retained_order();
    }
    net.online("H").await;
    net.settle_until(|| net.disk("B").mesh.joins[&code.t].reason.as_deref() == Some("contested"))
        .await;
    let state = net.disk("H").mesh;
    assert_eq!(state.invites[&code.t].stage, InviteStage::Done);
    assert_eq!(state.peers[&net.nodes["A"].mac_id].state, PeerState::Active);
    assert!(!state.peers.contains_key(&net.nodes["B"].mac_id));
}

#[tokio::test(start_paused = true)]
async fn retained_done_before_late_request_honors_the_explicit_approval() {
    approved_claim_on_reconnect(false).await;
}

#[tokio::test(start_paused = true)]
async fn retained_late_request_before_done_honors_the_explicit_approval() {
    approved_claim_on_reconnect(true).await;
}

#[tokio::test(start_paused = true)]
async fn missing_notification_key_does_not_block_local_revoke_or_expiry() {
    for pending in [false, true] {
        let net = TestMultiplex::new(&["H", "O"]).await;
        let (code, join) = net.request("H", "O").await;
        if pending {
            net.offline("O");
        }
        net.mac("H")
            .mac_decide(&code.t, &join.claim_id, true)
            .await
            .unwrap();
        net.settle().await;
        let id = net.nodes["O"].mac_id.clone();
        let key_id = id.clone();
        net.mac("H")
            .cmd
            .send(Cmd::Run(Box::new(move |actor| {
                actor.store.delete_mesh_keys(&key_id).unwrap();
            })))
            .unwrap();
        if pending {
            tokio::time::advance(Duration::from_secs(INVITE_TTL_SECS as u64 + 2)).await;
            net.settle().await;
            assert_eq!(
                net.disk("H").mesh.invites[&code.t].stage,
                InviteStage::Expired
            );
        } else {
            net.mac("H").mac_revoke(&id).await.unwrap();
        }
        assert!(!net.disk("H").mesh.peers.contains_key(&id));
        assert!(net
            .mac("H")
            .state()
            .await
            .unwrap()
            .last_error
            .unwrap()
            .contains("notify peer"));
    }
}

#[tokio::test(start_paused = true)]
async fn offline_unpair_survives_a_restart_and_reconnect_after_the_normal_message_window() {
    let mut net = TestMultiplex::new(&["H", "O"]).await;
    net.pair("H", "O").await;
    net.offline("O");
    let id = &net.nodes["O"].mac_id;
    net.mac("H").mac_revoke(id).await.unwrap();
    assert!(net.disk("H").mesh.pending_unpairs.contains_key(id));
    assert!(net.disk("O").mesh.has_paired_macs());
    net.restart("H").await;
    tokio::time::advance(Duration::from_secs(2 * 3600)).await;
    net.online("O").await;
    net.settle_until(|| net.disk("O").mesh.peers.is_empty())
        .await;
    net.pair("H", "O").await;
    assert!(net.disk("H").mesh.pending_unpairs.is_empty());
}

#[tokio::test(start_paused = true)]
async fn explicit_approval_rotates_an_existing_remote_generation() {
    let net = TestMultiplex::new(&["H", "O"]).await;
    net.pair("H", "O").await;
    let id = &net.nodes["O"].mac_id;
    let old = net.disk("H").mesh_peer_keys(id).unwrap().clone();
    net.offline("O");
    net.mac("H").mac_revoke(id).await.unwrap();
    net.only_online("H").await;
    let code = net.mac("H").mac_invite_start().await.unwrap();
    net.only_online("O").await;
    let join = net.mac("O").mac_join(&code.encode()).await.unwrap();
    assert_eq!(net.disk("O").mesh_host_keys(&code.m), Some(&old));
    net.only_online("H").await;
    net.mac("H")
        .mac_decide(&code.t, &join.claim_id, true)
        .await
        .unwrap();
    net.only_online("O").await;
    net.only_online("H").await;
    assert_eq!(net.disk("H").mesh.invites[&code.t].stage, InviteStage::Done);
    assert_ne!(net.disk("H").mesh_peer_keys(id), Some(&old));
    assert_eq!(
        net.disk("H").mesh_peer_keys(id),
        net.disk("O").mesh_host_keys(&code.m)
    );
}

#[tokio::test(start_paused = true)]
async fn rejected_subscription_preserves_invite_code_and_reconnect_restores_filter() {
    let net = TestMultiplex::new(&["H", "O"]).await;
    net.broker.fail_next_subscription("/p/");
    let code = net.mac("H").mac_invite_start().await.unwrap();
    assert!(net
        .mac("H")
        .state()
        .await
        .unwrap()
        .failed_subscriptions
        .contains_key(&topic_mac_invite_filter(USER, &code.t)));
    assert!(net
        .mac("H")
        .state()
        .await
        .unwrap()
        .last_error
        .unwrap()
        .contains("subscribe"));
    net.mac("O").mac_join(&code.encode()).await.unwrap();
    net.settle().await;
    assert_eq!(
        net.disk("H").mesh.invites[&code.t].stage,
        InviteStage::Waiting
    );
    net.offline("H");
    net.online("H").await;
    net.settle_until(|| net.disk("H").mesh.invites[&code.t].stage == InviteStage::Requested)
        .await;
}

#[tokio::test(start_paused = true)]
async fn expired_join_tombstones_do_not_keep_an_idle_gateway_alive() {
    let net = TestMultiplex::new_with_network(&["H", "O"], false).await;
    let code = net.mac("H").mac_invite_start().await.unwrap();
    net.mac("O").mac_join(&code.encode()).await.unwrap();
    tokio::time::advance(Duration::from_secs(INVITE_TTL_SECS as u64 + 2)).await;
    net.settle().await;
    let state = net.disk("O").mesh;
    assert_eq!(state.joins[&code.t].stage, JoinStage::Expired);
    assert!(!state.publications.is_empty());
    assert!(!net.mac("O").has_active_peers_or_pending_pairing());
}

#[tokio::test(start_paused = true)]
async fn more_than_256_terminal_entries_cannot_reopen_a_cancelled_code() {
    let net = TestMultiplex::new_with_network(&["H", "O"], false).await;
    let code = net.mac("H").mac_invite_start().await.unwrap();
    net.mac("O").mac_join(&code.encode()).await.unwrap();
    net.mac("O").mac_join_cancel(&code.t).await.unwrap();
    net.mac("O")
        .cmd
        .send(Cmd::Run(Box::new(|actor| {
            let mut next = actor.store.mesh.clone();
            let original = next.joins.values().next().unwrap().clone();
            for i in 1..=300 {
                let mut archived = original.clone();
                let id = crypto::new_id();
                archived.ticket_id = id.clone();
                next.joins.insert(id.clone(), archived);
                next.finish(&id, actor.now() + i);
            }
            actor.store.save_mesh(next).unwrap();
        })))
        .unwrap();
    assert!(net
        .mac("O")
        .mac_join(&code.encode())
        .await
        .unwrap_err()
        .contains("consumed"));
    let state = net.disk("O").mesh;
    assert_eq!(state.terminal_tickets.len(), 301);
    assert_eq!(state.joins.len(), 256);
    assert!(!state.joins.contains_key(&code.t));
}

#[tokio::test(start_paused = true)]
async fn broker_change_does_not_subscribe_replay_or_clear_another_brokers_leaves() {
    let mut net = TestMultiplex::new_with_network(&["H", "O", "Third"], false).await;
    let invite = net.mac("O").mac_invite_start().await.unwrap();
    let active = net.mac("H").mac_invite_start().await.unwrap();
    let aborted = net.mac("Third").mac_invite_start().await.unwrap();
    net.mac("O").mac_join(&active.encode()).await.unwrap();
    net.mac("O").mac_join(&aborted.encode()).await.unwrap();
    net.mac("O").mac_join_cancel(&aborted.t).await.unwrap();
    net.restart("O").await;
    let leaves = net.disk("O").mesh.publications;
    assert!(
        leaves.iter().any(|p| p.payload.is_empty()) && leaves.iter().any(|p| !p.payload.is_empty())
    );
    let switch = |host: &'static str| {
        net.mac("O")
            .cmd
            .send(Cmd::Run(Box::new(move |actor| {
                actor.cfg.host = host.into()
            })))
            .unwrap();
    };
    switch("broker.other");
    net.mac("O").state().await.unwrap();
    net.online("O").await;
    net.settle().await;
    net.mac("O")
        .cmd
        .send(Cmd::Run(Box::new(|actor| {
            assert!(actor.mac_filters().is_empty())
        })))
        .unwrap();
    assert!(net.mac("O").mac_invite_cancel(&invite.t).await.is_err());
    assert_eq!(net.disk("O").mesh.publications.len(), leaves.len());
    assert!(net
        .broker
        .trace()
        .iter()
        .all(|(topic, _)| !topic.contains("/p/")));
    net.offline("O");
    switch("broker.test");
    net.mac("O").state().await.unwrap();
    net.online("O").await;
    net.settle_until(|| net.disk("O").mesh.publications.is_empty())
        .await;
    assert!(leaves.iter().all(|p| net
        .broker
        .trace()
        .contains(&(p.topic.clone(), p.payload.clone()))));
}
