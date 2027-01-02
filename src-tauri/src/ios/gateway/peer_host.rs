//! Host role on the authenticated uplink. Internal recipient keys keep the Mac and phone
//! trust domains distinct even when their public device IDs coincide.

use super::*;
use crate::ios::multiplex::presence::MAX_PENDING_PER_PEER;
use crate::ios::store::{JournalLookup, PhoneKeys};
use crate::ios::wire::{ResolvedOutcome, ASSET_CHUNK_BYTES, MAX_ASSET_CHUNKS_PER_GET};

pub(super) fn recipient(id: &str) -> String {
    format!("mac:{id}")
}

impl Actor {
    pub(super) fn active_pair(&self, id: &str) -> bool {
        self.cfg.mode.is_broker()
            && self.store.mesh.peers.get(id).is_some_and(|p| {
                p.state == mesh::PeerState::Active && p.broker_fingerprint == self.fingerprint()
            })
    }

    pub(super) fn has_mac_target(&self) -> bool {
        self.store.mesh.peers.keys().any(|id| self.active_pair(id))
    }

    pub(super) fn mac_receiver(&self, key: &str) -> Option<&MacReceiver> {
        self.rt.get(key)?.mac_receiver.as_ref()
    }

    fn receiver_mut(&mut self, key: &str) -> Option<&mut MacReceiver> {
        self.rt.get_mut(key)?.mac_receiver.as_mut()
    }

    pub(super) fn downlink_keys(&self, key: &str) -> Option<(String, PhoneKeys)> {
        if let Some(id) = key.strip_prefix("mac:") {
            if !self.active_pair(id) || self.mac_receiver(key).is_none() {
                return None;
            }
            Some((id.into(), self.store.mesh_peer_keys(id)?.clone()))
        } else {
            Some((key.into(), self.store.keys(key)?.clone()))
        }
    }

    pub(super) fn active_mac(&self, request: Option<&str>, now: i64, delay: u64) -> bool {
        delay > 0
            && self.connected
            && self
                .rt
                .values()
                .filter_map(|rt| rt.mac_receiver.as_ref())
                .any(|peer| peer.active(request, now, delay))
    }

    fn outcomes(&self, key: &str, ids: &[String]) -> Vec<ResolvedOutcome> {
        ids.iter()
            .filter(|id| self.requests.find(id).is_none())
            .filter_map(|id| {
                let saved = self.store.mesh.outcomes.get(id)?;
                if saved.approval_phone_only
                    || !mesh::MultiplexState::outcome_fresh(saved, self.now())
                {
                    return None;
                }
                let mut result = saved.result.clone();
                result.this_desktop_won = Some(saved.winner.as_deref() == Some(key));
                if result.how == "answered"
                    && saved.winner.as_deref().is_some_and(|winner| winner != key)
                {
                    result.how = "answeredElsewhere".into();
                    result.by = saved.winner_name.clone();
                }
                Some(result)
            })
            .collect()
    }

    pub(super) fn record_mac_resolution(
        &mut self,
        request_id: &str,
        approval_phone_only: bool,
        resolution: &Resolution,
        winner: Option<&str>,
        now: i64,
    ) {
        let (how, by) = resolution.wire();
        let reason = match resolution {
            Resolution::Cancelled(_) | Resolution::UserCancelledBy(_) => Some("user_cancelled"),
            Resolution::Abandoned { reason, .. } => Some(*reason),
            _ => None,
        };
        let result = ResolvedOutcome {
            this_desktop_won: None,
            id: request_id.to_owned(),
            how: if reason.is_some() { "cancelled" } else { how }.into(),
            by,
            cancel_reason: reason.map(str::to_owned),
            resolved_at_ms: now,
        };
        let mut next = self.store.mesh.clone();
        next.record_outcome(mesh::StoredOutcome {
            result: result.clone(),
            winner: winner.map(str::to_owned),
            winner_name: winner.map(|id| self.winner_name(id)),
            ordinal: 0,
            winner_device_kind: winner.map(|id| {
                if id.starts_with("mac:") {
                    "mac"
                } else {
                    "phone"
                }
                .into()
            }),
            approval_phone_only,
        });
        let saved = self.store.save_mesh(next);
        self.report_mac_error(saved);
        let keys: Vec<_> = self
            .rt
            .iter_mut()
            .filter_map(|(key, rt)| {
                let m = rt.mac_receiver.as_mut()?;
                let admitted = m.reserved.remove(&result.id);
                m.confirmed.remove(&result.id);
                // Keep `m.held` intact for the current HELLO session so a later same-session
                // RESYNC snapshot (including while receive_paused) still returns outcomes whose
                // REQUEST_RESOLVED was lost in flight. The next HELLO replaces `m.held`.
                let held = m.held.contains(&result.id);
                (!approval_phone_only && (admitted || held)).then(|| {
                    m.inbox_rev += 1;
                    (key.clone(), m.inbox_rev)
                })
            })
            .collect();
        for (key, rev) in keys {
            let (how, by) = if result.how == "answered" {
                self.resolution_for(&key, &result.how, &result.by, winner)
            } else {
                (result.how.clone(), result.by.clone())
            };
            let mut body = wire::RequestResolved {
                rev,
                request_id: result.id.clone(),
                how,
                by,
                cancel_reason: result.cancel_reason.clone(),
            }
            .to_value();
            body["thisDesktopWon"] = (winner == Some(&key)).into();
            self.send_value(&key, t::REQUEST_RESOLVED, body);
        }
    }

    fn ack_mac_hello(&mut self, key: &str) {
        let delay = self.host.alert_after_secs();
        let receiver = self.receiver_mut(key).unwrap();
        receiver.advertised_delay = delay;
        let ack = wire::HelloAck {
            sync_deferred: false,
            direct_hosts: None,
            direct_port: None,
            direct_fixed_host: None,
            nonce: receiver.nonce.clone(),
            epoch: self.epoch.clone(),
            mac_name: self.mac_name(),
            mac_icon: Some(self.mac_icon().to_string()),
            caps: self.host.caps(),
            slot: self.host.slot(),
        };
        let mut body = ack.to_value();
        body["alertAfterSecs"] = delay.into();
        body["receiveRev"] = self.mac_receiver(key).unwrap().receive_rev.into();
        self.send_value(key, t::HELLO_ACK, body);
    }

    pub(super) fn tick_mac_receivers(&mut self) {
        let mut keys = Vec::new();
        for (key, rt) in &self.rt {
            if let Some(receiver) = rt
                .mac_receiver
                .as_ref()
                .filter(|_| rt.online && self.connected)
            {
                keys.push((key.clone(), receiver.synced, receiver.advertised_delay));
            }
        }
        if keys.is_empty() {
            return;
        }
        let delay = self.host.alert_after_secs();
        for (key, synced, old_delay) in keys {
            if old_delay != delay {
                self.ack_mac_hello(&key);
            }
            if !synced {
                self.send_mac_snapshot(&key);
            }
        }
    }

    pub(super) fn send_mac_snapshot(&mut self, key: &str) {
        if !self.inbox_ready() {
            return;
        }
        let Some(m) = self.mac_receiver(key) else {
            return;
        };
        let (opens_refs, opens_agent_refs) = self
            .rt
            .get(key)
            .map_or((false, false), |rt| (rt.message_refs, rt.agent_refs));
        let items: Vec<_> = self
            .requests
            .pending
            .iter()
            .filter(|p| !p.approval_phone_only && !m.paused)
            .take(MAX_PENDING_PER_PEER)
            .map(|p| {
                let view = p.mac_view_for(opens_refs, opens_agent_refs);
                requests::summarize(&view.request, view.bytes.len() as u64)
            })
            .collect();
        let snapshot = wire::InboxSnapshot {
            epoch: self.epoch.clone(),
            rev: m.inbox_rev,
            resolved_outcomes: self.outcomes(key, &m.held),
            items,
            inline_views: Vec::new(),
        };
        if self.send(key, &snapshot) {
            let now = self.now();
            let new_reserved: std::collections::HashSet<String> =
                snapshot.items.into_iter().map(|s| s.id).collect();
            let (old_held, old_reserved) = {
                let m = self.receiver_mut(key).unwrap();
                let old_reserved = std::mem::replace(&mut m.reserved, new_reserved);
                m.confirmed.retain(|id| m.reserved.contains(id));
                m.synced = true;
                (std::mem::take(&mut m.held), old_reserved)
            };
            // Retain only IDs that are still pending or still have a fresh replayable outcome so
            // long-lived sessions never accumulate evicted IDs in `m.held`.
            let mut next_held: Vec<String> = old_held
                .into_iter()
                .filter(|id| {
                    self.requests.find(id).is_some()
                        || self.store.mesh.outcomes.get(id).is_some_and(|saved| {
                            !saved.approval_phone_only
                                && mesh::MultiplexState::outcome_fresh(saved, now)
                        })
                })
                .collect();
            let displaced_pending: Vec<String> = old_reserved
                .into_iter()
                .filter(|id| {
                    !self.mac_receiver(key).unwrap().reserved.contains(id)
                        && self.requests.find(id).is_some()
                        && !next_held.contains(id)
                })
                .collect();
            next_held.extend(displaced_pending);
            self.receiver_mut(key).unwrap().held = next_held;
        }
    }

    pub(super) fn deliver_mac_request(&mut self, request: &str) {
        let keys: Vec<_> = self
            .rt
            .iter()
            .filter_map(|(key, rt)| {
                let m = rt.mac_receiver.as_ref()?;
                (m.synced && !m.paused && m.reserved.len() < MAX_PENDING_PER_PEER)
                    .then(|| key.clone())
            })
            .collect();
        for key in keys {
            let rev = self.mac_receiver(&key).unwrap().inbox_rev + 1;
            if self.send_mac_view(&key, request, Some(rev)) {
                let m = self.receiver_mut(&key).unwrap();
                m.inbox_rev = rev;
                m.reserved.insert(request.to_owned());
            }
        }
        self.status.admission.send_modify(|rev| *rev += 1);
    }

    fn send_mac_view(&mut self, key: &str, id: &str, rev: Option<u64>) -> bool {
        let Some(pending) = self.requests.find(id).filter(|p| !p.approval_phone_only) else {
            return false;
        };
        let m = self.mac_receiver(key).unwrap();
        let (opens_refs, opens_agent_refs) = self
            .rt
            .get(key)
            .map_or((false, false), |rt| (rt.message_refs, rt.agent_refs));
        let v = pending.mac_view_for(opens_refs, opens_agent_refs);
        let ty = if rev.is_some() {
            t::REQUEST_NEW
        } else {
            t::REQUEST_FULL
        };
        let full = m.deflate && v.inline;
        let request = if full {
            v.request.clone()
        } else {
            v.metadata()
        };
        let mut body = serde_json::json!({"request":request,"full":full});
        if let Some(binding) = self.host.draft_binding(id) {
            body["draftBinding"] = serde_json::json!(binding);
        }
        if !full {
            body["summary"] =
                serde_json::json!(requests::summarize(&v.request, v.bytes.len() as u64));
        }
        if let Some(rev) = rev {
            body["rev"] = rev.into();
        }
        self.send_value(key, ty, body)
    }

    fn send_body_window(&mut self, key: &str, get: mx::RequestBodyGet) {
        let mut offset = get.offset.unwrap_or(0) as usize;
        let count = get
            .max_chunks
            .unwrap_or(1)
            .clamp(1, MAX_ASSET_CHUNKS_PER_GET as u32);
        for _ in 0..count {
            let Some(p) = self
                .requests
                .find(&get.id)
                .filter(|p| !p.approval_phone_only)
            else {
                self.send_error(key, &get.id, "not_found", None);
                return;
            };
            let (opens_refs, opens_agent_refs) = self
                .rt
                .get(key)
                .map_or((false, false), |rt| (rt.message_refs, rt.agent_refs));
            let v = p.mac_view_for(opens_refs, opens_agent_refs);
            let Ok(total_bytes) = u32::try_from(v.bytes.len()) else {
                self.send_error(key, &get.id, "too_large", None);
                return;
            };
            if offset >= v.bytes.len() {
                break;
            }
            let end = (offset + ASSET_CHUNK_BYTES).min(v.bytes.len());
            let head = mx::RequestBodyChunk {
                id: get.id.clone(),
                offset: offset as u32,
                total_bytes,
                sha256: v.sha256.clone(),
            };
            let bytes = v.bytes[offset..end].to_owned();
            self.send_blob(
                key,
                mx::RequestBodyChunk::TYPE,
                head.to_value(),
                &bytes,
                None,
            );
            offset = end;
        }
    }

    // Reply on the authenticated pair even when the host no longer has a session for it.
    fn require_mac_hello(&mut self, id: &str, nonce: &str, reference: &str) {
        let Some(keys) = self.store.mesh_peer_keys(id) else {
            return;
        };
        let topic = wire::topic_down(&self.user, id);
        let body = serde_json::json!({"code":"hello_required","ref":reference,"macSession":nonce,"epoch":self.epoch});
        let plain = Plain::new(t::ERROR, body, self.now());
        let bytes = envelope::seal_plain(
            &keys.m2p,
            Scope::Topic(&topic),
            &self.mac_id,
            keys.kid,
            &plain,
        );
        self.queue_down(topic, t::ERROR, bytes, None);
    }

    pub(super) async fn dispatch_mac(
        &mut self,
        id: &str,
        plain: Plain,
        blob: Option<Vec<u8>>,
        wire_len: usize,
    ) {
        let key = recipient(id);
        let now = self.now();
        if !self
            .rt
            .entry(key.clone())
            .or_default()
            .dedup
            .insert(&plain.i, now)
        {
            return;
        }
        macro_rules! body {
            ($ty:ty) => {
                match serde_json::from_value::<$ty>(plain.b.clone()) {
                    Ok(body) => body,
                    Err(_) => {
                        self.send_error(&key, &plain.i, "bad_request", None);
                        return;
                    }
                }
            };
        }
        if plain.t == t::HELLO {
            let hello = body!(wire::Hello);
            let revision = plain.b["receiveRev"].as_u64().unwrap_or(0);
            if plain.b["originEpoch"]
                .as_str()
                .is_some_and(|epoch| epoch != self.epoch)
            {
                self.require_mac_hello(id, &hello.nonce, &plain.i);
                return;
            }
            if self.presence_cache.get(&key).is_some_and(|p| {
                p.o == 0
                    || p.e
                        .as_deref()
                        .zip(plain.b["peerEpoch"].as_str())
                        .is_some_and(|(a, b)| a != b)
            }) {
                return;
            }
            if hello.device_kind.as_deref() != Some("mac") || hello.proto != PROTO {
                return;
            }
            if let Some(icon) = hello
                .device_icon
                .as_deref()
                .and_then(super::super::device_icon::normalize)
            {
                let changed = self
                    .store
                    .mesh
                    .peers
                    .get(id)
                    .is_some_and(|p| p.icon.as_deref() != Some(icon));
                if changed
                    && self
                        .update_mac(id, |p| p.icon = Some(icon.to_string()))
                        .is_ok()
                {
                    if let Some(peer) = self.store.mesh.peers.get(id) {
                        self.host.on_remote_info(peer);
                    }
                }
            }
            let caps = self.host.caps();
            let (caps_message_refs, caps_agent_refs, caps_session_marks) =
                (caps.message_refs, caps.agent_refs, caps.session_marks);
            if self
                .mac_receiver(&key)
                .is_none_or(|m| m.nonce != hello.nonce)
            {
                let rt = self.rt.get_mut(&key).unwrap();
                rt.online = true;
                rt.hello_at = Some(now);
                rt.watches.clear();
                rt.binary = hello.binary;
                rt.compression = hello.compression;
                rt.message_refs = hello.message_refs && caps_message_refs;
                rt.agent_refs = hello.agent_refs && caps_agent_refs;
                rt.session_marks = hello.session_marks && caps_session_marks;
                rt.mac_receiver = Some(MacReceiver {
                    nonce: hello.nonce.clone(),
                    paused: hello.receive_paused || !hello.mac_full_view || !hello.binary,
                    full_view: hello.mac_full_view && hello.binary,
                    deflate: hello.mac_request_deflate,
                    ..Default::default()
                });
            }
            let rt = self.rt.get_mut(&key).unwrap();
            rt.online = true;
            rt.message_refs = hello.message_refs && caps_message_refs;
            rt.agent_refs = hello.agent_refs && caps_agent_refs;
            rt.session_marks = hello.session_marks && caps_session_marks;
            let receiver = rt.mac_receiver.as_mut().unwrap();
            if revision < receiver.receive_rev {
                return;
            }
            receiver.held = hello.held_request_ids;
            receiver.receive_rev = revision;
            let paused = hello.receive_paused || !receiver.full_view;
            if receiver.paused != paused {
                receiver.paused = paused;
                receiver.activity = None;
                receiver.confirmed.clear();
            }
            self.ack_mac_hello(&key);
            self.send_mac_snapshot(&key);
            self.send_stream_snapshot(&key, "agents");
            self.send_stream_snapshot(&key, "away");
            self.send_stream_snapshot(&key, "marks");
            return;
        }
        let Some(receiver) = self
            .mac_receiver(&key)
            .filter(|m| plain.b["macSession"].as_str() == Some(&m.nonce))
        else {
            self.require_mac_hello(
                id,
                plain.b["macSession"].as_str().unwrap_or_default(),
                &plain.i,
            );
            return;
        };
        if !receiver.full_view
            && matches!(plain.t.as_str(), t::REQUEST_GET | mx::RequestBodyGet::TYPE)
        {
            self.send_error(&key, &plain.i, "unsupported_type", None);
            return;
        }
        if matches!(plain.t.as_str(), t::ANSWER_SUBMIT | t::CONFIRM_DECIDE) {
            if !self.inbox_ready() {
                return;
            }
            if let Some(request) = plain.b["requestId"].as_str() {
                let visible = self
                    .requests
                    .find(request)
                    .map(|p| !p.approval_phone_only)
                    .or_else(|| {
                        self.store
                            .mesh
                            .outcomes
                            .get(request)
                            .map(|o| !o.approval_phone_only)
                    });
                if visible != Some(true) {
                    // Return the exact same status for unknown and phone-only approval IDs so
                    // Mac peers cannot probe whether a phone-only pairing approval card exists.
                    self.send_ack(
                        &key,
                        plain.t == t::CONFIRM_DECIDE,
                        plain.b["clientMsgId"].as_str().unwrap_or_default(),
                        request,
                        "unresolved",
                        None,
                    );
                    return;
                }
            }
        }
        match plain.t.as_str() {
            mx::PeerActivity::TYPE => {
                if plain.b["receiveRev"].as_u64().unwrap_or(0) != receiver.receive_rev {
                    return;
                }
                let sample = body!(mx::PeerActivity);
                self.receiver_mut(&key).unwrap().record(now, sample);
            }
            mx::RequestBodyGet::TYPE => self.send_body_window(&key, body!(mx::RequestBodyGet)),
            mx::RequestOutcomeGet::TYPE => {
                if !self.inbox_ready() {
                    return;
                }
                let get = body!(mx::RequestOutcomeGet);
                self.send(
                    &key,
                    &mx::RequestOutcomeReply {
                        outcomes: self.outcomes(&key, &get.ids),
                    },
                );
            }
            mx::TranscriptGet::TYPE => {
                let get = body!(mx::TranscriptGet);
                let host = self.host.clone();
                self.spawn_then(
                    async move { host.read_transcript_page(get).await },
                    move |a, page| {
                        a.send(&key, &page);
                    },
                );
            }
            t::REQUEST_GET => {
                let get = body!(wire::RequestGet);
                if !self.send_mac_view(&key, &get.request_id, None) {
                    self.send(
                        &key,
                        &mx::RequestOutcomeReply {
                            outcomes: self.outcomes(&key, &[get.request_id]),
                        },
                    );
                }
            }
            t::REQUEST_ACK => {
                let ack = body!(wire::RequestAck);
                if receiver.synced
                    && !receiver.paused
                    && receiver.reserved.contains(&ack.request_id)
                    && plain.b["receiveRev"].as_u64().unwrap_or(0) == receiver.receive_rev
                {
                    self.receiver_mut(&key)
                        .unwrap()
                        .confirmed
                        .insert(ack.request_id);
                    self.status.admission.send_modify(|rev| *rev += 1);
                }
            }
            t::REQUEST_SEEN => {
                let seen = body!(wire::RequestSeen);
                if receiver.reserved.contains(&seen.request_id) {
                    if let Some(p) = self.requests.find_mut(&seen.request_id) {
                        for d in p.phones.values_mut() {
                            d.seen = true;
                            d.acked = true;
                        }
                    }
                }
            }
            t::AWAY_SET => self.mac_away_set(&key, body!(wire::AwaySet)),
            t::WATCH_OPEN => {
                let open = body!(wire::WatchOpen);
                if plain.b["generation"].as_u64() < receiver.watch_generation {
                    return;
                }
                let rt = self.rt.get_mut(&key).unwrap();
                rt.watches.clear();
                rt.mac_receiver.as_mut().unwrap().watch_generation = plain.b["generation"].as_u64();
                self.on_watch_open(&key, &open.agent_key);
            }
            t::INTERJECT_SEND if plain.b.get("queueEdit").is_some() => {
                let Ok(mode) = serde_json::from_value(plain.b["queueEdit"].clone()) else {
                    return;
                };
                self.interject_send_mode(&key, body!(wire::InterjectSend), Some(mode));
            }
            t::WATCH_CLOSE if receiver.watch_generation != plain.b["generation"].as_u64() => {}
            t::ANSWER_SUBMIT
            | t::CONFIRM_DECIDE
            | t::ASSET_LINK_GET
            | t::ASSET_GET
            | t::UPLOAD_BEGIN
            | t::UPLOAD_CHUNK
            | t::UPLOAD_CANCEL
            | t::TODO_LIST_GET
            | t::TODO_PROJECTS_GET
            | t::TODO_OP
            | t::TODO_WATCH
            | t::WATCH_CLOSE
            | t::RESYNC
            | t::INTERJECT_SEND
            | t::INTERJECT_CLEAR
            | t::INTERJECT_QUERY
            | t::TASK_OPTIONS_GET
            | t::TASK_SKILLS_GET
            | t::TASK_TODOS_GET
            | t::TASK_CREATE
            | t::SESSION_EDIT
            | t::HISTORY_SESSION_GET => self.dispatch(&key, plain, blob, wire_len, true).await,
            _ => self.send_error(&key, &plain.i, "unknown_type", None),
        }
    }

    fn mac_away_reply(&self, op: &str, error: Option<&str>) -> Value {
        let mut body = self
            .host
            .away()
            .map(|v| away_state(self.revs.away, v).to_value())
            .unwrap_or_else(|| serde_json::json!({"rev":self.revs.away}));
        body["clientMsgId"] = op.into();
        if let Some(error) = error {
            body["error"] = error.into();
        }
        body
    }

    fn mac_away_set(&mut self, key: &str, set: wire::AwaySet) {
        let hash = tasks::body_hash(&set.to_value());
        if let Some(previous) = self.replay_or_start(key, &set.client_msg_id, t::AWAY_SET, &hash) {
            match previous {
                JournalLookup::Replay(Some(r)) => {
                    let body = self.mac_away_reply(&set.client_msg_id, r.body["error"].as_str());
                    self.send_value(key, t::AWAY_STATE, body);
                }
                _ => self.send_error(key, &set.client_msg_id, "conflict", None),
            }
            return;
        }
        let ok = self.host.away_apply(&super::away_operation(&set));
        self.tick_away();
        let body = self.mac_away_reply(&set.client_msg_id, (!ok).then_some("unsupported"));
        self.store.journal_finish(
            &set.client_msg_id,
            crate::ios::store::JournalResult {
                msg_type: t::AWAY_STATE.into(),
                body: body.clone(),
            },
            self.now(),
        );
        self.send_value(key, t::AWAY_STATE, body);
    }
}
