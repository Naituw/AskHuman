use crate::ios::wire::Msg;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerRequest {
    pub mac_id: String,
    pub name: String,
    pub ek: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerAccept {
    pub ticket_id: String,
    pub claim_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerReject {
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerDone {
    pub ticket_id: String,
    pub claim_id: String,
}

/// An offline Mac can receive this authenticated revocation until its explicit deadline.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacUnpair {
    pub expires_at_ms: i64,
}

impl Msg for MacUnpair {
    const TYPE: &'static str = crate::ios::wire::t::UNPAIR;
}

impl Msg for PeerRequest {
    const TYPE: &'static str = "peer.request";
}
impl Msg for PeerAccept {
    const TYPE: &'static str = "peer.accept";
}
impl Msg for PeerReject {
    const TYPE: &'static str = "peer.reject";
}
impl Msg for PeerDone {
    const TYPE: &'static str = "peer.done";
}

#[cfg_attr(not(test), allow(dead_code))]
pub const MULTIPLEX_PAIR_TYPES: &[&str] = &[
    PeerRequest::TYPE,
    PeerAccept::TYPE,
    PeerReject::TYPE,
    PeerDone::TYPE,
];
