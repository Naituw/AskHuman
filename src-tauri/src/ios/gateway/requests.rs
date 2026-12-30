//! Questions and confirmations on their way to the phones: delivery (MQTT while the app is in
//! the foreground; otherwise the question waits in the phone's inbox and a push follows once the
//! Mac has been idle long enough, see `docs/specs/ios-alert-timing.md`), answers coming back, and
//! the resolved/expired bookkeeping (plan §4.4–§4.6).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use serde_json::json;
use sha2::{Digest, Sha256};

use super::{notifications::Route, Actor, TodoPick};
use crate::daemon::away::{Directive, DirectiveKind, Scope};
use crate::history::{NoteReply, WinnerDevice};
use crate::ios::crypto;
use crate::ios::envelope;
use crate::ios::store::{JournalEntry, JournalLookup, JournalResult};
use crate::ios::views;
use crate::ios::views::AssetSource;
use crate::ios::wire::Msg;
use crate::ios::wire::{
    self, t, AnswerAck, AnswerSubmit, ConfirmAck, ConfirmDecide, PushPlain, RelayPush,
    RequestSummary, RequestView, INLINE_REQUEST_BYTES, MAX_PLAIN_BYTES, PUSH_FALLBACK_SECS,
    PUSH_PREVIEW_MAX_CHARS, PUSH_SESSION_MAX_CHARS,
};
use crate::models::{
    AskRequest, ChannelAction, ChannelResult, ImageAttachment, QuestionAnswer, ReplyMode,
};
use crate::preview_line::preview_line;
use base64::Engine;

/// How long a request may stay undeliverable (broker down, no push) before the surface is
/// reported lost.
const UNREACHABLE_GRACE_MS: i64 = 5_000;
/// A confirmation that outlived its deadline by this much is expired locally even if the
/// daemon never said so.
const EXPIRY_GRACE_MS: i64 = 5_000;
const RECENT_KEEP: usize = 200;
const RECENT_MAX_AGE_MS: i64 = 3_600_000;
const MAX_ANSWER_TEXT_CHARS: usize = 64 * 1024;

// ---------------------------------------------------------------- daemon-facing types

/// The question side of a request: where answers go.
pub trait AskSink: Send + Sync + 'static {
    fn operation(&self) -> Result<Option<crate::daemon::recovery::Operation>, ()> {
        Ok(None)
    }
    /// Feedback belongs in the inbox but must not ring for the same failure again.
    fn quiet_feedback(&self) -> bool {
        false
    }
    /// Commits the decision, including any routed note reply, with the phone's receipt.
    fn try_submit_identified(
        &self,
        result: ChannelResult,
        receipt: &crate::daemon::recovery::Receipt,
        directive: Option<crate::daemon::away::Directive>,
        note_reply: Option<NoteReply>,
    ) -> bool;
    /// Channel that decided the request, once it is decided.
    fn winner(&self) -> Option<String>;
    /// The surface can no longer reach a phone; the request keeps waiting elsewhere.
    fn surface_lost(&self, reason: &str);
}

/// The confirmation side of a request.
pub trait ConfirmSink: Send + Sync + 'static {
    fn pairing_claim(&self) -> Option<&super::MacPairingRequest> {
        None
    }
    fn operation(&self) -> Result<Option<crate::daemon::recovery::Operation>, ()> {
        Ok(None)
    }
    /// Explicit development relays cannot wait for the daily idle notification policy.
    fn immediate_notification(&self) -> bool {
        false
    }
    /// `Ok(true)` decided, `Ok(false)` already decided, `Err` invalid input.
    fn decide(&self, wire_index: usize, comment: Option<String>) -> Result<bool, String>;
    fn decide_identified(
        &self,
        wire_index: usize,
        comment: Option<String>,
        _receipt: &crate::daemon::recovery::Receipt,
    ) -> Result<bool, String> {
        self.decide(wire_index, comment)
    }
    fn winner(&self) -> Option<String>;
    fn surface_lost(&self, reason: &str);
}

#[derive(Clone)]
pub enum Sink {
    Ask(Arc<dyn AskSink>),
    Confirm(Arc<dyn ConfirmSink>),
    /// Only a paired phone may receive or decide this confirmation.
    PairingApproval(Arc<dyn ConfirmSink>),
}

impl Sink {
    fn operation(&self) -> Result<Option<crate::daemon::recovery::Operation>, ()> {
        match self {
            Self::Ask(sink) => sink.operation(),
            Self::Confirm(sink) | Self::PairingApproval(sink) => sink.operation(),
        }
    }
    fn winner(&self) -> Option<String> {
        match self {
            Sink::Ask(s) => s.winner(),
            Sink::Confirm(s) | Sink::PairingApproval(s) => s.winner(),
        }
    }

    pub(super) fn surface_lost(&self, reason: &str) {
        match self {
            Sink::Ask(s) => s.surface_lost(reason),
            Sink::Confirm(s) | Sink::PairingApproval(s) => s.surface_lost(reason),
        }
    }
}

pub struct DeliverRequest {
    pub view: RequestView,
    pub sink: Sink,
    /// The original question (answers are mapped back onto it).
    pub ask: Option<Arc<AskRequest>>,
    /// Unix milliseconds after which the request is void (confirmations).
    pub deadline_ms: Option<i64>,
    /// Files the phone may download while the request is pending.
    pub assets: Vec<AssetSource>,
}

impl DeliverRequest {
    pub fn approval_phone_only(&self) -> bool {
        matches!(self.sink, Sink::PairingApproval(_))
    }
}

/// How a request ended, as far as the phones are concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    /// The iOS channel answered it, without knowing which phone did.
    Answered,
    /// The authenticated recipient that submitted the winning decision.
    AnsweredByDevice(String),
    UserCancelledBy(String),
    /// Another channel answered it (display name of that channel).
    AnsweredElsewhere(String),
    Cancelled(String),
    Abandoned {
        by: String,
        reason: &'static str,
    },
    Expired,
}

impl Resolution {
    pub(super) fn wire(&self) -> (&'static str, Option<String>) {
        match self {
            Resolution::Answered
            | Resolution::AnsweredByDevice(_)
            | Resolution::UserCancelledBy(_) => ("answered", None),
            Resolution::AnsweredElsewhere(by) => ("answeredElsewhere", Some(by.clone())),
            Resolution::Cancelled(by) | Resolution::Abandoned { by, .. } => {
                ("cancelled", Some(by.clone()))
            }
            Resolution::Expired => ("expired", None),
        }
    }
}

// ---------------------------------------------------------------- bookkeeping

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct PhoneDelivery {
    pub mqtt_sent_ms: Option<i64>,
    pub acked: bool,
    /// A relay attempt is final. An MQTT attempt can still need a fallback after restart.
    pub pushed: bool,
    #[serde(default)]
    pub alert_attempted: bool,
    #[serde(default)]
    pub alert_acked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_alert_eid: Option<String>,
    pub seen: bool,
}

pub(crate) struct Pending {
    receipt_deadline: i64,
    pub approval_phone_only: bool,
    pub mac_view_all: crate::ios::multiplex::view::DeferredMacView,
    pub mac_view_todo_only: crate::ios::multiplex::view::DeferredMacView,
    pub mac_view_agent_only: crate::ios::multiplex::view::DeferredMacView,
    pub mac_view_plain: crate::ios::multiplex::view::DeferredMacView,
    pub view: RequestView,
    pub summary: RequestSummary,
    pub sink: Sink,
    pub ask: Option<Arc<AskRequest>>,
    pub deadline_ms: Option<i64>,
    pub assets: Vec<AssetSource>,
    pub unreachable_since: Option<i64>,
    pub phones: HashMap<String, PhoneDelivery>,
}

impl Pending {
    /// Returns the lazy Mac projection matching the receiving peer's negotiated `(message_refs, agent_refs)`.
    pub(crate) fn mac_view_for(
        &self,
        message_refs: bool,
        agent_refs: bool,
    ) -> &crate::ios::multiplex::view::MacView {
        match (message_refs, agent_refs) {
            (true, true) => &self.mac_view_all,
            (true, false) => &self.mac_view_todo_only,
            (false, true) => &self.mac_view_agent_only,
            (false, false) => &self.mac_view_plain,
        }
    }
}

struct Recent {
    id: String,
    how: &'static str,
    by: Option<String>,
    /// The phone that answered, when one did.
    winner: Option<String>,
    ts: i64,
}

#[derive(Default)]
pub(crate) struct Requests {
    pub pending: Vec<Pending>,
    recent: VecDeque<Recent>,
    /// Repeats of a reply already being routed share its eventual acknowledgement.
    note_answers_inflight: HashSet<String>,
}

impl Requests {
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    pub fn find(&self, id: &str) -> Option<&Pending> {
        self.pending.iter().find(|p| p.view.id == id)
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut Pending> {
        self.pending.iter_mut().find(|p| p.view.id == id)
    }

    /// A downloadable file of any pending request.
    pub fn find_asset(&self, asset_id: &str, mac: bool) -> Option<&AssetSource> {
        self.pending
            .iter()
            .filter(|p| !mac || !p.approval_phone_only)
            .flat_map(|p| p.assets.iter())
            .find(|a| a.asset_id == asset_id)
    }

    pub fn forget_phone(&mut self, phone_id: &str) {
        for pending in &mut self.pending {
            pending.phones.remove(phone_id);
        }
    }

    fn remember(
        &mut self,
        id: &str,
        how: &'static str,
        by: Option<String>,
        winner: Option<String>,
        now: i64,
    ) {
        self.recent.push_back(Recent {
            id: id.to_string(),
            how,
            by,
            winner,
            ts: now,
        });
        while self.recent.len() > RECENT_KEEP
            || self
                .recent
                .front()
                .is_some_and(|r| now - r.ts > RECENT_MAX_AGE_MS)
        {
            self.recent.pop_front();
        }
    }

    fn recent(&self, id: &str) -> Option<&Recent> {
        self.recent.iter().find(|r| r.id == id)
    }

    pub(super) fn answer_phone(&self, id: &str) -> Option<String> {
        self.recent(id).and_then(|result| result.winner.clone())
    }
}

// ---------------------------------------------------------------- view helpers

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    // Never inside a todo-ref or agent-ref link: a half link would show as raw Markdown.
    let cut = crate::ios::message_refs::prefix_whole(text, max);
    format!("{cut}…")
}

/// The session title as a notification carries it: shorter than in the app, one line is all a
/// lock screen gives it.
fn push_session(view: &RequestView) -> Option<String> {
    view.session_title
        .as_deref()
        .map(|title| truncate_chars(title, PUSH_SESSION_MAX_CHARS))
}

/// What a notification and a list row on the phone say about a request: what it says (its message, else its
/// first question that says anything, for a confirmation its summary, else its title) as one plain line, cut
/// after `PUSH_PREVIEW_MAX_CHARS` characters. It is not the first line: see `preview_line`. The phone makes the
/// same preview of a request it holds in full (`RequestView.previewLine`), so both must follow the same rule.
pub(crate) fn preview_of(view: &RequestView) -> String {
    let line = |source: &str| preview_line(source, PUSH_PREVIEW_MAX_CHARS);
    let first_with_words = |sources: Vec<&str>| {
        sources
            .into_iter()
            .map(line)
            .find(|preview| !preview.is_empty())
            .unwrap_or_default()
    };
    match (&view.ask, &view.confirm) {
        (Some(ask), _) => {
            let mut sources = vec![ask.message.text.as_str()];
            sources.extend(ask.questions.iter().map(|q| q.text.as_str()));
            first_with_words(sources)
        }
        (None, Some(confirm)) => first_with_words(vec![
            confirm.detail.summary.as_str(),
            confirm.title.as_str(),
        ]),
        _ => String::new(),
    }
}

fn short_hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))[..16].to_string()
}

/// Keeps the first `keep` thumbnails of a view; `true` when any was dropped.
fn drop_thumbs(view: &mut RequestView, keep: usize) -> bool {
    let mut dropped = false;
    let mut kept = 0;
    if let Some(ask) = view.ask.as_mut() {
        for file in &mut ask.message.files {
            if file.thumb.is_some() {
                if kept < keep {
                    kept += 1;
                } else {
                    file.thumb = None;
                    dropped = true;
                }
            }
        }
    }
    for inline in &mut view.inline_assets {
        if let Some(asset) = inline.asset.as_mut() {
            if asset.thumb.is_some() {
                if kept < keep {
                    kept += 1;
                } else {
                    asset.thumb = None;
                    dropped = true;
                }
            }
        }
    }
    dropped
}

/// Shrinks a view until its JSON fits comfortably into one message: thumbnails go first (they
/// are only a convenience), then the long texts are halved.
fn fit_view(mut view: RequestView) -> (RequestView, Vec<u8>) {
    let budget = MAX_PLAIN_BYTES - 16 * 1024;
    for _ in 0..24 {
        let json = serde_json::to_vec(&view).expect("view serializes");
        if json.len() <= budget {
            return (view, json);
        }
        if drop_thumbs(&mut view, 6) || drop_thumbs(&mut view, 0) {
            continue;
        }
        view.truncated = true;
        let halve = |text: &mut String| {
            if text.chars().count() > 256 {
                let keep = text.chars().count() / 2;
                *text = truncate_chars(text, keep);
            }
        };
        if let Some(ask) = view.ask.as_mut() {
            halve(&mut ask.message.text);
            for q in &mut ask.questions {
                halve(&mut q.text);
            }
        }
        if let Some(confirm) = view.confirm.as_mut() {
            halve(&mut confirm.detail.body_md);
        }
        crate::ios::message_refs::prune_request_refs(&mut view);
    }
    let json = serde_json::to_vec(&view).expect("view serializes");
    (view, json)
}

/// The compact form sent inline when the full request is large; the phone fetches the rest.
fn light_view(view: &RequestView) -> RequestView {
    let mut light = view.clone();
    drop_thumbs(&mut light, 0);
    light.inline_assets.clear();
    if let Some(ask) = light.ask.as_mut() {
        ask.message.text = truncate_chars(&ask.message.text, 1_000);
        ask.questions.clear();
    }
    if let Some(confirm) = light.confirm.as_mut() {
        confirm.detail.body_md = truncate_chars(&confirm.detail.body_md, 1_000);
    }
    crate::ios::message_refs::prune_request_refs(&mut light);
    light
}

pub(super) fn summarize(view: &RequestView, size: u64) -> RequestSummary {
    RequestSummary {
        popup_kind: view.popup_kind.clone(),
        note_alert: view.note_alert,
        id: view.id.clone(),
        kind: view.kind.clone(),
        project: view.project.clone(),
        agent: view.agent.clone(),
        session_title: view.session_title.clone(),
        created_at: view.created_at,
        preview: preview_of(view),
        content_hash: view.content_hash.clone(),
        size,
        escalated: view.escalated,
    }
}

/// The directive a phone sent with its answer, checked. A directive this Mac cannot read is
/// refused rather than dropped: the user asked for something that would silently not happen.
fn directive_of(submit: &AnswerSubmit) -> Result<Option<Directive>, String> {
    let Some(wire) = &submit.directive else {
        return Ok(None);
    };
    let kind = match wire.kind.as_str() {
        "away" => DirectiveKind::Away,
        "mute" => DirectiveKind::Mute,
        _ => return Err("unknown directive".into()),
    };
    let scope = match wire.scope.as_str() {
        "global" => Scope::Global,
        "session" => Scope::Session,
        _ => return Err("unknown directive scope".into()),
    };
    Ok(Some(Directive {
        kind,
        scope,
        note: wire.note.clone(),
    }))
}

fn note_ack_batch_hash(batch: &wire::NoteAckBatch) -> String {
    let canonical = json!({ "requestIds": batch.request_ids });
    short_hash(&serde_json::to_vec(&canonical).expect("note batch serializes"))
}

pub(super) fn answer_hash(submit: &AnswerSubmit) -> String {
    let mut canonical = json!({
        "requestId": submit.request_id,
        "action": submit.action,
        "answers": submit.answers,
    });
    // Left out when empty, so the hash of an answer without todos is what it always was: a repeat
    // that crosses an upgrade of the Mac still replays instead of being called a conflict.
    if !submit.todo_ids.is_empty() {
        canonical["todoIds"] = json!(submit.todo_ids);
    }
    if let Some(directive) = &submit.directive {
        canonical["directive"] = json!(directive);
    }
    // Same rule for notes on the message: an answer without any hashes as it always did.
    if !submit.annotations.is_empty() {
        canonical["annotations"] = json!(submit.annotations);
    }
    if !submit.attachment_annotations.is_empty() {
        canonical["attachmentAnnotations"] = json!(submit.attachment_annotations);
    }
    if submit.wake {
        canonical["wake"] = json!(true);
    }
    short_hash(&serde_json::to_vec(&canonical).expect("answer serializes"))
}

/// Resolves iOS/remote wire attachment annotations (`assetId` and reply `uploadId`) onto the
/// owning Mac's `AskRequest` attachments and question reply image indices so local baking and
/// `# <path>` output work identically across Desktop, iOS, and remote Console.
fn resolve_wire_attachment_annotations(
    ask: &AskRequest,
    pending_assets: &[AssetSource],
    submit: &AnswerSubmit,
    answers: &[QuestionAnswer],
) -> Vec<crate::annotations::AttachmentAnnotationGroup> {
    use crate::annotations::{AttachmentAnnotationGroup, AttachmentAnnotationTarget};

    let resolve_target = |target: &AttachmentAnnotationTarget| -> AttachmentAnnotationTarget {
        match target {
            AttachmentAnnotationTarget::Attachment {
                index,
                path,
                asset_id,
                name,
            } => {
                if let Some(aid) = asset_id.as_deref() {
                    if let Some(asset) = pending_assets.iter().find(|a| a.asset_id == aid) {
                        let asset_path = asset.path.to_string_lossy().into_owned();
                        let matched_index = ask
                            .message
                            .files
                            .iter()
                            .position(|f| f.path == asset_path)
                            .or(*index);
                        if matched_index.is_none() {
                            return AttachmentAnnotationTarget::LinkedFile {
                                path: asset_path,
                                name: Some(asset.name.clone()),
                            };
                        }
                        return AttachmentAnnotationTarget::Attachment {
                            index: matched_index,
                            path: Some(asset_path),
                            asset_id: asset_id.clone(),
                            name: Some(asset.name.clone()),
                        };
                    }
                }
                if let Some(idx) = *index {
                    if let Some(file) = ask.message.files.get(idx) {
                        return AttachmentAnnotationTarget::Attachment {
                            index: Some(idx),
                            path: Some(file.path.clone()),
                            asset_id: asset_id.clone(),
                            name: Some(file.name.clone()),
                        };
                    }
                }
                AttachmentAnnotationTarget::Attachment {
                    index: *index,
                    path: path.clone(),
                    asset_id: asset_id.clone(),
                    name: name.clone(),
                }
            }
            AttachmentAnnotationTarget::LinkedFile { path, name } => {
                AttachmentAnnotationTarget::LinkedFile {
                    path: path.clone(),
                    name: name.clone(),
                }
            }
            AttachmentAnnotationTarget::ReplyImage {
                question_index,
                image_index,
                image_id,
                upload_id,
                filename,
            } => {
                let resolved_idx = upload_id
                    .as_deref()
                    .and_then(|uid| {
                        submit
                            .answers
                            .iter()
                            .find(|item| item.q == *question_index)
                            .and_then(|item| item.images.iter().position(|id| id == uid))
                    })
                    .or(*image_index)
                    .filter(|idx| {
                        answers
                            .get(*question_index)
                            .is_some_and(|ans| *idx < ans.images.len())
                    });
                let resolved_name = resolved_idx
                    .and_then(|idx| {
                        answers
                            .get(*question_index)
                            .and_then(|ans| ans.images.get(idx))
                            .and_then(|img| img.filename.clone())
                    })
                    .or_else(|| filename.clone());
                AttachmentAnnotationTarget::ReplyImage {
                    question_index: *question_index,
                    image_index: resolved_idx,
                    image_id: image_id.clone(),
                    upload_id: upload_id.clone(),
                    filename: resolved_name,
                }
            }
            AttachmentAnnotationTarget::InlineHtml { block_index, label } => {
                AttachmentAnnotationTarget::InlineHtml {
                    block_index: *block_index,
                    label: label.clone(),
                }
            }
        }
    };

    submit
        .attachment_annotations
        .iter()
        .map(|group| match group {
            AttachmentAnnotationGroup::Text { target, entries } => {
                AttachmentAnnotationGroup::Text {
                    target: resolve_target(target),
                    entries: entries.clone(),
                }
            }
            AttachmentAnnotationGroup::Image {
                target,
                marks,
                annotated_path,
                original_path,
                baked_width,
                baked_height,
                natural_width,
                natural_height,
            } => AttachmentAnnotationGroup::Image {
                target: resolve_target(target),
                marks: marks.clone(),
                annotated_path: annotated_path.clone(),
                original_path: original_path.clone(),
                baked_width: *baked_width,
                baked_height: *baked_height,
                natural_width: *natural_width,
                natural_height: *natural_height,
            },
            AttachmentAnnotationGroup::Html {
                target,
                viewport,
                entries,
            } => AttachmentAnnotationGroup::Html {
                target: resolve_target(target),
                viewport: *viewport,
                entries: entries.clone(),
            },
        })
        .collect()
}

/// Put the task links before any supplement on a live queue, or after the last answer otherwise.
fn merge_todo_picks(ask: &AskRequest, answers: &mut [QuestionAnswer], picks: Vec<TodoPick>) {
    if picks.is_empty() {
        return;
    }
    let Some(last) = answers.len().checked_sub(1) else {
        return;
    };
    let live_queue = ask.lists_todo_queue();
    let index = if live_queue { 0 } else { last };
    let answer = &mut answers[index];
    let (ids, mut parts): (Vec<_>, Vec<_>) =
        picks.into_iter().map(|p| (p.id, p.assignment)).unzip();
    if let Some(typed) = answer.user_input.take() {
        parts.insert(if live_queue { parts.len() } else { 0 }, typed);
    }
    answer.user_input = Some(parts.join("\n\n"));
    answer.todo_ids = ids;
}

fn decide_hash(decide: &ConfirmDecide) -> String {
    let canonical = json!({
        "requestId": decide.request_id,
        "wireIndex": decide.wire_index,
        "dismiss": decide.dismiss,
        "input": decide.input,
    });
    short_hash(&serde_json::to_vec(&canonical).expect("decision serializes"))
}

// ---------------------------------------------------------------- actor side

type AnswerStatus = (&'static str, Option<String>);

struct PreparedAnswer {
    sink: Arc<dyn AskSink>,
    result: ChannelResult,
    directive: Option<Directive>,
    route_note: bool,
}

impl Actor {
    pub(crate) fn inbox_snapshot(&self) -> wire::InboxSnapshot {
        wire::InboxSnapshot {
            resolved_outcomes: Vec::new(),
            epoch: self.epoch.clone(),
            rev: self.revs.inbox,
            items: self
                .requests
                .pending
                .iter()
                .map(|p| p.summary.clone())
                .collect(),
            inline_views: Vec::new(),
        }
    }

    /// Builds an `inbox.snapshot` carrying up to `SNAPSHOT_INLINE_MAX_COUNT` newest small full
    /// request views within the per-view and total JSON payload budgets so phones advertising
    /// `Hello::inline_snapshot` can render immediately without a `request.get` round trip.
    pub(crate) fn inbox_snapshot_with_inline(&self, phone_id: &str) -> wire::InboxSnapshot {
        let mut snapshot = self.inbox_snapshot();
        let Ok(base_bytes) = serde_json::to_vec(&snapshot) else {
            return snapshot;
        };
        let mut total_bytes = base_bytes.len();
        if total_bytes >= wire::SNAPSHOT_INLINE_TOTAL_MAX_BYTES {
            return snapshot;
        }
        let mut candidates: Vec<usize> = (0..self.requests.pending.len()).collect();
        candidates.sort_by(|&a, &b| {
            let pa = &self.requests.pending[a].summary;
            let pb = &self.requests.pending[b].summary;
            pb.created_at
                .cmp(&pa.created_at)
                .then_with(|| pa.id.cmp(&pb.id))
        });
        for idx in candidates {
            if snapshot.inline_views.len() >= wire::SNAPSHOT_INLINE_MAX_COUNT {
                break;
            }
            let view = self.view_for(
                phone_id,
                self.with_note_reply_mode(self.requests.pending[idx].view.clone()),
            );
            let Ok(view_bytes) = serde_json::to_vec(&view) else {
                continue;
            };
            if view_bytes.len() > wire::SNAPSHOT_INLINE_VIEW_MAX_BYTES {
                continue;
            }
            // Exact JSON framing overhead: first view adds `,"inlineViews":[` (16 bytes) + `]` (1 byte),
            // and each subsequent view adds `,` (1 byte).
            let framing = if snapshot.inline_views.is_empty() {
                17
            } else {
                1
            };
            let next_total = total_bytes.saturating_add(view_bytes.len() + framing);
            if next_total > wire::SNAPSHOT_INLINE_TOTAL_MAX_BYTES {
                break;
            }
            total_bytes = next_total;
            snapshot.inline_views.push(view);
        }
        snapshot
    }

    pub(super) fn is_live(&self, phone_id: &str) -> bool {
        self.rt.get(phone_id).is_some_and(|rt| {
            rt.online
                && !rt.sync_deferred
                && rt.hello_at.is_some()
                && (rt.foreground || rt.mac_receiver.as_ref().is_some_and(|m| m.synced))
        })
    }

    /// A view as `phone_id` gets it: a phone that did not say it renders `inlineAssets` gets none,
    /// one that did not say `message_refs` gets todo links flattened, and one that did not say
    /// `agent_refs` gets agent session links flattened.
    pub(super) fn view_for(&self, phone_id: &str, mut view: RequestView) -> RequestView {
        let rt = self.rt.get(phone_id);
        if !rt.is_some_and(|rt| rt.inline_assets) {
            view.inline_assets.clear();
        }
        let message_refs = rt.is_some_and(|rt| rt.message_refs);
        let agent_refs = rt.is_some_and(|rt| rt.agent_refs);
        crate::ios::message_refs::flatten_request_for(&mut view, message_refs, agent_refs);
        view
    }

    /// Mode is live presentation metadata and never enters the stored content hash.
    fn with_note_reply_mode(&self, mut view: RequestView) -> RequestView {
        if let Some(ask) = view.ask.as_mut().filter(|ask| ask.r#async) {
            ask.reply_mode = Some(
                self.host
                    .note_reply_mode(&view.id)
                    .unwrap_or(ReplyMode::Off),
            );
        }
        view
    }

    pub(super) async fn deliver(&mut self, req: DeliverRequest) {
        let now = self.now();
        if self.requests.find(&req.view.id).is_some() {
            return;
        }
        // Decided elsewhere while the view was being prepared.
        if req.sink.winner().is_some() {
            return;
        }
        let targets: Vec<String> = self
            .store
            .state
            .active_phones()
            .map(|p| p.phone_id.clone())
            .collect();
        let approval_phone_only = req.approval_phone_only();
        if targets.is_empty() && (approval_phone_only || !self.has_mac_target()) {
            req.sink.surface_lost("no paired phone");
            return;
        }

        let mut view = req.view;
        let mut original = self.with_note_reply_mode(view.clone());
        if let (Some(ask), Some(display)) = (&req.ask, &mut original.ask) {
            display.quick_reply = Some(ask.quick_reply);
        }
        // Only the Mac projection names the repository: a receiving Mac joins it with its own synced
        // todo projects, while a phone has no use for it on a request.
        original.project.repo = self.host.project_repo(&original.project.key);
        let mut todo_only_original = original.clone();
        crate::ios::message_refs::flatten_request_for(&mut todo_only_original, true, false);
        let mut agent_only_original = original.clone();
        crate::ios::message_refs::flatten_request_for(&mut agent_only_original, false, true);
        let mut plain_original = original.clone();
        crate::ios::message_refs::flatten_request(&mut plain_original);
        let mac_view_all = crate::ios::multiplex::view::MacView::defer(original);
        let mac_view_todo_only = crate::ios::multiplex::view::MacView::defer(todo_only_original);
        let mac_view_agent_only = crate::ios::multiplex::view::MacView::defer(agent_only_original);
        let mac_view_plain = crate::ios::multiplex::view::MacView::defer(plain_original);
        view.popup_kind = None;
        view.content_hash = String::new();
        let (view, json) = fit_view(view);
        let view = RequestView {
            content_hash: short_hash(&json),
            ..view
        };
        let summary = summarize(&view, json.len() as u64);
        self.revs.inbox += 1;

        let mut pending = Pending {
            receipt_deadline: now + PUSH_FALLBACK_SECS as i64 * 1000,
            approval_phone_only,
            mac_view_all,
            mac_view_todo_only,
            mac_view_agent_only,
            mac_view_plain,
            view,
            summary,
            sink: req.sink,
            ask: req.ask,
            deadline_ms: req.deadline_ms,
            assets: req.assets,
            unreachable_since: None,
            phones: HashMap::new(),
        };
        let inline = json.len() <= INLINE_REQUEST_BYTES;
        let rev = self.revs.inbox;
        let mut reached = false;
        let mut recovered = self
            .recovered_deliveries
            .remove(&pending.view.id)
            .unwrap_or_default();
        for phone_id in &targets {
            let mut delivery = recovered.remove(phone_id).unwrap_or_default();
            if self.is_live(phone_id) && self.connected {
                let request = if inline {
                    pending.view.clone()
                } else {
                    light_view(&pending.view)
                };
                let sent = self.send(
                    phone_id,
                    &wire::RequestNew {
                        rev,
                        request: self.view_for(phone_id, self.with_note_reply_mode(request)),
                        full: inline,
                    },
                );
                if sent {
                    delivery.mqtt_sent_ms = Some(now);
                    reached = true;
                }
            } else if self.can_notify(phone_id, now) {
                // Not looking at the app: the question waits in the phone's inbox, and the push
                // follows once the Mac has been idle long enough (`flush_due_notifications`).
                reached = true;
            }
            pending.phones.insert(phone_id.clone(), delivery);
        }
        // Phones that are merely offline pick the request up from the snapshot on their next
        // hello. Only a broker outage without any push path counts as a lost surface.
        if !reached && !self.connected {
            pending.unreachable_since = Some(now);
        }
        let request_id = pending.view.id.clone();
        self.requests.pending.push(pending);
        if !approval_phone_only {
            self.deliver_mac_request(&request_id);
        }
        // With the Mac already idle for long enough (or no waiting configured) the push goes
        // out right here.
        self.flush_due_notifications(now);
    }

    /// Whether the phone is looking at the app: connected, in the foreground and past its hello.
    /// Such a phone gets the question live (and its inbox snapshot), never a push.
    pub(super) fn is_looking(&self, phone_id: &str) -> bool {
        self.is_live(phone_id) && self.connected
    }

    /// Pushes every question a phone has not looked at, once the Mac has been idle for the
    /// configured time (`docs/specs/ios-alert-timing.md`): the phone is not looking, has not
    /// opened the request and has no completed or outstanding notification. A recovered
    /// MQTT attempt reuses its event id. An unknown idle time counts as long enough, so a Mac that cannot tell
    /// still notifies. Cheap while nothing waits: the system clock is read only for a waiting
    /// request.
    pub(super) fn flush_due_notifications(&mut self, now: i64) {
        let mut waiting = Vec::new();
        for pending in &self.requests.pending {
            if matches!(&pending.sink, Sink::Ask(sink) if sink.quiet_feedback()) {
                continue;
            }
            for (phone_id, delivery) in &pending.phones {
                if !delivery.seen
                    && !delivery.pushed
                    && !delivery.alert_acked
                    && !self.push_pending(phone_id, delivery.last_alert_eid.as_deref())
                    && (pending.approval_phone_only || !self.is_looking(phone_id))
                    && self.can_notify(phone_id, now)
                {
                    // A development relay without a local Dev popup and a setup check (the iOS
                    // card's test question, whose point is to prove the push) notify at once; a
                    // parallel Dev popup + relay waits for the normal Mac idle policy.
                    let immediate = pending.approval_phone_only
                        || pending.ask.as_ref().is_some_and(|ask| {
                            ask.setup_probe
                                || ask
                                    .message
                                    .development
                                    .as_ref()
                                    .is_some_and(|info| info.relay && !info.local_popup)
                        })
                        || matches!(&pending.sink, Sink::Confirm(sink) if sink.immediate_notification());
                    waiting.push((
                        phone_id.clone(),
                        pending.view.id.clone(),
                        immediate,
                        pending.receipt_deadline,
                    ));
                }
            }
        }
        if waiting.is_empty() {
            return;
        }
        let after = self.host.alert_after_secs();
        let delayed = after > 0 && self.host.mac_idle_secs().is_some_and(|idle| idle < after);
        for (phone_id, request_id, immediate, receipt_deadline) in waiting {
            // Give a reserved delivery the same bounded receipt window as foreground delivery.
            let awaiting_dispatch = now < receipt_deadline
                && self
                    .rt
                    .values()
                    .filter_map(|rt| rt.mac_receiver.as_ref())
                    .any(|m| m.active(None, now, after) && m.reserved.contains(&request_id));
            if !immediate
                && (delayed || awaiting_dispatch || self.active_mac(Some(&request_id), now, after))
            {
                continue;
            }
            let Some(view) = self.requests.find(&request_id).map(|p| p.view.clone()) else {
                continue;
            };
            self.push_request(&phone_id, &view, now);
        }
    }

    fn push_request(&mut self, phone_id: &str, view: &RequestView, now: i64) {
        let eid = self
            .requests
            .find(&view.id)
            .and_then(|p| p.phones.get(phone_id))
            .and_then(|d| d.last_alert_eid.clone())
            .unwrap_or_else(crypto::new_msg_id);
        let quiet = view.ask.as_ref().is_some_and(|a| a.r#async) && !view.note_alert;
        let plain = PushPlain {
            eid: Some(eid.clone()),
            requires_reply: view.ask.as_ref().is_some_and(|a| !a.r#async),
            k: if quiet {
                "note".into()
            } else {
                view.kind.clone()
            },
            rid: Some(view.id.clone()),
            mac: self.mac_name(),
            agent: view.agent.label.clone(),
            project: view.project.name.clone(),
            session: push_session(view),
            text: preview_of(view),
            ts: now,
        };
        let loc_key = if view.kind == "confirm" {
            "PUSH_CONFIRM"
        } else {
            "PUSH_ASK"
        };
        let Some(route) = self.notify(
            phone_id,
            // The deployed relay's replace envelope is passive, without a sound.
            if quiet { "replace" } else { "alert" },
            loc_key,
            &format!("rq-{}", view.id),
            &plain,
            now,
        ) else {
            return;
        };
        if let Some(delivery) = self
            .requests
            .find_mut(&view.id)
            .and_then(|p| p.phones.get_mut(phone_id))
        {
            delivery.alert_attempted = true;
            delivery.last_alert_eid = Some(eid);
            delivery.pushed = route == Route::Relay;
        }
    }

    pub(super) fn push_resolved(
        &mut self,
        phone_id: &str,
        request_id: &str,
        view: Option<&RequestView>,
        how: &str,
        now: i64,
    ) {
        let plain = PushPlain {
            eid: Some(crypto::new_msg_id()),
            requires_reply: false,
            k: "resolved".into(),
            rid: Some(request_id.into()),
            mac: self.mac_name(),
            agent: view.map(|v| v.agent.label.clone()).unwrap_or_default(),
            project: view.map(|v| v.project.name.clone()).unwrap_or_default(),
            // The notification it replaces carried the title: keep the same lines above the text.
            session: view.and_then(push_session),
            text: how.to_string(),
            ts: now,
        };
        self.notify(
            phone_id,
            "replace",
            "PUSH_RESOLVED",
            &format!("rq-{request_id}"),
            &plain,
            now,
        );
    }

    /// Only a probe may reach this path with an unverified registration.
    pub(super) fn spawn_push(
        &self,
        phone_id: &str,
        kind: &str,
        loc_key: &str,
        collapse_id: &str,
        plain: &PushPlain,
    ) {
        let Some(reg) = self
            .store
            .state
            .phone(phone_id)
            .and_then(|phone| phone.push.clone())
        else {
            return;
        };
        let Some(keys) = self.store.keys(phone_id).cloned() else {
            return;
        };
        let plaintext = serde_json::to_vec(plain).expect("push plaintext serializes");
        let env = envelope::seal(
            &keys.m2p,
            envelope::Scope::Push,
            &self.mac_id,
            keys.kid,
            &plaintext,
        );
        let reg_generation = reg.reg_generation;
        let probe_nonce = (plain.k == "probe").then(|| plain.text.clone());
        let unified_delivery = if reg.provider.as_deref() == Some("unifiedpush") {
            let (Some(p256dh), Some(auth)) = (reg.p256dh.clone(), reg.auth.clone()) else {
                return;
            };
            let ttl_secs = match plain.k.as_str() {
                "probe" => 300,
                "resolved" => 3600,
                _ => 86_400,
            };
            let urgency = match (plain.k.as_str(), kind) {
                ("resolved", _) | (_, "replace") => "low",
                ("note", _) => "normal",
                _ => "high",
            };
            Some(super::super::webpush::UnifiedPushDelivery {
                endpoint: reg.handle.clone(),
                p256dh,
                auth,
                ttl_secs,
                urgency: urgency.to_string(),
                topic: (plain.k != "probe").then(|| collapse_id.to_string()),
                collapse_id: collapse_id.to_string(),
                ah: env.clone(),
            })
        } else {
            None
        };
        let push = RelayPush {
            handle: reg.handle,
            kind: kind.to_string(),
            loc_key: loc_key.to_string(),
            thread_id: self.mac_id.clone(),
            collapse_id: collapse_id.to_string(),
            ah: env,
        };
        let relay_url = self.cfg.effective_relay_url();
        let pusher = self.pusher.clone();
        let tx = self.cmd_tx.clone();
        let phone_id = phone_id.to_string();
        let kind = kind.to_string();
        let collapse_id = collapse_id.to_string();
        tokio::spawn(async move {
            let started = std::time::Instant::now();
            let outcome = match unified_delivery {
                Some(delivery) => pusher.send_unified_push(&delivery).await,
                None => {
                    pusher
                        .send(&relay_url, &push, reg.provider.as_deref())
                        .await
                }
            };
            // Same shape as the daemon's own lines, so a push can be matched with its request.
            eprintln!(
                "[askhuman-daemon {}] {}",
                chrono::Utc::now().timestamp(),
                super::super::push::log_line(
                    &kind,
                    &collapse_id,
                    &phone_id,
                    &outcome,
                    started.elapsed()
                )
            );
            let _ = tx.send(super::Cmd::PushResult {
                phone_id,
                reg_generation,
                probe_nonce,
                outcome,
            });
        });
    }

    pub(super) fn on_request_get(&mut self, phone_id: &str, request_id: &str) {
        if let Some(pending) = self.requests.find(request_id) {
            let request = self.view_for(phone_id, self.with_note_reply_mode(pending.view.clone()));
            self.send(phone_id, &wire::RequestFull { request });
            return;
        }
        if let Some(recent) = self.requests.recent(request_id) {
            let (how, by) = self.resolution_for(
                phone_id,
                recent.how,
                &recent.by.clone(),
                recent.winner.as_deref(),
            );
            self.send(
                phone_id,
                &wire::RequestResolved {
                    cancel_reason: None,
                    rev: self.revs.inbox,
                    request_id: request_id.to_string(),
                    how,
                    by,
                },
            );
            return;
        }
        self.send_error(phone_id, request_id, "not_found", None);
    }

    pub(super) fn on_request_ack(&mut self, phone_id: &str, request_id: &str) {
        if let Some(delivery) = self
            .requests
            .find_mut(request_id)
            .and_then(|p| p.phones.get_mut(phone_id))
        {
            delivery.acked = true;
        }
    }

    pub(super) fn on_request_seen(&mut self, phone_id: &str, request_id: &str) {
        if let Some(delivery) = self
            .requests
            .find_mut(request_id)
            .and_then(|p| p.phones.get_mut(phone_id))
        {
            delivery.seen = true;
            delivery.acked = true;
        }
    }

    // ------------------------------------------------------------ answers

    pub(super) fn replay_or_start(
        &mut self,
        phone_id: &str,
        client_msg_id: &str,
        msg_type: &str,
        hash: &str,
    ) -> Option<JournalLookup> {
        let lookup = self.store.journal_lookup(client_msg_id, phone_id, hash);
        // Decisions have their own durable compare-and-set and may safely resume before ACK.
        if matches!(
            msg_type,
            t::ANSWER_SUBMIT | t::CONFIRM_DECIDE | t::NOTE_ACK_BATCH
        ) && matches!(
            lookup,
            JournalLookup::Interrupted | JournalLookup::Replay(None)
        ) {
            return None;
        }
        if lookup == JournalLookup::New {
            self.store.journal_put(
                client_msg_id,
                JournalEntry {
                    phone_id: phone_id.to_string(),
                    msg_type: msg_type.to_string(),
                    hash: hash.to_string(),
                    status: "started".into(),
                    result: None,
                    ts: self.now(),
                },
            );
            return None;
        }
        Some(lookup)
    }

    fn answer_receipt(
        &self,
        phone_id: &str,
        submit: &AnswerSubmit,
        hash: String,
    ) -> crate::daemon::recovery::Receipt {
        crate::daemon::recovery::Receipt {
            winner_device: self.winner_device(phone_id),
            phone_id: phone_id.to_string(),
            client_msg_id: submit.client_msg_id.clone(),
            hash,
            result: JournalResult {
                msg_type: t::ANSWER_ACK.into(),
                body: AnswerAck {
                    client_msg_id: submit.client_msg_id.clone(),
                    request_id: submit.request_id.clone(),
                    status: "accepted".into(),
                    reason: None,
                }
                .to_value(),
            },
            at_ms: self.now(),
        }
    }

    pub(super) fn on_note_ack_batch(
        &mut self,
        phone_id: &str,
        msg_ref: &str,
        batch: wire::NoteAckBatch,
    ) {
        let mut seen = HashSet::new();
        if batch.client_msg_id.is_empty()
            || batch.request_ids.is_empty()
            || batch.request_ids.len() > wire::MAX_NOTE_ACK_BATCH
            || !batch.request_ids.iter().all(|id| seen.insert(id))
        {
            self.send_error(phone_id, msg_ref, "bad_request", None);
            return;
        }
        if !self.inbox_ready() {
            return;
        }
        // Acquire every live-update guard before committing the first note.
        let mut operations = Vec::new();
        for id in &batch.request_ids {
            if let Some(pending) = self.requests.find(id) {
                match pending.sink.operation() {
                    Ok(Some(operation)) => operations.push(operation),
                    Ok(None) => {}
                    Err(()) => return,
                }
            }
        }
        let hash = note_ack_batch_hash(&batch);
        if let Some(lookup) =
            self.replay_or_start(phone_id, &batch.client_msg_id, t::NOTE_ACK_BATCH, &hash)
        {
            let (status, reason) = match lookup {
                JournalLookup::Replay(Some(mut result)) => {
                    // Older journals may still contain an inbox revision from a previous epoch.
                    if let Some(body) = result.body.as_object_mut() {
                        body.remove("rev");
                    }
                    self.send_value(phone_id, &result.msg_type, result.body);
                    return;
                }
                JournalLookup::Conflict => ("invalid", Some("conflict")),
                _ => ("expired", None),
            };
            let results = batch
                .request_ids
                .into_iter()
                .map(|request_id| wire::NoteAckBatchItem {
                    request_id,
                    status: status.into(),
                    reason: reason.map(str::to_owned),
                })
                .collect();
            self.send(
                phone_id,
                &wire::NoteAckBatchAck {
                    client_msg_id: batch.client_msg_id,
                    results,
                    rev: None,
                },
            );
            return;
        }

        let mut deferred_resolved = Vec::new();
        let mut resolved_count = 0;
        let mut results = Vec::with_capacity(batch.request_ids.len());
        for request_id in batch.request_ids {
            let submit = AnswerSubmit {
                client_msg_id: format!("{}:{request_id}", batch.client_msg_id),
                request_id: request_id.clone(),
                action: "send".into(),
                answers: vec![wire::AnswerItem {
                    q: 0,
                    sel: vec![0],
                    text: None,
                    images: Vec::new(),
                    files: Vec::new(),
                }],
                todo_ids: Vec::new(),
                directive: None,
                annotations: Vec::new(),
                attachment_annotations: Vec::new(),
                wake: false,
            };
            let hash = answer_hash(&submit);
            let (status, reason) =
                match self
                    .host
                    .submission_receipt(&submit.client_msg_id, phone_id, &hash)
                {
                    Ok(JournalLookup::Replay(Some(result))) => {
                        match serde_json::from_value::<AnswerAck>(result.body) {
                            Ok(ack) => {
                                results.push(wire::NoteAckBatchItem {
                                    request_id,
                                    status: ack.status,
                                    reason: ack.reason,
                                });
                                continue;
                            }
                            Err(error) => {
                                eprintln!(
                                    "askhuman: cannot decode note submission receipt: {error}"
                                );
                                ("retry", None)
                            }
                        }
                    }
                    Ok(JournalLookup::Conflict) => ("invalid", Some("conflict".into())),
                    Err(error) => {
                        eprintln!("askhuman: waiting to restore note submission receipt: {error}");
                        ("retry", None)
                    }
                    Ok(_) => self.submit_note_ack(phone_id, &submit, hash),
                };
            if status == "accepted"
                && self.resolve_skipping_phone(
                    &request_id,
                    Resolution::AnsweredByDevice(phone_id.to_owned()),
                    phone_id,
                    &mut deferred_resolved,
                )
            {
                resolved_count += 1;
            }
            results.push(wire::NoteAckBatchItem {
                request_id,
                status: status.into(),
                reason,
            });
        }
        let accepted_count = results
            .iter()
            .filter(|item| item.status == "accepted")
            .count();
        let mut ack = wire::NoteAckBatchAck {
            client_msg_id: batch.client_msg_id,
            results,
            rev: None,
        };
        if !ack.results.iter().any(|item| item.status == "retry") {
            self.finish_journal(&ack.client_msg_id, t::NOTE_ACK_BATCH_ACK, &ack);
        }
        // Only the live reply can account for revisions advanced by this batch.
        ack.rev =
            (resolved_count > 0 && resolved_count == accepted_count).then_some(self.revs.inbox);
        self.send(phone_id, &ack);
        // The phones share one rate-limited publisher. Queue the acknowledgement first.
        for (target, msg) in deferred_resolved {
            self.send(&target, &msg);
        }
    }

    fn submit_note_ack(
        &mut self,
        phone_id: &str,
        submit: &AnswerSubmit,
        hash: String,
    ) -> AnswerStatus {
        let Some(pending) = self.requests.find(&submit.request_id) else {
            return self.closed_status(&submit.request_id);
        };
        if !matches!((&pending.sink, &pending.ask), (Sink::Ask(_), Some(ask)) if ask.r#async) {
            return ("invalid", Some("not a note".into()));
        }
        let prepared = match self.prepare_answer(phone_id, submit) {
            Ok(prepared) => prepared,
            Err(status) => return status,
        };
        let receipt = self.answer_receipt(phone_id, submit, hash);
        // A pure acknowledgement has no reply to route.
        self.try_answer(submit, &receipt, prepared, None)
    }

    pub(super) fn on_answer_submit(&mut self, phone_id: &str, submit: AnswerSubmit) {
        if !self.inbox_ready() {
            return;
        }
        let operation = match self
            .requests
            .find(&submit.request_id)
            .map(|pending| pending.sink.operation())
            .transpose()
        {
            Ok(operation) => operation.flatten(),
            Err(()) => return,
        };
        let hash = answer_hash(&submit);
        if self.replay_receipt(
            phone_id,
            &submit.client_msg_id,
            &hash,
            &submit.request_id,
            false,
        ) {
            return;
        }
        if let Some(lookup) =
            self.replay_or_start(phone_id, &submit.client_msg_id, t::ANSWER_SUBMIT, &hash)
        {
            self.send_journal_reply(
                phone_id,
                lookup,
                &submit.client_msg_id,
                &submit.request_id,
                false,
            );
            return;
        }
        if self
            .requests
            .note_answers_inflight
            .contains(&submit.client_msg_id)
        {
            return;
        }
        let receipt = self.answer_receipt(phone_id, &submit, hash);
        let prepared = match self.prepare_answer(phone_id, &submit) {
            Ok(prepared) => prepared,
            Err(status) => return self.finish_answer(phone_id, &submit, status),
        };
        if !prepared.route_note {
            let status = self.try_answer(&submit, &receipt, prepared, None);
            return self.finish_answer(phone_id, &submit, status);
        }
        self.requests
            .note_answers_inflight
            .insert(submit.client_msg_id.clone());
        let host = self.host.clone();
        let phone_id = phone_id.to_owned();
        let request_id = submit.request_id.clone();
        let wake = submit.wake;
        self.spawn_then(
            async move {
                let reply = host
                    .route_note_reply(&request_id, &prepared.result, wake)
                    .await;
                (prepared, reply)
            },
            move |actor, (prepared, reply)| {
                // Live update must wait for the routed reply and decision to reach the same boundary.
                let _operation = operation;
                actor
                    .requests
                    .note_answers_inflight
                    .remove(&submit.client_msg_id);
                let status = match reply {
                    Ok(reply) => actor.try_answer(&submit, &receipt, prepared, reply),
                    Err(reason) => ("invalid", Some(reason)),
                };
                actor.finish_answer(&phone_id, &submit, status);
            },
        );
    }

    fn finish_answer(
        &mut self,
        phone_id: &str,
        submit: &AnswerSubmit,
        (status, reason): AnswerStatus,
    ) {
        if status == "retry" {
            return;
        }
        let ack = AnswerAck {
            client_msg_id: submit.client_msg_id.clone(),
            request_id: submit.request_id.clone(),
            status: status.to_string(),
            reason,
        };
        self.finish_journal(&submit.client_msg_id, t::ANSWER_ACK, &ack);
        self.send(phone_id, &ack);
        if status == "accepted" {
            self.resolve(
                &submit.request_id,
                if submit.action == "cancel" {
                    Resolution::UserCancelledBy(phone_id.to_string())
                } else {
                    Resolution::AnsweredByDevice(phone_id.to_string())
                },
            );
        }
    }

    pub(super) async fn on_confirm_decide(&mut self, phone_id: &str, decide: ConfirmDecide) {
        if !self.inbox_ready() {
            return;
        }
        let _operation = match self
            .requests
            .find(&decide.request_id)
            .map(|pending| pending.sink.operation())
            .transpose()
        {
            Ok(operation) => operation.flatten(),
            Err(()) => return,
        };
        let hash = decide_hash(&decide);
        if self.replay_receipt(
            phone_id,
            &decide.client_msg_id,
            &hash,
            &decide.request_id,
            true,
        ) {
            return;
        }
        if let Some(lookup) =
            self.replay_or_start(phone_id, &decide.client_msg_id, t::CONFIRM_DECIDE, &hash)
        {
            self.send_journal_reply(
                phone_id,
                lookup,
                &decide.client_msg_id,
                &decide.request_id,
                true,
            );
            return;
        }
        let receipt = crate::daemon::recovery::Receipt {
            winner_device: self.winner_device(phone_id),
            phone_id: phone_id.to_string(),
            client_msg_id: decide.client_msg_id.clone(),
            hash,
            result: JournalResult {
                msg_type: t::CONFIRM_ACK.into(),
                body: ConfirmAck {
                    client_msg_id: decide.client_msg_id.clone(),
                    request_id: decide.request_id.clone(),
                    status: "accepted".into(),
                    reason: None,
                }
                .to_value(),
            },
            at_ms: self.now(),
        };
        let (status, reason) = self.try_decide(&decide, &receipt).await;
        if status == "retry" {
            return;
        }
        let ack = ConfirmAck {
            client_msg_id: decide.client_msg_id.clone(),
            request_id: decide.request_id.clone(),
            status: status.to_string(),
            reason,
        };
        self.finish_journal(&decide.client_msg_id, t::CONFIRM_ACK, &ack);
        self.send(phone_id, &ack);
        if status == "accepted" {
            self.resolve(
                &decide.request_id,
                Resolution::AnsweredByDevice(phone_id.to_string()),
            );
        }
    }

    fn replay_receipt(
        &mut self,
        phone: &str,
        id: &str,
        hash: &str,
        request: &str,
        confirm: bool,
    ) -> bool {
        match self.host.submission_receipt(id, phone, hash) {
            Ok(JournalLookup::New) => false,
            Ok(lookup) => {
                self.send_journal_reply(phone, lookup, id, request, confirm);
                true
            }
            Err(error) => {
                eprintln!("askhuman: waiting to restore mobile submission receipt: {error}");
                true
            }
        }
    }

    pub(super) fn finish_journal<M: wire::Msg>(
        &mut self,
        client_msg_id: &str,
        msg_type: &str,
        ack: &M,
    ) {
        let now = self.now();
        self.store.journal_finish(
            client_msg_id,
            JournalResult {
                msg_type: msg_type.to_string(),
                body: ack.to_value(),
            },
            now,
        );
    }

    pub(super) fn finish_journal_checked<M: wire::Msg>(
        &mut self,
        client_msg_id: &str,
        msg_type: &str,
        ack: &M,
    ) -> Result<(), String> {
        let now = self.now();
        self.store.journal_finish_checked(
            client_msg_id,
            JournalResult {
                msg_type: msg_type.to_string(),
                body: ack.to_value(),
            },
            now,
        )
    }

    /// A repeated `clientMsgId`: replay the first result, never re-run the side effect.
    fn send_journal_reply(
        &mut self,
        phone_id: &str,
        lookup: JournalLookup,
        client_msg_id: &str,
        request_id: &str,
        confirm: bool,
    ) {
        match lookup {
            JournalLookup::Replay(Some(result)) => {
                self.send_value(phone_id, &result.msg_type, result.body);
            }
            JournalLookup::Conflict => {
                self.send_ack(
                    phone_id,
                    confirm,
                    client_msg_id,
                    request_id,
                    "invalid",
                    Some("conflict"),
                );
            }
            // In flight without a result (daemon restarted mid-way) or first run unfinished.
            _ => {
                self.send_ack(
                    phone_id,
                    confirm,
                    client_msg_id,
                    request_id,
                    "expired",
                    None,
                );
            }
        }
    }

    pub(super) fn send_ack(
        &mut self,
        phone_id: &str,
        confirm: bool,
        client_msg_id: &str,
        request_id: &str,
        status: &str,
        reason: Option<&str>,
    ) {
        let (client_msg_id, request_id, status, reason) = (
            client_msg_id.to_string(),
            request_id.to_string(),
            status.to_string(),
            reason.map(str::to_string),
        );
        if confirm {
            self.send(
                phone_id,
                &ConfirmAck {
                    client_msg_id,
                    request_id,
                    status,
                    reason,
                },
            );
        } else {
            self.send(
                phone_id,
                &AnswerAck {
                    client_msg_id,
                    request_id,
                    status,
                    reason,
                },
            );
        }
    }

    /// Outcome for a request that is no longer pending.
    fn closed_status(&self, request_id: &str) -> (&'static str, Option<String>) {
        match self.requests.recent(request_id) {
            Some(recent) if recent.how == "expired" => ("expired", None),
            Some(recent) => ("lost", recent.by.clone()),
            None => ("expired", None),
        }
    }

    fn prepare_answer(
        &mut self,
        phone_id: &str,
        submit: &AnswerSubmit,
    ) -> Result<PreparedAnswer, AnswerStatus> {
        let Some(pending) = self.requests.find(&submit.request_id) else {
            return Err(self.closed_status(&submit.request_id));
        };
        let (Sink::Ask(sink), Some(ask)) = (&pending.sink, &pending.ask) else {
            return Err(("invalid", Some("not a question".into())));
        };
        let (sink, ask, pending_assets) = (sink.clone(), ask.clone(), pending.assets.clone());
        let project_key = pending.view.project.key.clone();
        let directive = directive_of(submit).map_err(|reason| ("invalid", Some(reason)))?;
        let result = match submit.action.as_str() {
            "cancel" => ChannelResult::cancel("ios"),
            "send" => match self.build_answers(phone_id, &ask, &project_key, submit) {
                Ok(answers) => {
                    let attachment_annotations = resolve_wire_attachment_annotations(
                        &ask,
                        &pending_assets,
                        submit,
                        &answers,
                    );
                    ChannelResult {
                        action: ChannelAction::Send,
                        answers,
                        source_channel_id: "ios".into(),
                        // Cleaned for every source by `Coordinator::try_submit`.
                        annotations: submit.annotations.clone(),
                        attachment_annotations,
                        interjections: Vec::new(),
                    }
                }
                Err(reason) => return Err(("invalid", Some(reason))),
            },
            _ => return Err(("invalid", Some("unknown action".into()))),
        };
        let route_note = ask.r#async && result.action == ChannelAction::Send;
        if route_note {
            if let Some(winner) = sink.winner() {
                return Err(("lost", Some(winner)));
            }
        }
        Ok(PreparedAnswer {
            sink,
            result,
            directive,
            route_note,
        })
    }

    fn try_answer(
        &mut self,
        submit: &AnswerSubmit,
        receipt: &crate::daemon::recovery::Receipt,
        prepared: PreparedAnswer,
        note_reply: Option<NoteReply>,
    ) -> AnswerStatus {
        let PreparedAnswer {
            sink,
            result,
            directive,
            ..
        } = prepared;
        if sink.try_submit_identified(result, receipt, directive, note_reply) {
            self.finish_reply_uploads(submit);
            ("accepted", None)
        } else {
            match sink.winner() {
                Some(winner) => ("lost", Some(winner)),
                None => ("retry", None),
            }
        }
    }

    /// The todos a phone picked while answering, looked up on this Mac before anything is consumed
    /// (docs/specs/special-replies.md D28/D29). Empty when none were picked.
    fn resolve_todo_picks(
        &self,
        ask: &AskRequest,
        project_key: &str,
        submit: &AnswerSubmit,
        answers: &[QuestionAnswer],
    ) -> Result<Vec<TodoPick>, String> {
        let ids = &submit.todo_ids;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        if ask.select_only {
            return Err("this question accepts only the listed options".into());
        }
        if ids.len() > wire::TODO_MAX_PENDING {
            return Err("too many todos".into());
        }
        let mut seen = std::collections::HashSet::new();
        if !ids.iter().all(|id| seen.insert(id.as_str())) {
            return Err("duplicate todo".into());
        }
        if ask.lists_todo_queue() && ask.single {
            // Older single-choice requests still accept only one task (and a Stop confirmation,
            // which is always single-choice, continues with one).
            let chosen = answers.first().map_or(0, |a| a.selected_options.len());
            if ids.len() > 1 || chosen > 0 {
                return Err("choose one next task".into());
            }
        }
        let picks = self.host.todo_picks(project_key, ids);
        if picks.len() != ids.len() || picks.iter().zip(ids).any(|(pick, id)| &pick.id != id) {
            return Err(wire::REJECT_TODO_GONE.into());
        }
        Ok(picks)
    }

    fn build_answers(
        &mut self,
        phone_id: &str,
        ask: &AskRequest,
        project_key: &str,
        submit: &AnswerSubmit,
    ) -> Result<Vec<QuestionAnswer>, String> {
        let mut answers = vec![QuestionAnswer::default(); ask.questions.len()];
        let mut seen = vec![false; ask.questions.len()];
        for item in &submit.answers {
            let Some(question) = ask.questions.get(item.q) else {
                return Err(format!("question {} does not exist", item.q));
            };
            if std::mem::replace(&mut seen[item.q], true) {
                return Err(format!("question {} answered twice", item.q));
            }
            let mut sel = item.sel.clone();
            sel.sort_unstable();
            sel.dedup();
            if sel.len() != item.sel.len() {
                return Err("duplicate option".into());
            }
            if ask.single && sel.len() > 1 {
                return Err("only one option may be selected".into());
            }
            let mut selected = Vec::with_capacity(sel.len());
            for index in sel {
                let option = question
                    .predefined_options
                    .get(index)
                    .ok_or_else(|| format!("option {index} does not exist"))?;
                selected.push(option.text.clone());
            }
            let text = item
                .text
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty());
            if let Some(text) = text {
                if text.chars().count() > MAX_ANSWER_TEXT_CHARS {
                    return Err("answer text too long".into());
                }
            }
            let has_attachments = !item.images.is_empty() || !item.files.is_empty();
            if ask.select_only && !ask.r#async && (text.is_some() || has_attachments) {
                return Err("this question accepts only the listed options".into());
            }
            answers[item.q] = QuestionAnswer {
                selected_options: selected,
                user_input: text.map(str::to_string),
                ..QuestionAnswer::default()
            };
        }
        let picks = self.resolve_todo_picks(ask, project_key, submit, &answers)?;
        merge_todo_picks(ask, &mut answers, picks);
        // Uploads are consumed only once the whole answer is known to be valid, so a rejected
        // answer can be corrected and resubmitted without uploading again.
        let all_ids: Vec<String> = submit
            .answers
            .iter()
            .flat_map(|item| item.images.iter().chain(item.files.iter()))
            .cloned()
            .collect();
        let mut uploads = self
            .reply_uploads(phone_id, &submit.request_id, &all_ids)?
            .into_iter();
        for item in &submit.answers {
            let answer = &mut answers[item.q];
            for _ in &item.images {
                let Some(file) = uploads.next() else { break };
                let bytes = std::fs::read(&file.path)
                    .map_err(|_| "attachment is not available".to_string())?;
                let media_type = if file.mime.starts_with("image/") {
                    file.mime.clone()
                } else {
                    views::mime_for(&file.name).to_string()
                };
                answer.images.push(ImageAttachment {
                    data: base64::engine::general_purpose::STANDARD.encode(bytes),
                    media_type,
                    filename: Some(file.name.clone()),
                });
            }
            for _ in &item.files {
                let Some(file) = uploads.next() else { break };
                answer.files.push(file.path.display().to_string());
            }
        }
        Ok(answers)
    }

    async fn try_decide(
        &mut self,
        decide: &ConfirmDecide,
        receipt: &crate::daemon::recovery::Receipt,
    ) -> (&'static str, Option<String>) {
        let Some(pending) = self.requests.find(&decide.request_id) else {
            return self.closed_status(&decide.request_id);
        };
        let (Sink::Confirm(sink) | Sink::PairingApproval(sink), Some(confirm)) =
            (&pending.sink, &pending.view.confirm)
        else {
            return ("invalid", Some("not a confirmation".into()));
        };
        let index = if decide.dismiss {
            match confirm.dismiss_index {
                Some(index) => index,
                None => {
                    return (
                        "invalid",
                        Some("this confirmation cannot be dismissed".into()),
                    )
                }
            }
        } else {
            match decide.wire_index {
                Some(index) if confirm.choices.iter().any(|c| c.wire_index == index) => index,
                _ => return ("invalid", Some("unknown choice".into())),
            }
        };
        let comment = decide
            .input
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string);
        let sink = sink.clone();
        let pairing = sink.pairing_claim().cloned();
        if let Some(claim) = &pairing {
            // Pairing cards have exactly the Allow and Deny wire choices.
            let allow = confirm
                .choices
                .first()
                .is_some_and(|c| c.wire_index == index);
            if let Err(reason) = self.decide(&claim.ticket_id, &claim.claim_id, allow).await {
                return ("invalid", Some(reason));
            }
        }
        let decision = sink.decide_identified(index, comment, receipt);
        if let Some(claim) = pairing {
            self.host
                .on_mac_pairing_ended(&claim.ticket_id, &claim.claim_id);
        }
        match decision {
            Ok(true) => ("accepted", None),
            Ok(false) => match sink.winner() {
                Some(winner) => ("lost", Some(winner)),
                None => ("retry", None),
            },
            Err(reason)
                if reason.starts_with("unable to save") || reason.starts_with("updating") =>
            {
                ("retry", None)
            }
            Err(reason) => ("invalid", Some(reason)),
        }
    }

    // ------------------------------------------------------------ resolution and timers

    pub(super) fn resolve(&mut self, request_id: &str, resolution: Resolution) {
        self.resolve_with_privacy(request_id, resolution, false);
    }

    pub(super) fn record_orphan_mac_outcome(
        &mut self,
        request_id: &str,
        resolution: Resolution,
        approval_phone_only: bool,
    ) {
        if approval_phone_only
            || !self.has_mac_target()
            || self.requests.find(request_id).is_some()
            || self.store.mesh.outcomes.contains_key(request_id)
        {
            return;
        }
        let now = self.now();
        let winner = match &resolution {
            Resolution::AnsweredByDevice(phone_id) | Resolution::UserCancelledBy(phone_id) => {
                Some(phone_id.clone())
            }
            _ => None,
        };
        self.record_mac_resolution(request_id, false, &resolution, winner.as_deref(), now);
    }

    pub(super) fn resolve_with_privacy(
        &mut self,
        request_id: &str,
        resolution: Resolution,
        approval_phone_only: bool,
    ) {
        self.resolve_internal(request_id, resolution, approval_phone_only, None, None);
    }

    fn resolve_skipping_phone(
        &mut self,
        request_id: &str,
        resolution: Resolution,
        phone_id: &str,
        deferred_resolved: &mut Vec<(String, wire::RequestResolved)>,
    ) -> bool {
        self.resolve_internal(
            request_id,
            resolution,
            false,
            Some(phone_id),
            Some(deferred_resolved),
        )
    }

    fn resolve_internal(
        &mut self,
        request_id: &str,
        resolution: Resolution,
        approval_phone_only: bool,
        skip_resolved_phone: Option<&str>,
        mut deferred_resolved: Option<&mut Vec<(String, wire::RequestResolved)>>,
    ) -> bool {
        let Some(position) = self
            .requests
            .pending
            .iter()
            .position(|p| p.view.id == request_id)
        else {
            // Resolution can race the daemon rebuilding a request after handoff.
            if let Some(phones) = self.recovered_deliveries.remove(request_id) {
                let now = self.now();
                for (phone_id, delivery) in phones {
                    if delivery.alert_attempted && !delivery.seen {
                        self.push_resolved(&phone_id, request_id, None, "", now);
                    }
                }
            }
            // Even when the pending entry was dropped earlier (e.g. gateway retire, broker
            // unreachable surface loss, or recovery race), persist the Mac outcome so paired
            // Macs reconciling later do not see an unresolvable ghost request.
            self.record_orphan_mac_outcome(request_id, resolution, approval_phone_only);
            return false;
        };
        let pending = self.requests.pending.remove(position);
        let now = self.now();
        let (how, by) = resolution.wire();
        let winner = match &resolution {
            Resolution::AnsweredByDevice(phone_id) | Resolution::UserCancelledBy(phone_id) => {
                Some(phone_id.clone())
            }
            _ => None,
        };
        self.record_mac_resolution(
            &pending.view.id,
            pending.approval_phone_only,
            &resolution,
            winner.as_deref(),
            now,
        );
        self.revs.inbox += 1;
        self.requests
            .remember(request_id, how, by.clone(), winner.clone(), now);

        let phones: Vec<String> = self
            .store
            .state
            .active_phones()
            .map(|p| p.phone_id.clone())
            .collect();
        for phone_id in phones {
            let (how, by) = self.resolution_for(&phone_id, how, &by, winner.as_deref());
            let online = self.rt.get(&phone_id).is_some_and(|rt| {
                rt.online && !rt.sync_deferred && (rt.foreground || !rt.bg_mqtt_push)
            });
            if online && skip_resolved_phone != Some(phone_id.as_str()) {
                let msg = wire::RequestResolved {
                    cancel_reason: None,
                    rev: self.revs.inbox,
                    request_id: request_id.to_string(),
                    how: how.clone(),
                    by: by.clone(),
                };
                if let Some(out) = deferred_resolved.as_mut() {
                    out.push((phone_id.clone(), msg));
                } else {
                    self.send(&phone_id, &msg);
                }
            }
            // A phone that was pushed and never opened the request still shows the alert.
            let delivery = pending.phones.get(&phone_id);
            if delivery.is_some_and(|d| (d.alert_attempted || d.pushed) && !d.seen) {
                let text = match &by {
                    Some(by) => format!("{how}: {by}"),
                    None => how.clone(),
                };
                self.push_resolved(&phone_id, request_id, Some(&pending.view), &text, now);
            }
        }
        true
    }

    fn winner_device(&self, winner: &str) -> Option<WinnerDevice> {
        if let Some(id) = winner.strip_prefix("mac:") {
            let peer = self.store.mesh.peers.get(id)?;
            return Some(WinnerDevice {
                kind: "mac".into(),
                name: peer.alias.as_ref().unwrap_or(&peer.name).clone(),
                platform: None,
            });
        }
        let phone = self.store.state.phone(winner)?;
        Some(WinnerDevice {
            kind: "phone".into(),
            name: phone.display_name().into(),
            platform: Some(phone.platform.as_deref().unwrap_or("ios").into()),
        })
    }

    pub(super) fn winner_name(&self, winner: &str) -> String {
        self.winner_device(winner)
            .map(|device| device.name)
            .unwrap_or_else(|| "Another device".to_string())
    }

    /// What one phone is told about how a request ended: a phone that lost to another phone hears
    /// "answered elsewhere" with the winner's name instead of a plain "answered".
    pub(super) fn resolution_for(
        &self,
        phone_id: &str,
        how: &str,
        by: &Option<String>,
        winner: Option<&str>,
    ) -> (String, Option<String>) {
        if let Some(winner) = winner.filter(|w| *w != phone_id) {
            let name = self.winner_name(winner);
            return ("answeredElsewhere".to_string(), Some(name));
        }
        (how.to_string(), by.clone())
    }

    /// Hands every request back to the daemon as a lost surface.
    pub(super) fn drop_requests(&mut self, reason: &str) {
        for pending in self.requests.pending.drain(..) {
            pending.sink.surface_lost(reason);
        }
    }

    pub(super) fn tick_requests(&mut self, now: i64) {
        // Expired confirmations the daemon did not report.
        let expired: Vec<String> = self
            .requests
            .pending
            .iter()
            .filter(|p| p.deadline_ms.is_some_and(|d| now > d + EXPIRY_GRACE_MS))
            .map(|p| p.view.id.clone())
            .collect();
        for id in expired {
            self.resolve(&id, Resolution::Expired);
        }

        // Surfaces that stayed unreachable.
        let connected = self.connected;
        let mut lost = Vec::new();
        for pending in &mut self.requests.pending {
            match pending.unreachable_since {
                Some(_) if connected => pending.unreachable_since = None,
                Some(since) if now - since >= UNREACHABLE_GRACE_MS => {
                    lost.push(pending.view.id.clone());
                }
                _ => {}
            }
        }
        for id in lost {
            if let Some(position) = self.requests.pending.iter().position(|p| p.view.id == id) {
                let pending = self.requests.pending.remove(position);
                self.revs.inbox += 1;
                pending.sink.surface_lost("Mobile broker unreachable");
            }
        }

        // Push fallback for requests the foreground phone never acknowledged.
        let mut due: Vec<(String, String)> = Vec::new();
        for pending in &self.requests.pending {
            if matches!(&pending.sink, Sink::Ask(sink) if sink.quiet_feedback()) {
                continue;
            }
            for (phone_id, delivery) in &pending.phones {
                if let Some(sent) = delivery.mqtt_sent_ms {
                    if !delivery.acked
                        && !delivery.alert_attempted
                        && !self
                            .rt
                            .get(phone_id)
                            .is_some_and(|rt| rt.bg_mqtt_push && !rt.foreground)
                        && now - sent >= PUSH_FALLBACK_SECS as i64 * 1000
                    {
                        due.push((phone_id.clone(), pending.view.id.clone()));
                    }
                }
            }
        }
        for (phone_id, request_id) in due {
            if self.active_mac(Some(&request_id), now, self.host.alert_after_secs()) {
                continue;
            }
            let Some(view) = self.requests.find(&request_id).map(|p| p.view.clone()) else {
                continue;
            };
            self.push_request(&phone_id, &view, now);
        }

        // Questions a phone is not looking at: pushed once the Mac has been idle long enough.
        self.flush_due_notifications(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotations::UserAnnotation;

    fn submit(annotations: Vec<UserAnnotation>) -> AnswerSubmit {
        AnswerSubmit {
            client_msg_id: "c1".into(),
            request_id: "req1".into(),
            action: "send".into(),
            answers: Vec::new(),
            todo_ids: Vec::new(),
            directive: None,
            annotations,
            attachment_annotations: Vec::new(),
            wake: false,
        }
    }

    /// An answer without notes hashes exactly as before the field existed, so a retry that
    /// crosses an upgrade of the Mac still replays instead of being called a conflict; notes
    /// change the hash.
    #[test]
    fn the_answer_hash_ignores_absent_notes_and_notices_present_ones() {
        let plain = submit(Vec::new());
        let before = short_hash(
            &serde_json::to_vec(&json!({
                "requestId": plain.request_id,
                "action": plain.action,
                "answers": plain.answers,
            }))
            .unwrap(),
        );
        assert_eq!(answer_hash(&plain), before);
        assert_eq!(answer_hash(&plain), "cf0bc218bb488110");

        let note = |text: &str| UserAnnotation {
            quote: "passage".into(),
            note: text.into(),
        };
        let one = answer_hash(&submit(vec![note("why?")]));
        assert_ne!(one, before);
        assert_ne!(one, answer_hash(&submit(vec![note("other")])));
        assert_eq!(one, answer_hash(&submit(vec![note("why?")])));
    }

    #[test]
    fn confirming_wake_changes_the_journal_identity() {
        let mut answer = submit(Vec::new());
        assert_eq!(answer_hash(&answer), "cf0bc218bb488110");
        answer.wake = true;
        assert_ne!(answer_hash(&answer), "cf0bc218bb488110");
    }
}
