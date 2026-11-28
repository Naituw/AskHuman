//! Agent 插话（Interject）队列：daemon 内存中按 session 维护「待送达消息 + composer 状态 +
//! 等待中的 hook」（spec `docs/specs/agent-interject.md` D2/D3/D4/D8）。
//!
//! 性能红线（spec §4）：hook 热路径零文件 IO——队列常驻内存（O(1) 查表）；
//! `~/.askhuman/state/interject.json` 只在**变更时**由调用方触发原子落盘（`persist`）、
//! daemon 启动 `load()` 读一次。composer 打开状态是连接态，不持久化。
//!
//! 交付语义（D3）：hook poll 时「有消息 → 原子出队（并发只交付一个）；composer 打开 → 挂起等待；
//! 都没有 → 立即放行」。提交时若有等待中的 hook，**只有一个**拿到消息、其余放行。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;

use crate::annotations::{self, UserAnnotation};
use crate::models::{FileAttachment, Interjection};
use crate::paths;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct InterjectReply {
    /// The note's request ID, independent of its displayed quote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_id: Option<String>,
    pub in_reply_to: String,
    pub annotations: Vec<UserAnnotation>,
}

impl InterjectReply {
    /// Normalize note reply context once, before either delivery path uses it.
    pub(crate) fn new(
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
    text: String,
    attachments: Vec<FileAttachment>,
    reply: Option<InterjectReply>,
}

impl InterjectEntry {
    fn interjection(&self) -> Interjection {
        Interjection {
            in_reply_to: self.reply.as_ref().map(|reply| reply.in_reply_to.clone()),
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

    pub fn interjections(&self) -> Vec<Interjection> {
        self.entries
            .iter()
            .map(InterjectEntry::interjection)
            .collect()
    }

    /// Note replies are checkpointed before transfer to a waiting hook.
    pub(crate) fn has_note_reply(&self) -> bool {
        self.entries.iter().any(|entry| {
            entry
                .reply
                .as_ref()
                .is_some_and(|reply| reply.note_id.is_some())
        })
    }
}

/// Hold 之后等待的结果（daemon 内部：提交/取消唤醒等待中的 hook 连接）。
#[derive(Debug)]
pub enum WaitOutcome {
    /// 有消息 → hook 输出 deny+消息。
    Message(InterjectDelivery),
    /// 放行（composer 取消 / 关窗 / 消息被并发的另一个 hook 拿走）。
    Release,
    /// A Stop gate hold only (Antigravity): the wait ended without a card to raise, because the
    /// conversation is running again or a sub-agent's message is still unread.
    Skip,
}

/// 一次 hook poll 的即时结果（AgentEvent `interject_poll=true` 的处理产物）。
pub enum PollOutcome {
    /// 无消息且 composer 未打开 → hook 立即放行。
    None,
    /// 有已提交消息 → 原子出队交付（调用方随后 `persist` + 广播徽标变化）。
    /// `receipt_channels`＝该批插话中「排队等待被消费」时登记的来源渠道（去重）：消费即代表
    /// agent 已读，调用方逐渠道回推「已阅读」回执后即消（spec agent-interject D9 追加）。
    Message {
        delivery: InterjectDelivery,
        receipt_channels: Vec<String>,
    },
    /// composer 打开中 → 挂起等待提交/取消（接收端由 hook 连接的处理任务持有）。
    Hold(oneshot::Receiver<WaitOutcome>),
}

/// 单 session 的插话状态。
#[derive(Default)]
struct Entry {
    /// 待送达条目（弹窗提交＝整体覆盖；IM `/msg`＝追加；消费时按空行拼接一次性送达）。
    entries: Vec<InterjectEntry>,
    /// 待「已阅读」回执的来源渠道（去重，spec agent-interject D9 追加）：仅 IM `/msg` **排队**
    /// 时登记；被消费（`poll`）时随消息取出、逐渠道回推后清空。不变式：仅当 `entries` 非空时可非空。
    receipt_channels: Vec<String>,
    /// composer 打开计数（连接态：连接断开＝关闭；正常每 session 至多 1，计数防重入）。
    composers: usize,
    /// 等待中的 hook（Hold 状态的连接）。提交时一个拿 Message、其余 Release；取消/关窗全 Release。
    waiters: Vec<oneshot::Sender<WaitOutcome>>,
}

impl Entry {
    fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.composers == 0 && self.waiters.is_empty()
    }
}

/// 持久化形态（只存 entries + 待回执来源渠道；composer/waiter 是连接态）。
#[derive(Default, Serialize, Deserialize)]
struct Persisted {
    /// Kept as a string array for backward compatibility with existing `interject.json` files.
    #[serde(default)]
    sessions: HashMap<String, Vec<String>>,
    /// Attachment arrays aligned by entry index with `sessions`. Missing in legacy files.
    #[serde(default)]
    attachments: HashMap<String, Vec<Vec<FileAttachment>>>,
    #[serde(default)]
    ids: HashMap<String, Vec<String>>,
    #[serde(default)]
    replies: HashMap<String, Vec<Option<InterjectReply>>>,
    /// session → 待「已阅读」回执的来源渠道。老文件无此字段 → 默认空（向后兼容，不动 `sessions` 格式）。
    #[serde(default)]
    receipt_channels: HashMap<String, Vec<String>>,
}

/// daemon 内唯一的插话队列（线程安全）。
pub struct InterjectStore {
    inner: Mutex<HashMap<String, Entry>>,
    path: PathBuf,
    persist_lock: Mutex<()>,
}

/// 条目拼接分隔（多条按空行合成一条消息一次性送达，D2）。
const JOIN_SEP: &str = "\n\n";

fn join_text<'a>(entries: impl IntoIterator<Item = &'a InterjectEntry>) -> String {
    entries
        .into_iter()
        .map(|entry| entry.text.trim())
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
        Self::at(paths::interject_file())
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
                    let text = text.trim().to_string();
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
                            text,
                            attachments,
                            reply,
                        }
                    })
                })
                .collect();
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
                map.insert(
                    sid,
                    Entry {
                        entries,
                        receipt_channels,
                        ..Entry::default()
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

    fn snapshot_for_disk(map: &HashMap<String, Entry>) -> Persisted {
        Persisted {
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

    /// Replace ordinary composer messages while preserving replies to Agent notes.
    pub fn submit(&self, session_id: &str, text: &str, attachments: Vec<FileAttachment>) {
        let text = text.trim();
        let attachments = normalize_attachments(attachments);
        let mut map = self.inner.lock().unwrap();
        let e = map.entry(session_id.to_string()).or_default();
        // GUI 覆盖会丢弃排队的 IM 插话 → 那些消息永不被消费，清掉其待回执登记（Q2：不回执）。
        e.entries.retain(|entry| entry.reply.is_some());
        e.receipt_channels.clear();
        if !text.is_empty() || !attachments.is_empty() {
            e.entries.push(InterjectEntry {
                id: uuid::Uuid::new_v4().to_string(),
                text: text.to_string(),
                attachments,
                reply: None,
            });
        }
        Self::try_deliver(e);
        if e.is_empty() {
            map.remove(session_id);
        }
    }

    /// IM `/msg` 追加一条（D2）。交付语义同 `submit`。返回追加后的待送达条数（0＝已被
    /// 等待中的 hook 立即消费）。`receipt_channel`＝该条的来源渠道：**排队**（返回 >0）时登记，
    /// 以便被 agent 消费后回推「已阅读」回执（D9）；即时送达（返回 0）不登记（已有「已送达」回执）。
    pub fn append(
        &self,
        session_id: &str,
        text: &str,
        attachments: Vec<FileAttachment>,
        receipt_channel: Option<&str>,
    ) -> usize {
        self.append_pending(session_id, text, attachments, receipt_channel, None)
    }

    /// Checkpoint the reply before allowing the note to close or handing it to a hook.
    pub(crate) fn append_with_reply(
        &self,
        session_id: &str,
        text: &str,
        attachments: Vec<FileAttachment>,
        reply: InterjectReply,
    ) -> anyhow::Result<()> {
        let _persist = self.persist_lock.lock().unwrap();
        let mut map = self.inner.lock().unwrap();
        map.entry(session_id.to_owned())
            .or_default()
            .entries
            .push(InterjectEntry {
                id: uuid::Uuid::new_v4().to_string(),
                text: text.to_owned(),
                attachments: normalize_attachments(attachments),
                reply: Some(reply),
            });
        let saved = Self::write_snapshot(&self.path, &Self::snapshot_for_disk(&map));
        let entry = map.get_mut(session_id).unwrap();
        if saved.is_ok() {
            Self::try_deliver(entry);
        } else {
            entry.entries.pop();
        }
        if entry.is_empty() {
            map.remove(session_id);
        }
        saved
    }

    fn append_pending(
        &self,
        session_id: &str,
        text: &str,
        attachments: Vec<FileAttachment>,
        receipt_channel: Option<&str>,
        reply: Option<InterjectReply>,
    ) -> usize {
        let text = text.trim();
        let attachments = normalize_attachments(attachments);
        if text.is_empty()
            && attachments.is_empty()
            && reply
                .as_ref()
                .is_none_or(|reply| reply.annotations.is_empty())
        {
            return self.pending_count(session_id);
        }
        let mut map = self.inner.lock().unwrap();
        let e = map.entry(session_id.to_string()).or_default();
        e.entries.push(InterjectEntry {
            id: uuid::Uuid::new_v4().to_string(),
            text: text.to_string(),
            attachments,
            reply,
        });
        Self::try_deliver(e);
        if e.entries.is_empty() {
            // 恰有 hook 在等 → 立即送达：不登记回执（即时送达已由「已送达」覆盖，Q1）。
            e.receipt_channels.clear();
        } else if let Some(ch) = receipt_channel {
            let ch = ch.trim();
            if !ch.is_empty() && !e.receipt_channels.iter().any(|c| c == ch) {
                e.receipt_channels.push(ch.to_string());
            }
        }
        let n = e.entries.len();
        if e.is_empty() {
            map.remove(session_id);
        }
        n
    }

    /// 撤回：清空该 session 的待送达条目（不动 composer/waiter）。返回是否原有内容（供调用方
    /// 决定 persist + 广播）。
    pub fn clear(&self, session_id: &str) -> bool {
        let mut map = self.inner.lock().unwrap();
        let Some(e) = map.get_mut(session_id) else {
            return false;
        };
        let had = !e.entries.is_empty();
        // 撤回＝这些消息不会被消费 → 不回执（Q2）。
        e.entries.clear();
        e.receipt_channels.clear();
        if e.is_empty() {
            map.remove(session_id);
        }
        had
    }

    /// Text of ordinary entries editable by the desktop composer.
    pub fn full_text(&self, session_id: &str) -> String {
        let map = self.inner.lock().unwrap();
        map.get(session_id)
            .map(|e| join_text(e.entries.iter().filter(|entry| entry.reply.is_none())))
            .unwrap_or_default()
    }

    pub fn queued_text(&self, session_id: &str) -> String {
        let map = self.inner.lock().unwrap();
        map.get(session_id)
            .map(|e| join_text(&e.entries))
            .unwrap_or_default()
    }

    /// Attachments editable by the desktop composer.
    pub fn attachments(&self, session_id: &str) -> Vec<FileAttachment> {
        self.attachments_for(session_id, |entry| entry.reply.is_none())
    }

    pub fn queued_attachments(&self, session_id: &str) -> Vec<FileAttachment> {
        self.attachments_for(session_id, |_| true)
    }

    fn attachments_for(
        &self,
        session_id: &str,
        includes: impl Fn(&InterjectEntry) -> bool,
    ) -> Vec<FileAttachment> {
        let map = self.inner.lock().unwrap();
        map.get(session_id)
            .map(|entry| {
                entry
                    .entries
                    .iter()
                    .filter(|item| includes(item))
                    .flat_map(|item| item.attachments.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn ordinary_count(&self, session_id: &str) -> usize {
        let map = self.inner.lock().unwrap();
        map.get(session_id).map_or(0, |e| {
            e.entries
                .iter()
                .filter(|entry| entry.reply.is_none())
                .count()
        })
    }

    pub(crate) fn snapshot(&self, session_id: &str) -> Vec<(String, Interjection)> {
        let map = self.inner.lock().unwrap();
        map.get(session_id)
            .map(|e| {
                e.entries
                    .iter()
                    .map(|entry| (entry.id.clone(), entry.interjection()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Returns the session's receipt channels only when removal drains the queue.
    pub(crate) fn remove_delivered(&self, session_id: &str, ids: &[String]) -> Option<Vec<String>> {
        let mut map = self.inner.lock().unwrap();
        let entry = map.get_mut(session_id)?;
        let before = entry.entries.len();
        entry.entries.retain(|entry| !ids.contains(&entry.id));
        if entry.entries.len() == before {
            return None;
        }
        let receipts = if entry.entries.is_empty() {
            std::mem::take(&mut entry.receipt_channels)
        } else {
            Vec::new()
        };
        if entry.is_empty() {
            map.remove(session_id);
        }
        Some(receipts)
    }

    /// 待送达条数（IM 回执用）。
    pub fn pending_count(&self, session_id: &str) -> usize {
        let map = self.inner.lock().unwrap();
        map.get(session_id).map(|e| e.entries.len()).unwrap_or(0)
    }

    /// 有待送达条目的 session 集合（AgentsState 快照注入 `pendingInterject` 徽标）。
    pub fn pending_sessions(&self) -> Vec<String> {
        let map = self.inner.lock().unwrap();
        map.iter()
            .filter(|(_, e)| !e.entries.is_empty())
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// hook poll（D3 三态）：有消息 → 原子出队；composer 打开 → 挂起；都没有 → 放行。
    /// Message 分支消费了队列，调用方需随后 `persist` + 广播徽标变化。
    pub fn poll(&self, session_id: &str) -> PollOutcome {
        let mut map = self.inner.lock().unwrap();
        let Some(e) = map.get_mut(session_id) else {
            return PollOutcome::None;
        };
        if !e.entries.is_empty() {
            let delivery = InterjectDelivery::from_entries(std::mem::take(&mut e.entries));
            // 消费＝agent 已读：取出待回执来源渠道随消息交给调用方回推（D9）。
            let receipt_channels = std::mem::take(&mut e.receipt_channels);
            if e.is_empty() {
                map.remove(session_id);
            }
            return PollOutcome::Message {
                delivery,
                receipt_channels,
            };
        }
        if e.composers > 0 {
            // 顺带清理已死的等待者（hook 连接断开后其接收端已 drop）。
            e.waiters.retain(|w| !w.is_closed());
            let (tx, rx) = oneshot::channel();
            e.waiters.push(tx);
            return PollOutcome::Hold(rx);
        }
        PollOutcome::None
    }

    /// composer 窗口打开（连接登记）。
    pub fn composer_opened(&self, session_id: &str) {
        let mut map = self.inner.lock().unwrap();
        map.entry(session_id.to_string()).or_default().composers += 1;
    }

    /// composer 窗口关闭（取消 / 关窗 / 连接断开）：放行所有等待中的 hook。
    pub fn composer_closed(&self, session_id: &str) {
        let mut map = self.inner.lock().unwrap();
        let Some(e) = map.get_mut(session_id) else {
            return;
        };
        e.composers = e.composers.saturating_sub(1);
        if e.composers == 0 {
            for w in e.waiters.drain(..) {
                let _ = w.send(WaitOutcome::Release);
            }
        }
        if e.is_empty() {
            map.remove(session_id);
        }
    }

    /// 会话结束：清空条目 + 放行所有等待者。composer 计数是连接态、保留（窗口连接断开时自行归零）。
    /// 返回是否清掉了待送达条目（供调用方决定 persist + 广播）。
    pub fn remove_session(&self, session_id: &str) -> bool {
        let mut map = self.inner.lock().unwrap();
        let Some(e) = map.get_mut(session_id) else {
            return false;
        };
        let had = !e.entries.is_empty();
        // 会话结束＝残留消息不会被消费 → 不回执（Q2）。
        e.entries.clear();
        e.receipt_channels.clear();
        for w in e.waiters.drain(..) {
            let _ = w.send(WaitOutcome::Release);
        }
        if e.is_empty() {
            map.remove(session_id);
        }
        had
    }

    /// 周期清理：不在 `keep` 集合（注册表活动 session）里的会话按 `remove_session` 处理
    /// （兜底漏 session-end 事件 / daemon 停机期间结束的会话）。返回是否有条目被清。
    pub fn retain_sessions(&self, keep: &[String]) -> bool {
        let sids: Vec<String> = {
            let map = self.inner.lock().unwrap();
            map.keys()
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
        let entry = map.entry(session_id.to_string()).or_default();
        let mut restored = delivery.entries;
        restored.append(&mut entry.entries);
        entry.entries = restored;
        let queued_channels = std::mem::take(&mut entry.receipt_channels);
        for channel in receipt_channels.into_iter().chain(queued_channels) {
            if !channel.trim().is_empty()
                && !entry.receipt_channels.iter().any(|value| value == &channel)
            {
                entry.receipt_channels.push(channel);
            }
        }
    }

    /// 若有存活的等待者则把当前队列整体交付给其中一个（其余 Release）并清空队列。
    /// 无等待者 / 队列为空则不动。
    fn try_deliver(e: &mut Entry) {
        if e.entries.is_empty() || e.waiters.is_empty() {
            // 无可交付内容时也顺带放行等待者？不——等待者由 composer 关闭事件放行；
            // 空提交（=撤回）不代表 composer 关闭。这里只清理已死连接。
            e.waiters.retain(|w| !w.is_closed());
            return;
        }
        let delivery = InterjectDelivery::from_entries(e.entries.clone());
        let mut delivered = false;
        for w in e.waiters.drain(..) {
            if !delivered {
                // send 失败（接收端已 drop）→ 尝试下一个等待者。
                if w.send(WaitOutcome::Message(delivery.clone())).is_ok() {
                    delivered = true;
                }
            } else {
                let _ = w.send(WaitOutcome::Release);
            }
        }
        if delivered {
            // 即时送达（有 hook 在等）走「已送达」回执，不留待「已阅读」回执（Q1）。
            e.entries.clear();
            e.receipt_channels.clear();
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
        store.append("session", "ordinary", Vec::new(), None);
        let reply = InterjectReply::new(Some("note".into()), "Original", Vec::new());

        assert!(store
            .append_with_reply("session", "reply", Vec::new(), reply)
            .is_err());
        let entries = store.snapshot("session");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].1.message, "ordinary");
    }

    fn attachment(path: &str) -> FileAttachment {
        FileAttachment {
            path: path.into(),
            name: path.rsplit('/').next().unwrap_or(path).into(),
            size: 42,
            is_image: path.ends_with(".png"),
        }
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
    fn composer_edits_only_ordinary_interjections_and_explicit_clear_removes_all() {
        let store = InterjectStore::new();
        let ordinary = attachment("/tmp/ordinary.png");
        let reply_file = attachment("/tmp/reply.png");
        store.append("s", "first", vec![ordinary.clone()], Some("slack"));
        store.append_pending(
            "s",
            "reply",
            vec![reply_file.clone()],
            None,
            Some(InterjectReply::new(None, "note", Vec::new())),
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
    fn partial_interjection_removal_leaves_later_entries_and_their_session_receipts() {
        let store = InterjectStore::new();
        store.append("s", "first", Vec::new(), Some("slack"));
        let (first_id, _) = store.snapshot("s").pop().unwrap();
        store.append("s", "later", Vec::new(), Some("ios:phone"));
        let (later_id, _) = store.snapshot("s").pop().unwrap();

        assert_eq!(
            store.remove_delivered("s", std::slice::from_ref(&first_id)),
            Some(vec![])
        );
        assert_eq!(store.remove_delivered("s", &[first_id]), None);
        assert_eq!(store.queued_text("s"), "later");
        assert_eq!(
            store.remove_delivered("s", &[later_id]),
            Some(vec!["slack".into(), "ios:phone".into()])
        );
    }

    #[test]
    fn annotation_only_reply_survives_persistence_with_its_identity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("interject.json");
        let store = InterjectStore::load_from(&path);
        let quote = format!(" a\n  {}", "界".repeat(205));
        store.append_pending(
            "s",
            "",
            Vec::new(),
            None,
            Some(InterjectReply::new(
                Some("note-id".into()),
                &quote,
                vec![UserAnnotation {
                    quote: " one\n  line ".into(),
                    note: " why? ".into(),
                }],
            )),
        );
        store.persist_to(&path).unwrap();
        let snapshot = store.snapshot("s");
        assert_eq!(snapshot, InterjectStore::load_from(&path).snapshot("s"));
        let (_, reply) = &snapshot[0];
        assert_eq!(
            reply.in_reply_to.as_deref(),
            Some(format!("a {}…", "界".repeat(195)).as_str())
        );
        assert_eq!(reply.annotations[0].quote, "one line");
        assert_eq!(reply.annotations[0].note, "why?");
    }

    #[test]
    fn composer_open_holds_then_submit_delivers_one() {
        let s = InterjectStore::new();
        s.composer_opened("s1");
        // 两个并发 hook 都进入等待。
        let PollOutcome::Hold(rx1) = s.poll("s1") else {
            panic!("expected hold")
        };
        let PollOutcome::Hold(rx2) = s.poll("s1") else {
            panic!("expected hold")
        };
        // 提交：恰一个拿到消息、另一个被放行；队列被消费。
        s.submit("s1", "停一下", Vec::new());
        let o1 = rx1.blocking_recv().unwrap();
        let o2 = rx2.blocking_recv().unwrap();
        let (msgs, releases): (Vec<_>, Vec<_>) = [o1, o2]
            .into_iter()
            .partition(|o| matches!(o, WaitOutcome::Message(_)));
        assert_eq!(msgs.len(), 1);
        assert_eq!(releases.len(), 1);
        match &msgs[0] {
            WaitOutcome::Message(delivery) => assert_eq!(delivery.text, "停一下"),
            _ => unreachable!(),
        }
        assert_eq!(s.pending_count("s1"), 0);
    }

    #[test]
    fn composer_close_releases_waiters() {
        let s = InterjectStore::new();
        s.composer_opened("s1");
        let PollOutcome::Hold(rx) = s.poll("s1") else {
            panic!("expected hold")
        };
        s.composer_closed("s1");
        assert!(matches!(rx.blocking_recv().unwrap(), WaitOutcome::Release));
        // 关闭后再 poll → 不再等待。
        assert!(matches!(s.poll("s1"), PollOutcome::None));
    }

    #[test]
    fn dead_waiter_skipped_on_delivery() {
        let s = InterjectStore::new();
        s.composer_opened("s1");
        let PollOutcome::Hold(rx_dead) = s.poll("s1") else {
            panic!("expected hold")
        };
        drop(rx_dead); // hook 连接死亡。
        let PollOutcome::Hold(rx_live) = s.poll("s1") else {
            panic!("expected hold")
        };
        s.submit("s1", "msg", Vec::new());
        // 消息不会丢在死连接上：交付给存活的等待者。
        match rx_live.blocking_recv().unwrap() {
            WaitOutcome::Message(delivery) => assert_eq!(delivery.text, "msg"),
            _ => panic!("expected message"),
        }
    }

    #[test]
    fn submit_without_waiters_stays_queued() {
        let s = InterjectStore::new();
        s.composer_opened("s1");
        s.submit("s1", "留队", Vec::new());
        s.composer_closed("s1");
        assert_eq!(s.pending_count("s1"), 1);
        match s.poll("s1") {
            PollOutcome::Message { delivery, .. } => assert_eq!(delivery.text, "留队"),
            _ => panic!("expected message"),
        }
    }

    #[test]
    fn remove_session_clears_and_releases() {
        let s = InterjectStore::new();
        s.submit("s1", "x", Vec::new());
        s.composer_opened("s1");
        let PollOutcome::Message { .. } = s.poll("s1") else {
            panic!("expected message")
        };
        let PollOutcome::Hold(rx) = s.poll("s1") else {
            panic!("expected hold")
        };
        assert!(!s.remove_session("s1")); // 条目已被消费 → 无条目变化，但等待者被放行
        assert!(matches!(rx.blocking_recv().unwrap(), WaitOutcome::Release));
        s.submit("s2", "y", Vec::new());
        assert!(s.remove_session("s2"));
        assert_eq!(s.pending_count("s2"), 0);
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
    fn immediate_delivery_records_no_receipt() {
        let s = InterjectStore::new();
        s.composer_opened("s1");
        let PollOutcome::Hold(rx) = s.poll("s1") else {
            panic!("expected hold")
        };
        // 有 hook 在等 → 立即送达（返回 0），不登记回执。
        assert_eq!(s.append("s1", "hi", Vec::new(), Some("feishu")), 0);
        assert!(matches!(
            rx.blocking_recv().unwrap(),
            WaitOutcome::Message(_)
        ));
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
}
