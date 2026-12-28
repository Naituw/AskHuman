//! Pairing state machine of the gateway (plan §3.3).
//!
//! `pair_start` → the user shows the code to the phone → `pair.request` arrives on the ticket
//! topic → the Mac shows the six-digit check code and waits for the user's decision → on allow
//! the Mac sends `pair.accept` on the phone's own topic → the phone confirms with `pair.done`.

use super::local_transfer::{Direct, DirectSender};
use super::{sanitize_name, Actor, PairingView};
use crate::ios::crypto::{self, KeyPair, PairContext, PairKeys};
use crate::ios::envelope::{self, Plain, Scope};
use crate::ios::store::{PhoneKeys, PhoneRecord, PhoneState, PushReg};
use crate::ios::wire::{
    self, t, Msg, PairCode, CLOCK_SKEW_MS, KID_TICKET, PAIR_DONE_TIMEOUT_SECS, PAIR_TICKET_SECS,
    PROTO,
};

/// Result of starting a pairing, shown on the settings page (code text and QR).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairInfo {
    pub ticket_id: String,
    pub code: String,
    pub expires_at_ms: i64,
}

enum Stage {
    /// Waiting for the phone to knock.
    Waiting,
    /// The phone knocked; the user has to compare the check code and decide.
    Pending {
        phone_id: String,
        name: String,
        platform: Option<String>,
        sas: String,
        keys: PairKeys,
    },
    /// Accepted; waiting for the phone's `pair.done`.
    Accepted {
        phone_id: String,
        name: String,
        platform: Option<String>,
        replacement: Option<PhoneKeys>,
        deadline_ms: i64,
    },
}

pub(crate) struct Pairing {
    pub ticket_id: String,
    ticket_secret: [u8; 32],
    key_pair: KeyPair,
    k_t: [u8; 32],
    code: String,
    expires_ms: i64,
    stage: Stage,
    pub(super) direct: Option<Direct>,
}

impl Pairing {
    fn sender(&self) -> Option<&DirectSender> {
        self.direct.as_ref()?.sender.as_ref()
    }

    pub(super) fn replacement_keys(&self, phone: &str) -> Option<&PhoneKeys> {
        match &self.stage {
            Stage::Accepted {
                phone_id,
                replacement,
                ..
            } if phone_id == phone => replacement.as_ref(),
            _ => None,
        }
    }

    pub(super) fn accepted_link(&self, phone: &str) -> Option<&Direct> {
        match &self.stage {
            Stage::Accepted { phone_id, .. } if phone_id == phone => self.direct.as_ref(),
            _ => None,
        }
    }
}

impl Actor {
    pub(super) async fn pair_start(&mut self) -> Result<PairInfo, String> {
        let direct = self.cfg.mode.is_direct();
        if direct {
            if self.server.is_none() {
                return Err("Direct listener is not ready".into());
            }
        } else if self.cfg.host.trim().is_empty() || self.cfg.username.trim().is_empty() {
            return Err(
                "Mobile channel is not configured (broker host and username are required)".into(),
            );
        }
        self.pair_cancel().await;

        let ticket_id = crypto::new_id();
        let ticket_secret = crypto::random_bytes::<32>();
        let k_t = crypto::ticket_key(&ticket_secret, &ticket_id);
        let key_pair = KeyPair::generate();
        let now = self.now();
        let expires_ms = now + PAIR_TICKET_SECS * 1000;
        let code = PairCode {
            v: PROTO,
            dm: direct,
            dh: self.server.as_ref().map(|s| s.hosts()).unwrap_or_default(),
            dp: self.server.as_ref().map_or(0, |s| s.port),
            df: if direct { self.cfg.fixed_host() } else { None },
            h: if direct {
                String::new()
            } else {
                self.cfg.host.clone()
            },
            p: if direct { 0 } else { self.cfg.port },
            w: if direct { 0 } else { self.cfg.ws_port },
            u: self.user.clone(),
            pw: if direct {
                String::new()
            } else {
                self.cfg.password.clone()
            },
            // The phone has no built-in relay of its own: it gets the address in effect.
            r: self.cfg.effective_relay_url(),
            m: self.mac_id.clone(),
            mn: self.mac_name(),
            t: ticket_id.clone(),
            ts: crypto::b64u(&ticket_secret),
            ek: crypto::b64u(&key_pair.public),
            x: expires_ms / 1000,
        }
        .encode();

        if self.connected && !direct {
            let topic = wire::topic_pair(&self.user, &ticket_id);
            self.transport
                .subscribe(&topic)
                .await
                .map_err(|e| format!("cannot listen for the phone: {e}"))?;
        }
        self.pairing = Some(Pairing {
            ticket_id: ticket_id.clone(),
            ticket_secret,
            key_pair,
            k_t,
            code: code.clone(),
            expires_ms,
            stage: Stage::Waiting,
            direct: None,
        });
        Ok(PairInfo {
            ticket_id,
            code,
            expires_at_ms: expires_ms,
        })
    }

    pub(super) async fn pair_cancel(&mut self) {
        let Some(pairing) = self.pairing.take() else {
            return;
        };
        if pairing.direct.is_some() {
            self.send_on_pair_topic(
                &pairing,
                &wire::PairReject {
                    reason: "cancelled".into(),
                },
            );
        }
        match pairing.stage {
            Stage::Accepted { phone_id, .. } => {
                // The phone never completed: forget the half-made pairing.
                if self
                    .store
                    .state
                    .phone(&phone_id)
                    .is_some_and(|p| p.state == PhoneState::PendingConfirm)
                {
                    self.remove_phone(&phone_id);
                }
            }
            Stage::Pending { .. } if self.cfg.mode.is_broker() => {
                self.send_on_pair_topic(
                    &pairing,
                    &wire::PairReject {
                        reason: "cancelled".into(),
                    },
                );
            }
            Stage::Waiting | Stage::Pending { .. } => {}
        }
        let topic = wire::topic_pair(&self.user, &pairing.ticket_id);
        if self.cfg.mode.is_broker() {
            let _ = self.transport.unsubscribe(&topic).await;
        }
    }

    pub(super) fn pairing_view(&self) -> Option<PairingView> {
        let pairing = self.pairing.as_ref()?;
        let (stage, phone_name, sas) = match &pairing.stage {
            Stage::Waiting => ("waiting", None, None),
            Stage::Pending { name, sas, .. } => ("pending", Some(name.clone()), Some(sas.clone())),
            Stage::Accepted { name, .. } => ("accepted", Some(name.clone()), None),
        };
        Some(PairingView {
            ticket_id: pairing.ticket_id.clone(),
            code: pairing.code.clone(),
            expires_at_ms: pairing.expires_ms,
            stage: stage.into(),
            phone_name,
            sas,
        })
    }

    pub(super) async fn direct_knock(&mut self, link: Direct, frame: &[u8]) -> Result<(), ()> {
        let pairing = self.pairing.as_ref().ok_or(())?;
        if !matches!(pairing.stage, Stage::Waiting) || self.now() > pairing.expires_ms {
            return Err(());
        }
        let ticket = pairing.ticket_id.clone();
        let topic = wire::topic_pair(&self.user, &ticket);
        self.pairing.as_mut().unwrap().direct = Some(link);
        self.on_pair_topic(&topic, &ticket, frame).await;
        let pairing = self.pairing.as_mut().unwrap();
        if !matches!(pairing.stage, Stage::Pending { .. }) {
            pairing.direct = None;
            return Err(());
        }
        Ok(())
    }

    /// A message on a ticket topic. Only a well-formed, authentic `pair.request` is acted on;
    /// everything else is dropped without a reply (a stranger learns nothing).
    pub(super) async fn on_pair_topic(&mut self, topic: &str, ticket_id: &str, payload: &[u8]) {
        let Some(pairing) = self.pairing.as_ref() else {
            return;
        };
        if pairing.ticket_id != ticket_id || !matches!(pairing.stage, Stage::Waiting) {
            return;
        }
        let Ok(env) = envelope::parse_from_phone(payload) else {
            return;
        };
        if env.f == self.mac_id || env.k != KID_TICKET {
            return;
        }
        let Ok(plain) = envelope::open_plain(&pairing.k_t, Scope::Topic(topic), &env) else {
            return;
        };
        if plain.t != t::PAIR_REQUEST || plain.ts.abs_diff(self.now()) > CLOCK_SKEW_MS as u64 {
            return;
        }
        let Ok(request) = serde_json::from_value::<wire::PairRequest>(plain.b.clone()) else {
            return;
        };
        if request.phone_id != env.f || !crypto::is_valid_id(&request.phone_id) {
            return;
        }
        self.on_pair_request(request).await;
    }

    async fn on_pair_request(&mut self, request: wire::PairRequest) {
        let Some(pairing) = self.pairing.as_ref() else {
            return;
        };
        let reject = |this: &mut Self, reason: &str| {
            if let Some(pairing) = this.pairing.as_ref() {
                this.send_on_pair_topic(
                    pairing,
                    &wire::PairReject {
                        reason: reason.into(),
                    },
                );
            }
        };
        if request.proto != PROTO {
            reject(self, "unsupported");
            return;
        }
        let Some(phone_public) =
            crypto::b64u_decode(&request.ek).and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        else {
            reject(self, "invalid");
            return;
        };
        let Some(shared) = pairing.key_pair.diffie_hellman(&phone_public) else {
            reject(self, "invalid");
            return;
        };
        let keys = crypto::derive_pair_keys(
            &shared,
            &PairContext {
                mac_id: &self.mac_id,
                phone_id: &request.phone_id,
                ticket_id: &pairing.ticket_id,
                ticket_secret: &pairing.ticket_secret,
                mac_public: &pairing.key_pair.public,
                phone_public: &phone_public,
            },
        );
        let sas = crypto::sas_code(&keys.sas);
        let name = sanitize_name(&request.name, request.platform.as_deref());
        let mac_id = self.mac_id.clone();
        if let Some(pairing) = self.pairing.as_mut() {
            pairing.stage = Stage::Pending {
                phone_id: request.phone_id,
                platform: request.platform,
                name,
                sas,
                keys,
            };
        }
        if let Some(pairing) = self.pairing.as_ref() {
            self.send_on_pair_topic(pairing, &wire::PairPending { mac_id });
        }
    }

    /// The user compared the check codes and chose.
    pub(super) async fn pair_decision(
        &mut self,
        ticket_id: &str,
        allow: bool,
    ) -> Result<(), String> {
        crate::development::routing::require_config_writes()?;
        let pairing = self
            .pairing
            .as_ref()
            .filter(|p| p.ticket_id == ticket_id)
            .ok_or("pairing expired")?;
        let Stage::Pending {
            phone_id,
            name,
            platform,
            keys,
            ..
        } = &pairing.stage
        else {
            return Err("no pending pairing".into());
        };
        if !allow {
            let pairing = self.pairing.take().unwrap();
            self.send_on_pair_topic(
                &pairing,
                &wire::PairReject {
                    reason: "rejected".into(),
                },
            );
            if self.cfg.mode.is_broker() {
                let topic = wire::topic_pair(&self.user, ticket_id);
                let _ = self.transport.unsubscribe(&topic).await;
            }
            return Ok(());
        }
        let phone_id = phone_id.clone();
        let name = name.clone();
        let platform = platform.clone();
        let keys = PhoneKeys::from_pair_keys(keys);
        let now = self.now();
        let replacing = self
            .store
            .state
            .phone(&phone_id)
            .is_some_and(|p| p.state == PhoneState::Active);
        let accept = wire::PairAccept {
            mac_id: self.mac_id.clone(),
            mac_name: self.mac_name(),
            mac_icon: Some(self.mac_icon().to_string()),
            caps: self.phone_caps(),
        };
        // PairAccept belongs to the new handshake, even when the old session is live.
        let topic = wire::topic_down(&self.user, &phone_id);
        let plain = Plain::new(t::PAIR_ACCEPT, accept.to_value(), now);
        let frame = envelope::seal_plain(
            &keys.m2p,
            Scope::Topic(&topic),
            &self.mac_id,
            keys.kid,
            &plain,
        );
        // A new phone needs durable keys before it sees pair.accept. A replacement
        // keeps the active pairing intact until the new phone proves it got the frame.
        let replacement = if replacing {
            Some(keys)
        } else {
            self.store.add_phone(
                PhoneRecord {
                    platform: platform.clone(),
                    bg_mqtt_push: false,
                    last_reg_generation: 0,
                    phone_id: phone_id.clone(),
                    name: name.clone(),
                    alias_name: None,
                    icon: None,
                    icon_override: None,
                    created_at: now,
                    last_seen_at: now,
                    state: PhoneState::PendingConfirm,
                    follow_set: Vec::new(),
                    lifecycle_results: false,
                    follow_turns: Default::default(),
                    activated_controls: Vec::new(),
                    push: None,
                },
                keys,
            )?;
            let rt = self.new_phone_rt(&phone_id);
            self.rt.insert(phone_id.clone(), rt);
            None
        };
        let pairing = self.pairing.as_mut().unwrap();
        pairing.stage = Stage::Accepted {
            phone_id,
            name,
            platform,
            replacement,
            deadline_ms: now + PAIR_DONE_TIMEOUT_SECS * 1000,
        };
        if self.cfg.mode.is_direct() {
            if !pairing
                .sender()
                .is_some_and(|sender| sender.try_send_high(frame).is_ok())
            {
                self.pair_cancel().await;
                return Err("phone disconnected".into());
            }
        } else {
            self.queue_down(topic, t::PAIR_ACCEPT, frame, None);
        }
        Ok(())
    }

    /// `pair.done` from a phone whose pairing the user accepted.
    pub(super) async fn on_pair_done(&mut self, phone_id: &str, done: wire::PairDone) {
        let Some(pairing) = self.pairing.as_ref() else {
            return;
        };
        let Stage::Accepted {
            phone_id: id,
            platform,
            replacement,
            ..
        } = &pairing.stage
        else {
            return;
        };
        if id != phone_id {
            return;
        }
        if let Some(keys) = replacement {
            if let Err(error) = self.store.put_keys(phone_id, keys.clone()) {
                self.last_error = Some(error);
                self.pair_cancel().await;
                return;
            }
            self.rt
                .insert(phone_id.to_owned(), self.new_phone_rt(phone_id));
        }
        let name = sanitize_name(&done.name, platform.as_deref());
        self.last_paired_ticket = Some(pairing.ticket_id.clone());
        self.last_paired_phone_name = Some(name.clone());
        if let Some(phone) = self.store.state.phone_mut(phone_id) {
            phone.state = PhoneState::Active;
            phone.name = name;
            phone.platform = platform.clone();
            phone.bg_mqtt_push = false;
            phone.push = match (done.handle, done.env, done.expires_at) {
                (Some(handle), Some(env), Some(expires_at))
                    if !handle.is_empty()
                        && handle.len() <= 2048
                        && phone.platform.as_deref() != Some("android") =>
                {
                    phone.last_reg_generation += 1;
                    Some(PushReg {
                        provider: None,
                        verified: true,
                        reg_generation: phone.last_reg_generation,
                        handle,
                        env,
                        expires_at,
                        p256dh: None,
                        auth: None,
                        status: "ok".into(),
                    })
                }
                _ => None,
            };
        }
        self.store.save_state();
        if let Some(pairing) = self.pairing.take() {
            if let Some(link) = pairing.direct {
                self.rt.get_mut(phone_id).unwrap().attach(link);
            }
            let topic = wire::topic_pair(&self.user, &pairing.ticket_id);
            if self.cfg.mode.is_broker() {
                let _ = self.transport.unsubscribe(&topic).await;
            }
        }
        self.refresh_status();
    }

    pub(super) async fn tick_pairing(&mut self, now: i64) {
        let Some(pairing) = self.pairing.as_ref() else {
            return;
        };
        let expired = match &pairing.stage {
            Stage::Waiting | Stage::Pending { .. } => now > pairing.expires_ms,
            Stage::Accepted { deadline_ms, .. } => now > *deadline_ms,
        };
        if expired {
            self.pair_cancel().await;
        }
    }

    fn send_on_pair_topic<M: Msg>(&self, pairing: &Pairing, body: &M) {
        let topic = wire::topic_pair(&self.user, &pairing.ticket_id);
        let plain = Plain::new(M::TYPE, body.to_value(), self.now());
        let bytes = envelope::seal_plain(
            &pairing.k_t,
            Scope::Topic(&topic),
            &self.mac_id,
            KID_TICKET,
            &plain,
        );
        if self.cfg.mode.is_direct() {
            if let Some(sender) = pairing.sender() {
                let _ = sender.try_send_high(bytes);
            }
        } else {
            self.outbox.send(topic, bytes, false);
        }
    }
}
