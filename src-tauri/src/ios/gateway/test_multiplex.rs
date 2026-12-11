use super::{testkit::*, Cmd, IosGateway};
use crate::ios::{
    crypto,
    multiplex::{invite::*, store::*},
    store::{PhoneKeys, Store},
    transport::{BrokerTransport, LoopbackBroker},
};
use std::{collections::BTreeMap, time::Duration};
use tokio::time::Instant;

/// Real gateway actors with separate disks, one broker and one virtual wall clock.
pub(crate) struct TestMultiplex {
    pub(super) start: Instant,
    pub(super) broker: LoopbackBroker,
    pub(crate) nodes: BTreeMap<String, Fixture>,
    pub(crate) phones: BTreeMap<String, TestPhone>,
    pub(super) prior_output: String,
}

impl TestMultiplex {
    pub(crate) async fn new(names: &[&str]) -> Self {
        Self::new_with_network(names, true).await
    }
    pub(super) async fn new_with_network(names: &[&str], online: bool) -> Self {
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

    pub(super) async fn add(&mut self, name: &str, identity: Option<&str>, online: bool) {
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

    pub(crate) async fn phone(&mut self, name: &str, mac: &str) {
        self.phones
            .insert(name.into(), self.nodes[mac].live_phone().await);
    }

    pub(crate) fn mac(&self, name: &str) -> &IosGateway {
        &self.nodes[name].gateway
    }

    pub(super) fn disk(&self, name: &str) -> Store {
        Store::open_with(self.nodes[name].dir.path().to_owned(), false)
    }

    pub(super) async fn settle(&self) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    pub(crate) async fn settle_until(&self, ready: impl Fn() -> bool) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !ready() {
                self.settle().await;
            }
        })
        .await
        .expect("broker deliveries settled before virtual deadline");
    }

    pub(crate) fn offline(&self, name: &str) {
        let client = if let Some(phone) = self.phones.get(name) {
            format!("phone-{}", phone.phone_id)
        } else {
            format!("mac-{}", self.nodes[name].mac_id)
        };
        self.broker.drop_connection(&client);
    }
    pub(super) async fn online(&self, name: &str) {
        if let Some(phone) = self.phones.get(name) {
            phone.reconnect().await;
        } else {
            self.nodes[name].transport.reconnect();
        }
    }
    pub(super) async fn only_online(&self, name: &str) {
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
    pub(super) async fn restart(&mut self, name: &str) {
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

    pub(super) fn retained(
        &self,
        ticket: &str,
        phase: MacPairPhase,
        claim: &str,
    ) -> Option<Vec<u8>> {
        self.broker
            .retained(&topic_mac_pair(USER, ticket, phase, claim))
    }

    pub(super) async fn public_output(node: &Fixture) -> String {
        let mut output = format!("{:?}", node.gateway.state().await.unwrap());
        output.push_str(&std::fs::read_to_string(node.dir.path().join("state.json")).unwrap());
        if let Ok(state) = std::fs::read_to_string(node.dir.path().join("multiplex_state.json")) {
            output.push_str(&state);
        }
        output.push_str(&format!("{:?}", node.host.traces.lock().unwrap()));
        output
    }

    pub(super) async fn assert_private(
        &self,
        code: &InviteCode,
        keys: &[PhoneKeys],
        private: &[[u8; 32]],
    ) {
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

    pub(crate) async fn request(&self, h: &str, o: &str) -> (InviteCode, JoinRecord) {
        let code = self.mac(h).mac_invite_start().await.unwrap();
        let join = self.mac(o).mac_join(&code.encode()).await.unwrap();
        self.settle_until(|| self.disk(h).mesh.invites[&code.t].stage == InviteStage::Requested)
            .await;
        (code, join)
    }
    pub(crate) async fn pair(&self, h: &str, o: &str) -> (InviteCode, JoinRecord) {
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
