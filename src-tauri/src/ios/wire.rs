//! Wire protocol v1 constants, topics and message bodies (plan §2, §3.1, §3.4).
//!
//! Message bodies are JSON objects with camelCase keys. The Swift mirror lives in
//! `ios/Packages/AskHumanKit/Sources/AHProtocol`; `ios/Fixtures/wire-v1/messages.json` holds one
//! sample per message type that both implementations must decode and re-encode identically.

// This file defines the whole protocol for both sides. The Mac does not use every constant or
// message type (it only receives some, and tests round-trip all of them against the fixtures).
#![allow(dead_code)]

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use crate::agents::skill_catalog::{SkillDeliveryMode, TaskSkillItem as SkillOption};

// ---------------------------------------------------------------- constants

pub const PROTO: u32 = 1;
/// Key id of the pairing-channel ticket key.
pub const KID_TICKET: u32 = 0;
/// Key id of the long-lived pair keys.
pub const KID_PAIR: u32 = 1;

/// A broker has to accept messages of at least about 1 MB (docs/wiki/ios-broker.md); an envelope stays below that.
pub const MAX_ENVELOPE_BYTES: usize = 900_000;
pub const MAX_PLAIN_BYTES: usize = 512 * 1024;
/// The smallest plaintext (JSON of `{"i","t","ts","b"}`) the Mac compresses for a phone that said
/// `Hello::compression`; anything shorter gains too little to be worth the CPU and the extra field.
pub const MIN_COMPRESS_BYTES: usize = 512;
/// The longest JSON header of a blob frame (docs/specs/ios-attachment-traffic.md §5.2): the message without the bytes
/// it carries. The headers of `asset.chunk` and `upload.chunk` are a few hundred bytes.
pub const BLOB_HEADER_MAX_BYTES: usize = 4096;
/// Requests up to this size are sent in full; larger ones as summaries fetched with `request.get`.
pub const INLINE_REQUEST_BYTES: usize = 128 * 1024;
/// Maximum number of newest pending request bodies inlined into `inbox.snapshot` for phones
/// advertising `Hello::inline_snapshot`.
pub const SNAPSHOT_INLINE_MAX_COUNT: usize = 3;
/// Maximum serialized JSON byte size for a single inlined `RequestView` inside `inbox.snapshot`.
pub const SNAPSHOT_INLINE_VIEW_MAX_BYTES: usize = 32 * 1024;
/// Total serialized `InboxSnapshot` JSON budget when inlining views (well below envelope/MQTT caps).
pub const SNAPSHOT_INLINE_TOTAL_MAX_BYTES: usize = 192 * 1024;
pub const THUMB_MAX_BYTES: usize = 24 * 1024;
pub const ASSET_CHUNK_BYTES: usize = 192 * 1024;
/// Number of consecutive upload chunks the receiving Mac acknowledges together (and always on the final chunk).
pub const UPLOAD_ACK_EVERY_CHUNKS: u64 = 4;
pub const MAX_ASSET_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_NOTE_ACK_BATCH: usize = 64;
pub const MAX_REPLY_ATTACHMENTS: usize = 5;
pub const MAX_IMAGE_EDGE: u32 = 2048;
pub const MAX_ASSET_CHUNKS_PER_GET: usize = 8;
pub const MAX_REQUEST_IMAGES: usize = 20;
/// Maximum distinct inline Markdown links/images resolved into `inline_assets` per request/exchange.
pub const MAX_INLINE_ASSETS: usize = 32;
/// Longest session title a request carries (characters). The push copy is cut shorter.
pub const SESSION_TITLE_MAX_CHARS: usize = 120;
/// Most distinct todos one request or exchange resolves into `refs` (docs/specs/todo-collaboration.md 6.4).
pub const MAX_MESSAGE_REFS: usize = 32;

pub const PUBLISH_RATE_PER_SEC: f64 = 6.0;
pub const PUBLISH_BURST: f64 = 10.0;
pub const WATCH_MIN_INTERVAL_MS: u64 = 2_000;
pub const WATCH_FRAME_MAX_BYTES: usize = 8 * 1024;
pub const MAX_LIVE_WATCH_PER_PHONE: usize = 2;
pub const MAX_FOLLOW: usize = 5;
/// Todos (docs/specs/ios-todos.md §5): the most pending / finished todos one `todo.list` carries,
/// the most project rows one `todo.projects` carries, and the longest todo text a phone may send.
pub const TODO_MAX_PENDING: usize = 300;
pub const TODO_MAX_HISTORY: usize = 100;
pub const TODO_MAX_PROJECTS: usize = 200;
pub const TODO_TEXT_MAX_CHARS: usize = 4000;
/// The `answer.ack` reason when a todo picked with an answer is no longer in the Mac's queue (the phone reads
/// the queue again and lets go of it); the Swift side matches this text.
pub const REJECT_TODO_GONE: &str = "todo gone";
pub const KEEPALIVE_SECS: u64 = 30;
pub const PUSH_FALLBACK_SECS: u64 = 3;
pub const HANDLE_REFRESH_DAYS: i64 = 90;
pub const PAIR_TICKET_SECS: i64 = 300;
pub const PAIR_DONE_TIMEOUT_SECS: i64 = 120;
/// Replay window: messages whose `ts` differs from the receiver's clock by more are dropped.
pub const CLOCK_SKEW_MS: i64 = 5 * 60 * 1000;
pub const DEDUP_WINDOW_COUNT: usize = 8192;
/// Strictly larger than `2 * CLOCK_SKEW_MS` so an accepted message id cannot expire while still
/// inside the timestamp acceptance window.
pub const DEDUP_WINDOW_SECS: i64 = 12 * 60;
pub const JOURNAL_MAX_ENTRIES: usize = 5000;
pub const JOURNAL_MAX_AGE_DAYS: i64 = 30;
/// The longest preview a request carries, in a notification and in the inbox of the phone: the one every list row
/// uses (`preview_line`). The phone words its own previews with `PreviewLine.maxChars` in Swift; both are pinned
/// by `ios/Fixtures/preview-line/cases.json`.
pub const PUSH_PREVIEW_MAX_CHARS: usize = crate::preview_line::MAX_CHARS;
/// The session title in a push is cut shorter than in the app: a notification title is one line.
pub const PUSH_SESSION_MAX_CHARS: usize = 60;
/// Session history (docs/specs/ios-session-history.md §5.3): the page a phone asks for by default, the most
/// one page carries, the budget for the JSON of its items, and how long each text of an exchange may be
/// (characters; a longer one is cut and ends in `…`). The Swift `Wire` constants must match.
pub const SESSION_HISTORY_PAGE: usize = 8;
pub const SESSION_HISTORY_PAGE_MAX: usize = 20;
pub const SESSION_HISTORY_BYTES: usize = 256 * 1024;
pub const HISTORY_MESSAGE_MAX_CHARS: usize = 4000;
pub const HISTORY_QUESTION_MAX_CHARS: usize = 1000;
pub const HISTORY_OPTION_MAX_CHARS: usize = 500;
pub const HISTORY_INPUT_MAX_CHARS: usize = 2000;
/// The titles a session has had, on a page of its history (docs/specs/session-title-sync.md §7.5): the most
/// a page carries (the latest ones). Each is cut like the title of a request (`SESSION_TITLE_MAX_CHARS`).
/// The Swift `Wire` constant must match.
pub const SESSION_TITLE_HISTORY_MAX: usize = 50;
/// Pictures in the history (docs/specs/ios-history-pictures.md §5): the most picture references the message of
/// an exchange (and, apart, the reply to one question) carries, and the most bytes of JPEG one thumbnail of the
/// history may take (the phone gets it as base64). The Swift `Wire` constants must match.
pub const HISTORY_PICTURES_MAX: usize = 12;
pub const HISTORY_THUMB_MAX_BYTES: usize = 6 * 1024;

// ---------------------------------------------------------------- topics

pub fn topic_down(user: &str, phone_id: &str) -> String {
    format!("ah/{user}/d/{phone_id}")
}

pub fn topic_up(user: &str, mac_id: &str) -> String {
    format!("ah/{user}/u/{mac_id}")
}

pub fn topic_presence(user: &str, device_id: &str) -> String {
    format!("ah/{user}/s/{device_id}")
}

pub fn topic_presence_filter(user: &str) -> String {
    format!("ah/{user}/s/+")
}

pub fn topic_pair(user: &str, ticket_id: &str) -> String {
    format!("ah/{user}/p/{ticket_id}")
}

/// Device id of a presence topic `ah/{user}/s/{device}`.
pub fn presence_device(user: &str, topic: &str) -> Option<String> {
    let rest = topic.strip_prefix(&format!("ah/{user}/s/"))?;
    (!rest.is_empty() && !rest.contains('/')).then(|| rest.to_string())
}

/// Broker usernames become a topic level, so they must not contain wildcards or separators.
pub fn is_valid_broker_user(user: &str) -> bool {
    !user.is_empty() && user.len() <= 64 && user.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Retained presence message (plaintext; carries no content).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Presence {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub u: Option<String>,
    /// 1 online, 0 offline.
    pub o: u8,
    pub t: i64,
    /// `mac` or `phone`.
    pub r: String,
    /// Phone is in the foreground.
    #[serde(default)]
    pub fg: u8,
    /// Mac gateway epoch (changes on every start).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e: Option<String>,
}

// ---------------------------------------------------------------- message types

pub mod t {
    pub const PAIR_REQUEST: &str = "pair.request";
    pub const PAIR_PENDING: &str = "pair.pending";
    pub const PAIR_REJECT: &str = "pair.reject";
    pub const PAIR_ACCEPT: &str = "pair.accept";
    pub const PAIR_DONE: &str = "pair.done";

    pub const HELLO: &str = "hello";
    pub const HELLO_ACK: &str = "hello.ack";
    pub const ERROR: &str = "error";
    pub const RESYNC: &str = "resync";
    pub const DIRECT_REQUEST: &str = "direct.request";
    pub const DIRECT_OFFER: &str = "direct.offer";
    pub const PREVIEW_START: &str = "preview.start";
    pub const PREVIEW_READY: &str = "preview.ready";
    pub const PREVIEW_DATA: &str = "preview.data";
    pub const PREVIEW_END: &str = "preview.end";
    pub const PING: &str = "ping";
    pub const PONG: &str = "pong";
    pub const MAC_INFO: &str = "mac.info";
    pub const UNPAIR: &str = "unpair";
    pub const UNPAIRED: &str = "unpaired";
    pub const PUSH_REGISTER: &str = "push.register";
    pub const PUSH_STATE: &str = "push.state";
    pub const PUSH_DELIVER: &str = "push.deliver";
    pub const PUSH_ACK: &str = "push.ack";
    pub const PUSH_UNREGISTER: &str = "push.unregister";
    pub const PUSH_PROBE: &str = "push.probe";
    pub const PUSH_PROBE_ACK: &str = "push.probe.ack";

    pub const INBOX_SNAPSHOT: &str = "inbox.snapshot";
    pub const REQUEST_NEW: &str = "request.new";
    pub const REQUEST_GET: &str = "request.get";
    pub const REQUEST_FULL: &str = "request.full";
    pub const REQUEST_ACK: &str = "request.ack";
    pub const REQUEST_SEEN: &str = "request.seen";
    pub const REQUEST_RESOLVED: &str = "request.resolved";
    pub const ANSWER_SUBMIT: &str = "answer.submit";
    pub const ANSWER_ACK: &str = "answer.ack";
    pub const NOTE_ACK_BATCH: &str = "note.ackBatch";
    pub const NOTE_ACK_BATCH_ACK: &str = "note.ackBatchAck";
    pub const CONFIRM_DECIDE: &str = "confirm.decide";
    pub const CONFIRM_ACK: &str = "confirm.ack";

    pub const AGENTS_SNAPSHOT: &str = "agents.snapshot";
    pub const AGENTS_DELTA: &str = "agents.delta";
    pub const FOLLOW_SET: &str = "follow.set";
    pub const FOLLOW_STATE: &str = "follow.state";
    pub const FOLLOW_EVENT: &str = "follow.event";
    pub const WATCH_OPEN: &str = "watch.open";
    pub const WATCH_CLOSE: &str = "watch.close";
    pub const WATCH_FRAME: &str = "watch.frame";
    pub const WATCH_CLOSED: &str = "watch.closed";
    pub const INTERJECT_SEND: &str = "interject.send";
    pub const INTERJECT_ACK: &str = "interject.ack";
    pub const INTERJECT_CLEAR: &str = "interject.clear";
    pub const INTERJECT_QUERY: &str = "interject.query";
    pub const INTERJECT_STATE: &str = "interject.state";
    pub const INTERJECT_CONSUMED: &str = "interject.consumed";

    pub const TASK_OPTIONS_GET: &str = "task.options.get";
    pub const TASK_OPTIONS: &str = "task.options";
    pub const TASK_TODOS_GET: &str = "task.todos.get";
    pub const TASK_TODOS: &str = "task.todos";
    pub const TASK_SKILLS_GET: &str = "task.skills.get";
    pub const TASK_SKILLS: &str = "task.skills";
    pub const TASK_CREATE: &str = "task.create";
    pub const TASK_STATUS: &str = "task.status";
    pub const SLOT_TAKE: &str = "slot.take";
    pub const SLOT_STATE: &str = "slot.state";

    pub const AWAY_STATE: &str = "away.state";
    pub const AWAY_SET: &str = "away.set";
    pub const AWAY_SESSION_SET: &str = "away.session.set";

    pub const MARKS_STATE: &str = "marks.state";
    pub const SESSION_EDIT: &str = "session.edit";
    pub const SESSION_EDIT_RESULT: &str = "session.edit.result";

    pub const TODO_PROJECTS_GET: &str = "todo.projects.get";
    pub const TODO_PROJECTS: &str = "todo.projects";
    pub const TODO_LIST_GET: &str = "todo.list.get";
    pub const TODO_LIST: &str = "todo.list";
    pub const TODO_GET: &str = "todo.get";
    pub const TODO_DETAIL: &str = "todo.detail";
    pub const TODO_OP: &str = "todo.op";
    pub const TODO_ACK: &str = "todo.ack";
    pub const TODO_WATCH: &str = "todo.watch";
    pub const TODO_CHANGED: &str = "todo.changed";

    pub const HISTORY_SESSION_GET: &str = "history.session.get";
    pub const HISTORY_SESSION: &str = "history.session";
    pub const HISTORY_EXCHANGE_GET: &str = "history.exchange.get";
    pub const HISTORY_EXCHANGE: &str = "history.exchange";

    pub const ASSET_LINK_GET: &str = "asset.link.get";
    pub const ASSET_LINK: &str = "asset.link";
    pub const HTML_GET: &str = "asset.html.get";
    pub const HTML_CHUNK: &str = "asset.html.chunk";
    pub const ASSET_GET: &str = "asset.get";
    pub const ASSET_CHUNK: &str = "asset.chunk";
    pub const ASSET_ERROR: &str = "asset.error";
    pub const UPLOAD_BEGIN: &str = "upload.begin";
    pub const UPLOAD_CHUNK: &str = "upload.chunk";
    pub const UPLOAD_ACK: &str = "upload.ack";
    pub const UPLOAD_CANCEL: &str = "upload.cancel";
}

/// The messages the Mac compresses for a phone that said `Hello::compression`: the list streams, which are
/// titles, projects, states and previews, and the table of marks (session ids, which the agents list carries too, and a
/// symbol, a colour and a short label a person chose: no free text from an Agent and no secret). Not the text of an
/// Agent's question, a request or the history, which can carry attacker-chosen text next to a secret
/// (docs/specs/ios-traffic-reduction.md §3.3, T5).
pub fn is_compressible(msg_type: &str) -> bool {
    matches!(
        msg_type,
        t::AGENTS_SNAPSHOT | t::AGENTS_DELTA | t::INBOX_SNAPSHOT | t::MARKS_STATE
    )
}

/// A typed message body with its wire type string.
pub trait Msg: Serialize {
    const TYPE: &'static str;

    fn to_value(&self) -> Value {
        serde_json::to_value(self).expect("message body serializes")
    }
}

macro_rules! msg {
    ($ty:ty, $name:expr) => {
        impl Msg for $ty {
            const TYPE: &'static str = $name;
        }
    };
}

fn is_none_or_empty(v: &Option<String>) -> bool {
    v.as_deref().is_none_or(str::is_empty)
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}

// ---------------------------------------------------------------- shared shapes

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Caps {
    #[serde(default, skip_serializing_if = "is_false")]
    pub bg_mqtt_push: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub push_probe: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub unified_push: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub traffic_usage: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub traffic_sync: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub live_update: bool,
    pub new_task: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub task_skills: bool,
    pub interject: bool,
    pub watch: bool,
    /// The Mac serves `todo.*` (docs/specs/ios-todos.md I7). Older Macs do not send it.
    #[serde(default)]
    pub todos: bool,
    /// The Mac takes project todos picked while answering (`answer.submit` `todoIds`,
    /// docs/specs/special-replies.md D28). Older Macs do not send it, and the phone then shows no
    /// todo picker: a todo picked for a Mac that would drop the field would be lost silently.
    #[serde(default)]
    pub answer_todos: bool,
    /// The Mac has away mode (`away.*`, `answer.submit` `directive`, `escalated` on requests;
    /// docs/specs/special-replies.md D31–D34). Older Macs do not send it, and the phone then hides
    /// every away control for that Mac.
    #[serde(default)]
    pub away: bool,
    /// The Mac takes notes written on passages of the message (`answer.submit` `annotations`,
    /// `annotatable` on requests; docs/specs/message-annotations.md). Older Macs do not send it,
    /// and the phone then offers no notes: they would be dropped silently. Left out when false,
    /// so the capability sets pinned by the wire fixtures keep their shape.
    #[serde(default, skip_serializing_if = "is_false")]
    pub annotations: bool,
    /// The Mac takes attachment and image annotations (`answer.submit` `attachmentAnnotations`;
    /// docs/specs/attachment-annotations.md). Older Macs do not send it, and the phone hides
    /// attachment/image annotation tools so nothing is dropped silently. Left out when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub attachment_annotations: bool,
    /// The Mac takes rendered HTML attachment and inline HTML preview annotations
    /// (`docs/specs/html-annotations.md`). Older Macs do not send it, so the phone hides HTML
    /// annotation tools instead of silently dropping marks. Left out when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub html_annotations: bool,
    /// The Mac answers `history.session.get` (the earlier exchanges of an Agent session) and sends the session
    /// key with its requests (`RequestView::agent_key`; docs/specs/ios-session-history.md). Older Macs do not
    /// send it, and the phone then offers no history. Left out when false, like `annotations`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub session_history: bool,
    /// The Mac describes the pictures of past exchanges (`pictures` of `history.session.get`, of the exchanges
    /// and of their questions) and answers `history.exchange.get` (docs/specs/ios-history-pictures.md). Older
    /// Macs do not send it, and the phone then asks for neither. Left out when false, like `session_history`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub history_pictures: bool,
    /// The Mac does not send a phone that said `Hello::lean_agents` the changes of a working Agent nobody watches that
    /// only touch its live activity (`last_activity_at`, `turn_steps`, `current_tool`;
    /// docs/specs/ios-traffic-reduction.md §3.2), so the phone must not show those for such an Agent. Older Macs do
    /// not send it, and the phone then shows them as before. Left out when false, like `history_pictures`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub lean_agents: bool,
    /// The Mac opens binary envelopes and blob frames from a phone that said `Hello::binary`, and sends them to it
    /// (docs/specs/ios-attachment-traffic.md §5.3). Older Macs do not send it, and the phone then keeps to the JSON
    /// envelope. Left out when false, like `lean_agents`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub binary: bool,
    /// The Mac answers `asset.get` with `variant: preview` by sending a downscaled AVIF of an image that has
    /// `AssetRef::preview` (docs/specs/ios-attachment-traffic.md §5.4). Older Macs do not send it, and the phone
    /// then asks for the original. Left out when false, like `binary`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub asset_preview: bool,
    /// A phone may request a content-defined HTML manifest and compressed ranges.
    #[serde(default, skip_serializing_if = "is_false")]
    pub html_blocks: bool,
    /// Resolve one link in a pending Markdown attachment when the phone asks for it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub attachment_links: bool,
    /// Resolve a visible image in a pending Markdown document to a thumbnail.
    #[serde(default, skip_serializing_if = "is_false")]
    pub attachment_images: bool,
    /// The Mac serves non-blocking notes and routes replies to them.
    #[serde(default, skip_serializing_if = "is_false")]
    pub notes: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub batch_note_ack: bool,
    /// The Mac resolves local Markdown links and inline images into `inlineAssets` sidecars
    /// (`docs/specs/remote-inline-assets.md`). Left out when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub inline_assets: bool,
    /// The Mac keeps the links to todos (`askhuman://todo/<id>`) in the messages of a phone that said
    /// `Hello::message_refs`, resolves them into `refs` sidecars and answers `todo.get`
    /// (docs/specs/todo-collaboration.md 6.3). Older Macs do not send it. Left out when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub message_refs: bool,
    /// The Mac keeps inline agent session links (`askhuman://agent/<kind>:<id>`) in messages of a
    /// peer that said `Hello::agent_refs` and resolves them into `kind == "agent"` `refs` sidecars
    /// (docs/specs/agent-refs.md). Older Macs do not send it. Left out when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub agent_refs: bool,
    /// The Mac sends the marks on its sessions (`marks.state`) to a device that said `Hello::session_marks`, and takes
    /// `session.edit` for the mark and the title of a session (docs/specs/session-marks.md). Older Macs do not send
    /// it, and the device then shows no marks and offers no way to edit one. Left out when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub session_marks: bool,
    /// Authenticated local transfer and optional, session-scoped localhost forwarding.
    #[serde(default, skip_serializing_if = "is_false")]
    pub local_transfer: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlotInfo {
    pub active: bool,
    pub auto_activation: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRef {
    pub kind: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRef {
    pub key: String,
    pub name: String,
    /// The project's repository as todo sync names it (normalized git remote, e.g. `github.com/acme/app`;
    /// the same value as `TodoProjectRow::repo`). Only the Agent list and the requests a Mac sends to another
    /// Mac carry it, and only while todo sync is on. The phone uses it to tell which Agents work in a project it
    /// lists in the Todos tab, whichever Mac and whichever worktree they are in (docs/specs/ios-todos.md I18); a
    /// receiving Mac uses it to open its own Todos window for the project of a remote popup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
}

// ---------------------------------------------------------------- pairing (plan §3.3)

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    pub phone_id: String,
    pub name: String,
    /// Phone ephemeral X25519 public key, base64url.
    pub ek: String,
    pub app_ver: String,
    pub proto: u32,
}
msg!(PairRequest, t::PAIR_REQUEST);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairPending {
    pub mac_id: String,
}
msg!(PairPending, t::PAIR_PENDING);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairReject {
    pub reason: String,
}
msg!(PairReject, t::PAIR_REJECT);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairAccept {
    pub mac_id: String,
    pub mac_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac_icon: Option<String>,
    pub caps: Caps,
}
msg!(PairAccept, t::PAIR_ACCEPT);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairDone {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
}
msg!(PairDone, t::PAIR_DONE);

// ---------------------------------------------------------------- handshake and sync (plan §3.4)

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hello {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub bg_mqtt_push: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub defer_sync: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub displayed_request_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub displayed_overflow: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_kind: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub receive_paused: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub mac_request_deflate: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub mac_full_view: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_request_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub traffic_usage: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub traffic_sync: bool,
    pub nonce: String,
    pub proto: u32,
    pub app_ver: String,
    pub device_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_icon: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub lifecycle_results: bool,
    /// The phone merges lean watch frames: a latest text it already holds is sent as a reference
    /// instead of in full, and a frame that carries `latestText` leaves out the legacy `text`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub lean_watch: bool,
    /// The phone shows a working Agent nobody watches without its live tool, step count and last-activity time, so the
    /// Mac may leave out the changes that only touch those (docs/specs/ios-traffic-reduction.md §3.2).
    #[serde(default, skip_serializing_if = "is_false")]
    pub lean_agents: bool,
    /// The phone opens envelopes that carry `z` (raw DEFLATE before the encryption). The Mac then compresses the list
    /// messages it sends (`is_compressible`) when that makes them smaller (docs/specs/ios-traffic-reduction.md §3.3).
    #[serde(default, skip_serializing_if = "is_false")]
    pub compression: bool,
    /// The phone opens binary envelopes (the `0xA1` format) and blob frames. The Mac then sends it every message after
    /// `hello` in the binary envelope and `asset.chunk` as a blob frame, and takes `upload.chunk` as a blob frame from
    /// it (docs/specs/ios-attachment-traffic.md §5). The `hello` itself is always JSON.
    #[serde(default, skip_serializing_if = "is_false")]
    pub binary: bool,
    /// The phone accepts optional `inlineViews` inside `inbox.snapshot` to skip `request.get` RTTs.
    #[serde(default, skip_serializing_if = "is_false")]
    pub inline_snapshot: bool,
    /// The peer renders `inlineAssets` sidecars on requests and history exchanges.
    #[serde(default, skip_serializing_if = "is_false")]
    pub inline_assets: bool,
    /// The phone opens the links to todos in a message (`askhuman://todo/<id>`) and renders `refs` sidecars. Without
    /// it the Mac writes each such link as plain text (`📌 label (#id)`), as before.
    #[serde(default, skip_serializing_if = "is_false")]
    pub message_refs: bool,
    /// The peer opens inline agent session links (`askhuman://agent/<kind>:<id>`) and renders
    /// `kind == "agent"` `refs` sidecars. Without it the Mac writes each such link as plain text
    /// (`[<AgentLabel>] <title>`). Left out when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub agent_refs: bool,
    /// The device draws marks on sessions: the Mac sends it `marks.state`, on `hello` and on every change. Without it
    /// the Mac sends none, so a device that predates marks hears nothing new.
    #[serde(default, skip_serializing_if = "is_false")]
    pub session_marks: bool,
}
msg!(Hello, t::HELLO);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelloAck {
    #[serde(default, skip_serializing_if = "is_false")]
    pub sync_deferred: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_hosts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_port: Option<u16>,
    #[serde(default, skip_serializing_if = "is_none_or_empty")]
    pub direct_fixed_host: Option<String>,
    pub nonce: String,
    /// Gateway epoch (16 hex chars); changes on every Mac gateway start.
    pub epoch: String,
    pub mac_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac_icon: Option<String>,
    pub caps: Caps,
    pub slot: SlotInfo,
}
msg!(HelloAck, t::HELLO_ACK);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    /// Message id or client message id the error refers to.
    #[serde(rename = "ref")]
    pub reference: String,
    /// `clock_skew`, `unknown_type`, `not_paired`, `rate_limited`, `internal`.
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}
msg!(ErrorBody, t::ERROR);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resync {
    /// `inbox`, `agents`, `follow`, `slot`, `away` or `marks`.
    pub stream: String,
}
msg!(Resync, t::RESYNC);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ping {
    pub t: i64,
}
msg!(Ping, t::PING);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pong {
    pub t: i64,
}
msg!(Pong, t::PONG);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacInfo {
    pub mac_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac_icon: Option<String>,
}
msg!(MacInfo, t::MAC_INFO);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Unpair {}
msg!(Unpair, t::UNPAIR);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Unpaired {}
msg!(Unpaired, t::UNPAIRED);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushRegister {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<bool>,
    pub handle: String,
    pub env: String,
    pub expires_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p256dh: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<String>,
}
msg!(PushRegister, t::PUSH_REGISTER);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reg_generation: Option<u64>,
    /// Relay progress for the current FCM probe: sent, accepted or failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_status: Option<String>,
    /// `ok`, `missing`, `gone` or `error`.
    pub status: String,
}
msg!(PushState, t::PUSH_STATE);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushDeliver {
    pub event_id: String,
    pub kind: String,
    pub collapse_id: String,
    pub payload: PushPlain,
}
msg!(PushDeliver, t::PUSH_DELIVER);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushAck {
    pub event_id: String,
}
msg!(PushAck, t::PUSH_ACK);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushUnregister {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reg_generation: Option<u64>,
}
msg!(PushUnregister, t::PUSH_UNREGISTER);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushProbe {
    pub probe_nonce: String,
    pub reg_generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_secs: Option<u32>,
}
msg!(PushProbe, t::PUSH_PROBE);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushProbeAck {
    pub probe_nonce: String,
    pub reg_generation: u64,
}
msg!(PushProbeAck, t::PUSH_PROBE_ACK);

// ---------------------------------------------------------------- requests

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetRef {
    pub asset_id: String,
    pub name: String,
    pub size: u64,
    pub mime: String,
    pub is_image: bool,
    /// Base64 JPEG thumbnail (<= 24 KB) for images.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub too_large: bool,
    /// A picture of the history whose file is no longer on the Mac (docs/specs/ios-history-pictures.md HP8):
    /// it has no thumbnail and cannot be fetched. Never set on the files of a request.
    #[serde(default, skip_serializing_if = "is_false")]
    pub gone: bool,
    /// The phone may ask for a downscaled preview of this image instead of the file (`AssetGet::variant`;
    /// docs/specs/ios-attachment-traffic.md §5.4). Judged from the type and the size alone, so the Mac may still
    /// answer with the original. Phones that predate it ignore it, and a phone asks for a preview only of a Mac that
    /// declares `Caps::asset_preview`. Left out when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub preview: bool,
    /// Absolute project links may be requested for this pending Markdown document.
    #[serde(default, skip_serializing_if = "is_false")]
    pub project_file_links: bool,
    /// SHA-256 (lowercase hex) of the file as it was when the request was built. A phone caches what it downloaded
    /// under this hash, so the same content in a later request is not downloaded again. The files of a request only,
    /// never the pictures of the history (docs/specs/ios-attachment-traffic.md AT13).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptionView {
    pub text: String,
    pub recommended: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub todo: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionView {
    pub text: String,
    pub options: Vec<OptionView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageView {
    pub text: String,
    pub files: Vec<AssetRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_reply: Option<bool>,
    pub is_markdown: bool,
    pub message: MessageView,
    pub questions: Vec<QuestionView>,
    pub select_only: bool,
    pub single: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub whats_next: bool,
    /// The options that carry a todo are the project's live queue, which the phone lists itself with
    /// its complete / delete / add actions (docs/specs/todo-list-actions.md D10): a Stop confirmation
    /// of a project. What's next is a live queue too and says so with `whatsNext`. Additive: older
    /// phones ignore it and show the options as they are, older Macs never send it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub todo_queue: bool,
    /// The quick replies the answer screen's menu offers, in the order they are shown (the Mac's own list
    /// when the question was created; docs/specs/special-replies.md D27, N8). Empty for what takes no reply
    /// of the kind. Additive: older phones ignore it, older Macs never send it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quick_replies: Vec<String>,
    /// The phone may let the user select text in this question's message and write notes on it
    /// (docs/specs/message-annotations.md). Additive: older phones ignore it, older Macs never
    /// send it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub annotatable: bool,
    /// A non-blocking note. Older phones show its single fallback option.
    #[serde(default, skip_serializing_if = "is_false")]
    pub r#async: bool,
    /// The live reply mode, attached to outgoing views of notes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_mode: Option<crate::models::ReplyMode>,
    /// The note is an Agent's away report, which the phone marks so it is not taken for a progress note.
    /// Additive: older phones show an ordinary note, older Macs never send it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub away_report: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmFieldView {
    pub id: String,
    pub label: String,
    pub value: String,
    /// `text`, `path` or `timestamp`.
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmDetailView {
    pub summary: String,
    pub body_md: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmChoiceView {
    pub wire_index: usize,
    pub label: String,
    pub description: String,
    /// Action role (`default`, `primary`, `danger`, ...), lowercase.
    pub role: String,
    pub recommended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmInputView {
    pub id: String,
    pub label: String,
    pub placeholder: String,
    pub max_chars: usize,
    /// Choice index that makes the input visible; `None` means always visible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_when_index: Option<usize>,
    /// Optional list of choice indices that make the input visible. Additive: older phones ignore
    /// this field and fall back to `visible_when_index`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visible_when_indices: Vec<usize>,
    /// Whether a non-empty value is required when the input is visible.
    #[serde(default, skip_serializing_if = "is_false")]
    pub required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmView {
    pub title: String,
    pub context: Vec<ConfirmFieldView>,
    pub detail: ConfirmDetailView,
    pub choices: Vec<ConfirmChoiceView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<ConfirmInputView>,
    /// Wire index that dismissing the confirmation maps to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dismiss_index: Option<usize>,
    pub submit_label: String,
    /// Unix milliseconds.
    pub expires_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsageView {
    pub used_tokens: u64,
    pub window_tokens: u64,
    /// Rounded percentage remaining (0..=100).
    pub remaining_percent: u8,
    #[serde(default, skip_serializing_if = "is_false")]
    pub estimated: bool,
}

/// Snapshot of the asking session's metadata when the request went out. Additive: older phones
/// ignore it, and older Macs omit it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestSessionInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<crate::agents::model_catalog::TaskSpeed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_mode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextUsageView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// Unix milliseconds when this metadata was reported by the Agent, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_at: Option<i64>,
}

/// Availability of a local Markdown link or inline image resolved on the originating Mac.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InlineAssetStatus {
    File,
    Directory,
    Missing,
    TooLarge,
}

/// Sidecar entry mapping one or more normalized `refKey`s in Markdown text to a host-side asset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineAssetRef {
    pub ref_keys: Vec<String>,
    pub status: InlineAssetStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<AssetRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// A todo (`askhuman://todo/<id>`) or Agent session (`askhuman://agent/<kind>:<id>`) that a message
/// refers to with an inline link, as it stands now: what the chip standing for it shows
/// (`docs/specs/todo-collaboration.md` D7/D8, `docs/specs/agent-refs.md`). Sidecar of the text, like
/// `InlineAssetRef`, keyed by the target the link carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefView {
    /// What is referred to (`"todo"` or `"agent"`); a client skips a kind it does not know.
    pub kind: String,
    pub id: String,
    /// Todo: `pending`, `claimed`, `waiting`, `done`, or `gone`.
    /// Agent: `working`, `waiting`, `idle`, `ended`, or `gone`.
    pub state: String,
    /// Todo only: the project the todo sits under, as `todo.list.get` names it. Absent when `gone`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Agent only: canonical `"<kind>:<full_session_id>"` pinned on ingest when uniquely resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_id: Option<String>,
    /// Agent only: normalized lowercase Agent kind (`claude`, `codex`, `cursor`, `grok`, `pi`,
    /// `antigravity`, `dsh`), always present even when `gone` or `ambiguous`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_kind: Option<String>,
    /// Agent only: live latest session title clipped to `SESSION_TITLE_MAX_CHARS`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Agent only: `true` when a prefix matched 2+ distinct sessions of that kind (fail-closed).
    #[serde(default, skip_serializing_if = "is_false")]
    pub ambiguous: bool,
}

impl RefView {
    /// Construct a `todo` reference sidecar with all agent-only fields omitted.
    pub fn todo(id: impl Into<String>, state: impl Into<String>, project: Option<String>) -> Self {
        Self {
            kind: "todo".into(),
            id: id.into(),
            state: state.into(),
            project,
            resolved_id: None,
            agent_kind: None,
            title: None,
            ambiguous: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub popup_kind: Option<String>,
    /// The origin opted into question-level alerts for this note.
    #[serde(default, skip_serializing_if = "is_false")]
    pub note_alert: bool,
    pub id: String,
    /// Registry order on the originating Mac. Older peers omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<u64>,
    /// `ask` or `confirm`.
    pub kind: String,
    /// Unix milliseconds.
    pub created_at: i64,
    pub agent: AgentRef,
    pub project: ProjectRef,
    /// Title of the Agent session that asks (its saved name, else its first message), as the Mac
    /// knew it at delivery; later renames are not followed. A single line of at most
    /// `SESSION_TITLE_MAX_CHARS` characters. Additive: older phones ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    /// The key (`{kind}:{sessionId}`, the same string as `AgentView::key`) of the Agent session that asks, when the
    /// Mac knows it is a real session. It is what the phone asks `history.session.get` with
    /// (docs/specs/ios-session-history.md S5). Additive: older phones ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_key: Option<String>,
    /// Metadata snapshot of the asking session (model, reasoning, speed, max mode, context,
    /// workspace). Additive: older phones ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_info: Option<RequestSessionInfo>,
    pub source: String,
    pub content_hash: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
    /// The Agent asked although the user is away, because it cannot go on or is done (the question
    /// went out with `--escalate`; docs/specs/special-replies.md D5). Additive: older phones ignore it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub escalated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<AskView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<ConfirmView>,
    /// Local Markdown links and inline images resolved on the originating Mac.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inline_assets: Vec<InlineAssetRef>,
    /// The todos that the text links to, as they stood when the request was made. Only for a phone that said
    /// `Hello::message_refs`; the others get the links written out as plain text and no sidecar.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<RefView>,
}

impl RequestView {
    /// Unified attachment index space for remote Mac-to-Mac popups:
    /// `0 .. explicit_files.len()` are explicit `-f` attachments; indices after that address
    /// unique `status == File` inline assets in `inline_assets` order.
    pub fn remote_asset_at(&self, index: usize) -> Option<&AssetRef> {
        let explicit = self
            .ask
            .as_ref()
            .map(|a| a.message.files.as_slice())
            .unwrap_or(&[]);
        if let Some(file) = explicit.get(index) {
            return Some(file);
        }
        let mut cur = explicit.len();
        let mut seen: Vec<&str> = explicit.iter().map(|f| f.asset_id.as_str()).collect();
        for inline in &self.inline_assets {
            if inline.status != InlineAssetStatus::File {
                continue;
            }
            let Some(asset) = inline.asset.as_ref() else {
                continue;
            };
            if seen.contains(&asset.asset_id.as_str()) {
                continue;
            }
            if cur == index {
                return Some(asset);
            }
            seen.push(asset.asset_id.as_str());
            cur += 1;
        }
        None
    }

    /// Look up an inline asset by normalized `ref_key` and return its unified remote attachment index
    /// (when `status == File` and an `AssetRef` is attached).
    pub fn remote_inline_asset(&self, ref_key: &str) -> Option<(Option<usize>, &InlineAssetRef)> {
        let entry = self
            .inline_assets
            .iter()
            .find(|item| item.ref_keys.iter().any(|k| k == ref_key))?;
        let Some(asset) = entry
            .asset
            .as_ref()
            .filter(|_| entry.status == InlineAssetStatus::File)
        else {
            return Some((None, entry));
        };
        let explicit = self
            .ask
            .as_ref()
            .map(|a| a.message.files.as_slice())
            .unwrap_or(&[]);
        if let Some(idx) = explicit.iter().position(|f| f.asset_id == asset.asset_id) {
            return Some((Some(idx), entry));
        }
        let mut cur = explicit.len();
        let mut seen: Vec<&str> = explicit.iter().map(|f| f.asset_id.as_str()).collect();
        for inline in &self.inline_assets {
            if inline.status != InlineAssetStatus::File {
                continue;
            }
            let Some(cand) = inline.asset.as_ref() else {
                continue;
            };
            if seen.contains(&cand.asset_id.as_str()) {
                continue;
            }
            if cand.asset_id == asset.asset_id {
                return Some((Some(cur), entry));
            }
            seen.push(cand.asset_id.as_str());
            cur += 1;
        }
        Some((None, entry))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub popup_kind: Option<String>,
    /// The origin opted into question-level alerts for this note.
    #[serde(default, skip_serializing_if = "is_false")]
    pub note_alert: bool,
    pub id: String,
    pub kind: String,
    pub project: ProjectRef,
    pub agent: AgentRef,
    /// The same title as `RequestView::session_title`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_title: Option<String>,
    pub created_at: i64,
    pub preview: String,
    pub content_hash: String,
    pub size: u64,
    /// The same flag as `RequestView::escalated`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub escalated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxSnapshot {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resolved_outcomes: Vec<ResolvedOutcome>,
    pub epoch: String,
    pub rev: u64,
    pub items: Vec<RequestSummary>,
    /// Optional newest small pending full request views for phones advertising `Hello::inline_snapshot`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inline_views: Vec<RequestView>,
}
msg!(InboxSnapshot, t::INBOX_SNAPSHOT);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedOutcome {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub this_desktop_won: Option<bool>,
    pub id: String,
    pub how: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_reason: Option<String>,
    pub resolved_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestNew {
    pub rev: u64,
    pub request: RequestView,
    /// `false` when only the summary-level content fits; fetch the rest with `request.get`.
    pub full: bool,
}
msg!(RequestNew, t::REQUEST_NEW);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestGet {
    pub request_id: String,
}
msg!(RequestGet, t::REQUEST_GET);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestFull {
    pub request: RequestView,
}
msg!(RequestFull, t::REQUEST_FULL);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestAck {
    pub request_id: String,
}
msg!(RequestAck, t::REQUEST_ACK);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestSeen {
    pub request_id: String,
}
msg!(RequestSeen, t::REQUEST_SEEN);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestResolved {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_reason: Option<String>,
    pub rev: u64,
    pub request_id: String,
    /// `answered`, `cancelled`, `expired` or `answeredElsewhere`.
    pub how: String,
    /// Channel display name that answered (for `answeredElsewhere`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}
msg!(RequestResolved, t::REQUEST_RESOLVED);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerItem {
    /// Question index.
    pub q: usize,
    /// Selected option indices.
    #[serde(default)]
    pub sel: Vec<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Upload ids of reply images.
    #[serde(default)]
    pub images: Vec<String>,
    /// Upload ids of reply files.
    #[serde(default)]
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerSubmit {
    pub client_msg_id: String,
    pub request_id: String,
    /// `send` or `cancel`.
    pub action: String,
    #[serde(default)]
    pub answers: Vec<AnswerItem>,
    /// Ids of the project todos picked for this answer, in the order the phone lists them
    /// (docs/specs/special-replies.md D28/D29). The Mac merges their text into the answer and
    /// dequeues them, as the popup does. Additive: absent from older phones and when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub todo_ids: Vec<String>,
    /// A one-shot instruction that travels with the answer (the bar menu on the answer screen;
    /// docs/specs/special-replies.md N3). Applied by the Mac only when this answer wins the request.
    /// Additive: absent from older phones and when the user chose none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directive: Option<AnswerDirective>,
    /// Notes written on passages of the message, in the order the phone lists them
    /// (docs/specs/message-annotations.md). The Mac cleans them when the answer wins. Additive:
    /// absent from older phones and when the user wrote none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotations: Vec<crate::annotations::UserAnnotation>,
    /// Notes and visual marks on attachments, linked files, or reply images
    /// (docs/specs/attachment-annotations.md). The Mac resolves asset/upload ids and bakes
    /// annotated copies locally. Additive: absent from older phones and when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_annotations: Vec<crate::annotations::AttachmentAnnotationGroup>,
    /// The user confirmed that this reply may start a new Agent turn.
    #[serde(default, skip_serializing_if = "is_false")]
    pub wake: bool,
}
msg!(AnswerSubmit, t::ANSWER_SUBMIT);

/// What the user asked for besides answering: turn away mode on, or stop using AskHuman in this
/// session. The same shape as the popup's directive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerDirective {
    /// `away` or `mute`.
    pub kind: String,
    /// `global` or `session` (mute is always about the asking session).
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerAck {
    pub client_msg_id: String,
    pub request_id: String,
    /// `accepted`, `lost`, `expired` or `invalid`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}
msg!(AnswerAck, t::ANSWER_ACK);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteAckBatch {
    pub client_msg_id: String,
    pub request_ids: Vec<String>,
}
msg!(NoteAckBatch, t::NOTE_ACK_BATCH);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteAckBatchItem {
    pub request_id: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteAckBatchAck {
    pub client_msg_id: String,
    pub results: Vec<NoteAckBatchItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<u64>,
}
msg!(NoteAckBatchAck, t::NOTE_ACK_BATCH_ACK);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmDecide {
    pub client_msg_id: String,
    pub request_id: String,
    /// Chosen wire index; `None` with `dismiss` for the dismiss action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wire_index: Option<usize>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub dismiss: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
}
msg!(ConfirmDecide, t::CONFIRM_DECIDE);

/// Same shape as [`AnswerAck`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmAck {
    pub client_msg_id: String,
    pub request_id: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}
msg!(ConfirmAck, t::CONFIRM_ACK);

// ---------------------------------------------------------------- agents, follow, watch, interject

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanInterject {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentView {
    /// `{kind}:{sessionId}`.
    pub key: String,
    pub kind: String,
    pub kind_label: String,
    pub session_id: String,
    pub title: String,
    pub project: ProjectRef,
    /// Session directory, which can differ from the resolved project root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// `working`, `idle`, `waiting` or `ended`.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiescence: Option<String>,
    /// Unix milliseconds.
    pub started_at: i64,
    pub last_activity_at: i64,
    pub active_elapsed_secs: u64,
    pub turn_steps: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_preview: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pending_interject: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editable_interject: Option<u64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub last_turn_failed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_turn_result: Option<crate::agents::result::TurnResult>,
    pub can_interject: CanInterject,
    pub followed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spawned_by_collab: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawn_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervisor_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub waiting_supervisor: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub silent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement_label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentsSnapshot {
    pub epoch: String,
    pub rev: u64,
    pub agents: Vec<AgentView>,
}
msg!(AgentsSnapshot, t::AGENTS_SNAPSHOT);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentsDelta {
    pub rev: u64,
    #[serde(default)]
    pub upsert: Vec<AgentView>,
    #[serde(default)]
    pub remove: Vec<String>,
}
msg!(AgentsDelta, t::AGENTS_DELTA);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FollowSet {
    pub client_msg_id: String,
    pub agent_key: String,
    pub on: bool,
}
msg!(FollowSet, t::FOLLOW_SET);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowState {
    pub rev: u64,
    pub keys: Vec<String>,
    /// Set when the last `follow.set` was refused (`limit`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
msg!(FollowState, t::FOLLOW_STATE);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FollowEvent {
    pub agent_key: String,
    /// `done` or `failed` (Macs before `docs/specs/ios-follow-narrowing.md` also sent `waiting`).
    pub kind: String,
    pub title: String,
    pub project: String,
    pub preview: String,
}
msg!(FollowEvent, t::FOLLOW_EVENT);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchOpen {
    pub agent_key: String,
}
msg!(WatchOpen, t::WATCH_OPEN);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchClose {
    pub agent_key: String,
}
msg!(WatchClose, t::WATCH_CLOSE);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchFrame {
    pub agent_key: String,
    pub seq: u64,
    pub frame: Value,
}
msg!(WatchFrame, t::WATCH_FRAME);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchClosed {
    pub agent_key: String,
    /// `ended`, `limit` or `notFound`.
    pub reason: String,
}
msg!(WatchClosed, t::WATCH_CLOSED);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InterjectSend {
    pub client_msg_id: String,
    pub agent_key: String,
    pub text: String,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
}
msg!(InterjectSend, t::INTERJECT_SEND);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InterjectAck {
    pub client_msg_id: String,
    pub agent_key: String,
    /// `queued`, `delivered` or `rejected`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub pending: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification_registered: Option<bool>,
}
msg!(InterjectAck, t::INTERJECT_ACK);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InterjectClear {
    pub client_msg_id: String,
    pub agent_key: String,
}
msg!(InterjectClear, t::INTERJECT_CLEAR);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InterjectQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_msg_id: Option<String>,
    pub agent_key: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub editable: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub take: bool,
}
msg!(InterjectQuery, t::INTERJECT_QUERY);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct InterjectState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_msg_id: Option<String>,
    pub agent_key: String,
    pub pending: u64,
    /// Full text of the queued interjections (for recall), when requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editable: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recalled: Option<u64>,
}
msg!(InterjectState, t::INTERJECT_STATE);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InterjectConsumed {
    pub agent_key: String,
}
msg!(InterjectConsumed, t::INTERJECT_CONSUMED);

// ---------------------------------------------------------------- tasks and slot

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TaskOptionsGet {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub req_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force_reload: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_kind: Option<String>,
}
msg!(TaskOptionsGet, t::TASK_OPTIONS_GET);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceOption {
    pub id: String,
    pub label: String,
    pub subtitle: String,
    pub pinned: bool,
    pub last_used_at: i64,
}

/// One model an Agent offers for a new task (docs/specs/ios-task-model.md).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOption {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_supported: Option<bool>,
    /// Cursor only (docs/specs/cursor-max-control.md): `Some(true)` = the model cannot run without
    /// Max mode, `Some(false)` = it can, absent = not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_required: Option<bool>,
    /// What `task.create` sends back as `model`.
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Reasoning efforts this model can run with; absent = no effort row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
}

/// What "Default" stands for: the model the Agent uses when `task.create` names none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DefaultModel {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_supported: Option<bool>,
    /// Same meaning as [`ModelOption::max_required`], for the model "Default" stands for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Efforts the default model can run with; absent = no effort row for "Default".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentOption {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_control: Option<bool>,
    /// Cursor only: the Mac keeps Max mode off unless a task allows it, so the phone shows the
    /// Max marks and the "Allow Max" switch. Absent = nothing to show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_control: Option<bool>,
    pub kind: String,
    pub label: String,
    pub ready: bool,
    pub subtitle: String,
    pub permission_selectable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The models the phone may pick besides "Default"; absent when none is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<ModelOption>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<DefaultModel>,
    /// `Some(true)` = a task started now on this Agent can carry a mark (`TaskCreate::mark`): it would run in a
    /// terminal, the only route whose session the Mac can find again. Absent = the form shows no mark row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark_preset: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub req_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments_supported: Option<bool>,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
    /// `ask`, `agentDefault` or `yolo`.
    pub permission_mode: String,
    pub workspaces: Vec<WorkspaceOption>,
    pub agents: Vec<AgentOption>,
}
msg!(TaskOptions, t::TASK_OPTIONS);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskTodosGet {
    pub workspace_id: String,
}
msg!(TaskTodosGet, t::TASK_TODOS_GET);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoOption {
    pub id: String,
    pub text: String,
    /// Retired ⚡ flag: always `false`. The field stays so phones that still decode it keep working.
    pub auto: bool,
    pub attachments: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskTodos {
    pub workspace_id: String,
    pub todos: Vec<TodoOption>,
    pub overflow: u64,
}
msg!(TaskTodos, t::TASK_TODOS);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskSkillsGet {
    pub req_id: String,
    pub workspace_id: String,
    pub agent_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force_reload: Option<bool>,
}
msg!(TaskSkillsGet, t::TASK_SKILLS_GET);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskSkills {
    pub req_id: String,
    pub workspace_id: String,
    pub agent_kind: String,
    /// `ok`, `workspaceExpired` or `failed`.
    pub status: String,
    pub delivery_mode: SkillDeliveryMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    pub skills: Vec<SkillOption>,
}
msg!(TaskSkills, t::TASK_SKILLS);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskCreate {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<crate::agents::model_catalog::TaskSpeed>,
    /// Cursor only: allow Max mode for this task. Absent (an older phone) = not allowed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_max: bool,
    pub client_msg_id: String,
    pub workspace_id: String,
    pub agent_kind: String,
    /// `default` or `yolo`.
    pub permission: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo_id: Option<String>,
    pub text: String,
    /// A model id from `task.options`; absent = the Agent's own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// A reasoning effort offered for that model (or for "Default"); absent = the Agent's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The mark the task's session wears from its first report (docs/specs/session-marks.md D16). The Mac arms it with
    /// the launch, as its own New Task window does, so only a task that runs in a terminal can carry one
    /// (`AgentOption::mark_preset`); on any other route it is left unused. Absent = none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<MarkView>,
}
msg!(TaskCreate, t::TASK_CREATE);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskStatus {
    pub client_msg_id: String,
    /// `accepted`, `launching`, `launched`, `watching`, `unmatched` or `failed`.
    pub stage: String,
    /// The route selected for this launch, once resolved. Older Macs omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_target: Option<crate::codex_desktop::LaunchTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_key: Option<String>,
}
msg!(TaskStatus, t::TASK_STATUS);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlotTake {
    pub client_msg_id: String,
}
msg!(SlotTake, t::SLOT_TAKE);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlotState {
    pub rev: u64,
    pub active: bool,
    pub auto_activation: bool,
}
msg!(SlotState, t::SLOT_STATE);

// ---------------------------------------------------------------- away mode (docs/specs/special-replies.md)

/// The global away switch as the phone sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AwayGlobal {
    /// Unix milliseconds the switch went on.
    pub since_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Automatic replies handed out since it went on.
    #[serde(default)]
    pub replies: u32,
}

/// One Agent session that was set on its own. Only sessions of a known Agent (`sid:` keys) are
/// listed: the phone names them by the Agent's own session id, the one in its `agentKey`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AwaySession {
    pub session_id: String,
    /// `away`, `mute` or `normal`.
    pub mode: String,
    pub since_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default)]
    pub replies: u32,
}

/// The Mac's away state, sent after `hello`, on every change and on `resync` of the `away` stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AwayState {
    /// Kept outside global so older phones never mistake a pause for automatic replies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_since_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mute_all: Option<bool>,
    pub rev: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub global: Option<AwayGlobal>,
    #[serde(default)]
    pub sessions: Vec<AwaySession>,
    /// Questions that reached the user as escalations and still wait for an answer.
    #[serde(default)]
    pub escalated_waiting: u32,
}
msg!(AwayState, t::AWAY_STATE);

/// Turn the global away switch on (with an optional note for the Agents) or off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AwaySet {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mute_all: Option<bool>,
    pub client_msg_id: String,
    pub on: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}
msg!(AwaySet, t::AWAY_SET);

/// Set or clear what one Agent session does on its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AwaySessionSet {
    pub client_msg_id: String,
    pub session_id: String,
    /// `follow` (no setting of its own), `away`, `mute` or `normal`.
    pub setting: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}
msg!(AwaySessionSet, t::AWAY_SESSION_SET);

// ---------------------------------------------------------------- session marks (docs/specs/session-marks.md)

/// How many marks `marks.state` carries at most: as many as the store of the Mac keeps, which is the most the Mac can
/// have to send (a test holds the two, and the copy another Mac keeps of them, equal). Which of them it sends is the
/// Mac's own choice (docs/specs/session-marks.md D17), so the table follows what a person did lately, not how long the
/// app has been used. A thousand marks are about 120 KB of JSON, and the table is compressed, within the size of one
/// broker message.
pub const MAX_SYNCED_MARKS: usize = 1000;

/// What a person put on a session: one text character or a built-in icon (`i:<name>`), a colour and a short label.
/// The Mac that owns the session validates every mark before it stores one; a device draws what it is sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkView {
    pub glyph: String,
    /// One of the colour ids of `src/lib/sessionMarkVocab.json`.
    pub color: String,
    /// Left out when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

/// One row of the marks table: the mark and the session it is on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkEntry {
    /// `{kind}:{sessionId}`: the same string as `AgentView::key` and `RequestView::agent_key`.
    pub key: String,
    pub glyph: String,
    pub color: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Unix milliseconds: when the Mac wrote the mark.
    pub updated_at_ms: u64,
}

/// The marks on the sessions of the Mac that a device may need, in the order of their keys: those of the sessions the
/// Mac lists and those written lately, at most [`MAX_SYNCED_MARKS`] (docs/specs/session-marks.md D17). Sent after
/// `hello`, to a device that is behind after a change, and on `resync` of the `marks` stream, and only to a device that
/// said `Hello::session_marks`. It is the whole table each time, compressed like the other list streams
/// (`is_compressible`): it changes when a person edits, which is rare, and the table follows recent use, so a device has
/// nothing to merge and a mark taken off (or aged out) disappears with the next state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarksState {
    pub rev: u64,
    pub marks: Vec<MarkEntry>,
}
msg!(MarksState, t::MARKS_STATE);

/// What one `session.edit` changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionEditOp {
    /// Put a mark on the session, or take it off.
    SetMark,
    /// Give the session the title the person typed (it is pinned: the Agent's own naming stops).
    SetTitle,
}

/// A person changes the mark or the title of a session of this Mac from another device, the way the editor of the
/// Mac itself does. The Mac validates it, applies it and answers with `session.edit.result`; a device whose Mac did
/// not say `Caps::session_marks` does not send it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionEdit {
    pub client_msg_id: String,
    /// `{kind}:{sessionId}`.
    pub agent_key: String,
    pub op: SessionEditOp,
    /// `setMark`: the mark to put on the session; left out to take the mark off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<MarkView>,
    /// `setTitle`: the title the person typed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}
msg!(SessionEdit, t::SESSION_EDIT);

/// Where a title went, as the Mac's own editor lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionTitleLayer {
    /// `askhuman`, `terminal` or `native`.
    pub id: String,
    /// `done`, `queued`, `skipped` or `failed`.
    pub state: String,
    /// Why, in English, for a tooltip or a log.
    pub detail: String,
    /// `native` only: when the Agent shows a title written to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
}

/// The title as the Mac stored it (cleaned) and how far each layer got.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionTitleView {
    pub title: String,
    pub layers: Vec<SessionTitleLayer>,
}

/// What became of a `session.edit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionEditResult {
    pub client_msg_id: String,
    pub agent_key: String,
    pub op: SessionEditOp,
    pub ok: bool,
    /// Why it was refused, in plain English.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// `setMark`: the mark as stored; left out when it was taken off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<MarkView>,
    /// `setTitle`: the title as stored and where it went.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<SessionTitleView>,
}
msg!(SessionEditResult, t::SESSION_EDIT_RESULT);

impl SessionEditResult {
    /// The refusal of `edit`.
    pub fn refused(edit: &SessionEdit, error: impl Into<String>) -> Self {
        Self {
            client_msg_id: edit.client_msg_id.clone(),
            agent_key: edit.agent_key.clone(),
            op: edit.op,
            ok: false,
            error: Some(error.into()),
            mark: None,
            title: None,
        }
    }
}

// ---------------------------------------------------------------- todos (docs/specs/ios-todos.md §5)

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TodoProjectsGet {}
msg!(TodoProjectsGet, t::TODO_PROJECTS_GET);

/// One project of the Mac's todo view. The phone never sees a path: `id` is a hash of the
/// project key and `hint` tells same-named projects apart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoProjectRow {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// Normalized git remote of a synced project, e.g. `github.com/acme/app`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    pub pending: u64,
    pub history: u64,
    /// `local` (sync is off), `synced`, `cloudOnly` or `localOnly`.
    pub scope: String,
    /// `withTodos`, `recent`, `synced`, `empty` or `localOnly`.
    pub section: String,
    /// `working` or `idle`: an Agent is live in the project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Names of the Macs that have a directory for a synced project.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub macs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoSyncDevice {
    pub name: String,
    pub last_sync_ms: u64,
    pub this_mac: bool,
}

/// Facts about iCloud todo sync on the Mac; the phone derives its status line from them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoSyncInfo {
    pub syncing: bool,
    /// `accountChanged`, `zoneMissing`, `notSignedIn` or `quota`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<String>,
    /// `running`, `notRunning`, `incompatible` or `unsupported`.
    pub helper: String,
    pub unsynced: u64,
    pub last_pull_ms: u64,
    pub last_push_ms: u64,
    pub devices: Vec<TodoSyncDevice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoProjects {
    pub rev: u64,
    /// `local`, or `icloud` when this Mac syncs its todos.
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<TodoSyncInfo>,
    pub projects: Vec<TodoProjectRow>,
    /// More projects existed than [`TODO_MAX_PROJECTS`].
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
}
msg!(TodoProjects, t::TODO_PROJECTS);

impl TodoProjects {
    /// No projects, sync off.
    pub fn empty() -> Self {
        Self {
            rev: 0,
            mode: "local".to_string(),
            sync: None,
            projects: Vec::new(),
            truncated: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoListGet {
    pub id: String,
}
msg!(TodoListGet, t::TODO_LIST_GET);

/// "N attachments, on that Mac": attachments never sync (todo-sync T6), only this hint does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoAttHint {
    pub n: u64,
    pub dev: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoItem {
    pub id: String,
    pub text: String,
    pub created_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Retired ⚡ flag: always `false` (and then omitted). Phones that still decode it keep working.
    #[serde(default, skip_serializing_if = "is_false")]
    pub auto: bool,
    /// Attachments this Mac holds for the todo (the phone only shows the count).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub att: u64,
    /// Name of the Mac that created the todo, when it is not the one answering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub att_on: Option<TodoAttHint>,
    /// The Agent family working on the todo (`Cursor`), while its claim has not run out
    /// (docs/specs/todo-collaboration.md D3). Additive: older phones ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_by: Option<String>,
    /// Marked as a reminder for the person: no Agent claims or completes it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub reminder_only: bool,
    /// A question on its thread waits for the person's answer (D17).
    #[serde(default, skip_serializing_if = "is_false")]
    pub waiting: bool,
    /// How many entries its thread has; the entries come with `todo.get`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub thread: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoDone {
    pub id: String,
    pub text: String,
    pub created_at_ms: u64,
    pub done_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub att: u64,
    /// Name of the Mac that finished the todo, when it is not the one answering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_on: Option<String>,
    /// The Agent family that finished the todo, when one did (docs/specs/todo-collaboration.md D6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_by: Option<String>,
    /// How many entries its thread had; the entries come with `todo.get`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub thread: u64,
}

/// The todos of one project. Sent in answer to `todo.list.get` and inside `todo.ack`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoList {
    pub id: String,
    /// The project id still names a project of this Mac (everything below is empty when not).
    pub found: bool,
    pub rev: u64,
    pub name: String,
    /// Retired ⚡ flag: always `false`, which makes phones that still have the toggle hide it.
    pub can_auto: bool,
    /// Newest last, like the queue; at most [`TODO_MAX_PENDING`].
    pub pending: Vec<TodoItem>,
    pub pending_total: u64,
    /// Newest first; at most [`TODO_MAX_HISTORY`].
    pub history: Vec<TodoDone>,
    pub history_total: u64,
}
msg!(TodoList, t::TODO_LIST);

impl TodoList {
    /// The answer for an id that names no project of this Mac.
    pub fn missing(id: &str, rev: u64) -> Self {
        Self {
            id: id.to_string(),
            found: false,
            rev,
            name: String::new(),
            can_auto: false,
            pending: Vec::new(),
            pending_total: 0,
            history: Vec::new(),
            history_total: 0,
        }
    }

    /// Drops what does not fit: the history first, then the tail of the queue (the todos the
    /// Agent takes last), halving each time. Returns `false` when nothing is left to drop.
    pub fn shrink(&mut self) -> bool {
        if !self.history.is_empty() {
            self.history.truncate(self.history.len() / 2);
            true
        } else if self.pending.len() > 1 {
            self.pending.truncate(self.pending.len() / 2);
            true
        } else {
            false
        }
    }
}

/// Asks for one todo by its id alone: what a link in a message names (docs/specs/todo-collaboration.md 6.3). The
/// phone does not know which project it sits under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoGet {
    pub todo_id: String,
}
msg!(TodoGet, t::TODO_GET);

/// A file written on a thread: the name and size only; the bytes stay on the Mac.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoThreadFile {
    pub name: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoThreadOption {
    pub text: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub recommended: bool,
}

/// The answer to a question on a thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoThreadAnswer {
    pub at_ms: u64,
    /// The person answered, on whichever surface. Otherwise `by` names the Agent family.
    #[serde(default, skip_serializing_if = "is_false")]
    pub human: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// One entry of a todo's thread (docs/specs/todo-collaboration.md D4-D6). Entries of a kind this Mac does not
/// know are left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoThreadEntry {
    pub id: String,
    pub at_ms: u64,
    /// The person wrote it. Otherwise `by` names the Agent family.
    #[serde(default, skip_serializing_if = "is_false")]
    pub human: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// `note` or `question`; a phone skips a kind it does not know.
    pub kind: String,
    /// The note, or the question.
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<TodoThreadFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<TodoThreadOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<TodoThreadAnswer>,
}

/// The project a todo sits under, as `todo.list.get` names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoDetailProject {
    pub id: String,
    pub name: String,
}

/// One todo with its thread, in answer to `todo.get`. A todo that is not on this Mac (removed, or not synced here
/// yet) comes back with `found: false`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoDetail {
    pub todo_id: String,
    pub found: bool,
    pub rev: u64,
    /// `pending`, `claimed`, `waiting`, `done` or `gone`: the words of `RefView::state`.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<TodoDetailProject>,
    pub text: String,
    pub created_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Attachments this Mac holds for the todo (the phone only shows the count).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub att: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_by: Option<String>,
    /// Until when the claim holds, in Unix milliseconds; 0 without a claim.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub claim_until_ms: u64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub reminder_only: bool,
    /// When it was finished, in Unix milliseconds; 0 while it is pending.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub done_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_by: Option<String>,
    /// Oldest first. When the thread is too long for one message the oldest entries are left out.
    pub thread: Vec<TodoThreadEntry>,
    /// How many entries the thread has in all.
    pub thread_total: u64,
}
msg!(TodoDetail, t::TODO_DETAIL);

impl TodoDetail {
    /// The answer for an id that names no todo on this Mac.
    pub fn missing(todo_id: &str, rev: u64) -> Self {
        Self {
            todo_id: todo_id.to_string(),
            found: false,
            rev,
            state: "gone".to_string(),
            project: None,
            text: String::new(),
            created_at_ms: 0,
            agent: None,
            att: 0,
            claimed_by: None,
            claim_until_ms: 0,
            reminder_only: false,
            done_at_ms: 0,
            done_by: None,
            thread: Vec::new(),
            thread_total: 0,
        }
    }

    /// Drops the oldest half of the thread to make the message fit. Returns `false` when nothing is left to drop.
    pub fn shrink(&mut self) -> bool {
        if self.thread.len() > 1 {
            let drop = self.thread.len() / 2;
            self.thread.drain(..drop);
            true
        } else {
            false
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoOp {
    pub client_msg_id: String,
    /// Project id.
    pub id: String,
    /// `add`, `edit`, `complete`, `restore`, `remove`, `reorder`, `note` (write on the thread), `release` (take the
    /// claim away from an Agent) or `remind` (turn "remind me only" on or off); `auto` is retired and refused.
    pub op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Retired ⚡ flag: read so older phones still parse, never acted on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<bool>,
    /// The pending ids in their new order (`reorder`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<Vec<String>>,
    /// Whether "remind me only" is to be on (`remind`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
}
msg!(TodoOp, t::TODO_OP);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoAck {
    pub client_msg_id: String,
    /// `ok`, `notFound`, `rejected` or `failed`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The id of the todo `add` created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo_id: Option<String>,
    /// The project as it is after the operation (also after a refusal, so the phone catches up).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<TodoList>,
}
msg!(TodoAck, t::TODO_ACK);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoWatch {
    pub on: bool,
}
msg!(TodoWatch, t::TODO_WATCH);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoChanged {
    pub rev: u64,
}
msg!(TodoChanged, t::TODO_CHANGED);

// ---------------------------------------------------------------- session history (docs/specs/ios-session-history.md §5)

/// Asks for the exchanges of one Agent session that are older than a cursor, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionHistoryGet {
    /// The phone's own number for this call, handed back in the answer. It is not the id of an AskHuman
    /// request (`request.get` calls that `requestId`).
    pub req_id: String,
    /// `{kind}:{sessionId}`: what `AgentView::key` and `RequestView::agent_key` carry.
    pub agent_key: String,
    /// The cursor: only exchanges whose `(at, id)` is below `(before_ms, before_id)` come back; without a
    /// `before_id` that is the ones with `at < before_ms`.
    pub before_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_id: Option<String>,
    /// How many the phone would like; the Mac keeps it within `1..=SESSION_HISTORY_PAGE_MAX`.
    pub limit: u32,
    /// The phone wants the pictures of the exchanges (`SessionExchange::pictures`). It only asks when the Mac
    /// announced `Caps::history_pictures`; without it the page is what it always was.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pictures: bool,
    /// The phone wants `SessionExchange::inline_assets` resolved for each exchange.
    #[serde(default, skip_serializing_if = "is_false")]
    pub inline_assets: bool,
    /// The phone opens the links to todos: the exchanges keep them and carry `SessionExchange::refs`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub refs: bool,
    /// The peer opens inline agent session links: exchanges keep them and carry `kind == "agent"`
    /// entries in `SessionExchange::refs`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub agent_refs: bool,
}
msg!(SessionHistoryGet, t::HISTORY_SESSION_GET);

/// One question of a past exchange and what was answered to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionQuestion {
    pub text: String,
    /// The options that were chosen, as text; empty when none was or the answer is words only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected: Vec<String>,
    /// What was written to the question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    /// How many images and files went with the answer (never their names or paths).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub images: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub files: u64,
    /// The images of the answer the phone can look at, at most `HISTORY_PICTURES_MAX`, in the order they were
    /// attached (`images` still counts them all). Only with `SessionHistoryGet::pictures` and
    /// `HistoryExchangeGet`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<AssetRef>,
}

/// One entry of the Mac's history: an ask and how it was answered. Its `id` is the request's id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionExchange {
    pub id: String,
    /// Unix milliseconds the answer was recorded.
    pub at: i64,
    /// Unix milliseconds the Agent originally asked the request; absent on legacy entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_at: Option<i64>,
    /// Where it was answered: `popup`, `dingding`, `feishu`, `telegram`, `slack`, `ios`, or `away` / `mute`
    /// for the automatic replies. Passed on as the Mac knows it.
    pub channel: String,
    /// The message and the questions are Markdown.
    #[serde(default, skip_serializing_if = "is_false")]
    pub markdown: bool,
    pub message: String,
    /// Files that went with the message (a count: no names, no paths).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub attachments: u64,
    /// The images among those files the phone can look at, at most `HISTORY_PICTURES_MAX`, in the order they
    /// were attached (`attachments` still counts every file). Only with `SessionHistoryGet::pictures` and
    /// `HistoryExchangeGet`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<AssetRef>,
    pub qs: Vec<SessionQuestion>,
    /// Notes written on passages of the message (a count).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub notes: u64,
    /// Path-free attachment and image annotations for read-only history replay on iOS
    /// (docs/specs/attachment-annotations.md P4). Never contains Mac disk paths.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_annotations: Vec<SessionAttachmentAnnotation>,
    /// A note the Agent did not wait on (docs/specs/agent-notes.md N3). Its `qs` stay the fallback question
    /// (empty, one option "Received") that a phone without notes shows.
    #[serde(default, skip_serializing_if = "is_false")]
    pub r#async: bool,
    /// The note was an Agent's away report.
    #[serde(default, skip_serializing_if = "is_false")]
    pub away_report: bool,
    /// What the user wrote back to the note; absent when it was only received.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_reply: Option<SessionNoteReply>,
    /// Local Markdown links and inline images resolved on the originating Mac.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inline_assets: Vec<InlineAssetRef>,
    /// The todos that the texts link to (`SessionHistoryGet::refs`), as they stand now.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<RefView>,
}

/// Path-free projection of an attachment or image annotation group for iOS session history replay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionAttachmentAnnotation {
    /// `"text"`, `"image"`, or `"html"`.
    pub kind: String,
    /// Basename only (never a Mac disk path).
    pub name: String,
    /// Matches `AssetRef::asset_id` (`picture_id`) when the target is a history picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture_id: Option<String>,
    /// 0-based inline HTML fenced block index when the target is an inline HTML preview block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_index: Option<usize>,
    /// Rendered HTML viewport dimensions when `kind == "html"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<crate::annotations::HtmlViewport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<SessionTextAnnotation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<crate::annotations::ImageMark>,
    /// Rendered HTML annotation entries when `kind == "html"`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub html_entries: Vec<crate::annotations::HtmlAnnotationEntry>,
}

/// One clipped text annotation entry for iOS session history replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionTextAnnotation {
    pub quote: String,
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
}

/// The reply to a note, as the phone shows it: the words and the counts, never a file name or a path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionNoteReply {
    /// How the reply reached the Agent when it was written.
    pub delivery: crate::history::NoteDelivery,
    pub text: String,
    /// Files and images that went with the reply.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub attachments: u64,
    /// Notes written on passages of the note's message together with the reply.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub notes: u64,
}

impl SessionExchange {
    /// Every picture of the exchange: those of the message, then those of each question's answer.
    fn pictures_mut(&mut self) -> impl Iterator<Item = &mut AssetRef> {
        self.pictures
            .iter_mut()
            .chain(self.qs.iter_mut().flat_map(|q| q.pictures.iter_mut()))
    }

    /// Takes the thumbnails off the pictures; the pictures stay and the phone still opens them.
    /// Returns `false` when there was no thumbnail to take.
    pub fn strip_thumbs(&mut self) -> bool {
        let mut stripped = false;
        for picture in self.pictures_mut() {
            stripped |= picture.thumb.take().is_some();
        }
        for inline in &mut self.inline_assets {
            if let Some(asset) = inline.asset.as_mut() {
                stripped |= asset.thumb.take().is_some();
            }
        }
        stripped
    }

    /// Cuts every text of the exchange in half (see [`halve_text`]); `false` when nothing was long enough.
    fn halve_texts(&mut self) -> bool {
        let mut cut = halve_text(&mut self.message);
        for question in &mut self.qs {
            cut |= halve_text(&mut question.text);
            for option in &mut question.selected {
                cut |= halve_text(option);
            }
            if let Some(input) = question.input.as_mut() {
                cut |= halve_text(input);
            }
        }
        if cut {
            super::message_refs::prune_exchange_refs(self);
        }
        cut
    }
}

/// One title a session had (docs/specs/session-title-sync.md §7.5): what it was called, from when, and who
/// called it so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionTitleChange {
    /// When the title took effect, in milliseconds since the epoch; it held until the next change.
    pub t: i64,
    pub title: String,
    /// Who gave it: `agent`, `manual`, `auto` or `backfill`. Text, so a source a newer Mac adds does not stop
    /// an older phone from reading the rest.
    pub src: String,
}

/// A page of a session's earlier exchanges, newest first, in answer to `history.session.get`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionHistory {
    pub req_id: String,
    pub agent_key: String,
    pub items: Vec<SessionExchange>,
    /// There are exchanges older than the last of `items`.
    pub more: bool,
    /// The titles the session has had, oldest first, when it has had more than one. Left out when it has had
    /// one or none, and by a Mac that predates it; a phone that predates it never reads it. It is the same on
    /// every page of a session, even on one with no exchanges (a cursor of 1 ms asks for the titles alone).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub title_history: Vec<SessionTitleChange>,
}
msg!(SessionHistory, t::HISTORY_SESSION);

impl SessionHistory {
    /// The answer when there is nothing to show: a key the Mac cannot read, a session without records,
    /// a history switched off. Not an error.
    pub fn empty(req_id: &str, agent_key: &str) -> Self {
        Self {
            req_id: req_id.to_string(),
            agent_key: agent_key.to_string(),
            items: Vec::new(),
            more: false,
            title_history: Vec::new(),
        }
    }

    /// Makes the page smaller. First the thumbnails of the oldest exchange that still has some go (the
    /// pictures stay: the phone shows a placeholder and still opens them). Then it drops the older half of the
    /// exchanges (the phone asks again from the oldest one it got, so `more` turns true), and with one exchange
    /// left cuts every text of it in half. Returns `false` when there is nothing left to cut.
    pub fn shrink(&mut self) -> bool {
        // The page is newest first, so the oldest exchange is the last.
        for item in self.items.iter_mut().rev() {
            if item.strip_thumbs() {
                return true;
            }
        }
        if self.items.len() > 1 {
            self.items.truncate(self.items.len().div_ceil(2));
            self.more = true;
            return true;
        }
        self.items
            .first_mut()
            .is_some_and(SessionExchange::halve_texts)
    }
}

/// Asks for one exchange of the history by its id, the id of the request it answered (docs/specs/
/// ios-history-pictures.md HP9): the History tab's detail page uses it to show the pictures of a record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryExchangeGet {
    /// The phone's own number for this call, handed back in the answer (like `SessionHistoryGet::req_id`).
    pub req_id: String,
    pub id: String,
    /// The phone wants `SessionExchange::inline_assets` resolved for this exchange.
    #[serde(default, skip_serializing_if = "is_false")]
    pub inline_assets: bool,
    /// The phone opens the links to todos: the exchange keeps them and carries `SessionExchange::refs`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub refs: bool,
    /// The peer opens inline agent session links: the exchange keeps them and carries
    /// `kind == "agent"` entries in `SessionExchange::refs`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub agent_refs: bool,
}
msg!(HistoryExchangeGet, t::HISTORY_EXCHANGE_GET);

/// The exchange asked for, pictures included, in answer to `history.exchange.get`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryExchange {
    pub req_id: String,
    pub id: String,
    /// `None` when the Mac has no such record (it keeps the last few hundred) or its history is switched off.
    /// Not an error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<SessionExchange>,
}
msg!(HistoryExchange, t::HISTORY_EXCHANGE);

impl HistoryExchange {
    /// The answer when there is nothing to show.
    pub fn empty(req_id: &str, id: &str) -> Self {
        Self {
            req_id: req_id.to_string(),
            id: id.to_string(),
            item: None,
        }
    }

    /// Makes the answer smaller: first the thumbnails go, then half of every text. Returns `false` when
    /// there is nothing left to cut.
    pub fn shrink(&mut self) -> bool {
        let Some(item) = self.item.as_mut() else {
            return false;
        };
        item.strip_thumbs() || item.halve_texts()
    }
}

/// Cuts a text to half its characters (it then ends in `…`), never landing inside a `todo-ref` or
/// `agent-ref` link. Texts of a few characters stay.
fn halve_text(text: &mut String) -> bool {
    const FLOOR: usize = 32;
    let chars = text.chars().count();
    if chars <= FLOOR {
        return false;
    }
    let keep = (chars / 2).max(FLOOR - 1);
    let cut = super::message_refs::prefix_whole(text, keep);
    *text = format!("{cut}…");
    true
}

// ---------------------------------------------------------------- assets and uploads

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetLinkGet {
    pub req_id: String,
    pub asset_id: String,
    pub ref_key: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub image: bool,
}
msg!(AssetLinkGet, t::ASSET_LINK_GET);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetLink {
    pub req_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<AssetRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}
msg!(AssetLink, t::ASSET_LINK);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetGet {
    pub asset_id: String,
    pub from: u64,
    pub count: u64,
    /// `preview` asks for the downscaled preview of an image (docs/specs/ios-attachment-traffic.md §5.4); nothing, or
    /// any value this Mac does not know, asks for the file itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
}
msg!(AssetGet, t::ASSET_GET);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HtmlRange {
    pub start: u32,
    pub size: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HtmlGet {
    pub asset_id: String,
    pub ticket: String,
    /// Empty requests a manifest. Otherwise fetch these ordered ranges as a single window.
    pub ranges: Vec<HtmlRange>,
}
msg!(HtmlGet, t::HTML_GET);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HtmlChunk {
    pub asset_id: String,
    pub ticket: String,
    pub index: u64,
    pub total: u64,
    pub deflated: bool,
    /// Present only on the manifest, naming the original bytes of the whole file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}
msg!(HtmlChunk, t::HTML_CHUNK);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectRequest {
    pub id: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub close: bool,
}
msg!(DirectRequest, t::DIRECT_REQUEST);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectOffer {
    pub id: String,
    pub hosts: Vec<String>,
    pub port: u16,
    pub secret: String,
}
msg!(DirectOffer, t::DIRECT_OFFER);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewStart {
    pub id: String,
    pub broker: bool,
}
msg!(PreviewStart, t::PREVIEW_START);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewReady {
    pub id: String,
}
msg!(PreviewReady, t::PREVIEW_READY);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewData {
    pub id: String,
    pub seq: u64,
}
msg!(PreviewData, t::PREVIEW_DATA);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewEnd {
    pub id: String,
}
msg!(PreviewEnd, t::PREVIEW_END);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetChunk {
    pub asset_id: String,
    pub index: u64,
    /// Number of chunks of the whole file.
    pub total: u64,
    /// Size of the whole file in bytes.
    pub size: u64,
    /// SHA-256 (hex) of the whole file, present on the first chunk only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// What these chunks are: `preview`, or `original` for a file that was sent as it is although the phone asked
    /// for a preview. Present only when the `asset.get` had a `variant`, so the chunks of a request without one are
    /// the same as they always were. `index`, `total`, `size` and `sha256` describe the bytes that are sent, preview
    /// or file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    /// Base64 chunk data. A blob frame carries the bytes after its header instead, so its header has no `data`: the sender
    /// takes the key out of the header (`gateway::assets::send_chunk`), and the default applies when it is read. The
    /// message itself always has the key, an empty file's one empty chunk included, as older peers require it.
    #[serde(default)]
    pub data: String,
}
msg!(AssetChunk, t::ASSET_CHUNK);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetError {
    pub asset_id: String,
    /// A missing, oversized or unreadable asset, or an HTML range that changed after the manifest.
    pub reason: String,
}
msg!(AssetError, t::ASSET_ERROR);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadScope {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadBegin {
    pub upload_id: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub chunks: u64,
    pub sha256: String,
    pub scope: UploadScope,
}
msg!(UploadBegin, t::UPLOAD_BEGIN);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadChunk {
    pub upload_id: String,
    pub index: u64,
    /// Base64 chunk data. A blob frame carries the bytes after its header instead, so its header has no `data`, and the
    /// default applies when it is read. The message itself always has the key, as older peers require it.
    #[serde(default)]
    pub data: String,
}
msg!(UploadChunk, t::UPLOAD_CHUNK);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadAck {
    pub upload_id: String,
    pub next_index: u64,
    /// `ok`, `complete` or `error`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}
msg!(UploadAck, t::UPLOAD_ACK);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadCancel {
    pub upload_id: String,
}
msg!(UploadCancel, t::UPLOAD_CANCEL);

// ---------------------------------------------------------------- registry

macro_rules! registry {
    ($($ty:ty),* $(,)?) => {
        /// Every message type of the catalog (pairing messages included).
        pub const ALL_TYPES: &[&str] = &[$(<$ty as Msg>::TYPE),*];

        /// Strictly decodes `body` as the message type `ty` and encodes it back; `None` for an
        /// unknown type. Used to validate peer input and by the cross-language fixtures.
        pub fn normalize(ty: &str, body: &Value) -> Option<Result<Value, serde_json::Error>> {
            match ty {
                $(<$ty as Msg>::TYPE => Some(
                    serde_json::from_value::<$ty>(body.clone())
                        .and_then(|msg| serde_json::to_value(&msg)),
                ),)*
                _ => None,
            }
        }
    };
}

registry!(
    PairRequest,
    PairPending,
    PairReject,
    PairAccept,
    PairDone,
    Hello,
    HelloAck,
    ErrorBody,
    Resync,
    Ping,
    Pong,
    MacInfo,
    Unpair,
    Unpaired,
    PushRegister,
    PushState,
    PushDeliver,
    PushAck,
    PushUnregister,
    PushProbe,
    PushProbeAck,
    InboxSnapshot,
    RequestNew,
    RequestGet,
    RequestFull,
    RequestAck,
    RequestSeen,
    RequestResolved,
    AnswerSubmit,
    AnswerAck,
    NoteAckBatch,
    NoteAckBatchAck,
    ConfirmDecide,
    ConfirmAck,
    AgentsSnapshot,
    AgentsDelta,
    FollowSet,
    FollowState,
    FollowEvent,
    WatchOpen,
    WatchClose,
    WatchFrame,
    WatchClosed,
    InterjectSend,
    InterjectAck,
    InterjectClear,
    InterjectQuery,
    InterjectState,
    InterjectConsumed,
    TaskOptionsGet,
    TaskOptions,
    TaskTodosGet,
    TaskTodos,
    TaskSkillsGet,
    TaskSkills,
    TaskCreate,
    TaskStatus,
    SlotTake,
    SlotState,
    AwayState,
    AwaySet,
    AwaySessionSet,
    MarksState,
    SessionEdit,
    SessionEditResult,
    TodoProjectsGet,
    TodoProjects,
    TodoListGet,
    TodoList,
    TodoGet,
    TodoDetail,
    TodoOp,
    TodoAck,
    TodoWatch,
    TodoChanged,
    SessionHistoryGet,
    SessionHistory,
    HistoryExchangeGet,
    HistoryExchange,
    AssetLinkGet,
    AssetLink,
    HtmlGet,
    HtmlChunk,
    DirectRequest,
    DirectOffer,
    PreviewStart,
    PreviewReady,
    PreviewData,
    PreviewEnd,
    AssetGet,
    AssetChunk,
    AssetError,
    UploadBegin,
    UploadChunk,
    UploadAck,
    UploadCancel,
);

// ---------------------------------------------------------------- push plaintext (plan §4.8)

/// Authenticated notification payload shared by MQTT and the push relay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushPlain {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eid: Option<String>,
    /// True for a synchronous question. Audible notes also use `ask`, but never require a reply.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub requires_reply: bool,
    /// `ask`, `note`, `confirm`, `follow.done`, `follow.failed`, `probe` or `resolved` (older Macs also sent
    /// `follow.waiting`).
    pub k: String,
    /// Request id (or agent key for follow events).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rid: Option<String>,
    /// Mac display name.
    pub mac: String,
    pub agent: String,
    pub project: String,
    /// Title of the Agent session behind a request (cut short for a notification).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// Preview text (<= 120 characters) or the nonce for a probe.
    pub text: String,
    pub ts: i64,
}

/// Request body of the relay's `/v1/push`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayPush {
    pub handle: String,
    /// `alert` or `replace`.
    pub kind: String,
    pub loc_key: String,
    pub thread_id: String,
    pub collapse_id: String,
    pub ah: super::envelope::Envelope,
}

// ---------------------------------------------------------------- pairing code

/// `ahpair1.` + base64url(JSON): everything a phone needs to pair (also shown as a QR code).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairCode {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dm: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dh: Vec<String>,
    #[serde(default, skip_serializing_if = "crate::config::is_zero_u16")]
    pub dp: u16,
    #[serde(default, skip_serializing_if = "is_none_or_empty")]
    pub df: Option<String>,
    pub v: u32,
    /// Broker host.
    pub h: String,
    /// TLS port.
    pub p: u16,
    /// WSS port.
    pub w: u16,
    /// Broker username.
    pub u: String,
    /// Broker password.
    pub pw: String,
    /// Relay base URL.
    pub r: String,
    /// Mac id.
    pub m: String,
    /// Mac display name.
    pub mn: String,
    /// Ticket id.
    pub t: String,
    /// Ticket secret, base64url.
    pub ts: String,
    /// Mac ephemeral public key, base64url.
    pub ek: String,
    /// Expiry, unix seconds.
    pub x: i64,
}

pub const DIRECT_USER: &str = "direct";
pub const PAIR_CODE_PREFIX: &str = "ahpair1.";

impl PairCode {
    pub fn encode(&self) -> String {
        let json = serde_json::to_vec(self).expect("pair code serializes");
        format!("{PAIR_CODE_PREFIX}{}", super::crypto::b64u(&json))
    }

    pub fn decode(text: &str) -> Option<Self> {
        let body = text.trim().strip_prefix(PAIR_CODE_PREFIX)?;
        serde_json::from_slice(&super::crypto::b64u_decode(body)?).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_ack_only_advertises_direct_fields_when_set() {
        let mut ack: HelloAck = serde_json::from_value(serde_json::json!({
            "nonce":"n","epoch":"e","macName":"Mac",
            "caps":{"newTask":false,"interject":false,"watch":false},
            "slot":{"active":true,"autoActivation":false}
        }))
        .unwrap();
        let broker = serde_json::to_value(&ack).unwrap();
        for key in ["directHosts", "directPort", "directFixedHost"] {
            assert!(broker.get(key).is_none());
        }
        ack.direct_port = Some(48791);
        ack.direct_hosts = Some(vec!["192.0.2.1".into()]);
        ack.direct_fixed_host = Some(String::new());
        assert!(serde_json::to_value(&ack)
            .unwrap()
            .get("directFixedHost")
            .is_none());
        ack.direct_fixed_host = Some("mac.example".into());
        let direct = serde_json::to_value(&ack).unwrap();
        assert_eq!(direct["directHosts"][0], "192.0.2.1");
        assert_eq!(direct["directPort"], 48791);
        assert_eq!(direct["directFixedHost"], "mac.example");
        assert_eq!(serde_json::from_value::<HelloAck>(direct).unwrap(), ack);
    }

    #[test]
    fn agent_silent_defaults_to_false_and_round_trips_when_true() {
        let fixtures: serde_json::Value =
            serde_json::from_str(include_str!("../../../ios/Fixtures/wire-v1/messages.json"))
                .unwrap();
        let sample = fixtures["samples"]
            .as_array()
            .unwrap()
            .iter()
            .find(|sample| sample["name"] == "silent-child")
            .unwrap();
        let snapshot: AgentsSnapshot = serde_json::from_value(sample["body"].clone()).unwrap();
        assert!(!snapshot.agents[0].silent);
        assert!(snapshot.agents[1].silent);
        assert_eq!(serde_json::to_value(snapshot).unwrap(), sample["body"]);
    }

    #[test]
    fn topics_have_the_documented_layout() {
        assert_eq!(topic_down("u1", "p"), "ah/u1/d/p");
        assert_eq!(topic_up("u1", "m"), "ah/u1/u/m");
        assert_eq!(topic_presence("u1", "x"), "ah/u1/s/x");
        assert_eq!(topic_presence_filter("u1"), "ah/u1/s/+");
        assert_eq!(topic_pair("u1", "t"), "ah/u1/p/t");
        assert_eq!(presence_device("u1", "ah/u1/s/x").as_deref(), Some("x"));
        assert_eq!(presence_device("u1", "ah/u2/s/x"), None);
        assert_eq!(presence_device("u1", "ah/u1/s/x/y"), None);
        assert_eq!(presence_device("u1", "ah/u1/s/"), None);
    }

    #[test]
    fn broker_user_rejects_wildcards() {
        assert!(is_valid_broker_user("askhuman01"));
        for bad in ["", "+", "#", "+/#", "a/b", "a b", "名字"] {
            assert!(!is_valid_broker_user(bad), "{bad}");
        }
    }

    #[test]
    fn pair_code_round_trip() {
        let code = PairCode {
            dm: false,
            dh: vec![],
            dp: 0,
            df: None,
            v: PROTO,
            h: "broker.example".into(),
            p: 8883,
            w: 8084,
            u: "user1".into(),
            pw: "pw".into(),
            r: "https://relay.example".into(),
            m: "m".repeat(26),
            mn: "Home Mac".into(),
            t: "t".repeat(26),
            ts: super::super::crypto::b64u(&[1u8; 32]),
            ek: super::super::crypto::b64u(&[2u8; 32]),
            x: 1_800_000_000,
        };
        let broker = serde_json::to_value(&code).unwrap();
        for key in ["dm", "dh", "dp", "df"] {
            assert!(broker.get(key).is_none());
        }
        let mut direct = PairCode {
            dm: true,
            dh: vec!["192.0.2.1".into()],
            dp: 48791,
            df: Some("mac.example".into()),
            u: DIRECT_USER.into(),
            h: String::new(),
            pw: String::new(),
            p: 0,
            w: 0,
            ..code.clone()
        };
        assert_eq!(PairCode::decode(&direct.encode()), Some(direct.clone()));
        direct.df = Some(String::new());
        assert!(serde_json::to_value(&direct).unwrap().get("df").is_none());
        let text = code.encode();
        assert!(text.starts_with("ahpair1."));
        assert_eq!(PairCode::decode(&text), Some(code.clone()));
        assert_eq!(PairCode::decode(&format!("  {text}\n")), Some(code));
        assert_eq!(PairCode::decode("ahpair1.@@@"), None);
        assert_eq!(PairCode::decode("other"), None);
    }

    #[test]
    fn optional_fields_are_omitted_on_the_wire() {
        let ack = AnswerAck {
            client_msg_id: "c".into(),
            request_id: "r".into(),
            status: "accepted".into(),
            reason: None,
        };
        assert_eq!(
            ack.to_value(),
            serde_json::json!({"clientMsgId": "c", "requestId": "r", "status": "accepted"})
        );
        assert_eq!(AnswerAck::TYPE, "answer.ack");
    }

    /// A phone that merges lean watch frames says so in its hello; one that does not leaves the
    /// field out, and a Mac that does not know it reads the hello as before.
    #[test]
    fn the_lean_watch_bit_of_a_hello_is_additive_in_both_directions() {
        let hello = |lean_watch: bool| Hello {
            platform: None,
            bg_mqtt_push: false,
            defer_sync: false,
            displayed_request_ids: Vec::new(),
            displayed_overflow: false,
            foreground: None,
            device_kind: None,
            receive_paused: false,
            mac_request_deflate: false,
            mac_full_view: false,
            held_request_ids: Vec::new(),
            traffic_usage: false,
            traffic_sync: false,
            nonce: "n".into(),
            proto: PROTO,
            app_ver: "1".into(),
            device_name: "phone".into(),
            device_icon: None,
            lifecycle_results: true,
            lean_watch,
            lean_agents: false,
            compression: false,
            binary: false,
            inline_snapshot: false,
            inline_assets: false,
            message_refs: false,
            agent_refs: false,
            session_marks: false,
        };
        assert!(serde_json::to_value(hello(false))
            .unwrap()
            .get("leanWatch")
            .is_none());
        assert_eq!(
            serde_json::to_value(hello(true)).unwrap()["leanWatch"],
            true
        );
        let old: Hello = serde_json::from_value(serde_json::json!({
            "nonce": "n", "proto": PROTO, "appVer": "1", "deviceName": "phone", "lifecycleResults": true
        }))
        .unwrap();
        assert!(!old.lean_watch);
        assert_eq!(old.foreground, None);
        assert!(serde_json::to_value(&old)
            .unwrap()
            .get("foreground")
            .is_none());
        let background = Hello {
            foreground: Some(false),
            ..old
        };
        let body = serde_json::to_value(&background).unwrap();
        assert_eq!(body["foreground"], false);
        assert_eq!(serde_json::from_value::<Hello>(body).unwrap(), background);
        let new: Hello =
            serde_json::from_value(serde_json::to_value(hello(true)).unwrap()).unwrap();
        assert!(new.lean_watch);
    }

    /// Marks are additive: a device that draws them says so in its hello and a Mac that sends them says so in its ack.
    /// Both leave the bit out when it is false, so a peer from before marks reads these messages as it always did.
    #[test]
    fn the_session_marks_bit_is_additive_in_both_directions() {
        let hello_of = |extra: serde_json::Value| -> Hello {
            let mut body = serde_json::json!({
                "nonce": "n", "proto": PROTO, "appVer": "1", "deviceName": "phone", "lifecycleResults": true
            });
            body.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            serde_json::from_value(body).unwrap()
        };
        let old = hello_of(serde_json::json!({}));
        assert!(!old.session_marks);
        assert!(serde_json::to_value(&old)
            .unwrap()
            .get("sessionMarks")
            .is_none());
        let new = hello_of(serde_json::json!({"sessionMarks": true}));
        assert!(new.session_marks);
        assert_eq!(serde_json::to_value(&new).unwrap()["sessionMarks"], true);

        let caps_of = |extra: serde_json::Value| -> Caps {
            let mut body = serde_json::json!({
                "newTask": true, "interject": true, "watch": true, "todos": true, "answerTodos": true, "away": true
            });
            body.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            serde_json::from_value(body).unwrap()
        };
        let old = caps_of(serde_json::json!({}));
        assert!(!old.session_marks);
        assert!(serde_json::to_value(&old)
            .unwrap()
            .get("sessionMarks")
            .is_none());
        let new = caps_of(serde_json::json!({"sessionMarks": true}));
        assert!(new.session_marks);
        assert_eq!(serde_json::to_value(&new).unwrap()["sessionMarks"], true);
    }

    /// What is empty is left out, so a table of marks stays small and a mark without a label has none on the wire.
    #[test]
    fn the_messages_of_session_marks_leave_out_what_is_empty() {
        let state = MarksState {
            rev: 3,
            marks: vec![MarkEntry {
                key: "claude:s1".into(),
                glyph: "F".into(),
                color: "blue".into(),
                label: String::new(),
                updated_at_ms: 1,
            }],
        };
        assert!(serde_json::to_value(&state).unwrap()["marks"][0]
            .get("label")
            .is_none());

        let take_off = SessionEdit {
            client_msg_id: "m".into(),
            agent_key: "claude:s1".into(),
            op: SessionEditOp::SetMark,
            mark: None,
            title: None,
        };
        let body = serde_json::to_value(&take_off).unwrap();
        assert_eq!(body["op"], "setMark");
        assert!(body.get("mark").is_none() && body.get("title").is_none());

        let refused = SessionEditResult::refused(&take_off, "the title is empty");
        let body = serde_json::to_value(&refused).unwrap();
        assert_eq!(body["ok"], false);
        assert_eq!(body["error"], "the title is empty");
        assert!(body.get("mark").is_none() && body.get("title").is_none());
        let back: SessionEditResult = serde_json::from_value(body).unwrap();
        assert_eq!(back, refused);
    }

    /// The traffic reduction bits are additive (docs/specs/ios-traffic-reduction.md §4): a phone that shows the Agent
    /// list leaner and opens compressed envelopes says so in its hello, a Mac that leaves the changes out says so in
    /// its capabilities, and a peer that predates them neither sends nor needs them.
    #[test]
    fn the_traffic_reduction_bits_are_additive_in_both_directions() {
        let hello = |lean_agents: bool, compression: bool| Hello {
            platform: None,
            bg_mqtt_push: false,
            defer_sync: false,
            displayed_request_ids: Vec::new(),
            displayed_overflow: false,
            foreground: None,
            device_kind: None,
            receive_paused: false,
            mac_request_deflate: false,
            mac_full_view: false,
            held_request_ids: Vec::new(),
            traffic_usage: false,
            traffic_sync: false,
            nonce: "n".into(),
            proto: PROTO,
            app_ver: "1".into(),
            device_name: "phone".into(),
            device_icon: None,
            lifecycle_results: true,
            lean_watch: false,
            lean_agents,
            compression,
            binary: false,
            inline_snapshot: false,
            inline_assets: false,
            message_refs: false,
            agent_refs: false,
            session_marks: false,
        };
        let plain = serde_json::to_value(hello(false, false)).unwrap();
        assert!(plain.get("leanAgents").is_none() && plain.get("compression").is_none());
        let both = serde_json::to_value(hello(true, true)).unwrap();
        assert_eq!(both["leanAgents"], true);
        assert_eq!(both["compression"], true);
        let back: Hello = serde_json::from_value(both).unwrap();
        assert!(back.lean_agents && back.compression);
        // A hello from a phone that predates them reads as "neither".
        let old: Hello = serde_json::from_value(serde_json::json!({
            "nonce": "n", "proto": PROTO, "appVer": "1", "deviceName": "phone", "lifecycleResults": true
        }))
        .unwrap();
        assert!(!old.lean_agents && !old.compression);

        // The Mac's bit is left out when false, so the capability sets pinned by the fixtures keep their shape.
        let caps = |lean_agents: bool| Caps {
            bg_mqtt_push: false,
            push_probe: false,
            unified_push: false,
            traffic_usage: false,
            traffic_sync: false,
            live_update: false,
            new_task: true,
            task_skills: false,
            interject: true,
            watch: true,
            todos: true,
            answer_todos: true,
            away: true,
            annotations: false,
            attachment_annotations: false,
            html_annotations: false,
            session_history: false,
            history_pictures: false,
            lean_agents,
            binary: false,
            asset_preview: false,
            html_blocks: false,
            attachment_links: false,
            attachment_images: false,
            notes: false,
            batch_note_ack: false,
            inline_assets: false,
            message_refs: false,
            agent_refs: false,
            session_marks: false,
            local_transfer: false,
        };
        assert!(serde_json::to_value(caps(false))
            .unwrap()
            .get("leanAgents")
            .is_none());
        assert_eq!(
            serde_json::to_value(caps(true)).unwrap()["leanAgents"],
            true
        );
        let old: Caps = serde_json::from_value(serde_json::json!({
            "newTask": true, "interject": true, "watch": true
        }))
        .unwrap();
        assert!(!old.lean_agents);
    }

    /// Only the list streams and the table of marks are compressed (docs/specs/ios-traffic-reduction.md T5): never the
    /// text of a question, a request or the history, which may carry attacker-chosen text beside a secret. The marks
    /// are chosen by a person and no Agent can set one, and the table holds no secret.
    #[test]
    fn only_the_list_streams_are_compressible() {
        let mut compressible: Vec<&str> = ALL_TYPES
            .iter()
            .copied()
            .filter(|ty| is_compressible(ty))
            .collect();
        compressible.sort_unstable();
        let mut expected = [
            t::INBOX_SNAPSHOT,
            t::AGENTS_SNAPSHOT,
            t::AGENTS_DELTA,
            t::MARKS_STATE,
        ];
        expected.sort_unstable();
        assert_eq!(compressible, expected);
    }

    #[test]
    fn non_blocking_note_fields_preserve_legacy_wire_shapes() {
        let mut caps: Caps = serde_json::from_value(serde_json::json!({
            "newTask": true, "interject": true, "watch": true
        }))
        .unwrap();
        assert!(!caps.notes);
        assert!(serde_json::to_value(&caps).unwrap().get("notes").is_none());
        caps.notes = true;
        assert_eq!(serde_json::to_value(&caps).unwrap()["notes"], true);

        let legacy = serde_json::json!({
            "isMarkdown": true, "message": {"text": "The report", "files": []},
            "questions": [{"text": "", "options": [{"text": "Received", "recommended": false}]}],
            "selectOnly": true, "single": true,
        });
        let mut ask: AskView = serde_json::from_value(legacy.clone()).unwrap();
        assert!(!ask.r#async);
        assert_eq!(ask.reply_mode, None);
        assert_eq!(serde_json::to_value(&ask).unwrap(), legacy);
        ask.r#async = true;
        for (mode, expected) in [
            (crate::models::ReplyMode::Interject, "interject"),
            (crate::models::ReplyMode::Wake, "wake"),
            (crate::models::ReplyMode::Off, "off"),
        ] {
            ask.reply_mode = Some(mode);
            let body = serde_json::to_value(&ask).unwrap();
            assert_eq!(body["async"], true);
            assert_eq!(body["replyMode"], expected);
            assert_eq!(serde_json::from_value::<AskView>(body).unwrap(), ask);
        }

        // The report mark is additive: absent on a note, true on an away report, and read back as sent.
        assert!(!ask.away_report);
        assert!(serde_json::to_value(&ask)
            .unwrap()
            .get("awayReport")
            .is_none());
        ask.away_report = true;
        let body = serde_json::to_value(&ask).unwrap();
        assert_eq!(body["awayReport"], true);
        assert_eq!(serde_json::from_value::<AskView>(body).unwrap(), ask);

        let legacy = serde_json::json!({
            "clientMsgId": "c", "requestId": "r", "action": "send", "answers": [],
        });
        let mut submit: AnswerSubmit = serde_json::from_value(legacy.clone()).unwrap();
        assert!(!submit.wake);
        assert_eq!(submit.to_value(), legacy);
        submit.wake = true;
        assert_eq!(submit.to_value()["wake"], true);
        assert!(
            serde_json::from_value::<AnswerSubmit>(submit.to_value())
                .unwrap()
                .wake
        );
    }

    /// Notes on the message are additive (docs/specs/message-annotations.md E1): absent from
    /// older peers, never sent when there is nothing to say, and read as "no" when missing.
    #[test]
    fn the_notes_fields_are_additive_in_both_directions() {
        let caps = |annotations: bool| Caps {
            bg_mqtt_push: false,
            push_probe: false,
            unified_push: false,
            traffic_usage: false,
            traffic_sync: false,
            live_update: false,
            new_task: true,
            task_skills: false,
            interject: true,
            watch: true,
            todos: true,
            answer_todos: true,
            away: true,
            annotations,
            attachment_annotations: false,
            html_annotations: false,
            session_history: false,
            history_pictures: false,
            lean_agents: false,
            binary: false,
            asset_preview: false,
            html_blocks: false,
            attachment_links: false,
            attachment_images: false,
            notes: false,
            batch_note_ack: false,
            inline_assets: false,
            message_refs: false,
            agent_refs: false,
            session_marks: false,
            local_transfer: false,
        };
        assert!(serde_json::to_value(caps(false))
            .unwrap()
            .get("annotations")
            .is_none());
        assert_eq!(
            serde_json::to_value(caps(true)).unwrap()["annotations"],
            true
        );
        let old: Caps = serde_json::from_value(serde_json::json!({
            "newTask": true, "interject": true, "watch": true
        }))
        .unwrap();
        assert!(!old.annotations);

        let submit = |annotations: Vec<crate::annotations::UserAnnotation>| AnswerSubmit {
            client_msg_id: "c".into(),
            request_id: "r".into(),
            action: "send".into(),
            answers: Vec::new(),
            todo_ids: Vec::new(),
            directive: None,
            annotations,
            attachment_annotations: Vec::new(),
            wake: false,
        };
        assert!(submit(Vec::new()).to_value().get("annotations").is_none());
        let with = submit(vec![crate::annotations::UserAnnotation {
            quote: "passage".into(),
            note: "why?".into(),
        }]);
        assert_eq!(
            with.to_value()["annotations"],
            serde_json::json!([{"quote": "passage", "note": "why?"}])
        );
        let back: AnswerSubmit = serde_json::from_value(with.to_value()).unwrap();
        assert_eq!(back, with);
        let legacy: AnswerSubmit = serde_json::from_value(serde_json::json!({
            "clientMsgId": "c", "requestId": "r", "action": "send"
        }))
        .unwrap();
        assert!(legacy.annotations.is_empty());
    }

    #[test]
    fn the_session_title_is_optional_in_both_directions() {
        let plain = |session: Option<&str>| PushPlain {
            eid: None,
            requires_reply: false,
            k: "ask".into(),
            rid: Some("r".into()),
            mac: "Home".into(),
            agent: "Claude Code".into(),
            project: "relay".into(),
            session: session.map(str::to_string),
            text: "Pick one".into(),
            ts: 1,
        };
        // Absent when there is none: a phone or Mac that predates the field sees what it always saw.
        let without = serde_json::to_value(plain(None)).unwrap();
        assert!(without.get("session").is_none(), "{without}");
        let with = serde_json::to_value(plain(Some("Fix the flaky test"))).unwrap();
        assert_eq!(with["session"], "Fix the flaky test");

        // And a message from a peer that predates it still reads.
        let old: PushPlain = serde_json::from_value(serde_json::json!({
            "k": "ask", "mac": "Home", "agent": "A", "project": "p", "text": "t", "ts": 1
        }))
        .unwrap();
        assert_eq!(old.session, None);
        let old: RequestSummary = serde_json::from_value(serde_json::json!({
            "id": "r", "kind": "ask", "project": {"key": "k", "name": "p"},
            "agent": {"kind": "claude", "label": "Claude Code"}, "createdAt": 1, "preview": "t",
            "contentHash": "h", "size": 1
        }))
        .unwrap();
        assert_eq!(old.session_title, None);
        let summary = serde_json::to_value(RequestSummary {
            session_title: Some("Fix it".into()),
            ..old.clone()
        })
        .unwrap();
        assert_eq!(summary["sessionTitle"], "Fix it");
        // The escalation flag is omitted when false and read as false when absent.
        assert!(summary.get("escalated").is_none(), "{summary}");
        assert!(!old.escalated);
        let flagged = serde_json::to_value(RequestSummary {
            escalated: true,
            ..old
        })
        .unwrap();
        assert_eq!(flagged["escalated"], true);
    }

    #[test]
    fn request_session_info_is_additive_and_round_trips() {
        let legacy: RequestView = serde_json::from_value(serde_json::json!({
            "id": "r1",
            "kind": "ask",
            "createdAt": 1,
            "agent": {"kind": "codex", "label": "Codex"},
            "project": {"key": "k", "name": "p"},
            "source": "Codex",
            "contentHash": "h"
        }))
        .unwrap();
        assert_eq!(legacy.session_info, None);
        assert!(serde_json::to_value(&legacy)
            .unwrap()
            .get("sessionInfo")
            .is_none());

        let with_info = RequestView {
            session_info: Some(RequestSessionInfo {
                model: Some("GPT-5.4".into()),
                reasoning: Some("high".into()),
                speed: Some(crate::agents::model_catalog::TaskSpeed::Fast),
                max_mode: Some(true),
                context: Some(ContextUsageView {
                    used_tokens: 40_000,
                    window_tokens: 200_000,
                    remaining_percent: 80,
                    estimated: true,
                }),
                workspace: Some("/Users/w/repo".into()),
                reported_at: Some(1_700_000_000_000),
            }),
            ..legacy
        };
        let encoded = serde_json::to_value(&with_info).unwrap();
        assert_eq!(encoded["sessionInfo"]["model"], "GPT-5.4");
        assert_eq!(encoded["sessionInfo"]["maxMode"], true);
        assert_eq!(encoded["sessionInfo"]["context"]["remainingPercent"], 80);
        let decoded: RequestView = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, with_info);
    }

    /// The session history is additive (docs/specs/ios-session-history.md §5.4): the capability bit and the key of the
    /// session are left out when there is nothing to say and read as "none" when missing.
    #[test]
    fn the_session_history_additions_are_additive_in_both_directions() {
        let caps = |session_history: bool| Caps {
            bg_mqtt_push: false,
            push_probe: false,
            unified_push: false,
            traffic_usage: false,
            traffic_sync: false,
            live_update: false,
            new_task: true,
            task_skills: false,
            interject: true,
            watch: true,
            todos: true,
            answer_todos: true,
            away: true,
            annotations: false,
            attachment_annotations: false,
            html_annotations: false,
            session_history,
            history_pictures: false,
            lean_agents: false,
            binary: false,
            asset_preview: false,
            html_blocks: false,
            attachment_links: false,
            attachment_images: false,
            notes: false,
            batch_note_ack: false,
            inline_assets: false,
            message_refs: false,
            agent_refs: false,
            session_marks: false,
            local_transfer: false,
        };
        assert!(serde_json::to_value(caps(false))
            .unwrap()
            .get("sessionHistory")
            .is_none());
        assert_eq!(
            serde_json::to_value(caps(true)).unwrap()["sessionHistory"],
            true
        );
        let old: Caps = serde_json::from_value(serde_json::json!({
            "newTask": true, "interject": true, "watch": true
        }))
        .unwrap();
        assert!(!old.session_history);

        let view = |key: Option<&str>| -> serde_json::Value {
            let mut value = serde_json::json!({
                "id": "r", "kind": "ask", "createdAt": 1,
                "agent": {"kind": "claude", "label": "Claude Code"},
                "project": {"key": "k", "name": "p"},
                "source": "mcp", "contentHash": "h"
            });
            if let Some(key) = key {
                value["agentKey"] = key.into();
            }
            value
        };
        let without: RequestView = serde_json::from_value(view(None)).unwrap();
        assert_eq!(without.agent_key, None);
        assert!(serde_json::to_value(&without)
            .unwrap()
            .get("agentKey")
            .is_none());
        let with: RequestView = serde_json::from_value(view(Some("claude:s1"))).unwrap();
        assert_eq!(with.agent_key.as_deref(), Some("claude:s1"));
        assert_eq!(
            serde_json::to_value(&with).unwrap()["agentKey"],
            "claude:s1"
        );
    }

    fn exchange(index: usize, chars: usize) -> SessionExchange {
        SessionExchange {
            id: format!("x{index}"),
            at: 1_000 - index as i64,
            asked_at: None,
            channel: "popup".into(),
            markdown: true,
            message: "m".repeat(chars),
            attachments: 0,
            pictures: Vec::new(),
            qs: vec![SessionQuestion {
                text: "q".repeat(chars / 10),
                selected: vec!["s".repeat(chars / 10)],
                input: Some("i".repeat(chars / 10)),
                images: 0,
                files: 0,
                pictures: Vec::new(),
            }],
            notes: 0,
            attachment_annotations: Vec::new(),
            r#async: false,
            away_report: false,
            note_reply: None,
            inline_assets: Vec::new(),
            refs: Vec::new(),
        }
    }

    fn items_len(page: &SessionHistory) -> usize {
        serde_json::to_vec(&page.items).unwrap().len()
    }

    #[test]
    fn a_session_history_page_drops_its_oldest_exchanges_until_it_fits() {
        let mut page = SessionHistory {
            req_id: "h".into(),
            agent_key: "claude:s".into(),
            items: (0..SESSION_HISTORY_PAGE_MAX)
                .map(|index| exchange(index, 40_000))
                .collect(),
            more: false,
            title_history: Vec::new(),
        };
        assert!(items_len(&page) > SESSION_HISTORY_BYTES);
        let mut rounds = 0;
        while items_len(&page) > SESSION_HISTORY_BYTES && page.shrink() {
            rounds += 1;
            assert!(rounds < 64, "shrink does not converge");
        }
        assert!(items_len(&page) <= SESSION_HISTORY_BYTES);
        assert!(page.more, "dropped exchanges leave more to ask for");
        // The newest ones stay (the page is newest first), so the phone's cursor lands on the oldest kept one.
        assert_eq!(page.items[0].id, "x0");
        let last = page.items.len() - 1;
        assert_eq!(page.items[last].id, format!("x{last}"));
    }

    #[test]
    fn a_single_huge_exchange_is_cut_down_and_then_nothing_is_left_to_cut() {
        let mut page = SessionHistory {
            req_id: "h".into(),
            agent_key: "claude:s".into(),
            items: vec![exchange(0, 2_000_000)],
            more: false,
            title_history: Vec::new(),
        };
        let mut rounds = 0;
        while items_len(&page) > SESSION_HISTORY_BYTES {
            assert!(
                page.shrink(),
                "an exchange that is still too large can be cut"
            );
            rounds += 1;
            assert!(rounds < 64, "shrink does not converge");
        }
        assert!(
            !page.more,
            "cutting the text of an exchange does not hide others"
        );
        assert!(page.items[0].message.ends_with('…'));
        while page.shrink() {}
        assert!(!page.shrink());
        assert!(page.items[0].message.chars().count() <= 33);
        // Nothing to cut in an empty page.
        assert!(!SessionHistory::empty("h", "claude:s").shrink());
    }

    #[test]
    fn the_session_history_messages_are_registered_and_keep_their_optional_fields_out() {
        assert_eq!(SessionHistoryGet::TYPE, "history.session.get");
        assert_eq!(SessionHistory::TYPE, "history.session");
        let get = SessionHistoryGet {
            req_id: "h1".into(),
            agent_key: "claude:s1".into(),
            before_ms: 5,
            before_id: None,
            limit: 8,
            pictures: false,
            inline_assets: false,
            refs: false,
            agent_refs: false,
        };
        assert_eq!(
            get.to_value(),
            serde_json::json!({"reqId": "h1", "agentKey": "claude:s1", "beforeMs": 5, "limit": 8})
        );
        let bare = SessionExchange {
            id: "r".into(),
            at: 1,
            asked_at: None,
            channel: "away".into(),
            markdown: false,
            message: String::new(),
            attachments: 0,
            pictures: Vec::new(),
            qs: vec![SessionQuestion {
                text: "ok?".into(),
                selected: Vec::new(),
                input: None,
                images: 0,
                files: 0,
                pictures: Vec::new(),
            }],
            notes: 0,
            attachment_annotations: Vec::new(),
            r#async: false,
            away_report: false,
            note_reply: None,
            inline_assets: Vec::new(),
            refs: Vec::new(),
        };
        assert_eq!(
            serde_json::to_value(&bare).unwrap(),
            serde_json::json!({"id": "r", "at": 1, "channel": "away", "message": "", "qs": [{"text": "ok?"}]})
        );
    }

    /// The note fields of an exchange are additive (docs/specs/agent-notes.md N3): absent for every ordinary
    /// exchange, read as "not a note" when missing, and the reply travels as words and counts.
    #[test]
    fn a_note_exchange_carries_its_reply_as_words_and_counts() {
        let mut note = exchange(1, 3);
        note.r#async = true;
        let received = serde_json::to_value(&note).unwrap();
        assert_eq!(received["async"], true);
        assert!(received.get("noteReply").is_none());

        note.note_reply = Some(SessionNoteReply {
            delivery: crate::history::NoteDelivery::Wake,
            text: "retry too".into(),
            attachments: 2,
            notes: 0,
        });
        let body = serde_json::to_value(&note).unwrap();
        assert_eq!(
            body["noteReply"],
            serde_json::json!({"delivery": "wake", "text": "retry too", "attachments": 2})
        );
        assert_eq!(
            serde_json::from_value::<SessionExchange>(body).unwrap(),
            note
        );

        let ordinary = serde_json::to_value(exchange(2, 3)).unwrap();
        assert!(ordinary.get("async").is_none() && ordinary.get("noteReply").is_none());
        let read: SessionExchange = serde_json::from_value(ordinary).unwrap();
        assert!(!read.r#async && read.note_reply.is_none());
    }

    fn picture(name: &str, thumb: bool) -> AssetRef {
        AssetRef {
            asset_id: format!("id-{name}"),
            name: name.into(),
            size: 10,
            mime: "image/png".into(),
            is_image: true,
            thumb: thumb.then(|| "AAAA".into()),
            too_large: false,
            gone: false,
            preview: false,
            project_file_links: false,
            sha256: None,
        }
    }

    /// A past exchange with one picture on the message and one on the answer of its question.
    fn exchange_with_pictures(index: usize, thumbs: bool) -> SessionExchange {
        let mut exchange = exchange(index, 40);
        exchange.pictures = vec![picture(&format!("m{index}.png"), thumbs)];
        exchange.qs[0].pictures = vec![picture(&format!("q{index}.png"), thumbs)];
        exchange
    }

    fn thumbs_of(exchange: &SessionExchange) -> usize {
        exchange
            .pictures
            .iter()
            .chain(exchange.qs.iter().flat_map(|q| q.pictures.iter()))
            .filter(|picture| picture.thumb.is_some())
            .count()
    }

    /// The pictures of the history are additive (docs/specs/ios-history-pictures.md §5): every new field is left
    /// out when there is nothing to say and read as "none" when missing.
    #[test]
    fn the_picture_additions_are_additive_in_both_directions() {
        let caps = |history_pictures: bool| Caps {
            bg_mqtt_push: false,
            push_probe: false,
            unified_push: false,
            traffic_usage: false,
            traffic_sync: false,
            live_update: false,
            new_task: true,
            task_skills: false,
            interject: true,
            watch: true,
            todos: true,
            answer_todos: true,
            away: true,
            annotations: false,
            attachment_annotations: false,
            html_annotations: false,
            session_history: true,
            history_pictures,
            lean_agents: false,
            binary: false,
            asset_preview: false,
            html_blocks: false,
            attachment_links: false,
            attachment_images: false,
            notes: false,
            batch_note_ack: false,
            inline_assets: false,
            message_refs: false,
            agent_refs: false,
            session_marks: false,
            local_transfer: false,
        };
        assert!(serde_json::to_value(caps(false))
            .unwrap()
            .get("historyPictures")
            .is_none());
        assert_eq!(
            serde_json::to_value(caps(true)).unwrap()["historyPictures"],
            true
        );
        let old: Caps = serde_json::from_value(serde_json::json!({
            "newTask": true, "interject": true, "watch": true, "sessionHistory": true
        }))
        .unwrap();
        assert!(!old.history_pictures);

        // The page request only says so when it wants pictures.
        let get = |pictures: bool| SessionHistoryGet {
            req_id: "h".into(),
            agent_key: "claude:s".into(),
            before_ms: 5,
            before_id: None,
            limit: 8,
            pictures,
            inline_assets: false,
            refs: false,
            agent_refs: false,
        };
        assert!(get(false).to_value().get("pictures").is_none());
        assert_eq!(get(true).to_value()["pictures"], true);
        let legacy: SessionHistoryGet = serde_json::from_value(serde_json::json!({
            "reqId": "h", "agentKey": "claude:s", "beforeMs": 5, "limit": 8
        }))
        .unwrap();
        assert!(!legacy.pictures);

        // A picture is an `AssetRef`; `gone` is the only new field of it.
        let mut shown = picture("a.png", false);
        assert!(serde_json::to_value(&shown).unwrap().get("gone").is_none());
        shown.gone = true;
        assert_eq!(serde_json::to_value(&shown).unwrap()["gone"], true);
        let old: AssetRef = serde_json::from_value(serde_json::json!({
            "assetId": "a", "name": "n", "size": 1, "mime": "image/png", "isImage": true
        }))
        .unwrap();
        assert!(!old.gone);

        // An exchange without pictures looks the way it always did, and an old one still reads.
        let plain = exchange(0, 10);
        let value = serde_json::to_value(&plain).unwrap();
        assert!(value.get("pictures").is_none(), "{value}");
        assert!(value["qs"][0].get("pictures").is_none(), "{value}");
        let with = exchange_with_pictures(0, true);
        let value = serde_json::to_value(&with).unwrap();
        assert_eq!(value["pictures"][0]["name"], "m0.png");
        assert_eq!(value["qs"][0]["pictures"][0]["name"], "q0.png");
        let back: SessionExchange = serde_json::from_value(value).unwrap();
        assert_eq!(back, with);
        let old: SessionExchange = serde_json::from_value(serde_json::json!({
            "id": "r", "at": 1, "channel": "popup", "message": "", "qs": [{"text": "ok?"}]
        }))
        .unwrap();
        assert!(old.pictures.is_empty() && old.qs[0].pictures.is_empty());
    }

    /// The preview additions are additive (docs/specs/ios-attachment-traffic.md §5.4): each new field is left out when
    /// there is nothing to say and read as "none" when missing, so a peer that predates them neither sends nor needs
    /// them.
    #[test]
    fn the_preview_additions_are_additive_in_both_directions() {
        // The picture a file offers: nothing new in the JSON of one that has neither a preview nor a hash.
        let plain = picture("a.png", false);
        let value = serde_json::to_value(&plain).unwrap();
        assert!(
            value.get("preview").is_none() && value.get("sha256").is_none(),
            "{value}"
        );
        let hash = "ab".repeat(32);
        let rich = AssetRef {
            preview: true,
            sha256: Some(hash.clone()),
            ..plain
        };
        let value = serde_json::to_value(&rich).unwrap();
        assert_eq!(value["preview"], true);
        assert_eq!(value["sha256"], hash);
        assert_eq!(serde_json::from_value::<AssetRef>(value).unwrap(), rich);
        let old: AssetRef = serde_json::from_value(serde_json::json!({
            "assetId": "a", "name": "n", "size": 1, "mime": "image/png", "isImage": true
        }))
        .unwrap();
        assert!(!old.preview && old.sha256.is_none());

        // The request for the file and the chunks of the answer name a variant only when the phone did.
        let get = AssetGet {
            asset_id: "a".into(),
            from: 0,
            count: 1,
            variant: None,
        };
        assert!(get.to_value().get("variant").is_none());
        let named = AssetGet {
            variant: Some("preview".into()),
            ..get.clone()
        };
        assert_eq!(named.to_value()["variant"], "preview");
        let old: AssetGet = serde_json::from_value(serde_json::json!({
            "assetId": "a", "from": 0, "count": 1
        }))
        .unwrap();
        assert_eq!(old, get);
        let chunk = AssetChunk {
            asset_id: "a".into(),
            index: 0,
            total: 1,
            size: 1,
            sha256: None,
            variant: None,
            data: String::new(),
        };
        assert!(chunk.to_value().get("variant").is_none());
        let named = AssetChunk {
            variant: Some("original".into()),
            ..chunk.clone()
        };
        assert_eq!(named.to_value()["variant"], "original");
        let old: AssetChunk = serde_json::from_value(serde_json::json!({
            "assetId": "a", "index": 0, "total": 1, "size": 1, "data": ""
        }))
        .unwrap();
        assert_eq!(old, chunk);

        // The Mac's capability bit.
        let caps = |asset_preview: bool| Caps {
            bg_mqtt_push: false,
            push_probe: false,
            unified_push: false,
            traffic_usage: false,
            traffic_sync: false,
            live_update: false,
            new_task: true,
            task_skills: false,
            interject: true,
            watch: true,
            todos: true,
            answer_todos: true,
            away: true,
            annotations: false,
            attachment_annotations: false,
            html_annotations: false,
            session_history: false,
            history_pictures: false,
            lean_agents: false,
            binary: false,
            asset_preview,
            html_blocks: false,
            attachment_links: false,
            attachment_images: false,
            notes: false,
            batch_note_ack: false,
            inline_assets: false,
            message_refs: false,
            agent_refs: false,
            session_marks: false,
            local_transfer: false,
        };
        assert!(serde_json::to_value(caps(false))
            .unwrap()
            .get("assetPreview")
            .is_none());
        assert_eq!(
            serde_json::to_value(caps(true)).unwrap()["assetPreview"],
            true
        );
        let old: Caps = serde_json::from_value(serde_json::json!({
            "newTask": true, "interject": true, "watch": true
        }))
        .unwrap();
        assert!(!old.asset_preview);
    }

    #[test]
    fn the_exchange_messages_are_registered_and_an_empty_answer_has_no_item() {
        assert_eq!(HistoryExchangeGet::TYPE, "history.exchange.get");
        assert_eq!(HistoryExchange::TYPE, "history.exchange");
        assert!(ALL_TYPES.contains(&"history.exchange.get"));
        assert!(ALL_TYPES.contains(&"history.exchange"));
        let get = HistoryExchangeGet {
            req_id: "x1".into(),
            id: "request".into(),
            inline_assets: false,
            refs: false,
            agent_refs: false,
        };
        assert_eq!(
            get.to_value(),
            serde_json::json!({"reqId": "x1", "id": "request"})
        );
        let empty = HistoryExchange::empty("x1", "request");
        assert_eq!(
            empty.to_value(),
            serde_json::json!({"reqId": "x1", "id": "request"})
        );
        let found = HistoryExchange {
            item: Some(exchange_with_pictures(0, true)),
            ..empty
        };
        let back: HistoryExchange = serde_json::from_value(found.to_value()).unwrap();
        assert_eq!(back, found);
    }

    #[test]
    fn a_page_takes_the_thumbnails_off_its_oldest_exchanges_before_it_gives_up_any() {
        let mut page = SessionHistory {
            req_id: "h".into(),
            agent_key: "claude:s".into(),
            items: (0..3)
                .map(|index| exchange_with_pictures(index, true))
                .collect(),
            more: false,
            title_history: Vec::new(),
        };
        // One call strips one exchange, the oldest (the last) first; nothing is dropped meanwhile.
        for (round, oldest_first) in [2usize, 1, 0].into_iter().enumerate() {
            assert!(page.shrink(), "round {round}");
            assert_eq!(page.items.len(), 3, "round {round}");
            assert!(!page.more, "round {round}");
            assert_eq!(thumbs_of(&page.items[oldest_first]), 0, "round {round}");
            for newer in page.items.iter().take(oldest_first) {
                assert_eq!(thumbs_of(newer), 2, "round {round}");
            }
        }
        // The pictures stayed, only the thumbnails went.
        assert!(page
            .items
            .iter()
            .all(|item| item.pictures.len() == 1 && item.qs[0].pictures.len() == 1));
        // Nothing left to strip: the page now gives up its older half, as it always did.
        assert!(page.shrink());
        assert_eq!(page.items.len(), 2);
        assert!(page.more);
    }

    #[test]
    fn a_single_exchange_loses_its_thumbnails_and_then_half_of_its_text() {
        let mut item = exchange_with_pictures(0, true);
        item.message = "m".repeat(2_000);
        let mut answer = HistoryExchange {
            req_id: "x".into(),
            id: "x0".into(),
            item: Some(item),
        };
        assert!(answer.shrink());
        let kept = answer.item.as_ref().unwrap();
        assert_eq!(thumbs_of(kept), 0);
        assert_eq!(kept.message.chars().count(), 2_000);
        assert!(answer.shrink());
        assert!(answer.item.as_ref().unwrap().message.ends_with('…'));
        while answer.shrink() {}
        assert!(!answer.shrink());
        assert!(!HistoryExchange::empty("x", "y").shrink());
    }

    #[test]
    fn agent_refs_capabilities_and_ref_view_are_additive_in_both_directions() {
        let old_hello: Hello = serde_json::from_value(serde_json::json!({
            "nonce": "n", "proto": PROTO, "appVer": "1", "deviceName": "phone", "lifecycleResults": true
        }))
        .unwrap();
        assert!(!old_hello.agent_refs);
        assert!(serde_json::to_value(&old_hello)
            .unwrap()
            .get("agentRefs")
            .is_none());
        let new_hello = Hello {
            agent_refs: true,
            ..old_hello
        };
        let encoded_hello = serde_json::to_value(&new_hello).unwrap();
        assert_eq!(encoded_hello["agentRefs"], true);
        assert_eq!(
            serde_json::from_value::<Hello>(encoded_hello).unwrap(),
            new_hello
        );

        let old_caps: Caps = serde_json::from_value(serde_json::json!({
            "newTask": true, "interject": true, "watch": true
        }))
        .unwrap();
        assert!(!old_caps.agent_refs);
        assert!(serde_json::to_value(&old_caps)
            .unwrap()
            .get("agentRefs")
            .is_none());
        let new_caps = Caps {
            agent_refs: true,
            ..old_caps
        };
        let encoded_caps = serde_json::to_value(&new_caps).unwrap();
        assert_eq!(encoded_caps["agentRefs"], true);
        assert_eq!(
            serde_json::from_value::<Caps>(encoded_caps).unwrap(),
            new_caps
        );

        // Todo RefView omits every agent-only field on the wire.
        let todo = RefView::todo("t1", "pending", Some("p1".into()));
        let todo_json = serde_json::to_value(&todo).unwrap();
        assert_eq!(
            todo_json,
            serde_json::json!({"kind": "todo", "id": "t1", "state": "pending", "project": "p1"})
        );
        assert_eq!(serde_json::from_value::<RefView>(todo_json).unwrap(), todo);

        // Agent RefView round-trips additive fields and omits `ambiguous` when false.
        let agent = RefView {
            kind: "agent".into(),
            id: "codex:0195a1b2-3c4d-7e8f".into(),
            state: "working".into(),
            project: None,
            resolved_id: Some("codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b".into()),
            agent_kind: Some("codex".into()),
            title: Some("Fix login test".into()),
            ambiguous: false,
        };
        let agent_json = serde_json::to_value(&agent).unwrap();
        assert_eq!(
            agent_json,
            serde_json::json!({
                "kind": "agent",
                "id": "codex:0195a1b2-3c4d-7e8f",
                "state": "working",
                "resolvedId": "codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
                "agentKind": "codex",
                "title": "Fix login test"
            })
        );
        assert_eq!(
            serde_json::from_value::<RefView>(agent_json).unwrap(),
            agent
        );

        let ambiguous = RefView {
            kind: "agent".into(),
            id: "claude:abcd".into(),
            state: "gone".into(),
            project: None,
            resolved_id: None,
            agent_kind: Some("claude".into()),
            title: None,
            ambiguous: true,
        };
        let amb_json = serde_json::to_value(&ambiguous).unwrap();
        assert_eq!(
            amb_json,
            serde_json::json!({
                "kind": "agent",
                "id": "claude:abcd",
                "state": "gone",
                "agentKind": "claude",
                "ambiguous": true
            })
        );
        assert_eq!(
            serde_json::from_value::<RefView>(amb_json).unwrap(),
            ambiguous
        );
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrafficSync {
    pub records: Vec<super::traffic::TrafficRecord>,
    /// The sender asks the receiver to answer with its own records now, instead of at its next update slot
    /// (docs/specs/ios-traffic.md). Only a phone sets it, and a reply never carries it. A peer from before this
    /// field ignores it and answers on its own schedule.
    #[serde(default, skip_serializing_if = "is_false")]
    pub want: bool,
}
msg!(TrafficSync, "traffic.usage");
