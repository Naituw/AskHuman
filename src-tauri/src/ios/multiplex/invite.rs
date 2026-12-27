use crate::ios::{crypto, wire::CLOCK_SKEW_MS};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MESH_VERSION: u32 = 1;
pub const INVITE_PREFIX: &str = "ahmac1.";
pub const INVITE_TTL_SECS: i64 = 86_400;
pub const MAX_MAC_PEERS: usize = 8;
pub const MAX_ACTIVE_INVITES: usize = 4;
// Used by the request admission layer in P2.
#[allow(dead_code)]
pub const MAX_PENDING_PER_PEER: usize = 30;

fn digest_id(parts: &[&[u8]]) -> String {
    crypto::b64u(&Sha256::digest(parts.join(&0))[..8])
}

/// The port uses its canonical decimal ASCII spelling.
pub fn broker_fingerprint(host: &str, port: u16, username: &str) -> String {
    digest_id(&[
        b"ah1-mesh-bf",
        host.trim().to_ascii_lowercase().as_bytes(),
        port.to_string().as_bytes(),
        username.trim().as_bytes(),
    ])
}

pub fn claim_id(claimant_mac_id: &str, claimant_ek: &[u8; 32]) -> String {
    digest_id(&[b"ah1-claim", claimant_mac_id.as_bytes(), claimant_ek])
}

pub fn key_bytes(text: &str) -> Option<[u8; 32]> {
    crypto::b64u_decode(text)?.try_into().ok()
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteCode {
    pub v: u32,
    pub m: String,
    pub mn: String,
    pub t: String,
    pub ts: String,
    pub ek: String,
    pub x: i64,
    pub bf: String,
}

impl std::fmt::Debug for InviteCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InviteCode")
            .field("ticket", &self.t)
            .finish_non_exhaustive()
    }
}

impl InviteCode {
    // Consumed by the settings and CLI integration.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn encode(&self) -> String {
        format!(
            "{INVITE_PREFIX}{}",
            crypto::b64u(&serde_json::to_vec(self).expect("invite serializes"))
        )
    }

    pub fn decode(code: &str) -> Result<Self, String> {
        let bytes = code
            .trim()
            .strip_prefix(INVITE_PREFIX)
            .and_then(crypto::b64u_decode)
            .ok_or("Invalid computer invitation")?;
        serde_json::from_slice(&bytes).map_err(|_| "Invalid computer invitation".into())
    }

    pub fn validate(&self, fingerprint: &str, now_ms: i64) -> Result<([u8; 32], [u8; 32]), String> {
        if self.v != MESH_VERSION {
            return Err("unsupported invitation version".into());
        }
        if self.bf != fingerprint {
            return Err("invitation uses a different broker or account".into());
        }
        if self.x <= now_ms / 1000 {
            return Err("invitation expired".into());
        }
        if self.x > now_ms / 1000 + INVITE_TTL_SECS + CLOCK_SKEW_MS / 1000
            || crypto::id_to_bytes(&self.m).is_none()
            || crypto::id_to_bytes(&self.t).is_none()
        {
            return Err("Invalid computer invitation".into());
        }
        Ok((
            key_bytes(&self.ts).ok_or("invalid ticket secret")?,
            key_bytes(&self.ek).ok_or("invalid inviter key")?,
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacPairPhase {
    Req,
    Res,
    Done,
}

pub fn topic_mac_pair(user: &str, ticket: &str, phase: MacPairPhase, claim: &str) -> String {
    let phase = match phase {
        MacPairPhase::Req => "req",
        MacPairPhase::Res => "res",
        MacPairPhase::Done => "done",
    };
    format!("ah/{user}/p/{ticket}/{phase}/{claim}")
}

pub fn topic_mac_invite_filter(user: &str, ticket: &str) -> String {
    format!("ah/{user}/p/{ticket}/+/+")
}

pub fn topic_mac_join_filter(user: &str, ticket: &str, claim: &str) -> String {
    topic_mac_pair(user, ticket, MacPairPhase::Res, claim)
}

pub fn parse_mac_pair_topic(user: &str, topic: &str) -> Option<(String, MacPairPhase, String)> {
    let mut levels = topic.strip_prefix("ah/")?.split('/');
    if levels.next()? != user || levels.next()? != "p" {
        return None;
    }
    let ticket = levels.next()?;
    let phase = match levels.next()? {
        "req" => MacPairPhase::Req,
        "res" => MacPairPhase::Res,
        "done" => MacPairPhase::Done,
        _ => return None,
    };
    let claim = levels.next()?;
    if levels.next().is_some()
        || !crypto::is_valid_id(ticket)
        || claim.len() != 11
        || crypto::b64u_decode(claim)?.len() != 8
    {
        return None;
    }
    Some((ticket.to_owned(), phase, claim.to_owned()))
}

pub fn in_pairing_window(ts_ms: i64, created_ms: i64, expires_ms: i64, now_ms: i64) -> bool {
    ts_ms >= created_ms.saturating_sub(CLOCK_SKEW_MS)
        && ts_ms <= expires_ms.min(now_ms).saturating_add(CLOCK_SKEW_MS)
}
