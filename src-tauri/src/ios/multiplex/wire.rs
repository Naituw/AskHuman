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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerActivity {
    pub active: bool,
    pub idle_secs: u64,
    pub seq: u64,
}
impl Msg for PeerActivity {
    const TYPE: &'static str = "peer.activity";
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestBodyGet {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_chunks: Option<u32>,
}
impl Msg for RequestBodyGet {
    const TYPE: &'static str = "request.body.get";
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestBodyChunk {
    pub id: String,
    pub offset: u32,
    pub total_bytes: u32,
    pub sha256: String,
}
impl Msg for RequestBodyChunk {
    const TYPE: &'static str = "request.body.chunk";
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptGet {
    pub agent_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    pub op_id: String,
}
impl Msg for TranscriptGet {
    const TYPE: &'static str = "transcript.get";
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptPage {
    pub agent_key: String,
    pub op_id: String,
    pub events: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
impl Msg for TranscriptPage {
    const TYPE: &'static str = "transcript.page";
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestOutcomeGet {
    pub ids: Vec<String>,
}
impl Msg for RequestOutcomeGet {
    const TYPE: &'static str = "request.outcome.get";
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestOutcomeReply {
    pub outcomes: Vec<crate::ios::wire::ResolvedOutcome>,
}
impl Msg for RequestOutcomeReply {
    const TYPE: &'static str = "request.outcome";
}

#[cfg_attr(not(test), allow(dead_code))]
pub const MULTIPLEX_TYPES: &[&str] = &[
    PeerRequest::TYPE,
    PeerAccept::TYPE,
    PeerReject::TYPE,
    PeerDone::TYPE,
    PeerActivity::TYPE,
    RequestBodyGet::TYPE,
    RequestBodyChunk::TYPE,
    TranscriptGet::TYPE,
    TranscriptPage::TYPE,
    RequestOutcomeGet::TYPE,
    RequestOutcomeReply::TYPE,
];
