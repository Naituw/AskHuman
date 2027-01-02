//! Attachments (plan §3.7): files the Agent attached to a question, which the phone downloads in
//! chunks, and files or images the phone attaches to its answers, which it uploads in chunks.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::Actor;
use crate::ios::crypto;
use crate::ios::preview::{self, Generated, Made, PreviewKey, Waiter};
use crate::ios::store::AssetPart;
use crate::ios::views::AssetSource;
use crate::ios::wire::{
    AssetChunk, AssetError, AssetGet, Msg, UploadAck, UploadBegin, UploadCancel, UploadChunk,
    ASSET_CHUNK_BYTES, MAX_ASSET_BYTES, MAX_ASSET_CHUNKS_PER_GET, MAX_REPLY_ATTACHMENTS,
};

/// How many pictures of the history the gateway remembers the file of, and for how long. The time is
/// short on purpose: a record the user deletes from the history stops being served soon after.
const HISTORY_ASSETS_MAX: usize = 256;
const HISTORY_ASSETS_TTL_MS: i64 = 10 * 60 * 1000;

/// Pictures of the history phones asked for lately, by `assetId`, so that the windows of one download do
/// not each go looking through the history again. The oldest ones are forgotten first. Nothing here is
/// needed for correctness: an id that is forgotten is resolved again by the host.
#[derive(Default)]
pub(crate) struct HistoryAssets {
    order: std::collections::VecDeque<String>,
    by_id: HashMap<String, (AssetSource, i64)>,
}

impl HistoryAssets {
    /// The file of a picture remembered at most [`HISTORY_ASSETS_TTL_MS`] before `now_ms`.
    pub fn get(&self, asset_id: &str, now_ms: i64) -> Option<&AssetSource> {
        self.by_id
            .get(asset_id)
            .filter(|(_, at)| now_ms - at <= HISTORY_ASSETS_TTL_MS)
            .map(|(source, _)| source)
    }

    pub fn insert(&mut self, source: AssetSource, now_ms: i64) {
        let id = source.asset_id.clone();
        if self.by_id.insert(id.clone(), (source, now_ms)).is_none() {
            self.order.push_back(id);
            while self.order.len() > HISTORY_ASSETS_MAX {
                if let Some(oldest) = self.order.pop_front() {
                    self.by_id.remove(&oldest);
                }
            }
        }
    }
}

/// How many (phone, content, kind) entries [`SentChunks`] remembers. An entry is a hundred bytes or so.
const SENT_CHUNKS_MAX: usize = 512;

/// One content in one of its two kinds, as sent to one phone.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct SentKey {
    phone_id: String,
    /// What the content is called: the SHA-256 recorded for a file of a request, the asset id for a picture of the
    /// history, which has none (docs/specs/ios-attachment-traffic.md §6.6). A hash is 64 characters and an id 26, so
    /// the two never meet.
    content: String,
    preview: bool,
}

impl SentKey {
    pub fn new(phone_id: &str, source: &AssetSource, preview: bool) -> Self {
        Self {
            phone_id: phone_id.to_string(),
            content: source
                .sha256
                .clone()
                .unwrap_or_else(|| source.asset_id.clone()),
            preview,
        }
    }
}

/// How much of one content a phone was sent: the chunks before `upto` have gone out at least once, of `total`.
#[derive(Debug, Clone, Copy)]
struct SentUpTo {
    upto: u64,
    total: u64,
}

/// What each phone was sent in full lately, so that the local counts can tell a fetch of something the phone already had
/// from a first one (docs/specs/ios-attachment-traffic.md §6.6). The gateway cannot see whether the chunks arrived, so
/// "had" means "was sent all of it". Memory only, bounded, forgotten with the daemon; the oldest entry goes first.
#[derive(Default)]
pub(crate) struct SentChunks {
    order: std::collections::VecDeque<SentKey>,
    by_key: HashMap<SentKey, SentUpTo>,
}

impl SentChunks {
    /// Records that chunks `from..end` of `total` are going to the phone, and says whether it was sent all `total` of
    /// them before: then these bytes are a repeat. A window that is asked for again before the whole content has gone is
    /// the same fetch, not a repeat of it, and the entry follows only windows that join onto what went before.
    pub fn window(&mut self, key: SentKey, from: u64, end: u64, total: u64) -> bool {
        if !self.by_key.contains_key(&key) {
            self.order.push_back(key.clone());
            while self.order.len() > SENT_CHUNKS_MAX {
                if let Some(oldest) = self.order.pop_front() {
                    self.by_key.remove(&oldest);
                }
            }
        }
        let sent = self
            .by_key
            .entry(key)
            .and_modify(|sent| {
                // The content is not what it was (an id the host gave out again): what went before does not count.
                if sent.total != total {
                    *sent = SentUpTo { upto: 0, total };
                }
            })
            .or_insert(SentUpTo { upto: 0, total });
        let repeat = sent.upto >= sent.total;
        if from <= sent.upto {
            sent.upto = sent.upto.max(end);
        }
        repeat
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.by_key.len()
    }
}

/// An upload nobody referenced is dropped after this long.
pub(super) const UPLOAD_IDLE_MS: i64 = 30 * 60 * 1000;
/// Staged upload files are removed from disk after this long, whatever happened to them.
const UPLOAD_FILE_MAX_AGE_MS: i64 = 24 * 3_600_000;
const MAX_STAGED_UPLOADS_PER_PHONE: usize = 12;
const MAX_STAGED_BYTES_PER_PHONE: u64 = 64 * 1024 * 1024;
/// The phone gets an acknowledgement after this many chunks (and after the last one).
const ACK_EVERY_CHUNKS: u64 = crate::ios::wire::UPLOAD_ACK_EVERY_CHUNKS;

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Upload {
    phone_id: String,
    name: String,
    mime: String,
    size: u64,
    chunks: u64,
    sha256: String,
    /// Question the file answers (reply attachments), or `None` for an Agent upload.
    request_id: Option<String>,
    /// Agent the file is for (interjections), when it is not tied to a question.
    agent_key: Option<String>,
    task_id: Option<String>,
    next: u64,
    received: u64,
    #[serde(skip)]
    hasher: Sha256,
    path: PathBuf,
    #[serde(skip)]
    file: Option<std::fs::File>,
    complete: bool,
    touched_ms: i64,
    /// A retry can reference a file already handed to the host.
    #[serde(default = "default_owns_file")]
    owns_file: bool,
}

fn default_owns_file() -> bool {
    true
}

/// A finished upload, ready to be attached to an answer.
#[derive(Debug, Clone)]
pub(crate) struct UploadedFile {
    pub name: String,
    pub mime: String,
    pub path: PathBuf,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct ConsumedUpload {
    phone_id: String,
    name: String,
    mime: String,
    size: u64,
    chunks: u64,
    sha256: String,
    request_id: Option<String>,
    agent_key: Option<String>,
    task_id: Option<String>,
    path: PathBuf,
    consumed_ms: i64,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Uploads {
    by_id: HashMap<String, Upload>,
    #[serde(default)]
    consumed: HashMap<String, ConsumedUpload>,
}

impl Uploads {
    pub fn snapshot(&self) -> anyhow::Result<serde_json::Value> {
        for upload in self.by_id.values() {
            if let Some(file) = &upload.file {
                crate::durable_sync::sync_all(file)?;
            }
        }
        Ok(serde_json::to_value(self)?)
    }

    pub fn restore(value: serde_json::Value, directory: &Path) -> anyhow::Result<Self> {
        let mut uploads: Self = serde_json::from_value(value)?;
        uploads.consumed.retain(|id, entry| {
            let expected = directory
                .join("uploads")
                .join(id)
                .join(safe_file_name(&entry.name));
            crypto::is_valid_id(id) && entry.path == expected && entry.path.exists()
        });
        uploads.by_id.retain(|_, upload| upload.path.exists());
        let mut drop_borrowed = Vec::new();
        for (id, upload) in &mut uploads.by_id {
            let mut verify = || -> anyhow::Result<()> {
                let expected = directory
                    .join("uploads")
                    .join(id)
                    .join(safe_file_name(&upload.name));
                anyhow::ensure!(
                    crypto::is_valid_id(id) && upload.path == expected,
                    "invalid saved upload path"
                );
                anyhow::ensure!(
                    upload.size <= MAX_ASSET_BYTES
                        && upload.received <= upload.size
                        && upload.next <= upload.chunks,
                    "invalid saved upload size"
                );
                let mut file = std::fs::OpenOptions::new()
                    .read(true)
                    .write(!upload.complete)
                    .open(&upload.path)?;
                anyhow::ensure!(
                    file.metadata()?.len() >= upload.received,
                    "saved upload is incomplete"
                );
                if !upload.complete {
                    file.set_len(upload.received)?;
                }
                let mut data = Vec::with_capacity(upload.received as usize);
                std::io::Read::read_to_end(&mut file, &mut data)?;
                if upload.complete {
                    anyhow::ensure!(
                        upload.received == upload.size
                            && data.len() as u64 == upload.size
                            && crypto::sha256_hex(&data) == upload.sha256,
                        "saved upload failed verification"
                    );
                } else {
                    upload.hasher.update(&data);
                    upload.file = Some(file);
                }
                Ok(())
            };
            if let Err(error) = verify() {
                if !upload.owns_file {
                    drop_borrowed.push(id.clone());
                } else {
                    return Err(error);
                }
            }
        }
        for id in drop_borrowed {
            uploads.by_id.remove(&id);
        }
        Ok(uploads)
    }

    fn staged_for(&self, phone_id: &str) -> (usize, u64) {
        self.by_id
            .values()
            .filter(|u| u.phone_id == phone_id)
            .fold((0, 0), |(n, bytes), u| (n + 1, bytes + u.size))
    }
}

fn safe_file_name(raw: &str) -> String {
    crate::ios::views::safe_asset_filename(raw, None)
}

fn chunk_count(size: u64) -> u64 {
    size.div_ceil(ASSET_CHUNK_BYTES as u64).max(1)
}

impl Actor {
    // ------------------------------------------------------------ downloads

    /// `wire_len` is the size of the envelope the request came in, counted under what it asked for (docs/specs/
    /// ios-attachment-traffic.md §6.6).
    pub(super) fn on_asset_get(&mut self, phone_id: &str, get: AssetGet, wire_len: usize) {
        // A file of a pending request first.
        if let Some(source) = self
            .requests
            .find_asset(&get.asset_id, phone_id.starts_with("mac:"))
            .cloned()
        {
            self.count_asset_get(AssetPart::GetRequest, wire_len);
            self.serve_asset(phone_id, &get, &source);
            return;
        }
        // Then a picture of the history a phone already fetched part of.
        let now = self.now();
        if let Some(source) = self.history_assets.get(&get.asset_id, now).cloned() {
            self.count_asset_get(AssetPart::GetHistory, wire_len);
            self.serve_asset(phone_id, &get, &source);
            return;
        }
        // Last a picture of the history that nothing has asked for yet: its id says which record and
        // which slot to look at, and the host finds the file there (docs/specs/ios-history-pictures.md HP7).
        // Only ids of the shape the Mac gives out are worth asking about.
        if !crypto::is_valid_id(&get.asset_id) {
            self.count_asset_get(AssetPart::GetUnresolved, wire_len);
            self.send_asset_error(phone_id, &get, "notFound");
            return;
        }
        let host = self.host.clone();
        let phone = phone_id.to_string();
        let asset_id = get.asset_id.clone();
        self.spawn_then(
            async move { host.history_picture(&asset_id).await },
            move |actor, found| match found {
                Some(source) => {
                    let now = actor.now();
                    actor.history_assets.insert(source.clone(), now);
                    actor.count_asset_get(AssetPart::GetHistory, wire_len);
                    actor.serve_asset(&phone, &get, &source);
                }
                None => {
                    actor.count_asset_get(AssetPart::GetUnresolved, wire_len);
                    actor.send_asset_error(&phone, &get, "notFound")
                }
            },
        );
    }

    fn send_asset_error(&mut self, phone_id: &str, get: &AssetGet, reason: &str) {
        let mut body = AssetError {
            asset_id: get.asset_id.clone(),
            reason: reason.into(),
        }
        .to_value();
        self.tag_requested_variant(phone_id, get.variant.as_deref(), &mut body);
        self.send_value(phone_id, AssetError::TYPE, body);
    }

    fn tag_requested_variant(
        &self,
        recipient: &str,
        variant: Option<&str>,
        body: &mut serde_json::Value,
    ) {
        if self.mac_receiver(recipient).is_some() {
            body["requestedVariant"] = variant.into();
        }
    }

    /// Sends what `get` asks for of `source`'s file, or says why it cannot.
    fn serve_asset(&mut self, phone_id: &str, get: &AssetGet, source: &AssetSource) {
        if source.size > MAX_ASSET_BYTES {
            self.send_asset_error(phone_id, get, "tooLarge");
            return;
        }
        match get.variant.as_deref() {
            // No variant: the file, sent exactly as it has always been.
            None => self.serve_original(phone_id, get, source, false),
            Some(preview::VARIANT_PREVIEW) => self.serve_preview(phone_id, get, source),
            // A variant this Mac does not know is a request for the file, and the chunks say so.
            Some(_) => self.serve_original(phone_id, get, source, true),
        }
    }

    /// Sends the chunks `get` asks for of the file itself. `named` is set when the phone named a variant: the chunks
    /// then say `original`, which is how a phone that asked for a preview learns that it got the file
    /// (docs/specs/ios-attachment-traffic.md §5.4).
    fn serve_original(
        &mut self,
        phone_id: &str,
        get: &AssetGet,
        source: &AssetSource,
        named: bool,
    ) {
        // Attachments are small (<= 10 MB) and read from the local disk: a plain read keeps the
        // actor's state free of in-flight transfers.
        let data = match std::fs::read(&source.path) {
            Ok(data) if data.len() as u64 <= MAX_ASSET_BYTES => data,
            Ok(_) => {
                self.send_asset_error(phone_id, get, "tooLarge");
                return;
            }
            Err(_) => {
                self.send_asset_error(phone_id, get, "notFound");
                return;
            }
        };
        let variant = named.then_some(preview::VARIANT_ORIGINAL);
        self.send_window(phone_id, get, source, &data, None, variant);
    }

    /// Answers a request for the preview of a picture: the preview when there is one, the file itself (and the chunks
    /// say `original`) when there is not.
    fn serve_preview(&mut self, phone_id: &str, get: &AssetGet, source: &AssetSource) {
        if !self.host.caps().asset_preview || !preview::eligible(&source.name, source.size) {
            self.serve_original(phone_id, get, source, true);
            return;
        }
        let Some(key) = PreviewKey::of(&source.path) else {
            self.send_asset_error(phone_id, get, "notFound");
            return;
        };
        if let Some(made) = self.previews.lookup(&key) {
            self.serve_made(phone_id, get, source, &made);
            return;
        }
        let waiter = Waiter {
            phone_id: phone_id.to_string(),
            get: get.clone(),
            source: source.clone(),
        };
        if self.previews.join(key.clone(), waiter) {
            // The preview of this file is being made already; the answer comes with it.
            return;
        }
        // The preview is made off the actor, so the gateway's other messages go on meanwhile.
        let work = self.previews.generation(source.path.clone());
        self.spawn_then(work, move |actor, generated| {
            actor.finish_preview(&key, generated)
        });
    }

    /// The preview of `key` is done (or could not be made): answers everyone who waited for it.
    fn finish_preview(&mut self, key: &PreviewKey, generated: Generated) {
        let made = match &generated {
            Generated::Made(made) => Some(made.clone()),
            Generated::Unreadable | Generated::TooLarge => None,
        };
        for waiter in self.previews.finish(key, made) {
            let Waiter {
                phone_id,
                get,
                source,
            } = waiter;
            match &generated {
                Generated::Made(made) => self.serve_made(&phone_id, &get, &source, made),
                Generated::Unreadable => self.send_asset_error(&phone_id, &get, "notFound"),
                Generated::TooLarge => self.send_asset_error(&phone_id, &get, "tooLarge"),
            }
        }
    }

    /// Sends the preview in `made` when it is the preview of `source`'s picture, and the file itself otherwise: no
    /// preview could be made, or the file is not the one the request was built with (docs/specs/
    /// ios-attachment-traffic.md AT19).
    fn serve_made(&mut self, phone_id: &str, get: &AssetGet, source: &AssetSource, made: &Made) {
        match made.preview_for(source) {
            Some(preview) => {
                let preview = preview.clone();
                self.send_window(
                    phone_id,
                    get,
                    source,
                    &preview.avif,
                    Some(&preview.sha256),
                    Some(preview::VARIANT_PREVIEW),
                );
            }
            None => self.serve_original(phone_id, get, source, true),
        }
    }

    /// Sends the chunks `get` asks for of `data`: `get.from` and the `get.count` after it (at most
    /// [`MAX_ASSET_CHUNKS_PER_GET`]). The first chunk carries the SHA-256 of all of `data`, which the caller may have
    /// at hand already, and every chunk says it is `variant` when that is given. `index`, `total` and `size` are those
    /// of `data`, which is `source`'s file or the preview of it.
    fn send_window(
        &mut self,
        phone_id: &str,
        get: &AssetGet,
        source: &AssetSource,
        data: &[u8],
        sha256: Option<&str>,
        variant: Option<&str>,
    ) {
        let total = chunk_count(data.len() as u64);
        if get.from >= total {
            self.send_asset_error(phone_id, get, "internal");
            return;
        }
        let count = get.count.clamp(1, MAX_ASSET_CHUNKS_PER_GET as u64);
        let end = (get.from + count).min(total);
        // Told apart in the local counts: a preview or the file, and sent for the first time or again (docs/specs/
        // ios-attachment-traffic.md §6.6).
        let preview = variant == Some(preview::VARIANT_PREVIEW);
        let repeat = self.sent_chunks.window(
            SentKey::new(phone_id, source, preview),
            get.from,
            end,
            total,
        );
        let part = match (preview, repeat) {
            (true, false) => AssetPart::PreviewChunk,
            (true, true) => AssetPart::PreviewChunkRepeat,
            (false, false) => AssetPart::OriginalChunk,
            (false, true) => AssetPart::OriginalChunkRepeat,
        };
        let sha256 = (get.from == 0).then(|| {
            sha256
                .map(str::to_string)
                .unwrap_or_else(|| crypto::sha256_hex(data))
        });
        for index in get.from..end {
            let start = index as usize * ASSET_CHUNK_BYTES;
            let stop = (start + ASSET_CHUNK_BYTES).min(data.len());
            self.send_chunk(
                phone_id,
                AssetChunk {
                    asset_id: get.asset_id.clone(),
                    index,
                    total,
                    size: data.len() as u64,
                    sha256: if index == 0 { sha256.clone() } else { None },
                    variant: variant.map(str::to_string),
                    data: String::new(),
                },
                get.variant.as_deref(),
                &data[start..stop],
                part,
            );
        }
    }

    /// Sends one chunk of a file: a blob frame (the bytes raw behind the header) to a phone that takes binary frames,
    /// a JSON message with the bytes in base64 otherwise, and also when the blob frame cannot be built. `chunk` comes
    /// with an empty `data`: the header of a blob frame is the message without that key, and the JSON message gets the
    /// bytes in it (an empty file's one chunk keeps an empty `data`, which older phones need to read it). What goes out
    /// is also counted under `part`.
    fn send_chunk(
        &mut self,
        phone_id: &str,
        mut chunk: AssetChunk,
        requested: Option<&str>,
        bytes: &[u8],
        part: AssetPart,
    ) {
        let mut head = chunk.to_value();
        self.tag_requested_variant(phone_id, requested, &mut head);
        if let Some(object) = head.as_object_mut() {
            object.remove("data");
        }
        if self.send_blob(phone_id, AssetChunk::TYPE, head, bytes, Some(part)) {
            return;
        }
        chunk.data = crypto::b64u(bytes);
        let mut body = chunk.to_value();
        self.tag_requested_variant(phone_id, requested, &mut body);
        self.send_value_as(phone_id, AssetChunk::TYPE, body, Some(part));
    }

    // ------------------------------------------------------------ uploads

    fn upload_ack(
        &mut self,
        phone_id: &str,
        id: &str,
        next: u64,
        status: &str,
        reason: Option<&str>,
    ) {
        self.send(
            phone_id,
            &UploadAck {
                upload_id: id.to_string(),
                next_index: next,
                status: status.to_string(),
                reason: reason.map(str::to_string),
            },
        );
    }

    pub(super) fn on_upload_begin(&mut self, phone_id: &str, begin: UploadBegin) {
        if !self.inbox_ready() {
            return;
        }
        let id = begin.upload_id.clone();
        let reject = |this: &mut Self, reason: &str| {
            this.upload_ack(phone_id, &id, 0, "error", Some(reason));
        };
        if !crypto::is_valid_id(&id) {
            return reject(self, "invalid");
        }
        let now = self.now();
        if let Some(upload) = self.uploads.by_id.get_mut(&id) {
            let matches = upload.phone_id == phone_id
                && upload.name == safe_file_name(&begin.name)
                && upload.mime == begin.mime.chars().take(100).collect::<String>()
                && upload.size == begin.size
                && upload.chunks == begin.chunks
                && upload.sha256.eq_ignore_ascii_case(&begin.sha256)
                && upload.request_id == begin.scope.request_id
                && upload.agent_key == begin.scope.agent_key
                && upload.task_id == begin.scope.task_id;
            if !matches {
                return reject(self, "invalid");
            }
            upload.touched_ms = now;
            let next = upload.next;
            let status = if upload.complete { "complete" } else { "ok" };
            return self.upload_ack(phone_id, &id, next, status, None);
        }
        if begin.size == 0 || begin.size > MAX_ASSET_BYTES {
            return reject(self, "tooLarge");
        }
        if begin.chunks != chunk_count(begin.size) {
            return reject(self, "invalid");
        }
        let hash_ok =
            begin.sha256.len() == 64 && begin.sha256.bytes().all(|b| b.is_ascii_hexdigit());
        if !hash_ok {
            return reject(self, "invalid");
        }
        // Reply attachments belong to a pending question, interjection files to an Agent.
        let agent_known = begin.scope.agent_key.as_deref().map(|key| {
            self.known_agent(key).is_some() || self.refresh_and_find_agent(now, key).is_some()
        });
        if let Some(task_id) = begin.scope.task_id.as_deref() {
            if begin.scope.request_id.is_some() || begin.scope.agent_key.is_some() {
                return reject(self, "invalid");
            }
            if let Err(reason) = self.check_task_upload(phone_id, task_id) {
                return reject(self, reason);
            }
        } else {
            match (begin.scope.request_id.as_deref(), agent_known) {
                (Some(request_id), _)
                    if self.requests.find(request_id).is_some_and(|p| {
                        !p.approval_phone_only || self.mac_receiver(phone_id).is_none()
                    }) => {}
                (Some(_), _) => return reject(self, "gone"),
                (None, Some(true)) => {}
                (None, Some(false)) => return reject(self, "gone"),
                (None, None) => return reject(self, "invalid"),
            }
        }
        let (count, bytes) = self.uploads.staged_for(phone_id);
        if count >= MAX_STAGED_UPLOADS_PER_PHONE || bytes + begin.size > MAX_STAGED_BYTES_PER_PHONE
        {
            return reject(self, "busy");
        }
        let for_scope = self
            .uploads
            .by_id
            .values()
            .filter(|u| {
                u.phone_id == phone_id
                    && u.request_id == begin.scope.request_id
                    && u.agent_key == begin.scope.agent_key
                    && u.task_id == begin.scope.task_id
            })
            .count();
        if for_scope >= MAX_REPLY_ATTACHMENTS {
            return reject(self, "tooMany");
        }
        let dir = self.store.dir().join("uploads").join(&id);
        let name = safe_file_name(&begin.name);
        let mime: String = begin.mime.chars().take(100).collect();
        let path = dir.join(&name);
        let file = if let Some(owner) = self.uploads.consumed.get(&id) {
            let owner_matches = owner.phone_id == phone_id
                && owner.name == name
                && owner.mime == mime
                && owner.size == begin.size
                && owner.chunks == begin.chunks
                && owner.sha256.eq_ignore_ascii_case(&begin.sha256)
                && owner.request_id == begin.scope.request_id
                && owner.agent_key == begin.scope.agent_key
                && owner.task_id == begin.scope.task_id
                && owner.path == path;
            if !owner_matches {
                return reject(self, "invalid");
            }
            let Ok(bytes) = std::fs::read(&path) else {
                return reject(self, "invalid");
            };
            if bytes.len() as u64 != begin.size
                || !crypto::sha256_hex(&bytes).eq_ignore_ascii_case(&begin.sha256)
            {
                return reject(self, "invalid");
            }
            None
        } else {
            match create_private_file(&dir, &path) {
                Ok(file) => Some(file),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    return reject(self, "invalid");
                }
                Err(_) => return reject(self, "internal"),
            }
        };
        let complete = file.is_none();
        let next = if complete { begin.chunks } else { 0 };
        self.uploads.by_id.insert(
            id.clone(),
            Upload {
                phone_id: phone_id.to_string(),
                name,
                mime,
                size: begin.size,
                chunks: begin.chunks,
                sha256: begin.sha256.to_ascii_lowercase(),
                request_id: begin.scope.request_id.clone(),
                agent_key: begin.scope.agent_key.clone(),
                task_id: begin.scope.task_id.clone(),
                next,
                received: if complete { begin.size } else { 0 },
                hasher: Sha256::new(),
                path,
                file,
                complete,
                owns_file: !complete,
                touched_ms: now,
            },
        );
        let status = if complete { "complete" } else { "ok" };
        self.upload_ack(phone_id, &id, next, status, None);
    }

    /// One chunk of an upload. `blob` holds its bytes when it came as a blob frame, otherwise they are `chunk.data` in
    /// base64.
    pub(super) fn on_upload_chunk(
        &mut self,
        phone_id: &str,
        chunk: UploadChunk,
        blob: Option<Vec<u8>>,
    ) {
        if !self.inbox_ready() {
            return;
        }
        let id = chunk.upload_id.clone();
        let now = self.now();
        let Some(upload) = self.uploads.by_id.get_mut(&id) else {
            return self.upload_ack(phone_id, &id, 0, "error", Some("gone"));
        };
        if upload.phone_id != phone_id {
            return self.upload_ack(phone_id, &id, 0, "error", Some("gone"));
        }
        upload.touched_ms = now;
        if upload.complete {
            let next = upload.next;
            return self.upload_ack(phone_id, &id, next, "complete", None);
        }
        // Out of order (a lost chunk or a replay): tell the phone where to continue.
        if chunk.index != upload.next {
            let next = upload.next;
            return self.upload_ack(phone_id, &id, next, "ok", None);
        }
        let decoded = match blob {
            Some(raw) => Some(raw),
            None => crypto::b64u_decode(&chunk.data),
        };
        let data = match decoded {
            Some(data) if data.len() <= ASSET_CHUNK_BYTES => data,
            _ => return self.fail_upload(phone_id, &id, "invalid"),
        };
        let is_last = upload.next + 1 == upload.chunks;
        let expected = if is_last {
            upload.size - upload.received
        } else {
            ASSET_CHUNK_BYTES as u64
        };
        if data.len() as u64 != expected {
            return self.fail_upload(phone_id, &id, "invalid");
        }
        let written = upload
            .file
            .as_mut()
            .map(|file| file.write_all(&data))
            .unwrap_or_else(|| Err(std::io::Error::other("closed")));
        if written.is_err() {
            return self.fail_upload(phone_id, &id, "internal");
        }
        upload.hasher.update(&data);
        upload.received += data.len() as u64;
        upload.next += 1;
        let next = upload.next;
        if is_last {
            let digest = crypto::hex_lower(&upload.hasher.clone().finalize());
            if digest != upload.sha256 {
                return self.fail_upload(phone_id, &id, "checksum");
            }
            if let Some(file) = upload.file.take() {
                let _ = crate::durable_sync::sync_all(&file);
            }
            upload.complete = true;
            self.upload_ack(phone_id, &id, next, "complete", None);
        } else if next % ACK_EVERY_CHUNKS == 0 {
            self.upload_ack(phone_id, &id, next, "ok", None);
        }
    }

    fn fail_upload(&mut self, phone_id: &str, id: &str, reason: &str) {
        self.discard_upload(id);
        self.upload_ack(phone_id, id, 0, "error", Some(reason));
    }

    pub(super) fn on_upload_cancel(&mut self, phone_id: &str, cancel: UploadCancel) {
        if self
            .uploads
            .by_id
            .get(&cancel.upload_id)
            .is_some_and(|u| u.phone_id == phone_id)
        {
            self.discard_upload(&cancel.upload_id);
        }
    }

    fn discard_upload(&mut self, id: &str) {
        if let Some(upload) = self.uploads.by_id.remove(id) {
            if !upload.owns_file {
                return;
            }
            drop(upload.file);
            if let Some(dir) = upload.path.parent() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }

    /// Takes finished uploads for an answer to `request_id`: every id must exist, be complete
    /// and belong to this phone and request. They leave the table either way (consumed).
    pub(super) fn reply_uploads(
        &self,
        phone_id: &str,
        request_id: &str,
        ids: &[String],
    ) -> Result<Vec<UploadedFile>, String> {
        for id in ids {
            let usable = self.uploads.by_id.get(id).is_some_and(|u| {
                u.phone_id == phone_id && u.complete && u.request_id.as_deref() == Some(request_id)
            });
            if !usable {
                return Err("attachment is not available".into());
            }
        }
        Ok(ids
            .iter()
            .map(|id| {
                let upload = &self.uploads.by_id[id];
                UploadedFile {
                    name: upload.name.clone(),
                    mime: upload.mime.clone(),
                    path: upload.path.clone(),
                }
            })
            .collect())
    }

    pub(super) fn finish_reply_uploads(&mut self, submit: &crate::ios::wire::AnswerSubmit) {
        for item in &submit.answers {
            for id in &item.images {
                self.discard_upload(id);
            }
            for id in &item.files {
                self.uploads.by_id.remove(id);
            }
        }
    }

    /// Like [`Self::reply_uploads`] for the files of an interjection to `agent_key`.
    pub(super) fn take_agent_uploads(
        &mut self,
        phone_id: &str,
        agent_key: &str,
        ids: &[String],
    ) -> Result<Vec<UploadedFile>, String> {
        for id in ids {
            let usable = self.uploads.by_id.get(id).is_some_and(|u| {
                u.phone_id == phone_id
                    && u.complete
                    && u.request_id.is_none()
                    && u.agent_key.as_deref() == Some(agent_key)
            });
            if !usable {
                return Err("attachment is not available".into());
            }
        }
        Ok(self.consume_uploads(ids))
    }

    /// Task files are scoped to one phone and creation ID; validate the entire batch before taking any.
    pub(super) fn take_task_uploads(
        &mut self,
        phone_id: &str,
        task_id: &str,
        ids: &[String],
    ) -> Result<Vec<UploadedFile>, String> {
        let distinct: std::collections::HashSet<_> = ids.iter().collect();
        if ids.len() > MAX_REPLY_ATTACHMENTS || distinct.len() != ids.len() {
            return Err("invalid task attachments".into());
        }
        for id in ids {
            let usable = self.uploads.by_id.get(id).is_some_and(|u| {
                u.phone_id == phone_id
                    && u.complete
                    && u.request_id.is_none()
                    && u.agent_key.is_none()
                    && u.task_id.as_deref() == Some(task_id)
                    && std::fs::metadata(&u.path).is_ok_and(|m| m.is_file() && m.len() == u.size)
            });
            if !usable {
                return Err("task attachment is not available".into());
            }
        }
        Ok(self.consume_uploads(ids))
    }

    pub(super) fn release_reused_uploads(&mut self, phone_id: &str, ids: &[String]) {
        for id in ids {
            if self
                .uploads
                .by_id
                .get(id)
                .is_some_and(|u| u.phone_id == phone_id && !u.owns_file)
            {
                self.uploads.by_id.remove(id);
            }
        }
    }

    pub(super) fn discard_task_uploads(&mut self, phone_id: &str, task_id: &str) {
        let ids: Vec<String> = self
            .uploads
            .by_id
            .iter()
            .filter(|(_, u)| {
                u.phone_id == phone_id
                    && u.request_id.is_none()
                    && u.agent_key.is_none()
                    && u.task_id.as_deref() == Some(task_id)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.discard_upload(&id);
        }
    }

    pub(super) fn discard_agent_uploads(
        &mut self,
        phone_id: &str,
        agent_key: &str,
        ids: &[String],
    ) {
        for id in ids {
            if self.uploads.by_id.get(id).is_some_and(|u| {
                u.phone_id == phone_id
                    && u.request_id.is_none()
                    && u.agent_key.as_deref() == Some(agent_key)
            }) {
                self.discard_upload(id);
            }
        }
    }

    fn consume_uploads(&mut self, ids: &[String]) -> Vec<UploadedFile> {
        let now = self.now();
        let mut files = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(upload) = self.uploads.by_id.remove(id) {
                if upload.agent_key.is_some() {
                    self.uploads
                        .consumed
                        .entry(id.clone())
                        .or_insert_with(|| ConsumedUpload {
                            phone_id: upload.phone_id,
                            name: upload.name.clone(),
                            mime: upload.mime.clone(),
                            size: upload.size,
                            chunks: upload.chunks,
                            sha256: upload.sha256,
                            request_id: upload.request_id,
                            agent_key: upload.agent_key,
                            task_id: upload.task_id,
                            path: upload.path.clone(),
                            consumed_ms: now,
                        });
                }
                files.push(UploadedFile {
                    name: upload.name,
                    mime: upload.mime,
                    path: upload.path,
                });
            }
        }
        files
    }

    pub(super) fn drop_phone_uploads(&mut self, phone_id: &str) {
        let ids: Vec<String> = self
            .uploads
            .by_id
            .iter()
            .filter(|(_, u)| u.phone_id == phone_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.discard_upload(&id);
        }
        self.uploads.consumed.retain(|_, c| c.phone_id != phone_id);
    }

    /// Uploads that were never used, and ones whose request already ended.
    pub(super) fn prune_uploads(&mut self, now: i64) {
        if !self.inbox_ready() {
            return;
        }
        let stale: Vec<String> = self
            .uploads
            .by_id
            .iter()
            .filter(|(_, u)| {
                now - u.touched_ms > UPLOAD_IDLE_MS
                    || u.request_id
                        .as_deref()
                        .is_some_and(|r| self.requests.find(r).is_none())
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            self.discard_upload(&id);
        }
        self.uploads
            .consumed
            .retain(|_, c| now - c.consumed_ms <= UPLOAD_FILE_MAX_AGE_MS && c.path.exists());
    }

    /// Removes staged files older than a day (also from earlier daemon runs).
    pub(super) fn sweep_upload_files(&self) {
        let root = self.store.dir().join("uploads");
        let Ok(entries) = std::fs::read_dir(&root) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let id = entry.file_name().to_string_lossy().to_string();
            if self.uploads.by_id.contains_key(&id) {
                continue;
            }
            let age_ms = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|m| m.elapsed().ok())
                .map(|e| e.as_millis() as i64)
                .unwrap_or(0);
            if age_ms > UPLOAD_FILE_MAX_AGE_MS {
                let _ = std::fs::remove_dir_all(path);
            }
        }
    }
}

fn create_private_file(dir: &Path, path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
    }
    #[cfg(not(unix))]
    {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
    }
}
