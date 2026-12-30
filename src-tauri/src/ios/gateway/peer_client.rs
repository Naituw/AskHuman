//! Peer role. All revisions, body fetches, acknowledgements and Watch generations belong to
//! one Origin on the gateway's existing MQTT connection.

use super::*;
use crate::ios::multiplex::presence::{ACTIVE_HEARTBEAT_MS, MAX_PENDING_PER_PEER};
use crate::ios::wire::{RequestView, ASSET_CHUNK_BYTES};
use std::collections::BTreeSet;

const RETRY_MS: i64 = 5_000;
const HELLO_COOLDOWN_MS: i64 = 30_000;
pub(super) const MAX_MAC_BODY_BYTES: usize = 10 * 1024 * 1024;
pub(super) const BODY_BUDGET_BYTES: usize = 32 * 1024 * 1024;
const SUBMISSION_TIMEOUT_MS: i64 = 30_000;
const MAX_UNRESOLVED_EMPTY_REPLIES: u8 = 3;

#[derive(Clone, Copy, Debug)]
struct UnresolvedEntry {
    since_ms: i64,
    empty_replies: u8,
    awaiting_reply: bool,
    paused_for_truncation: bool,
}

impl UnresolvedEntry {
    fn new(now: i64) -> Self {
        Self {
            since_ms: now,
            empty_replies: 0,
            awaiting_reply: false,
            paused_for_truncation: false,
        }
    }
}

#[derive(Default)]
struct Fetch {
    bytes: Vec<u8>,
    sha256: Option<String>,
    total: Option<usize>,
    requested_at: i64,
}

#[derive(Default)]
pub(super) struct HostSession {
    pub online: bool,
    nonce: String,
    epoch: Option<String>,
    attempts: u8,
    last_hello: i64,
    acked: bool,
    inbox_rev: Option<u64>,
    agents_rev: Option<u64>,
    away_rev: Option<u64>,
    marks_rev: Option<u64>,
    agents: BTreeMap<String, AgentView>,
    pending_at_origin: BTreeSet<String>,
    held: BTreeSet<String>,
    // IDs missing from the pending snapshot, tracked with bounded outcome probe counts.
    unresolved_held: BTreeMap<String, UnresolvedEntry>,
    // True when the latest unpaused inbox snapshot hit MAX_PENDING_PER_PEER, so absence from the
    // snapshot cannot prove a request is no longer pending on Origin.
    snapshot_truncated: bool,
    // Guards event-driven inbox RESYNC after a full snapshot drains below MAX_PENDING_PER_PEER.
    resync_pending: bool,
    last_outcome_query: Option<i64>,
    receive_rev: u64,
    synced_receive_rev: Option<u64>,
    bodies: HashMap<String, Fetch>,
    assets: HashMap<(String, Option<String>), Fetch>,
    activity: Option<(bool, i64)>,
    seq: u64,
    alert_after: u64,
    watch: Option<String>,
    generation: u64,
    watch_seq: u64,
    desktop_generation: Option<u64>,
    last_submit: HashMap<String, i64>,
    // Maps outbound history and document link envelope message IDs (`plain.i`) to their `reqId`,
    // so an `error` referencing `plain.i` (e.g. `unknown_type` from an older Origin Mac) fails fast.
    asset_link_ops: HashMap<String, String>,
    history_ops: HashMap<String, String>,
    dedup: Dedup,
}

impl HostSession {
    fn reset(&mut self) {
        self.nonce = crypto::new_msg_id();
        self.attempts = 0;
        self.synced_receive_rev = None;
        self.acked = false;
        self.inbox_rev = None;
        self.pending_at_origin.clear();
        self.agents_rev = None;
        self.away_rev = None;
        self.marks_rev = None;
        self.activity = None;
        self.bodies.clear();
        self.assets.clear();
        self.watch_seq = 0;
        self.last_submit.clear();
        self.history_ops.clear();
        self.asset_link_ops.clear();
        self.snapshot_truncated = false;
        self.resync_pending = false;
        self.last_outcome_query = None;
        for entry in self.unresolved_held.values_mut() {
            entry.awaiting_reply = false;
            entry.empty_replies = 0;
            entry.paused_for_truncation = false;
        }
    }
    pub(super) fn ready(&self) -> bool {
        self.online && self.acked && self.inbox_rev.is_some()
    }
    #[cfg(test)]
    pub(super) fn is_held(&self, id: &str) -> bool {
        self.held.contains(id)
    }
    #[cfg(test)]
    pub(super) fn is_unresolved(&self, id: &str) -> bool {
        self.unresolved_held.contains_key(id)
    }
}

fn durable(ty: &str) -> bool {
    matches!(
        ty,
        t::ANSWER_SUBMIT
            | t::CONFIRM_DECIDE
            | t::INTERJECT_SEND
            | t::TASK_CREATE
            | t::AWAY_SET
            | t::TODO_OP
    )
}

impl IosGateway {
    /// Send a typed command to its Origin. Submissions persist before this method returns.
    #[allow(dead_code)]
    pub async fn remote_send<M: Msg>(&self, origin: &str, message: &M) -> Result<(), String> {
        self.remote_command(origin, M::TYPE, message.to_value())
            .await
    }

    /// Withdraw one unacknowledged durable submission from the persisted peer outbox.
    pub fn remote_withdraw_submission(&self, origin: &str, client_msg_id: &str) {
        let origin = origin.to_owned();
        let client_msg_id = client_msg_id.to_owned();
        let _ = self.cmd.send(Cmd::Run(Box::new(move |a| {
            a.withdraw_peer_submission(&origin, &client_msg_id);
        })));
    }

    /// Release popup admission (`held` / body fetch) for one remote request without withdrawing
    /// an in-flight durable submission or outcome reconciliation.
    pub fn remote_release_popup(&self, origin: &str, request_id: &str) {
        let origin = origin.to_owned();
        let request_id = request_id.to_owned();
        let _ = self.cmd.send(Cmd::Run(Box::new(move |a| {
            if let Some(s) = a.host_sessions.get_mut(&origin) {
                s.held.remove(&request_id);
                s.bodies.remove(&request_id);
            }
        })));
    }

    #[cfg(test)]
    pub(crate) async fn peer_holds_request(&self, origin: &str, request_id: &str) -> bool {
        let origin = origin.to_owned();
        let request_id = request_id.to_owned();
        let (tx, rx) = oneshot::channel();
        let _ = self.cmd.send(Cmd::Run(Box::new(move |a| {
            let held = a
                .host_sessions
                .get(&origin)
                .is_some_and(|s| s.held.contains(&request_id));
            let _ = tx.send(held);
        })));
        rx.await.unwrap_or(false)
    }

    /// Withdraw unacknowledged request submissions and popup admission (body fetch / `held`) for
    /// one remote request while preserving outcome reconciliation for requests still tracked by
    /// the host (used when the user explicitly dismisses a remote popup locally).
    pub fn remote_withdraw_request(&self, origin: &str, request_id: &str) {
        let origin = origin.to_owned();
        let request_id = request_id.to_owned();
        let _ = self.cmd.send(Cmd::Run(Box::new(move |a| {
            a.withdraw_peer_request(&origin, &request_id);
        })));
    }

    pub async fn remote_watch(
        &self,
        origin: &str,
        key: &str,
        generation: u64,
    ) -> Result<(), String> {
        self.remote_command(
            origin,
            t::WATCH_OPEN,
            serde_json::json!({"agentKey":key,"desktopGeneration":generation}),
        )
        .await
    }

    pub async fn remote_queue_edit(
        &self,
        origin: &str,
        mode: QueueEdit,
        send: wire::InterjectSend,
    ) -> Result<(), String> {
        let mut body = serde_json::json!(send);
        body["queueEdit"] = serde_json::json!(mode);
        self.remote_command(origin, t::INTERJECT_SEND, body).await
    }

    async fn remote_command(
        &self,
        origin: &str,
        ty: &'static str,
        body: Value,
    ) -> Result<(), String> {
        let (tx, rx) = oneshot::channel();
        let origin = origin.to_owned();
        self.cmd
            .send(Cmd::Run(Box::new(move |a| {
                let _ = tx.send(a.client_command(&origin, ty, body));
            })))
            .map_err(|_| "gateway stopped")?;
        rx.await.map_err(|_| "gateway stopped")?
    }

    #[allow(dead_code)]
    pub async fn remote_upload_chunk(
        &self,
        origin: &str,
        upload_id: &str,
        index: u64,
        bytes: Vec<u8>,
    ) -> Result<(), String> {
        let origin = origin.to_owned();
        let head = serde_json::json!({"uploadId":upload_id,"index":index});
        let (tx, rx) = oneshot::channel();
        self.cmd
            .send(Cmd::Run(Box::new(move |a| {
                let sent = a
                    .host_sessions
                    .get(&origin)
                    .filter(|s| s.ready())
                    .is_some_and(|s| {
                        a.uplink(&origin, &s.nonce, t::UPLOAD_CHUNK, head, Some(&bytes))
                    });
                let _ = tx.send(sent);
            })))
            .map_err(|_| "gateway stopped")?;
        if rx.await.unwrap_or(false) {
            Ok(())
        } else {
            Err("upload chunk could not be sent".into())
        }
    }

    pub async fn wait_for_mac_admission(&self, id: &str) -> bool {
        if !self.status.has_paired_mac.load(Ordering::Relaxed) {
            return false;
        }
        let mut changed = self.status.admission.subscribe();
        tokio::time::timeout(Duration::from_secs(wire::PUSH_FALLBACK_SECS), async {
            loop {
                if self.has_admitted_mac_peer(id).await {
                    return true;
                }
                let (tx, rx) = oneshot::channel();
                let request = id.to_owned();
                if self
                    .cmd
                    .send(Cmd::Run(Box::new(move |a| {
                        let delivered = a.requests.find(&request).is_some();
                        let possible = a.connected
                            && a.rt
                                .values()
                                .filter_map(|rt| rt.mac_receiver.as_ref())
                                .any(|m| {
                                    m.active(None, a.now(), a.host.alert_after_secs())
                                        && (m.reserved.contains(&request)
                                            || (!delivered
                                                && m.reserved.len() < MAX_PENDING_PER_PEER))
                                });
                        let _ = tx.send(possible);
                    })))
                    .is_err()
                    || !rx.await.unwrap_or(false)
                    || changed.changed().await.is_err()
                {
                    return false;
                }
            }
        })
        .await
        .unwrap_or(false)
    }

    pub async fn has_admitted_mac_peer(&self, request_id: &str) -> bool {
        let id = request_id.to_owned();
        let (tx, rx) = oneshot::channel();
        let _ = self.cmd.send(Cmd::Run(Box::new(move |a| {
            let _ = tx.send(a.active_mac(Some(&id), a.now(), a.host.alert_after_secs()));
        })));
        rx.await.unwrap_or(false)
    }

    #[allow(dead_code)]
    pub async fn winner_device_kind(&self, request_id: &str) -> Option<String> {
        let id = request_id.to_owned();
        let (tx, rx) = oneshot::channel();
        let _ = self.cmd.send(Cmd::Run(Box::new(move |a| {
            let _ = tx.send(
                a.store
                    .mesh
                    .outcomes
                    .get(&id)
                    .and_then(|o| o.winner_device_kind.clone()),
            );
        })));
        rx.await.ok().flatten()
    }
}

impl Actor {
    fn uplink(&self, id: &str, nonce: &str, ty: &str, body: Value, blob: Option<&[u8]>) -> bool {
        self.uplink_id(id, nonce, ty, body, blob).is_some()
    }

    fn uplink_id(
        &self,
        id: &str,
        nonce: &str,
        ty: &str,
        mut body: Value,
        blob: Option<&[u8]>,
    ) -> Option<String> {
        if !self.connected || !self.active_pair(id) {
            return None;
        }
        let keys = self.store.mesh_host_keys(id)?;
        let topic = wire::topic_up(&self.user, id);
        let scope = Scope::Topic(&topic);
        if ty != t::HELLO {
            body["macSession"] = nonce.into();
        }
        let plain = Plain::new(ty, body, self.now());
        let msg_id = plain.i.clone();
        let packet = if let Some(bytes) = blob {
            envelope::seal_blob(&keys.p2m, scope, &self.mac_id, keys.kid, &plain, bytes)?
        } else {
            envelope::seal_plain_as(
                &keys.p2m,
                scope,
                &self.mac_id,
                keys.kid,
                &plain,
                false,
                if ty == t::HELLO {
                    Format::Json
                } else {
                    Format::Binary
                },
            )
        };
        if packet.len() > wire::MAX_ENVELOPE_BYTES {
            return None;
        }
        self.outbox.send(topic, packet, false);
        Some(msg_id)
    }

    pub(super) fn update_receive_mode(&mut self, id: &str) {
        if let Some(s) = self.host_sessions.get_mut(id) {
            s.receive_rev += 1;
            s.activity = None;
            s.attempts = 0;
        }
    }

    pub(super) fn forget_mac_session(&mut self, id: &str) {
        self.rt.remove(&peer_host::recipient(id));
        self.drop_phone_uploads(&peer_host::recipient(id));
        if self.host_sessions.remove(id).is_some() || !self.host.remote_held_ids(id).is_empty() {
            self.host.on_remote_unpaired(id);
        }
    }

    pub(super) fn disconnect_macs(&mut self) {
        for (id, s) in &mut self.host_sessions {
            if s.online {
                self.host.on_remote_connection(id, false);
            }
            s.online = false;
            s.synced_receive_rev = None;
            s.inbox_rev = None;
            s.acked = false;
            s.attempts = 0;
            s.activity = None;
            s.resync_pending = false;
            s.last_outcome_query = None;
        }
    }

    pub(super) fn mac_presence(&mut self, id: &str, presence: Presence) {
        let key = peer_host::recipient(id);
        if self.presence_cache.contains_key(&key)
            || self.presence_cache.len() < PRESENCE_CACHE_MAX
            || self.active_pair(id)
        {
            self.presence_cache.insert(key.clone(), presence.clone());
        }
        if !self.active_pair(id) {
            return;
        }
        let s = self.host_sessions.entry(id.into()).or_default();
        let online = presence.o == 1;
        if !online || s.epoch != presence.e {
            if !online || s.epoch.is_some() {
                self.rt.remove(&key);
            }
            let failed_links: Vec<String> =
                s.asset_link_ops.drain().map(|(_, req_id)| req_id).collect();
            s.reset();
            s.epoch = presence.e;
            for req_id in failed_links {
                self.host.on_remote_asset_link(
                    id,
                    &wire::AssetLink {
                        req_id,
                        asset: None,
                        reason: Some("disconnected".into()),
                    },
                );
            }
        } else if let Some(rt) = self.rt.get_mut(&key) {
            rt.online = true;
        }
        if !online && s.online {
            self.host.on_remote_connection(id, false);
        }
        s.online = online;
    }

    pub(super) fn tick_mac_clients(&mut self, now: i64) {
        let ids: Vec<_> = self
            .store
            .mesh
            .peers
            .keys()
            .filter(|id| self.active_pair(id))
            .cloned()
            .collect();
        let removed: Vec<_> = self
            .host_sessions
            .keys()
            .filter(|id| !ids.contains(id))
            .cloned()
            .collect();
        for id in removed {
            self.forget_mac_session(&id);
        }
        for id in ids {
            if !self.host_sessions.contains_key(&id) {
                self.host_sessions
                    .insert(id.clone(), HostSession::default());
                if let Some(p) = self.presence_cache.get(&peer_host::recipient(&id)).cloned() {
                    self.mac_presence(&id, p);
                }
            }
            let mut s = self.host_sessions.remove(&id).unwrap();
            self.tick_client(&id, &mut s, now);
            self.host_sessions.insert(id, s);
        }
        self.tick_mac_receivers();
    }

    fn tick_client(&mut self, id: &str, s: &mut HostSession, now: i64) {
        let paused = self.store.mesh.peers[id].receive_paused;
        s.unresolved_held.retain(|_, entry| {
            now.saturating_sub(entry.since_ms) < mesh::OUTCOME_TTL_DAYS * 86_400_000
        });
        self.tick_hello(id, s, now, paused);
        if s.ready() && s.synced_receive_rev == Some(s.receive_rev) && !paused {
            let idle = self.host.mac_idle_secs();
            let active = idle.is_some_and(|secs| secs < s.alert_after);
            if s.activity.is_none_or(|(old, at)| {
                old != active || (active && now - at >= ACTIVE_HEARTBEAT_MS)
            }) {
                s.seq += 1;
                let mut sample = mx::PeerActivity {
                    active,
                    idle_secs: idle.unwrap_or(u64::MAX),
                    seq: s.seq,
                }
                .to_value();
                sample["receiveRev"] = s.receive_rev.into();
                self.uplink(id, &s.nonce, mx::PeerActivity::TYPE, sample, None);
                s.activity = Some((active, now));
            }
        }
        if s.ready() {
            self.query_unresolved(id, s, now);
            for (request, fetch) in &mut s.bodies {
                if now - fetch.requested_at >= RETRY_MS {
                    self.fetch_body(id, &s.nonce, request, fetch);
                }
            }
            for (asset, fetch) in &mut s.assets {
                if now - fetch.requested_at >= RETRY_MS {
                    self.fetch_asset(id, &s.nonce, asset, fetch);
                }
            }
        }
        self.tick_submissions(id, s, now);
    }

    fn tick_hello(&self, id: &str, s: &mut HostSession, now: i64, paused: bool) {
        let handshake_due = s.online && (!s.ready() || s.synced_receive_rev != Some(s.receive_rev));
        if handshake_due && s.attempts > 3 && now - s.last_hello >= HELLO_COOLDOWN_MS {
            s.attempts = 0;
            if !s.ready() {
                s.reset();
            }
        }
        if handshake_due && s.attempts < 3 && (s.attempts == 0 || now - s.last_hello >= RETRY_MS) {
            let host_tracked = self.host.remote_held_ids(id);
            let hello = wire::Hello {
                platform: None,
                bg_mqtt_push: false,
                defer_sync: false,
                displayed_request_ids: Vec::new(),
                displayed_overflow: false,
                foreground: None,
                device_kind: Some("mac".into()),
                receive_paused: paused,
                mac_request_deflate: true,
                mac_full_view: true,
                held_request_ids: s
                    .held
                    .iter()
                    .chain(host_tracked.iter())
                    .chain(s.unresolved_held.keys())
                    .map(String::as_str)
                    .chain(
                        self.store
                            .mesh
                            .peer_outbox
                            .values()
                            .filter(|op| op.host_id == id)
                            .filter_map(|op| op.body["requestId"].as_str()),
                    )
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                nonce: s.nonce.clone(),
                proto: PROTO,
                app_ver: env!("CARGO_PKG_VERSION").into(),
                device_name: self.mac_name(),
                device_icon: Some(self.mac_icon().to_string()),
                traffic_usage: false,
                traffic_sync: false,
                lifecycle_results: false,
                lean_watch: false,
                lean_agents: false,
                compression: true,
                binary: true,
                inline_snapshot: false,
                inline_assets: true,
                // Keep todo links and the origin's `refs` sidecar so a receiving Mac can resolve them against synced local todos.
                message_refs: true,
                // Keep agent session links and pinned `kind == "agent"` `refs` so Desktop renders live `agent-ref` chips.
                agent_refs: true,
                // A receiving Mac keeps the marks of the sessions it lists, and its popups, Console and History draw them.
                session_marks: true,
            };
            let mut body = hello.to_value();
            body["receiveRev"] = s.receive_rev.into();
            body["peerEpoch"] = self.epoch.clone().into();
            body["originEpoch"] = s.epoch.clone().into();
            self.uplink(id, &s.nonce, t::HELLO, body, None);
            s.attempts += 1;
            s.last_hello = now;
        }
        if handshake_due && s.attempts == 3 && now - s.last_hello >= RETRY_MS {
            self.host.on_remote_error(id, &s.nonce, "hello_timeout");
            s.last_hello = now;
            s.attempts += 1;
        }
    }

    fn tick_submissions(&mut self, id: &str, s: &mut HostSession, now: i64) {
        let mut expired = Vec::new();
        let mut queued: Vec<_> = self
            .store
            .mesh
            .peer_outbox
            .iter()
            .filter(|(_, item)| item.host_id == id)
            .collect();
        queued.sort_by_key(|(_, item)| item.enqueue_seq);
        // Request answers/confirmations are independent compare-and-set decisions per requestId,
        // so one stuck or unresolved request must never head-of-line block other requests or
        // ordered control writes (away/todo/interject/task). Control writes keep strict FIFO.
        let mut control_head_taken = false;
        let mut request_heads = std::collections::HashSet::<String>::new();
        for (op, item) in queued {
            if !item.timeout_reported && now - item.created_at_ms >= SUBMISSION_TIMEOUT_MS {
                expired.push(op.clone());
            }
            let is_request_op =
                matches!(item.msg_type.as_str(), t::ANSWER_SUBMIT | t::CONFIRM_DECIDE);
            let eligible_lane = if is_request_op {
                let req_id = item.body["requestId"].as_str().unwrap_or_default();
                let is_head = request_heads.insert(req_id.to_owned());
                is_head
                    && !s
                        .unresolved_held
                        .get(req_id)
                        .is_some_and(|entry| !entry.paused_for_truncation)
            } else {
                let is_head = !control_head_taken;
                control_head_taken = true;
                is_head
            };
            if eligible_lane
                && s.ready()
                && s.last_submit.get(op).is_none_or(|at| now - at >= RETRY_MS)
            {
                self.uplink(id, &s.nonce, &item.msg_type, item.body.clone(), None);
                s.last_submit.insert(op.clone(), now);
            }
        }
        if !expired.is_empty() {
            let mut next = self.store.mesh.clone();
            for op in &expired {
                next.peer_outbox.get_mut(op).unwrap().timeout_reported = true;
            }
            let saved = self.store.save_mesh(next);
            if saved.is_ok() {
                for op in expired {
                    self.host
                        .on_remote_error(id, op.split_once('/').unwrap().1, "timeout");
                }
            }
            self.report_mac_error(saved);
        }
    }

    fn client_command(&mut self, id: &str, ty: &str, mut body: Value) -> Result<(), String> {
        if !self.active_pair(id) {
            return Err("Unknown linked device".into());
        }
        if durable(ty) {
            let op = body["clientMsgId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("missing clientMsgId")?;
            let op = format!("{id}/{op}");
            if let Some(held) = self.store.mesh.peer_outbox.get(&op) {
                return if held.host_id == id && held.msg_type == ty && held.body == body {
                    Ok(())
                } else {
                    Err("conflicting clientMsgId".into())
                };
            }
            let mut next = self.store.mesh.clone();
            let peer = next.peers.get_mut(id).unwrap();
            peer.last_enqueue_seq += 1;
            next.peer_outbox.insert(
                op,
                mesh::OutboundSubmission {
                    enqueue_seq: peer.last_enqueue_seq,
                    host_id: id.into(),
                    msg_type: ty.into(),
                    body,
                    created_at_ms: self.now(),
                    timeout_reported: false,
                },
            );
            let result = self.store.save_mesh(next);
            self.refresh_status();
            return result;
        }
        let now = self.now();
        if ty == t::WATCH_CLOSE {
            if let Some(s) = self.host_sessions.get_mut(id) {
                body["generation"] = s.generation.into();
                if s.watch.as_deref() == body["agentKey"].as_str() {
                    s.watch = None;
                }
                if s.ready() {
                    let nonce = s.nonce.clone();
                    let _ = self.uplink(id, &nonce, ty, body, None);
                }
            }
            return Ok(());
        }
        let s = self
            .host_sessions
            .get_mut(id)
            .filter(|s| s.ready())
            .ok_or("The linked device is offline or syncing")?;
        if ty == t::WATCH_OPEN {
            s.desktop_generation = body
                .as_object_mut()
                .and_then(|o| o.remove("desktopGeneration"))
                .and_then(|n| n.as_u64());
            s.generation += 1;
            s.watch = body["agentKey"].as_str().map(str::to_owned);
            s.watch_seq = 0;
            body["generation"] = s.generation.into();
        } else if ty == t::ASSET_GET {
            let get: wire::AssetGet =
                serde_json::from_value(body.clone()).map_err(|e| e.to_string())?;
            if get.from != 0 {
                return Err("asset fetch starts at chunk zero".into());
            }
            s.assets.insert(
                (get.asset_id, get.variant),
                Fetch {
                    requested_at: now,
                    ..Default::default()
                },
            );
            body["count"] = 1.into();
        }
        let req_id = matches!(ty, t::HISTORY_SESSION_GET | t::ASSET_LINK_GET)
            .then(|| body["reqId"].as_str().map(str::to_owned))
            .flatten();
        let nonce = s.nonce.clone();
        let Some(msg_id) = self.uplink_id(id, &nonce, ty, body, None) else {
            return Err("message could not be sent".into());
        };
        if let Some(req_id) = req_id {
            if let Some(s) = self.host_sessions.get_mut(id) {
                let ops = if ty == t::ASSET_LINK_GET {
                    &mut s.asset_link_ops
                } else {
                    &mut s.history_ops
                };
                if ops.len() >= 64 {
                    ops.clear();
                }
                ops.insert(msg_id, req_id);
            }
        }
        Ok(())
    }

    fn fetch_body(&self, id: &str, nonce: &str, request: &str, fetch: &mut Fetch) {
        fetch.requested_at = self.now();
        self.uplink(
            id,
            nonce,
            mx::RequestBodyGet::TYPE,
            mx::RequestBodyGet {
                id: request.into(),
                offset: Some(fetch.bytes.len() as u32),
                max_chunks: Some(1),
            }
            .to_value(),
            None,
        );
    }

    fn fetch_asset(
        &self,
        id: &str,
        nonce: &str,
        asset: &(String, Option<String>),
        fetch: &mut Fetch,
    ) {
        fetch.requested_at = self.now();
        self.uplink(
            id,
            nonce,
            t::ASSET_GET,
            wire::AssetGet {
                asset_id: asset.0.clone(),
                from: (fetch.bytes.len() / ASSET_CHUNK_BYTES) as u64,
                count: 1,
                variant: asset.1.clone(),
            }
            .to_value(),
            None,
        );
    }

    fn ack_request(&self, id: &str, s: &HostSession, request: &str) {
        let mut ack = wire::RequestAck {
            request_id: request.to_owned(),
        }
        .to_value();
        ack["receiveRev"] = s.receive_rev.into();
        self.uplink(id, &s.nonce, t::REQUEST_ACK, ack, None);
    }

    fn query_unresolved(&self, id: &str, s: &mut HostSession, now: i64) {
        let ids: Vec<String> = s
            .unresolved_held
            .iter()
            .filter(|(_, entry)| !entry.paused_for_truncation)
            .map(|(req_id, _)| req_id.clone())
            .collect();
        if !ids.is_empty() && s.last_outcome_query.is_none_or(|at| now - at >= RETRY_MS) {
            let query = mx::RequestOutcomeGet { ids };
            if self.uplink(
                id,
                &s.nonce,
                mx::RequestOutcomeGet::TYPE,
                query.to_value(),
                None,
            ) {
                for entry in s.unresolved_held.values_mut() {
                    if !entry.paused_for_truncation {
                        entry.awaiting_reply = true;
                    }
                }
                s.last_outcome_query = Some(now);
            }
        }
    }

    fn withdraw_peer_submission(&mut self, host: &str, client_msg_id: &str) {
        let key = format!("{host}/{client_msg_id}");
        if self.store.mesh.peer_outbox.contains_key(&key) {
            let mut next = self.store.mesh.clone();
            next.peer_outbox.remove(&key);
            let result = self.store.save_mesh(next);
            self.report_mac_error(result);
            self.refresh_status();
        }
        if let Some(s) = self.host_sessions.get_mut(host) {
            s.last_submit.remove(&key);
        }
    }

    fn host_tracks_remote_request(&self, host: &str, request_id: &str) -> bool {
        self.host
            .remote_held_ids(host)
            .iter()
            .any(|id| id == request_id)
    }

    fn withdraw_peer_request(&mut self, host: &str, request_id: &str) {
        let removed_keys: Vec<String> = self
            .store
            .mesh
            .peer_outbox
            .iter()
            .filter(|(_, op)| {
                op.host_id == host
                    && matches!(op.msg_type.as_str(), t::ANSWER_SUBMIT | t::CONFIRM_DECIDE)
                    && op.body["requestId"].as_str() == Some(request_id)
            })
            .map(|(k, _)| k.clone())
            .collect();
        if !removed_keys.is_empty() {
            let mut next = self.store.mesh.clone();
            for key in &removed_keys {
                next.peer_outbox.remove(key);
            }
            let result = self.store.save_mesh(next);
            self.report_mac_error(result);
            self.refresh_status();
        }
        let host_tracks = self.host_tracks_remote_request(host, request_id);
        if let Some(s) = self.host_sessions.get_mut(host) {
            for key in &removed_keys {
                s.last_submit.remove(key);
            }
            s.held.remove(request_id);
            if !host_tracks {
                s.unresolved_held.remove(request_id);
            }
            s.bodies.remove(request_id);
        }
    }

    fn resolve_unresolved_as_expired(&mut self, host: &str, s: &mut HostSession, request_id: &str) {
        s.unresolved_held.remove(request_id);
        s.held.remove(request_id);
        s.bodies.remove(request_id);
        self.authoritative_resolution(
            host,
            s,
            &wire::ResolvedOutcome {
                this_desktop_won: Some(false),
                id: request_id.to_owned(),
                how: "expired".into(),
                by: None,
                cancel_reason: Some("origin_unresolved".into()),
                resolved_at_ms: self.now(),
            },
        );
    }

    pub(super) fn receive_peer_message(&mut self, id: &str, plain: Plain, blob: Option<Vec<u8>>) {
        let Some(mut s) = self.host_sessions.remove(id) else {
            return;
        };
        if s.online
            && plain.b["macSession"].as_str() == Some(&s.nonce)
            && s.dedup.insert(&plain.i, self.now())
        {
            self.apply_peer_message(id, &mut s, plain, blob);
        }
        self.host_sessions.insert(id.into(), s);
    }

    fn apply_peer_message(
        &mut self,
        id: &str,
        s: &mut HostSession,
        p: Plain,
        blob: Option<Vec<u8>>,
    ) {
        let b = &p.b;
        macro_rules! body {
            ($ty:ty) => {
                match serde_json::from_value::<$ty>(b.clone()) {
                    Ok(v) => v,
                    Err(_) => return,
                }
            };
        }
        let reply = || RemoteReply {
            origin: id,
            message_type: &p.t,
            body: b,
        };
        if p.t == t::ERROR && b["code"] == "hello_required" {
            for (_, req_id) in s.asset_link_ops.drain() {
                self.host.on_remote_asset_link(
                    id,
                    &wire::AssetLink {
                        req_id,
                        asset: None,
                        reason: Some("hello_required".into()),
                    },
                );
            }
            s.reset();
            s.epoch = b["epoch"].as_str().map(str::to_owned);
            return;
        }
        if p.t == t::HELLO_ACK {
            let ack = body!(wire::HelloAck);
            if ack.nonce == s.nonce && s.epoch.as_ref().is_none_or(|e| *e == ack.epoch) {
                if let Some(icon) = ack
                    .mac_icon
                    .as_deref()
                    .and_then(super::super::device_icon::normalize)
                {
                    let changed = self
                        .store
                        .mesh
                        .peers
                        .get(id)
                        .is_some_and(|p| p.icon.as_deref() != Some(icon));
                    if changed {
                        let _ = self.update_mac(id, |p| p.icon = Some(icon.to_string()));
                    }
                }
                self.host.on_remote_hello(&self.store.mesh.peers[id], &ack);
                s.epoch = Some(ack.epoch);
                s.acked = true;
                s.alert_after = b["alertAfterSecs"].as_u64().unwrap_or(60);
            }
            return;
        }
        if !s.acked {
            return;
        }
        let paused = self.store.mesh.peers[id].receive_paused;
        if matches!(
            p.t.as_str(),
            t::REQUEST_NEW | t::REQUEST_FULL | t::INBOX_SNAPSHOT
        ) && b["receiveRev"].as_u64().unwrap_or(0) != s.receive_rev
        {
            return;
        }
        match p.t.as_str() {
            t::MAC_INFO => {
                let info = body!(wire::MacInfo);
                let name = mac_pairing::mac_name(&info.mac_name);
                let icon = info
                    .mac_icon
                    .as_deref()
                    .and_then(super::super::device_icon::normalize)
                    .map(str::to_string);
                if self
                    .update_mac(id, |p| {
                        if !name.is_empty() {
                            p.name = name;
                        }
                        if let Some(icon) = icon {
                            p.icon = Some(icon);
                        }
                    })
                    .is_ok()
                {
                    if let Some(peer) = self.store.mesh.peers.get(id) {
                        self.host.on_remote_info(peer);
                    }
                }
            }
            t::INBOX_SNAPSHOT => self.receive_snapshot(id, s, body!(wire::InboxSnapshot), paused),
            t::REQUEST_NEW | t::REQUEST_FULL => self.receive_request_view(id, s, &p, paused),
            mx::RequestBodyChunk::TYPE => {
                self.receive_body_chunk(id, s, body!(mx::RequestBodyChunk), blob)
            }
            t::REQUEST_RESOLVED => {
                let r = body!(wire::RequestResolved);
                if !self.next_rev(id, &s.nonce, "inbox", &mut s.inbox_rev, b) {
                    return;
                }
                s.unresolved_held.remove(&r.request_id);
                s.held.remove(&r.request_id);
                s.bodies.remove(&r.request_id);
                self.authoritative_resolution(
                    id,
                    s,
                    &wire::ResolvedOutcome {
                        this_desktop_won: b["thisDesktopWon"].as_bool(),
                        id: r.request_id,
                        how: r.how,
                        by: r.by,
                        cancel_reason: r.cancel_reason,
                        resolved_at_ms: p.ts,
                    },
                );
                if !paused
                    && s.snapshot_truncated
                    && !s.resync_pending
                    && s.pending_at_origin.len() < MAX_PENDING_PER_PEER
                    && s.unresolved_held
                        .values()
                        .any(|entry| entry.paused_for_truncation)
                {
                    s.resync_pending = true;
                    self.uplink(
                        id,
                        &s.nonce,
                        t::RESYNC,
                        wire::Resync {
                            stream: "inbox".into(),
                        }
                        .to_value(),
                        None,
                    );
                }
            }
            mx::RequestOutcomeReply::TYPE => {
                for o in body!(mx::RequestOutcomeReply).outcomes {
                    s.unresolved_held.remove(&o.id);
                    s.held.remove(&o.id);
                    s.bodies.remove(&o.id);
                    self.authoritative_resolution(id, s, &o);
                }
                let mut vanished = Vec::new();
                for (req_id, entry) in &mut s.unresolved_held {
                    if entry.awaiting_reply {
                        entry.awaiting_reply = false;
                        if s.snapshot_truncated || paused {
                            entry.paused_for_truncation = true;
                        } else {
                            entry.empty_replies = entry.empty_replies.saturating_add(1);
                            if entry.empty_replies >= MAX_UNRESOLVED_EMPTY_REPLIES {
                                vanished.push(req_id.clone());
                            }
                        }
                    }
                }
                for req_id in vanished {
                    self.resolve_unresolved_as_expired(id, s, &req_id);
                }
            }
            t::AGENTS_SNAPSHOT => {
                let snap = body!(wire::AgentsSnapshot);
                if Some(&snap.epoch) != s.epoch.as_ref()
                    || s.agents_rev.is_some_and(|r| r > snap.rev)
                {
                    return;
                }
                s.agents_rev = Some(snap.rev);
                s.agents = snap
                    .agents
                    .into_iter()
                    .map(|a| (a.key.clone(), a))
                    .collect();
                self.host
                    .on_remote_agents(id, &s.agents.values().cloned().collect::<Vec<_>>());
            }
            t::AGENTS_DELTA => {
                let d = body!(wire::AgentsDelta);
                if !self.next_rev(id, &s.nonce, "agents", &mut s.agents_rev, b) {
                    return;
                }
                for key in d.remove {
                    s.agents.remove(&key);
                }
                for a in d.upsert {
                    s.agents.insert(a.key.clone(), a);
                }
                self.host
                    .on_remote_agents(id, &s.agents.values().cloned().collect::<Vec<_>>());
            }
            t::WATCH_FRAME | t::WATCH_CLOSED => {
                if b["generation"].as_u64() != Some(s.generation)
                    || s.watch.is_none()
                    || b["agentKey"].as_str() != s.watch.as_deref()
                {
                    return;
                }
                if p.t == t::WATCH_CLOSED {
                    s.watch = None;
                } else {
                    let seq = b["seq"].as_u64().unwrap_or(0);
                    if seq <= s.watch_seq {
                        return;
                    }
                    s.watch_seq = seq;
                }
                if let Some(generation) = s.desktop_generation {
                    let mut body = b.clone();
                    body["generation"] = generation.into();
                    self.host.on_remote_watch(RemoteReply {
                        body: &body,
                        ..reply()
                    });
                } else {
                    self.host.on_remote_watch(reply());
                }
            }
            mx::TranscriptPage::TYPE => self
                .host
                .on_remote_transcript(id, &body!(mx::TranscriptPage)),
            t::ANSWER_ACK | t::CONFIRM_ACK => self.host.on_remote_submit_ack(reply()),
            t::AWAY_STATE => {
                let state = body!(wire::AwayState);
                if s.away_rev.is_none_or(|rev| state.rev >= rev) {
                    s.away_rev = Some(state.rev);
                    self.host.on_remote_away(id, &state);
                }
                if let Some(op) = b["clientMsgId"].as_str() {
                    self.host.on_remote_submit_ack(reply());
                    if let Some(reason) = b["error"].as_str() {
                        self.host.on_remote_error(id, op, reason);
                    }
                }
            }
            t::MARKS_STATE => {
                let state = body!(wire::MarksState);
                // An older table and a repeated one are dropped, as the phone does: a revision only grows within one
                // session of that Mac, and its next `hello` starts a new one. The revision moves on only once the copy is
                // kept, so a table that could not be written is taken when it comes again.
                if s.marks_rev.is_none_or(|rev| state.rev > rev)
                    && self.host.on_remote_marks(id, &state)
                {
                    s.marks_rev = Some(state.rev);
                }
            }
            t::SESSION_EDIT_RESULT => {
                self.host
                    .on_remote_session_edit(id, &body!(wire::SessionEditResult));
            }
            t::TASK_OPTIONS | t::TASK_SKILLS | t::TASK_TODOS | t::TASK_STATUS => {
                self.host.on_remote_task_result(reply())
            }
            t::TODO_ACK | t::TODO_CHANGED | t::TODO_LIST | t::TODO_PROJECTS => {
                self.host.on_remote_todos(reply())
            }
            t::ASSET_LINK => {
                let link = body!(wire::AssetLink);
                s.asset_link_ops.retain(|_, req_id| req_id != &link.req_id);
                self.host.on_remote_asset_link(id, &link);
            }
            t::HISTORY_SESSION => {
                let page = body!(wire::SessionHistory);
                s.history_ops.retain(|_, req_id| req_id != &page.req_id);
                self.host.on_remote_session_history(id, &page);
            }
            t::INTERJECT_ACK | t::INTERJECT_CONSUMED | t::INTERJECT_STATE => {
                self.host.on_remote_interject(reply())
            }
            t::UPLOAD_ACK => self.host.on_remote_upload(reply()),
            t::ASSET_CHUNK => {
                let h = body!(wire::AssetChunk);
                self.receive_asset(id, s, h, b["requestedVariant"].as_str(), blob);
            }
            t::ASSET_ERROR => {
                let e = body!(wire::AssetError);
                s.assets.remove(&(
                    e.asset_id.clone(),
                    b["requestedVariant"].as_str().map(str::to_owned),
                ));
                self.host.on_remote_error(id, &e.asset_id, &e.reason);
            }
            t::ERROR => {
                let e = body!(wire::ErrorBody);
                if e.code == "not_found"
                    && s.bodies.remove(&e.reference).is_some()
                    && s.held.remove(&e.reference)
                {
                    s.unresolved_held
                        .entry(e.reference.clone())
                        .or_insert_with(|| UnresolvedEntry::new(self.now()));
                    self.query_unresolved(id, s, self.now());
                }
                if let Some(req_id) = s.asset_link_ops.remove(&e.reference) {
                    self.host.on_remote_asset_link(
                        id,
                        &wire::AssetLink {
                            req_id,
                            asset: None,
                            reason: Some(e.code.clone()),
                        },
                    );
                    return;
                }
                if let Some(req_id) = s.history_ops.remove(&e.reference) {
                    self.host.on_remote_error(id, &req_id, &e.code);
                }
                self.host.on_remote_error(id, &e.reference, &e.code);
            }
            _ => {}
        }
        let Some(op) = b["clientMsgId"].as_str() else {
            return;
        };
        let op = format!("{id}/{op}");
        let Some(item) = self
            .store
            .mesh
            .peer_outbox
            .get(&op)
            .filter(|item| item.host_id == id)
        else {
            return;
        };
        if p.t == t::TASK_STATUS && matches!(b["stage"].as_str(), Some("accepted" | "launching")) {
            return;
        }
        if matches!(p.t.as_str(), t::ANSWER_ACK | t::CONFIRM_ACK) && b["status"] == "unresolved" {
            if let Some(request) = b["requestId"].as_str() {
                s.pending_at_origin.remove(request);
                if s.held.contains(request)
                    || s.unresolved_held.contains_key(request)
                    || self.host_tracks_remote_request(id, request)
                {
                    // Origin is ready and confirmed this tracked request is neither pending nor in
                    // its outcomes history; converge immediately instead of deadlocking the queue.
                    self.resolve_unresolved_as_expired(id, s, request);
                    s.last_submit.remove(&op);
                    return;
                }
            }
        }
        if matches!(
            (item.msg_type.as_str(), p.t.as_str()),
            (t::ANSWER_SUBMIT, t::ANSWER_ACK)
                | (t::CONFIRM_DECIDE, t::CONFIRM_ACK)
                | (t::TODO_OP, t::TODO_ACK)
                | (t::INTERJECT_SEND, t::INTERJECT_ACK)
                | (t::AWAY_SET, t::AWAY_STATE)
                | (t::TASK_CREATE, t::TASK_STATUS)
        ) {
            let mut next = self.store.mesh.clone();
            next.peer_outbox.remove(&op);
            let saved = self.store.save_mesh(next);
            self.report_mac_error(saved);
            self.refresh_status();
            s.last_submit.remove(&op);
        }
    }

    fn authoritative_resolution(
        &mut self,
        host: &str,
        s: &mut HostSession,
        outcome: &wire::ResolvedOutcome,
    ) {
        s.pending_at_origin.remove(&outcome.id);
        let removed_keys: Vec<String> = self
            .store
            .mesh
            .peer_outbox
            .iter()
            .filter(|(_, op)| op.host_id == host && op.body["requestId"] == outcome.id)
            .map(|(k, _)| k.clone())
            .collect();
        if !removed_keys.is_empty() {
            let mut next = self.store.mesh.clone();
            for key in &removed_keys {
                next.peer_outbox.remove(key);
                s.last_submit.remove(key);
            }
            let result = self.store.save_mesh(next);
            self.report_mac_error(result);
            self.refresh_status();
        }
        self.host.on_remote_resolved(host, outcome);
    }

    fn receive_snapshot(
        &mut self,
        id: &str,
        s: &mut HostSession,
        snap: wire::InboxSnapshot,
        paused: bool,
    ) {
        if Some(&snap.epoch) != s.epoch.as_ref() || s.inbox_rev.is_some_and(|rev| rev > snap.rev) {
            return;
        }
        let was_ready = s.ready();
        s.inbox_rev = Some(snap.rev);
        s.resync_pending = false;
        s.pending_at_origin = snap.items.iter().map(|i| i.id.clone()).collect();
        s.synced_receive_rev = Some(s.receive_rev);
        for o in &snap.resolved_outcomes {
            s.unresolved_held.remove(&o.id);
            s.held.remove(&o.id);
            s.bodies.remove(&o.id);
            self.authoritative_resolution(id, s, o);
        }
        if paused {
            // A paused snapshot intentionally omits all pending items, so absence from `snap.items`
            // cannot prove a request left Origin; pause empty-reply expiration until unpaused.
            s.snapshot_truncated = true;
            for entry in s.unresolved_held.values_mut() {
                entry.awaiting_reply = false;
                entry.paused_for_truncation = true;
            }
        } else {
            s.snapshot_truncated = snap.items.len() >= MAX_PENDING_PER_PEER;
            for entry in s.unresolved_held.values_mut() {
                entry.awaiting_reply = false;
                entry.paused_for_truncation = false;
            }
            let current: BTreeSet<_> = snap
                .items
                .iter()
                .take(MAX_PENDING_PER_PEER)
                .map(|r| r.id.clone())
                .collect();
            let now = self.now();
            let host_tracked = self.host.remote_held_ids(id);
            for missing in s
                .held
                .iter()
                .chain(host_tracked.iter())
                .filter(|req| !current.contains(*req))
            {
                s.unresolved_held
                    .entry(missing.clone())
                    .or_insert_with(|| UnresolvedEntry::new(now));
            }
            for req in self
                .store
                .mesh
                .peer_outbox
                .values()
                .filter(|item| {
                    item.host_id == id
                        && matches!(item.msg_type.as_str(), t::ANSWER_SUBMIT | t::CONFIRM_DECIDE)
                })
                .filter_map(|item| item.body["requestId"].as_str())
                .filter(|req| !current.contains(*req))
            {
                s.unresolved_held
                    .entry(req.to_owned())
                    .or_insert_with(|| UnresolvedEntry::new(now));
            }
            s.unresolved_held.retain(|key, _| !current.contains(key));
            self.query_unresolved(id, s, now);
            s.held.clear();
            for item in snap.items.iter().take(MAX_PENDING_PER_PEER) {
                if !self.host.on_remote_upsert(id, item, true) {
                    s.bodies.remove(&item.id);
                    continue;
                }
                s.held.insert(item.id.clone());
                self.ack_request(id, s, &item.id);
                s.bodies.entry(item.id.clone()).or_default().requested_at = self.now();
                self.uplink(
                    id,
                    &s.nonce,
                    t::REQUEST_GET,
                    wire::RequestGet {
                        request_id: item.id.clone(),
                    }
                    .to_value(),
                    None,
                );
            }
            s.bodies.retain(|key, _| s.held.contains(key));
        }
        self.host.on_remote_snapshot(id, &snap);
        if !was_ready {
            self.host.on_remote_connection(id, true);
            if let Some(key) = &s.watch {
                s.generation += 1;
                s.watch_seq = 0;
                self.uplink(
                    id,
                    &s.nonce,
                    t::WATCH_OPEN,
                    serde_json::json!({"agentKey":key,"generation":s.generation}),
                    None,
                );
            }
        }
    }

    fn receive_request_view(&self, id: &str, s: &mut HostSession, p: &Plain, paused: bool) {
        let b = &p.b;
        if paused {
            return;
        }
        if p.t == t::REQUEST_NEW && !self.next_rev(id, &s.nonce, "inbox", &mut s.inbox_rev, b) {
            return;
        }
        let full = b["full"].as_bool().unwrap_or(true);
        let Some(request) = b
            .get("request")
            .and_then(|v| serde_json::from_value::<RequestView>(v.clone()).ok())
        else {
            return;
        };
        if p.t == t::REQUEST_NEW {
            s.pending_at_origin.insert(request.id.clone());
            if s.held.len() >= MAX_PENDING_PER_PEER && !s.held.contains(&request.id) {
                return;
            }
            s.held.insert(request.id.clone());
            let summary = b
                .get("summary")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_else(|| {
                    requests::summarize(
                        &request,
                        serde_json::to_vec(&request).unwrap().len() as u64,
                    )
                });
            s.unresolved_held.remove(&request.id);
            if !self.host.on_remote_upsert(id, &summary, false) {
                s.held.remove(&request.id);
                return;
            }
            self.ack_request(id, s, &request.id);
        } else if !s.held.contains(&request.id) {
            return;
        }
        if let Some(binding) = b
            .get("draftBinding")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
        {
            self.host.on_remote_draft_binding(id, &request.id, binding);
        }
        if full {
            s.bodies.remove(&request.id);
            self.host.on_remote_body_ready(id, &request);
        } else {
            self.fetch_body(
                id,
                &s.nonce,
                &request.id,
                s.bodies.entry(request.id.clone()).or_default(),
            );
        }
    }

    fn receive_body_chunk(
        &self,
        id: &str,
        s: &mut HostSession,
        header: mx::RequestBodyChunk,
        blob: Option<Vec<u8>>,
    ) {
        let Some(bytes) = blob else {
            return;
        };
        let Some(fetch) = s.bodies.get(&header.id) else {
            return;
        };
        let total = header.total_bytes as usize;
        let offset = header.offset as usize;
        // Reserve each announced body once across all Origins. The current session is
        // temporarily outside host_sessions while its packet is being dispatched.
        if fetch.total.is_none() {
            let reserved: usize = self
                .host_sessions
                .values()
                .chain(std::iter::once(&*s))
                .flat_map(|session| session.bodies.values())
                .filter_map(|f| f.total)
                .sum();
            if total > MAX_MAC_BODY_BYTES || total > BODY_BUDGET_BYTES.saturating_sub(reserved) {
                s.bodies.remove(&header.id);
                self.host.on_remote_error(id, &header.id, "body_too_large");
                return;
            }
        }
        if bytes.is_empty()
            || offset > total
            || bytes.len() > total.saturating_sub(offset)
            || fetch.total.is_some_and(|t| t != total)
            || fetch
                .sha256
                .as_ref()
                .is_some_and(|hash| hash != &header.sha256)
        {
            s.bodies.remove(&header.id);
            self.host.on_remote_error(id, &header.id, "invalid_body");
            return;
        }
        if fetch.bytes.len() != offset {
            return;
        }
        let fetch = s.bodies.get_mut(&header.id).unwrap();
        if fetch.total.is_none() {
            fetch.bytes.reserve_exact(total);
        }
        fetch.total = Some(total);
        fetch.sha256 = Some(header.sha256.clone());
        fetch.bytes.extend(bytes);
        if fetch.bytes.len() < total {
            self.fetch_body(id, &s.nonce, &header.id, fetch);
            return;
        }
        let fetch = s.bodies.remove(&header.id).unwrap();
        if crypto::sha256_hex(&fetch.bytes) == header.sha256 {
            if let Ok(view) = serde_json::from_slice::<RequestView>(&fetch.bytes) {
                if view.id == header.id {
                    self.host.on_remote_body_ready(id, &view);
                    return;
                }
            }
        }
        self.host.on_remote_error(id, &header.id, "invalid_body");
    }

    fn receive_asset(
        &self,
        id: &str,
        s: &mut HostSession,
        h: wire::AssetChunk,
        requested: Option<&str>,
        blob: Option<Vec<u8>>,
    ) {
        let key = (h.asset_id.clone(), requested.map(str::to_owned));
        let Some(f) = s.assets.get_mut(&key) else {
            return;
        };
        let Some(bytes) = blob.or_else(|| crypto::b64u_decode(&h.data)) else {
            return;
        };
        let expected = f.bytes.len();
        if h.index != (expected / ASSET_CHUNK_BYTES) as u64 {
            return;
        }
        let size = h.size as usize;
        if h.size > wire::MAX_ASSET_BYTES
            || h.total != size.div_ceil(ASSET_CHUNK_BYTES).max(1) as u64
            || bytes.len() != ASSET_CHUNK_BYTES.min(size.saturating_sub(expected))
            || f.total.is_some_and(|t| t != size)
        {
            s.assets.remove(&key);
            self.host.on_remote_error(id, &h.asset_id, "invalid_asset");
            return;
        }
        f.total = Some(size);
        if h.index == 0 {
            f.sha256 = h.sha256;
        }
        f.bytes.extend(bytes);
        if f.bytes.len() < size {
            self.fetch_asset(id, &s.nonce, &key, f);
            return;
        }
        let f = s.assets.remove(&key).unwrap();
        if f.sha256.as_deref() == Some(&crypto::sha256_hex(&f.bytes)) {
            self.host.on_remote_asset_ready(
                id,
                &h.asset_id,
                requested,
                h.variant.as_deref(),
                &f.bytes,
            );
        } else {
            self.host.on_remote_error(id, &h.asset_id, "invalid_asset");
        }
    }

    fn next_rev(
        &self,
        id: &str,
        nonce: &str,
        stream: &str,
        rev: &mut Option<u64>,
        b: &Value,
    ) -> bool {
        let Some(next) = b["rev"].as_u64() else {
            return false;
        };
        if rev.is_some_and(|r| next <= r) {
            return false;
        }
        if !rev.is_some_and(|r| r.checked_add(1) == Some(next)) {
            self.uplink(
                id,
                nonce,
                t::RESYNC,
                wire::Resync {
                    stream: stream.into(),
                }
                .to_value(),
                None,
            );
            return false;
        }
        *rev = Some(next);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ios::gateway::testkit::Fixture;

    #[tokio::test(start_paused = true)]
    async fn body_budget_rejects_oversize_overflow_and_overcommit_across_origins() {
        let fixture = Fixture::new().await;
        let (done, wait) = oneshot::channel();
        fixture
            .gateway
            .cmd
            .send(Cmd::Run(Box::new(move |actor| {
                let mut a = HostSession::default();
                let mut b = HostSession::default();
                let chunk = |actor: &Actor,
                             session: &mut HostSession,
                             id: &str,
                             size: usize,
                             offset: u32| {
                    session.bodies.entry(id.into()).or_default();
                    actor.receive_body_chunk(
                        "test",
                        session,
                        mx::RequestBodyChunk {
                            id: id.into(),
                            total_bytes: size as u32,
                            offset,
                            sha256: "digest".into(),
                        },
                        Some(vec![1; 16]),
                    );
                };
                chunk(actor, &mut a, "large", MAX_MAC_BODY_BYTES + 1, 0);
                chunk(actor, &mut a, "overflow", MAX_MAC_BODY_BYTES, u32::MAX);
                assert!(a.bodies.is_empty());
                for id in ["one", "two", "three"] {
                    chunk(actor, &mut a, id, MAX_MAC_BODY_BYTES, 0);
                }
                assert_eq!(a.bodies.len(), 3);
                actor.host_sessions.insert("first".into(), a);
                chunk(
                    actor,
                    &mut b,
                    "final",
                    BODY_BUDGET_BYTES - 3 * MAX_MAC_BODY_BYTES,
                    0,
                );
                chunk(actor, &mut b, "over-budget", 32, 0);
                assert!(b.bodies.contains_key("final"));
                assert!(!b.bodies.contains_key("over-budget"));
                actor.host_sessions.remove("first");
                chunk(actor, &mut b, "new", MAX_MAC_BODY_BYTES, 0);
                assert_eq!(b.bodies["new"].bytes.len(), 16);
                done.send(()).unwrap();
            })))
            .unwrap();
        wait.await.unwrap();
        let errors = fixture.host.remote_values("error");
        assert_eq!(errors.len(), 3);
        for (id, error) in [
            ("large", "body_too_large"),
            ("over-budget", "body_too_large"),
            ("overflow", "invalid_body"),
        ] {
            assert!(errors.iter().any(|e| e["op"] == id && e["reason"] == error));
        }
    }
}
