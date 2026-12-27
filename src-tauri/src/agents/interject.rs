//! Durable per-session hook queues. Hook polls and pending answers share one claim boundary.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::messenger::{MessageRequest, QueueMode, Sender};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::annotations::{self, UserAnnotation};
use crate::models::{FileAttachment, Interjection};
use crate::paths;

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

#[derive(Debug, Clone, PartialEq, Eq)]
struct InterjectEntry {
    id: String,
    sender: Sender,
    in_flight: bool,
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

impl InterjectEntry {
    fn tag(&self) -> Option<&str> {
        notice_tag(&self.sender)
    }

    fn eligible(&self, stop: bool) -> bool {
        !self.in_flight && !(stop && self.sender.is_notice())
    }

    fn visible(&self) -> bool {
        !self.in_flight && !self.sender.is_notice()
    }

    fn editable_plain(&self) -> bool {
        self.editable() && self.attachments.is_empty()
    }

    fn editable(&self) -> bool {
        !self.in_flight && self.reply.is_none() && matches!(self.sender, Sender::Human { .. })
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
            message: self.text.clone(),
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
    entries: Vec<InterjectEntry>,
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
            entries,
            text,
            attachments,
        }
    }

    /// A failed write must rebuild live notices from their source before requeueing.
    pub(crate) fn exclude_notice(&mut self, tag: &str) -> bool {
        let len = self.entries.len();
        self.entries.retain(|e| e.tag() != Some(tag));
        self.entries.len() != len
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

#[derive(Clone, Default)]
struct Entry {
    entries: Vec<InterjectEntry>,
    // Older files registered receipts per session instead of per sender.
    receipt_channels: Vec<String>,
}

impl Entry {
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

    fn pending(&self) -> usize {
        self.entries.iter().filter(|item| item.visible()).count()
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
        if !self.has_messages() {
            channels.append(&mut self.receipt_channels);
        }
        (taken, channels)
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
    #[serde(default)]
    replies: HashMap<String, Vec<Option<InterjectReply>>>,
    /// session → 待「已阅读」回执的来源渠道。老文件无此字段 → 默认空（向后兼容，不动 `sessions` 格式）。
    #[serde(default)]
    receipt_channels: HashMap<String, Vec<String>>,
}

#[derive(Default)]
struct Queues {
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
    persist_lock: Mutex<()>,
}

/// 条目拼接分隔（多条按空行合成一条消息一次性送达，D2）。
const JOIN_SEP: &str = "\n\n";

fn join_text<'a>(entries: impl IntoIterator<Item = &'a InterjectEntry>) -> String {
    entries
        .into_iter()
        .map(|entry| entry.text.as_str())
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
        }
    }

    /// 从 `interject.json` 还原待送达条目（缺失/解析失败 → 空）。已结束会话的残留条目
    /// 由 daemon 周期 tick 的 `retain_sessions` 与 session-end 事件清理。
    pub fn load() -> Self {
        Self::load_from(&paths::interject_file())
    }

    pub(crate) fn load_from(path: &Path) -> Self {
        let store = Self::at(path.to_owned());
        let Ok(text) = std::fs::read_to_string(path) else {
            return store;
        };
        let Ok(parsed) = serde_json::from_str::<Persisted>(&text) else {
            return store;
        };
        let mut map = store.inner.lock().unwrap();
        let next_revision = parsed
            .next_revision
            .max(parsed.revisions.values().copied().max().unwrap_or_default())
            .max(u64::from(!parsed.sessions.is_empty()));
        map.next_revision = next_revision;
        for (sid, texts) in parsed.sessions {
            let attachment_groups = parsed.attachments.get(&sid).cloned().unwrap_or_default();
            let ids = parsed.ids.get(&sid).map(Vec::as_slice).unwrap_or_default();
            let replies = parsed
                .replies
                .get(&sid)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let entries: Vec<InterjectEntry> = texts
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
                        InterjectEntry {
                            id,
                            sender: parsed
                                .senders
                                .get(&sid)
                                .and_then(|items| items.get(index))
                                .cloned()
                                .unwrap_or_else(|| Sender::human("legacy")),
                            in_flight: false,
                            text,
                            attachments,
                            reply,
                        }
                    })
                })
                .collect();
            // A tagged pointer is reconstructed from live requests after a daemon handoff.
            let mut entries = entries;
            entries.retain(|e| e.tag().is_none());
            if !sid.is_empty() && !entries.is_empty() {
                // 仅为仍有待送达条目的 session 恢复来源渠道（回执只在消息被消费时才有意义）。
                let receipt_channels: Vec<String> = parsed
                    .receipt_channels
                    .get(&sid)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|c| !c.trim().is_empty())
                    .collect();
                let revision = parsed.revisions.get(&sid).copied().unwrap_or(next_revision);
                map.revisions.insert(sid.clone(), revision);
                map.sessions.insert(
                    sid,
                    Entry {
                        entries,
                        receipt_channels,
                    },
                );
            }
        }
        drop(map);
        store
    }

    /// Persist queue changes atomically without blocking hook lookups on file I/O.
    pub fn persist(&self) {
        if let Err(error) = self.persist_to(&self.path) {
            eprintln!("askhuman: cannot persist interjections: {error}");
        }
    }

    fn persist_to(&self, path: &Path) -> anyhow::Result<()> {
        // A slower write must never overwrite a newer snapshot.
        let _persist = self.persist_lock.lock().unwrap();
        let data = {
            let map = self.inner.lock().unwrap();
            Self::snapshot_for_disk(&map)
        };
        Self::write_snapshot(path, &data)
    }

    fn snapshot_for_disk(queues: &Queues) -> Persisted {
        let map = &queues.sessions;
        Persisted {
            next_revision: queues.next_revision,
            revisions: map
                .keys()
                .filter_map(|sid| {
                    queues
                        .revisions
                        .get(sid)
                        .map(|&revision| (sid.clone(), revision))
                })
                .collect(),
            senders: map
                .iter()
                .map(|(sid, e)| {
                    (
                        sid.clone(),
                        e.entries.iter().map(|entry| entry.sender.clone()).collect(),
                    )
                })
                .collect(),
            sessions: map
                .iter()
                .filter(|(_, e)| !e.entries.is_empty())
                .map(|(k, e)| {
                    (
                        k.clone(),
                        e.entries.iter().map(|entry| entry.text.clone()).collect(),
                    )
                })
                .collect(),
            attachments: map
                .iter()
                .filter(|(_, e)| {
                    !e.entries.is_empty()
                        && e.entries.iter().any(|entry| !entry.attachments.is_empty())
                })
                .map(|(k, e)| {
                    (
                        k.clone(),
                        e.entries
                            .iter()
                            .map(|entry| entry.attachments.clone())
                            .collect(),
                    )
                })
                .collect(),
            receipt_channels: map
                .iter()
                .filter(|(_, e)| !e.entries.is_empty() && !e.receipt_channels.is_empty())
                .map(|(k, e)| (k.clone(), e.receipt_channels.clone()))
                .collect(),
            ids: map
                .iter()
                .filter(|(_, e)| !e.entries.is_empty())
                .map(|(k, e)| {
                    (
                        k.clone(),
                        e.entries.iter().map(|entry| entry.id.clone()).collect(),
                    )
                })
                .collect(),
            replies: map
                .iter()
                .filter(|(_, e)| e.entries.iter().any(|entry| entry.reply.is_some()))
                .map(|(k, e)| {
                    (
                        k.clone(),
                        e.entries.iter().map(|entry| entry.reply.clone()).collect(),
                    )
                })
                .collect(),
        }
    }

    fn write_snapshot(path: &Path, data: &Persisted) -> anyhow::Result<()> {
        let json = serde_json::to_string_pretty(data)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension(format!("json.tmp-{}", uuid::Uuid::new_v4()));
        std::fs::write(&tmp, json.as_bytes())?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// A failed checkpoint must leave both the draft and any replaced messages intact.
    pub(crate) fn enqueue(&self, request: &MessageRequest) -> Result<usize, EnqueueError> {
        let sid = &request.session_id;
        if let Some(tag) = notice_tag(&request.sender) {
            return Ok(self.upsert_tagged_notice(sid, tag, &request.text));
        }
        let _persist = self.persist_lock.lock().unwrap();
        let mut map = self.inner.lock().unwrap();
        let attachments = normalize_attachments(request.attachments.clone());
        let text = request.attributed_text().trim().to_owned();
        if let Some(e) = map.sessions.get(sid) {
            if let Some(existing) = e
                .entries
                .iter()
                .find(|entry| entry.id == request.operation_id)
            {
                if !(existing.text == text
                    && existing.sender == request.sender
                    && existing.attachments == attachments
                    && existing.reply == request.reply_context)
                {
                    return Err(EnqueueError::Io(anyhow::anyhow!(
                        "conflicting interjection"
                    )));
                }
                return Ok(e.pending());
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
            e.entries.push(InterjectEntry {
                id: request.operation_id.clone(),
                text,
                attachments,
                reply: request.reply_context.clone(),
                sender: request.sender.clone(),
                in_flight: false,
            });
        }
        let count = e.pending();
        if e.entries.is_empty() {
            map.sessions.remove(sid);
        }
        let previous_revision = map.revisions.get(sid).copied();
        if !request.sender.is_notice() {
            map.bump(sid);
        }
        if !(cfg!(test) && self.path.as_os_str().is_empty()) {
            if let Err(error) = Self::write_snapshot(&self.path, &Self::snapshot_for_disk(&map)) {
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
                sender: Sender::SystemNotice {
                    code: format!("tagged/{tag}"),
                },
                in_flight: false,
                text: text.into(),
                attachments: Vec::new(),
                reply: None,
            });
        }
        q.pending()
    }

    pub(crate) fn remove_tagged_notice(&self, sid: &str, tag: &str) -> bool {
        let mut map = self.inner.lock().unwrap();
        let Some(q) = map.sessions.get_mut(sid) else {
            return false;
        };
        let before = q.entries.len();
        q.entries.retain(|e| e.in_flight || e.tag() != Some(tag));
        let changed = q.entries.len() != before;
        if q.entries.is_empty() {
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

    pub fn clear(&self, session_id: &str) -> bool {
        let mut map = self.inner.lock().unwrap();
        let Some(e) = map.sessions.get_mut(session_id) else {
            return false;
        };
        let before = e.entries.len();
        e.entries
            .retain(|entry| entry.in_flight || entry.sender.is_notice());
        if !e.has_messages() {
            e.receipt_channels.clear();
        }
        let changed = e.entries.len() != before;
        if e.entries.is_empty() {
            map.sessions.remove(session_id);
        }
        if changed {
            map.bump(session_id);
        }
        changed
    }

    /// Read text, count and files under the same lock. A hook can poll during composition.
    pub fn view(&self, sid: &str, editable: bool) -> (String, usize, Vec<FileAttachment>) {
        let (text, count, files, _) = self.view_with_revision(sid, editable);
        (text, count, files)
    }

    pub fn view_with_revision(
        &self,
        sid: &str,
        editable: bool,
    ) -> (String, usize, Vec<FileAttachment>, u64) {
        let map = self.inner.lock().unwrap();
        let revision = map.revision(sid);
        let Some(entry) = map.sessions.get(sid) else {
            return (String::new(), 0, Vec::new(), revision);
        };
        let items = entry.entries.iter().filter(|item| {
            if editable {
                item.editable()
            } else {
                item.visible()
            }
        });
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
    pub fn view_remote(&self, sid: &str, editable_only: bool) -> (String, usize, usize, u64) {
        let map = self.inner.lock().unwrap();
        let revision = map.revision(sid);
        let Some(e) = map.sessions.get(sid) else {
            return (String::new(), 0, 0, revision);
        };
        let text = if editable_only {
            join_text(e.entries.iter().filter(|item| item.editable_plain()))
        } else {
            join_text(e.entries.iter().filter(|item| item.visible()))
        };
        let editable = e
            .entries
            .iter()
            .filter(|item| item.editable_plain())
            .count();
        (text, e.pending(), editable, revision)
    }

    pub fn take_editable_plain(&self, sid: &str) -> (String, usize, usize, u64) {
        let mut map = self.inner.lock().unwrap();
        let Some(e) = map.sessions.get_mut(sid) else {
            return (String::new(), 0, 0, map.revision(sid));
        };
        let (taken, _) = e.take(InterjectEntry::editable_plain);
        let remaining = e.pending();
        if e.entries.is_empty() {
            map.sessions.remove(sid);
        }
        if !taken.is_empty() {
            map.bump(sid);
        }
        (join_text(&taken), taken.len(), remaining, map.revision(sid))
    }

    /// Atomically recalls plain editable entries only after `commit` durably records the response
    /// and the text fits within `max_bytes`. Rolls back in-memory removal if `commit` fails.
    pub fn take_editable_plain_checked(
        &self,
        sid: &str,
        max_bytes: usize,
        mut commit: impl FnMut(&str, usize, usize, u64) -> Result<(), String>,
    ) -> Option<(String, usize, usize, u64)> {
        let _persist = self.persist_lock.lock().unwrap();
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
                let remaining = e.pending();
                if e.entries.is_empty() {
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
            if let Err(error) = Self::write_snapshot(&self.path, &Self::snapshot_for_disk(&map)) {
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

    /// Select and reserve the same entries under one lock, including during recovery.
    pub(crate) fn claim_ids(
        &self,
        session_id: &str,
        only: Option<&[String]>,
    ) -> Vec<(String, Interjection)> {
        let mut map = self.inner.lock().unwrap();
        let Some(e) = map.sessions.get_mut(session_id) else {
            return Vec::new();
        };
        let claimed: Vec<_> = e
            .entries
            .iter_mut()
            .filter(|item| item.visible() && only.is_none_or(|ids| ids.contains(&item.id)))
            .map(|item| {
                item.in_flight = true;
                (item.id.clone(), item.interjection())
            })
            .collect();
        if !claimed.is_empty() {
            map.bump(session_id);
        }
        claimed
    }

    #[cfg(test)]
    pub(crate) fn snapshot(&self, session_id: &str) -> Vec<(String, Interjection)> {
        let map = self.inner.lock().unwrap();
        map.sessions
            .get(session_id)
            .into_iter()
            .flat_map(|e| &e.entries)
            .filter(|item| !item.sender.is_notice() && !item.in_flight)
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

    pub(crate) fn complete_claimed(&self, session_id: &str, ids: &[String]) -> Option<Vec<String>> {
        let mut map = self.inner.lock().unwrap();
        let e = map.sessions.get_mut(session_id)?;
        let (entries, receipts) = e.take(|item| item.in_flight && ids.contains(&item.id));
        if e.entries.is_empty() {
            map.sessions.remove(session_id);
        }
        if entries.is_empty() {
            return None;
        }
        map.bump(session_id);
        Some(receipts)
    }

    /// 待送达条数（IM 回执用）。
    pub fn pending_count(&self, session_id: &str) -> usize {
        let map = self.inner.lock().unwrap();
        map.sessions.get(session_id).map_or(0, Entry::pending)
    }

    pub fn revision(&self, session_id: &str) -> u64 {
        self.inner.lock().unwrap().revision(session_id)
    }

    /// 有待送达条目的 session 集合（AgentsState 快照注入 `pendingInterject` 徽标）。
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
            .keys()
            .cloned()
            .collect()
    }

    pub fn poll(&self, session_id: &str) -> PollOutcome {
        self.poll_matching(session_id, false)
    }

    pub fn poll_for_stop(&self, session_id: &str) -> PollOutcome {
        self.poll_matching(session_id, true)
    }

    fn poll_matching(&self, session_id: &str, stop: bool) -> PollOutcome {
        self.poll_with(session_id, |entry| entry.take(|item| item.eligible(stop)))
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
            for item in entry.entries.iter_mut().filter(|item| item.eligible(stop)) {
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
                if remaining == 0 || !item.eligible(stop) {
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
                if entry.entries.is_empty() {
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
        if e.entries.is_empty() {
            map.sessions.remove(session_id);
        }
        if entries.iter().any(|item| !item.sender.is_notice()) {
            map.bump(session_id);
        }
        PollOutcome::Message {
            delivery: InterjectDelivery::from_entries(entries),
            receipt_channels,
        }
    }

    pub fn remove_session(&self, session_id: &str) -> bool {
        let mut map = self.inner.lock().unwrap();
        let Some(entry) = map.sessions.remove(session_id) else {
            return false;
        };
        if entry.has_messages() {
            map.bump(session_id);
        }
        true
    }

    /// 周期清理：不在 `keep` 集合（注册表活动 session）里的会话按 `remove_session` 处理
    /// （兜底漏 session-end 事件 / daemon 停机期间结束的会话）。返回是否有条目被清。
    pub fn retain_sessions(&self, keep: &[String]) -> bool {
        let sids: Vec<String> = {
            let map = self.inner.lock().unwrap();
            map.sessions
                .keys()
                .filter(|k| !keep.iter().any(|s| s == *k))
                .cloned()
                .collect()
        };
        let mut changed = false;
        for sid in sids {
            changed |= self.remove_session(&sid);
        }
        changed
    }

    /// Restore an exact failed delivery before messages queued while the socket write was in
    /// flight. Receipt channels are restored as well so a later successful poll still reports read.
    pub fn requeue_front(
        &self,
        session_id: &str,
        delivery: InterjectDelivery,
        receipt_channels: Vec<String>,
    ) {
        if delivery.entries.is_empty() {
            return;
        }
        let mut map = self.inner.lock().unwrap();
        if delivery.entries.iter().any(|item| !item.sender.is_notice()) {
            map.bump(session_id);
        }
        let entry = map.sessions.entry(session_id.to_string()).or_default();
        let mut restored = delivery.entries;
        restored.append(&mut entry.entries);
        entry.entries = restored;
        for channel in receipt_channels {
            if !entry.entries.iter().any(|item| matches!(&item.sender, Sender::Human { receipt_channel: Some(c), .. } if c == &channel))
                && !entry.receipt_channels.contains(&channel) {
                entry.receipt_channels.push(channel);
            }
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
        // 首个 poll 拿到消息并清空。
        match s.poll("s1") {
            PollOutcome::Message { delivery, .. } => assert_eq!(delivery.text, "调整方向"),
            _ => panic!("expected message"),
        }
        // 第二个 poll（并发工具调用）拿不到 → 放行。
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
        // 弹窗提交＝整体覆盖。
        s.submit("s1", "改成这个", Vec::new());
        assert_eq!(s.pending_count("s1"), 1);
        assert_eq!(s.full_text("s1"), "改成这个");
        // 空提交＝清空。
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
        assert!(!s.clear("s1")); // 已空 → 无变化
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
        // 再清一遍无变化。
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
        // 用独立临时文件路径测试（不碰真实 `~/.askhuman/state/interject.json`）。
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
        // 消费后 persist：条目消失。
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
        // 排队（无 hook 在等）→ 登记来源渠道；同渠道去重、不同渠道累加。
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
        // 消费后再 poll 无回执渠道。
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
                    // 覆盖后仍有条目，但回执渠道被清空。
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
        // 老格式（只有 sessions、无 receipt_channels 字段）须能无损加载（向后兼容，不丢队列）。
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
}
