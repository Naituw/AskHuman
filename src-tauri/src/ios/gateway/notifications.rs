//! Notification routing, registration and FCM delivery probes. Only a phone ACK
//! confirms a background MQTT delivery. Broker receipts do not count.

use super::{Actor, PhoneState};
use crate::ios::crypto;
use crate::ios::push::PushOutcome;
use crate::ios::store::{PhoneRecord, PushReg};
use crate::ios::webpush;
use crate::ios::wire::{self, PushDeliver, PushPlain};

pub(super) struct Probe {
    nonce: String,
    generation: u64,
    phase: ProbePhase,
    expires_at: i64,
}

enum ProbePhase {
    Scheduled(i64),
    Sent { acked: bool },
    Accepted,
    Failed,
}

impl Probe {
    pub(super) fn status(&self) -> Option<&'static str> {
        match self.phase {
            ProbePhase::Scheduled(_) => None,
            ProbePhase::Sent { .. } => Some("sent"),
            ProbePhase::Accepted => Some("accepted"),
            ProbePhase::Failed => Some("failed"),
        }
    }
}

pub(super) struct PendingPush {
    message: PushDeliver,
    loc_key: &'static str,
    // None after timeout without a relay. Only a new session may try MQTT again.
    deadline: Option<i64>,
}

#[derive(PartialEq)]
pub(super) enum Route {
    Mqtt,
    Relay,
}

impl Actor {
    fn relay_registration(&self, phone_id: &str, now: i64) -> Option<&PushReg> {
        let phone = self.store.state.phone(phone_id)?;
        let reg = phone.push.as_ref()?;
        let has_target = if reg.provider.as_deref() == Some("unifiedpush") {
            reg.p256dh.is_some() && reg.auth.is_some()
        } else {
            !self.cfg.effective_relay_url().is_empty()
        };
        (phone.state == PhoneState::Active
            && reg.status != "gone"
            && reg.expires_at > now / 1000
            && has_target
            && self.store.keys(phone_id).is_some())
        .then_some(reg)
    }

    pub(super) fn can_relay_push(&self, phone_id: &str, now: i64) -> bool {
        self.relay_registration(phone_id, now)
            .is_some_and(|reg| reg.verified)
    }

    pub(super) fn can_bg_mqtt(&self, phone_id: &str) -> bool {
        self.connected
            && self.rt.get(phone_id).is_some_and(|rt| {
                rt.online && !rt.foreground && rt.hello_at.is_some() && rt.bg_mqtt_push
            })
            && self
                .store
                .state
                .phone(phone_id)
                .is_some_and(|p| p.state == PhoneState::Active)
    }

    pub(super) fn can_notify(&self, phone_id: &str, now: i64) -> bool {
        self.can_bg_mqtt(phone_id) || self.can_relay_push(phone_id, now)
    }

    pub(super) fn push_pending(&self, phone_id: &str, eid: Option<&str>) -> bool {
        eid.is_some_and(|eid| {
            self.rt
                .get(phone_id)
                .is_some_and(|rt| rt.pending_pushes.contains_key(eid))
        })
    }

    pub(super) fn wants_follow_notify(&self, phone_id: &str, now: i64) -> bool {
        self.store
            .state
            .phone(phone_id)
            .is_some_and(|p| p.bg_mqtt_push)
            || self.can_relay_push(phone_id, now)
    }

    pub(super) fn push_transport(&self, phone: &PhoneRecord) -> &'static str {
        let relay = self.relay_registration(&phone.phone_id, self.now());
        match (phone.bg_mqtt_push, relay) {
            (true, Some(reg)) if reg.verified => "hybrid",
            (true, _) => "bg_mqtt",
            (_, Some(reg)) if reg.provider.as_deref() == Some("fcm") => {
                if reg.verified {
                    "fcm_verified"
                } else {
                    "fcm_unverified"
                }
            }
            (_, Some(reg)) if reg.provider.as_deref() == Some("unifiedpush") => {
                if reg.verified {
                    "unifiedpush_verified"
                } else {
                    "unifiedpush_unverified"
                }
            }
            (_, Some(reg)) if reg.verified => "apns",
            _ => "none",
        }
    }

    pub(super) fn send_push_state(&mut self, phone_id: &str) {
        let reg = self
            .store
            .state
            .phone(phone_id)
            .and_then(|p| p.push.as_ref());
        self.send(
            phone_id,
            &wire::PushState {
                status: reg.map_or("missing", |r| r.status.as_str()).into(),
                provider: reg.map(|r| r.provider.as_deref().unwrap_or("apns").into()),
                verified: reg.map(|r| r.verified),
                reg_generation: reg.map(|r| r.reg_generation),
                probe_status: self.rt[phone_id]
                    .probe
                    .as_ref()
                    .and_then(Probe::status)
                    .map(str::to_owned),
            },
        );
    }

    pub(super) fn on_push_register(&mut self, phone_id: &str, reg: wire::PushRegister) {
        let provider = reg.provider.as_deref().unwrap_or("apns");
        if reg.handle.is_empty()
            || reg.handle.len() > 2048
            || !matches!(provider, "apns" | "fcm" | "unifiedpush")
        {
            return;
        }
        let (p256dh, auth) = if provider == "unifiedpush" {
            let valid_url = webpush::validate_unifiedpush_url(&reg.handle);
            let valid_key = reg
                .p256dh
                .as_deref()
                .ok_or_else(|| "UnifiedPush registration is missing p256dh".to_string())
                .and_then(webpush::validate_p256dh);
            let valid_auth = reg
                .auth
                .as_deref()
                .ok_or_else(|| "UnifiedPush registration is missing auth secret".to_string())
                .and_then(webpush::validate_auth);
            if let Err(reason) = valid_url.and(valid_key).and(valid_auth) {
                self.send(
                    phone_id,
                    &wire::ErrorBody {
                        reference: String::new(),
                        code: "invalid_push_registration".into(),
                        message: Some(reason),
                    },
                );
                self.send_push_state(phone_id);
                return;
            }
            (reg.p256dh, reg.auth)
        } else {
            (None, None)
        };
        if let Some(phone) = self.store.state.phone_mut(phone_id) {
            phone.last_reg_generation += 1;
            phone.push = Some(PushReg {
                // Only a matching probe ACK can activate a new FCM or UnifiedPush generation.
                verified: provider == "apns" && reg.verified.unwrap_or(true),
                provider: reg.provider,
                reg_generation: phone.last_reg_generation,
                handle: reg.handle,
                env: reg.env,
                expires_at: reg.expires_at,
                p256dh,
                auth,
                status: "ok".into(),
            });
            self.rt.get_mut(phone_id).unwrap().probe = None;
            self.store.save_state();
        }
        self.send_push_state(phone_id);
    }

    pub(super) fn on_push_unregister(&mut self, phone_id: &str, req: wire::PushUnregister) {
        if let Some(phone) = self.store.state.phone_mut(phone_id) {
            if req
                .reg_generation
                .is_none_or(|g| phone.push.as_ref().is_some_and(|r| r.reg_generation == g))
            {
                phone.push = None;
                self.rt.get_mut(phone_id).unwrap().probe = None;
                self.store.save_state();
            }
        }
        self.send_push_state(phone_id);
    }

    pub(super) fn on_push_probe(&mut self, phone_id: &str, req: wire::PushProbe) {
        let now = self.now();
        if !self.relay_registration(phone_id, now).is_some_and(|reg| {
            matches!(reg.provider.as_deref(), Some("fcm" | "unifiedpush"))
                && reg.reg_generation == req.reg_generation
        }) {
            return;
        }
        self.rt.get_mut(phone_id).unwrap().probe = Some(Probe {
            nonce: req.probe_nonce,
            generation: req.reg_generation,
            phase: ProbePhase::Scheduled(
                now + i64::from(req.delay_secs.unwrap_or(0).min(60)) * 1000,
            ),
            expires_at: now + 300_000,
        });
        self.tick_probe(phone_id, now);
    }

    fn tick_probe(&mut self, phone_id: &str, now: i64) {
        let rt = self.rt.get_mut(phone_id).unwrap();
        let Some(probe) = &mut rt.probe else { return };
        if now >= probe.expires_at {
            rt.probe = None;
            return;
        }
        let ProbePhase::Scheduled(at) = probe.phase else {
            return;
        };
        if now < at && rt.online && rt.foreground {
            return;
        }
        let generation = probe.generation;
        let nonce = probe.nonce.clone();
        probe.phase = ProbePhase::Sent { acked: false };
        if !self
            .relay_registration(phone_id, now)
            .is_some_and(|r| r.reg_generation == generation)
        {
            self.rt.get_mut(phone_id).unwrap().probe = None;
            return;
        }
        let plain = PushPlain {
            eid: Some(crypto::new_msg_id()),
            requires_reply: false,
            k: "probe".into(),
            rid: None,
            mac: self.mac_name(),
            agent: String::new(),
            project: String::new(),
            session: None,
            text: nonce,
            ts: now,
        };
        self.spawn_push(phone_id, "alert", "PUSH_PROBE", "probe", &plain);
        self.send_push_state(phone_id);
    }

    pub(super) fn on_push_result(
        &mut self,
        phone_id: &str,
        reg_generation: u64,
        probe_nonce: Option<String>,
        outcome: PushOutcome,
    ) {
        let now = self.now();
        let Some(reg) = self
            .store
            .state
            .phone_mut(phone_id)
            .and_then(|p| p.push.as_mut())
            .filter(|r| r.reg_generation == reg_generation && r.status != "gone")
        else {
            return;
        };
        let status = match outcome {
            PushOutcome::Accepted => "ok",
            PushOutcome::Gone => "gone",
            PushOutcome::Failed(_) => "error",
        };
        if let Some(nonce) = &probe_nonce {
            let Some(probe) = self
                .rt
                .get_mut(phone_id)
                .and_then(|rt| rt.probe.as_mut())
                .filter(|p| {
                    p.nonce == *nonce && p.generation == reg_generation && now < p.expires_at
                })
            else {
                return;
            };
            let ProbePhase::Sent { acked } = probe.phase else {
                return;
            };
            probe.phase = if outcome == PushOutcome::Accepted {
                reg.verified |= acked;
                ProbePhase::Accepted
            } else {
                ProbePhase::Failed
            };
        }
        if status == "gone" {
            reg.verified = false;
        }
        if reg.status != status || probe_nonce.is_some() {
            reg.status = status.into();
            self.store.save_state();
        }
        if status == "gone" || probe_nonce.is_some() {
            self.send_push_state(phone_id);
        }
    }

    pub(super) fn on_push_probe_ack(&mut self, phone_id: &str, ack: wire::PushProbeAck) {
        let now = self.now();
        let rt = self.rt.get_mut(phone_id).unwrap();
        let Some(probe) = rt.probe.as_mut().filter(|p| {
            now < p.expires_at && p.nonce == ack.probe_nonce && p.generation == ack.reg_generation
        }) else {
            return;
        };
        match &mut probe.phase {
            // MQTT can return the device ACK before the HTTP response arrives.
            ProbePhase::Sent { acked } => {
                *acked = true;
                return;
            }
            ProbePhase::Accepted => {}
            ProbePhase::Scheduled(_) | ProbePhase::Failed => return,
        }
        rt.probe = None;
        let Some(reg) = self
            .store
            .state
            .phone_mut(phone_id)
            .and_then(|p| p.push.as_mut())
            .filter(|r| r.reg_generation == ack.reg_generation)
        else {
            return;
        };
        reg.verified = true;
        self.store.save_state();
        self.send_push_state(phone_id);
    }

    pub(super) fn notify(
        &mut self,
        phone_id: &str,
        kind: &str,
        loc_key: &'static str,
        collapse_id: &str,
        plain: &PushPlain,
        now: i64,
    ) -> Option<Route> {
        let mqtt = self.can_bg_mqtt(phone_id);
        // A withdrawal can become due while an MQTT-only phone is between sessions.
        let queue_withdrawal = plain.k == "resolved"
            && !self.can_relay_push(phone_id, now)
            && self
                .store
                .state
                .phone(phone_id)
                .is_some_and(|p| p.bg_mqtt_push);
        if mqtt || queue_withdrawal {
            let event_id = plain
                .eid
                .clone()
                .expect("every notification has an event id");
            let message = PushDeliver {
                event_id: event_id.clone(),
                kind: kind.into(),
                collapse_id: collapse_id.into(),
                payload: plain.clone(),
            };
            if !mqtt || self.send(phone_id, &message) {
                self.rt.get_mut(phone_id).unwrap().pending_pushes.insert(
                    event_id,
                    PendingPush {
                        message,
                        loc_key,
                        deadline: mqtt.then_some(now + wire::PUSH_FALLBACK_SECS as i64 * 1000),
                    },
                );
                return Some(Route::Mqtt);
            }
        }
        if self.can_relay_push(phone_id, now) {
            self.spawn_push(phone_id, kind, loc_key, collapse_id, plain);
            return Some(Route::Relay);
        }
        None
    }

    pub(super) fn on_push_ack(&mut self, phone_id: &str, ack: wire::PushAck) {
        self.rt
            .get_mut(phone_id)
            .unwrap()
            .pending_pushes
            .remove(&ack.event_id);
        // The ACK can arrive after fallback or a gateway restart.
        self.complete_push(phone_id, &ack.event_id, Route::Mqtt);
    }

    fn complete_push(&mut self, phone_id: &str, eid: &str, route: Route) {
        if let Some(index) = self
            .live
            .follow_notices
            .iter()
            .position(|n| n.phone_id == phone_id && n.plain.eid.as_deref() == Some(eid))
        {
            let notice = self.live.follow_notices.swap_remove(index);
            self.deliver_follow(phone_id, &notice.agent_key);
            return;
        }
        if let Some(delivery) = self
            .requests
            .pending
            .iter_mut()
            .filter_map(|p| p.phones.get_mut(phone_id))
            .find(|d| d.last_alert_eid.as_deref() == Some(eid))
        {
            match route {
                Route::Mqtt => delivery.alert_acked = true,
                Route::Relay => delivery.pushed = true,
            }
        }
    }

    fn still_relevant(&self, phone_id: &str, message: &PushDeliver, now: i64) -> bool {
        let Some(id) = message.payload.rid.as_deref() else {
            return false;
        };
        if message.payload.k == "resolved" {
            return now - message.payload.ts < 3_600_000;
        }
        if message.payload.k.starts_with("follow.") {
            return self.live.follow_notices.iter().any(|n| {
                n.phone_id == phone_id && n.plain.eid.as_ref() == Some(&message.event_id)
            });
        }
        self.requests
            .find(id)
            .and_then(|p| p.phones.get(phone_id))
            .is_some_and(|d| {
                !d.seen && !d.alert_acked && d.last_alert_eid.as_ref() == Some(&message.event_id)
            })
    }

    fn tick_pending_pushes(&mut self, phone_id: &str, now: i64, reconnect: bool) {
        let connected = self.connected && self.rt[phone_id].online;
        let bg = self.can_bg_mqtt(phone_id);
        let mut waiting = std::mem::take(&mut self.rt.get_mut(phone_id).unwrap().pending_pushes);
        waiting.retain(|_, push| {
            let msg = &mut push.message;
            if !self.still_relevant(phone_id, msg, now) {
                return false;
            }
            if push
                .deadline
                .is_some_and(|deadline| now < deadline && connected)
            {
                return true;
            }
            let retry = push.deadline.is_none();
            push.deadline = None;
            if retry && reconnect && bg {
                // Return requests and Follow results to their normal idle and peer
                // checks. Only withdrawals lack a source record to rebuild from.
                if msg.payload.k != "resolved" {
                    return false;
                }
                self.send(phone_id, msg);
                push.deadline = Some(now + wire::PUSH_FALLBACK_SECS as i64 * 1000);
                return true;
            }
            let request = msg
                .payload
                .rid
                .as_deref()
                .filter(|_| !msg.payload.k.starts_with("follow."));
            if msg.payload.k != "resolved"
                && (self.is_looking(phone_id)
                    || self.active_mac(request, now, self.host.alert_after_secs()))
            {
                return true;
            }
            if self.can_relay_push(phone_id, now) {
                if retry {
                    msg.payload.ts = now;
                }
                self.spawn_push(
                    phone_id,
                    &msg.kind,
                    push.loc_key,
                    &msg.collapse_id,
                    &msg.payload,
                );
                self.complete_push(phone_id, &msg.event_id, Route::Relay);
                return false;
            }
            true
        });
        self.rt.get_mut(phone_id).unwrap().pending_pushes = waiting;
    }

    fn reconcile_displayed(&mut self, phone_id: &str, now: i64) {
        if self.rt[phone_id].pending_displayed_reconcile.is_none()
            || !self.can_bg_mqtt(phone_id)
            || !self.inbox_ready()
        {
            return;
        }
        let ids = self
            .rt
            .get_mut(phone_id)
            .unwrap()
            .pending_displayed_reconcile
            .take()
            .unwrap();
        for id in ids {
            if self.requests.find(&id).is_some()
                || self.rt[phone_id].pending_pushes.values().any(|push| {
                    let payload = &push.message.payload;
                    payload.k == "resolved" && payload.rid.as_ref() == Some(&id)
                })
            {
                continue;
            }
            self.push_resolved(phone_id, &id, None, "", now);
        }
    }

    pub(super) fn on_notification_presence(&mut self, phone_id: &str) {
        let now = self.now();
        self.tick_probe(phone_id, now);
        self.flush_follow_notices(now);
        self.tick_pending_pushes(phone_id, now, true);
        if self.can_bg_mqtt(phone_id) {
            self.reconcile_displayed(phone_id, now);
            self.flush_due_notifications(now);
        }
    }

    pub(super) fn tick_notifications(&mut self, now: i64) {
        let phones: Vec<_> = self
            .rt
            .iter()
            .filter(|(_, rt)| {
                rt.probe.is_some()
                    || !rt.pending_pushes.is_empty()
                    || rt.pending_displayed_reconcile.is_some()
            })
            .map(|(phone_id, _)| phone_id.clone())
            .collect();
        for phone_id in phones {
            self.tick_probe(&phone_id, now);
            self.tick_pending_pushes(&phone_id, now, false);
            self.reconcile_displayed(&phone_id, now);
        }
    }
}
