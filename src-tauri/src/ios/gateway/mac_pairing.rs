//! Durable Mac pairing. A state transition and its sealed broker publications share one
//! atomic write. After a clean-session reconnect only unacknowledged publications need replay.

use super::{Actor, Cmd, IosGateway, MacPairingRequest};
use crate::ios::{
    crypto::{self, KeyPair, MultiplexKeys},
    envelope::{self, Opened, Plain, Scope},
    multiplex::{invite::*, store::*, wire::*},
    wire::{self, Msg, CLOCK_SKEW_MS, KID_PAIR, KID_TICKET},
};
use tokio::sync::oneshot;

pub(super) type CardCommit = Box<dyn FnOnce() -> Result<(), String> + Send>;
pub(super) type Reply<T> = oneshot::Sender<Result<T, String>>;

// The daemon's Mac CLI and settings surfaces start using these actor commands in P3.
#[allow(dead_code)]
impl IosGateway {
    async fn mac_call<T>(&self, command: impl FnOnce(Reply<T>) -> Cmd) -> Result<T, String> {
        let (tx, rx) = oneshot::channel();
        self.cmd.send(command(tx)).map_err(|_| "gateway stopped")?;
        rx.await.map_err(|_| "gateway stopped")?
    }
    pub async fn decide_approval_card(
        &self,
        ticket: &str,
        claim: &str,
        allow: bool,
        committed: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        self.mac_call(|r| {
            Cmd::MacDecide(
                ticket.into(),
                claim.into(),
                allow,
                Some(Box::new(committed)),
                r,
            )
        })
        .await
    }
    pub async fn mac_invite_start(&self) -> Result<InviteCode, String> {
        self.mac_call(Cmd::MacInviteStart).await
    }
    pub async fn mac_invite_cancel(&self, ticket: &str) -> Result<(), String> {
        self.mac_call(|r| Cmd::MacInviteCancel(ticket.into(), r))
            .await
    }
    pub async fn mac_join(&self, code: &str) -> Result<JoinRecord, String> {
        self.mac_call(|r| Cmd::MacJoin(code.into(), r)).await
    }
    pub async fn mac_join_cancel(&self, ticket: &str) -> Result<(), String> {
        self.mac_call(|r| Cmd::MacJoinCancel(ticket.into(), r))
            .await
    }
    pub async fn mac_decide(&self, ticket: &str, claim: &str, allow: bool) -> Result<(), String> {
        self.mac_call(|r| Cmd::MacDecide(ticket.into(), claim.into(), allow, None, r))
            .await
    }
    pub async fn mac_revoke(&self, id: &str) -> Result<(), String> {
        self.mac_call(|r| Cmd::MacRevoke(id.into(), r)).await
    }
    pub async fn mac_rename(&self, id: &str, alias: &str) -> Result<(), String> {
        self.mac_call(|r| Cmd::MacRename(id.into(), alias.into(), r))
            .await
    }
    pub async fn mac_set_icon(&self, id: &str, icon: &str) -> Result<(), String> {
        self.mac_call(|r| Cmd::MacSetIcon(id.into(), icon.into(), r))
            .await
    }
    pub async fn mac_set_receive_paused(&self, id: &str, paused: bool) -> Result<(), String> {
        self.mac_call(|r| Cmd::MacSetReceivePaused(id.into(), paused, r))
            .await
    }
}

impl Actor {
    pub(super) fn update_mac(
        &mut self,
        id: &str,
        change: impl FnOnce(&mut MacPeer),
    ) -> Result<(), String> {
        let mut next = self.store.mesh.clone();
        change(next.peers.get_mut(id).ok_or("Unknown linked computer")?);
        self.store.save_mesh(next)
    }

    pub(super) fn fingerprint(&self) -> String {
        broker_fingerprint(&self.cfg.host, self.cfg.port, &self.user)
    }

    pub(super) fn mac_filters(&self) -> Vec<String> {
        filters(&self.store.mesh, &self.user, &self.fingerprint())
    }

    fn check_subscription_budget(&self) -> Result<(), String> {
        // Three base subscriptions plus one reserved for phone pairing leave six ticket filters.
        if self.mac_filters().len() >= 6 {
            Err("Too many pending computer pairing requests".into())
        } else {
            Ok(())
        }
    }

    pub(super) async fn start_invite(&mut self) -> Result<InviteCode, String> {
        if self.cfg.mode.is_direct() {
            return Err("Linking computers requires Broker mode".into());
        }
        self.expire_mac_pairings().await;
        if self.cfg.host.trim().is_empty() || self.user.trim().is_empty() {
            return Err("configure the broker first".into());
        }
        if self.store.mesh.peers.len() >= MAX_MAC_PEERS {
            return Err("Linked computer limit reached".into());
        }
        if self
            .store
            .mesh
            .invites
            .values()
            .filter(|i| i.stage.pending())
            .count()
            >= MAX_ACTIVE_INVITES
        {
            return Err("Too many active invitations to link computers".into());
        }
        self.check_subscription_budget()?;
        let now = self.now();
        let private = crypto::random_bytes();
        let secret = crypto::random_bytes();
        let code = InviteCode {
            v: MESH_VERSION,
            m: self.mac_id.clone(),
            mn: self.mac_name(),
            t: crypto::new_id(),
            ts: crypto::b64u(&secret),
            ek: crypto::b64u(&KeyPair::from_secret_bytes(private).public),
            x: now / 1000 + INVITE_TTL_SECS,
            bf: self.fingerprint(),
        };
        let mut next = self.store.mesh.clone();
        next.invites.insert(
            code.t.clone(),
            InviteRecord {
                broker_fingerprint: code.bf.clone(),
                broker_username: self.user.clone(),
                ticket_id: code.t.clone(),
                created_at_ms: now,
                expires_at_ms: code.x * 1000,
                stage: InviteStage::Waiting,
                claims: Default::default(),
                respond_until_expiry: false,
                selected_claim_id: None,
            },
        );
        self.store.put_mesh_ticket(&code.t, private, secret)?;
        self.commit_mac(next, vec![]).await?;
        Ok(code)
    }

    pub(super) async fn start_join(&mut self, encoded: &str) -> Result<JoinRecord, String> {
        if self.cfg.mode.is_direct() {
            return Err("Linking computers requires Broker mode".into());
        }
        self.expire_mac_pairings().await;
        let code = InviteCode::decode(encoded)?;
        let now = self.now();
        let (secret, other) = code.validate(&self.fingerprint(), now)?;
        if code.m == self.mac_id
            || self.store.mesh.invites.contains_key(&code.t)
            || self.store.mesh.terminal_tickets.contains_key(&code.t)
        {
            return Err("This computer created the invitation or someone already used it".into());
        }
        if let Some(join) = self.store.mesh.joins.get(&code.t) {
            if join.broker_fingerprint == code.bf
                && join.inviter_mac_id == code.m
                && join.inviter_ek == code.ek
                && join.stage.pending()
            {
                return Ok(join.clone());
            }
            return Err("Conflicting computer invitation".into());
        }
        self.store.mesh.admit(&code.m, &code.bf)?;
        self.check_subscription_budget()?;
        let private = crypto::random_bytes();
        let pair = KeyPair::from_secret_bytes(private);
        let shared = pair
            .diffie_hellman(&other)
            .ok_or("invalid inviter public key")?;
        let keys = crypto::derive_multiplex_keys(
            &secret,
            &code.m,
            &self.mac_id,
            &code.t,
            &other,
            &pair.public,
            &shared,
        );
        let claim = claim_id(&self.mac_id, &pair.public);
        let packet = self.packet(
            topic_mac_pair(&self.user, &code.t, MacPairPhase::Req, &claim),
            &crypto::ticket_key(&secret, &code.t),
            KID_TICKET,
            &PeerRequest {
                mac_id: self.mac_id.clone(),
                name: self.mac_name(),
                ek: crypto::b64u(&pair.public),
            },
            true,
        );
        let join = JoinRecord {
            broker_fingerprint: code.bf.clone(),
            broker_username: self.user.clone(),
            ticket_id: code.t.clone(),
            inviter_mac_id: code.m,
            inviter_name: mac_name(&code.mn),
            inviter_ek: code.ek,
            claim_id: claim,
            sas: keys.sas,
            created_at_ms: now,
            expires_at_ms: code.x * 1000,
            stage: JoinStage::Joining,
            reason: None,
        };
        let mut next = self.store.mesh.clone();
        self.store.put_mesh_ticket(&code.t, private, secret)?;
        next.joins.insert(code.t, join.clone());
        self.commit_mac(next, vec![packet]).await?;
        Ok(join)
    }

    fn packet<M: Msg>(
        &self,
        topic: String,
        key: &[u8; 32],
        kid: u32,
        msg: &M,
        retain: bool,
    ) -> Publication {
        let plain = Plain::new(M::TYPE, msg.to_value(), self.now());
        let payload = envelope::seal_plain(key, Scope::Topic(&topic), &self.mac_id, kid, &plain);
        Publication {
            broker_fingerprint: self.fingerprint(),
            id: crypto::new_msg_id(),
            topic,
            payload,
            retain,
        }
    }

    fn ticket_broker(&self, ticket: &str) -> (&str, &str) {
        if let Some(i) = self.store.mesh.invites.get(ticket) {
            (&i.broker_fingerprint, &i.broker_username)
        } else {
            let j = &self.store.mesh.joins[ticket];
            (&j.broker_fingerprint, &j.broker_username)
        }
    }

    fn clear(&self, ticket: &str, phase: MacPairPhase, claim: &str) -> Publication {
        let (broker, user) = self.ticket_broker(ticket);
        Self::tombstone(broker, topic_mac_pair(user, ticket, phase, claim))
    }

    fn tombstone(broker: &str, topic: String) -> Publication {
        Publication {
            broker_fingerprint: broker.into(),
            id: crypto::new_msg_id(),
            topic,
            payload: Vec::new(),
            retain: true,
        }
    }

    async fn commit_mac(
        &mut self,
        mut next: MultiplexState,
        outgoing: Vec<Publication>,
    ) -> Result<(), String> {
        let before = self.mac_filters();
        let after = filters(&next, &self.user, &self.fingerprint());
        // Revocations have a separate queue keyed by the peer's next online presence.
        for p in outgoing.iter().filter(|p| p.retain) {
            if p.payload.is_empty() {
                if let Some(topics) = next.retained_until.get_mut(&p.broker_fingerprint) {
                    topics.remove(&p.topic);
                }
            } else if let Some((ticket, _, _)) = p
                .topic
                .split('/')
                .nth(1)
                .and_then(|user| parse_mac_pair_topic(user, &p.topic))
            {
                let expires = next
                    .invites
                    .get(&ticket)
                    .map(|i| i.expires_at_ms)
                    .or_else(|| next.joins.get(&ticket).map(|j| j.expires_at_ms));
                if let Some(expires) = expires {
                    next.retained_until
                        .entry(p.broker_fingerprint.clone())
                        .or_default()
                        .insert(p.topic.clone(), expires);
                }
            }
            next.publications.retain(|old| {
                old.broker_fingerprint != p.broker_fingerprint || old.topic != p.topic
            });
            next.publications.push(p.clone());
        }
        next.retained_until.retain(|_, topics| !topics.is_empty());
        let retired: Vec<_> = self
            .store
            .mesh
            .peers
            .keys()
            .filter(|id| !next.peers.contains_key(*id))
            .cloned()
            .collect();
        self.store.save_mesh(next)?;
        for id in retired {
            self.forget_mac_session(&id);
        }
        self.refresh_status();
        if self.connected && self.cfg.mode.is_broker() {
            for topic in before.iter().filter(|t| !after.contains(t)) {
                self.failed_subscriptions.remove(topic);
                let result = self.transport.unsubscribe(topic).await;
                self.report_mac_error(result);
            }
            for topic in after.iter().filter(|t| !before.contains(t)) {
                self.subscribe_filter(topic).await;
            }
            for p in outgoing
                .iter()
                .filter(|p| p.broker_fingerprint == self.fingerprint())
            {
                self.outbox.send_durable(p);
            }
        }
        Ok(())
    }

    pub(super) fn mac_puback(&mut self, id: &str) {
        let mut next = self.store.mesh.clone();
        let Some(index) = next.publications.iter().position(|p| p.id == id) else {
            return;
        };
        let publication = next.publications.remove(index);
        if let Some((ticket, MacPairPhase::Done, claim)) =
            parse_mac_pair_topic(&self.user, &publication.topic)
        {
            if let Some(join) = next
                .joins
                .get_mut(&ticket)
                .filter(|j| j.stage == JoinStage::Accepted && j.claim_id == claim)
            {
                join.stage = JoinStage::Done;
                next.finish(&ticket, self.now());
            }
        }
        let result = self.store.save_mesh(next);
        self.report_mac_error(result);
        self.refresh_status();
    }

    pub(super) fn report_mac_error(&mut self, result: Result<(), String>) {
        if let Err(error) = result {
            self.last_error = Some(error);
        }
    }

    pub(super) fn restore_mac_requests(&self) {
        for invite in self.store.mesh.invites.values().filter(|i| {
            i.broker_fingerprint == self.fingerprint()
                && i.stage == InviteStage::Requested
                && i.expires_at_ms > self.now()
        }) {
            self.notify_claim(invite);
        }
    }

    fn notify_claim(&self, invite: &InviteRecord) {
        let Some((id, claim)) = invite
            .selected_claim_id
            .as_ref()
            .and_then(|id| invite.claims.get(id).map(|c| (id, c)))
        else {
            return;
        };
        self.host.on_mac_pairing_request(&MacPairingRequest {
            ticket_id: invite.ticket_id.clone(),
            claim_id: id.clone(),
            mac_id: claim.mac_id.clone(),
            mac_name: claim.name.clone(),
            sas: claim.sas.clone(),
            expires_at_ms: invite.expires_at_ms,
        });
    }

    pub(super) async fn mac_pair_packet(
        &mut self,
        ticket: &str,
        phase: MacPairPhase,
        claim: &str,
        topic: &str,
        payload: &[u8],
    ) -> Result<(), String> {
        let state = &self.store.mesh;
        if state.terminal_tickets.contains_key(ticket) && phase != MacPairPhase::Req {
            return Ok(());
        }
        let (created, expires) = match phase {
            MacPairPhase::Res => {
                let Some(j) = state.joins.get(ticket).filter(|j| {
                    j.broker_fingerprint == self.fingerprint()
                        && j.stage == JoinStage::Joining
                        && j.claim_id == claim
                }) else {
                    return Ok(());
                };
                (j.created_at_ms, j.expires_at_ms)
            }
            _ => {
                let Some(i) = state.invites.get(ticket).filter(|i| {
                    i.broker_fingerprint == self.fingerprint()
                        && (i.stage.pending()
                            || (phase == MacPairPhase::Req && i.awaits_late_claims()))
                }) else {
                    return Ok(());
                };
                (i.created_at_ms, i.expires_at_ms)
            }
        };
        if self.now() >= expires {
            self.expire_mac_pairings().await;
            return Ok(());
        }
        let Ok(env) = envelope::parse_from_phone(payload) else {
            return Ok(());
        };
        if env.f == self.mac_id {
            return Ok(());
        }
        let key = match phase {
            MacPairPhase::Done if env.k == KID_PAIR => {
                let invite = &state.invites[ticket];
                if invite.stage != InviteStage::Approved
                    || invite.selected_claim_id.as_deref() != Some(claim)
                    || invite.claims[claim].mac_id != env.f
                {
                    return Ok(());
                }
                let Some(keys) = self.store.mesh_peer_keys(&env.f) else {
                    return Ok(());
                };
                keys.p2m
            }
            MacPairPhase::Res if env.k == KID_PAIR => {
                let j = &state.joins[ticket];
                if j.inviter_mac_id != env.f {
                    return Ok(());
                }
                self.pair_keys(
                    ticket,
                    &env.f,
                    &key_bytes(&j.inviter_ek).ok_or("invalid saved inviter key")?,
                    false,
                )?
                .inviter_host_m2p
            }
            MacPairPhase::Req if env.k == KID_TICKET => {
                crypto::ticket_key(&self.store.mesh_ticket(ticket)?.1, ticket)
            }
            _ => return Ok(()),
        };
        let Ok(plain) = envelope::open_plain(&key, Scope::Topic(topic), &env) else {
            return Ok(());
        };
        if !in_pairing_window(plain.ts, created, expires, self.now()) {
            return Ok(());
        }
        match (phase, plain.t.as_str()) {
            (MacPairPhase::Req, PeerRequest::TYPE) => {
                if let Ok(req) = serde_json::from_value::<PeerRequest>(plain.b) {
                    if req.mac_id == env.f && crypto::id_to_bytes(&req.mac_id).is_some() {
                        self.claim(ticket, claim, req).await?;
                    }
                }
            }
            (MacPairPhase::Res, ty) if state.joins[ticket].inviter_mac_id == env.f => {
                if ty == PeerAccept::TYPE {
                    if let Ok(accept) = serde_json::from_value::<PeerAccept>(plain.b) {
                        if accept.ticket_id == ticket && accept.claim_id == claim {
                            self.accept_join(ticket).await?;
                        }
                    }
                } else if ty == PeerReject::TYPE {
                    if let Ok(reject) = serde_json::from_value::<PeerReject>(plain.b) {
                        self.close_join(ticket, JoinStage::Rejected, &reject.reason)
                            .await?;
                    }
                }
            }
            (MacPairPhase::Done, PeerDone::TYPE) => {
                if let Ok(done) = serde_json::from_value::<PeerDone>(plain.b) {
                    if done.ticket_id == ticket && done.claim_id == claim {
                        self.confirm_invite(ticket, claim).await?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn pair_keys(
        &self,
        ticket: &str,
        remote: &str,
        public: &[u8; 32],
        inviter: bool,
    ) -> Result<MultiplexKeys, String> {
        let (pair, secret) = self.store.mesh_ticket(ticket)?;
        let shared = pair
            .diffie_hellman(public)
            .ok_or("invalid pairing public key")?;
        let (h, o, eh, eo) = if inviter {
            (&*self.mac_id, remote, &pair.public, public)
        } else {
            (remote, &*self.mac_id, public, &pair.public)
        };
        Ok(crypto::derive_multiplex_keys(
            &secret, h, o, ticket, eh, eo, &shared,
        ))
    }

    async fn claim(&mut self, ticket: &str, id: &str, req: PeerRequest) -> Result<(), String> {
        let Some(public) = key_bytes(&req.ek) else {
            return Ok(());
        };
        if claim_id(&req.mac_id, &public) != id
            || self.store.mesh.invites[ticket].claims.contains_key(id)
        {
            return Ok(());
        }
        let keys = self.pair_keys(ticket, &req.mac_id, &public, true)?;
        let mut next = self.store.mesh.clone();
        let invite = next.invites.get_mut(ticket).unwrap();
        invite.claims.insert(
            id.into(),
            ClaimInfo {
                mac_id: req.mac_id.clone(),
                name: mac_name(&req.name),
                ek: req.ek,
                sas: keys.sas,
            },
        );
        if matches!(invite.stage, InviteStage::Approved | InviteStage::Done) {
            let denial = self.reject_packet(ticket, id, &invite.claims[id], "contested")?;
            return self
                .commit_mac(
                    next,
                    vec![denial, self.clear(ticket, MacPairPhase::Req, id)],
                )
                .await;
        }
        if invite.selected_claim_id.is_some() {
            return self
                .reject_claims(next, ticket, InviteStage::Contested, "contested")
                .await;
        }
        if next.admit(&req.mac_id, &self.fingerprint()).is_err() {
            return self
                .reject_claims(next, ticket, InviteStage::Rejected, "unavailable")
                .await;
        }
        let invite = next.invites.get_mut(ticket).unwrap();
        invite.selected_claim_id = Some(id.into());
        invite.stage = InviteStage::Requested;
        self.commit_mac(next, vec![]).await?;
        self.notify_claim(&self.store.mesh.invites[ticket]);
        Ok(())
    }

    pub(super) async fn decide(
        &mut self,
        ticket: &str,
        id: &str,
        allow: bool,
    ) -> Result<(), String> {
        self.expire_mac_pairings().await;
        let mut next = self.store.mesh.clone();
        let invite = next
            .invites
            .get(ticket)
            .filter(|i| {
                i.broker_fingerprint == self.fingerprint()
                    && i.stage == InviteStage::Requested
                    && i.selected_claim_id.as_deref() == Some(id)
            })
            .ok_or("Computer pairing request is no longer pending")?;
        if !allow {
            return self
                .commit_rejection(next, ticket, InviteStage::Rejected, "denied")
                .await;
        }
        let claim = &invite.claims[id];
        if next.admit(&claim.mac_id, &self.fingerprint()).is_err() {
            self.reject_claims(next, ticket, InviteStage::Rejected, "unavailable")
                .await?;
            return Err("Computer unavailable or linked computer limit reached".into());
        }
        let public = key_bytes(&claim.ek).ok_or("invalid saved claim")?;
        let keys = self.pair_keys(ticket, &claim.mac_id, &public, true)?;
        next.pending_unpairs.remove(&claim.mac_id);
        self.store.put_mesh_keys(&claim.mac_id, &keys, true)?;
        self.forget_mac_session(&claim.mac_id);
        next.peer_outbox.retain(|_, op| op.host_id != claim.mac_id);
        next.peers.insert(
            claim.mac_id.clone(),
            peer(
                self.fingerprint(),
                self.user.clone(),
                &claim.mac_id,
                &claim.name,
                PeerState::PendingConfirm,
                self.now(),
            ),
        );
        next.invites.get_mut(ticket).unwrap().stage = InviteStage::Approved;
        let reply = self.packet(
            topic_mac_join_filter(&self.user, ticket, id),
            &keys.inviter_host_m2p,
            KID_PAIR,
            &PeerAccept {
                ticket_id: ticket.into(),
                claim_id: id.into(),
            },
            true,
        );
        self.commit_mac(next, vec![reply]).await
    }

    async fn accept_join(&mut self, ticket: &str) -> Result<(), String> {
        let mut next = self.store.mesh.clone();
        let join = next.joins.get_mut(ticket).unwrap();
        let keys = self.pair_keys(
            ticket,
            &join.inviter_mac_id,
            &key_bytes(&join.inviter_ek).ok_or("invalid saved inviter key")?,
            false,
        )?;
        next.pending_unpairs.remove(&join.inviter_mac_id);
        self.store
            .put_mesh_keys(&join.inviter_mac_id, &keys, false)?;
        self.forget_mac_session(&join.inviter_mac_id);
        next.peer_outbox
            .retain(|_, op| op.host_id != join.inviter_mac_id);
        next.peers.insert(
            join.inviter_mac_id.clone(),
            peer(
                self.fingerprint(),
                self.user.clone(),
                &join.inviter_mac_id,
                &join.inviter_name,
                PeerState::Active,
                self.now(),
            ),
        );
        let topic = topic_mac_pair(&self.user, ticket, MacPairPhase::Done, &join.claim_id);
        let done = self.packet(
            topic,
            &keys.inviter_host_p2m,
            KID_PAIR,
            &PeerDone {
                ticket_id: ticket.into(),
                claim_id: join.claim_id.clone(),
            },
            true,
        );
        let clear = self.clear(ticket, MacPairPhase::Req, &join.claim_id);
        join.stage = JoinStage::Accepted;
        self.commit_mac(next, vec![done, clear]).await
    }

    async fn confirm_invite(&mut self, ticket: &str, claim: &str) -> Result<(), String> {
        let mut next = self.store.mesh.clone();
        let invite = next.invites.get_mut(ticket).unwrap();
        let id = &invite.claims[claim].mac_id;
        let peer = next
            .peers
            .get_mut(id)
            .ok_or("Computer awaiting confirmation not found")?;
        peer.state = PeerState::Active;
        peer.last_seen_at_ms = self.now();
        invite.stage = InviteStage::Done;
        next.finish(ticket, self.now());
        let cleanup = vec![
            self.clear(ticket, MacPairPhase::Res, claim),
            self.clear(ticket, MacPairPhase::Done, claim),
        ];
        self.commit_mac(next, cleanup).await?;
        self.host.on_mac_pairing_ended(ticket, claim);
        Ok(())
    }

    pub(super) async fn close_invite(
        &mut self,
        ticket: &str,
        stage: InviteStage,
        reason: &str,
    ) -> Result<(), String> {
        let next = self.store.mesh.clone();
        if !next.invites.get(ticket).is_some_and(|i| {
            (stage == InviteStage::Expired || i.broker_fingerprint == self.fingerprint())
                && i.stage.pending()
        }) {
            return Err("Computer invitation is no longer pending".into());
        }
        self.reject_claims(next, ticket, stage, reason).await
    }

    fn reject_packet(
        &self,
        ticket: &str,
        id: &str,
        claim: &ClaimInfo,
        reason: &str,
    ) -> Result<Publication, String> {
        let public = key_bytes(&claim.ek).ok_or("invalid saved claimant key")?;
        let keys = self.pair_keys(ticket, &claim.mac_id, &public, true)?;
        let (broker, user) = self.ticket_broker(ticket);
        let mut packet = self.packet(
            topic_mac_join_filter(user, ticket, id),
            &keys.inviter_host_m2p,
            KID_PAIR,
            &PeerReject {
                reason: reason.into(),
            },
            true,
        );
        packet.broker_fingerprint = broker.into();
        Ok(packet)
    }

    async fn reject_claims(
        &mut self,
        next: MultiplexState,
        ticket: &str,
        stage: InviteStage,
        reason: &str,
    ) -> Result<(), String> {
        let claim = next.invites[ticket].selected_claim_id.clone();
        self.commit_rejection(next, ticket, stage, reason).await?;
        if let Some(claim) = claim {
            self.host.on_mac_pairing_ended(ticket, &claim);
        }
        Ok(())
    }
    async fn commit_rejection(
        &mut self,
        mut next: MultiplexState,
        ticket: &str,
        stage: InviteStage,
        reason: &str,
    ) -> Result<(), String> {
        let invite = next.invites.get_mut(ticket).unwrap();
        let pending_peer = if invite.stage == InviteStage::Approved {
            invite
                .selected_claim_id
                .as_ref()
                .map(|id| invite.claims[id].mac_id.clone())
        } else {
            None
        };
        let mut outgoing = Vec::new();
        if stage == InviteStage::Expired {
            for claim in invite.claims.keys() {
                for phase in [MacPairPhase::Req, MacPairPhase::Res, MacPairPhase::Done] {
                    outgoing.push(self.clear(ticket, phase, claim));
                }
            }
        } else if !invite.claims.is_empty() {
            for (id, claim) in &invite.claims {
                outgoing.push(self.clear(ticket, MacPairPhase::Req, id));
                match self.reject_packet(ticket, id, claim, reason) {
                    Ok(p) => outgoing.push(p),
                    Err(e) => self.report_mac_error(Err(e)),
                }
            }
        }
        invite.stage = stage;
        if let Some(id) = &pending_peer {
            next.retire_peer(id);
            self.queue_unpair(&mut next, id, &mut outgoing);
        }
        next.finish(ticket, self.now());
        self.commit_mac(next, outgoing).await
    }

    pub(super) async fn close_join(
        &mut self,
        ticket: &str,
        stage: JoinStage,
        reason: &str,
    ) -> Result<(), String> {
        let mut next = self.store.mesh.clone();
        let join = next
            .joins
            .get_mut(ticket)
            .filter(|j| {
                (stage == JoinStage::Expired || j.broker_fingerprint == self.fingerprint())
                    && (j.stage == JoinStage::Joining
                        || (stage == JoinStage::Expired && j.stage == JoinStage::Accepted))
            })
            .ok_or("Request to link computers is no longer pending")?;
        let mut cleanup = vec![
            self.clear(ticket, MacPairPhase::Req, &join.claim_id),
            self.clear(ticket, MacPairPhase::Res, &join.claim_id),
        ];
        let unconfirmed = (join.stage == JoinStage::Accepted).then(|| join.inviter_mac_id.clone());
        if unconfirmed.is_some() {
            cleanup.push(self.clear(ticket, MacPairPhase::Done, &join.claim_id));
        }
        join.stage = stage;
        join.reason = Some(reason.into());
        if let Some(id) = unconfirmed {
            self.queue_unpair(&mut next, &id, &mut cleanup);
            next.retire_peer(&id);
        }
        next.finish(ticket, self.now());
        self.commit_mac(next, cleanup).await
    }

    pub(super) async fn expire_mac_pairings(&mut self) {
        let now = self.now();
        let invites: Vec<_> = self
            .store
            .mesh
            .invites
            .values()
            .filter(|i| i.stage.pending() && i.expires_at_ms <= now)
            .map(|i| i.ticket_id.clone())
            .collect();
        for ticket in invites {
            let result = self
                .close_invite(&ticket, InviteStage::Expired, "expired")
                .await;
            self.report_mac_error(result);
        }
        let joins: Vec<_> = self
            .store
            .mesh
            .joins
            .values()
            .filter(|j| j.stage.pending() && j.expires_at_ms <= now)
            .map(|j| j.ticket_id.clone())
            .collect();
        for ticket in joins {
            let result = self
                .close_join(&ticket, JoinStage::Expired, "expired")
                .await;
            self.report_mac_error(result);
        }
        let cleanup: Vec<_> = self
            .store
            .mesh
            .retained_until
            .iter()
            .flat_map(|(broker, topics)| {
                topics
                    .iter()
                    .filter(move |(_, expires)| **expires <= now)
                    .map(move |(topic, _)| Self::tombstone(broker, topic.clone()))
            })
            .collect();
        if self
            .store
            .mesh
            .pending_unpairs
            .values()
            .any(|p| p.expires_at_ms <= now)
            || self
                .store
                .mesh
                .invites
                .values()
                .any(|i| i.awaits_late_claims() && i.expires_at_ms <= now)
            || !cleanup.is_empty()
            || self
                .store
                .mesh
                .terminal_tickets
                .values()
                .any(|at| *at < now)
        {
            let mut next = self.store.mesh.clone();
            next.prune_terminal(now);
            let result = self.commit_mac(next, cleanup).await;
            self.report_mac_error(result);
        }
    }

    fn queue_unpair(
        &mut self,
        next: &mut MultiplexState,
        id: &str,
        outgoing: &mut Vec<Publication>,
    ) {
        match self.unpair_packet(id) {
            Ok(packet) => {
                next.remember_unpair(
                    id,
                    PendingUnpair {
                        expires_at_ms: self.now() + INVITE_TTL_SECS * 1000,
                        packet: packet.clone(),
                    },
                );
                outgoing.push(packet);
            }
            Err(error) => self.report_mac_error(Err(format!(
                "Computer unlinked locally. Could not notify the other computer: {error}"
            ))),
        }
    }

    fn unpair_packet(&self, id: &str) -> Result<Publication, String> {
        let keys = self
            .store
            .mesh_host_keys(id)
            .ok_or("Missing pairing keys for the linked computer")?;
        let peer = &self.store.mesh.peers[id];
        let mut packet = self.packet(
            wire::topic_up(&peer.broker_username, id),
            &keys.p2m,
            KID_PAIR,
            &MacUnpair {
                expires_at_ms: self.now() + INVITE_TTL_SECS * 1000,
            },
            false,
        );
        packet.broker_fingerprint = peer.broker_fingerprint.clone();
        Ok(packet)
    }

    pub(super) async fn remove_mac(&mut self, id: &str, notify: bool) -> Result<(), String> {
        let mut next = self.store.mesh.clone();
        if !next.retire_peer(id) {
            return Err("Unknown linked computer".into());
        }
        let pending = next
            .invites
            .values()
            .find(|i| {
                i.stage == InviteStage::Approved
                    && i.selected_claim_id
                        .as_ref()
                        .is_some_and(|c| i.claims[c].mac_id == id)
            })
            .map(|i| i.ticket_id.clone());
        if let Some(ticket) = pending {
            return self
                .reject_claims(next, &ticket, InviteStage::Cancelled, "cancelled")
                .await;
        }
        let accepted = next
            .joins
            .values_mut()
            .find(|j| j.stage == JoinStage::Accepted && j.inviter_mac_id == id);
        let mut cleanup = Vec::new();
        if let Some(join) = accepted {
            join.stage = JoinStage::Cancelled;
            join.reason = Some("revoked".into());
            cleanup.push(self.clear(&join.ticket_id, MacPairPhase::Done, &join.claim_id));
            let ticket = join.ticket_id.clone();
            next.finish(&ticket, self.now());
        }
        if notify {
            self.queue_unpair(&mut next, id, &mut cleanup);
        }
        self.commit_mac(next, cleanup).await
    }

    /// Return true only when a Mac authenticated the packet. A phone can have an independent key on the same topic.
    pub(super) async fn mac_channel_packet(
        &mut self,
        topic: &str,
        payload: &[u8],
        down: bool,
    ) -> bool {
        let Ok(frame) = envelope::parse_frame(payload) else {
            return false;
        };
        let id = &frame.sender;
        if frame.kid != KID_PAIR
            || self
                .store
                .mesh
                .peers
                .get(id)
                .is_none_or(|p| p.broker_fingerprint != self.fingerprint())
        {
            return false;
        }
        let opened = if down {
            self.store.mesh_host_keys(id).and_then(|k| {
                envelope::open_downlink(&k.m2p, topic, &frame, self.host_sessions.contains_key(id))
                    .ok()
            })
        } else {
            self.store
                .mesh_peer_keys(id)
                .filter(|_| !frame.compressed)
                .and_then(|k| envelope::open_message(&k.p2m, Scope::Topic(topic), &frame).ok())
        };
        let (plain, blob) = match opened {
            Some(Opened::Message(plain)) => (plain, None),
            Some(Opened::Blob { head, bytes })
                if head.b.get("data").is_none()
                    && (if down {
                        head.t == wire::t::ASSET_CHUNK
                            || head.t == super::mx::RequestBodyChunk::TYPE
                    } else {
                        head.t == wire::t::UPLOAD_CHUNK
                    }) =>
            {
                (head, Some(bytes))
            }
            Some(_) => return true,
            None => return false,
        };
        let is_unpair = plain.t == wire::t::UNPAIR || (down && plain.t == wire::t::UNPAIRED);
        let now = self.now();
        let extended = is_unpair
            && plain
                .b
                .get("expiresAtMs")
                .and_then(|v| v.as_i64())
                .is_some_and(|until| {
                    until >= now
                        && until <= plain.ts.saturating_add(INVITE_TTL_SECS * 1000)
                        && plain.ts <= now.saturating_add(CLOCK_SKEW_MS)
                });
        if extended || plain.ts.abs_diff(now) <= CLOCK_SKEW_MS as u64 {
            if is_unpair {
                let result = self.remove_mac(id, false).await;
                self.report_mac_error(result);
            } else if !down
                && plain.t == wire::t::HELLO
                && serde_json::from_value::<wire::Hello>(plain.b.clone()).is_ok()
            {
                let pending = self
                    .store
                    .mesh
                    .invites
                    .values()
                    .filter(|i| i.stage == InviteStage::Approved && i.expires_at_ms > self.now())
                    .find_map(|i| {
                        let c = i.selected_claim_id.as_ref()?;
                        (i.claims[c].mac_id == *id).then(|| (i.ticket_id.clone(), c.clone()))
                    });
                if let Some((ticket, claim)) = pending {
                    let result = self.confirm_invite(&ticket, &claim).await;
                    self.report_mac_error(result);
                }
            }
            if !is_unpair && self.active_pair(id) {
                if down {
                    self.receive_peer_message(id, plain, blob);
                } else {
                    self.dispatch_mac(id, plain, blob, payload.len()).await;
                }
            }
        }
        true
    }
}

fn filters(state: &MultiplexState, user: &str, broker: &str) -> Vec<String> {
    let mut topics: Vec<_> = state
        .invites
        .values()
        .filter(|i| i.broker_fingerprint == broker && i.stage.pending())
        .map(|i| topic_mac_invite_filter(user, &i.ticket_id))
        .chain(
            state
                .joins
                .values()
                .filter(|j| j.broker_fingerprint == broker && j.stage == JoinStage::Joining)
                .map(|j| topic_mac_join_filter(user, &j.ticket_id, &j.claim_id)),
        )
        .collect();
    if state
        .invites
        .values()
        .any(|i| i.broker_fingerprint == broker && i.awaits_late_claims())
    {
        topics.push(format!("ah/{user}/p/+/req/+"));
    }
    topics
}

fn peer(
    broker_fingerprint: String,
    broker_username: String,
    id: &str,
    name: &str,
    state: PeerState,
    now: i64,
) -> MacPeer {
    MacPeer {
        broker_fingerprint,
        broker_username,
        host_id: id.into(),
        peer_id: id.into(),
        name: name.into(),
        alias: None,
        icon: None,
        icon_override: None,
        state,
        created_at_ms: now,
        last_seen_at_ms: now,
        sas_verified_at_ms: Some(now),
        receive_paused: false,
        last_enqueue_seq: 0,
    }
}

pub(super) fn mac_name(name: &str) -> String {
    name.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect()
}
