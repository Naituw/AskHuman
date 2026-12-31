//! The desktop receiver for authenticated events from other Macs.
use super::*;
mod desktop;
#[cfg(test)]
mod tests;
use crate::ios::multiplex::wire as mx;
pub(super) use desktop::{apply_remote_away, desktop_connection};

use crate::daemon::request::{Mirror, RemoteEntry};
use crate::{
    ios::{gateway::RemoteReply, wire},
    ipc::{DesktopEvent, DesktopOp, PopupRef},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, HashMap as Map, VecDeque};
use tokio::sync::broadcast;

fn accepts_writes(state: &ServerState, intent: crate::daemon::handoff::Intent) -> bool {
    use crate::daemon::handoff::Intent;
    matches!(intent, Intent::Exit | Intent::ReplaceOwnBinary)
        && !state.draining.load(Ordering::SeqCst)
        && !state
            .recovery
            .as_ref()
            .is_some_and(|r| r.suspending.load(Ordering::SeqCst))
}

#[test]
fn pending_replacement_accepts_writes_until_suspension_or_drain() {
    use crate::daemon::handoff::Intent;
    let dir = tempfile::tempdir().unwrap();
    let mut state = test_state(dir.path());
    let runtime =
        live_update::Runtime::open_at(&dir.path().join("requests.sqlite3"), &state.registry)
            .unwrap();
    Arc::get_mut(&mut state).unwrap().recovery = Some(runtime.clone());
    assert!(!accepts_writes(&state, Intent::ReplaceOwnBinary));
    state.draining.store(false, Ordering::SeqCst);
    assert!(accepts_writes(&state, Intent::ReplaceOwnBinary));
    assert!(!accepts_writes(&state, Intent::Stop));
    assert!(!accepts_writes(&state, Intent::YieldToClient));
    runtime.suspending.store(true, Ordering::SeqCst);
    assert!(!accepts_writes(&state, Intent::ReplaceOwnBinary));
}

const MAX_WITHDRAWN_SUBMISSIONS: usize = 256;
/// How many accepted answers wait for their request to be reported ended. One only stays when that report
/// never comes, which a request that was won here and then unpaired is.
const MAX_ACCEPTED_ANSWERS: usize = 64;

pub(super) async fn transcript_page(
    state: Option<&ServerState>,
    get: mx::TranscriptGet,
) -> mx::TranscriptPage {
    let page = async {
        let (kind, session) = ios_agents::split_key(&get.agent_key).ok_or("invalid agent key")?;
        let snapshot = state.ok_or("daemon unavailable")?.agents.snapshot();
        let record = inbound::find_agent_by_session(&snapshot, session).ok_or("unknown agent")?;
        if record["kind"] != kind.as_str() {
            return Err("unknown agent".to_owned());
        }
        let cursor = get
            .cursor
            .as_deref()
            .map(str::parse::<usize>)
            .transpose()
            .map_err(|_| "invalid cursor")?;
        let limit = get.limit.unwrap_or(50).clamp(1, 200) as usize;
        let session = session.to_owned();
        tokio::task::spawn_blocking(move || {
            use crate::agents::transcript_full::{event_json, load_events};
            let doc = load_events(kind, &session)?;
            let end = match cursor {
                Some(c) if c <= doc.events.len() => c,
                Some(_) => return Err("stale cursor".to_owned()),
                None => doc.events.len(),
            };
            let start = end.saturating_sub(limit);
            let next = (start > 0).then(|| start.to_string());
            Ok((
                doc.events[start..end].iter().map(event_json).collect(),
                next,
            ))
        })
        .await
        .map_err(|e| e.to_string())?
    }
    .await;
    let (events, next_cursor, error) = match page {
        Ok((events, next)) => (events, next, None),
        Err(e) => (Vec::new(), None, Some(e)),
    };
    mx::TranscriptPage {
        agent_key: get.agent_key,
        op_id: get.op_id,
        events,
        next_cursor,
        error,
    }
}

pub(super) async fn pairing_card(
    state: &Arc<ServerState>,
    (entry, mut decisions): crate::daemon::request::ConfirmationCard,
) {
    let config = state.config_snapshot();
    let Some(slot) = state.ios.settled().await else {
        return;
    };
    let gateway = slot.gateway.clone();
    if entry.coordinator.is_terminal() {
        return;
    }
    let popup = development_popup_enabled(&config, None, has_display());
    let phone = gateway.has_active_phone();
    if popup {
        entry.start_delivery("popup");
    }
    if phone {
        entry.start_delivery("ios");
    }
    if popup && !inbox::dispatch_inbox_popup(InteractionEntry::Confirm(entry.clone()), state) {
        inbox::fail_surface(&InteractionEntry::Confirm(entry.clone()));
    }
    if phone {
        crate::channels::confirm::start_ios(entry.clone(), gateway.clone(), None);
    }
    if !popup && !phone {
        entry
            .coordinator
            .fallback(ConfirmFallbackReason::NoAvailableChannel);
    }
    tokio::select! {
        outcome = decisions.recv() => outcome,
        _ = tokio::time::sleep_until(entry.deadline) => {
            entry.coordinator.fallback(ConfirmFallbackReason::Expired);
            decisions.recv().await
        }
    };
    entry.mark_deliveries_terminal();
    entry.cancel.notify_waiters();
    state.registry.remove_confirm(&entry.request_id);
    broadcast_tray_state(state);
}

#[derive(Default)]
struct HostView {
    name: String,
    icon: Option<String>,
    paused: bool,
    online: bool,
    epoch: Option<String>,
    caps: Option<wire::Caps>,
    agents: Vec<wire::AgentView>,
    away: Option<wire::AwayState>,
}

type AssetTargets = Map<(String, String, Option<String>), Vec<(PopupRef, usize, u64)>>;
type HistoryAssetTargets = Map<(String, String, Option<String>), Vec<(PopupRef, u64)>>;

#[derive(Default)]
struct BridgeState {
    active_control_writes: usize,
    hosts: BTreeMap<String, HostView>,
    retained: Map<(String, String), PopupRef>,
    pending: BTreeMap<String, DesktopOp>,
    /// Recently withdrawn/timed-out submission keys (`"{host}/{client_msg_id}"`) so an in-flight
    /// IPC retry from `popup_recovery` cannot re-enqueue a submission that already timed out.
    withdrawn_submissions: VecDeque<String>,
    /// The answers an origin accepted from this Mac, by `(host, origin request id)`, oldest first. The history
    /// entry of the request they won is made from them when the origin reports it ended.
    accepted: VecDeque<((String, String), wire::AnswerSubmit)>,
    bodies: Map<PopupRef, u64>,
    uploads: Map<(String, String), PopupRef>,
    assets: AssetTargets,
    history_assets: HistoryAssetTargets,
    asset_links: Map<(String, String), (PopupRef, String)>,
    session_history: Map<(String, String), (PopupRef, String)>,
    away_replies: Map<(String, String), tokio::sync::oneshot::Sender<ipc::AwayResult>>,
    /// The edits of the mark or the title of another Mac's session that wait for that Mac's answer, by `(host, client_msg_id)`.
    session_edit_replies:
        Map<(String, String), tokio::sync::oneshot::Sender<wire::SessionEditResult>>,
    transcript: Map<(String, String), u64>,
    /// The desktop operation (and frontend generation + daemon insertion seq) waiting for the
    /// answer to a task request, by `(host, key)`. The key is the id the origin answers under:
    /// the `clientMsgId` of a create, the `reqId` of a skills request, or a namespaced options
    /// request id or todo workspace id.
    task: Map<(String, String), (String, u64, u64)>,
    task_seq: u64,
    todos: Map<(String, String), Vec<(PopupRef, String)>>,
    interject: Map<(String, String), VecDeque<(String, std::time::Instant)>>,
    /// Popup generation captured in a multiplex checkpoint, applied after `popup/host` adoption.
    restored_generation: Option<u64>,
    /// Restored `held` mirrors awaiting inbox enqueue once the adopted v7 popup host finishes
    /// reconnecting (cleared on enqueue, close, resolve, or when no adopted host is present).
    restored_pending_inbox: std::collections::HashSet<PopupRef>,
    /// True from checkpoint hydration until either `present_restored` finds no adopted host or
    /// `reconcile` completes for the reconnecting host.
    awaiting_adopted_reconcile: bool,
    /// Terminal outcomes for held forms resolved while `awaiting_adopted_reconcile` is true.
    /// `Some(event)` buffers `Cancel` until `reconcile` runs; `None` records that `Cancel` was
    /// already sent directly to a newly connected v7 sender so `reconcile` skips `retained`.
    adopted_resolutions: Map<(String, String), (PopupRef, Option<DesktopEvent>)>,
}

const LEGACY_INTERJECT_TTL: std::time::Duration = std::time::Duration::from_secs(15);

const MAX_PENDING_OPTIONS_PER_HOST: usize = 8;

fn options_key(req_id: Option<&str>) -> String {
    format!("{}/{}", wire::t::TASK_OPTIONS, req_id.unwrap_or_default())
}

impl BridgeState {
    pub(super) fn push_interject(
        &mut self,
        key: (String, String),
        op_id: String,
        now: std::time::Instant,
    ) {
        let waiters = self.interject.entry(key).or_default();
        while waiters
            .front()
            .is_some_and(|(_, at)| now.saturating_duration_since(*at) > LEGACY_INTERJECT_TTL)
        {
            waiters.pop_front();
        }
        waiters.push_back((op_id, now));
    }

    fn drain_interject_for_host(&mut self, origin: &str) -> Vec<String> {
        let mut dropped = Vec::new();
        self.interject.retain(|(host, _), waiters| {
            if host != origin {
                return true;
            }
            dropped.extend(waiters.drain(..).map(|(id, _)| id));
            false
        });
        dropped
    }

    // Older origins omit clientMsgId, so only their replies use request order.
    fn finish_interject(&mut self, key: (String, String), mut op: String) -> String {
        if let Some(waiters) = self.interject.get_mut(&key) {
            if op.is_empty() {
                let now = std::time::Instant::now();
                while waiters.front().is_some_and(|(_, at)| {
                    now.saturating_duration_since(*at) > LEGACY_INTERJECT_TTL
                }) {
                    waiters.pop_front();
                }
                op = waiters.pop_front().map(|(id, _)| id).unwrap_or_default();
            } else {
                waiters.retain(|(id, _)| id != &op);
            }
            if waiters.is_empty() {
                self.interject.remove(&key);
            }
        }
        op
    }

    fn options_reply_key(&self, host: &str, req_id: Option<&str>) -> String {
        let key = options_key(req_id);
        if req_id.is_some_and(|id| !id.is_empty()) {
            return key;
        }
        // Older peers omit reqId. Route to the newest pending options waiter for this host so
        // an abandoned earlier waiter cannot steal a reply from a newer refresh.
        self.task
            .iter()
            .filter(|((origin, pending), _)| origin == host && pending.starts_with(&key))
            .max_by_key(|(_, (_, _, seq))| *seq)
            .map(|((_, pending), _)| pending.clone())
            .unwrap_or(key)
    }

    fn mark_withdrawn(&mut self, key: String) {
        if self
            .withdrawn_submissions
            .iter()
            .any(|existing| existing == &key)
        {
            return;
        }
        if self.withdrawn_submissions.len() >= MAX_WITHDRAWN_SUBMISSIONS {
            self.withdrawn_submissions.pop_front();
        }
        self.withdrawn_submissions.push_back(key);
    }

    fn is_withdrawn(&self, key: &str) -> bool {
        self.withdrawn_submissions
            .iter()
            .any(|existing| existing == key)
    }

    /// Keeps the answer an origin accepted. Only an answer is: a confirmation is no ask, and no history is
    /// made of it.
    fn keep_accepted(&mut self, host: &str, request_id: &str, op: Option<DesktopOp>) {
        let Some(DesktopOp::PopupAnswer { submission, .. }) = op else {
            return;
        };
        if self.accepted.len() >= MAX_ACCEPTED_ANSWERS {
            self.accepted.pop_front();
        }
        self.accepted
            .push_back(((host.to_owned(), request_id.to_owned()), submission));
    }

    /// The answer this Mac sent for a request that has ended: the one its origin accepted or, when the report
    /// that the request ended came before the origin's reply to the answer, the one still waiting for that reply.
    /// Takes the answers of the request out of both places.
    fn take_sent(&mut self, host: &str, request_id: &str) -> Option<wire::AnswerSubmit> {
        let accepted = self
            .accepted
            .iter()
            .rposition(|((h, id), _)| h == host && id == request_id)
            .and_then(|index| self.accepted.remove(index))
            .map(|(_, submission)| submission);
        let mut waiting = None;
        self.pending.retain(|_, op| {
            let ours = op
                .request()
                .is_some_and(|r| r.target_host == host && r.origin_request_id == request_id);
            if let (true, DesktopOp::PopupAnswer { submission, .. }) = (ours, &*op) {
                waiting = Some(submission.clone());
            }
            !ours
        });
        accepted.or(waiting)
    }

    /// Notes which desktop operation waits for the answer under `key`. A request under a key that is
    /// already waiting takes it over: a create is durable and answered once per `clientMsgId`, so the
    /// operation that asks again is the retry of the one that gave up, and the answer is for it.
    fn expect_task(&mut self, host: &str, key: &str, op_id: String, generation: u64) {
        self.task_seq += 1;
        let seq = self.task_seq;
        self.task
            .insert((host.to_owned(), key.to_owned()), (op_id, generation, seq));
        let options_prefix = options_key(None);
        if key.starts_with(&options_prefix) {
            let mut pending: Vec<(String, u64)> = self
                .task
                .iter()
                .filter(|((origin, k), _)| origin == host && k.starts_with(&options_prefix))
                .map(|((_, k), (_, _, seq))| (k.clone(), *seq))
                .collect();
            if pending.len() > MAX_PENDING_OPTIONS_PER_HOST {
                pending.sort_by_key(|(_, seq)| *seq);
                let excess = pending.len() - MAX_PENDING_OPTIONS_PER_HOST;
                for (stale_key, _) in pending.into_iter().take(excess) {
                    self.task.remove(&(host.to_owned(), stale_key));
                }
            }
        }
    }

    /// Drops a task request that was never sent, unless a later request has taken its key over.
    fn forget_task(&mut self, host: &str, key: &str, op_id: &str) {
        let key = (host.to_owned(), key.to_owned());
        if self
            .task
            .get(&key)
            .is_some_and(|(asked, _, _)| asked == op_id)
        {
            self.task.remove(&key);
        }
    }
}

pub(super) struct RemoteBridge {
    pub(super) store_dir: std::path::PathBuf,
    inner: Mutex<BridgeState>,
    events: broadcast::Sender<DesktopEvent>,
}
impl Default for RemoteBridge {
    fn default() -> Self {
        Self::new(crate::paths::ios_dir())
    }
}
impl RemoteBridge {
    pub(super) fn new(store_dir: std::path::PathBuf) -> Self {
        Self {
            store_dir,
            inner: Default::default(),
            events: broadcast::channel(256).0,
        }
    }
}

fn emit(state: &ServerState, event: DesktopEvent) {
    let popup = matches!(
        event,
        DesktopEvent::PopupSubmissionAck { .. }
            | DesktopEvent::Cancel { .. }
            | DesktopEvent::PopupBodyState { .. }
            | DesktopEvent::PopupAssetLinkResult { .. }
            | DesktopEvent::PopupAssetResult { .. }
            | DesktopEvent::PopupTodoResult { .. }
            | DesktopEvent::PopupSessionHistoryResult { .. }
            | DesktopEvent::PopupSessionHistoryAssetResult { .. }
            | DesktopEvent::UploadResult { .. }
    );
    if popup {
        let host = state.popup_inbox.lock().unwrap();
        if let Some(tx) = host.v7_sender() {
            let _ = tx.send(ServerMsg::DesktopV7(Box::new(event.clone())));
        }
    }
    if !popup || matches!(event, DesktopEvent::UploadResult { .. }) {
        let _ = state.remote.events.send(event);
    }
}

impl RemoteBridge {
    pub(super) fn held_ids(&self, registry: &RequestRegistry, host: &str) -> Vec<String> {
        let inner = self.inner.lock().unwrap();
        let mut ids = std::collections::BTreeSet::new();
        for r in inner
            .retained
            .values()
            .chain(inner.pending.values().filter_map(DesktopOp::request))
        {
            if r.target_host == host {
                ids.insert(r.origin_request_id.clone());
            }
        }
        drop(inner);
        ids.extend(
            registry
                .mirrors()
                .into_iter()
                .filter(|e| e.request.target_host == host)
                .map(|e| e.request.origin_request_id.clone()),
        );
        ids.into_iter().collect()
    }
    pub(super) async fn reconcile(state: &ServerState, refs: Vec<PopupRef>) {
        let mut missing = BTreeMap::<String, Vec<String>>::new();
        let mut cancels = Vec::new();
        {
            let mut inner = state.remote.inner.lock().unwrap();
            inner.awaiting_adopted_reconcile = false;
            let mut resolutions = std::mem::take(&mut inner.adopted_resolutions);
            for r in refs {
                if !r.ui_key.starts_with("remote/")
                    || state
                        .registry
                        .remote_by_origin(&r.target_host, &r.origin_request_id)
                        .is_some()
                {
                    continue;
                }
                if let Some((resolved_ref, cancel)) =
                    resolutions.remove(&(r.target_host.clone(), r.origin_request_id.clone()))
                {
                    if resolved_ref == r {
                        if let Some(cancel) = cancel {
                            cancels.push(cancel);
                        }
                        continue;
                    }
                }
                missing
                    .entry(r.target_host.clone())
                    .or_default()
                    .push(r.origin_request_id.clone());
                inner
                    .retained
                    .insert((r.target_host.clone(), r.origin_request_id.clone()), r);
            }
        }
        for cancel in cancels {
            emit(state, cancel);
        }
        if let Some(g) = ios_gateway(state) {
            for (host, ids) in missing {
                let _ = g.remote_send(&host, &mx::RequestOutcomeGet { ids }).await;
            }
        }
    }
    pub(super) fn upsert(
        state: &Arc<ServerState>,
        host: &str,
        summary: &wire::RequestSummary,
        from_snapshot: bool,
    ) -> bool {
        let intent = state.exit_intent.lock().unwrap();
        let existing = state.registry.remote_by_origin(host, &summary.id);
        if existing.is_none() && !accepts_writes(state, *intent) {
            return false;
        }
        let restored = {
            let mut inner = state.remote.inner.lock().unwrap();
            inner
                .adopted_resolutions
                .remove(&(host.into(), summary.id.clone()));
            inner.retained.remove(&(host.into(), summary.id.clone()))
        };
        let (host_name, host_icon) = {
            let inner = state.remote.inner.lock().unwrap();
            let h = inner.hosts.get(host);
            let name = h
                .map(|h| h.name.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| host.into());
            let icon = h.and_then(|h| h.icon.clone());
            (name, icon)
        };
        let mirror = Mirror {
            request: restored.unwrap_or_else(|| PopupRef {
                ui_key: format!("remote/{}", uuid::Uuid::new_v4()),
                target_host: host.into(),
                origin_request_id: summary.id.clone(),
            }),
            sequence: existing
                .as_ref()
                .map_or_else(|| state.registry.reserve_sequence(), |e| e.sequence),
            host_name,
            host_icon,
            summary: summary.clone(),
            view: None,
            from_snapshot,
            draft_binding: None,
        };
        let entry = state.registry.insert_mirror(mirror);
        if existing.is_none() {
            entry.held.store(
                development_popup_enabled(&state.config_snapshot(), None, has_display()),
                Ordering::SeqCst,
            );
            drop(intent);
            Self::present(state, entry.clone());
        }
        let is_restored_pending = existing.is_some()
            && state
                .remote
                .inner
                .lock()
                .unwrap()
                .restored_pending_inbox
                .contains(&entry.request);
        let (in_inbox, accepted_by_inbox) = {
            let inbox = state.popup_inbox.lock().unwrap();
            if inbox.get(&entry.request.ui_key).is_some() {
                (true, true)
            } else if inbox.sender().is_none() {
                // No host is connected yet: preserve admission while restore or an adopted host is
                // waiting, without admitting while a connected legacy v6 host owns the slot.
                let waiting = state.recovery.as_ref().is_some_and(|r| r.is_restoring())
                    || inbox.adopted_waiting().is_some();
                (false, waiting)
            } else if inbox.v7_sender().is_some() {
                // Adopted v7 host authenticated (`connect_protocol`) but has not yet reached the
                // held-mirror enqueue loop in `handle_popup_host_v7`.
                (false, is_restored_pending)
            } else {
                // Connected legacy (v6) host cannot render remote requests.
                (false, false)
            }
        };
        if in_inbox && is_restored_pending {
            state
                .remote
                .inner
                .lock()
                .unwrap()
                .restored_pending_inbox
                .remove(&entry.request);
        }
        development_popup_enabled(&state.config_snapshot(), None, has_display())
            && accepted_by_inbox
            && entry.held.load(Ordering::SeqCst)
    }

    pub(super) fn present(state: &Arc<ServerState>, entry: Arc<RemoteEntry>) {
        if entry.held.load(Ordering::SeqCst)
            && development_popup_enabled(&state.config_snapshot(), None, has_display())
            && !inbox::dispatch_inbox_popup(InteractionEntry::Remote(entry.clone()), state)
        {
            entry.held.store(false, Ordering::SeqCst);
        }
        subs::broadcast_tray_state(state);
    }

    pub(super) fn body(state: &Arc<ServerState>, host: &str, view: &wire::RequestView) {
        if let Some(entry) = state.registry.remote_by_origin(host, &view.id) {
            entry.mirror.lock().unwrap().view = Some(view.clone());
            let generation = state
                .remote
                .inner
                .lock()
                .unwrap()
                .bodies
                .remove(&entry.request);
            if let Some(tx) = state
                .popup_inbox
                .lock()
                .unwrap()
                .v7_sender()
                .filter(|_| entry.held.load(Ordering::SeqCst))
            {
                let _ = tx.send(ServerMsg::Show(entry.show()));
            }
            let generation = generation.unwrap_or(0);
            emit(
                state,
                DesktopEvent::PopupBodyState {
                    request: entry.request.clone(),
                    generation,
                    status: ipc::BodyStatus::Ready,
                    view: Some(Box::new(view.clone())),
                    error: None,
                },
            );
        }
    }

    pub(super) fn resolved(state: &Arc<ServerState>, host: &str, outcome: &wire::ResolvedOutcome) {
        let (mirror, sent, request, cancel, direct_tx, buffered_cancel) = {
            let mut inner = state.remote.inner.lock().unwrap();
            inner
                .asset_links
                .retain(|_, (r, _)| r.target_host != host || r.origin_request_id != outcome.id);
            let sent = inner.take_sent(host, &outcome.id);
            let retained = inner.retained.remove(&(host.into(), outcome.id.clone()));
            let mirror = state.registry.remove_mirror(host, &outcome.id);
            let was_held = mirror
                .as_ref()
                .is_some_and(|e| e.held.load(Ordering::SeqCst))
                || retained.is_some();
            let request = mirror.as_ref().map(|e| e.request.clone()).or(retained);
            if let Some(req) = &request {
                inner.restored_pending_inbox.remove(req);
            }
            let keep_draft = matches!(
                outcome.cancel_reason.as_deref(),
                Some("caller_disconnected")
            );
            let cancel = request.as_ref().map(|req| DesktopEvent::Cancel {
                request: req.clone(),
                winner: outcome.by.clone(),
                this_desktop_won: outcome.this_desktop_won.unwrap_or(false),
                how: outcome.how.clone(),
                cancel_reason: outcome.cancel_reason.clone(),
                keep_draft,
            });
            // Coordinate mirror removal and Cancel delivery with `reconcile` under `inner` so a
            // late reconnect can neither miss `Cancel` nor resurrect a resolved ref in `retained`.
            let direct_tx = if cancel.is_some() {
                state.popup_inbox.lock().unwrap().v7_sender()
            } else {
                None
            };
            let mut buffered_cancel = false;
            if let (Some(req), Some(ev)) = (&request, &cancel) {
                if was_held && inner.awaiting_adopted_reconcile {
                    let buffered = direct_tx.is_none().then(|| ev.clone());
                    buffered_cancel = buffered.is_some();
                    inner.adopted_resolutions.insert(
                        (host.to_owned(), outcome.id.clone()),
                        (req.clone(), buffered),
                    );
                }
            }
            (mirror, sent, request, cancel, direct_tx, buffered_cancel)
        };
        if let Some(entry) = &mirror {
            Self::keep_history(state, entry, outcome, sent.as_ref());
        }
        if let (Some(request), Some(cancel)) = (request, cancel) {
            if let Some(tx) = direct_tx {
                let _ = tx.send(ServerMsg::DesktopV7(Box::new(cancel)));
            } else if !buffered_cancel {
                emit(state, cancel);
            }
            state.popup_inbox.lock().unwrap().remove(&request.ui_key);
            subs::broadcast_tray_state(state);
        }
    }

    /// Records a request another Mac asked in the history of this one, so the History window lists it beside the
    /// replies to this Mac's own. Only a request that was put in front of the user is, and only while the history
    /// is on.
    fn keep_history(
        state: &ServerState,
        entry: &RemoteEntry,
        outcome: &wire::ResolvedOutcome,
        sent: Option<&wire::AnswerSubmit>,
    ) {
        let limit = state.config_snapshot().general.history_limit();
        if limit == 0 || !entry.shown.load(Ordering::SeqCst) {
            return;
        }
        if let Some(kept) =
            crate::daemon::remote_history::entry(entry, outcome, sent, crate::history::now_ms())
        {
            crate::history::record(kept, limit);
        }
    }

    pub(super) fn hello(
        &self,
        peer: &crate::ios::multiplex::store::MacPeer,
        ack: &wire::HelloAck,
    ) -> Vec<String> {
        let mut inner = self.inner.lock().unwrap();
        let dropped = inner.drain_interject_for_host(&peer.host_id);
        let host = inner.hosts.entry(peer.host_id.clone()).or_default();
        host.name = peer.alias.clone().unwrap_or_else(|| ack.mac_name.clone());
        host.icon = peer
            .effective_icon()
            .or_else(|| {
                ack.mac_icon
                    .as_deref()
                    .and_then(crate::ios::device_icon::normalize)
            })
            .map(str::to_string);
        host.paused = peer.receive_paused;
        host.epoch = Some(ack.epoch.clone());
        host.caps = Some(ack.caps.clone());
        dropped
    }
    pub(super) fn update_peer(&self, peer: &crate::ios::multiplex::store::MacPeer) {
        let mut inner = self.inner.lock().unwrap();
        let host = inner.hosts.entry(peer.host_id.clone()).or_default();
        host.name = peer.alias.clone().unwrap_or_else(|| peer.name.clone());
        host.icon = peer.effective_icon().map(str::to_string);
    }
    pub(super) fn connection(&self, origin: &str, online: bool) -> Vec<String> {
        let mut inner = self.inner.lock().unwrap();
        inner.hosts.entry(origin.into()).or_default().online = online;
        if !online {
            inner.drain_interject_for_host(origin)
        } else {
            Vec::new()
        }
    }
    pub(super) fn agents(&self, origin: &str, agents: &[wire::AgentView]) {
        self.inner
            .lock()
            .unwrap()
            .hosts
            .entry(origin.into())
            .or_default()
            .agents = agents.to_vec();
    }
    pub(super) fn agents_for(&self, origin: &str) -> Option<Vec<wire::AgentView>> {
        self.inner
            .lock()
            .unwrap()
            .hosts
            .get(origin)
            .filter(|h| h.online)
            .map(|h| h.agents.clone())
    }
    pub(super) fn away(&self, origin: &str, state: &wire::AwayState) {
        self.inner
            .lock()
            .unwrap()
            .hosts
            .entry(origin.into())
            .or_default()
            .away = Some(state.clone());
    }
    pub(super) fn host_ids(&self) -> Vec<String> {
        self.inner.lock().unwrap().hosts.keys().cloned().collect()
    }
    /// Whether an edit of a mark or a title can be sent to `host` now: it is online and its AskHuman takes
    /// `session.edit`. `Err` says why not, for the window.
    pub(super) fn session_edit_ready(&self, host: &str, lang: Lang) -> Result<(), String> {
        let inner = self.inner.lock().unwrap();
        let Some(h) = inner.hosts.get(host) else {
            return Err(crate::i18n::tr(lang, "sessionEdit.notPaired").into());
        };
        if !h.online {
            return Err(crate::i18n::tr(lang, "sessionEdit.offline").into());
        }
        if !h.caps.as_ref().is_some_and(|caps| caps.session_marks) {
            return Err(crate::i18n::tr(lang, "sessionEdit.updateRequired").into());
        }
        Ok(())
    }
    /// Starts waiting for the answer of `host` to the edit `id`.
    pub(super) fn expect_session_edit(
        &self,
        host: &str,
        id: &str,
    ) -> tokio::sync::oneshot::Receiver<wire::SessionEditResult> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.inner
            .lock()
            .unwrap()
            .session_edit_replies
            .insert((host.to_owned(), id.to_owned()), tx);
        rx
    }
    pub(super) fn forget_session_edit(&self, host: &str, id: &str) {
        self.inner
            .lock()
            .unwrap()
            .session_edit_replies
            .remove(&(host.to_owned(), id.to_owned()));
    }
    /// The answer of `origin` to an edit: handed to the window that waits for it, if one still does.
    pub(super) fn session_edit_result(&self, origin: &str, result: &wire::SessionEditResult) {
        let waiting = self
            .inner
            .lock()
            .unwrap()
            .session_edit_replies
            .remove(&(origin.to_owned(), result.client_msg_id.clone()));
        if let Some(tx) = waiting {
            let _ = tx.send(result.clone());
        }
    }
    /// Paired Macs whose global away switch is on as last heard of, online or not. A Mac that has
    /// not reported its away state since this daemon started is not listed: nothing is known.
    pub(super) fn away_host_ids(&self) -> Vec<String> {
        self.inner
            .lock()
            .unwrap()
            .hosts
            .iter()
            .filter(|(_, h)| h.away.as_ref().is_some_and(|a| a.global.is_some()))
            .map(|(id, _)| id.clone())
            .collect()
    }
    pub(super) fn hosts(&self, broker_connected: bool) -> Vec<ipc::ConsoleHost> {
        self.inner
            .lock()
            .unwrap()
            .hosts
            .iter()
            .map(|(id, h)| ipc::ConsoleHost {
                host_id: id.clone(),
                host_name: if h.name.is_empty() {
                    id.clone()
                } else {
                    h.name.clone()
                },
                host_icon: h.icon.clone(),
                online: h.online,
                agents: json!(h.agents),
                away: h.away.as_ref().map(|a| json!(a)),
                receive_paused: h.paused,
                broker_connected,
                epoch: h.epoch.clone(),
                caps: h.caps.clone(),
                recent_projects: {
                    let mut seen = std::collections::HashSet::new();
                    h.agents
                        .iter()
                        .filter(|a| seen.insert(&a.project.key))
                        .map(|a| a.project.clone())
                        .collect()
                },
            })
            .collect()
    }
    pub(super) fn console_state(state: &Arc<ServerState>) -> DesktopEvent {
        subs::console_state_v7(state)
    }
    pub(super) fn set_paused(&self, origin: &str, paused: bool) {
        self.inner
            .lock()
            .unwrap()
            .hosts
            .entry(origin.into())
            .or_default()
            .paused = paused;
    }
    pub(super) fn set_name(&self, origin: &str, name: &str) {
        if !name.trim().is_empty() {
            self.inner
                .lock()
                .unwrap()
                .hosts
                .entry(origin.into())
                .or_default()
                .name = name.trim().to_string();
        }
    }
    pub(super) fn seed_peers(&self, peers: &[crate::ios::gateway::MacPeerView]) {
        let mut inner = self.inner.lock().unwrap();
        let active_ids: std::collections::HashSet<&str> =
            peers.iter().map(|p| p.host_id.as_str()).collect();
        inner.hosts.retain(|id, _| active_ids.contains(id.as_str()));
        for peer in peers {
            let h = inner.hosts.entry(peer.host_id.clone()).or_default();
            h.online = peer.hello_ready;
            h.name = peer.alias.clone().unwrap_or_else(|| peer.name.clone());
            h.icon = peer.effective_icon().map(str::to_string);
            h.paused = peer.receive_paused;
        }
    }
    pub(super) fn clear_hosts(state: &ServerState) {
        state.remote.inner.lock().unwrap().hosts.clear();
        Self::disconnect_asset_links(state, None);
    }
    pub(super) fn remove_host(state: &ServerState, origin: &str) {
        {
            let mut inner = state.remote.inner.lock().unwrap();
            inner.hosts.remove(origin);
            // Nothing is answered once the pairing is gone: the edits that wait for the Mac stop waiting.
            inner
                .session_edit_replies
                .retain(|(host, _), _| host != origin);
        }
        Self::disconnect_asset_links(state, Some(origin));
        super::ios_marks::forget(origin);
    }
    pub(super) fn tray_peers(&self) -> Vec<ipc::TrayMacPeerInfo> {
        self.inner
            .lock()
            .unwrap()
            .hosts
            .iter()
            .map(|(id, h)| ipc::TrayMacPeerInfo {
                host_id: id.clone(),
                name: if h.name.is_empty() {
                    id.clone()
                } else {
                    h.name.clone()
                },
                online: h.online,
                receive_paused: h.paused,
                mute_all: h.away.as_ref().and_then(|a| a.mute_all).unwrap_or(false),
                away: h.away.as_ref().is_some_and(|a| a.global.is_some()),
                away_since_ms: h
                    .away
                    .as_ref()
                    .and_then(|a| a.global.as_ref())
                    .map(|g| u64::try_from(g.since_ms).unwrap_or(0)),
            })
            .collect()
    }
    pub(super) fn publish_hosts(state: &Arc<ServerState>) {
        Self::publish_hosts_with(state, || Self::console_state(state));
    }
    pub(super) fn publish_hosts_with(
        state: &Arc<ServerState>,
        console_state: impl FnOnce() -> DesktopEvent,
    ) {
        if state.remote.events.receiver_count() > 0 {
            let _ = state.remote.events.send(console_state());
        }
        subs::broadcast_tray_state(state);
    }
    pub(super) fn reply(state: &Arc<ServerState>, r: RemoteReply<'_>) {
        let host = r.origin.to_owned();
        let op = r.body["clientMsgId"]
            .as_str()
            .or(r.body["reqId"].as_str())
            .unwrap_or_default()
            .to_owned();
        let b = r.body;
        let mut inner = state.remote.inner.lock().unwrap();
        let event = match r.message_type {
            wire::t::ANSWER_ACK | wire::t::CONFIRM_ACK => {
                let key = format!("{host}/{op}");
                let Some(request) = inner
                    .pending
                    .get(&key)
                    .and_then(DesktopOp::request)
                    .filter(|p| Some(p.origin_request_id.as_str()) == b["requestId"].as_str())
                    .cloned()
                else {
                    return;
                };
                let status = b["status"].as_str().unwrap_or("invalid");
                if matches!(
                    status,
                    "accepted" | "lost" | "expired" | "invalid" | "unresolved"
                ) {
                    let sent = inner.pending.remove(&key);
                    if status == "accepted" {
                        inner.keep_accepted(&host, &request.origin_request_id, sent);
                    }
                    inner.mark_withdrawn(key);
                }
                DesktopEvent::PopupSubmissionAck {
                    request,
                    client_msg_id: op,
                    status: status.into(),
                    this_desktop_won: status == "accepted",
                    winner: b["winner"].as_str().map(str::to_owned),
                    error: b["reason"].as_str().map(str::to_owned),
                }
            }
            wire::t::AWAY_STATE => {
                if let Some(tx) = inner.away_replies.remove(&(host, op)) {
                    let result = match b["error"].as_str() {
                        Some(e) => ipc::AwayResult::Failed(e.into()),
                        None => ipc::AwayResult::Applied(b.clone()),
                    };
                    let _ = tx.send(result);
                }
                return;
            }
            wire::t::WATCH_FRAME | wire::t::WATCH_CLOSED => DesktopEvent::ConsoleDetail {
                epoch: inner.hosts.get(&host).and_then(|h| h.epoch.clone()),
                seq: b["seq"].as_u64(),
                closed: r.message_type == wire::t::WATCH_CLOSED,
                host_id: host,
                agent_key: b["agentKey"].as_str().unwrap_or_default().into(),
                generation: b["generation"].as_u64().unwrap_or(0),
                frame: b.clone(),
            },
            wire::t::TASK_OPTIONS
            | wire::t::TASK_SKILLS
            | wire::t::TASK_TODOS
            | wire::t::TASK_STATUS => {
                let k = if r.message_type == wire::t::TASK_OPTIONS {
                    inner.options_reply_key(&host, b["reqId"].as_str())
                } else if op.is_empty() {
                    format!(
                        "{}/{}",
                        r.message_type,
                        b["workspaceId"].as_str().unwrap_or_default()
                    )
                } else {
                    op
                };
                let key = (host.clone(), k);
                let waiting = r.message_type == wire::t::TASK_STATUS
                    && matches!(b["stage"].as_str(), Some("accepted" | "launching"))
                    || r.message_type == wire::t::TASK_STATUS
                        && b["stage"] == "launched"
                        && b.get("agentKey").is_none();
                let correlation = if waiting {
                    inner.task.get(&key).cloned()
                } else {
                    inner.task.remove(&key)
                };
                let Some((op_id, generation, _)) = correlation else {
                    return;
                };
                DesktopEvent::TargetTaskResult {
                    host_id: host,
                    op_id,
                    generation,
                    body: b.clone(),
                }
            }
            wire::t::INTERJECT_CONSUMED => DesktopEvent::InterjectResult {
                host_id: host,
                op_id: String::new(),
                body: b.clone(),
            },
            wire::t::INTERJECT_ACK | wire::t::INTERJECT_STATE => {
                let key = (
                    host.clone(),
                    b["agentKey"].as_str().unwrap_or_default().into(),
                );
                DesktopEvent::InterjectResult {
                    host_id: host,
                    op_id: inner.finish_interject(key, op),
                    body: b.clone(),
                }
            }
            wire::t::UPLOAD_ACK => {
                if matches!(b["status"].as_str(), Some("complete" | "error")) {
                    inner.uploads.remove(&(
                        host.clone(),
                        b["uploadId"].as_str().unwrap_or_default().to_owned(),
                    ));
                }
                DesktopEvent::UploadResult {
                    host_id: host,
                    body: b.clone(),
                }
            }
            wire::t::TODO_LIST | wire::t::TODO_ACK | wire::t::TODO_CHANGED => {
                let k = if op.is_empty() {
                    b["id"].as_str().unwrap_or_default().into()
                } else {
                    op
                };
                let Some(waiters) = inner.todos.remove(&(host, k)) else {
                    return;
                };
                drop(inner);
                for (request, op_id) in waiters {
                    emit(
                        state,
                        DesktopEvent::PopupTodoResult {
                            request,
                            op_id,
                            body: b.clone(),
                        },
                    );
                }
                return;
            }
            _ => return,
        };
        drop(inner);
        emit(state, event);
    }
    pub(super) fn asset(
        state: &Arc<ServerState>,
        host: &str,
        id: &str,
        requested: Option<&str>,
        variant: Option<&str>,
        bytes: &[u8],
    ) {
        use base64::Engine as _;
        let key = (host.into(), id.into(), requested.map(str::to_owned));
        let (target, history_target) = {
            let mut inner = state.remote.inner.lock().unwrap();
            (inner.assets.remove(&key), inner.history_assets.remove(&key))
        };
        let encoded = (target.is_some() || history_target.is_some())
            .then(|| base64::engine::general_purpose::STANDARD.encode(bytes));
        for (request, index, generation) in target.into_iter().flatten() {
            emit(
                state,
                DesktopEvent::PopupAssetResult {
                    request,
                    index,
                    generation,
                    variant: variant.map(str::to_owned),
                    data: encoded.clone(),
                    error: None,
                },
            );
        }
        for (request, generation) in history_target.into_iter().flatten() {
            emit(
                state,
                DesktopEvent::PopupSessionHistoryAssetResult {
                    request,
                    asset_id: id.into(),
                    generation,
                    variant: variant.map(str::to_owned),
                    data: encoded.clone(),
                    error: None,
                },
            );
        }
    }
    pub(super) fn disconnect_asset_links(state: &ServerState, host: Option<&str>) {
        let pending: Vec<_> = state
            .remote
            .inner
            .lock()
            .unwrap()
            .asset_links
            .extract_if(|(origin, _), _| host.is_none_or(|id| origin == id))
            .map(|(_, target)| target)
            .collect();
        for (request, op_id) in pending {
            emit(
                state,
                DesktopEvent::PopupAssetLinkResult {
                    request,
                    op_id,
                    asset: None,
                    reason: Some("disconnected".into()),
                },
            );
        }
    }

    pub(super) fn asset_link(state: &ServerState, host: &str, link: &wire::AssetLink) {
        let target = state
            .remote
            .inner
            .lock()
            .unwrap()
            .asset_links
            .remove(&(host.into(), link.req_id.clone()));
        if let Some((request, op_id)) = target {
            emit(
                state,
                DesktopEvent::PopupAssetLinkResult {
                    request,
                    op_id,
                    asset: link.asset.clone(),
                    reason: link.reason.clone(),
                },
            );
        }
    }
    pub(super) fn session_history(
        state: &Arc<ServerState>,
        host: &str,
        page: &wire::SessionHistory,
    ) {
        let target = state
            .remote
            .inner
            .lock()
            .unwrap()
            .session_history
            .remove(&(host.into(), page.req_id.clone()));
        if let Some((request, op_id)) = target {
            emit(
                state,
                DesktopEvent::PopupSessionHistoryResult {
                    request,
                    op_id,
                    page: Some(page.clone()),
                    error: None,
                },
            );
        }
    }
    pub(super) fn transcript(state: &Arc<ServerState>, host: &str, page: &mx::TranscriptPage) {
        let generation = state
            .remote
            .inner
            .lock()
            .unwrap()
            .transcript
            .remove(&(host.into(), page.op_id.clone()));
        if let Some(generation) = generation {
            emit(
                state,
                DesktopEvent::TranscriptPage {
                    host_id: host.into(),
                    generation,
                    page: page.clone(),
                },
            );
        }
    }
    pub(super) fn busy(&self, registry: &RequestRegistry) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.active_control_writes > 0
            || !inner.retained.is_empty()
            || !inner.pending.is_empty()
            || registry
                .mirrors()
                .iter()
                .any(|e| e.held.load(Ordering::SeqCst))
    }
}

pub(super) fn fail_interject_waiters(
    state: &Arc<ServerState>,
    host: &str,
    op_ids: Vec<String>,
    reason: &str,
) {
    for op_id in op_ids {
        emit(
            state,
            DesktopEvent::OperationError {
                host_id: host.into(),
                op_id,
                error: reason.into(),
            },
        );
    }
}

pub(super) fn error(state: &Arc<ServerState>, host: &str, op: &str, reason: &str) {
    // A task request fails under the id its origin knows it by, but only the desktop operation that
    // asked can be told. Reason `timeout` is no answer: a create stays queued for its origin and may
    // still run, so the asker has to treat its outcome as unknown rather than as a failure.
    let asked = state
        .remote
        .inner
        .lock()
        .unwrap()
        .task
        .remove(&(host.to_owned(), op.to_owned()));
    if let Some((op_id, _generation, _)) = asked {
        emit(
            state,
            DesktopEvent::OperationError {
                host_id: host.into(),
                op_id,
                error: reason.into(),
            },
        );
        return;
    }
    let (submission, assets, history_assets, todos, session_history, asset_link) = {
        let mut inner = state.remote.inner.lock().unwrap();
        let sub_key = format!("{host}/{op}");
        let submission = inner
            .pending
            .remove(&sub_key)
            .and_then(|op| op.request().cloned());
        if submission.is_some() {
            inner.mark_withdrawn(sub_key);
        }
        let mut failed = Vec::new();
        inner.assets.retain(|(origin, id, variant), targets| {
            if origin != host || id != op {
                return true;
            }
            failed.extend(targets.drain(..).map(|target| (target, variant.clone())));
            false
        });
        let mut failed_history_assets = Vec::new();
        inner
            .history_assets
            .retain(|(origin, id, variant), targets| {
                if origin != host || id != op {
                    return true;
                }
                failed_history_assets
                    .extend(targets.drain(..).map(|target| (target, variant.clone())));
                false
            });
        let todos = inner
            .todos
            .remove(&(host.into(), op.into()))
            .unwrap_or_default();
        let session_history = inner.session_history.remove(&(host.into(), op.into()));
        (
            submission,
            failed,
            failed_history_assets,
            todos,
            session_history,
            inner.asset_links.remove(&(host.into(), op.into())),
        )
    };
    if let Some((request, op_id)) = asset_link {
        emit(
            state,
            DesktopEvent::PopupAssetLinkResult {
                request,
                op_id,
                asset: None,
                reason: Some(reason.into()),
            },
        );
        return;
    }
    if let Some(request) = submission {
        // Withdraw the unacknowledged popup submission from the durable peer outbox so the user
        // can safely edit or retry without a stale background reply racing ahead later.
        if let Some(g) = ios_gateway(state) {
            g.remote_withdraw_submission(host, op);
        }
        let status = if reason == "timeout" {
            "timeout"
        } else {
            "failed"
        };
        emit(
            state,
            DesktopEvent::PopupSubmissionAck {
                request,
                client_msg_id: op.into(),
                status: status.into(),
                this_desktop_won: false,
                winner: None,
                error: Some(reason.into()),
            },
        );
        return;
    }
    if !todos.is_empty() {
        for (request, op_id) in todos {
            emit(
                state,
                DesktopEvent::PopupTodoResult {
                    request,
                    op_id,
                    body: json!({ "error": reason }),
                },
            );
        }
        return;
    }
    if let Some((request, op_id)) = session_history {
        emit(
            state,
            DesktopEvent::PopupSessionHistoryResult {
                request,
                op_id,
                page: None,
                error: Some(reason.into()),
            },
        );
        return;
    }
    if !assets.is_empty() || !history_assets.is_empty() {
        for ((request, index, generation), variant) in assets {
            emit(
                state,
                DesktopEvent::PopupAssetResult {
                    request,
                    index,
                    generation,
                    variant,
                    data: None,
                    error: Some(reason.into()),
                },
            );
        }
        for ((request, generation), variant) in history_assets {
            emit(
                state,
                DesktopEvent::PopupSessionHistoryAssetResult {
                    request,
                    asset_id: op.into(),
                    generation,
                    variant,
                    data: None,
                    error: Some(reason.into()),
                },
            );
        }
        return;
    }
    if let Some(entry) = state.registry.remote_by_origin(host, op) {
        let generation = state
            .remote
            .inner
            .lock()
            .unwrap()
            .bodies
            .remove(&entry.request);
        if generation.is_some() || entry.mirror.lock().unwrap().view.is_none() {
            emit(
                state,
                DesktopEvent::PopupBodyState {
                    request: entry.request.clone(),
                    generation: generation.unwrap_or(0),
                    status: ipc::BodyStatus::Failed,
                    view: None,
                    error: Some(reason.into()),
                },
            );
            return;
        }
    }
    emit(
        state,
        DesktopEvent::OperationError {
            host_id: host.into(),
            op_id: op.into(),
            error: reason.into(),
        },
    );
}

impl RemoteBridge {
    pub(super) fn detach_for_stop(state: &ServerState) {
        Self::disconnect_asset_links(state, None);
        for mirror in state.registry.mirrors() {
            state
                .popup_inbox
                .lock()
                .unwrap()
                .remove(&mirror.request.ui_key);
            state.registry.remove_mirror(
                &mirror.request.target_host,
                &mirror.request.origin_request_id,
            );
        }
        let mut inner = state.remote.inner.lock().unwrap();
        inner.pending.clear();
        inner.accepted.clear();
        inner.retained.clear();
        inner.restored_pending_inbox.clear();
        inner.awaiting_adopted_reconcile = false;
        inner.adopted_resolutions.clear();
    }
    pub(super) fn unpaired(state: &Arc<ServerState>, host: &str) {
        Self::remove_host(state, host);
        {
            let mut inner = state.remote.inner.lock().unwrap();
            inner
                .pending
                .retain(|_, op| op.request().is_none_or(|r| r.target_host != host));
            inner.accepted.retain(|((h, _), _)| h != host);
            // Nothing is answered once the pairing is gone.
            inner.task.retain(|(h, _), _| h != host);
            inner.session_history.retain(|(h, _), _| h != host);
            inner.history_assets.retain(|(h, _, _), _| h != host);
        }
        for id in state.remote.held_ids(&state.registry, host) {
            Self::resolved(
                state,
                host,
                &wire::ResolvedOutcome {
                    this_desktop_won: Some(false),
                    id,
                    how: "cancelled".into(),
                    by: None,
                    cancel_reason: Some("unpaired".into()),
                    resolved_at_ms: now_ms() as i64,
                },
            );
        }
        Self::publish_hosts(state);
    }
}

pub(super) async fn popup_op(state: &Arc<ServerState>, op: &DesktopOp) -> Result<(), String> {
    let _admission = match state.recovery.as_ref() {
        Some(r) => Some(r.admit().await),
        None => None,
    };
    if state
        .recovery
        .as_ref()
        .is_some_and(|r| r.suspending.load(Ordering::SeqCst))
    {
        return Err("daemon is updating".into());
    }
    let r = op.request().ok_or("expected popup request")?;
    let host = &r.target_host;
    let entry = state
        .registry
        .remote_by_origin(host, &r.origin_request_id)
        .filter(|e| e.request == *r);
    if let DesktopOp::PopupAssetLinkCancel { op_id, .. } = op {
        let mut inner = state.remote.inner.lock().unwrap();
        let key = (host.clone(), op_id.clone());
        if inner
            .asset_links
            .get(&key)
            .is_some_and(|(request, _)| request == r)
        {
            inner.asset_links.remove(&key);
        }
        return Ok(());
    }
    if matches!(op, DesktopOp::PopupClosed { .. }) {
        let has_inflight_submission = {
            let mut inner = state.remote.inner.lock().unwrap();
            if entry.is_none() {
                let key = (host.clone(), r.origin_request_id.clone());
                if inner.retained.get(&key) != Some(r) {
                    return Err("unknown popup reference".into());
                }
                inner.retained.remove(&key);
            }
            inner.restored_pending_inbox.remove(r);
            inner.asset_links.retain(|_, (request, _)| request != r);
            inner.pending.values().any(|op| op.request() == Some(r))
        };
        if let Some(entry) = entry {
            entry.held.store(false, Ordering::SeqCst);
        }
        if let Some(g) = ios_gateway(state) {
            if has_inflight_submission {
                g.remote_release_popup(host, &r.origin_request_id);
            } else {
                g.remote_withdraw_request(host, &r.origin_request_id);
            }
        }
        state.popup_inbox.lock().unwrap().remove(&r.ui_key);
        subs::broadcast_tray_state(state);
        return Ok(());
    }
    let entry = entry.ok_or("waiting for Origin reconciliation")?;
    if let DesktopOp::PopupLoadCancel { generation, .. } = op {
        let mut inner = state.remote.inner.lock().unwrap();
        if inner.bodies.get(r) == Some(generation) {
            inner.bodies.remove(r);
        }
        inner.assets.retain(|_, targets| {
            targets.retain(|(form, _, gen)| form != r || gen != generation);
            !targets.is_empty()
        });
        inner.history_assets.retain(|_, targets| {
            targets.retain(|(form, gen)| form != r || gen != generation);
            !targets.is_empty()
        });
        return Ok(());
    }
    if matches!(op, DesktopOp::PopupSeen { .. }) {
        entry.shown.store(true, Ordering::SeqCst);
        let g = ios_gateway(state).ok_or("gateway unavailable")?;
        return g
            .remote_send(
                host,
                &wire::RequestSeen {
                    request_id: r.origin_request_id.clone(),
                },
            )
            .await;
    }
    let g = ios_gateway(state).ok_or("gateway unavailable")?;
    let view = entry.mirror.lock().unwrap().view.clone();
    let id = r.origin_request_id.clone();
    match op {
        DesktopOp::PopupBodyGet { generation, .. } => {
            if view.is_some() {
                emit(
                    state,
                    DesktopEvent::PopupBodyState {
                        request: r.clone(),
                        generation: *generation,
                        status: ipc::BodyStatus::Ready,
                        view: view.map(Box::new),
                        error: None,
                    },
                );
                Ok(())
            } else {
                state
                    .remote
                    .inner
                    .lock()
                    .unwrap()
                    .bodies
                    .insert(r.clone(), *generation);
                emit(
                    state,
                    DesktopEvent::PopupBodyState {
                        request: r.clone(),
                        generation: *generation,
                        status: ipc::BodyStatus::Loading,
                        view: None,
                        error: None,
                    },
                );
                if let Err(reason) = g
                    .remote_send(
                        host,
                        &wire::RequestGet {
                            request_id: id.clone(),
                        },
                    )
                    .await
                {
                    error(state, host, &id, &reason);
                }
                Ok(())
            }
        }
        DesktopOp::PopupAssetLinkGet {
            op_id,
            asset_id,
            ref_key,
            image,
            ..
        } => {
            state
                .remote
                .inner
                .lock()
                .unwrap()
                .asset_links
                .insert((host.clone(), op_id.clone()), (r.clone(), op_id.clone()));
            let get = wire::AssetLinkGet {
                req_id: op_id.clone(),
                asset_id: asset_id.clone(),
                ref_key: ref_key.clone(),
                image: *image,
            };
            if let Err(reason) = g.remote_send(host, &get).await {
                RemoteBridge::asset_link(
                    state,
                    host,
                    &wire::AssetLink {
                        req_id: get.req_id,
                        asset: None,
                        reason: Some(reason),
                    },
                );
            }
            Ok(())
        }
        DesktopOp::PopupAssetGet {
            asset_id,
            index,
            generation,
            variant,
            ..
        } => {
            // Origin checks the asset registry, including files granted by asset.link.
            let resolved_asset_id = asset_id
                .as_deref()
                .or_else(|| {
                    view.as_ref()
                        .and_then(|v| v.remote_asset_at(*index))
                        .map(|a| a.asset_id.as_str())
                })
                .filter(|id| !id.is_empty())
                .ok_or("unknown request attachment")?;
            let key = (host.clone(), resolved_asset_id.to_owned(), variant.clone());
            let target = (r.clone(), *index, *generation);
            {
                let mut inner = state.remote.inner.lock().unwrap();
                let waiting = inner.assets.entry(key.clone()).or_default();
                if !waiting.is_empty() {
                    if !waiting.contains(&target) {
                        waiting.push(target);
                    }
                    return Ok(());
                }
                waiting.push(target);
            }
            let sent = g
                .remote_send(
                    host,
                    &wire::AssetGet {
                        asset_id: resolved_asset_id.to_owned(),
                        from: 0,
                        count: 1,
                        variant: variant.clone(),
                    },
                )
                .await;
            if let Err(reason) = sent {
                error(state, host, resolved_asset_id, &reason);
            }
            Ok(())
        }
        DesktopOp::PopupUploadBegin { upload, .. }
            if upload.scope.request_id.as_deref() == Some(&id)
                && upload.scope.agent_key.is_none()
                && upload.scope.task_id.is_none() =>
        {
            state
                .remote
                .inner
                .lock()
                .unwrap()
                .uploads
                .insert((host.clone(), upload.upload_id.clone()), r.clone());
            g.remote_send(host, upload).await
        }
        DesktopOp::PopupUploadChunk {
            upload_id,
            index,
            data,
            ..
        } => {
            use base64::Engine as _;
            if state
                .remote
                .inner
                .lock()
                .unwrap()
                .uploads
                .get(&(host.clone(), upload_id.clone()))
                != Some(r)
            {
                return Err("unknown request upload".into());
            }
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data)
                .map_err(|e| e.to_string())?;
            g.remote_upload_chunk(host, upload_id, *index, bytes).await
        }
        DesktopOp::PopupUploadCancel { upload_id, .. } => {
            if state
                .remote
                .inner
                .lock()
                .unwrap()
                .uploads
                .remove(&(host.clone(), upload_id.clone()))
                .as_ref()
                != Some(r)
            {
                return Err("unknown request upload".into());
            }
            g.remote_send(
                host,
                &wire::UploadCancel {
                    upload_id: upload_id.clone(),
                },
            )
            .await
        }
        DesktopOp::PopupTodosGet { op_id, .. } => {
            let project = crate::ios::todos_view::project_id(
                &entry.mirror.lock().unwrap().summary.project.key,
            );
            let key = (host.clone(), project.clone());
            {
                let mut inner = state.remote.inner.lock().unwrap();
                let waiters = inner.todos.entry(key.clone()).or_default();
                waiters.push((r.clone(), op_id.clone()));
                if waiters.len() > 1 {
                    return Ok(());
                }
            }
            let sent = g
                .remote_send(host, &wire::TodoListGet { id: project })
                .await;
            if let Err(e) = &sent {
                let waiters = state
                    .remote
                    .inner
                    .lock()
                    .unwrap()
                    .todos
                    .remove(&key)
                    .unwrap_or_default();
                for (request, op_id) in waiters {
                    emit(
                        state,
                        DesktopEvent::PopupTodoResult {
                            request,
                            op_id,
                            body: json!({"error": e}),
                        },
                    );
                }
            }
            sent
        }
        DesktopOp::PopupTodoOp { operation, .. } => {
            if operation.id
                != crate::ios::todos_view::project_id(
                    &entry.mirror.lock().unwrap().summary.project.key,
                )
            {
                return Err("different todo project".into());
            }
            state.remote.inner.lock().unwrap().todos.insert(
                (host.clone(), operation.client_msg_id.clone()),
                vec![(r.clone(), operation.client_msg_id.clone())],
            );
            g.remote_send(host, operation).await
        }
        DesktopOp::PopupSessionHistoryGet {
            op_id,
            before_ms,
            before_id,
            limit,
            ..
        } => {
            let Some(view) = view.as_ref() else {
                emit(
                    state,
                    DesktopEvent::PopupSessionHistoryResult {
                        request: r.clone(),
                        op_id: op_id.clone(),
                        page: None,
                        error: Some("waiting for the complete request from Origin".into()),
                    },
                );
                return Ok(());
            };
            let Some(agent_key) = view
                .agent_key
                .as_deref()
                .map(str::trim)
                .filter(|key| !key.is_empty())
            else {
                emit(
                    state,
                    DesktopEvent::PopupSessionHistoryResult {
                        request: r.clone(),
                        op_id: op_id.clone(),
                        page: Some(wire::SessionHistory::empty(op_id, "")),
                        error: None,
                    },
                );
                return Ok(());
            };
            let key = (host.clone(), op_id.clone());
            state
                .remote
                .inner
                .lock()
                .unwrap()
                .session_history
                .insert(key.clone(), (r.clone(), op_id.clone()));
            let get = wire::SessionHistoryGet {
                req_id: op_id.clone(),
                agent_key: agent_key.to_string(),
                before_ms: *before_ms,
                before_id: before_id.clone(),
                limit: (*limit).clamp(1, wire::SESSION_HISTORY_PAGE_MAX as u32),
                pictures: true,
                inline_assets: true,
                refs: true,
                // Preserve `agent-ref` links and pinned `kind == "agent"` sidecars for Desktop MarkdownContent chips.
                agent_refs: true,
            };
            let sent = g.remote_send(host, &get).await;
            if let Err(reason) = &sent {
                if let Some((request, op_id)) = state
                    .remote
                    .inner
                    .lock()
                    .unwrap()
                    .session_history
                    .remove(&key)
                {
                    emit(
                        state,
                        DesktopEvent::PopupSessionHistoryResult {
                            request,
                            op_id,
                            page: None,
                            error: Some(reason.clone()),
                        },
                    );
                }
            }
            sent
        }
        DesktopOp::PopupSessionHistoryAssetGet {
            asset_id,
            generation,
            variant,
            ..
        } => {
            if asset_id.trim().is_empty() {
                return Err("unknown history asset".into());
            }
            let key = (host.clone(), asset_id.clone(), variant.clone());
            let target = (r.clone(), *generation);
            {
                let mut inner = state.remote.inner.lock().unwrap();
                let waiting = inner.history_assets.entry(key.clone()).or_default();
                if !waiting.is_empty() {
                    if !waiting.contains(&target) {
                        waiting.push(target);
                    }
                    return Ok(());
                }
                waiting.push(target);
            }
            let sent = g
                .remote_send(
                    host,
                    &wire::AssetGet {
                        asset_id: asset_id.clone(),
                        from: 0,
                        count: 1,
                        variant: variant.clone(),
                    },
                )
                .await;
            if let Err(reason) = sent {
                error(state, host, asset_id, &reason);
            }
            Ok(())
        }
        DesktopOp::PopupAnswer { submission, .. }
            if submission.request_id == id
                && (submission.action == "cancel"
                    || view.as_ref().is_some_and(|v| v.ask.is_some())) =>
        {
            persist_submission(
                state,
                op,
                host,
                &submission.client_msg_id,
                g.remote_send(host, submission),
            )
            .await
        }
        DesktopOp::PopupConfirm { submission, .. }
            if submission.request_id == id
                && (submission.dismiss || view.as_ref().is_some_and(|v| v.confirm.is_some())) =>
        {
            persist_submission(
                state,
                op,
                host,
                &submission.client_msg_id,
                g.remote_send(host, submission),
            )
            .await
        }
        _ => Err("submission does not match a ready remote form".into()),
    }
}

pub(super) async fn persist_submission(
    state: &Arc<ServerState>,
    op: &DesktopOp,
    host: &str,
    id: &str,
    send: impl std::future::Future<Output = Result<(), String>>,
) -> Result<(), String> {
    let key = format!("{host}/{id}");
    let inserted = {
        use std::collections::btree_map::Entry;
        let mut inner = state.remote.inner.lock().unwrap();
        if inner.is_withdrawn(&key) {
            return Err("submission already timed out or cancelled".into());
        }
        match inner.pending.entry(key.clone()) {
            Entry::Vacant(slot) => {
                slot.insert(op.clone());
                true
            }
            Entry::Occupied(slot) if json!(slot.get()) == json!(op) => false,
            _ => return Err("conflicting submission id".into()),
        }
    };
    let result = send.await;
    if inserted && result.is_err() {
        state.remote.inner.lock().unwrap().pending.remove(&key);
    }
    result
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
struct AcceptedAnswer {
    host: String,
    request_id: String,
    submission: wire::AnswerSubmit,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) struct MultiplexCheckpoint {
    version: u32,
    generation: u64,
    mirrors: Vec<Mirror>,
    held_forms: Vec<PopupRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    shown_forms: Vec<PopupRef>,
    draft_bindings: BTreeMap<String, crate::history::DraftKey>,
    pending_submissions: BTreeMap<String, DesktopOp>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    accepted_answers: Vec<AcceptedAnswer>,
}
impl RemoteBridge {
    pub(super) fn checkpoint(&self, state: &ServerState) -> MultiplexCheckpoint {
        let (mut held_forms, pending_submissions, accepted_answers) = {
            let inner = self.inner.lock().unwrap();
            let mut retained: Vec<_> = inner.retained.values().cloned().collect();
            retained.sort_by(|a, b| {
                (&a.target_host, &a.origin_request_id, &a.ui_key).cmp(&(
                    &b.target_host,
                    &b.origin_request_id,
                    &b.ui_key,
                ))
            });
            let accepted = inner
                .accepted
                .iter()
                .map(|((host, request_id), submission)| AcceptedAnswer {
                    host: host.clone(),
                    request_id: request_id.clone(),
                    submission: submission.clone(),
                })
                .collect();
            (retained, inner.pending.clone(), accepted)
        };
        let mut shown_forms = Vec::new();
        let mut draft_bindings = BTreeMap::new();
        let mut entries = state.registry.mirrors();
        entries
            .sort_by(|a, b| (a.sequence, &a.request.ui_key).cmp(&(b.sequence, &b.request.ui_key)));
        let mirrors = entries
            .iter()
            .map(|entry| {
                if entry.held.load(Ordering::SeqCst) {
                    held_forms.push(entry.request.clone());
                    if let Some(key) = entry.show().draft_key {
                        draft_bindings.insert(entry.request.ui_key.clone(), key);
                    }
                }
                if entry.shown.load(Ordering::SeqCst) {
                    shown_forms.push(entry.request.clone());
                }
                entry.mirror.lock().unwrap().clone()
            })
            .collect();
        MultiplexCheckpoint {
            version: 1,
            generation: state
                .popup_inbox
                .lock()
                .unwrap()
                .generation()
                .unwrap_or_default(),
            mirrors,
            held_forms,
            shown_forms,
            draft_bindings,
            pending_submissions,
            accepted_answers,
        }
    }
    /// Hydrates checkpointed remote mirrors and submission tracking synchronously before the iOS
    /// gateway starts, so its first `HELLO` already carries every restored request id. UI
    /// presentation runs later in [`Self::present_restored`] once any kept popup host is adopted.
    pub(super) fn restore_state(
        state: &ServerState,
        checkpoint: MultiplexCheckpoint,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(checkpoint.version == 1, "unsupported multiplex checkpoint");
        state
            .popup_inbox
            .lock()
            .unwrap()
            .restore_generation(checkpoint.generation);
        {
            let mut inner = state.remote.inner.lock().unwrap();
            inner.restored_generation = Some(checkpoint.generation);
            inner.restored_pending_inbox.clear();
            inner.awaiting_adopted_reconcile = !checkpoint.held_forms.is_empty();
            inner.adopted_resolutions.clear();
            inner.pending = checkpoint.pending_submissions;
            let skip = checkpoint
                .accepted_answers
                .len()
                .saturating_sub(MAX_ACCEPTED_ANSWERS);
            inner.accepted = checkpoint
                .accepted_answers
                .into_iter()
                .skip(skip)
                .map(|item| ((item.host, item.request_id), item.submission))
                .collect();
        }
        let mut restored_held = Vec::new();
        for mut mirror in checkpoint.mirrors {
            if let Some(binding) = checkpoint.draft_bindings.get(&mirror.request.ui_key) {
                mirror.draft_binding = Some(binding.clone());
            }
            let held = checkpoint.held_forms.contains(&mirror.request);
            let shown = checkpoint.shown_forms.contains(&mirror.request);
            let entry = state.registry.insert_mirror(mirror);
            entry.held.store(held, Ordering::SeqCst);
            entry.shown.store(shown, Ordering::SeqCst);
            if held {
                restored_held.push(entry.request.clone());
            }
        }
        let mut inner = state.remote.inner.lock().unwrap();
        inner.restored_pending_inbox.extend(restored_held);
        for r in checkpoint.held_forms {
            if state
                .registry
                .remote_by_origin(&r.target_host, &r.origin_request_id)
                .is_none()
            {
                inner
                    .retained
                    .insert((r.target_host.clone(), r.origin_request_id.clone()), r);
            }
        }
        Ok(())
    }

    /// Presents restored `held` mirrors once `popup/host` adoption has completed.
    pub(super) fn present_restored(state: &Arc<ServerState>) {
        let generation = state
            .remote
            .inner
            .lock()
            .unwrap()
            .restored_generation
            .take();
        let has_live_v7_or_waiting = {
            let mut inbox = state.popup_inbox.lock().unwrap();
            if let Some(generation) = generation {
                inbox.restore_generation(generation);
            }
            inbox.adopted_waiting().is_some() || inbox.v7_sender().is_some()
        };
        if !has_live_v7_or_waiting {
            let mut inner = state.remote.inner.lock().unwrap();
            inner.awaiting_adopted_reconcile = false;
            inner.adopted_resolutions.clear();
            inner.restored_pending_inbox.clear();
        }
        let mut entries = state.registry.mirrors();
        entries
            .sort_by(|a, b| (a.sequence, &a.request.ui_key).cmp(&(b.sequence, &b.request.ui_key)));
        for entry in entries {
            if entry.held.load(Ordering::SeqCst) {
                Self::present(state, entry);
            }
        }
    }
}

#[cfg(test)]
mod broadcast_tests {
    use super::*;

    #[tokio::test]
    async fn disconnected_document_links_wake_only_the_affected_popup_waiters() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        {
            let mut inbox = state.popup_inbox.lock().unwrap();
            let lease = inbox.start().unwrap();
            inbox
                .connect_protocol(&lease.token, tx, ipc::PROTOCOL_VERSION)
                .unwrap();
        }
        assert!(matches!(
            rx.try_recv().unwrap(),
            ServerMsg::PopupHostAccepted { .. }
        ));
        let request = |host: &str| PopupRef {
            target_host: host.into(),
            ui_key: format!("remote/{host}"),
            origin_request_id: "ask".into(),
        };
        for host in ["first", "second"] {
            state
                .remote
                .inner
                .lock()
                .unwrap()
                .asset_links
                .insert((host.into(), "link".into()), (request(host), "link".into()));
        }
        RemoteBridge::disconnect_asset_links(&state, Some("first"));
        let ServerMsg::DesktopV7(event) = rx.try_recv().unwrap() else {
            panic!("expected popup event")
        };
        assert!(matches!(*event, DesktopEvent::PopupAssetLinkResult {
            request: r, op_id, asset: None, reason: Some(reason),
        } if r == request("first") && op_id == "link" && reason == "disconnected"));
        assert_eq!(state.remote.inner.lock().unwrap().asset_links.len(), 1);
        popup_op(
            &state,
            &DesktopOp::PopupAssetLinkCancel {
                request: request("second"),
                op_id: "link".into(),
            },
        )
        .await
        .unwrap();
        assert!(state.remote.inner.lock().unwrap().asset_links.is_empty());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn interject_replies_match_overlapping_queries_and_ignore_consumption() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let mut events = state.remote.events.subscribe();
        let key = ("mac".to_owned(), "claude:s1".to_owned());
        let enqueue = || {
            let now = std::time::Instant::now();
            state.remote.inner.lock().unwrap().interject.insert(
                key.clone(),
                VecDeque::from([("preview".into(), now), ("editor".into(), now)]),
            );
        };
        let mut reply = |message_type, body, expected: &str| {
            RemoteBridge::reply(
                &state,
                RemoteReply {
                    origin: "mac",
                    message_type,
                    body: &body,
                },
            );
            let DesktopEvent::InterjectResult {
                op_id,
                body: actual,
                ..
            } = events.try_recv().unwrap()
            else {
                panic!("expected interjection result")
            };
            assert_eq!(op_id, expected);
            assert_eq!(actual, body);
        };
        enqueue();
        reply(
            wire::t::INTERJECT_CONSUMED,
            json!({"agentKey":"claude:s1"}),
            "",
        );
        assert_eq!(state.remote.inner.lock().unwrap().interject[&key].len(), 2);
        reply(
            wire::t::INTERJECT_STATE,
            json!({"agentKey":"claude:s1","clientMsgId":"editor","text":"draft"}),
            "editor",
        );
        reply(
            wire::t::INTERJECT_STATE,
            json!({"agentKey":"claude:s1","clientMsgId":"preview","text":"draft and reply"}),
            "preview",
        );
        assert!(state.remote.inner.lock().unwrap().interject.is_empty());

        // Peer disconnect drops abandoned legacy FIFO waiters and emits OperationError for each.
        enqueue();
        let mut disconnect_events = state.remote.events.subscribe();
        let dropped = state.remote.connection("mac", false);
        assert_eq!(dropped, vec!["preview".to_string(), "editor".to_string()]);
        fail_interject_waiters(&state, "mac", dropped, "Origin disconnected");
        assert!(state.remote.inner.lock().unwrap().interject.is_empty());
        for expected in ["preview", "editor"] {
            let DesktopEvent::OperationError { host_id, op_id, .. } =
                disconnect_events.try_recv().unwrap()
            else {
                panic!("expected operation error on disconnect")
            };
            assert_eq!((host_id.as_str(), op_id.as_str()), ("mac", expected));
        }
        // Drain the two OperationError events from the main receiver before testing reply().
        let _ = reply;
        let _ = events.try_recv().unwrap();
        let _ = events.try_recv().unwrap();
        let mut reply = |message_type, body, expected: &str| {
            RemoteBridge::reply(
                &state,
                RemoteReply {
                    origin: "mac",
                    message_type,
                    body: &body,
                },
            );
            let DesktopEvent::InterjectResult {
                op_id,
                body: actual,
                ..
            } = events.try_recv().unwrap()
            else {
                panic!("expected interjection result")
            };
            assert_eq!(op_id, expected);
            assert_eq!(actual, body);
        };

        // Expired legacy FIFO waiters are purged so an abandoned lost reply cannot steal a fresh one.
        let stale = std::time::Instant::now()
            .checked_sub(LEGACY_INTERJECT_TTL + std::time::Duration::from_secs(1))
            .unwrap();
        let fresh = std::time::Instant::now();
        state.remote.inner.lock().unwrap().interject.insert(
            key.clone(),
            VecDeque::from([("lost".into(), stale), ("fresh".into(), fresh)]),
        );
        reply(
            wire::t::INTERJECT_STATE,
            json!({"agentKey":"claude:s1","text":"fresh reply"}),
            "fresh",
        );
        assert!(state.remote.inner.lock().unwrap().interject.is_empty());

        enqueue();
        reply(
            wire::t::INTERJECT_CONSUMED,
            json!({"agentKey":"claude:s1"}),
            "",
        );
        reply(
            wire::t::INTERJECT_STATE,
            json!({"agentKey":"claude:s1","text":"draft and reply"}),
            "preview",
        );
        reply(
            wire::t::INTERJECT_STATE,
            json!({"agentKey":"claude:s1","text":"draft"}),
            "editor",
        );
        assert!(state.remote.inner.lock().unwrap().interject.is_empty());
    }

    #[tokio::test]
    async fn agent_broadcast_reaches_both_consoles_and_the_tray_once() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state.config.lock().unwrap().channels.ios.mac_name = "Local".into();
        state.remote.set_name("peer", "Peer");
        state
            .agents
            .upsert_working(AgentKind::Dsh, "sample", None, None);
        state.interject.submit("sample", "pending", vec![]);
        let (agent_tx, mut desktop) = tokio::sync::mpsc::unbounded_channel();
        state.agent_subs.lock().unwrap().push(agent_tx);
        let (tray_tx, mut tray) = tokio::sync::mpsc::unbounded_channel();
        state.tray_subs.lock().unwrap().push(tray_tx);
        let mut events = state.remote.events.subscribe();

        broadcast_agents_state(&state);
        let ServerMsg::AgentsState { agents, .. } = desktop.try_recv().unwrap() else {
            panic!("missing agent snapshot")
        };
        assert_eq!(agents[0]["pendingInterject"], true);
        let DesktopEvent::ConsoleState { hosts } = events.try_recv().unwrap() else {
            panic!("missing console snapshot")
        };
        assert_eq!(hosts[0].host_id, "local");
        assert_eq!(hosts[0].agents, agents);
        assert_eq!(hosts[1].host_id, "peer");
        assert!(desktop.try_recv().is_err());
        assert!(events.try_recv().is_err());

        // Dropping the state closes the tray channel once every spawned broadcast finishes.
        drop(state);
        assert!(matches!(
            tray.recv().await,
            Some(ServerMsg::TrayState { .. })
        ));
        assert!(tray.recv().await.is_none());
    }

    #[test]
    fn v7_only_broadcasts_and_reconnects_read_current_local_state() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state.config.lock().unwrap().channels.ios.mac_name = "Local".into();
        RemoteBridge::publish_hosts_with(&state, || panic!("no subscribers"));
        let mut events = state.remote.events.subscribe();
        state
            .agents
            .upsert_working(AgentKind::Dsh, "sample", None, None);
        broadcast_agents_state(&state);
        let DesktopEvent::ConsoleState { hosts } = events.try_recv().unwrap() else {
            panic!("missing console snapshot")
        };
        assert_eq!(hosts[0].agents[0]["sessionId"], "sample");
        drop(events);
        state.agents.forget_session(AgentKind::Dsh, "sample");
        let DesktopEvent::ConsoleState { hosts } = RemoteBridge::console_state(&state) else {
            panic!("missing reconnect snapshot")
        };
        assert_eq!(hosts[0].agents, json!([]));
    }
}
