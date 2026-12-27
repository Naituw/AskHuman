//! Durable per-session hook queues. Hook polls and pending answers share one claim boundary.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use super::messenger::{MessageRequest, QueueMode, Sender};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::annotations::{self, UserAnnotation};
use crate::models::{FileAttachment, Interjection};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct InterjectReply {
    /// Canonical short note ID (`note-<8hex>`) for new notes; legacy on-disk files may carry an
    /// older card UUID alongside a non-empty `in_reply_to` excerpt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_id: Option<String>,
    /// Legacy 200-char note excerpt used only for pre-upgrade notes without a canonical `note_id`.
    /// Serialized as `""` (not omitted) so rollback to a previous binary still parses `interject.json`.
    #[serde(default)]
    pub in_reply_to: String,
    pub annotations: Vec<UserAnnotation>,
}

impl InterjectReply {
    pub(crate) fn for_note_id(note_id: String, annotations: Vec<UserAnnotation>) -> Self {
        Self {
            note_id: Some(note_id),
            in_reply_to: String::new(),
            annotations: annotations::sanitize(annotations, true),
        }
    }

    pub(crate) fn canonical_note_id(&self) -> Option<&str> {
        self.note_id.as_deref().filter(|id| {
            self.in_reply_to.is_empty() && crate::models::normalize_note_id(id).is_some()
        })
    }

    pub(crate) fn legacy_in_reply_to(&self) -> Option<&str> {
        (!self.in_reply_to.is_empty()).then_some(self.in_reply_to.as_str())
    }

    pub(crate) fn legacy_quote(
        note_id: Option<String>,
        note: &str,
        annotations: Vec<UserAnnotation>,
    ) -> Self {
        Self {
            note_id,
            in_reply_to: reply_quote(note),
            annotations: annotations::sanitize(annotations, true),
        }
    }
}

/// Legacy interjections use only the session ID. A numbered Feishu command
/// additionally identifies Codex, even after all registry history is gone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum QueueScope {
    #[default]
    Ordinary,
    Codex,
}

impl QueueScope {
    fn includes(self, item: &InterjectEntry) -> bool {
        self == Self::Codex || item.feishu_owner.is_none()
    }

    // IM commands share ordinary messages. Only the same Feishu app and
    // recipient can inspect or withdraw a numbered input on a Codex queue.
    fn includes_im(self, item: &InterjectEntry, feishu_owner: Option<&str>) -> bool {
        match item.feishu_owner.as_deref() {
            None => true,
            Some(owner) => self == Self::Codex && feishu_owner == Some(owner),
        }
    }
}

/// A numbered input restored from disk can outlive the registry's recent history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RestoredFeishu {
    Unread,
    Interrupted,
}

#[derive(Debug, Clone)]
struct AnswerClaim {
    owner: Weak<()>,
    request: Option<String>,
}

impl PartialEq for AnswerClaim {
    fn eq(&self, other: &Self) -> bool {
        self.owner.ptr_eq(&other.owner) && self.request == other.request
    }
}

impl Eq for AnswerClaim {}

#[derive(Debug, Clone, PartialEq, Eq)]
struct InterjectEntry {
    id: String,
    // Preserve the position of retained notices and cross-family entries when
    // a partial delivery is requeued. Disk order supplies fresh ranks on load.
    position: u64,
    sender: Sender,
    in_flight: bool,
    answer: Option<AnswerClaim>,
    // Only an authenticated, numbered Feishu CLI command can set this digest.
    feishu_owner: Option<String>,
    // An unnumbered append can arrive while a hook or answer is writing.
    unscoped_feishu: bool,
    restored_feishu: Option<RestoredFeishu>,
    text: String,
    attachments: Vec<FileAttachment>,
    reply: Option<InterjectReply>,
}

// Reuse the system sender's code as an internal tag. It never reaches the IPC interjection.
fn notice_tag(sender: &Sender) -> Option<&str> {
    match sender {
        Sender::SystemNotice { code } => code.strip_prefix("tagged/"),
        _ => None,
    }
}

const RECOVERY_WARNING: &str = "[AskHuman recovery] The preceding instruction may already have been delivered. Check the original conversation, execution records and actual results first. Do not repeat completed work. Follow up on work in progress. If the outcome is unclear and repeating an action could have side effects, ask the user before acting.";

impl InterjectEntry {
    fn recovering(&self) -> bool {
        self.restored_feishu == Some(RestoredFeishu::Interrupted)
    }

    fn message(&self) -> Cow<'_, str> {
        if self.recovering() {
            Cow::Owned(format!("{}\n{RECOVERY_WARNING}", self.text))
        } else {
            Cow::Borrowed(&self.text)
        }
    }

    fn answer_owner(&self) -> Option<&AnswerClaim> {
        self.answer
            .as_ref()
            .filter(|claim| claim.owner.strong_count() != 0)
    }

    fn claimed(&self) -> bool {
        self.in_flight || self.answer_owner().is_some()
    }

    fn tag(&self) -> Option<&str> {
        notice_tag(&self.sender)
    }

    fn eligible(&self, stop: bool) -> bool {
        !self.claimed() && !(stop && self.sender.is_notice())
    }

    fn visible(&self) -> bool {
        !self.claimed() && !self.sender.is_notice()
    }

    fn editable_plain(&self) -> bool {
        self.editable() && self.attachments.is_empty()
    }

    fn editable(&self) -> bool {
        !self.claimed()
            && self.feishu_owner.is_none()
            && self.reply.is_none()
            && matches!(self.sender, Sender::Human { .. })
    }

    fn clear_delivered_metadata(&mut self) {
        self.attachments.clear();
        if let Some(reply) = &mut self.reply {
            reply.annotations.clear();
        }
    }

    fn interjection(&self) -> Interjection {
        Interjection {
            non_human: !matches!(self.sender, Sender::Human { .. }),
            note_id: self
                .reply
                .as_ref()
                .and_then(InterjectReply::canonical_note_id)
                .map(str::to_owned),
            in_reply_to: self
                .reply
                .as_ref()
                .and_then(InterjectReply::legacy_in_reply_to)
                .map(str::to_owned),
            message: self.message().into_owned(),
            annotations: self
                .reply
                .as_ref()
                .map(|reply| reply.annotations.clone())
                .unwrap_or_default(),
            attachments: self.attachments.clone(),
        }
    }
}

/// Exact batch removed from the queue for one hook delivery. Keeping the original entries lets a
/// failed socket write restore text and attachments without collapsing append boundaries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterjectDelivery {
    entries: Arc<Vec<InterjectEntry>>,
    excluded_notice: Option<String>,
    pub text: String,
    pub attachments: Vec<FileAttachment>,
}

impl InterjectDelivery {
    fn from_entries(entries: Vec<InterjectEntry>) -> Self {
        let text = join_text(&entries);
        let attachments = entries
            .iter()
            .flat_map(|entry| entry.attachments.clone())
            .collect();
        Self {
            entries: Arc::new(entries),
            excluded_notice: None,
            text,
            attachments,
        }
    }

    // Keep the batch identity stable until requeue_front validates its writer.
    pub(crate) fn exclude_notice(&mut self, tag: &str) -> bool {
        if self.entries.iter().any(|item| item.tag() == Some(tag)) {
            self.excluded_notice = Some(tag.to_owned());
            return true;
        }
        false
    }

    pub(crate) fn read_receipts(&self, channels: Vec<String>) -> ReadReceipts {
        ReadReceipts::for_batch(channels, self.entries.iter())
    }

    pub(crate) fn has_numbered_feishu(&self) -> bool {
        self.entries.iter().any(|item| item.feishu_owner.is_some())
    }

    pub fn operation_ids(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|entry| !entry.id.is_empty())
            .map(|entry| entry.id.clone())
            .collect()
    }

    pub fn interjections(&self) -> Vec<Interjection> {
        self.entries
            .iter()
            .map(InterjectEntry::interjection)
            .collect()
    }
}

/// Bind a numbered read to the bot and sender pairs in the consumed batch.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ReadReceipts {
    pub channels: Vec<String>,
    pub feishu_owners: HashSet<String>,
    pub unscoped_feishu: bool,
}

impl ReadReceipts {
    fn for_batch<'a>(
        channels: Vec<String>,
        entries: impl Iterator<Item = &'a InterjectEntry>,
    ) -> Self {
        let mut receipts = Self {
            channels,
            ..Self::default()
        };
        for entry in entries {
            receipts.unscoped_feishu |= entry.unscoped_feishu;
            if let Some(owner) = &entry.feishu_owner {
                receipts.feishu_owners.insert(owner.clone());
            }
        }
        receipts
    }
}

/// Capture the sender-bound subset under the same reservation as the answer text.
#[derive(Default)]
pub(crate) struct AnswerSnapshot {
    pub entries: Vec<(String, Interjection)>,
    pub numbered_ids: Vec<String>,
    pub blocked_ids: HashSet<String>,
}

/// The queue retains the complete original until the socket accepts the prefix.
pub(crate) struct SplitCommit {
    id: String,
    remainder: Option<String>,
}

impl SplitCommit {
    pub(crate) fn has_remainder(&self) -> bool {
        self.remainder.is_some()
    }
}

pub enum PollOutcome {
    None,
    Message {
        delivery: InterjectDelivery,
        receipt_channels: Vec<String>,
    },
}

// Before the IPC write the caller owns its reservation. A numbered hook
// checkpoint must survive cancellation of that caller: another session can
// still save the entire queue while the daemon is shutting down.
#[derive(Clone)]
enum WriteStage {
    Hook,
    WritingHook(Arc<Vec<InterjectEntry>>),
    Idle,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    DispatchedIdle,
}

#[derive(Clone)]
struct HookWrite {
    entries: Weak<Vec<InterjectEntry>>,
    receipt_channels: Vec<String>,
    stage: WriteStage,
    // A terminal closed during a mixed write. Only numbered text can survive a failure.
    numbered_only: bool,
}

impl HookWrite {
    fn idle(&self) -> bool {
        matches!(self.stage, WriteStage::Idle | WriteStage::DispatchedIdle)
    }

    #[cfg(target_os = "macos")]
    fn blocks_idle(&self) -> bool {
        self.entries
            .upgrade()
            .is_some_and(|items| self.idle() || items.iter().any(|item| !item.sender.is_notice()))
    }
}

#[derive(Clone, Default)]
struct Entry {
    writes: Vec<HookWrite>,
    entries: Vec<InterjectEntry>,
    // Older files registered receipts per session instead of per sender.
    receipt_channels: Vec<String>,
}

impl Entry {
    fn is_empty(&self) -> bool {
        self.entries.is_empty() && !self.writes.iter().any(|w| w.entries.strong_count() != 0)
    }

    fn track(
        &mut self,
        entries: Vec<InterjectEntry>,
        channels: &[String],
        idle: bool,
    ) -> InterjectDelivery {
        self.writes.retain(|w| w.entries.strong_count() != 0);
        let delivery = InterjectDelivery::from_entries(entries);
        self.writes.push(HookWrite {
            entries: Arc::downgrade(&delivery.entries),
            receipt_channels: channels.to_vec(),
            stage: if idle {
                WriteStage::Idle
            } else {
                WriteStage::Hook
            },
            numbered_only: false,
        });
        delivery
    }

    fn numbered_in_flight(&self) -> bool {
        self.entries
            .iter()
            .any(|item| item.feishu_owner.is_some() && item.claimed())
            || self.writes.iter().any(|write| {
                write.entries.upgrade().is_some_and(|items| {
                    write.idle() || items.iter().any(|item| item.feishu_owner.is_some())
                })
            })
    }

    fn pending_for(&self, scope: QueueScope) -> usize {
        self.entries
            .iter()
            .filter(|item| item.visible() && scope.includes(item))
            .count()
    }

    fn retain_uneditable(&mut self, mode: QueueMode) {
        self.entries.retain(|entry| match mode {
            QueueMode::ReplaceOrdinary => !entry.editable(),
            QueueMode::ReplacePlainOrdinary => !entry.editable_plain(),
            QueueMode::Append => unreachable!(),
        });
        if !self.has_messages() {
            self.receipt_channels.clear();
        }
    }

    fn has_messages(&self) -> bool {
        self.entries.iter().any(|item| !item.sender.is_notice())
    }

    fn take(
        &mut self,
        mut eligible: impl FnMut(&InterjectEntry) -> bool,
    ) -> (Vec<InterjectEntry>, Vec<String>) {
        let taken: Vec<_> = self
            .entries
            .extract_if(.., |entry| eligible(entry))
            .collect();
        let mut channels = Vec::new();
        for entry in &taken {
            if let Sender::Human {
                receipt_channel: Some(channel),
                ..
            } = &entry.sender
            {
                if !channels.contains(channel) {
                    channels.push(channel.clone());
                }
            }
        }

        // Old snapshots have one channel list per session. Never consume a
        // numbered receipt on behalf of a different Agent with the same SID.
        if !taken.is_empty()
            && self
                .entries
                .iter()
                .all(|item| item.feishu_owner.is_some() || item.sender.is_notice())
        {
            let numbered = self.entries.iter().any(|item| item.feishu_owner.is_some());
            for channel in self
                .receipt_channels
                .extract_if(.., |channel| !numbered || channel != "feishu")
            {
                if !channels.contains(&channel) {
                    channels.push(channel);
                }
            }
        }
        (taken, channels)
    }

    fn restore(&mut self, mut restored: Vec<InterjectEntry>, receipt_channels: Vec<String>) {
        restored.append(&mut self.entries);
        restored.sort_by_key(|item| item.position);
        self.entries = restored;
        for channel in receipt_channels {
            if !self.entries.iter().any(|item| matches!(&item.sender, Sender::Human { receipt_channel: Some(c), .. } if c == &channel))
                && !self.receipt_channels.contains(&channel) {
                self.receipt_channels.push(channel);
            }
        }
    }
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}

#[derive(Default, Serialize, Deserialize)]
struct Persisted {
    #[serde(default, skip_serializing_if = "is_zero")]
    next_revision: u64,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    revisions: HashMap<String, u64>,
    /// Kept as a string array for backward compatibility with existing `interject.json` files.
    #[serde(default)]
    sessions: HashMap<String, Vec<String>>,
    /// Attachment arrays aligned by entry index with `sessions`. Missing in legacy files.
    #[serde(default)]
    attachments: HashMap<String, Vec<Vec<FileAttachment>>>,
    #[serde(default)]
    ids: HashMap<String, Vec<String>>,
    #[serde(default)]
    senders: HashMap<String, Vec<Sender>>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    // A null value marks Feishu input without a numbered sender binding.
    // An absent key must not inherit the channel of a different pending entry.
    feishu_owners: HashMap<String, Option<String>>,
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    uncertain_feishu: HashSet<String>,
    // Only a checkpointed handoff may be matched to a saved terminal answer.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    answer_requests: HashMap<String, String>,
    #[serde(default)]
    replies: HashMap<String, Vec<Option<InterjectReply>>>,
    /// session → 待「已阅读」回执的来源渠道。老文件无此字段 → 默认空（向后兼容，不动 `sessions` 格式）。
    #[serde(default)]
    receipt_channels: HashMap<String, Vec<String>>,
}

#[derive(Default)]
struct Queues {
    last_position: u64,
    next_revision: u64,
    sessions: HashMap<String, Entry>,
    // Keep revisions after draining a queue so refills cannot revive stale drafts.
    revisions: HashMap<String, u64>,
    // Exact publication timestamps for hook-queued operations, bounded in memory.
    enqueued_at: HashMap<String, u64>,
    enqueued_order: std::collections::VecDeque<String>,
}

impl Queues {
    fn revision(&self, sid: &str) -> u64 {
        self.revisions.get(sid).copied().unwrap_or_default()
    }

    fn bump(&mut self, sid: &str) {
        self.next_revision += 1;
        self.revisions.insert(sid.to_owned(), self.next_revision);
    }

    fn record_enqueued_at(&mut self, op_id: &str, at: u64) {
        if op_id.is_empty() {
            return;
        }
        if self.enqueued_at.insert(op_id.to_owned(), at).is_none() {
            self.enqueued_order.push_back(op_id.to_owned());
        }
        if self.enqueued_order.len() > 128 {
            if let Some(oldest) = self.enqueued_order.pop_front() {
                self.enqueued_at.remove(&oldest);
            }
        }
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug)]
pub(crate) enum EnqueueError {
    QueueChanged,
    Io(anyhow::Error),
}

/// daemon 内唯一的插话队列（线程安全）。
pub struct InterjectStore {
    inner: Mutex<Queues>,
    path: PathBuf,
    // The IDs on disk can outlive a failed cleanup. Keep their terminal
    // answers available until an atomic queue write retires the references.
    persist_lock: Mutex<HashMap<String, String>>,
    // An unreadable snapshot is never proof of an empty queue. Keep the file
    // and its recovery evidence intact until the next successful startup.
    recovery_failed: bool,
}

/// A cancelled preflight releases the exact prefix. After checkpointing, a
/// cancelled write may have reached Codex and must never replay automatically.
#[cfg(target_os = "macos")]
pub(crate) struct IdleReservation<'a> {
    store: &'a InterjectStore,
    sid: String,
    delivery: InterjectDelivery,
}

#[cfg(target_os = "macos")]
impl IdleReservation<'_> {
    pub(crate) fn batch(&self) -> Option<&InterjectDelivery> {
        (!self.delivery.entries.is_empty()).then_some(&self.delivery)
    }

    fn writer(&self, entry: &Entry) -> Option<usize> {
        let key = Arc::downgrade(&self.delivery.entries);
        entry
            .writes
            .iter()
            .position(|w| w.idle() && w.entries.ptr_eq(&key))
    }

    fn mark_dispatch(&self, entry: &mut Entry) -> anyhow::Result<()> {
        let index = self
            .writer(entry)
            .ok_or_else(|| anyhow::anyhow!("idle reservation expired"))?;
        anyhow::ensure!(
            matches!(entry.writes[index].stage, WriteStage::Idle)
                && !entry.has_messages()
                && !entry
                    .writes
                    .iter()
                    .enumerate()
                    .any(|(i, w)| i != index && w.blocks_idle()),
            "idle queue changed"
        );
        entry.writes[index].stage = WriteStage::DispatchedIdle;
        Ok(())
    }

    pub(crate) fn checkpoint(&self) -> anyhow::Result<()> {
        if self.batch().is_none() {
            // Validate even an empty prefix. No queue file needs changing.
            let mut map = self.store.inner.lock().unwrap();
            let entry = map
                .sessions
                .get_mut(&self.sid)
                .ok_or_else(|| anyhow::anyhow!("idle session ended"))?;
            return self.mark_dispatch(entry);
        }
        self.store
            .remove_durably(&self.sid, |entry| {
                self.mark_dispatch(entry)?;
                Ok(Some(()))
            })?
            .ok_or_else(|| anyhow::anyhow!("idle session ended"))
    }

    fn put_back(&self, map: &mut Queues, rejected: bool) -> Option<bool> {
        let entry = map.sessions.get_mut(&self.sid)?;
        let index = self.writer(entry)?;
        let checkpointed = matches!(entry.writes[index].stage, WriteStage::DispatchedIdle);
        if checkpointed && !rejected {
            return None;
        }
        let write = entry.writes.remove(index);
        if self.batch().is_some() {
            entry.restore(
                self.delivery.entries.as_ref().clone(),
                write.receipt_channels,
            );
            map.bump(&self.sid);
        } else if entry.is_empty() {
            map.sessions.remove(&self.sid);
        }
        Some(checkpointed)
    }

    /// A conclusive rejection can restore a checkpointed prefix. If saving
    /// fails, leave it available in memory and surface the durability failure.
    pub(crate) fn restore(self) -> anyhow::Result<()> {
        if self.batch().is_none() {
            return Ok(());
        }
        let mut durable = self.store.persist_lock.lock().unwrap();
        let mut map = self.store.inner.lock().unwrap();
        if self
            .put_back(&mut map, true)
            .ok_or_else(|| anyhow::anyhow!("idle reservation expired"))?
        {
            self.store.write_snapshot(
                &self.store.path,
                InterjectStore::snapshot_for_disk(&map),
                &mut durable,
            )?;
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
impl Drop for IdleReservation<'_> {
    fn drop(&mut self) {
        let _ = self.put_back(&mut self.store.inner.lock().unwrap(), false);
    }
}

/// 条目拼接分隔（多条按空行合成一条消息一次性送达，D2）。
const JOIN_SEP: &str = "\n\n";

fn join_text<'a>(entries: impl IntoIterator<Item = &'a InterjectEntry>) -> String {
    entries
        .into_iter()
        .map(InterjectEntry::message)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(JOIN_SEP)
}

pub(crate) fn reply_quote(text: &str) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(200).collect();
    let mut quote = annotations::fold_whitespace(&head);
    if chars.next().is_some() {
        quote.push('…');
    }
    quote
}

fn legacy_id(session_id: &str, index: usize, text: &str, attachments: &[FileAttachment]) -> String {
    // An old file can still be on disk when a saved answer first refers to one of its entries.
    let key = serde_json::to_vec(&(session_id, index, text, attachments))
        .expect("serializing a legacy interjection identity");
    format!("legacy-{:x}", Sha256::digest(key))
}

fn normalize_attachments(attachments: Vec<FileAttachment>) -> Vec<FileAttachment> {
    let mut seen = std::collections::HashSet::new();
    attachments
        .into_iter()
        .filter(|attachment| {
            !attachment.path.trim().is_empty() && seen.insert(attachment.path.clone())
        })
        .collect()
}

impl InterjectStore {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::at(PathBuf::new())
    }

    fn at(path: PathBuf) -> Self {
        Self {
            inner: Mutex::default(),
            path,
            persist_lock: Mutex::default(),
            recovery_failed: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn load_from(path: &Path) -> Self {
        Self::load_reconciled(path, |_| Ok(Vec::new()))
    }

    /// Reconcile only interrupted answers, before any hook or command can see
    /// the queue. A saved decision without a successful result is insufficient.
    pub(crate) fn load_reconciled(
        path: &Path,
        completed_ids: impl Fn(&str) -> anyhow::Result<Vec<String>>,
    ) -> Self {
        Self::restore(path, completed_ids).unwrap_or_else(|_| {
            eprintln!("askhuman: cannot restore interjections, preserving the queue until restart");
            Self {
                recovery_failed: true,
                ..Self::at(path.to_owned())
            }
        })
    }

    pub(crate) fn recovery_available(&self) -> bool {
        !self.recovery_failed
    }

    fn restore(
        path: &Path,
        completed_ids: impl Fn(&str) -> anyhow::Result<Vec<String>>,
    ) -> anyhow::Result<Self> {
        let store = Self::at(path.to_owned());
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(store),
            Err(error) => return Err(error.into()),
        };
        let parsed: Persisted = serde_json::from_slice(&bytes)?;
        store
            .persist_lock
            .lock()
            .unwrap()
            .clone_from(&parsed.answer_requests);
        let mut consumed = HashSet::new();
        for request in parsed.answer_requests.values().collect::<HashSet<_>>() {
            for id in completed_ids(request)? {
                if parsed.answer_requests.get(&id) == Some(request) {
                    consumed.insert(id);
                }
            }
        }
        let mut map = store.inner.lock().unwrap();
        let mut numbered = HashSet::new();
        let next_revision = parsed
            .next_revision
            .max(parsed.revisions.values().copied().max().unwrap_or_default())
            .max(u64::from(!parsed.sessions.is_empty()));
        map.next_revision = next_revision;
        for (sid, texts) in parsed.sessions {
            map.last_position = map.last_position.max(texts.len() as u64);
            let attachment_groups = parsed.attachments.get(&sid).cloned().unwrap_or_default();
            let ids = parsed.ids.get(&sid).map(Vec::as_slice).unwrap_or_default();
            let replies = parsed
                .replies
                .get(&sid)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let mut entries: Vec<InterjectEntry> = texts
                .into_iter()
                .enumerate()
                .filter_map(|(index, text)| {
                    // A persisted chunk can start with whitespace from the split boundary.
                    let attachments = normalize_attachments(
                        attachment_groups.get(index).cloned().unwrap_or_default(),
                    );
                    let reply = replies.get(index).cloned().flatten();
                    (!text.is_empty() || !attachments.is_empty() || reply.is_some()).then(|| {
                        let id = ids
                            .get(index)
                            .cloned()
                            .unwrap_or_else(|| legacy_id(&sid, index, &text, &attachments));
                        let binding = parsed.feishu_owners.get(&id);
                        let feishu_owner = binding.cloned().flatten();
                        let restored_feishu = feishu_owner.as_ref().map(|_| {
                            if parsed.uncertain_feishu.contains(&id) {
                                RestoredFeishu::Interrupted
                            } else {
                                RestoredFeishu::Unread
                            }
                        });

                        let mut sender = parsed.senders.get(&sid)
                            .and_then(|items| items.get(index))
                            .cloned()
                            .unwrap_or_else(|| Sender::human("legacy"));
                        // Legacy numbered input used a session-level Feishu channel.
                        if let Sender::Human { receipt_channel, .. } = &mut sender {
                            if binding.is_some() {
                                *receipt_channel = Some("feishu".into());
                            }
                        }
                        let unscoped_feishu = feishu_owner.is_none() && matches!(&sender, Sender::Human { receipt_channel: Some(channel), .. } if channel == "feishu");
                        InterjectEntry {
                            id,
                            position: index as u64,
                            sender,
                            answer: None,
                            feishu_owner,
                            restored_feishu,
                            unscoped_feishu,
                            in_flight: false,
                            text,
                            attachments,
                            reply,
                        }
                    })
                })
                .collect();

            for item in &entries {
                if let Some(owner) = &item.feishu_owner {
                    anyhow::ensure!(
                        !sid.trim().is_empty()
                            && !owner.trim().is_empty()
                            && !item.id.is_empty()
                            && numbered.insert(item.id.clone())
                            && matches!(item.sender, Sender::Human { .. })
                            && !item.text.trim().is_empty()
                            && item.reply.is_none()
                            && item.attachments.is_empty(),
                        "ambiguous numbered interjection"
                    );
                } else {
                    anyhow::ensure!(
                        !matches!(&item.sender, Sender::Human { surface, .. } if surface == "feishu-numbered"),
                        "missing numbered sender"
                    );
                }
            }
            // Rebuild tagged pointers only from the daemon's live requests.
            let before = entries.len();
            entries.retain(|entry| !consumed.contains(&entry.id) && entry.tag().is_none());
            if !sid.is_empty() && !entries.is_empty() {
                let mut receipt_channels: Vec<String> = parsed
                    .receipt_channels
                    .get(&sid)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|c| !c.trim().is_empty())
                    .collect();
                if ids.iter().any(|id| parsed.feishu_owners.contains_key(id)) {
                    // Per-message sender data now carries these legacy Feishu receipts.
                    receipt_channels.retain(|channel| channel != "feishu");
                }
                if entries.len() < before
                    && entries
                        .iter()
                        .all(|item| item.feishu_owner.is_some() || item.sender.is_notice())
                {
                    receipt_channels.clear();
                }
                let revision = parsed.revisions.get(&sid).copied().unwrap_or(next_revision);
                map.revisions.insert(sid.clone(), revision);
                map.sessions.insert(
                    sid,
                    Entry {
                        entries,
                        receipt_channels,
                        ..Entry::default()
                    },
                );
            }
        }

        anyhow::ensure!(
            parsed
                .feishu_owners
                .iter()
                .all(|(id, owner)| owner.is_none() || numbered.contains(id))
                && parsed.uncertain_feishu.is_subset(&numbered),
            "unresolved numbered interjection"
        );
        drop(map);
        if !consumed.is_empty() {
            store.persist();
        }
        Ok(store)
    }

    pub(crate) fn checkpointed_requests(&self) -> HashSet<String> {
        self.persist_lock
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect()
    }

    /// Persist queue changes atomically without blocking hook lookups on file I/O.
    pub fn persist(&self) {
        if let Err(error) = self.persist_to(&self.path) {
            eprintln!("askhuman: cannot persist interjections: {error}");
        }
    }

    fn persist_to(&self, path: &Path) -> anyhow::Result<()> {
        // A slower write must never overwrite a newer snapshot.
        let mut durable = self.persist_lock.lock().unwrap();
        let data = {
            let map = self.inner.lock().unwrap();
            Self::snapshot_for_disk(&map)
        };
        self.write_snapshot(path, data, &mut durable)
    }

    fn snapshot_for_disk(queues: &Queues) -> Persisted {
        let mut data = Persisted {
            next_revision: queues.next_revision,
            ..Persisted::default()
        };
        for (sid, entry) in &queues.sessions {
            // A concurrent save must not drop ordinary companions of numbered
            // input while a hook is writing. An idle reservation also stays
            // recoverable until the command reaches its dispatch checkpoint.
            let hooks: Vec<_> = entry
                .writes
                .iter()
                .filter(|w| !matches!(w.stage, WriteStage::DispatchedIdle))
                .filter_map(|w| Some((w, w.entries.upgrade()?)))
                .filter(|(_, items)| items.iter().any(|item| item.feishu_owner.is_some()))
                .collect();
            let mut channels = entry.receipt_channels.clone();
            for (write, batch) in &hooks {
                for channel in &write.receipt_channels {
                    if !batch.iter().any(|item| matches!(&item.sender, Sender::Human {receipt_channel:Some(c),..} if c == channel))
                        && !channels.contains(channel) {
                        channels.push(channel.clone());
                    }
                }
            }
            let mut items = Vec::new();
            for (item, hook_checkpoint) in hooks
                .iter()
                .flat_map(|(write, batch)| {
                    batch
                        .iter()
                        .filter(move |item| !write.numbered_only || item.feishu_owner.is_some())
                        .map(move |item| (item, matches!(write.stage, WriteStage::WritingHook(_))))
                })
                .chain(entry.entries.iter().map(|item| (item, false)))
            {
                let request = item.answer_owner().and_then(|claim| claim.request.as_ref());
                let handing_off = hook_checkpoint || request.is_some();
                if handing_off && item.recovering() {
                    // Spend the one warned recovery before the next handoff.
                    continue;
                }
                if item.feishu_owner.is_some() || item.unscoped_feishu {
                    data.feishu_owners
                        .insert(item.id.clone(), item.feishu_owner.clone());
                }
                if let Some(request) = request {
                    data.answer_requests
                        .insert(item.id.clone(), request.clone());
                }
                if item.recovering() || (handing_off && item.feishu_owner.is_some()) {
                    data.uncertain_feishu.insert(item.id.clone());
                }
                items.push(item);
            }
            if items.is_empty() {
                continue;
            }

            items.sort_by_key(|item| item.position);
            // The earlier numbered queue reader expects this receipt on the
            // session. On reload the per-entry sender remains authoritative.
            if items.iter().any(|item| item.feishu_owner.is_some())
                && !channels.iter().any(|channel| channel == "feishu")
            {
                channels.push("feishu".into());
            }
            data.revisions.insert(sid.clone(), queues.revision(sid));
            data.senders.insert(
                sid.clone(),
                items.iter().map(|item| item.sender.clone()).collect(),
            );
            data.sessions
                .insert(sid.clone(), items.iter().map(|e| e.text.clone()).collect());
            data.ids
                .insert(sid.clone(), items.iter().map(|e| e.id.clone()).collect());
            if items.iter().any(|e| !e.attachments.is_empty()) {
                data.attachments.insert(
                    sid.clone(),
                    items.iter().map(|e| e.attachments.clone()).collect(),
                );
            }
            if items.iter().any(|e| e.reply.is_some()) {
                data.replies
                    .insert(sid.clone(), items.iter().map(|e| e.reply.clone()).collect());
            }
            if !channels.is_empty() {
                data.receipt_channels.insert(sid.clone(), channels);
            }
        }
        data
    }

    fn write_snapshot(
        &self,
        path: &Path,
        mut data: Persisted,
        durable: &mut HashMap<String, String>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.recovery_available(),
            "interjection recovery unavailable"
        );
        // Resolving one answer must not discard other interrupted associations.
        if !durable.is_empty() {
            for id in data.ids.values().flatten() {
                if let Some(request) = durable.get(id) {
                    data.answer_requests
                        .entry(id.clone())
                        .or_insert_with(|| request.clone());
                }
            }
        }

        if cfg!(test) && path.as_os_str().is_empty() {
            *durable = data.answer_requests;
            return Ok(());
        }
        let json = serde_json::to_string_pretty(&data)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension(format!("json.tmp-{}", uuid::Uuid::new_v4()));
        std::fs::write(&tmp, json.as_bytes())?;
        std::fs::rename(&tmp, path)?;
        *durable = data.answer_requests;
        Ok(())
    }

    /// A failed checkpoint must leave both the draft and any replaced messages intact.
    pub(crate) fn enqueue(&self, request: &MessageRequest) -> Result<usize, EnqueueError> {
        let sid = &request.session_id;
        if let Some(tag) = notice_tag(&request.sender) {
            return Ok(self.upsert_tagged_notice(sid, tag, &request.text));
        }
        let mut durable = self.persist_lock.lock().unwrap();
        let mut map = self.inner.lock().unwrap();
        self.enqueue_locked(&mut map, Some(&mut durable), request, None)
    }

    fn enqueue_locked(
        &self,
        map: &mut Queues,
        durable: Option<&mut HashMap<String, String>>,
        request: &MessageRequest,
        owner: Option<&str>,
    ) -> Result<usize, EnqueueError> {
        let sid = &request.session_id;
        let scope = QueueScope::from(request.kind);
        // Numbered ownership is indexed by operation ID on disk. A replay
        // cannot bind that ID to a different session, even after renumbering.
        if owner.is_some()
            && map.sessions.iter().any(|(other, entry)| {
                other != sid
                    && (entry
                        .entries
                        .iter()
                        .any(|item| item.id == request.operation_id)
                        || entry
                            .writes
                            .iter()
                            .filter_map(|write| write.entries.upgrade())
                            .any(|batch| batch.iter().any(|item| item.id == request.operation_id)))
            })
        {
            return Err(EnqueueError::Io(anyhow::anyhow!(
                "conflicting numbered session"
            )));
        }
        let attachments = normalize_attachments(request.attachments.clone());
        let text = request.attributed_text().trim().to_owned();
        if let Some(e) = map.sessions.get(sid) {
            let in_transit: Vec<_> = e
                .writes
                .iter()
                .filter_map(|w| w.entries.upgrade())
                .collect();
            if let Some(existing) = e
                .entries
                .iter()
                .chain(in_transit.iter().flat_map(|batch| batch.iter()))
                .find(|entry| entry.id == request.operation_id)
            {
                if !(existing.text == text
                    && existing.sender == request.sender
                    && existing.feishu_owner.as_deref() == owner
                    && existing.attachments == attachments
                    && existing.reply == request.reply_context)
                {
                    return Err(EnqueueError::Io(anyhow::anyhow!(
                        "conflicting interjection"
                    )));
                }
                return Ok(e.pending_for(scope));
            }
        }
        if request
            .expected_queue_revision
            .is_some_and(|rev| rev != map.revision(sid))
        {
            return Err(EnqueueError::QueueChanged);
        }
        let old = map.sessions.get(sid).cloned();
        let e = map.sessions.entry(sid.clone()).or_default();
        if request.queue_mode != QueueMode::Append {
            e.retain_uneditable(request.queue_mode);
        }
        let published_at = now_ms();
        if !text.is_empty() || !attachments.is_empty() || request.reply_context.is_some() {
            map.last_position += 1;
            e.entries.push(InterjectEntry {
                id: request.operation_id.clone(),
                position: map.last_position,
                text,
                attachments,
                reply: request.reply_context.clone(),
                sender: request.sender.clone(),
                answer: None,
                feishu_owner: owner.map(str::to_owned),
                restored_feishu: None,
                unscoped_feishu: owner.is_none() && matches!(&request.sender, Sender::Human { receipt_channel: Some(ch), .. } if ch == "feishu"),
                in_flight: false,
            });
        }
        let count = e.pending_for(scope);
        if e.is_empty() {
            map.sessions.remove(sid);
        }
        let previous_revision = map.revisions.get(sid).copied();
        if !request.sender.is_notice() {
            map.bump(sid);
        }
        if let Some(durable) = durable {
            if let Err(error) =
                self.write_snapshot(&self.path, Self::snapshot_for_disk(map), durable)
            {
                if let Some(previous) = old {
                    map.sessions.insert(sid.clone(), previous);
                } else {
                    map.sessions.remove(sid);
                }
                if !request.sender.is_notice() {
                    map.next_revision -= 1;
                    if let Some(revision) = previous_revision {
                        map.revisions.insert(sid.clone(), revision);
                    } else {
                        map.revisions.remove(sid);
                    }
                }
                return Err(EnqueueError::Io(error));
            }
        }
        if !request.sender.is_notice() {
            map.record_enqueued_at(&request.operation_id, published_at);
        }
        Ok(count)
    }

    pub(crate) fn take_enqueued_at(&self, operation_id: &str) -> Option<u64> {
        let mut map = self.inner.lock().unwrap();
        let at = map.enqueued_at.remove(operation_id)?;
        map.enqueued_order.retain(|id| id != operation_id);
        Some(at)
    }

    /// Only update a pending hook message. A delivered pointer must not be sent again on cleanup.
    pub(crate) fn update_tagged_notice(&self, sid: &str, tag: &str, text: &str) -> bool {
        let mut map = self.inner.lock().unwrap();
        if let Some(item) = map
            .sessions
            .get_mut(sid)
            .into_iter()
            .flat_map(|q| &mut q.entries)
            .find(|e| !e.in_flight && e.tag() == Some(tag))
        {
            text.clone_into(&mut item.text);
            return true;
        }
        false
    }

    pub(crate) fn has_tagged_notice(&self, sid: &str, tag: &str) -> bool {
        self.inner
            .lock()
            .unwrap()
            .sessions
            .get(sid)
            .is_some_and(|q| {
                q.entries
                    .iter()
                    .any(|e| !e.in_flight && e.tag() == Some(tag))
            })
    }

    pub(crate) fn upsert_tagged_notice(&self, sid: &str, tag: &str, text: &str) -> usize {
        let mut map = self.inner.lock().unwrap();
        map.last_position += 1;
        let position = map.last_position;
        let q = map.sessions.entry(sid.into()).or_default();
        if let Some(item) = q
            .entries
            .iter_mut()
            .find(|e| !e.in_flight && e.tag() == Some(tag))
        {
            text.clone_into(&mut item.text);
        } else {
            q.entries.push(InterjectEntry {
                id: uuid::Uuid::new_v4().to_string(),
                position,
                sender: Sender::SystemNotice {
                    code: format!("tagged/{tag}"),
                },
                in_flight: false,
                answer: None,
                feishu_owner: None,
                restored_feishu: None,
                unscoped_feishu: false,
                text: text.into(),
                attachments: Vec::new(),
                reply: None,
            });
        }
        q.pending_for(QueueScope::Codex)
    }

    pub(crate) fn remove_tagged_notice(&self, sid: &str, tag: &str) -> bool {
        let mut map = self.inner.lock().unwrap();
        let Some(q) = map.sessions.get_mut(sid) else {
            return false;
        };
        let before = q.entries.len();
        q.entries.retain(|e| e.in_flight || e.tag() != Some(tag));
        let changed = q.entries.len() != before;
        if q.is_empty() {
            map.sessions.remove(sid);
        }
        changed
    }

    #[cfg(test)]
    pub fn submit(&self, sid: &str, text: &str, files: Vec<FileAttachment>) {
        let mut req = MessageRequest::new(
            super::AgentKind::Claude,
            sid,
            Sender::human("test"),
            text,
            files,
        );
        req.queue_mode = QueueMode::ReplaceOrdinary;
        self.enqueue(&req).unwrap();
    }

    #[cfg(test)]
    pub fn append(
        &self,
        sid: &str,
        text: &str,
        files: Vec<FileAttachment>,
        channel: Option<&str>,
    ) -> usize {
        let sender = Sender::Human {
            surface: "test".into(),
            receipt_channel: channel.map(str::to_owned),
        };
        self.enqueue(&MessageRequest::new(
            super::AgentKind::Claude,
            sid,
            sender,
            text,
            files,
        ))
        .unwrap()
    }

    #[cfg(test)]
    pub fn clear(&self, session_id: &str) -> bool {
        self.clear_for(session_id, QueueScope::Ordinary).unwrap()
    }

    pub(crate) fn clear_for(&self, session_id: &str, scope: QueueScope) -> anyhow::Result<bool> {
        self.clear_matching(session_id, |item| scope.includes(item))
    }

    pub(crate) fn clear_im(
        &self,
        session_id: &str,
        scope: QueueScope,
        feishu_owner: Option<&str>,
    ) -> anyhow::Result<bool> {
        self.clear_matching(session_id, |item| scope.includes_im(item, feishu_owner))
    }

    fn clear_matching(
        &self,
        session_id: &str,
        include: impl Fn(&InterjectEntry) -> bool,
    ) -> anyhow::Result<bool> {
        self.remove_durably(session_id, |entry| {
            let before = entry.entries.len();
            entry
                .entries
                .retain(|item| !item.visible() || !include(item));
            if entry.entries.len() == before {
                return Ok(None);
            }
            if !entry.has_messages() {
                entry.receipt_channels.clear();
            }
            Ok(Some(()))
        })
        .map(|result| result.is_some())
    }

    /// Read text, count and files under the same lock. A hook can poll during composition.
    #[cfg(test)]
    pub fn view(&self, sid: &str, editable: bool) -> (String, usize, Vec<FileAttachment>) {
        let (text, count, files, _) = self.view_with_revision(sid, editable);
        (text, count, files)
    }

    #[cfg(test)]
    pub fn view_with_revision(
        &self,
        sid: &str,
        editable: bool,
    ) -> (String, usize, Vec<FileAttachment>, u64) {
        self.view_with_revision_for(sid, QueueScope::Ordinary, editable)
    }

    pub(crate) fn view_with_revision_for(
        &self,
        sid: &str,
        scope: QueueScope,
        editable: bool,
    ) -> (String, usize, Vec<FileAttachment>, u64) {
        self.view_matching(sid, |item| {
            if editable {
                item.editable()
            } else {
                item.visible() && scope.includes(item)
            }
        })
    }

    pub(crate) fn view_im(
        &self,
        sid: &str,
        scope: QueueScope,
        feishu_owner: Option<&str>,
    ) -> (String, usize, Vec<FileAttachment>) {
        let (text, count, files, _) = self.view_matching(sid, |item| {
            item.visible() && scope.includes_im(item, feishu_owner)
        });
        (text, count, files)
    }

    fn view_matching(
        &self,
        sid: &str,
        include: impl Fn(&InterjectEntry) -> bool,
    ) -> (String, usize, Vec<FileAttachment>, u64) {
        let map = self.inner.lock().unwrap();
        let revision = map.revision(sid);
        let Some(entry) = map.sessions.get(sid) else {
            return (String::new(), 0, Vec::new(), revision);
        };
        let items = entry.entries.iter().filter(|item| include(item));
        let text = join_text(items.clone());
        let count = items.clone().count();
        let files = items
            .flat_map(|item| item.attachments.iter().cloned())
            .collect();
        (text, count, files, revision)
    }

    pub fn editable_plain_count(&self, sid: &str) -> usize {
        self.inner.lock().unwrap().sessions.get(sid).map_or(0, |e| {
            e.entries
                .iter()
                .filter(|item| item.editable_plain())
                .count()
        })
    }

    #[cfg(test)]
    pub fn view_plain_editable(&self, sid: &str) -> (String, usize, u64) {
        let map = self.inner.lock().unwrap();
        let items = map
            .sessions
            .get(sid)
            .into_iter()
            .flat_map(|e| &e.entries)
            .filter(|item| item.editable_plain());
        (join_text(items.clone()), items.count(), map.revision(sid))
    }

    /// Read text, visible pending count, plain-editable count, and revision under one lock.
    #[cfg(test)]
    pub fn view_remote(&self, sid: &str, editable_only: bool) -> (String, usize, usize, u64) {
        self.view_remote_for(sid, QueueScope::Ordinary, editable_only)
    }

    pub(crate) fn view_remote_for(
        &self,
        sid: &str,
        scope: QueueScope,
        editable_only: bool,
    ) -> (String, usize, usize, u64) {
        let map = self.inner.lock().unwrap();
        let revision = map.revision(sid);
        let Some(e) = map.sessions.get(sid) else {
            return (String::new(), 0, 0, revision);
        };
        let text = if editable_only {
            join_text(e.entries.iter().filter(|item| item.editable_plain()))
        } else {
            join_text(
                e.entries
                    .iter()
                    .filter(|item| item.visible() && scope.includes(item)),
            )
        };
        let editable = e
            .entries
            .iter()
            .filter(|item| item.editable_plain())
            .count();
        (text, e.pending_for(scope), editable, revision)
    }

    #[cfg(test)]
    pub fn take_editable_plain(&self, sid: &str) -> (String, usize, usize, u64) {
        self.take_editable_plain_for(sid, QueueScope::Ordinary)
    }

    pub(crate) fn take_editable_plain_for(
        &self,
        sid: &str,
        scope: QueueScope,
    ) -> (String, usize, usize, u64) {
        let mut map = self.inner.lock().unwrap();
        let Some(e) = map.sessions.get_mut(sid) else {
            return (String::new(), 0, 0, map.revision(sid));
        };
        let (taken, _) = e.take(InterjectEntry::editable_plain);
        let remaining = e.pending_for(scope);
        if e.is_empty() {
            map.sessions.remove(sid);
        }
        if !taken.is_empty() {
            map.bump(sid);
        }
        (join_text(&taken), taken.len(), remaining, map.revision(sid))
    }

    /// Atomically recalls plain editable entries only after `commit` durably records the response
    /// and the text fits within `max_bytes`. Rolls back in-memory removal if `commit` fails.
    #[cfg(test)]
    pub fn take_editable_plain_checked(
        &self,
        sid: &str,
        max_bytes: usize,
        commit: impl FnMut(&str, usize, usize, u64) -> Result<(), String>,
    ) -> Option<(String, usize, usize, u64)> {
        self.take_editable_plain_checked_for(sid, QueueScope::Ordinary, max_bytes, commit)
    }

    pub(crate) fn take_editable_plain_checked_for(
        &self,
        sid: &str,
        scope: QueueScope,
        max_bytes: usize,
        mut commit: impl FnMut(&str, usize, usize, u64) -> Result<(), String>,
    ) -> Option<(String, usize, usize, u64)> {
        let mut durable = self.persist_lock.lock().unwrap();
        let mut map = self.inner.lock().unwrap();
        let old_next = map.next_revision;
        let old_rev = map.revisions.get(sid).copied();
        let old_entry = map.sessions.get(sid).cloned();

        let (text, taken_len, remaining, rev) = match map.sessions.get_mut(sid) {
            None => (String::new(), 0, 0, map.revision(sid)),
            Some(e) => {
                let preview_text = join_text(e.entries.iter().filter(|item| item.editable_plain()));
                if preview_text.len() > max_bytes {
                    return None;
                }
                let (taken, _) = e.take(InterjectEntry::editable_plain);
                let remaining = e.pending_for(scope);
                if e.is_empty() {
                    map.sessions.remove(sid);
                }
                if !taken.is_empty() {
                    map.bump(sid);
                }
                (preview_text, taken.len(), remaining, map.revision(sid))
            }
        };

        let rollback = |map: &mut Queues| {
            map.next_revision = old_next;
            match old_rev {
                Some(prev) => {
                    map.revisions.insert(sid.to_owned(), prev);
                }
                None => {
                    map.revisions.remove(sid);
                }
            }
            match old_entry {
                Some(prev) => {
                    map.sessions.insert(sid.to_owned(), prev);
                }
                None => {
                    map.sessions.remove(sid);
                }
            }
        };

        if commit(&text, taken_len, remaining, rev).is_err() {
            rollback(&mut map);
            return None;
        }

        if taken_len > 0 && !(cfg!(test) && self.path.as_os_str().is_empty()) {
            if let Err(error) =
                self.write_snapshot(&self.path, Self::snapshot_for_disk(&map), &mut durable)
            {
                eprintln!("askhuman: cannot persist interjections during recall: {error:#}");
                rollback(&mut map);
                return None;
            }
        }
        Some((text, taken_len, remaining, rev))
    }

    #[cfg(test)]
    pub fn queued_text(&self, session_id: &str) -> String {
        let map = self.inner.lock().unwrap();
        map.sessions
            .get(session_id)
            .map(|e| join_text(e.entries.iter().filter(|entry| entry.visible())))
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub fn full_text(&self, session_id: &str) -> String {
        self.view(session_id, true).0
    }

    #[cfg(test)]
    pub fn attachments(&self, session_id: &str) -> Vec<FileAttachment> {
        self.view(session_id, true).2
    }

    #[cfg(test)]
    pub fn queued_attachments(&self, session_id: &str) -> Vec<FileAttachment> {
        self.view(session_id, false).2
    }

    pub fn ordinary_count(&self, session_id: &str) -> usize {
        let map = self.inner.lock().unwrap();
        map.sessions.get(session_id).map_or(0, |e| {
            e.entries.iter().filter(|entry| entry.editable()).count()
        })
    }

    pub(crate) fn pending_for(&self, sid: &str, scope: QueueScope) -> usize {
        self.inner
            .lock()
            .unwrap()
            .sessions
            .get(sid)
            .map_or(0, |entry| entry.pending_for(scope))
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn has_pending_delivery(&self, sid: &str) -> bool {
        if !self.recovery_available() {
            return true;
        }
        self.inner
            .lock()
            .unwrap()
            .sessions
            .get(sid)
            .is_some_and(|entry| {
                entry.has_messages() || entry.writes.iter().any(HookWrite::blocks_idle)
            })
    }

    /// Reserve each eligible ID without blocking unrelated appends and polls.
    pub(crate) fn reserve_answer(
        &self,
        session_id: &str,
        scope: QueueScope,
        owner: Weak<()>,
        saved_ids: Option<&[String]>,
    ) -> AnswerSnapshot {
        self.claim_answer(session_id, scope, Some(owner), saved_ids)
    }

    fn claim_answer(
        &self,
        session_id: &str,
        scope: QueueScope,
        owner: Option<Weak<()>>,
        saved_ids: Option<&[String]>,
    ) -> AnswerSnapshot {
        let mut snapshot = AnswerSnapshot::default();
        if !self.recovery_available() {
            snapshot
                .blocked_ids
                .extend(saved_ids.unwrap_or_default().iter().cloned());
            return snapshot;
        }
        let mut map = self.inner.lock().unwrap();
        let Some(entry) = map.sessions.get_mut(session_id) else {
            return snapshot;
        };
        if let Some(ids) = saved_ids {
            for batch in entry
                .writes
                .iter()
                .filter_map(|write| write.entries.upgrade())
            {
                snapshot.blocked_ids.extend(
                    batch
                        .iter()
                        .filter(|item| ids.contains(&item.id))
                        .map(|item| item.id.clone()),
                );
            }
        }
        let blocked = entry.numbered_in_flight();
        for item in &mut entry.entries {
            if saved_ids.is_some_and(|ids| !ids.contains(&item.id)) {
                continue;
            }
            if !scope.includes(item) || !item.visible() || (blocked && item.feishu_owner.is_some())
            {
                if saved_ids.is_some() {
                    snapshot.blocked_ids.insert(item.id.clone());
                }
                continue;
            }
            if item.feishu_owner.is_some() {
                snapshot.numbered_ids.push(item.id.clone());
            }
            if let Some(owner) = &owner {
                item.answer = Some(AnswerClaim {
                    owner: owner.clone(),
                    request: None,
                });
            } else {
                item.in_flight = true;
            }
            snapshot
                .entries
                .push((item.id.clone(), item.interjection()));
        }
        if !snapshot.entries.is_empty() {
            map.bump(session_id);
        }
        snapshot
    }

    pub(crate) fn checkpoint_answer(
        &self,
        sid: &str,
        owner: &Weak<()>,
        ids: &[String],
        request: &str,
    ) -> bool {
        let mut durable = self.persist_lock.lock().unwrap();
        let mut map = self.inner.lock().unwrap();
        let Some(entry) = map.sessions.get_mut(sid) else {
            return false;
        };
        if !ids.iter().all(|id| {
            entry.entries.iter().any(|item| {
                item.id == *id
                    && item
                        .answer_owner()
                        .is_some_and(|claim| claim.owner.ptr_eq(owner))
            })
        }) {
            return false;
        }
        for item in &mut entry.entries {
            if !ids.contains(&item.id) {
                continue;
            }
            if let Some(claim) = item
                .answer
                .as_mut()
                .filter(|claim| claim.owner.ptr_eq(owner))
            {
                claim.request = Some(request.to_owned());
            }
        }
        if let Err(error) =
            self.write_snapshot(&self.path, Self::snapshot_for_disk(&map), &mut durable)
        {
            Self::release_owner(&mut map, sid, owner);
            eprintln!("askhuman: cannot checkpoint numbered answer: {error}");
            return false;
        }
        true
    }

    fn release_owner(map: &mut Queues, sid: &str, owner: &Weak<()>) -> bool {
        let Some(entry) = map.sessions.get_mut(sid) else {
            return false;
        };
        let mut changed = false;
        for item in &mut entry.entries {
            if item
                .answer
                .as_ref()
                .is_some_and(|claim| claim.owner.ptr_eq(owner))
            {
                item.answer = None;
                changed = true;
            }
        }
        if changed {
            map.bump(sid);
        }
        changed
    }

    pub(crate) fn clear_handoff(&self, sid: &str, owner: &Weak<()>) -> bool {
        Self::release_owner(&mut self.inner.lock().unwrap(), sid, owner)
    }

    pub(crate) fn remove_delivered(
        &self,
        sid: &str,
        scope: QueueScope,
        ids: &[String],
    ) -> Option<ReadReceipts> {
        let mut map = self.inner.lock().unwrap();
        let entry = map.sessions.get_mut(sid)?;
        let (removed, channels) = entry.take(|item| {
            scope.includes(item) && ids.contains(&item.id) && item.answer_owner().is_some()
        });
        if removed.is_empty() {
            return None;
        }
        // A receipt describes the consumed batch. An append that raced
        // with this answer gets its own receipt only when actually read.
        if entry.is_empty() {
            map.sessions.remove(sid);
        }
        map.bump(sid);
        Some(ReadReceipts::for_batch(channels, removed.iter()))
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn snapshot_for_answer(
        &self,
        sid: &str,
        owner: Weak<()>,
    ) -> Vec<(String, Interjection)> {
        self.reserve_answer(sid, QueueScope::Codex, owner, None)
            .entries
    }

    /// Select and reserve the same entries under one lock, including during recovery.
    #[cfg(test)]
    pub(crate) fn claim_ids(
        &self,
        session_id: &str,
        only: Option<&[String]>,
    ) -> Vec<(String, Interjection)> {
        self.claim_answer(session_id, QueueScope::Ordinary, None, only)
            .entries
    }

    #[cfg(test)]
    pub(crate) fn snapshot(&self, session_id: &str) -> Vec<(String, Interjection)> {
        let map = self.inner.lock().unwrap();
        map.sessions
            .get(session_id)
            .into_iter()
            .flat_map(|e| &e.entries)
            .filter(|item| item.visible())
            .map(|item| (item.id.clone(), item.interjection()))
            .collect()
    }

    pub(crate) fn release_claimed(&self, session_id: &str, ids: &[String]) {
        let mut map = self.inner.lock().unwrap();
        let mut changed = false;
        if let Some(e) = map.sessions.get_mut(session_id) {
            for item in &mut e.entries {
                if item.in_flight && ids.contains(&item.id) {
                    changed |= !item.sender.is_notice();
                    item.in_flight = false;
                }
            }
        }
        if changed {
            map.bump(session_id);
        }
    }

    #[cfg(test)]
    pub(crate) fn complete_claimed(&self, session_id: &str, ids: &[String]) -> Option<Vec<String>> {
        let mut map = self.inner.lock().unwrap();
        let e = map.sessions.get_mut(session_id)?;
        let (entries, receipts) = e.take(|item| item.in_flight && ids.contains(&item.id));
        if e.is_empty() {
            map.sessions.remove(session_id);
        }
        if entries.is_empty() {
            return None;
        }
        map.bump(session_id);
        Some(receipts)
    }

    /// Number of pending messages for IM receipts.
    #[cfg(test)]
    pub fn pending_count(&self, session_id: &str) -> usize {
        self.pending_for(session_id, QueueScope::Codex)
    }

    pub fn revision(&self, session_id: &str) -> u64 {
        self.inner.lock().unwrap().revision(session_id)
    }

    /// Sessions with pending messages for the AgentsState badge.
    #[cfg(test)]
    pub fn pending_sessions(&self) -> Vec<String> {
        let map = self.inner.lock().unwrap();
        map.sessions
            .iter()
            .filter(|(_, e)| e.entries.iter().any(InterjectEntry::visible))
            .map(|(k, _)| k.clone())
            .collect()
    }

    pub fn queued_sessions(&self) -> Vec<String> {
        self.inner
            .lock()
            .unwrap()
            .sessions
            .iter()
            .filter(|(_, entry)| !entry.is_empty())
            .map(|(sid, _)| sid.clone())
            .collect()
    }

    pub fn poll(&self, session_id: &str) -> PollOutcome {
        self.poll_matching(session_id, false)
    }

    pub fn poll_for_stop(&self, session_id: &str) -> PollOutcome {
        self.poll_matching(session_id, true)
    }

    fn poll_matching(&self, session_id: &str, stop: bool) -> PollOutcome {
        self.poll_with(session_id, |entry| {
            entry.take(|item| item.feishu_owner.is_none() && item.eligible(stop))
        })
    }

    pub(crate) fn poll_budgeted(
        &self,
        session_id: &str,
        stop: bool,
        max_chars: usize,
        render_len: impl Fn(&[Interjection]) -> usize,
    ) -> (PollOutcome, Option<SplitCommit>) {
        let mut split = None;
        let outcome = self.poll_with(session_id, |entry| {
            let mut batch = Vec::new();
            for item in entry
                .entries
                .iter_mut()
                .filter(|item| item.feishu_owner.is_none() && item.eligible(stop))
            {
                batch.push(item.interjection());
                let size = render_len(&batch);
                if size <= max_chars {
                    continue;
                }
                if batch.len() > 1 {
                    batch.pop();
                    break;
                }
                let mut first = item.clone();
                let mut excess = size - max_chars;
                // Both renderers include nonempty text verbatim. Repeat only the attribution
                // line on subsequent agent chunks, which are budgeted on their own polls.
                let header = if matches!(item.sender, Sender::Agent { .. }) {
                    item.text.split_inclusive('\n').next().unwrap_or_default()
                } else {
                    ""
                };
                let body_chars = first.text[header.len()..].chars().count();
                if excess >= body_chars && (first.reply.is_some() || !first.attachments.is_empty())
                {
                    // Flatten only the oversized payload. The note reference stays structured.
                    let message = &batch[0];
                    if !message.annotations.is_empty() {
                        if !first.text.is_empty() {
                            first.text.push_str("\n\n");
                        }
                        first
                            .text
                            .push_str(&crate::prompts::interjection_annotations(
                                &message.annotations,
                            ));
                    }
                    if !message.attachments.is_empty() {
                        if !first.text.is_empty() {
                            first.text.push_str("\n\n");
                        }
                        first
                            .text
                            .push_str(&crate::prompts::interjection_attachments(
                                &message.attachments,
                            ));
                    }
                    first.clear_delivered_metadata();
                    excess = render_len(&[first.interjection()]).saturating_sub(max_chars);
                }
                if excess == 0 {
                    item.in_flight = true;
                    split = Some(SplitCommit {
                        id: item.id.clone(),
                        remainder: None,
                    });
                    return (vec![first], Vec::new());
                }
                let Some((boundary, _)) = first.text.char_indices().rev().nth(excess - 1) else {
                    return (Vec::new(), Vec::new());
                };
                if boundary <= header.len() {
                    return (Vec::new(), Vec::new());
                }
                let sep = if header.is_empty() || header.ends_with('\n') {
                    ""
                } else {
                    "\n"
                };
                let remainder = format!("{header}{sep}{}", &first.text[boundary..]);
                first.text.truncate(boundary);
                item.in_flight = true;
                split = Some(SplitCommit {
                    id: item.id.clone(),
                    remainder: Some(remainder),
                });
                return (vec![first], Vec::new());
            }
            let mut remaining = batch.len();
            entry.take(|item| {
                if remaining == 0 || item.feishu_owner.is_some() || !item.eligible(stop) {
                    return false;
                }
                remaining -= 1;
                true
            })
        });
        (outcome, split)
    }

    pub(crate) fn rollback_split(&self, session_id: &str, split: SplitCommit) {
        self.release_claimed(session_id, &[split.id]);
    }

    // The caller checkpoints this change with the other successful poll effects.
    pub(crate) fn commit_split(&self, session_id: &str, split: SplitCommit) -> Vec<String> {
        let mut map = self.inner.lock().unwrap();
        let Some(entry) = map.sessions.get_mut(session_id) else {
            return Vec::new();
        };
        match split.remainder {
            Some(remainder) => {
                if let Some(item) = entry.entries.iter_mut().find(|item| item.id == split.id) {
                    item.text = remainder;
                    item.clear_delivered_metadata();
                    item.in_flight = false;
                    if !item.sender.is_notice() {
                        map.bump(session_id);
                    }
                }
                Vec::new()
            }
            None => {
                let (taken, channels) = entry.take(|item| item.id == split.id);
                if entry.is_empty() {
                    map.sessions.remove(session_id);
                }
                if taken.iter().any(|item| !item.sender.is_notice()) {
                    map.bump(session_id);
                }
                channels
            }
        }
    }

    fn poll_with(
        &self,
        session_id: &str,
        take: impl FnOnce(&mut Entry) -> (Vec<InterjectEntry>, Vec<String>),
    ) -> PollOutcome {
        let mut map = self.inner.lock().unwrap();
        let Some(e) = map.sessions.get_mut(session_id) else {
            return PollOutcome::None;
        };
        let (entries, receipt_channels) = take(e);
        if entries.is_empty() {
            return PollOutcome::None;
        }
        let changed = entries.iter().any(|item| !item.sender.is_notice());
        let delivery = e.track(entries, &receipt_channels, false);
        if changed {
            map.bump(session_id);
        }
        PollOutcome::Message {
            delivery,
            receipt_channels,
        }
    }

    /// Only a live, admitted top-level Codex hook may consume numbered input.
    #[cfg(target_os = "macos")]
    pub(crate) fn poll_for_turn(
        &self,
        session_id: &str,
        turn: Weak<()>,
        stop: bool,
    ) -> PollOutcome {
        self.poll_with(session_id, |entry| {
            if turn.strong_count() == 0 {
                return (Vec::new(), Vec::new());
            }
            let blocked = entry.numbered_in_flight();
            entry.take(|item| item.eligible(stop) && !(blocked && item.feishu_owner.is_some()))
        })
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn poll_codex(&self, session_id: &str) -> PollOutcome {
        let turn = Arc::new(());
        self.poll_for_turn(session_id, Arc::downgrade(&turn), false)
    }

    /// The complete mixed batch remains on disk while the hook writes. Only
    /// numbered items carry uncertainty, and only after this checkpoint.
    pub(crate) fn checkpoint_hook(&self, sid: &str, delivery: &InterjectDelivery) -> bool {
        if !delivery.has_numbered_feishu() {
            return true;
        }
        let mut durable = self.persist_lock.lock().unwrap();
        let mut map = self.inner.lock().unwrap();
        let Some(entry) = map.sessions.get_mut(sid) else {
            return false;
        };
        let Some(index) = entry.writes.iter().position(|w| {
            matches!(w.stage, WriteStage::Hook)
                && w.entries.ptr_eq(&Arc::downgrade(&delivery.entries))
        }) else {
            return false;
        };
        entry.writes[index].stage = WriteStage::WritingHook(delivery.entries.clone());
        if let Err(error) =
            self.write_snapshot(&self.path, Self::snapshot_for_disk(&map), &mut durable)
        {
            map.sessions.get_mut(sid).unwrap().writes[index].stage = WriteStage::Hook;
            eprintln!("askhuman: cannot checkpoint numbered hook delivery: {error}");
            return false;
        }
        true
    }

    /// A successful IPC write settles exactly this batch. A known failure
    /// calls requeue_front instead. Cancellation leaves the checkpoint intact.
    pub(crate) fn commit_hook(&self, sid: &str, delivery: InterjectDelivery) {
        if !delivery.has_numbered_feishu() {
            return;
        }
        let mut map = self.inner.lock().unwrap();
        if let Some(entry) = map.sessions.get_mut(sid) {
            entry.writes.retain(|write| {
                !matches!(&write.stage, WriteStage::WritingHook(batch) if Arc::ptr_eq(batch, &delivery.entries))
            });
            if entry.is_empty() {
                map.sessions.remove(sid);
            }
        }
    }

    /// Acquire the queue under the registry guard, then release the registry
    /// before doing I/O. The operation ID comes from the original admission.
    #[cfg(target_os = "macos")]
    pub(crate) fn reserve_feishu_append(
        &self,
    ) -> impl FnOnce(&str, &str, &str, &str) -> anyhow::Result<usize> + '_ {
        let mut durable = self.persist_lock.lock().unwrap();
        let mut map = self.inner.lock().unwrap();
        move |sid, text, owner, operation_id| {
            anyhow::ensure!(
                !sid.trim().is_empty()
                    && !owner.trim().is_empty()
                    && !text.trim().is_empty()
                    && !operation_id.trim().is_empty(),
                "invalid numbered interjection"
            );
            let request = Self::numbered_request(sid, text, operation_id);
            self.enqueue_locked(&mut map, Some(&mut durable), &request, Some(owner))
                .map_err(|err| match err {
                    EnqueueError::Io(error) => error,
                    EnqueueError::QueueChanged => anyhow::anyhow!("queue changed"),
                })
        }
    }

    #[cfg(target_os = "macos")]
    fn numbered_request(sid: &str, text: &str, operation_id: &str) -> MessageRequest {
        let mut request = MessageRequest::new(
            super::AgentKind::Codex,
            sid,
            Sender::Human {
                surface: "feishu-numbered".into(),
                receipt_channel: Some("feishu".into()),
            },
            text,
            Vec::new(),
        );
        request.operation_id = operation_id.to_owned();
        request
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn append_feishu(&self, sid: &str, text: &str, owner: &str) -> usize {
        let request = Self::numbered_request(sid, text, &uuid::Uuid::new_v4().to_string());
        self.enqueue_locked(&mut self.inner.lock().unwrap(), None, &request, Some(owner))
            .unwrap()
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn merge_text(older: &InterjectDelivery, body: &str) -> String {
        format!("{}{JOIN_SEP}{body}", older.text)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn view_numbered_feishu(&self, sid: &str, owner: &str) -> (usize, String) {
        let map = self.inner.lock().unwrap();
        let visible = map
            .sessions
            .get(sid)
            .into_iter()
            .flat_map(|entry| &entry.entries)
            .filter(|item| item.visible() && item.feishu_owner.as_deref() == Some(owner));
        (visible.clone().count(), join_text(visible))
    }

    /// Publish only after the removal and the new revision are on disk.
    fn remove_durably<T>(
        &self,
        sid: &str,
        take: impl FnOnce(&mut Entry) -> anyhow::Result<Option<T>>,
    ) -> anyhow::Result<Option<T>> {
        anyhow::ensure!(
            self.recovery_available(),
            "interjection recovery unavailable"
        );
        let mut durable = self.persist_lock.lock().unwrap();
        let mut map = self.inner.lock().unwrap();
        let Some(entry) = map.sessions.get_mut(sid) else {
            return Ok(None);
        };
        let previous = entry.clone();
        let Some(result) = take(entry)? else {
            return Ok(None);
        };
        if entry.is_empty() {
            map.sessions.remove(sid);
        }
        let old_revision = map.revisions.get(sid).copied();
        map.bump(sid);
        if let Err(error) =
            self.write_snapshot(&self.path, Self::snapshot_for_disk(&map), &mut durable)
        {
            map.sessions.insert(sid.to_owned(), previous);
            map.next_revision -= 1;
            if let Some(revision) = old_revision {
                map.revisions.insert(sid.to_owned(), revision);
            } else {
                map.revisions.remove(sid);
            }
            return Err(error);
        }
        Ok(Some(result))
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn withdraw_numbered_feishu(&self, sid: &str, owner: &str) -> anyhow::Result<bool> {
        self.remove_durably(sid, |entry| {
            let owned = |item: &InterjectEntry| item.feishu_owner.as_deref() == Some(owner);
            anyhow::ensure!(
                !entry
                    .entries
                    .iter()
                    .any(|item| owned(item) && item.claimed()),
                "delivery in progress"
            );
            if !entry.entries.iter().any(owned) {
                return Ok(None);
            }
            entry.take(owned);
            Ok(Some(()))
        })
        .map(|result| result.is_some())
    }

    /// Keep the original batch in every disk snapshot until the final check
    /// immediately before dispatch. Notices stay available to their own hook.
    #[cfg(target_os = "macos")]
    pub(crate) fn reserve_idle_feishu(
        &self,
        sid: &str,
        owner: &str,
    ) -> Result<IdleReservation<'_>, ()> {
        if !self.recovery_available() || sid.trim().is_empty() || owner.trim().is_empty() {
            return Err(());
        }
        let mut map = self.inner.lock().unwrap();
        let entry = map.sessions.entry(sid.to_owned()).or_default();
        if entry.writes.iter().any(HookWrite::blocks_idle)
            || entry
                .entries
                .iter()
                .filter(|item| !item.sender.is_notice())
                .any(|item| {
                    item.claimed()
                        || item.feishu_owner.as_deref() != Some(owner)
                        || item.reply.is_some()
                        || !item.attachments.is_empty()
                        || item.text.trim().is_empty()
                })
            || entry
                .receipt_channels
                .iter()
                .any(|channel| channel != "feishu")
        {
            return Err(());
        }
        let (items, channels) = entry.take(|item| item.feishu_owner.is_some());
        let delivery = entry.track(items, &channels, true);
        if !delivery.entries.is_empty() {
            map.bump(sid);
        }
        Ok(IdleReservation {
            store: self,
            sid: sid.to_owned(),
            delivery,
        })
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn take_idle_feishu(
        &self,
        sid: &str,
        owner: &str,
    ) -> Result<Option<InterjectDelivery>, ()> {
        let reservation = self.reserve_idle_feishu(sid, owner)?;
        reservation.checkpoint().map_err(|_| ())?;
        Ok(reservation.batch().cloned())
    }

    #[cfg(test)]
    pub fn remove_session(&self, session_id: &str) -> bool {
        self.remove_session_for(session_id, QueueScope::Ordinary)
    }

    /// A Codex terminal can close while its original thread remains loaded.
    /// Numbered input belongs to that thread until delivery or withdrawal.
    pub(crate) fn end_session_for(&self, sid: &str, scope: QueueScope) -> bool {
        if cfg!(target_os = "macos") && scope == QueueScope::Codex {
            self.clean_session(sid, QueueScope::Ordinary, true)
        } else {
            self.remove_session_for(sid, scope)
        }
    }

    pub(crate) fn remove_session_for(&self, sid: &str, scope: QueueScope) -> bool {
        self.clean_session(sid, scope, false)
    }

    fn clean_session(&self, sid: &str, scope: QueueScope, codex_ended: bool) -> bool {
        let mut map = self.inner.lock().unwrap();
        let Some(entry) = map.sessions.get_mut(sid) else {
            return false;
        };
        let before = entry.entries.len();
        let mut changed = false;
        let mut messages = false;
        let mut unread = Vec::new();
        entry.writes.retain_mut(|write| {
            let Some(items) = write.entries.upgrade() else {
                return false;
            };
            if scope == QueueScope::Ordinary
                && (write.idle() || items.iter().any(|item| item.feishu_owner.is_some()))
            {
                // An idle reservation still owns its prefix. Its outcome decides
                // whether that prefix may return to the queue.
                if !codex_ended || write.idle() {
                    return true;
                }
                if matches!(write.stage, WriteStage::WritingHook(_)) {
                    // The frame may have reached the hook. Leave its writer in
                    // charge of settling the batch and discard ordinary retries.
                    if !write.numbered_only && items.iter().any(|item| item.feishu_owner.is_none())
                    {
                        write.numbered_only = true;
                        write.receipt_channels.clear();
                        changed = true;
                    }
                    return true;
                }
                // Revoke the old hook before it can checkpoint this batch.
                unread.extend(
                    items
                        .iter()
                        .filter(|item| item.feishu_owner.is_some())
                        .cloned(),
                );
            }
            changed = true;
            messages |= items.iter().any(|item| !item.sender.is_notice());
            false
        });
        entry.entries.retain(|item| {
            if !scope.includes(item) {
                return true;
            }
            messages |= !item.sender.is_notice();
            false
        });
        changed |= before != entry.entries.len();
        if !unread.is_empty() {
            entry.restore(unread, Vec::new());
        }
        if changed {
            entry.receipt_channels.clear();
        }
        if entry.is_empty() {
            map.sessions.remove(sid);
        }
        if messages {
            map.bump(sid);
        }
        changed
    }

    #[cfg(test)]
    pub fn retain_sessions(&self, keep: &[String]) -> bool {
        self.retain_sessions_for(|sid, _| keep.iter().any(|id| id == sid))
    }

    /// Called while the registry is locked. Restored numbered text may outlive
    /// the recent-session history and the terminal that registered the thread.
    pub(crate) fn retain_sessions_for(&self, keep: impl Fn(&str, bool) -> bool) -> bool {
        let mut map = self.inner.lock().unwrap();
        let mut changed = false;
        let mut revisions = Vec::new();
        map.sessions.retain(|sid, entry| {
            entry
                .writes
                .retain(|write| write.entries.strong_count() != 0);
            let unread = !entry.writes.is_empty()
                || entry.entries.iter().any(|item| item.feishu_owner.is_some());
            if !keep(sid, unread) {
                let before = (entry.entries.len(), entry.writes.len());
                let mut messages = false;
                entry.entries.retain(|item| {
                    if item.restored_feishu.is_some() || item.claimed() {
                        return true;
                    }
                    messages |= !item.sender.is_notice();
                    false
                });
                entry.writes.retain(|write| {
                    write.idle()
                        || write.entries.upgrade().is_some_and(|batch| {
                            batch.iter().any(|item| item.restored_feishu.is_some())
                        })
                });
                changed |= before != (entry.entries.len(), entry.writes.len());
                if messages {
                    revisions.push(sid.clone());
                    if entry.entries.iter().all(|item| item.feishu_owner.is_some()) {
                        entry.receipt_channels.clear();
                    }
                }
            }
            !entry.is_empty()
        });
        for sid in revisions {
            map.bump(&sid);
        }
        changed
    }

    /// A failed write can restore only entries still owned by its reservation.
    pub fn requeue_front(
        &self,
        session_id: &str,
        delivery: InterjectDelivery,
        receipt_channels: Vec<String>,
    ) {
        let mut map = self.inner.lock().unwrap();
        let Some(entry) = map.sessions.get_mut(session_id) else {
            return;
        };
        let Some(index) = entry
            .writes
            .iter()
            .position(|w| w.entries.ptr_eq(&Arc::downgrade(&delivery.entries)))
        else {
            return;
        };
        let numbered_only = entry.writes.remove(index).numbered_only;
        let mut restored = Arc::unwrap_or_clone(delivery.entries);
        let mut receipt_channels = receipt_channels;
        if numbered_only {
            restored.retain(|item| item.feishu_owner.is_some());
            // Each numbered item carries its own channel and owner.
            receipt_channels.clear();
        }
        if let Some(tag) = &delivery.excluded_notice {
            restored.retain(|item| item.tag() != Some(tag.as_str()));
        }
        let changed = restored.iter().any(|item| !item.sender.is_notice());
        entry.restore(restored, receipt_channels);
        if entry.is_empty() {
            map.sessions.remove(session_id);
        }
        if changed {
            map.bump(session_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_reply_is_not_published_when_its_queue_checkpoint_fails() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("interject.json");
        std::fs::create_dir(&path).unwrap();
        let store = InterjectStore::at(path);
        let mut request = MessageRequest::new(
            crate::agents::AgentKind::Claude,
            "session",
            Sender::human("test"),
            "reply",
            vec![],
        );
        request.reply_context = Some(InterjectReply::for_note_id(
            "note-01020304".into(),
            Vec::new(),
        ));
        assert!(store.enqueue(&request).is_err());
        assert!(store.snapshot("session").is_empty());
        assert_eq!(store.view_plain_editable("session").2, 0);
    }

    fn with_reply(
        store: &InterjectStore,
        text: &str,
        files: Vec<FileAttachment>,
        reply: InterjectReply,
    ) {
        let mut request = MessageRequest::new(
            crate::agents::AgentKind::Claude,
            "s",
            Sender::human("test"),
            text,
            files,
        );
        request.reply_context = Some(reply);
        store.enqueue(&request).unwrap();
    }

    fn attachment(path: &str) -> FileAttachment {
        FileAttachment {
            path: path.into(),
            name: path.rsplit('/').next().unwrap_or(path).into(),
            size: 42,
            is_image: path.ends_with(".png"),
        }
    }

    fn reserve_grok(store: &InterjectStore, stop: bool) -> (PollOutcome, Option<SplitCommit>) {
        use crate::prompts::*;
        let render = if stop {
            stop_interjection_prompt
        } else {
            interject_lossless_context
        };
        store.poll_budgeted("s", stop, GROK_HOOK_CONTEXT_CHARS, |items| {
            render(items).chars().count()
        })
    }

    fn grok_poll(store: &InterjectStore, stop: bool) -> (InterjectDelivery, Vec<String>) {
        use crate::prompts::*;
        let (poll, split) = reserve_grok(store, stop);
        let PollOutcome::Message {
            delivery,
            mut receipt_channels,
        } = poll
        else {
            panic!("expected a message");
        };
        if let Some(split) = split {
            receipt_channels.extend(store.commit_split("s", split));
        }
        let render = if stop {
            stop_interjection_prompt
        } else {
            interject_lossless_context
        };
        assert!(render(&delivery.interjections()).chars().count() <= GROK_HOOK_CONTEXT_CHARS);
        (delivery, receipt_channels)
    }

    #[test]
    fn grok_polls_take_whole_messages_with_their_own_receipts() {
        for stop in [false, true] {
            let store = InterjectStore::new();
            let first = "a".repeat(6000);
            let second = "b".repeat(6000);
            store.append("s", &first, vec![], Some("first"));
            store.append("s", &second, vec![], Some("second"));
            for (text, channel) in [(first, "first"), (second, "second")] {
                let (delivery, receipts) = grok_poll(&store, stop);
                assert_eq!(delivery.text, text);
                assert_eq!(receipts, [channel]);
            }
            assert_eq!(store.pending_count("s"), 0);
        }
    }

    #[test]
    fn grok_splits_unicode_without_repeating_files_or_acknowledging_a_prefix() {
        for stop in [false, true] {
            let store = InterjectStore::new();
            let text = "界🦀a".repeat(5000);
            let file = attachment("/tmp/sample.png");
            store.append("s", &text, vec![file.clone()], Some("reader"));
            let (first, receipts) = grok_poll(&store, stop);
            assert!(receipts.is_empty());
            assert_eq!(first.attachments, [file]);
            let (last, receipts) = grok_poll(&store, stop);
            assert!(last.attachments.is_empty());
            assert_eq!(first.text + &last.text, text);
            assert_eq!(receipts, ["reader"]);
            assert_eq!(store.pending_count("s"), 0);
        }
    }

    #[test]
    fn grok_remainder_preserves_whitespace_and_receipts_across_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("interject.json");
        let store = InterjectStore::at(path.clone());
        let text = format!("start{}end", " ".repeat(15000));
        store.append("s", &text, vec![], Some("reader"));
        let (first, receipts) = grok_poll(&store, true);
        assert!(receipts.is_empty());
        store.persist();
        let restored = InterjectStore::load_from(&path);
        let (last, receipts) = grok_poll(&restored, false);
        assert_eq!(first.text + &last.text, text);
        assert_eq!(receipts, ["reader"]);
    }

    #[test]
    fn a_failed_stop_split_releases_the_intact_message_for_a_tool_poll() {
        let store = InterjectStore::new();
        let text = "x".repeat(9780);
        store.append("s", &text, vec![], Some("reader"));
        let (poll, split) = reserve_grok(&store, true);
        let PollOutcome::Message {
            receipt_channels, ..
        } = poll
        else {
            panic!()
        };
        assert!(receipt_channels.is_empty());
        assert!(matches!(reserve_grok(&store, false).0, PollOutcome::None));
        assert!(matches!(store.poll("s"), PollOutcome::None));
        assert!(store.claim_ids("s", None).is_empty());
        assert!(!store.clear("s"));
        store.submit("s", "", vec![]);
        store.rollback_split("s", split.unwrap());
        let (delivery, receipts) = grok_poll(&store, false);
        assert_eq!(delivery.text, text);
        assert_eq!(delivery.interjections().len(), 1);
        assert_eq!(receipts, ["reader"]);
        assert_eq!(store.pending_count("s"), 0);
    }

    #[test]
    fn split_agent_messages_keep_their_attribution_on_every_poll() {
        use crate::agents::AgentKind;
        let store = InterjectStore::new();
        let sender = Sender::Agent {
            from_kind: AgentKind::Codex,
            from_session_id: "source".into(),
            from_title: Some("Build".into()),
        };
        let text = "界".repeat(15000);
        store
            .enqueue(&MessageRequest::new(
                AgentKind::Grok,
                "s",
                sender,
                &text,
                vec![],
            ))
            .unwrap();
        let mut body = String::new();
        for _ in 0..2 {
            let (delivery, _) = grok_poll(&store, false);
            assert!(delivery.interjections()[0].non_human);
            body.push_str(
                delivery
                    .text
                    .strip_prefix("[Message from Agent codex:source (Build)]\n")
                    .unwrap(),
            );
        }
        assert_eq!(body, text);
    }

    #[test]
    fn split_replies_remain_protected_across_reload_and_draft_replacement() {
        let annotations = vec![
            UserAnnotation {
                quote: "excerpt".into(),
                note: "界".repeat(2000),
            };
            6
        ];
        for notes in [vec![], annotations] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("interject.json");
            let store = InterjectStore::at(path.clone());
            let reply = InterjectReply::for_note_id("note-01020304".into(), notes);
            let text = if reply.annotations.is_empty() {
                "x".repeat(15000)
            } else {
                "reply".into()
            };
            let expected = if reply.annotations.is_empty() {
                text.clone()
            } else {
                format!(
                    "{text}\n\n{}",
                    crate::prompts::interjection_annotations(&reply.annotations)
                )
            };
            with_reply(&store, &text, vec![], reply);
            let (first, _) = grok_poll(&store, false);
            store.persist();
            let restored = InterjectStore::load_from(&path);
            assert_eq!(restored.ordinary_count("s"), 0);
            restored.submit("s", "", vec![]);
            let (last, _) = grok_poll(&restored, false);
            assert_eq!(
                last.interjections()[0].note_id.as_deref(),
                Some("note-01020304")
            );
            assert!(last.interjections()[0].annotations.is_empty());
            assert_eq!(first.text + &last.text, expected);
        }
    }

    #[test]
    fn grok_flattens_attachment_heavy_agent_messages_without_stalling() {
        use crate::agents::AgentKind;
        let store = InterjectStore::new();
        let sender = Sender::Agent {
            from_kind: AgentKind::Codex,
            from_session_id: "source".into(),
            from_title: Some("Build".into()),
        };
        let files: Vec<_> = (0..120)
            .map(|i| attachment(&format!("/tmp/{}/file-{i}.txt", "d".repeat(80))))
            .collect();
        // Keep body_chars < excess < header.len() + body_chars to exercise the narrow agent-header boundary.
        let body_text = "x".repeat(20);
        let narrow_budget = crate::prompts::interject_lossless_context(&[Interjection {
            non_human: true,
            note_id: None,
            in_reply_to: None,
            message: format!("[Message from Agent codex:source (Build)]\n{body_text}"),
            annotations: vec![],
            attachments: files.clone(),
        }])
        .chars()
        .count()
            - 30;
        store
            .enqueue(&MessageRequest::new(
                AgentKind::Grok,
                "s",
                sender,
                &body_text,
                files.clone(),
            ))
            .unwrap();
        let header = "[Message from Agent codex:source (Build)]\n";
        let expected = format!(
            "{body_text}\n\n{}",
            crate::prompts::interjection_attachments(&files)
        );
        let mut body = String::new();
        let mut polls = 0;
        while store.pending_count("s") > 0 {
            let (poll, split) = store.poll_budgeted("s", false, narrow_budget, |items| {
                crate::prompts::interject_lossless_context(items)
                    .chars()
                    .count()
            });
            let PollOutcome::Message { delivery, .. } = poll else {
                panic!("expected chunk without stalling");
            };
            if let Some(split) = split {
                store.commit_split("s", split);
            }
            assert!(
                crate::prompts::interject_lossless_context(&delivery.interjections())
                    .chars()
                    .count()
                    <= narrow_budget
            );
            assert!(delivery.interjections()[0].non_human);
            assert!(delivery.attachments.is_empty());
            body.push_str(delivery.text.strip_prefix(header).unwrap());
            polls += 1;
            assert!(polls <= 4);
        }
        assert!(polls >= 2);
        assert_eq!(body, expected);
    }

    #[test]
    fn grok_flattening_to_exact_budget_completes_without_spurious_split() {
        let store = InterjectStore::new();
        let files = vec![attachment("/tmp/sample.txt")];
        store.append("s", "hello world", files.clone(), Some("reader"));
        // Synthetic budget that structured attachments exceed by 1 while flattened text fits.
        let (poll, split) = store.poll_budgeted("s", false, 500, |items| {
            items
                .iter()
                .map(|item| {
                    item.message.chars().count() + if item.attachments.is_empty() { 0 } else { 500 }
                })
                .sum()
        });
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = poll
        else {
            panic!("expected flattened message");
        };
        assert!(receipt_channels.is_empty());
        assert_eq!(
            delivery.text,
            format!(
                "hello world\n\n{}",
                crate::prompts::interjection_attachments(&files)
            )
        );
        assert!(delivery.attachments.is_empty());
        // Rollback preserves the untouched structured entry.
        store.rollback_split("s", split.unwrap());
        let (poll, split) = store.poll_budgeted("s", false, 500, |items| {
            items
                .iter()
                .map(|item| {
                    item.message.chars().count() + if item.attachments.is_empty() { 0 } else { 500 }
                })
                .sum()
        });
        assert!(matches!(poll, PollOutcome::Message { .. }));
        let channels = store.commit_split("s", split.unwrap());
        assert_eq!(channels, ["reader"]);
        assert_eq!(store.pending_count("s"), 0);
    }

    #[test]
    fn poll_none_when_empty() {
        let s = InterjectStore::new();
        assert!(matches!(s.poll("s1"), PollOutcome::None));
    }

    #[test]
    fn submit_then_poll_takes_atomically() {
        let s = InterjectStore::new();
        s.submit("s1", "调整方向", Vec::new());
        assert_eq!(s.pending_count("s1"), 1);
        // The first poll consumes the queued message.
        match s.poll("s1") {
            PollOutcome::Message { delivery, .. } => assert_eq!(delivery.text, "调整方向"),
            _ => panic!("expected message"),
        }
        // A concurrent tool poll finds nothing left to deliver.
        assert!(matches!(s.poll("s1"), PollOutcome::None));
        assert_eq!(s.pending_count("s1"), 0);
    }

    #[test]
    fn replacing_one_message_advances_only_its_queue_revision() {
        let store = InterjectStore::new();
        assert_eq!(store.revision("chat"), 0);
        store.submit("chat", "first", vec![]);
        let first = store.revision("chat");
        assert!(first > 0);
        assert_eq!(store.pending_count("chat"), 1);

        store.submit("chat", "replacement", vec![]);
        assert_eq!(store.pending_count("chat"), 1);
        assert!(store.revision("chat") > first);
        assert_eq!(store.revision("other"), 0);
    }

    #[test]
    fn submit_overwrites_whole_queue() {
        let s = InterjectStore::new();
        s.append("s1", "第一条", Vec::new(), None);
        s.append("s1", "第二条", Vec::new(), None);
        assert_eq!(s.pending_count("s1"), 2);
        assert_eq!(s.full_text("s1"), "第一条\n\n第二条");
        // The composer replaces the entire draft.
        s.submit("s1", "改成这个", Vec::new());
        assert_eq!(s.pending_count("s1"), 1);
        assert_eq!(s.full_text("s1"), "改成这个");
        // Submitting an empty draft clears it.
        s.submit("s1", "  ", Vec::new());
        assert_eq!(s.pending_count("s1"), 0);
    }

    #[test]
    fn delivery_exposes_consumed_operation_ids() {
        let store = InterjectStore::new();
        let ids = ["op-2", "op-1"];
        for id in ids {
            let mut request = MessageRequest::new(
                crate::agents::AgentKind::Codex,
                "session",
                Sender::human("test"),
                id,
                vec![],
            );
            request.operation_id = id.into();
            store.enqueue(&request).unwrap();
        }
        let PollOutcome::Message { delivery, .. } = store.poll("session") else {
            panic!("expected queued messages");
        };
        assert_eq!(delivery.operation_ids(), ids);
    }

    #[test]
    fn append_joins_on_delivery() {
        let s = InterjectStore::new();
        assert_eq!(s.append("s1", "a", Vec::new(), None), 1);
        assert_eq!(s.append("s1", "b", Vec::new(), None), 2);
        match s.poll("s1") {
            PollOutcome::Message { delivery, .. } => assert_eq!(delivery.text, "a\n\nb"),
            _ => panic!("expected message"),
        }
    }

    #[test]
    fn clear_revokes_pending() {
        let s = InterjectStore::new();
        s.submit("s1", "x", Vec::new());
        assert!(s.clear("s1"));
        assert!(!s.clear("s1")); // Clearing an empty queue changes nothing.
        assert!(matches!(s.poll("s1"), PollOutcome::None));
    }

    #[test]
    fn plain_edits_and_recall_preserve_every_other_entry_and_replay_before_revision_check() {
        use crate::agents::AgentKind;
        let store = InterjectStore::new();
        store.append(
            "s",
            "file",
            vec![attachment("/tmp/sample.txt")],
            Some("mail"),
        );
        with_reply(
            &store,
            "reply",
            vec![],
            InterjectReply::for_note_id("note-01020304".into(), vec![]),
        );
        let agent = Sender::Agent {
            from_kind: AgentKind::Codex,
            from_session_id: "peer".into(),
            from_title: None,
        };
        store
            .enqueue(&MessageRequest::new(
                AgentKind::Claude,
                "s",
                agent,
                "peer message",
                vec![],
            ))
            .unwrap();
        let protected = store.snapshot("s");
        store.append("s", "one", vec![], None);
        store.append("s", "two", vec![], None);
        let (text, count, rev) = store.view_plain_editable("s");
        assert_eq!((text.as_str(), count), ("one\n\ntwo", 2));
        store.upsert_tagged_notice("s", "inbox", "notice");
        let mut edit = MessageRequest::new(
            AgentKind::Claude,
            "s",
            Sender::human("test"),
            "edited",
            vec![],
        );
        edit.queue_mode = QueueMode::ReplacePlainOrdinary;
        edit.expected_queue_revision = Some(rev);
        assert_eq!(store.enqueue(&edit).unwrap(), 4);
        assert_eq!(store.enqueue(&edit).unwrap(), 4);
        assert_eq!(
            store.view_plain_editable("s"),
            ("edited".into(), 1, rev + 1)
        );
        assert_eq!(
            store.take_editable_plain("s"),
            ("edited".into(), 1, 3, rev + 2)
        );
        assert_eq!(
            store.take_editable_plain("s"),
            (String::new(), 0, 3, rev + 2)
        );
        assert_eq!(store.snapshot("s"), protected);
        assert!(store.has_tagged_notice("s", "inbox"));
    }

    #[test]
    fn claimed_messages_and_notices_are_hidden_until_release() {
        let store = InterjectStore::new();
        store.append("s", "pending", vec![], None);
        store.upsert_tagged_notice("s", "inbox", "notice");
        let rev = store.view_plain_editable("s").2;
        let (id, _) = store.claim_ids("s", None).pop().unwrap();
        assert_eq!(
            store.view_with_revision("s", false),
            (String::new(), 0, vec![], rev + 1)
        );
        assert!(store.queued_text("s").is_empty());
        assert!(store.pending_sessions().is_empty());
        assert_eq!(store.queued_sessions(), ["s"]);
        store.release_claimed("s", &[id]);
        assert_eq!(store.pending_sessions(), ["s"]);
        assert_eq!(
            store.view_plain_editable("s"),
            ("pending".into(), 1, rev + 2)
        );
    }

    #[test]
    fn withdrawal_rolls_back_on_write_failure_and_commits_only_visible_messages() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let saved = dir.path().join("saved.json");
        let queue = InterjectStore::load_from(&path);
        queue.append("s", "claimed", vec![], Some("slack"));
        let (claimed, _) = queue.claim_ids("s", None).pop().unwrap();
        queue.upsert_tagged_notice("s", "inbox", "notice");
        queue.append(
            "s",
            "visible",
            vec![attachment("/tmp/example.png")],
            Some("telegram"),
        );
        let before = queue.view_with_revision("s", false);
        let ids = queue.snapshot("s");

        // A directory at the file path rejects the final rename even as root.
        std::fs::rename(&path, &saved).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(queue.clear_for("s", QueueScope::Ordinary).is_err());
        assert_eq!(queue.view_with_revision("s", false), before);
        assert_eq!(queue.snapshot("s"), ids);
        assert!(queue.has_tagged_notice("s", "inbox"));
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(&saved, &path).unwrap();

        assert!(queue.clear_for("s", QueueScope::Ordinary).unwrap());
        assert!(!queue.clear_for("s", QueueScope::Ordinary).unwrap());
        assert_eq!(queue.view_with_revision("s", false).3, before.3 + 1);
        assert!(queue.has_tagged_notice("s", "inbox"));
        assert!(queue.snapshot("s").is_empty());
        queue.release_claimed("s", &[claimed]);
        assert_eq!(queue.queued_text("s"), "claimed");
        let restarted = InterjectStore::load_from(&path);
        assert_eq!(restarted.queued_text("s"), "claimed");
        assert!(matches!(
            restarted.poll("s"),
            PollOutcome::Message { receipt_channels, .. } if receipt_channels == ["slack"]
        ));
    }

    #[test]
    fn composer_edits_only_ordinary_interjections_and_explicit_clear_removes_all() {
        let store = InterjectStore::new();
        let ordinary = attachment("/tmp/ordinary.png");
        let reply_file = attachment("/tmp/reply.png");
        store.append("s", "first", vec![ordinary.clone()], Some("slack"));
        with_reply(
            &store,
            "reply",
            vec![reply_file.clone()],
            InterjectReply::for_note_id("note-01020304".into(), Vec::new()),
        );
        assert_eq!(store.full_text("s"), "first");
        assert_eq!(store.attachments("s"), vec![ordinary]);
        assert_eq!(store.ordinary_count("s"), 1);
        assert_eq!(store.pending_count("s"), 2);
        assert_eq!(store.queued_text("s"), "first\n\nreply");
        let saved_reply = store.snapshot("s").pop().unwrap();

        store.submit("s", "replacement", Vec::new());
        assert_eq!(store.snapshot("s")[0], saved_reply);
        assert_eq!(store.full_text("s"), "replacement");
        store.submit("s", "", Vec::new());
        assert_eq!(store.snapshot("s"), vec![saved_reply]);
        assert_eq!(store.queued_attachments("s"), vec![reply_file]);
        assert_eq!(store.ordinary_count("s"), 0);
        assert!(store.clear("s"));
        assert_eq!(store.pending_count("s"), 0);
    }

    #[test]
    fn claims_isolate_answers_from_hook_polls_and_release_on_failure() {
        let store = InterjectStore::new();
        store.append("s", "first", vec![], Some("slack"));
        let (id, _) = store.claim_ids("s", None).pop().unwrap();
        assert!(store.claim_ids("s", None).is_empty());
        assert!(matches!(store.poll("s"), PollOutcome::None));
        store.append("s", "later", vec![], Some("ios:phone"));
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = store.poll("s")
        else {
            panic!()
        };
        assert_eq!(delivery.text, "later");
        assert_eq!(receipt_channels, ["ios:phone"]);
        let ids = [id];
        store.release_claimed("s", &ids);
        assert_eq!(store.claim_ids("s", Some(&ids)).len(), 1);
        assert_eq!(
            store.complete_claimed("s", &ids),
            Some(vec!["slack".into()])
        );
        assert_eq!(store.complete_claimed("s", &ids), None);
    }

    #[test]
    fn tagged_notices_coalesce_without_claiming_or_replacing_a_human_message() {
        let store = InterjectStore::new();
        store.submit("s", "draft", vec![]);
        assert_eq!(store.upsert_tagged_notice("s", "inbox", "one"), 1);
        let id = store.inner.lock().unwrap().sessions["s"].entries[1]
            .id
            .clone();
        assert_eq!(store.upsert_tagged_notice("s", "inbox", "two"), 1);
        assert_eq!(store.pending_count("s"), 1);
        assert_eq!(store.inner.lock().unwrap().sessions["s"].entries[1].id, id);
        assert_eq!(store.claim_ids("s", None).len(), 1);
        assert!(matches!(store.poll_for_stop("s"), PollOutcome::None));
        let PollOutcome::Message { delivery, .. } = store.poll("s") else {
            panic!()
        };
        assert_eq!(delivery.text, "two");
        assert!(delivery.interjections()[0].non_human);
        assert_eq!(store.upsert_tagged_notice("s", "inbox", "new"), 0);
        assert!(store.remove_tagged_notice("s", "inbox"));
        assert_eq!(store.pending_count("s"), 0);
    }

    #[test]
    fn notices_survive_edits_and_never_continue_a_turn_or_join_an_answer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("interject.json");
        let store = InterjectStore::load_from(&path);
        let notice = MessageRequest::new(
            crate::agents::AgentKind::Codex,
            "s",
            Sender::SystemNotice {
                code: "unmute".into(),
            },
            "notice",
            vec![attachment("/tmp/internal")],
        );
        assert_eq!(store.enqueue(&notice).unwrap(), 0);
        assert_eq!(store.enqueue(&notice).unwrap(), 0);
        let store = InterjectStore::load_from(&path);
        assert_eq!(store.full_text("s"), "");
        assert!(store.attachments("s").is_empty());
        assert_eq!(store.ordinary_count("s"), 0);
        assert!(store.claim_ids("s", None).is_empty());
        store.submit("s", "human", vec![]);
        let PollOutcome::Message { delivery, .. } = store.poll_for_stop("s") else {
            panic!()
        };
        assert_eq!(delivery.text, "human");
        assert!(matches!(store.poll_for_stop("s"), PollOutcome::None));
        let PollOutcome::Message { delivery, .. } = store.poll("s") else {
            panic!()
        };
        assert_eq!(delivery.text, "notice");
        assert!(delivery.interjections()[0].non_human);
    }

    #[test]
    fn canonical_reply_persists_only_the_reference_and_annotations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("interject.json");
        let store = InterjectStore::load_from(&path);
        with_reply(
            &store,
            "continue",
            vec![],
            InterjectReply::for_note_id("note-01020304".into(), vec![]),
        );
        store.persist_to(&path).unwrap();
        let stored: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            stored["replies"]["s"][0],
            serde_json::json!({"note_id":"note-01020304","in_reply_to":"","annotations":[]})
        );
        let snapshot = InterjectStore::load_from(&path).snapshot("s");
        assert_eq!(snapshot[0].1.note_id.as_deref(), Some("note-01020304"));
        assert_eq!(snapshot[0].1.in_reply_to, None);

        // Files-only legacy replies carry an empty excerpt and a card UUID — never a canonical note ID.
        let legacy_files_only = InterjectReply::legacy_quote(
            Some("00000000-0000-4000-8000-000000000001".into()),
            "",
            vec![],
        );
        assert_eq!(legacy_files_only.canonical_note_id(), None);
        assert_eq!(legacy_files_only.legacy_in_reply_to(), None);
    }

    #[test]
    fn legacy_card_uuid_is_not_a_note_id_after_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("interject.json");
        let store = InterjectStore::load_from(&path);
        let quote = format!(" a\n  {}", "界".repeat(205));
        with_reply(
            &store,
            "",
            vec![],
            InterjectReply::legacy_quote(
                Some("00000000-0000-4000-8000-000000000001".into()),
                &quote,
                vec![UserAnnotation {
                    quote: " one\n  line ".into(),
                    note: " why? ".into(),
                }],
            ),
        );
        store.persist_to(&path).unwrap();
        let snapshot = store.snapshot("s");
        assert_eq!(snapshot, InterjectStore::load_from(&path).snapshot("s"));
        let (_, reply) = &snapshot[0];
        assert_eq!(reply.note_id, None);
        assert_eq!(
            reply.in_reply_to.as_deref(),
            Some(format!("a {}…", "界".repeat(195)).as_str())
        );
        assert_eq!(reply.annotations[0].quote, "one line");
        assert_eq!(reply.annotations[0].note, "why?");
    }

    #[test]
    fn ending_a_session_drops_the_queue() {
        let store = InterjectStore::new();
        store.submit("s", "message", vec![]);
        assert!(store.remove_session("s"));
        assert!(matches!(store.poll("s"), PollOutcome::None));
    }

    #[test]
    fn retain_sessions_prunes_unknown() {
        let s = InterjectStore::new();
        s.submit("alive", "a", Vec::new());
        s.submit("gone", "b", Vec::new());
        assert!(s.retain_sessions(&["alive".to_string()]));
        assert_eq!(s.pending_count("alive"), 1);
        assert_eq!(s.pending_count("gone"), 0);
        assert_eq!(s.pending_sessions(), vec!["alive".to_string()]);
        // A second clear is a no-op.
        assert!(!s.retain_sessions(&["alive".to_string()]));
    }

    #[test]
    fn a_drained_queue_never_reuses_a_draft_revision_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("interject.json");
        let store = InterjectStore::load_from(&path);
        store.append("s", "first", vec![], None);
        assert_eq!(store.view_plain_editable("s").2, 1);
        assert!(matches!(store.poll("s"), PollOutcome::Message { .. }));
        let drained = store.view_plain_editable("s").2;
        store.persist();

        let restored = InterjectStore::load_from(&path);
        assert_eq!(restored.view_plain_editable("s").2, 0);
        restored.append("s", "later", vec![], None);
        let revision = restored.view_plain_editable("s").2;
        assert!(revision > drained);
        let restored = InterjectStore::load_from(&path);
        assert_eq!(restored.view_plain_editable("s").2, revision);
        let mut edit = MessageRequest::new(
            crate::agents::AgentKind::Claude,
            "s",
            Sender::human("test"),
            "stale",
            vec![],
        );
        edit.queue_mode = QueueMode::ReplacePlainOrdinary;
        edit.expected_queue_revision = Some(1);
        assert!(matches!(
            restored.enqueue(&edit),
            Err(EnqueueError::QueueChanged)
        ));
        assert_eq!(
            restored.view_plain_editable("s"),
            ("later".into(), 1, revision)
        );
    }

    #[test]
    fn persist_roundtrip() {
        // Use a private queue file under the test directory.
        let dir = std::env::temp_dir().join(format!("ah-interject-test-{}", uuid::Uuid::new_v4()));
        let path = dir.join("interject.json");
        let s = InterjectStore::new();
        s.append("s1", "第一条", Vec::new(), None);
        s.append("s1", "第二条", Vec::new(), None);
        s.submit("s2", "另一会话", Vec::new());
        s.persist_to(&path).unwrap();
        let restored = InterjectStore::load_from(&path);
        assert_eq!(restored.pending_count("s1"), 2);
        assert_eq!(restored.full_text("s1"), "第一条\n\n第二条");
        assert_eq!(restored.full_text("s2"), "另一会话");
        // The consumed entry is absent after persistence.
        let PollOutcome::Message { .. } = restored.poll("s1") else {
            panic!("expected message")
        };
        restored.persist_to(&path).unwrap();
        let again = InterjectStore::load_from(&path);
        assert_eq!(again.pending_count("s1"), 0);
        assert_eq!(again.pending_count("s2"), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn queued_append_records_receipt_channels_deduped() {
        let s = InterjectStore::new();
        // Register each source channel once, even for repeated appends.
        assert_eq!(s.append("s1", "a", Vec::new(), Some("feishu")), 1);
        assert_eq!(s.append("s1", "b", Vec::new(), Some("feishu")), 2);
        assert_eq!(s.append("s1", "c", Vec::new(), Some("telegram")), 3);
        match s.poll("s1") {
            PollOutcome::Message {
                delivery,
                receipt_channels,
            } => {
                assert_eq!(delivery.text, "a\n\nb\n\nc");
                assert_eq!(
                    receipt_channels,
                    vec!["feishu".to_string(), "telegram".to_string()]
                );
            }
            _ => panic!("expected message"),
        }
        // The next poll has no remaining receipt channels.
        assert!(matches!(s.poll("s1"), PollOutcome::None));
    }

    #[test]
    fn overwrite_revoke_end_drop_receipt_channels() {
        for op in ["submit", "clear", "remove"] {
            let s = InterjectStore::new();
            s.append("s1", "queued", Vec::new(), Some("feishu"));
            match op {
                "submit" => {
                    s.submit("s1", "gui text", Vec::new());
                    // Replacement preserves the draft but clears its receipt channels.
                    match s.poll("s1") {
                        PollOutcome::Message {
                            receipt_channels, ..
                        } => assert!(receipt_channels.is_empty(), "submit should drop receipts"),
                        _ => panic!("expected message"),
                    }
                }
                "clear" => {
                    assert!(s.clear("s1"));
                    assert!(matches!(s.poll("s1"), PollOutcome::None));
                }
                "remove" => {
                    assert!(s.remove_session("s1"));
                    assert!(matches!(s.poll("s1"), PollOutcome::None));
                }
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn receipt_channels_persist_roundtrip() {
        let dir = std::env::temp_dir().join(format!("ah-interject-rc-{}", uuid::Uuid::new_v4()));
        let path = dir.join("interject.json");
        let s = InterjectStore::new();
        s.append("s1", "a", Vec::new(), Some("feishu"));
        s.append("s1", "b", Vec::new(), Some("slack"));
        s.persist_to(&path).unwrap();
        let restored = InterjectStore::load_from(&path);
        match restored.poll("s1") {
            PollOutcome::Message {
                receipt_channels, ..
            } => assert_eq!(
                receipt_channels,
                vec!["feishu".to_string(), "slack".to_string()]
            ),
            _ => panic!("expected message"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loads_legacy_file_without_receipt_channels() {
        // Legacy snapshots without receipt_channels must retain all messages.
        let dir =
            std::env::temp_dir().join(format!("ah-interject-legacy-{}", uuid::Uuid::new_v4()));
        let path = dir.join("interject.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, r#"{"sessions":{"s1":["旧消息"]}}"#).unwrap();
        let s = InterjectStore::load_from(&path);
        assert_eq!(s.pending_count("s1"), 1);
        assert_eq!(s.view_plain_editable("s1").2, 1);
        let snapshot = s.snapshot("s1");
        assert!(!snapshot[0].0.is_empty());
        assert_eq!(snapshot, InterjectStore::load_from(&path).snapshot("s1"));
        assert!(snapshot[0].1.in_reply_to.is_none());
        match s.poll("s1") {
            PollOutcome::Message {
                delivery,
                receipt_channels,
            } => {
                assert_eq!(delivery.text, "旧消息");
                assert!(receipt_channels.is_empty());
            }
            _ => panic!("expected message"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn attachment_only_entry_round_trips_and_delivers() {
        let dir =
            std::env::temp_dir().join(format!("ah-interject-attachments-{}", uuid::Uuid::new_v4()));
        let path = dir.join("interject.json");
        let file = attachment("/tmp/screenshot.png");
        let s = InterjectStore::new();
        s.append("s1", "", vec![file.clone()], None);
        assert_eq!(s.pending_count("s1"), 1);
        assert_eq!(s.full_text("s1"), "");
        assert_eq!(s.attachments("s1"), vec![file.clone()]);
        s.persist_to(&path).unwrap();

        let restored = InterjectStore::load_from(&path);
        match restored.poll("s1") {
            PollOutcome::Message { delivery, .. } => {
                assert!(delivery.text.is_empty());
                assert_eq!(delivery.attachments, vec![file]);
            }
            _ => panic!("expected message"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_delivery_requeues_exact_entries_at_front() {
        let s = InterjectStore::new();
        s.append(
            "s1",
            "first",
            vec![attachment("/tmp/a.png")],
            Some("feishu"),
        );
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = s.poll("s1")
        else {
            panic!("expected message")
        };
        s.append("s1", "later", Vec::new(), Some("slack"));
        s.requeue_front("s1", delivery, receipt_channels);
        match s.poll("s1") {
            PollOutcome::Message {
                delivery,
                receipt_channels,
            } => {
                assert_eq!(delivery.text, "first\n\nlater");
                assert_eq!(delivery.attachments, vec![attachment("/tmp/a.png")]);
                assert_eq!(receipt_channels, vec!["feishu", "slack"]);
            }
            _ => panic!("expected message"),
        }
    }

    #[test]
    fn take_editable_plain_checked_rolls_back_on_commit_error_or_oversized_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("interject.json");
        let store = InterjectStore::at(path.clone());
        store.append("s1", "keep me safe", Vec::new(), None);
        let rev_before = store.view_plain_editable("s1").2;

        // Oversized text fails before invoking commit and leaves queue untouched.
        assert!(store
            .take_editable_plain_checked("s1", 4, |_, _, _, _| unreachable!())
            .is_none());
        assert_eq!(
            store.view_plain_editable("s1"),
            ("keep me safe".into(), 1, rev_before)
        );

        // Journal write failure rolls back entries and revision in memory and on disk.
        assert!(store
            .take_editable_plain_checked("s1", 1024, |_, _, _, _| Err("disk full".into()))
            .is_none());
        assert_eq!(
            store.view_plain_editable("s1"),
            ("keep me safe".into(), 1, rev_before)
        );
        assert_eq!(InterjectStore::load_from(&path).pending_count("s1"), 1);

        // Queue snapshot write failure rolls back entries and revision in memory.
        let blocked_path = dir.path().join("blocked.json");
        let blocked_store = InterjectStore::at(blocked_path.clone());
        blocked_store.append("s2", "cannot persist removal", Vec::new(), None);
        let rev_blocked = blocked_store.view_plain_editable("s2").2;
        std::fs::remove_file(&blocked_path).unwrap();
        std::fs::create_dir_all(&blocked_path).unwrap();
        assert!(blocked_store
            .take_editable_plain_checked("s2", 1024, |_, _, _, _| Ok(()))
            .is_none());
        assert_eq!(
            blocked_store.view_plain_editable("s2"),
            ("cannot persist removal".into(), 1, rev_blocked)
        );

        // Successful commit removes entries and persists the drained queue.
        let taken = store
            .take_editable_plain_checked("s1", 1024, |text, count, remaining, rev| {
                assert_eq!((text, count, remaining), ("keep me safe", 1, 0));
                assert!(rev > rev_before);
                Ok(())
            })
            .unwrap();
        assert_eq!(taken.0, "keep me safe");
        assert_eq!(store.pending_count("s1"), 0);
        assert_eq!(InterjectStore::load_from(&path).pending_count("s1"), 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn unknown_queue_at_startup_blocks_reordering_and_snapshot_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let queue = InterjectStore::load_from(&path);
        assert!(matches!(queue.take_idle_feishu("s", "owner"), Ok(None)));
        queue.persist();
        let valid_empty = InterjectStore::load_from(&path);
        assert!(matches!(
            valid_empty.take_idle_feishu("s", "owner"),
            Ok(None)
        ));
        valid_empty.reserve_feishu_append()("s", "first", "owner", "operation").unwrap();
        let original = std::fs::read(&path).unwrap();

        // A directory exercises a read error even when running as root.
        // Restore the real file before the next operation, as after a transient failure.
        for read_error in [true, false] {
            if read_error {
                std::fs::remove_file(&path).unwrap();
                std::fs::create_dir(&path).unwrap();
            } else {
                std::fs::write(&path, b"{").unwrap();
            }
            let failed = InterjectStore::load_from(&path);
            if read_error {
                std::fs::remove_dir(&path).unwrap();
            }
            std::fs::write(&path, &original).unwrap();
            assert!(failed.take_idle_feishu("s", "owner").is_err());
            assert!(failed.reserve_feishu_append()("s", "later", "owner", "operation").is_err());
            assert_eq!(failed.pending_count("s"), 0);
            assert!(failed
                .enqueue(&MessageRequest::new(
                    super::super::AgentKind::Claude,
                    "other",
                    Sender::human("test"),
                    "separate",
                    vec![]
                ))
                .is_err());
            failed.persist();
            assert_eq!(std::fs::read(&path).unwrap(), original);
        }
        let restored = InterjectStore::load_from(&path);
        let batch = restored.take_idle_feishu("s", "owner").unwrap().unwrap();
        assert_eq!(
            InterjectStore::merge_text(&batch, "later"),
            "first\n\nlater"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn ordinary_poll_cannot_take_restored_numbered_input_with_the_same_id() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("interject.json");
        let original = InterjectStore::at(path.clone());
        original.reserve_feishu_append()("s", "earlier", "owner", "operation").unwrap();
        let queue = InterjectStore::load_from(&path);
        assert!(!queue.retain_sessions_for(|_, _| false));
        assert!(matches!(queue.poll("s"), PollOutcome::None));
        let turn = Arc::new(());
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = queue.poll_for_turn("s", Arc::downgrade(&turn), false)
        else {
            panic!("Codex must still receive the retained input");
        };
        assert_eq!(delivery.text, "earlier");
        assert_eq!(receipt_channels, ["feishu"]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn numbered_withdrawal_preserves_other_senders_and_ordinary_receipts_on_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let queue = InterjectStore::at(path.clone());
        queue.append_feishu("s", "first", "owner");
        queue.append("s", "ordinary", vec![attachment("note.txt")], Some("slack"));
        queue.append_feishu("s", "private", "other");
        queue.append_feishu("s", "second", "owner");
        queue.persist();
        let queue = InterjectStore::load_from(&path);
        let before = queue.snapshot("s");
        assert_eq!(
            queue.view_numbered_feishu("s", "owner"),
            (2, "first\n\nsecond".into())
        );
        assert!(queue.withdraw_numbered_feishu("s", "owner").unwrap());
        assert!(!queue.withdraw_numbered_feishu("s", "owner").unwrap());
        let queue = InterjectStore::load_from(&path);
        assert_eq!(queue.snapshot("s"), before[1..3]);
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = queue.poll_codex("s")
        else {
            panic!()
        };
        assert_eq!(receipt_channels, ["slack", "feishu"]);
        assert_eq!(
            delivery.read_receipts(receipt_channels).feishu_owners,
            HashSet::from(["other".into()])
        );
        let queue = InterjectStore::load_from(&path);
        assert!(queue.withdraw_numbered_feishu("s", "other").unwrap());
        let queue = InterjectStore::load_from(&path);
        assert_eq!(queue.snapshot("s"), before[1..2]);
        assert!(
            matches!(queue.poll("s"), PollOutcome::Message { receipt_channels, .. } if receipt_channels == ["slack"])
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn failed_numbered_withdrawal_restores_order_and_channels() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let queue = InterjectStore::at(path.clone());
        queue.append_feishu("s", "first", "owner");
        queue.append("s", "ordinary", vec![], Some("slack"));
        queue.append_feishu("s", "second", "owner");
        let before = queue.snapshot("s");
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(queue.withdraw_numbered_feishu("s", "owner").is_err());
        assert_eq!(queue.snapshot("s"), before);
        assert!(
            matches!(queue.poll_codex("s"), PollOutcome::Message { receipt_channels, .. } if receipt_channels == ["feishu", "slack"])
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn numbered_withdrawal_leaves_claimed_batches_and_answers_intact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let queue = InterjectStore::at(path.clone());
        queue.append_feishu("s", "first", "owner");
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = queue.poll_codex("s")
        else {
            panic!()
        };
        assert!(!queue.withdraw_numbered_feishu("s", "owner").unwrap());
        queue.append_feishu("s", "later", "owner");
        assert_eq!(
            queue.view_numbered_feishu("s", "owner"),
            (1, "later".into())
        );
        assert!(queue.withdraw_numbered_feishu("s", "owner").unwrap());
        assert_eq!(InterjectStore::load_from(&path).queued_text("s"), "first");
        queue.requeue_front("s", delivery, receipt_channels);
        let guard = Arc::new(());
        let answer = queue.snapshot_for_answer("s", Arc::downgrade(&guard));
        assert_eq!(queue.view_numbered_feishu("s", "owner").0, 0);
        assert!(queue.withdraw_numbered_feishu("s", "owner").is_err());
        assert!(queue.snapshot("s").is_empty());
        assert_eq!(answer.len(), 1);
        drop(guard);
        assert!(queue.withdraw_numbered_feishu("s", "owner").unwrap());
        assert_eq!(InterjectStore::load_from(&path).pending_count("s"), 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn ordinary_reads_and_edits_leave_numbered_input_and_its_receipt_intact() {
        let store = InterjectStore::new();
        let scope = QueueScope::Ordinary;
        store.append_feishu("s", "first", "owner");
        assert_eq!(store.append("s", "ordinary", vec![], Some("slack")), 1);
        store.append_feishu("s", "second", "owner");
        let ids: Vec<_> = store.snapshot("s").into_iter().map(|(id, _)| id).collect();
        assert_eq!(
            store.view_with_revision_for("s", scope, false).0,
            "ordinary"
        );
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = store.poll("s")
        else {
            panic!("the ordinary hook must receive its own input");
        };
        assert_eq!(delivery.text, "ordinary");
        assert_eq!(receipt_channels, ["slack"]);
        store.requeue_front("s", delivery, receipt_channels);
        assert_eq!(store.queued_text("s"), "first\n\nordinary\n\nsecond");
        let owner = Arc::new(());
        let answer = store.reserve_answer("s", scope, Arc::downgrade(&owner), Some(&ids));
        assert!(answer.numbered_ids.is_empty());
        assert_eq!(answer.entries.len(), 1);
        assert_eq!(answer.entries[0].0, ids[1]);
        let read = store.remove_delivered("s", scope, &ids).unwrap();
        assert_eq!(read.channels, ["slack"]);
        assert!(read.feishu_owners.is_empty());
        drop(owner);
        store.submit("s", "replacement", vec![]);
        assert_eq!(
            store.view_with_revision_for("s", scope, true).0,
            "replacement"
        );
        assert!(store.clear_for("s", scope).unwrap());
        assert!(!store.clear_for("s", scope).unwrap());
        assert!(!store.remove_session_for("s", scope));
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = store.poll_codex("s")
        else {
            panic!("the numbered input must still be queued");
        };
        assert_eq!(delivery.text, "first\n\nsecond");
        assert_eq!(receipt_channels, ["feishu"]);
        assert_eq!(
            delivery.read_receipts(receipt_channels).feishu_owners,
            HashSet::from(["owner".to_owned()])
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn another_session_end_cannot_invalidate_a_codex_write() {
        let dir = tempfile::tempdir().unwrap();
        let store = InterjectStore::at(dir.path().join("interject.json"));
        let turn = Arc::new(());

        store.append_feishu("s", "first", "owner");
        let PollOutcome::Message { delivery, .. } =
            store.poll_for_turn("s", Arc::downgrade(&turn), false)
        else {
            panic!()
        };
        assert!(!store.remove_session_for("s", QueueScope::Ordinary));
        assert!(store.checkpoint_hook("s", &delivery));
        store.requeue_front("s", delivery, vec!["feishu".into()]);
        let idle = store.take_idle_feishu("s", "owner").unwrap().unwrap();
        assert!(!store.remove_session_for("s", QueueScope::Ordinary));
        store.requeue_front("s", idle, vec!["feishu".into()]);
        assert_eq!(store.queued_text("s"), "first");
        assert!(store.remove_session_for("s", QueueScope::Codex));
        assert_eq!(store.pending_count("s"), 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn failed_numbered_append_preserves_previous_revision_and_receipts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let queue = InterjectStore::at(path.clone());
        queue.append("other", "previous", vec![], Some("telegram"));
        let revision = queue.view_with_revision("other", false).3;
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        for sid in ["other", "empty"] {
            assert!(queue.reserve_feishu_append()(sid, "discard", "owner", "failed").is_err());
        }
        assert_eq!(queue.view_with_revision("other", false).3, revision);
        assert_eq!(queue.queued_text("other"), "previous");
        assert!(!queue.inner.lock().unwrap().sessions.contains_key("empty"));
        std::fs::remove_dir(&path).unwrap();
        assert_eq!(
            queue.reserve_feishu_append()("working", "durable", "owner", "saved").unwrap(),
            1
        );
        let restored = InterjectStore::load_from(&path);
        assert_eq!(restored.queued_text("working"), "durable");
        let PollOutcome::Message {
            receipt_channels, ..
        } = restored.poll("other")
        else {
            panic!()
        };
        assert_eq!(receipt_channels, ["telegram"]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn interrupted_numbered_handoff_warns_once_without_changing_later_input() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let queue = InterjectStore::at(path.clone());
        queue.append_feishu("s", "first", "owner");
        queue.persist();
        let PollOutcome::Message { delivery, .. } = queue.poll_codex("s") else {
            panic!()
        };
        // A concurrent save before the writer starts must retain ordinary unread text.
        queue.persist();
        assert_eq!(InterjectStore::load_from(&path).queued_text("s"), "first");
        assert!(queue.checkpoint_hook("s", &delivery));
        assert_eq!(delivery.text, "first");
        queue.append_feishu("s", "second", "owner");
        queue.persist();
        let restarted = InterjectStore::load_from(&path);
        assert!(restarted.take_idle_feishu("s", "other").is_err());
        let PollOutcome::Message {
            delivery: retry,
            receipt_channels,
        } = restarted.poll_codex("s")
        else {
            panic!()
        };
        assert_eq!(receipt_channels, ["feishu"]);
        assert_eq!(
            retry.interjections()[0].message,
            format!("first\n{RECOVERY_WARNING}")
        );
        assert_eq!(retry.interjections()[1].message, "second");
        assert_eq!(
            InterjectStore::merge_text(&retry, "next\nline"),
            format!("first\n{RECOVERY_WARNING}\n\nsecond\n\nnext\nline")
        );
        assert!(restarted.checkpoint_hook("s", &retry));
        let twice = InterjectStore::load_from(&path);
        let last = twice.take_idle_feishu("s", "owner").unwrap().unwrap();
        assert_eq!(last.text, format!("second\n{RECOVERY_WARNING}"));
        assert_eq!(InterjectStore::load_from(&path).pending_count("s"), 0);
        // A definite write failure preserves the original retry budget and queue order.
        restarted.requeue_front("s", retry, receipt_channels);
        restarted.persist();
        let restored = InterjectStore::load_from(&path);
        let batch = restored.take_idle_feishu("s", "owner").unwrap().unwrap();
        assert_eq!(batch.text, format!("first\n{RECOVERY_WARNING}\n\nsecond"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mixed_hook_checkpoint_keeps_notes_attachments_and_other_receipts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let queue = InterjectStore::at(path.clone());
        queue.append(
            "s",
            "ordinary",
            vec![attachment("first.png")],
            Some("slack"),
        );
        let reply = InterjectReply::legacy_quote(Some("note".into()), "prior note", vec![]);
        with_reply(&queue, "reply", vec![attachment("note.txt")], reply);
        queue.append_feishu("s", "numbered", "owner");
        let mut expected = queue.snapshot("s");
        let PollOutcome::Message { delivery, .. } = queue.poll_codex("s") else {
            panic!()
        };
        queue.persist();
        assert_eq!(InterjectStore::load_from(&path).snapshot("s"), expected);
        assert!(queue.checkpoint_hook("s", &delivery));
        expected[2]
            .1
            .message
            .push_str(&format!("\n{RECOVERY_WARNING}"));
        let pending = InterjectStore::load_from(&path);
        assert_eq!(pending.snapshot("s"), expected);
        queue.append("s", "later", vec![], Some("telegram"));
        queue.persist();
        expected.extend(queue.snapshot("s"));
        let restarted = InterjectStore::load_from(&path);
        assert_eq!(restarted.snapshot("s"), expected);
        let PollOutcome::Message {
            delivery: retry,
            receipt_channels,
        } = restarted.poll_codex("s")
        else {
            panic!()
        };
        assert_eq!(receipt_channels, ["slack", "feishu", "telegram"]);
        assert!(restarted.checkpoint_hook("s", &retry));
        expected.remove(2);
        let twice = InterjectStore::load_from(&path);
        assert_eq!(twice.snapshot("s"), expected);
        let PollOutcome::Message {
            receipt_channels, ..
        } = twice.poll_codex("s")
        else {
            panic!()
        };
        assert_eq!(receipt_channels, ["slack", "telegram"]);
        queue.commit_hook("s", delivery);
        queue.persist();
        assert_eq!(InterjectStore::load_from(&path).queued_text("s"), "later");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_mixed_answer_settles_all_rendered_ids_but_warns_only_numbered_input() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let queue = InterjectStore::at(path.clone());
        queue.append_feishu("s", "numbered", "owner");
        queue.append("s", "ordinary", Vec::new(), Some("telegram"));
        let guard = Arc::new(());
        let owner = Arc::downgrade(&guard);
        let ids: Vec<_> = queue
            .snapshot_for_answer("s", owner.clone())
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        queue.append("s", "ordinary", Vec::new(), Some("slack"));
        assert!(queue.checkpoint_answer("s", &owner, &ids, "request"));
        let interrupted = InterjectStore::load_from(&path);
        let entries = interrupted.snapshot("s");
        assert_eq!(
            entries[0].1.message,
            format!("numbered\n{RECOVERY_WARNING}")
        );
        assert_eq!(entries[1].1.message, "ordinary");
        assert_eq!(entries[2].1.message, "ordinary");
        // A further save before the previous terminal result is read must retain both links.
        interrupted.persist();
        let settled = InterjectStore::load_reconciled(&path, |request| {
            assert_eq!(request, "request");
            Ok(ids.clone())
        });
        assert!(settled.checkpointed_requests().is_empty());
        assert_eq!(settled.snapshot("s"), entries[2..]);
        assert_eq!(InterjectStore::load_from(&path).snapshot("s"), entries[2..]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_checkpointed_answer_is_no_longer_editable_until_abandoned() {
        let dir = tempfile::tempdir().unwrap();
        let queue = InterjectStore::at(dir.path().join("queue.json"));
        let guard = Arc::new(());
        let owner = Arc::downgrade(&guard);
        let scope = QueueScope::Codex;
        let file = attachment("/tmp/example.txt");
        queue.append_feishu("s", "first", "owner");
        queue.append("s", "second", vec![file.clone()], Some("slack"));
        let batch = queue.snapshot_for_answer("s", owner.clone());
        let ids: Vec<_> = batch.iter().map(|(id, _)| id.clone()).collect();
        assert!(queue.checkpoint_answer("s", &owner, &ids, "request"));
        assert!(!queue.clear_for("s", scope).unwrap());
        assert!(!queue.clear_for("s", QueueScope::Ordinary).unwrap());
        assert!(queue.snapshot("s").is_empty());
        assert!(queue.pending_sessions().is_empty());
        assert_eq!(queue.pending_for("s", scope), 0);
        assert_eq!(queue.view_with_revision_for("s", scope, true).0, "");
        assert!(queue.queued_attachments("s").is_empty());
        assert!(queue.clear_handoff("s", &owner));
        assert_eq!(
            queue.view_with_revision_for("s", scope, false).0,
            "first\n\nsecond"
        );
        assert_eq!(queue.attachments("s"), [file]);
        assert!(queue.clear_for("s", scope).unwrap());
        assert!(!queue.checkpoint_answer("s", &owner, &ids, "request"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn editing_later_input_keeps_the_answer_and_its_receipts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let queue = InterjectStore::at(path.clone());
        let guard = Arc::new(());
        let owner = Arc::downgrade(&guard);
        let scope = QueueScope::Codex;
        queue.append_feishu("s", "first", "owner");
        queue.append("s", "second", vec![], Some("slack"));
        let batch = queue.snapshot_for_answer("s", owner.clone());
        let ids: Vec<_> = batch.iter().map(|(id, _)| id.clone()).collect();
        queue.append("s", "later", vec![], Some("telegram"));
        assert!(queue.checkpoint_answer("s", &owner, &ids, "request"));
        assert_eq!(queue.view_with_revision_for("s", scope, false).0, "later");
        queue.submit("s", "edited", vec![]);
        assert_eq!(queue.view_with_revision_for("s", scope, true).0, "edited");
        assert_eq!(queue.append_feishu("s", "last", "other"), 2);
        assert!(queue.clear_for("s", scope).unwrap());
        assert!(!queue.clear_for("s", scope).unwrap());
        assert!(queue.snapshot("s").is_empty());
        queue.persist();
        let on_disk = InterjectStore::load_from(&path);
        assert_eq!(
            on_disk.checkpointed_requests(),
            HashSet::from(["request".into()])
        );
        let read = queue.remove_delivered("s", scope, &ids).unwrap();
        assert_eq!(read.channels, ["feishu", "slack"]);
        assert_eq!(read.feishu_owners, HashSet::from(["owner".into()]));
        assert!(queue.remove_delivered("s", scope, &ids).is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn codex_answer_settles_ordinary_receipts_before_later_numbered_input() {
        for unnumbered_feishu in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let queue = InterjectStore::at(dir.path().join("queue.json"));
            queue.append("s", "first", vec![], Some("slack"));
            let mut expected = vec!["slack"];
            if unnumbered_feishu {
                queue.append("s", "legacy", vec![], Some("feishu"));
                expected.push("feishu");
            }
            let guard = Arc::new(());
            let ids: Vec<_> = queue
                .snapshot_for_answer("s", Arc::downgrade(&guard))
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            queue.append_feishu("s", "later", "new");
            let read = queue
                .remove_delivered("s", QueueScope::Codex, &ids)
                .unwrap();
            assert_eq!(read.channels, expected);
            assert!(read.feishu_owners.is_empty());
            drop(guard);
            let batch = queue.take_idle_feishu("s", "new").unwrap().unwrap();
            assert_eq!(batch.text, "later");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_later_withdrawal_cannot_erase_a_consumed_answer_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let queue = InterjectStore::at(dir.path().join("queue.json"));
        queue.append_feishu("s", "first", "sender");
        let guard = Arc::new(());
        let owner = Arc::downgrade(&guard);
        let first = queue.snapshot_for_answer("s", owner.clone());
        let ids = [first[0].0.clone()];
        assert!(queue.checkpoint_answer("s", &owner, &ids, "request"));
        queue.reserve_feishu_append()("s", "later", "sender", "second").unwrap();
        let read = queue
            .remove_delivered("s", QueueScope::Codex, &ids)
            .unwrap();
        assert_eq!(read.channels, ["feishu"]);
        assert_eq!(read.feishu_owners, HashSet::from(["sender".into()]));
        assert_eq!(
            queue.view_numbered_feishu("s", "sender"),
            (1, "later".into())
        );
        assert!(queue.withdraw_numbered_feishu("s", "sender").unwrap());
        assert_eq!(queue.pending_count("s"), 0);
        assert!(queue
            .remove_delivered("s", QueueScope::Codex, &ids)
            .is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mixed_answer_settles_only_its_own_receipts_before_later_numbered_input() {
        for restart in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("queue.json");
            let queue = InterjectStore::at(path.clone());
            queue.append("s", "ordinary", vec![], Some("ios:phone"));
            queue.append_feishu("s", "first", "old");
            let guard = Arc::new(());
            let owner = Arc::downgrade(&guard);
            let ids: Vec<_> = queue
                .snapshot_for_answer("s", owner.clone())
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            assert!(queue.checkpoint_answer("s", &owner, &ids, "request"));
            queue.reserve_feishu_append()("s", "later", "new", "operation").unwrap();
            let queue = if restart {
                InterjectStore::load_reconciled(&path, |request| {
                    assert_eq!(request, "request");
                    Ok(ids.clone())
                })
            } else {
                let read = queue
                    .remove_delivered("s", QueueScope::Codex, &ids)
                    .unwrap();
                assert_eq!(read.channels, ["ios:phone", "feishu"]);
                assert_eq!(read.feishu_owners, HashSet::from(["old".into()]));
                queue
            };
            drop(guard);
            assert!(queue.take_idle_feishu("s", "old").is_err());
            let batch = queue.take_idle_feishu("s", "new").unwrap().unwrap();
            assert_eq!(batch.text, "later");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn answer_checkpoint_covers_only_saved_ids_and_preserves_later_receipts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let queue = InterjectStore::at(path.clone());
        queue.append_feishu("s", "first", "owner");
        let guard = Arc::new(());
        let owner = Arc::downgrade(&guard);
        let first = queue.snapshot_for_answer("s", owner.clone());
        let ids = [first[0].0.clone()];
        queue.append("s", "later", vec![], Some("slack"));
        assert!(queue.checkpoint_answer("s", &owner, &ids, "request"));
        assert!(queue.clear_handoff("s", &owner));
        queue.persist();
        let unread = InterjectStore::load_from(&path);
        assert_eq!(unread.queued_text("s"), "first\n\nlater");

        assert_eq!(
            queue
                .reserve_answer("s", QueueScope::Codex, owner.clone(), Some(&ids))
                .entries
                .len(),
            1
        );
        assert!(queue.checkpoint_answer("s", &owner, &ids, "request"));
        queue.persist();
        queue
            .remove_delivered("s", QueueScope::Codex, &ids)
            .unwrap();
        // A final result settles only the prepared IDs for that exact request.
        let checkpoint = std::fs::read(&path).unwrap();
        let settled = InterjectStore::load_reconciled(&path, |request| {
            assert_eq!(request, "request");
            Ok(ids.to_vec())
        });
        assert_eq!(settled.queued_text("s"), "later");
        let PollOutcome::Message {
            receipt_channels, ..
        } = settled.poll_codex("s")
        else {
            panic!()
        };
        assert_eq!(receipt_channels, ["slack"]);
        // The next launch can be after expiry of the terminal result.
        assert_eq!(InterjectStore::load_from(&path).queued_text("s"), "later");
        assert!(settled.checkpointed_requests().is_empty());
        // Without a final result the same file must retain the uncertain entry.
        std::fs::write(&path, checkpoint).unwrap();
        let restarted = InterjectStore::load_from(&path);
        let restored = restarted.snapshot_for_answer("s", owner.clone());
        assert_eq!(restored[0].0, ids[0]);
        assert_eq!(restored[0].1.message, format!("first\n{RECOVERY_WARNING}"));
        assert_eq!(restored[1].1.message, "later");
        assert!(restarted.checkpoint_answer("s", &owner, &ids, "request"));
        restarted.persist();
        let twice = InterjectStore::load_from(&path);
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = twice.poll_codex("s")
        else {
            panic!()
        };
        assert_eq!(delivery.text, "later");
        assert_eq!(receipt_channels, ["slack"]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn settling_one_answer_preserves_another_checkpoint_across_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let queue = InterjectStore::at(path.clone());
        let first = Arc::new(());
        let second = Arc::new(());
        let prepare = |sid: &str, guard: &Arc<()>| {
            queue.append_feishu(sid, "identical", "owner");
            let owner = Arc::downgrade(guard);
            let id = queue.snapshot_for_answer(sid, owner.clone()).remove(0).0;
            assert!(queue.checkpoint_answer(sid, &owner, std::slice::from_ref(&id), sid));
            id
        };
        let a = prepare("a", &first);
        let b = prepare("b", &second);
        let saved = std::fs::read(&path).unwrap();
        let unavailable = InterjectStore::load_reconciled(&path, |_| anyhow::bail!("offline"));
        assert!(!unavailable.recovery_available());
        assert!(unavailable.pending_sessions().is_empty());
        unavailable.persist();
        assert_eq!(std::fs::read(&path).unwrap(), saved);
        // Only a matching decision and entry pair is conclusive.
        let restored = InterjectStore::load_reconciled(&path, |request| {
            Ok(if request == "a" {
                vec![a.clone(), b.clone()]
            } else {
                Vec::new()
            })
        });
        assert_eq!(restored.pending_count("a"), 0);
        assert_eq!(restored.pending_count("b"), 1);
        assert_eq!(
            restored.checkpointed_requests(),
            HashSet::from(["b".into()])
        );
        let again = InterjectStore::load_reconciled(&path, |request| {
            assert_eq!(request, "b");
            Ok(vec![b.clone()])
        });
        assert!(again.pending_sessions().is_empty());
        assert!(again.checkpointed_requests().is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn idle_merge_accepts_only_the_original_feishu_text_and_checkpoints_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pending.json");
        let s = InterjectStore::at(path.clone());
        assert_eq!(s.append_feishu("sid", "one", "first"), 1);
        assert_eq!(s.append_feishu("sid", "two", "first"), 2);
        s.persist();
        let s = InterjectStore::load_from(&path);
        assert!(s.take_idle_feishu("sid", "other").is_err());
        assert_eq!(s.pending_count("sid"), 2);
        let older = s.take_idle_feishu("sid", "first").unwrap().unwrap();
        assert_eq!(older.text, "one\n\ntwo");
        assert_eq!(s.pending_count("sid"), 0);
        assert_eq!(InterjectStore::load_from(&path).pending_count("sid"), 0);
        assert!(s.take_idle_feishu("sid", "first").is_err());
        s.requeue_front("sid", older, vec!["feishu".into()]);
        s.append("sid", "team", Vec::new(), Some("slack"));
        assert!(s.take_idle_feishu("sid", "first").is_err());
        assert_eq!(s.queued_text("sid"), "one\n\ntwo\n\nteam");
        s.submit("sid", "draft", Vec::new());
        s.append_feishu("sid", "three", "first");
        assert!(s.take_idle_feishu("sid", "first").is_err());
        assert_eq!(s.queued_text("sid"), "one\n\ntwo\n\ndraft\n\nthree");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn idle_preflight_survives_unrelated_saves_and_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let queue = InterjectStore::at(path.clone());
        queue.reserve_feishu_append()("s", "first", "owner", "first-id").unwrap();
        let before = queue.snapshot("s");
        let guard = queue.reserve_idle_feishu("s", "owner").unwrap();
        assert_eq!(guard.batch().unwrap().operation_ids(), ["first-id"]);
        assert!(matches!(queue.poll_codex("s"), PollOutcome::None));
        assert!(queue.reserve_idle_feishu("s", "owner").is_err());
        assert!(!queue.withdraw_numbered_feishu("s", "owner").unwrap());
        assert!(!queue.retain_sessions_for(|_, _| false));
        assert_eq!(InterjectStore::load_from(&path).snapshot("s"), before);
        queue.reserve_feishu_append()("other", "second", "owner", "other-id").unwrap();
        let restarted = InterjectStore::load_from(&path);
        assert_eq!(restarted.snapshot("s"), before);
        assert_eq!(restarted.queued_text("other"), "second");
        drop(guard);
        assert_eq!(queue.snapshot("s"), before);
        let guard = queue.reserve_idle_feishu("s", "owner").unwrap();
        guard.checkpoint().unwrap();
        assert!(guard.checkpoint().is_err());
        assert!(InterjectStore::load_from(&path).snapshot("s").is_empty());
        drop(guard);
        assert!(!queue.has_pending_delivery("s"));
        queue.persist();
        assert!(InterjectStore::load_from(&path).snapshot("s").is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn idle_checkpoint_rechecks_both_empty_and_populated_prefixes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let queue = InterjectStore::at(path.clone());
        let guard = queue.reserve_idle_feishu("s", "owner").unwrap();
        assert!(guard.batch().is_none());
        assert!(queue.has_pending_delivery("s"));
        assert!(!queue.remove_session_for("s", QueueScope::Ordinary));
        assert!(queue.reserve_idle_feishu("s", "owner").is_err());
        guard.checkpoint().unwrap();
        drop(guard);
        assert!(!path.exists());
        let guard = queue.reserve_idle_feishu("s", "owner").unwrap();
        queue.reserve_feishu_append()("s", "first", "owner", "a").unwrap();
        assert!(matches!(queue.poll_codex("s"), PollOutcome::None));
        assert!(guard.checkpoint().is_err());
        drop(guard);
        let guard = queue.reserve_idle_feishu("s", "owner").unwrap();
        queue.reserve_feishu_append()("s", "second", "owner", "b").unwrap();
        assert!(guard.checkpoint().is_err());
        guard.restore().unwrap();
        assert_eq!(queue.queued_text("s"), "first\n\nsecond");
        assert_eq!(
            InterjectStore::load_from(&path).snapshot("s"),
            queue.snapshot("s")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn rejected_idle_dispatch_durably_restores_ids_and_receipts_before_later_input() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let queue = InterjectStore::at(path.clone());
        queue.reserve_feishu_append()("s", "first", "owner", "a").unwrap();
        let guard = queue.reserve_idle_feishu("s", "owner").unwrap();
        guard.checkpoint().unwrap();
        queue.reserve_feishu_append()("s", "second", "owner", "b").unwrap();
        assert_eq!(InterjectStore::load_from(&path).queued_text("s"), "second");
        guard.restore().unwrap();
        let restarted = InterjectStore::load_from(&path);
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = restarted.poll_codex("s")
        else {
            panic!()
        };
        assert_eq!(delivery.operation_ids(), ["a", "b"]);
        assert_eq!(delivery.text, "first\n\nsecond");
        assert_eq!(receipt_channels, ["feishu"]);
        assert_eq!(
            delivery.read_receipts(receipt_channels).feishu_owners,
            HashSet::from(["owner".to_owned()])
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn failed_idle_restore_reports_the_error_and_keeps_the_batch_for_the_next_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let queue = InterjectStore::at(path.clone());
        queue.reserve_feishu_append()("s", "first", "owner", "a").unwrap();
        let guard = queue.reserve_idle_feishu("s", "owner").unwrap();
        guard.checkpoint().unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(guard.restore().is_err());
        assert_eq!(queue.queued_text("s"), "first");
        std::fs::remove_dir(&path).unwrap();
        queue.persist();
        assert_eq!(
            InterjectStore::load_from(&path).snapshot("s"),
            queue.snapshot("s")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_idle_reservation_cannot_cross_an_explicit_removal() {
        let queue = InterjectStore::new();
        queue.append_feishu("s", "first", "owner");
        let guard = queue.reserve_idle_feishu("s", "owner").unwrap();
        assert!(queue.remove_session_for("s", QueueScope::Codex));
        queue.append_feishu("s", "replacement", "owner");
        assert!(guard.checkpoint().is_err());
        drop(guard);
        assert_eq!(queue.queued_text("s"), "replacement");
        let guard = queue.reserve_idle_feishu("s", "owner").unwrap();
        guard.checkpoint().unwrap();
        assert!(queue.remove_session_for("s", QueueScope::Codex));
        assert!(guard.restore().is_err());
        assert!(!queue.has_pending_delivery("s"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_unwritable_checkpoint_keeps_the_whole_batch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pending.json");
        std::fs::create_dir(&path).unwrap();
        let s = InterjectStore::at(path);
        s.append_feishu("s", "first", "scope");
        assert!(s.take_idle_feishu("s", "scope").is_err());
        assert_eq!(s.queued_text("s"), "first");
        assert!(
            matches!(s.poll_codex("s"), PollOutcome::Message { receipt_channels, .. } if receipt_channels == ["feishu"])
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_explicit_removal_cannot_recover_an_old_failed_write() {
        let store = InterjectStore::new();
        store.append_feishu("s", "one", "scope");
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = store.poll_codex("s")
        else {
            panic!()
        };
        store.remove_session_for("s", QueueScope::Codex);
        store.append_feishu("s", "two", "scope");
        store.requeue_front("s", delivery, receipt_channels);
        assert_eq!(store.queued_text("s"), "two");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn pending_hook_writes_cannot_be_overtaken_by_idle_input() {
        let store = InterjectStore::new();
        assert!(!store.has_pending_delivery("s"));
        store.append("s", "one", vec![], Some("slack"));
        assert!(store.has_pending_delivery("s"));
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = store.poll("s")
        else {
            panic!()
        };
        assert!(store.has_pending_delivery("s"));
        assert!(store.take_idle_feishu("s", "scope").is_err());
        store.requeue_front("s", delivery, receipt_channels);
        assert_eq!(store.queued_text("s"), "one");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn queued_reads_belong_to_the_consumed_sender_and_not_to_later_appends() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("pending.json");
        let s = InterjectStore::at(path.clone());
        s.append_feishu("s", "first", "original");
        let id = s.snapshot("s")[0].0.clone();
        s.append("s", "second", Vec::new(), Some("slack"));
        s.persist();
        let s = InterjectStore::load_from(&path);
        let owner = Arc::new(());
        let batch = s.reserve_answer(
            "s",
            QueueScope::Codex,
            Arc::downgrade(&owner),
            Some(std::slice::from_ref(&id)),
        );
        assert_eq!(batch.numbered_ids.as_slice(), std::slice::from_ref(&id));
        let read = s.remove_delivered("s", QueueScope::Codex, &[id]).unwrap();
        assert_eq!(read.channels, ["feishu"]);
        assert_eq!(read.feishu_owners, HashSet::from(["original".to_owned()]));
        s.append_feishu("s", "third", "original");
        s.append_feishu("s", "fourth", "new");
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = s.poll_codex("s")
        else {
            panic!()
        };
        let read = delivery.read_receipts(receipt_channels);
        assert_eq!(read.channels, ["slack", "feishu"]);
        assert_eq!(
            read.feishu_owners,
            HashSet::from(["original".to_owned(), "new".to_owned()])
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn pruning_after_restart_keeps_only_numbered_entries_until_explicit_removal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("interject.json");
        let queue = InterjectStore::at(path.clone());
        queue.append("s", "ordinary", vec![], Some("slack"));
        queue.append_feishu("s", "first", "owner");
        queue.append("s", "unnumbered", vec![], Some("feishu"));
        queue.append_feishu("s", "second", "owner");
        queue.append("other", "ordinary", vec![], Some("feishu"));
        let original = queue.snapshot("s");
        queue.persist();

        let restored = InterjectStore::load_from(&path);
        assert!(restored.retain_sessions_for(|_, _| false));
        assert_eq!(restored.pending_count("other"), 0);
        assert_eq!(
            restored.snapshot("s"),
            [original[1].clone(), original[3].clone()]
        );
        assert!(!restored.retain_sessions_for(|_, _| false));
        restored.persist();

        let restored = InterjectStore::load_from(&path);
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = restored.poll_codex("s")
        else {
            panic!("missing numbered input")
        };
        assert_eq!(receipt_channels, ["feishu"]);
        assert_eq!(delivery.text, "first\n\nsecond");
        assert!(restored.checkpoint_hook("s", &delivery));
        assert!(!restored.retain_sessions_for(|_, _| false));
        assert!(restored.remove_session_for("s", QueueScope::Codex));
        // A failed write completing after explicit removal cannot restore the batch.
        restored.requeue_front("s", delivery, receipt_channels);
        restored.persist();
        assert!(InterjectStore::load_from(&path)
            .pending_sessions()
            .is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_retired_cli_keeps_unread_feishu_text_until_submission_or_explicit_removal() {
        let dir = tempfile::tempdir().unwrap();
        let s = InterjectStore::at(dir.path().join("pending.json"));
        s.append_feishu("cli", "earlier", "owner");
        s.append("ordinary", "other", vec![], Some("feishu"));
        s.append_feishu("unknown", "unregistered", "owner");
        assert!(s.retain_sessions_for(|sid, unread| sid != "unknown" && unread));
        assert_eq!(s.queued_text("cli"), "earlier");
        assert_eq!(s.pending_count("unknown"), 0);
        assert_eq!(s.pending_count("ordinary"), 0);
        assert!(s.remove_session_for("cli", QueueScope::Codex));
        assert_eq!(s.pending_count("cli"), 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn terminal_exit_preserves_numbered_owners_and_withdrawal_across_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let queue = InterjectStore::at(path.clone());
        queue.reserve_feishu_append()("s", "first", "owner", "a").unwrap();
        queue.append("s", "ordinary", vec![], Some("slack"));
        queue.append("s", "unnumbered", vec![], Some("feishu"));
        queue.reserve_feishu_append()("s", "second", "other", "b").unwrap();
        assert!(queue.end_session_for("s", QueueScope::Codex));
        assert!(!queue.end_session_for("s", QueueScope::Codex));
        queue.persist();

        let queue = InterjectStore::load_from(&path);
        assert_eq!(queue.queued_text("s"), "first\n\nsecond");
        assert!(matches!(queue.poll("s"), PollOutcome::None));
        assert_eq!(
            queue.view_numbered_feishu("s", "other"),
            (1, "second".into())
        );
        assert!(queue.reserve_idle_feishu("s", "owner").is_err());
        assert!(!queue.withdraw_numbered_feishu("s", "unknown").unwrap());
        assert!(queue.withdraw_numbered_feishu("s", "other").unwrap());

        let queue = InterjectStore::load_from(&path);
        let batch = queue.take_idle_feishu("s", "owner").unwrap().unwrap();
        assert_eq!(batch.operation_ids(), ["a"]);
        assert_eq!(InterjectStore::merge_text(&batch, "new"), "first\n\nnew");
        assert_eq!(
            batch.read_receipts(vec!["feishu".into()]).feishu_owners,
            HashSet::from(["owner".to_owned()])
        );
        assert_eq!(InterjectStore::load_from(&path).pending_count("s"), 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn terminal_exit_revokes_an_unwritten_hook_and_restores_numbered_order_once() {
        let queue = InterjectStore::new();
        queue.append("s", "ordinary", vec![], Some("slack"));
        queue.append_feishu("s", "first", "owner");
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = queue.poll_codex("s")
        else {
            panic!()
        };
        queue.append_feishu("s", "second", "owner");
        assert!(!queue.end_session_for("s", QueueScope::Ordinary));
        assert!(queue.end_session_for("s", QueueScope::Codex));
        assert!(!queue.checkpoint_hook("s", &delivery));
        queue.requeue_front("s", delivery, receipt_channels);
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = queue.poll_codex("s")
        else {
            panic!()
        };
        assert_eq!(delivery.text, "first\n\nsecond");
        assert_eq!(receipt_channels, ["feishu"]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn terminal_exit_during_a_hook_leaves_only_numbered_recovery_to_the_writer() {
        for failed in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("queue.json");
            let queue = InterjectStore::at(path.clone());
            queue.append("s", "ordinary", vec![], Some("slack"));
            queue.append_feishu("s", "first", "owner");
            let PollOutcome::Message {
                delivery,
                receipt_channels,
            } = queue.poll_codex("s")
            else {
                panic!()
            };
            assert!(queue.checkpoint_hook("s", &delivery));
            assert!(queue.end_session_for("s", QueueScope::Codex));
            assert!(queue.reserve_idle_feishu("s", "owner").is_err());
            queue.persist();
            let interrupted = InterjectStore::load_from(&path);
            let prefix = interrupted.reserve_idle_feishu("s", "owner").unwrap();
            assert_eq!(
                prefix.batch().unwrap().text,
                format!("first\n{RECOVERY_WARNING}")
            );
            if failed {
                queue.requeue_front("s", delivery, receipt_channels);
            } else {
                queue.commit_hook("s", delivery);
            }
            queue.persist();
            let settled = InterjectStore::load_from(&path);
            assert_eq!(settled.queued_text("s"), if failed { "first" } else { "" });
            assert!(settled.reserve_idle_feishu("s", "owner").is_ok());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn terminal_exit_respects_idle_cancellation_rejection_and_uncertain_dispatch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let queue = InterjectStore::at(path.clone());
        queue.reserve_feishu_append()("s", "first", "owner", "a").unwrap();
        let guard = queue.reserve_idle_feishu("s", "owner").unwrap();
        assert!(!queue.end_session_for("s", QueueScope::Codex));
        queue.persist();
        assert_eq!(InterjectStore::load_from(&path).queued_text("s"), "first");
        drop(guard);
        assert_eq!(queue.queued_text("s"), "first");

        let guard = queue.reserve_idle_feishu("s", "owner").unwrap();
        guard.checkpoint().unwrap();
        assert!(!queue.end_session_for("s", QueueScope::Codex));
        guard.restore().unwrap();
        assert_eq!(InterjectStore::load_from(&path).queued_text("s"), "first");

        let guard = queue.reserve_idle_feishu("s", "owner").unwrap();
        assert!(!queue.end_session_for("s", QueueScope::Codex));
        guard.checkpoint().unwrap();
        drop(guard);
        queue.persist();
        assert_eq!(InterjectStore::load_from(&path).pending_count("s"), 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn numbered_operation_replay_checks_owner_and_does_not_republish() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let store = InterjectStore::load_from(&path);
        let append = |owner, id| store.reserve_feishu_append()("s", "same", owner, id);
        assert_eq!(append("one", "first").unwrap(), 1);
        let revision = store
            .view_with_revision_for("s", QueueScope::Codex, false)
            .3;
        assert_eq!(append("one", "first").unwrap(), 1);
        assert!(append("other", "first").is_err());
        assert!(store.reserve_feishu_append()("other", "same", "one", "first").is_err());
        assert_eq!(
            store
                .view_with_revision_for("s", QueueScope::Codex, false)
                .3,
            revision
        );
        assert_eq!(append("one", "second").unwrap(), 2);
        let restored = InterjectStore::load_from(&path);
        let PollOutcome::Message { delivery, .. } = restored.poll_codex("s") else {
            panic!()
        };
        assert_eq!(delivery.operation_ids(), ["first", "second"]);
        assert_eq!(delivery.text, "same\n\nsame");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn later_ordinary_input_can_pass_an_answer_but_numbered_input_waits() {
        let store = InterjectStore::new();
        store.append_feishu("s", "first", "owner");
        let first = Arc::new(());
        let claimed = store.reserve_answer("s", QueueScope::Codex, Arc::downgrade(&first), None);
        store.append_feishu("s", "next", "owner");
        store.append("s", "ordinary", vec![], Some("slack"));
        let second = Arc::new(());
        let retry = store.reserve_answer(
            "s",
            QueueScope::Codex,
            Arc::downgrade(&second),
            Some(&claimed.numbered_ids),
        );
        assert!(retry.entries.is_empty());
        assert!(retry.blocked_ids.contains(&claimed.numbered_ids[0]));
        assert!(!store.clear_handoff("s", &Arc::downgrade(&second)));
        let PollOutcome::Message { delivery, .. } = store.poll_codex("s") else {
            panic!()
        };
        assert_eq!(delivery.text, "ordinary");
        assert!(matches!(store.poll_codex("s"), PollOutcome::None));
        assert!(store.clear_handoff("s", &Arc::downgrade(&first)));
        let PollOutcome::Message { delivery, .. } = store.poll_codex("s") else {
            panic!()
        };
        assert_eq!(delivery.text, "first\n\nnext");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn restored_legacy_numbered_and_ordinary_entries_keep_their_scopes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let legacy = serde_json::json!({
            "sessions": {"s":["first","  ordinary"]},
            "ids":{"s":["a","b"]},
            "feishu_owners":{"a":"owner"},
            "receipt_channels":{"s":["feishu","slack"]}
        });
        std::fs::write(&path, legacy.to_string()).unwrap();
        let store = InterjectStore::load_from(&path);
        assert_eq!(store.view_remote("s", false).0, "  ordinary");
        assert_eq!(store.view_numbered_feishu("s", "owner").1, "first");
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = store.poll("s")
        else {
            panic!()
        };
        assert_eq!(delivery.operation_ids(), ["b"]);
        assert_eq!(receipt_channels, ["slack"]);
        drop(delivery);
        store.persist();
        let store = InterjectStore::load_from(&path);
        assert!(matches!(store.poll_for_stop("s"), PollOutcome::None));
        assert!(matches!(
            store.poll_for_turn("s", Weak::new(), false),
            PollOutcome::None
        ));
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = store.poll_codex("s")
        else {
            panic!()
        };
        assert_eq!(delivery.text, "first");
        assert_eq!(receipt_channels, ["feishu"]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn ambiguous_numbered_snapshot_is_preserved_until_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        for data in [
            serde_json::json!({"sessions":{"s":["text"]},"feishu_owners":{"missing":"owner"}}),
            serde_json::json!({"sessions":{"s":["one","two"]},"ids":{"s":["a","a"]},"feishu_owners":{"a":"owner"}}),
            serde_json::json!({"sessions":{"s":["one"]},"ids":{"s":["a"]},"uncertain_feishu":["a"]}),
            serde_json::json!({"sessions":{"s":["one"]},"senders":{"s":[{"kind":"human","surface":"feishu-numbered"}]}}),
        ] {
            std::fs::write(&path, data.to_string()).unwrap();
            let store = InterjectStore::load_from(&path);
            assert!(!store.recovery_available());
            assert!(matches!(store.poll("s"), PollOutcome::None));
            store.persist();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), data.to_string());
        }
    }

    #[test]
    fn releasing_one_answer_preserves_the_other_claim_and_its_receipt() {
        let store = InterjectStore::new();
        let scope = QueueScope::Ordinary;
        store.append("s", "first", Vec::new(), Some("slack"));
        let first = Arc::new(());
        let initial = store.reserve_answer("s", scope, Arc::downgrade(&first), None);
        let first_id = &initial.entries[0].0;
        store.append("s", "later", Vec::new(), Some("ios:phone"));
        let later = Arc::new(());
        let second = store.reserve_answer("s", scope, Arc::downgrade(&later), None);
        assert_eq!(second.entries.len(), 1);
        assert_eq!(second.entries[0].1.message, "later");
        assert!(store.clear_handoff("s", &Arc::downgrade(&later)));
        assert_eq!(store.view_remote("s", false).0, "later");
        let read = store
            .remove_delivered("s", scope, std::slice::from_ref(first_id))
            .unwrap();
        assert_eq!(read.channels, ["slack"]);
        assert!(store
            .remove_delivered("s", scope, std::slice::from_ref(first_id))
            .is_none());
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = store.poll("s")
        else {
            panic!()
        };
        assert_eq!(delivery.text, "later");
        assert_eq!(receipt_channels, ["ios:phone"]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn idle_prefix_leaves_notices_and_preserves_order_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let store = InterjectStore::load_from(&path);
        store.append_feishu("s", "first", "owner");
        let notice = MessageRequest::new(
            crate::agents::AgentKind::Codex,
            "s",
            Sender::SystemNotice {
                code: "unmute".into(),
            },
            "notice",
            vec![],
        );
        store.enqueue(&notice).unwrap();
        store.append_feishu("s", "last", "owner");
        let older = store.take_idle_feishu("s", "owner").unwrap().unwrap();
        assert_eq!(
            InterjectStore::merge_text(&older, "new"),
            "first\n\nlast\n\nnew"
        );
        let restored = InterjectStore::load_from(&path);
        assert!(matches!(restored.poll_for_stop("s"), PollOutcome::None));
        let PollOutcome::Message { delivery, .. } = restored.poll("s") else {
            panic!()
        };
        assert_eq!(delivery.text, "notice");
        store.requeue_front("s", older, vec!["feishu".into()]);
        let PollOutcome::Message { delivery, .. } = store.poll_codex("s") else {
            panic!()
        };
        assert_eq!(delivery.text, "first\n\nnotice\n\nlast");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn remote_edits_keep_numbered_items_and_never_publish_their_text_to_other_agents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");
        let store = InterjectStore::load_from(&path);
        store.append("s", "first", vec![], None);
        let draft = store.view_remote("s", true).3;
        store.append_feishu("s", "private", "owner");
        assert_eq!(store.view_remote("s", false).0, "first");
        let (text, count, editable, revision) =
            store.view_remote_for("s", QueueScope::Codex, false);
        assert_eq!((text.as_str(), count, editable), ("first\n\nprivate", 2, 1));
        let mut edit = MessageRequest::new(
            crate::agents::AgentKind::Codex,
            "s",
            Sender::human("test"),
            "edit",
            vec![],
        );
        edit.queue_mode = QueueMode::ReplacePlainOrdinary;
        edit.expected_queue_revision = Some(draft);
        assert!(matches!(
            store.enqueue(&edit),
            Err(EnqueueError::QueueChanged)
        ));
        edit.expected_queue_revision = Some(revision);
        assert_eq!(store.enqueue(&edit).unwrap(), 2);
        assert_eq!(
            store.view_remote_for("s", QueueScope::Codex, true).0,
            "edit"
        );
        let taken = store
            .take_editable_plain_checked_for("s", QueueScope::Ordinary, 64, |_, _, _, _| Ok(()))
            .unwrap();
        assert_eq!((taken.0.as_str(), taken.1, taken.2), ("edit", 1, 0));
        let restarted = InterjectStore::load_from(&path);
        assert!(matches!(
            restarted.poll_budgeted("s", false, 64, |_| 1).0,
            PollOutcome::None
        ));
        assert_eq!(
            restarted.view_numbered_feishu("s", "owner"),
            (1, "private".to_owned())
        );
    }
}
