//! Public Mac trust and pairing state. Secret material uses the gateway's private key backend.

use crate::ios::crypto::{self, MultiplexKeys};
use crate::ios::store::{write_private, PhoneKeys, Store};
use crate::ios::wire::{KID_PAIR, KID_TICKET};
use crate::secrets::{ios_mesh_host_account, ios_mesh_peer_account, ios_mesh_ticket_account};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::invite::{INVITE_TTL_SECS, MAX_MAC_PEERS};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PeerState {
    PendingConfirm,
    Active,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacPeer {
    #[serde(default)]
    pub broker_fingerprint: String,
    #[serde(default)]
    pub broker_username: String,
    pub host_id: String,
    pub peer_id: String,
    pub name: String,
    pub alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_override: Option<String>,
    pub state: PeerState,
    pub created_at_ms: i64,
    pub last_seen_at_ms: i64,
    pub receive_paused: bool,
    #[serde(default)]
    pub last_enqueue_seq: u64,
    pub sas_verified_at_ms: Option<i64>,
}

impl MacPeer {
    pub fn effective_icon(&self) -> Option<&'static str> {
        self.icon_override
            .as_deref()
            .and_then(crate::ios::device_icon::normalize)
            .or_else(|| {
                self.icon
                    .as_deref()
                    .and_then(crate::ios::device_icon::normalize)
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimInfo {
    pub mac_id: String,
    pub name: String,
    pub ek: String,
    pub sas: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InviteStage {
    Waiting,
    Requested,
    Approved,
    Rejected,
    Expired,
    Cancelled,
    Contested,
    Done,
}
impl InviteStage {
    pub fn pending(self) -> bool {
        matches!(self, Self::Waiting | Self::Requested | Self::Approved)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InviteRecord {
    #[serde(default)]
    pub broker_fingerprint: String,
    #[serde(default)]
    pub broker_username: String,
    pub ticket_id: String,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
    pub stage: InviteStage,
    pub claims: BTreeMap<String, ClaimInfo>,
    #[serde(default)]
    pub respond_until_expiry: bool,
    pub selected_claim_id: Option<String>,
}

impl InviteRecord {
    pub fn awaits_late_claims(&self) -> bool {
        self.respond_until_expiry
            && matches!(self.stage, InviteStage::Done | InviteStage::Contested)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JoinStage {
    Joining,
    Accepted,
    Rejected,
    Expired,
    Cancelled,
    Done,
}
impl JoinStage {
    pub fn pending(self) -> bool {
        matches!(self, Self::Joining | Self::Accepted)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinRecord {
    #[serde(default)]
    pub broker_fingerprint: String,
    #[serde(default)]
    pub broker_username: String,
    pub ticket_id: String,
    pub inviter_mac_id: String,
    pub inviter_name: String,
    pub inviter_ek: String,
    pub claim_id: String,
    pub sas: String,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
    pub stage: JoinStage,
    pub reason: Option<String>,
}

/// A sealed publication (or an empty retained tombstone), kept until the broker's PUBACK.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Publication {
    #[serde(default)]
    pub broker_fingerprint: String,
    pub id: String,
    pub topic: String,
    pub payload: Vec<u8>,
    pub retain: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingUnpair {
    pub expires_at_ms: i64,
    pub packet: Publication,
}

pub const MAX_OUTCOMES: usize = 500;
pub const OUTCOME_TTL_DAYS: i64 = 7;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredOutcome {
    #[serde(flatten)]
    pub result: crate::ios::wire::ResolvedOutcome,
    pub winner: Option<String>,
    pub winner_name: Option<String>,
    pub ordinal: u64,
    pub winner_device_kind: Option<String>,
    pub approval_phone_only: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboundSubmission {
    #[serde(default)]
    pub enqueue_seq: u64,
    pub host_id: String,
    pub msg_type: String,
    pub body: serde_json::Value,
    pub created_at_ms: i64,
    pub timeout_reported: bool,
}

/// A process can stop between the trust-file commit and deletion from the secret backend.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
enum RetiredSecret {
    Ticket(String),
    Peer(String),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MultiplexState {
    pub outcomes: BTreeMap<String, StoredOutcome>,
    pub peer_outbox: BTreeMap<String, OutboundSubmission>,
    pub peers: BTreeMap<String, MacPeer>,
    pub invites: BTreeMap<String, InviteRecord>,
    pub joins: BTreeMap<String, JoinRecord>,
    pub terminal_tickets: BTreeMap<String, i64>,
    pub publications: Vec<Publication>,
    /// MQTT 3 retained leaves have no broker-side TTL. The publisher owns their final cleanup
    /// when a claimant disappears or a crash replays an already-consumed publication.
    #[serde(rename = "brokerRetainedUntil")]
    pub retained_until: BTreeMap<String, BTreeMap<String, i64>>,
    pub pending_unpairs: BTreeMap<String, PendingUnpair>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    retired_secrets: BTreeSet<RetiredSecret>,
}

impl MultiplexState {
    /// Older queues have timestamps but no sequence numbers. Number them on load so
    /// every subsequent snapshot and replay uses the same per-Origin ordering.
    fn number_legacy_submissions(&mut self) {
        let origins: BTreeSet<_> = self
            .peer_outbox
            .values()
            .filter(|op| op.enqueue_seq == 0)
            .map(|op| op.host_id.clone())
            .collect();
        for origin in origins {
            let Some(peer) = self.peers.get_mut(&origin) else {
                continue;
            };
            let mut pending: Vec<_> = self
                .peer_outbox
                .values_mut()
                .filter(|op| op.host_id == origin)
                .collect();
            // The legacy BTreeMap's key breaks ties when two timestamps are identical.
            pending.sort_by_key(|op| (op.enqueue_seq, op.created_at_ms));
            for op in pending {
                peer.last_enqueue_seq += 1;
                op.enqueue_seq = peer.last_enqueue_seq;
            }
        }
    }

    pub fn record_outcome(&mut self, mut outcome: StoredOutcome) {
        let now = outcome.result.resolved_at_ms;
        self.outcomes
            .retain(|_, item| Self::outcome_fresh(item, now));
        outcome.ordinal = self.outcomes.values().map(|o| o.ordinal).max().unwrap_or(0) + 1;
        self.outcomes.insert(outcome.result.id.clone(), outcome);
        if self.outcomes.len() > MAX_OUTCOMES {
            let oldest = self
                .outcomes
                .values()
                .min_by_key(|item| item.ordinal)
                .unwrap()
                .result
                .id
                .clone();
            self.outcomes.remove(&oldest);
        }
    }

    pub fn outcome_fresh(item: &StoredOutcome, now: i64) -> bool {
        now.saturating_sub(item.result.resolved_at_ms) < OUTCOME_TTL_DAYS * 86_400_000
    }

    pub fn has_paired_macs(&self) -> bool {
        self.peers.values().any(|p| p.state == PeerState::Active)
    }

    pub fn has_pending_mac_pairing(&self) -> bool {
        self.invites.values().any(|i| i.stage.pending())
            || self.joins.values().any(|j| j.stage.pending())
    }

    /// A join reserves its peer slot before the inviter can approve.
    pub fn admit(&self, id: &str, broker: &str) -> Result<(), String> {
        let joining = self
            .joins
            .values()
            .filter(|j| j.stage == JoinStage::Joining);
        let existing = self.peers.get(id);
        if existing.is_some_and(|p| p.broker_fingerprint != broker || p.state != PeerState::Active)
            || joining.clone().any(|j| j.inviter_mac_id == id)
        {
            return Err("already paired or joining".into());
        }
        if existing.is_none()
            && self.peers.len()
                + joining
                    .filter(|j| !self.peers.contains_key(&j.inviter_mac_id))
                    .count()
                >= MAX_MAC_PEERS
        {
            return Err("Linked computer limit reached".into());
        }
        Ok(())
    }

    pub fn remember_unpair(&mut self, peer: &str, unpair: PendingUnpair) {
        const LIMIT: usize = 32;
        self.pending_unpairs.insert(peer.into(), unpair);
        if self.pending_unpairs.len() > LIMIT {
            let oldest = self
                .pending_unpairs
                .iter()
                .min_by_key(|(_, p)| p.expires_at_ms)
                .unwrap()
                .0
                .clone();
            self.pending_unpairs.remove(&oldest);
        }
    }

    pub fn retire_peer(&mut self, id: &str) -> bool {
        if self.peers.remove(id).is_none() {
            return false;
        }
        self.peer_outbox.retain(|_, op| op.host_id != id);
        self.retired_secrets.insert(RetiredSecret::Peer(id.into()));
        true
    }

    pub fn finish(&mut self, ticket: &str, now: i64) {
        if let Some(i) = self.invites.get_mut(ticket) {
            i.respond_until_expiry = matches!(i.stage, InviteStage::Done | InviteStage::Contested)
                && i.expires_at_ms > now;
        }
        if !self
            .invites
            .get(ticket)
            .is_some_and(InviteRecord::awaits_late_claims)
        {
            self.retired_secrets
                .insert(RetiredSecret::Ticket(ticket.into()));
        }
        let expires = self
            .invites
            .get(ticket)
            .map(|i| i.expires_at_ms)
            .or_else(|| self.joins.get(ticket).map(|j| j.expires_at_ms))
            .unwrap_or(now);
        self.terminal_tickets
            .insert(ticket.to_owned(), expires.max(now + INVITE_TTL_SECS * 1000));
        self.prune_terminal(now);
    }

    pub fn prune_terminal(&mut self, now: i64) {
        for i in self
            .invites
            .values_mut()
            .filter(|i| i.awaits_late_claims() && i.expires_at_ms <= now)
        {
            self.retired_secrets
                .insert(RetiredSecret::Ticket(i.ticket_id.clone()));
            i.respond_until_expiry = false;
        }
        self.pending_unpairs.retain(|_, p| p.expires_at_ms > now);
        const LIMIT: usize = 256;
        self.terminal_tickets.retain(|_, until| *until >= now);
        // Bound display history separately from replay protection.
        let mut history: Vec<_> = self
            .invites
            .values()
            .filter(|i| !i.stage.pending())
            .map(|i| &i.ticket_id)
            .chain(
                self.joins
                    .values()
                    .filter(|j| !j.stage.pending())
                    .map(|j| &j.ticket_id),
            )
            .filter_map(|id| self.terminal_tickets.get(id).map(|at| (*at, id.clone())))
            .collect();
        history.sort_unstable_by(|a, b| b.cmp(a));
        let visible: BTreeSet<_> = history.into_iter().take(LIMIT).map(|(_, id)| id).collect();
        self.invites
            .retain(|id, i| i.stage.pending() || i.awaits_late_claims() || visible.contains(id));
        self.joins
            .retain(|id, j| j.stage.pending() || visible.contains(id));
    }
}

pub(crate) fn load(dir: &Path) -> Result<MultiplexState, String> {
    let path = dir.join("multiplex_state.json");
    match std::fs::read(&path) {
        Ok(bytes) => {
            let mut state: MultiplexState = serde_json::from_slice(&bytes)
                .map_err(|e| format!("cannot parse {}: {e}", path.display()))?;
            state.number_legacy_submissions();
            Ok(state)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(MultiplexState::default()),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

impl Store {
    pub fn expire_outcomes(&mut self, now: i64) -> Result<(), String> {
        if self
            .mesh
            .outcomes
            .values()
            .any(|o| !MultiplexState::outcome_fresh(o, now))
        {
            let mut next = self.mesh.clone();
            next.outcomes
                .retain(|_, o| MultiplexState::outcome_fresh(o, now));
            self.save_mesh(next)?;
        }
        Ok(())
    }

    /// Publish the in-memory snapshot only after the private atomic write succeeds.
    pub fn save_mesh(&mut self, next: MultiplexState) -> Result<(), String> {
        self.write_mesh(next)?;
        self.clean_retired_mesh_keys();
        Ok(())
    }

    pub(in crate::ios) fn clean_retired_mesh_keys(&mut self) {
        if self.mesh.retired_secrets.is_empty() {
            return;
        }
        let mut next = self.mesh.clone();
        for secret in std::mem::take(&mut next.retired_secrets) {
            let result = match &secret {
                // A successful retry can commit a fresh owner while an earlier cleanup is pending.
                RetiredSecret::Ticket(id)
                    if self
                        .mesh
                        .invites
                        .get(id)
                        .is_some_and(|i| i.stage.pending() || i.awaits_late_claims())
                        || self.mesh.joins.get(id).is_some_and(|j| j.stage.pending()) =>
                {
                    Ok(())
                }
                RetiredSecret::Ticket(id) => self.delete_mesh_ticket(id),
                RetiredSecret::Peer(id) if !self.mesh.peers.contains_key(id) => {
                    self.delete_mesh_keys(id)
                }
                RetiredSecret::Peer(_) => Ok(()),
            };
            if let Err(error) = result {
                eprintln!("askhuman: could not remove retired computer pairing keys: {error}");
                next.retired_secrets.insert(secret);
            }
        }
        if next.retired_secrets == self.mesh.retired_secrets {
            return;
        }
        if let Err(error) = self.write_mesh(next) {
            eprintln!("askhuman: could not save computer pairing key cleanup: {error}");
        }
    }

    fn write_mesh(&mut self, next: MultiplexState) -> Result<(), String> {
        if let Some(error) = &self.mesh_load_error {
            return Err(error.clone());
        }
        let bytes = serde_json::to_vec(&next).map_err(|e| e.to_string())?;
        write_private(&self.dir().join("multiplex_state.json"), &bytes)
            .map_err(|e| e.to_string())?;
        self.mesh = next;
        Ok(())
    }

    pub fn mesh_peer_keys(&self, id: &str) -> Option<&PhoneKeys> {
        self.keys(&ios_mesh_peer_account(id))
    }
    pub fn mesh_host_keys(&self, id: &str) -> Option<&PhoneKeys> {
        self.keys(&ios_mesh_host_account(id))
    }

    fn begin_secret_write(&mut self, secret: RetiredSecret) -> Result<(), String> {
        if self.mesh.retired_secrets.contains(&secret) {
            self.clean_retired_mesh_keys();
            if self.mesh.retired_secrets.contains(&secret) {
                return Err("Previous computer pairing key deletion is still pending".into());
            }
        }
        let mut intent = self.mesh.clone();
        if let RetiredSecret::Peer(id) = &secret {
            // Explicitly approved replacement: the old generation must never load partial new keys.
            intent.peers.remove(id);
            intent.peer_outbox.retain(|_, op| op.host_id != *id);
        }
        intent.retired_secrets.insert(secret);
        self.write_mesh(intent)
    }

    pub fn put_mesh_keys(
        &mut self,
        id: &str,
        keys: &MultiplexKeys,
        inviter: bool,
    ) -> Result<(), String> {
        self.begin_secret_write(RetiredSecret::Peer(id.into()))?;
        let h = PhoneKeys {
            kid: KID_PAIR,
            m2p: keys.inviter_host_m2p,
            p2m: keys.inviter_host_p2m,
        };
        let o = PhoneKeys {
            kid: KID_PAIR,
            m2p: keys.joiner_host_m2p,
            p2m: keys.joiner_host_p2m,
        };
        let (local, remote) = if inviter { (h, o) } else { (o, h) };
        let peer = ios_mesh_peer_account(id);
        let host = ios_mesh_host_account(id);
        self.store_account(&peer, &peer, local)?;
        self.store_account(&host, &host, remote)?;
        Ok(())
    }

    pub fn delete_mesh_keys(&mut self, id: &str) -> Result<(), String> {
        let peer = ios_mesh_peer_account(id);
        let host = ios_mesh_host_account(id);
        let local = self.delete_account(&peer, &peer);
        let remote = self.delete_account(&host, &host);
        local.and(remote)
    }

    pub fn put_mesh_ticket(
        &mut self,
        id: &str,
        private: [u8; 32],
        secret: [u8; 32],
    ) -> Result<(), String> {
        let account = ios_mesh_ticket_account(id);
        self.begin_secret_write(RetiredSecret::Ticket(id.into()))?;
        // Keep the two-key file shape readable by older binaries sharing keys.json.
        self.store_account(
            &account,
            &account,
            PhoneKeys {
                kid: KID_TICKET,
                m2p: private,
                p2m: secret,
            },
        )?;
        Ok(())
    }

    pub fn mesh_ticket(&self, id: &str) -> Result<(crypto::KeyPair, [u8; 32]), String> {
        let keys = self
            .keys(&ios_mesh_ticket_account(id))
            .ok_or("Missing computer invitation secret")?;
        Ok((crypto::KeyPair::from_secret_bytes(keys.m2p), keys.p2m))
    }

    pub fn delete_mesh_ticket(&mut self, id: &str) -> Result<(), String> {
        let account = ios_mesh_ticket_account(id);
        self.delete_account(&account, &account)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_markers_outlive_display_capacity_and_age_out() {
        let mut state = MultiplexState::default();
        for n in 0..300 {
            state.finish(&n.to_string(), n);
        }
        assert_eq!(state.terminal_tickets.len(), 300);
        assert!(state.terminal_tickets.contains_key("0"));
        assert!(state.terminal_tickets.contains_key("299"));
        state.prune_terminal(300 + INVITE_TTL_SECS * 1000);
        assert!(state.terminal_tickets.is_empty());
    }

    #[test]
    fn offline_revocations_have_bounded_capacity_and_expire() {
        let mut state = MultiplexState::default();
        for i in 0..40 {
            state.remember_unpair(
                &i.to_string(),
                PendingUnpair {
                    expires_at_ms: i + 10,
                    packet: Publication {
                        broker_fingerprint: "broker".into(),
                        id: i.to_string(),
                        topic: format!("ah/user/u/{i}"),
                        payload: vec![1],
                        retain: false,
                    },
                },
            );
        }
        assert_eq!(state.pending_unpairs.len(), 32);
        assert!(
            state.pending_unpairs.contains_key("8") && !state.pending_unpairs.contains_key("7")
        );
        state.prune_terminal(48);
        assert_eq!(state.pending_unpairs.len(), 1);
        state.prune_terminal(49);
        assert!(state.pending_unpairs.is_empty());
    }

    #[test]
    fn a_partial_role_key_write_is_discovered_and_removed_on_restart() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_with(dir.path().into(), false);
        let id = crypto::new_id();
        let keys = crypto::derive_multiplex_keys(
            &[1; 32], "H", "O", "ticket", &[2; 32], &[3; 32], &[4; 32],
        );
        store.fail_writing_account = Some(ios_mesh_host_account(&id));
        assert!(store.put_mesh_keys(&id, &keys, true).is_err());
        assert!(store.mesh_peer_keys(&id).is_some());
        assert!(store.mesh_host_keys(&id).is_none());
        drop(store);
        let mut reopened = Store::open_with(dir.path().into(), false);
        assert!(reopened.mesh.peers.is_empty());
        assert!(reopened
            .mesh
            .retired_secrets
            .contains(&RetiredSecret::Peer(id.clone())));
        reopened.clean_retired_mesh_keys();
        assert!(reopened.mesh.retired_secrets.is_empty());
        assert!(!std::fs::read_to_string(dir.path().join("keys.json"))
            .unwrap()
            .contains(&id));
    }

    #[test]
    fn locked_keychain_removal_preserves_its_cleanup_intent_after_fallback_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_with(dir.path().into(), false);
        let id = crypto::new_id();
        store.put_mesh_ticket(&id, [1; 32], [2; 32]).unwrap();
        store.keychain_delete_error = true;
        assert!(store.delete_mesh_ticket(&id).is_err());
        store.clean_retired_mesh_keys();
        assert!(store
            .mesh
            .retired_secrets
            .contains(&RetiredSecret::Ticket(id.clone())));
        assert!(!std::fs::read_to_string(dir.path().join("keys.json"))
            .unwrap()
            .contains(&id));
        drop(store);
        let mut reopened = Store::open_with(dir.path().into(), false);
        reopened.clean_retired_mesh_keys();
        assert!(reopened.mesh.retired_secrets.is_empty());
    }

    #[test]
    fn damaged_or_unreadable_trust_state_blocks_new_secrets_and_writes() {
        for unreadable in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("multiplex_state.json");
            if unreadable {
                std::fs::create_dir(&path).unwrap();
            } else {
                std::fs::write(&path, b"broken").unwrap();
            }
            let mut store = Store::open_with(dir.path().into(), false);
            assert!(store.mesh_load_error.is_some());
            assert!(store.save_mesh(Default::default()).is_err());
            assert!(store.put_mesh_ticket("ticket", [3; 32], [4; 32]).is_err());
            assert!(!dir.path().join("keys.json").exists());
            if unreadable {
                assert!(path.is_dir());
            } else {
                assert_eq!(std::fs::read(path).unwrap(), b"broken");
            }
        }
    }

    #[test]
    fn key_removal_resumes_after_a_crash_between_trust_commit_and_secret_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_with(dir.path().into(), false);
        let ticket = crypto::new_id();
        store.put_mesh_ticket(&ticket, [1; 32], [2; 32]).unwrap();
        let mut next = store.mesh.clone();
        next.finish(&ticket, 100);
        store.write_mesh(next).unwrap();
        drop(store);
        let file = dir.path().join("keys.json");
        assert!(std::fs::read_to_string(&file).unwrap().contains(&ticket));
        let mut reopened = Store::open_with(dir.path().into(), false);
        reopened.clean_retired_mesh_keys();
        assert!(!std::fs::read_to_string(file).unwrap().contains(&ticket));
        assert!(reopened.mesh.retired_secrets.is_empty());
    }
}
