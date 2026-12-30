//! Request-scoped state and IPC bridge for the instance's single popup window.

use crate::history::DraftKey;
use crate::ipc::{ClientMsg, ServerMsg, ShowPayload};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{mpsc::UnboundedSender, oneshot, Notify};
use tokio::time::Instant;

/// Native window size for a CSS workspace extent. Linux page scale is applied the same way
/// as cold-start window creation so a mode switch lands on the same pixels.
fn workspace_window_size(app: &AppHandle, workspace: (f64, f64)) -> (f64, f64) {
    super::popup_size::platform_window_size(
        workspace,
        super::page_scale_for(app),
        cfg!(target_os = "linux"),
    )
    .unwrap_or(workspace)
}

/// How long the host holds still for the draft of a card whose caller went away (spec
/// `popup-draft-on-cancel` D5/D6): from the moment the card closed. The page reads the card the
/// instant it hears of the close and the history takes the draft within milliseconds, so this is a
/// bound on a page that never answers, not an expected wait. Past it the draft counts as given up,
/// so one lost reply cannot stall the host, or a later card, twice.
const DRAFT_SETTLE: Duration = Duration::from_secs(3);
/// Upper bound on waiting for a remote Mac submission acknowledgement while the local daemon is
/// not mid-update. Slightly exceeds `peer_client::SUBMISSION_TIMEOUT_MS` (30s) so the daemon's
/// structured timeout event arrives first, while guaranteeing the popup can never hang forever.
const REMOTE_SUBMIT_FALLBACK_TIMEOUT: Duration = Duration::from_secs(35);

type SubmissionReply = oneshot::Sender<Result<(), String>>;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CompletionFeedback {
    Sent,
    Submitted,
    Cancelled,
}
struct PendingSubmission {
    reply: Option<SubmissionReply>,
    completion: Option<CompletionFeedback>,
}
/// A card that closed because its caller went away: the page is reading what it held and the host
/// is keeping it in the history (spec `popup-draft-on-cancel` D5).
struct PendingDraft {
    key: DraftKey,
    since: Instant,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Terminal {
    request_id: String,
    winner: String,
    this_desktop_won: bool,
    cancel_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    completion: Option<CompletionFeedback>,
    /// The page should read what this card held and hand it back (`popup_inbox_draft`) before the
    /// card goes. Absent for every other way a request ends.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    keep_draft: bool,
}
#[derive(Default)]
struct Inner {
    persistent: bool,
    preferred_persistent: bool,
    inbox_pinned: bool,
    inbox_visible: bool,
    folded_rows: Vec<Vec<String>>,
    raise_on_ask: bool,
    system_notifications: bool,
    new_task_supported: bool,
    frontend_ready: bool,
    settings_open: bool,
    pending_settings: Option<String>,
    updating: bool,
    outdated: bool,
    reloading: Option<String>,
    reload_handoff: Option<super::popup_reload::LoadedHandoff>,
    reloaded_from_handoff: bool,
    reload_focus_pending: bool,
    pin_preference: bool,
    requests: HashMap<String, ShowPayload>,
    terminal: HashSet<String>,
    active: Option<String>,
    /// The other requests on the active one's page (a session's notes shown together): while the
    /// page is open they are as current as `active` is, so each card on it can preview and open
    /// its own attachments.
    page: HashSet<String>,
    submissions: HashMap<String, PendingSubmission>,
    presented: bool,
    /// The next expanded layout after entering persistent mode must adopt the workspace size.
    /// The live frame is still the classic answer column until that transaction runs.
    adopt_workspace_frame: bool,
    launch_ids: HashMap<String, String>,
    focus: Option<String>,
    cycle: u64,
    arrival: u64,
    drafts: HashMap<String, PendingDraft>,
    /// Waiter resolved once the daemon acknowledges idle settlement for a Classic test popup.
    idle_ack: Option<oneshot::Sender<bool>>,
}
fn quiet_note(request: &ShowPayload) -> bool {
    request
        .interaction
        .ask()
        .is_some_and(|ask| ask.r#async && !ask.note_alert)
}

impl Inner {
    /// Before the first snapshot the page will read the result there. Afterward it needs an event.
    fn set_task_support(&mut self, supported: bool) -> bool {
        let changed = std::mem::replace(&mut self.new_task_supported, supported) != supported;
        changed && self.frontend_ready
    }

    fn settle_mode(&mut self) -> Option<bool> {
        if self.settings_open
            || !self.requests.is_empty()
            || self.persistent == self.preferred_persistent
        {
            return None;
        }
        self.persistent = self.preferred_persistent;
        self.adopt_workspace_frame = self.persistent;
        Some(self.persistent)
    }

    fn visible_pin(&self) -> bool {
        self.persistent && self.inbox_visible && self.inbox_pinned
    }

    fn insert(&mut self, show: ShowPayload) -> bool {
        if self.terminal.contains(&show.request_id) {
            return false;
        }
        self.requests.insert(show.request_id.clone(), show);
        true
    }
    fn set_session_title(&mut self, id: &str, title: &str) -> bool {
        let Some(show) = self.requests.get_mut(id) else {
            return false;
        };
        if title.trim().is_empty() {
            return false;
        }
        show.agent_session_title = Some(title.to_string());
        true
    }
    /// The tests' shorthand for a card that ends with no draft to keep.
    #[cfg(test)]
    fn finish(&mut self, id: &str, winner: &str) -> Option<Terminal> {
        self.finish_with(id, winner, false)
    }
    /// `keep_draft`: the caller went away, so what the card held is to be kept. Only a card that
    /// names its question (`draft_key`: an Ask, not a permission card) can have a draft; it is
    /// remembered as pending until `settle_draft` or until `DRAFT_SETTLE` has passed.
    #[cfg(test)]
    fn finish_with(&mut self, id: &str, winner: &str, keep_draft: bool) -> Option<Terminal> {
        self.finish_decision_with_completion(id, winner, winner == "popup", keep_draft, None, None)
    }
    fn finish_decision_with_completion(
        &mut self,
        id: &str,
        winner: &str,
        this_desktop_won: bool,
        keep_draft: bool,
        cancel_reason: Option<String>,
        explicit_completion: Option<CompletionFeedback>,
    ) -> Option<Terminal> {
        if !self.terminal.insert(id.to_owned()) {
            return None;
        }
        let key = keep_draft
            .then(|| {
                self.requests
                    .get(id)
                    .and_then(|show| show.draft_key.clone())
            })
            .flatten();
        self.requests.remove(id);
        self.launch_ids.remove(id);
        if self.active.as_deref() == Some(id) {
            self.active = None;
        }
        self.page.remove(id);
        if self.focus.as_deref() == Some(id) {
            self.focus = None;
        }
        let submission = self.submissions.remove(id);
        let completion = explicit_completion
            .or_else(|| {
                submission
                    .as_ref()
                    .and_then(|submission| submission.completion)
            })
            .filter(|_| this_desktop_won);
        if let Some(reply) = submission.and_then(|submission| submission.reply) {
            let _ = reply.send(Ok(()));
        }
        let keep_draft = key.is_some();
        if let Some(key) = key {
            self.drafts.insert(
                id.to_owned(),
                PendingDraft {
                    key,
                    since: Instant::now(),
                },
            );
        }
        Some(Terminal {
            request_id: id.to_owned(),
            winner: winner.to_owned(),
            this_desktop_won,
            cancel_reason,
            completion,
            keep_draft,
        })
    }
    /// When the last draft still being kept (only those under `key`, or all of them for `None`)
    /// stops holding anything up; `None` when nothing is being kept. A draft whose time is up
    /// counts as given up.
    fn drafts_due(&self, key: Option<&DraftKey>, now: Instant) -> Option<Instant> {
        self.drafts
            .values()
            .filter(|draft| key.is_none_or(|key| &draft.key == key))
            .map(|draft| draft.since + DRAFT_SETTLE)
            .filter(|due| *due > now)
            .max()
    }
    fn reject(&mut self, id: &str, error: String) {
        if let Some(reply) = self
            .submissions
            .remove(id)
            .and_then(|submission| submission.reply)
        {
            let _ = reply.send(Err(error));
        }
    }
    fn expire_submission(&mut self, id: &str) {
        // A late terminal still identifies the committed action after its caller timed out.
        if let Some(submission) = self.submissions.get_mut(id) {
            submission.reply = None;
        }
    }
}
type RemoteAssetCache = HashMap<(String, usize, Option<String>), std::path::PathBuf>;
type RemoteHistoryAssetCache = HashMap<(String, String), std::path::PathBuf>;
type RemoteHistoryAssetMeta = HashMap<(String, String), crate::ios::wire::AssetRef>;
type RemoteHistoryInlineAssets = HashMap<(String, String), Vec<crate::ios::wire::InlineAssetRef>>;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) enum RemoteAssetKey {
    Request {
        id: String,
        index: usize,
        variant: Option<String>,
    },
    History {
        id: String,
        asset_id: String,
    },
}

impl RemoteAssetKey {
    pub(super) fn request_id(&self) -> &str {
        match self {
            Self::Request { id, .. } | Self::History { id, .. } => id,
        }
    }
}

pub(super) struct RemoteInflight {
    pub(super) generation: u64,
    pub(super) cancelable: std::sync::atomic::AtomicBool,
    pub(super) tx:
        tokio::sync::watch::Sender<Option<Result<crate::models::FileAttachment, String>>>,
    pub(super) rx:
        tokio::sync::watch::Receiver<Option<Result<crate::models::FileAttachment, String>>>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSavedInfo {
    pub path: String,
    pub file_name: String,
}

pub struct Inbox {
    pub(super) upload_events: tokio::sync::broadcast::Sender<(String, crate::ios::wire::UploadAck)>,
    pub(super) asset_link_events: tokio::sync::broadcast::Sender<crate::ipc::DesktopEvent>,
    pub(super) remote_dynamic_assets: Mutex<HashMap<String, Vec<crate::ios::wire::AssetRef>>>,
    pub(super) asset_events: tokio::sync::broadcast::Sender<crate::ipc::DesktopEvent>,
    pub(super) todo_events: tokio::sync::broadcast::Sender<crate::ipc::DesktopEvent>,
    pub(super) history_events: tokio::sync::broadcast::Sender<crate::ipc::DesktopEvent>,
    pub(super) remote_assets: Mutex<RemoteAssetCache>,
    pub(super) remote_history_assets: Mutex<RemoteHistoryAssetCache>,
    pub(super) remote_history_asset_meta: Mutex<RemoteHistoryAssetMeta>,
    pub(super) remote_history_inline_assets: Mutex<RemoteHistoryInlineAssets>,
    pub(super) remote_inflight: Mutex<HashMap<RemoteAssetKey, std::sync::Arc<RemoteInflight>>>,
    pub(super) remote_exported_paths: Mutex<HashMap<RemoteAssetKey, std::path::PathBuf>>,
    pub(super) remote_saved_paths: Mutex<HashMap<RemoteAssetKey, RemoteSavedInfo>>,
    pub(super) remote_active_preview_gens: Mutex<HashMap<String, (u64, u64)>>,
    pub(super) remote_transfer_gen: std::sync::atomic::AtomicU64,
    pub(super) remote_asset_root: std::path::PathBuf,
    pub(super) remote_export_root: std::path::PathBuf,
    recoverable: bool,
    inner: Mutex<Inner>,
    tx: UnboundedSender<ClientMsg>,
    generation: u64,
    recovered: bool,
    /// Woken when a draft stops being kept, for whoever waits on `drafts_kept`.
    draft_change: Notify,
}
impl Drop for Inbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.remote_asset_root);
        #[cfg(test)]
        {
            let _ = std::fs::remove_dir_all(&self.remote_export_root);
        }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    persistent: bool,
    preferred_persistent: bool,
    pin_preference: bool,
    raise_on_ask: bool,
    system_notifications: bool,
    new_task_supported: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    settings_tab: Option<String>,
    restore_focus: bool,
    updating: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    outdated: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    reloaded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reload_view: Option<super::popup_reload::ReloadViewState>,
    pub requests: Vec<ShowPayload>,
    recovered: bool,
    presented: bool,
    focused_request_id: Option<String>,
}

fn unpin_auxiliary_windows(app: &AppHandle) {
    for (label, window) in app.webview_windows() {
        if super::gui_host::is_hosted_label(&label) {
            let _ = window.set_always_on_top(false);
        }
    }
}

impl Inbox {
    pub fn new(tx: UnboundedSender<ClientMsg>, generation: u64, recovered: bool) -> Self {
        static NEXT_ROOT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let seq = NEXT_ROOT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let remote_asset_root = std::env::temp_dir().join(format!(
            "askhuman-remote-preview-{}-{seq}",
            std::process::id()
        ));
        #[cfg(test)]
        let remote_export_root = std::env::temp_dir().join(format!(
            "askhuman-remote-export-test-{}-{seq}",
            std::process::id()
        ));
        #[cfg(not(test))]
        let remote_export_root = std::env::temp_dir().join("askhuman-remote-exports");
        Self {
            upload_events: tokio::sync::broadcast::channel(32).0,
            asset_link_events: tokio::sync::broadcast::channel(64).0,
            remote_dynamic_assets: Mutex::new(HashMap::new()),
            asset_events: tokio::sync::broadcast::channel(32).0,
            todo_events: tokio::sync::broadcast::channel(32).0,
            history_events: tokio::sync::broadcast::channel(32).0,
            remote_assets: Mutex::new(HashMap::new()),
            remote_history_assets: Mutex::new(HashMap::new()),
            remote_history_asset_meta: Mutex::new(HashMap::new()),
            remote_history_inline_assets: Mutex::new(HashMap::new()),
            remote_inflight: Mutex::new(HashMap::new()),
            remote_exported_paths: Mutex::new(HashMap::new()),
            remote_saved_paths: Mutex::new(HashMap::new()),
            remote_active_preview_gens: Mutex::new(HashMap::new()),
            remote_transfer_gen: std::sync::atomic::AtomicU64::new(1_000_000),
            remote_asset_root,
            remote_export_root,
            recoverable: false,
            inner: Mutex::new(Inner::default()),
            tx,
            generation,
            recovered,
            draft_change: Notify::new(),
        }
    }
    fn with_recovery(mut self, recoverable: bool) -> Self {
        self.recoverable = recoverable;
        self
    }
    fn with_reload_handoff(self, handoff: Option<super::popup_reload::LoadedHandoff>) -> Self {
        if let Some(handoff) = handoff {
            let mut state = self.inner.lock().unwrap();
            state.reload_focus_pending = handoff.window.as_ref().is_some_and(|w| w.focused);
            state.reload_handoff = Some(handoff);
            state.reloaded_from_handoff = true;
        }
        self
    }
    pub fn snapshot(&self) -> Snapshot {
        let mut state = self.inner.lock().unwrap();
        state.frontend_ready = true;
        let mut requests: Vec<_> = state.requests.values().cloned().collect();
        requests.sort_by(|a, b| {
            a.sequence
                .cmp(&b.sequence)
                .then_with(|| a.request_id.cmp(&b.request_id))
        });
        let recovered = self.recovered && !requests.is_empty();
        let reloaded = state.reloaded_from_handoff && !requests.is_empty();
        let reload_view = state
            .reload_handoff
            .as_ref()
            .filter(|h| !requests.is_empty() || h.view.workspace.is_some())
            .map(|h| h.view.clone());
        Snapshot {
            persistent: state.persistent,
            preferred_persistent: state.preferred_persistent,
            raise_on_ask: state.raise_on_ask,
            system_notifications: state.system_notifications,
            new_task_supported: state.new_task_supported,
            pin_preference: state.pin_preference,
            settings_tab: state.pending_settings.take(),
            restore_focus: state.reload_focus_pending,
            updating: state.updating,
            outdated: state.outdated,
            reloaded,
            reload_view,
            requests,
            recovered,
            presented: state.presented,
            focused_request_id: state.focus.clone(),
        }
    }
    pub fn request_reload(&self) -> Result<(), String> {
        let message = ClientMsg::Recover {
            version: crate::daemon::recovery::VERSION,
            operation: serde_json::to_value(
                crate::daemon::recovery::ClientOperation::PopupHostReload { force: false },
            )
            .map_err(|e| e.to_string())?,
        };
        self.send(message)
    }
    pub fn pending_reload(&self, handoff_id: &str) -> bool {
        self.inner.lock().unwrap().reloading.as_deref() == Some(handoff_id)
    }
    pub fn finish_reload_commit(&self, handoff_id: String, ok: bool) -> Result<(), String> {
        if !ok {
            let mut state = self.inner.lock().unwrap();
            if state.reloading.as_deref() == Some(handoff_id.as_str()) {
                state.reloading = None;
            }
        }
        let message = ClientMsg::Recover {
            version: crate::daemon::recovery::VERSION,
            operation: serde_json::to_value(
                crate::daemon::recovery::ClientOperation::PopupHostReloadReady {
                    generation: self.generation,
                    handoff_id,
                    ok,
                },
            )
            .map_err(|e| e.to_string())?,
        };
        self.send(message)
    }
    pub fn take_reload_draft(
        &self,
        request_id: &str,
    ) -> Option<super::popup_reload::ReloadDraftPayload> {
        self.inner
            .lock()
            .unwrap()
            .reload_handoff
            .as_mut()
            .and_then(|handoff| handoff.take_draft(request_id))
    }
    pub fn request(&self, id: &str) -> Result<ShowPayload, String> {
        self.inner
            .lock()
            .unwrap()
            .requests
            .get(id)
            .cloned()
            .ok_or_else(|| "popup request is no longer pending".into())
    }
    pub(super) fn remote_request_pending(&self, id: &str) -> bool {
        self.inner
            .lock()
            .unwrap()
            .requests
            .get(id)
            .is_some_and(|show| matches!(show.origin, Some(crate::ipc::PopupOrigin::Remote(_))))
    }
    pub(super) fn register_document_asset(
        &self,
        id: &str,
        asset: &crate::ios::wire::AssetRef,
    ) -> Result<usize, String> {
        let state = self.inner.lock().unwrap();
        let Some(crate::ipc::PopupOrigin::Remote(origin)) =
            state.requests.get(id).and_then(|show| show.origin.as_ref())
        else {
            return Err("popup request is no longer pending".into());
        };
        let mut assets = self.remote_dynamic_assets.lock().unwrap();
        let dynamic = assets.entry(id.to_owned()).or_default();
        let mut index = 0;
        for known in
            super::popup_remote::remote_assets(origin.view.as_ref(), &origin.attachments, dynamic)
        {
            if known.asset_id == asset.asset_id {
                return Ok(index);
            }
            index += 1;
        }
        dynamic.push(asset.clone());
        Ok(index)
    }
    pub(super) fn commit_remote_asset(
        &self,
        id: &str,
        key: (String, usize, Option<String>),
        path: std::path::PathBuf,
    ) -> bool {
        let state = self.inner.lock().unwrap();
        if !state.requests.contains_key(id) {
            return false;
        }
        self.remote_assets.lock().unwrap().insert(key, path);
        true
    }
    pub(super) fn commit_remote_history_asset(
        &self,
        id: &str,
        asset_id: String,
        path: std::path::PathBuf,
    ) -> bool {
        let state = self.inner.lock().unwrap();
        if !state.requests.contains_key(id) {
            return false;
        }
        self.remote_history_assets
            .lock()
            .unwrap()
            .insert((id.to_owned(), asset_id), path);
        true
    }
    pub(super) fn commit_remote_exported_path(
        &self,
        key: RemoteAssetKey,
        path: std::path::PathBuf,
    ) -> bool {
        let state = self.inner.lock().unwrap();
        if !state.requests.contains_key(key.request_id()) {
            return false;
        }
        self.remote_exported_paths.lock().unwrap().insert(key, path);
        true
    }
    pub(super) fn commit_remote_saved_path(
        &self,
        key: RemoteAssetKey,
        info: RemoteSavedInfo,
    ) -> bool {
        let state = self.inner.lock().unwrap();
        if !state.requests.contains_key(key.request_id()) {
            return false;
        }
        self.remote_saved_paths.lock().unwrap().insert(key, info);
        true
    }
    pub fn allow_local_files(&self, owner: Option<&str>) -> Result<(), String> {
        let inner = self.inner.lock().unwrap();
        let remote = match owner {
            Some(raw) => {
                if super::attachment_owner::parse_popup_remote_history_owner(raw).is_some() {
                    true
                } else {
                    let id = super::attachment_owner::underlying_request_id(raw);
                    inner
                        .requests
                        .get(id)
                        .ok_or("popup owner is no longer pending")?
                        .remote_ref()
                        .is_some()
                }
            }
            None => match inner.active.as_deref() {
                Some(active_id) => {
                    inner
                        .requests
                        .get(active_id)
                        .is_none_or(|show| show.remote_ref().is_some())
                        || inner.page.iter().any(|member| {
                            inner
                                .requests
                                .get(member)
                                .is_some_and(|show| show.remote_ref().is_some())
                        })
                }
                None => inner
                    .requests
                    .values()
                    .any(|show| show.remote_ref().is_some()),
            },
        };
        if remote {
            Err("remote popup cannot access receiver-local files".into())
        } else {
            Ok(())
        }
    }
    pub fn launch_id(&self, id: &str) -> Option<String> {
        self.inner.lock().unwrap().launch_ids.get(id).cloned()
    }
    pub fn active(&self, id: &str) -> bool {
        let id = super::attachment_owner::underlying_request_id(id);
        let state = self.inner.lock().unwrap();
        state.presented
            && state.requests.contains_key(id)
            && (state.active.as_deref() == Some(id) || state.page.contains(id))
    }
    pub fn persistent(&self) -> bool {
        self.inner.lock().unwrap().persistent
    }
    pub fn adopts_workspace_frame(&self) -> bool {
        self.inner.lock().unwrap().adopt_workspace_frame
    }
    pub fn finish_workspace_frame(&self) {
        self.inner.lock().unwrap().adopt_workspace_frame = false;
    }
    pub fn auxiliary_pin(&self) -> bool {
        let state = self.inner.lock().unwrap();
        if state.persistent {
            state.visible_pin()
        } else {
            state.presented && state.pin_preference
        }
    }

    // Publish one consistent tray snapshot, including changes that leave the rows unchanged.
    fn publish_rows(
        &self,
        state: &Inner,
        effective_persistent: Option<bool>,
    ) -> Result<(), String> {
        self.send(ClientMsg::PopupRows {
            rows: state.folded_rows.clone(),
            settings_open: state.settings_open,
            inbox_pinned: state.visible_pin(),
            effective_persistent,
        })
    }

    pub fn update_rows(&self, rows: Vec<Vec<String>>) -> Result<(), String> {
        let mut state = self.inner.lock().unwrap();
        state.folded_rows = rows;
        self.publish_rows(&state, None)
    }

    pub fn set_inbox_visible(&self, visible: bool) {
        let mut state = self.inner.lock().unwrap();
        let previous = state.visible_pin();
        state.inbox_visible = visible;
        if previous != state.visible_pin() {
            let _ = self.publish_rows(&state, None);
        }
    }

    pub fn inbox_pinned(&self) -> bool {
        self.inner.lock().unwrap().inbox_pinned
    }
    #[cfg(target_os = "macos")]
    pub fn toggle_inbox_pin(&self, app: &AppHandle) {
        let next = {
            let mut state = self.inner.lock().unwrap();
            if !state.persistent {
                return;
            }
            state.inbox_pinned = !state.inbox_pinned;
            let _ = self.publish_rows(&state, None);
            state.inbox_pinned
        };
        if let Some(window) = app.get_webview_window("popup") {
            let _ = window.set_always_on_top(next);
        }
        if !next {
            unpin_auxiliary_windows(app);
        }
        super::popup_size::save_inbox_always_on_top(next);
        super::app_menu::refresh_pin(app, Some(next));
    }
    pub fn settings_closed(&self, app: &AppHandle) {
        {
            let mut state = self.inner.lock().unwrap();
            state.settings_open = false;
            let _ = self.publish_rows(&state, None);
        }
        // Flush already wrote config.json; read disk here so closing Settings right after
        // toggling off newWindowDesign settles immediately without waiting for the watcher.
        self.apply_disk_persistent(app);
    }
    /// Dismiss embedded Settings and settle to Classic before firing a test popup.
    /// Returns `Some(rx)` resolving to `keep_warm` once the daemon acknowledges idle settlement.
    pub fn settle_settings_for_classic_test(
        &self,
        app: &AppHandle,
    ) -> Option<oneshot::Receiver<bool>> {
        let rx = {
            let mut state = self.inner.lock().unwrap();
            if !state.persistent || !state.settings_open || !state.requests.is_empty() {
                return None;
            }
            let (tx, rx) = oneshot::channel();
            state.idle_ack = Some(tx);
            rx
        };
        self.settings_closed(app);
        Some(rx)
    }
    pub fn finish_deferred_exit(&self, app: &AppHandle) {
        self.exit(app);
    }
    pub fn settings_open(&self) -> bool {
        self.inner.lock().unwrap().settings_open
    }
    pub fn open_settings(&self, app: &AppHandle, tab: String) {
        let mut state = self.inner.lock().unwrap();
        if !state.persistent {
            // A live round may still use the classic window after the preference changed.
            drop(state);
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                let cfg = crate::config::AppConfig::load_without_secrets();
                let _ = super::create_settings_window(
                    &handle,
                    &cfg,
                    super::popup_pin(&handle, &cfg),
                    Some(&tab),
                );
            });
            return;
        }
        state.settings_open = true;
        let _ = self.publish_rows(&state, None);
        if state.frontend_ready {
            drop(state);
            let _ = app.emit("popup-inbox-settings", tab);
        } else if !tab.is_empty() || state.pending_settings.is_none() {
            state.pending_settings = Some(tab);
        }
    }
    pub fn request_focus(&self, app: &AppHandle, id: String) {
        self.inner.lock().unwrap().focus = Some(id.clone());
        let _ = app.emit("popup-inbox-focus", id);
    }
    /// Adopt the persistent flag currently on disk and switch variants if the host is idle.
    fn apply_disk_persistent(&self, app: &AppHandle) {
        let next = crate::config::AppConfig::load_without_secrets()
            .general
            .new_window_design;
        self.inner.lock().unwrap().preferred_persistent = next;
        let _ = app.emit("popup-inbox-preferred-mode", next);
        if self.settle_mode(app) && !next {
            self.idle(app);
        }
    }
    pub fn pending(&self) -> bool {
        !self.inner.lock().unwrap().requests.is_empty()
    }
    /// Switch variants only between rounds. Never replace a live editor.
    pub fn settle_mode(&self, app: &AppHandle) -> bool {
        let mut state = self.inner.lock().unwrap();
        let Some(persistent) = state.settle_mode() else {
            return false;
        };
        let pin_state = persistent.then_some(state.inbox_pinned);
        state.folded_rows.clear();
        state.inbox_visible = false;
        let _ = self.publish_rows(&state, Some(persistent));
        drop(state);
        super::app_menu::refresh_pin(app, pin_state);
        if let Some(window) = app.get_webview_window("popup") {
            let config = crate::config::AppConfig::load_without_secrets();
            let _ = window.set_always_on_top(pin_state.unwrap_or(config.general.always_on_top));
            if persistent {
                #[cfg(target_os = "macos")]
                if window.is_visible().unwrap_or(false) {
                    crate::macos_dock_icon::set_activation_policy(
                        app,
                        tauri::ActivationPolicy::Regular,
                    );
                }
                let _ = window.set_min_size(Some(tauri::LogicalSize::new(320., 260.)));
                // Resize a visible window inside the next layout transaction so the resize
                // event cannot be remembered as a change to the classic answer width.
                if !window.is_visible().unwrap_or(false) {
                    let (width, height) = workspace_window_size(
                        app,
                        super::popup_size::workspace_size(&config.channels.popup),
                    );
                    let _ = window.set_size(tauri::LogicalSize::new(width, height));
                }
                super::macos_notify::warmup(app, config.experimental.inbox_system_notifications);
            } else {
                super::inbox_window::clear(app);
            }
        }
        let _ = app.emit("popup-inbox-mode", persistent);
        true
    }
    pub fn presented(&self) -> bool {
        self.inner.lock().unwrap().presented
    }
    /// The tests' shorthand for activating a request that shares its page with none.
    #[cfg(test)]
    pub fn activate(&self, id: &str) -> Result<(), String> {
        self.activate_page(id, &[])
    }
    #[cfg(test)]
    pub(super) fn insert_for_test(&self, show: ShowPayload) {
        self.inner.lock().unwrap().insert(show);
    }
    #[cfg(test)]
    pub(super) fn finish_for_test(&self, id: &str) {
        self.inner.lock().unwrap().finish(id, "popup").unwrap();
    }
    /// Makes `id` the active request. `page` names the other requests shown on the same page: they
    /// are active with it until another request is activated. A request that is no longer pending
    /// cannot share the page.
    pub fn activate_page(&self, id: &str, page: &[String]) -> Result<(), String> {
        let mut state = self.inner.lock().unwrap();
        let show = state
            .requests
            .get(id)
            .ok_or("popup request is no longer pending")?;
        let remote = show.remote_ref();
        let note = remote.is_none() && show.interaction.ask().is_some_and(|ask| ask.r#async);
        let remote = remote.filter(|_| !state.persistent);
        state.page = page
            .iter()
            .filter(|member| state.requests.contains_key(member.as_str()))
            .cloned()
            .collect();
        state.active = Some(id.to_string());
        drop(state);
        // Keep downloaded remote preview files for the lifetime of each pending request:
        // visited cards remain mounted with cached `local_image` scopes that re-read their
        // backing file on switch-back, and terminal/idle/exit paths clean up every file.
        if let Some(request) = remote {
            self.send(ClientMsg::DesktopV7(Box::new(
                crate::ipc::DesktopOp::PopupSeen { request },
            )))?;
        } else if note {
            self.send(ClientMsg::PopupFocused {
                request_id: id.to_string(),
            })?;
        }
        Ok(())
    }
    pub fn send(&self, message: ClientMsg) -> Result<(), String> {
        self.tx
            .send(message)
            .map_err(|_| "popup daemon connection is unavailable".into())
    }
    pub fn end_round(&self, app: &AppHandle) -> bool {
        self.end_round_with(
            || self.settle_mode(app),
            || {
                super::inbox_window::clear(app);
                app.get_webview_window("popup").is_some_and(|w| {
                    w.is_visible().unwrap_or(false) || w.is_minimized().unwrap_or(false)
                })
            },
        )
    }
    fn end_round_with(
        &self,
        settle_mode: impl FnOnce() -> bool,
        clear_window: impl FnOnce() -> bool,
    ) -> bool {
        // A classic round must reset its sidebar-free layout before entering the workspace.
        if !self.persistent() || settle_mode() {
            return false;
        }
        let mut state = self.inner.lock().unwrap();
        if !state.requests.is_empty() {
            return true;
        }
        state.page.clear();
        state.active = None;
        state.focus = None;
        state.reload_handoff = None;
        state.reloaded_from_handoff = false;
        state.presented = false;
        state.cycle = state.cycle.wrapping_add(1);
        drop(state);
        self.clear_all_remote_assets();
        clear_window()
    }
    pub fn begin_idle(&self, app: &AppHandle) -> bool {
        let mut state = self.inner.lock().unwrap();
        if state.settings_open || !state.requests.is_empty() {
            return false;
        }
        state.active = None;
        state.page.clear();
        state.presented = false;
        state.reload_handoff = None;
        state.reloaded_from_handoff = false;
        state.reload_focus_pending = false;
        state.cycle = state.cycle.wrapping_add(1);
        drop(state);
        self.set_inbox_visible(false);
        super::inbox_window::dismiss_peeks(app);
        self.clear_all_remote_assets();
        super::popup_size::flush_pending_geometry();
        if let Some(window) = app.get_webview_window("popup") {
            if let Err(error) = window.hide() {
                crate::daemon::lifecycle::log_runtime_event("popup_host", "idle_hide_failed", None);
                super::stderr_redirect::eprintln_real(&format!(
                    "popup host idle hide failed: {error}"
                ));
            }
        }
        // Unpin any auxiliary windows opened via the in-process fallback before the popup hides.
        unpin_auxiliary_windows(app);
        #[cfg(target_os = "macos")]
        {
            let app = app.clone();
            let app_for_policy = app.clone();
            let _ = app.run_on_main_thread(move || {
                let inbox = app_for_policy.state::<Inbox>();
                if !inbox.persistent() && !inbox.presented() {
                    crate::macos_dock_icon::set_activation_policy(
                        &app_for_policy,
                        tauri::ActivationPolicy::Accessory,
                    );
                }
            });
        }
        true
    }
    pub fn idle(&self, app: &AppHandle) {
        if self.begin_idle(app) {
            self.announce_idle();
        }
    }
    pub fn announce_idle(&self) {
        let mut state = self.inner.lock().unwrap();
        if state.requests.is_empty() {
            state.focus = None;
            let _ = self.send(ClientMsg::PopupHostIdle {
                generation: self.generation,
            });
        }
    }
    #[cfg(test)]
    pub async fn submit(&self, id: &str, message: ClientMsg) -> Result<(), String> {
        self.submit_inner(id, message, None).await
    }
    pub async fn submit_completed(
        &self,
        id: &str,
        message: ClientMsg,
        completion: CompletionFeedback,
    ) -> Result<(), String> {
        self.submit_inner(id, message, Some(completion)).await
    }
    async fn submit_inner(
        &self,
        id: &str,
        message: ClientMsg,
        completion: Option<CompletionFeedback>,
    ) -> Result<(), String> {
        let message = self.address_submission(id, message).await?;
        let is_remote = matches!(&message, ClientMsg::DesktopV7(_));
        let (reply, result) = oneshot::channel();
        {
            let mut state = self.inner.lock().unwrap();
            if !state.requests.contains_key(id) {
                return Err("popup request is no longer pending".into());
            }
            if state
                .submissions
                .get(id)
                .is_some_and(|submission| submission.reply.is_some())
            {
                return Err("popup answer is already being sent".into());
            }
            state.submissions.insert(
                id.to_string(),
                PendingSubmission {
                    reply: Some(reply),
                    completion,
                },
            );
        }
        if let Err(error) = self.send(message) {
            self.inner.lock().unwrap().submissions.remove(id);
            return Err(error);
        }
        let mut result = result;
        let mut remote_elapsed = Duration::ZERO;
        loop {
            match tokio::time::timeout(std::time::Duration::from_secs(5), &mut result).await {
                Ok(Ok(result)) => return result,
                Ok(Err(_)) => {
                    return Err(
                        "popup daemon connection closed before acknowledging the answer".into(),
                    );
                }
                Err(_) => {
                    if self.inner.lock().unwrap().updating {
                        continue;
                    }
                    if is_remote {
                        remote_elapsed += Duration::from_secs(5);
                        if remote_elapsed < REMOTE_SUBMIT_FALLBACK_TIMEOUT {
                            continue;
                        }
                        self.inner.lock().unwrap().expire_submission(id);
                        return Err("timeout".into());
                    }
                    if self.recoverable {
                        continue;
                    }
                    self.inner.lock().unwrap().expire_submission(id);
                    return Err("popup answer acknowledgement timed out".into());
                }
            }
        }
    }
    fn finish(&self, app: &AppHandle, id: String, winner: String, keep_draft: bool) {
        self.finish_decision(app, id, winner.clone(), winner == "popup", keep_draft, None)
    }
    pub(super) fn finish_local_dismiss(&self, app: &AppHandle, id: String) {
        let terminal = {
            let mut state = self.inner.lock().unwrap();
            // Drop any expired local submission metadata so local dismissal never reports a
            // prior "sent" completion.
            state.submissions.remove(&id);
            state.finish_decision_with_completion(
                &id,
                "popup",
                true,
                false,
                Some("local_dismiss".into()),
                Some(CompletionFeedback::Cancelled),
            )
        };
        if let Some(terminal) = terminal {
            self.emit_terminal(app, &id, terminal);
        }
    }
    pub(super) fn finish_decision(
        &self,
        app: &AppHandle,
        id: String,
        winner: String,
        this_desktop_won: bool,
        keep_draft: bool,
        cancel_reason: Option<String>,
    ) {
        let terminal = self.inner.lock().unwrap().finish_decision_with_completion(
            &id,
            &winner,
            this_desktop_won,
            keep_draft,
            cancel_reason,
            None,
        );
        if let Some(terminal) = terminal {
            self.emit_terminal(app, &id, terminal);
        }
    }
    fn emit_terminal(&self, app: &AppHandle, id: &str, terminal: Terminal) {
        self.clear_remote_assets_for(id);
        if let Some(registry) = app.try_state::<crate::local_image::Registry>() {
            registry.release_remote_request(id);
        }
        // The files the card's text linked to were only ever addressable while it was open.
        if let Some(linked) = app.try_state::<super::linked_files::LinkedFiles>() {
            linked.forget(id);
        }
        let _ = app.emit("popup-inbox-terminal", terminal);
    }
    /// The question a closed card's draft is being kept under, while it is being kept. The page's
    /// report (`popup_inbox_draft`) is only taken for a request the host is waiting on.
    pub fn pending_draft(&self, id: &str) -> Option<DraftKey> {
        self.inner
            .lock()
            .unwrap()
            .drafts
            .get(id)
            .map(|draft| draft.key.clone())
    }
    /// The draft of `id` is kept, or there was nothing to keep: nothing waits on it any more.
    pub fn settle_draft(&self, id: &str) {
        if self.inner.lock().unwrap().drafts.remove(id).is_some() {
            self.draft_change.notify_waiters();
        }
    }
    /// Hold still while drafts are being kept (only those under `key`, or all for `None`): until
    /// each is settled, or `DRAFT_SETTLE` after its card closed. Returns whether they all were
    /// kept in time. Event-driven: woken by `settle_draft`, never polling.
    pub async fn drafts_kept(&self, key: Option<&DraftKey>) -> bool {
        loop {
            let changed = self.draft_change.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let due = {
                let state = self.inner.lock().unwrap();
                state.drafts_due(key, Instant::now())
            };
            let Some(due) = due else {
                return true;
            };
            tokio::select! {
                _ = &mut changed => {}
                _ = tokio::time::sleep_until(due) => return false,
            }
        }
    }
    /// End the host process. A draft still being kept holds it for at most `DRAFT_SETTLE`;
    /// with none, it ends at once, as it always did (spec `popup-draft-on-cancel` D5).
    fn exit(&self, app: &AppHandle) {
        super::popup_size::flush_pending_geometry();
        self.clear_all_remote_assets();
        let busy = self
            .inner
            .lock()
            .unwrap()
            .drafts_due(None, Instant::now())
            .is_some();
        if !busy {
            app.exit(0);
            return;
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            if !app.state::<Inbox>().drafts_kept(None).await {
                crate::daemon::lifecycle::log_runtime_event(
                    "popup_host",
                    "draft_wait_expired",
                    None,
                );
            }
            super::popup_size::flush_pending_geometry();
            app.exit(0);
        });
    }
    fn mark_outdated(&self, window_visible: bool) -> bool {
        let mut state = self.inner.lock().unwrap();
        state.outdated = true;
        state.requests.is_empty() && !state.settings_open && !state.presented && !window_visible
    }
    pub fn receive(&self, app: &AppHandle, message: ServerMsg) {
        match message {
            ServerMsg::Recovery {
                version: crate::daemon::recovery::VERSION,
                event,
            } => {
                use crate::daemon::recovery::Event;
                match serde_json::from_value::<Event>(event) {
                    Ok(Event::Updating) => {
                        self.inner.lock().unwrap().updating = true;
                        let _ = app.emit("popup-connection", true);
                    }
                    Ok(Event::Updated) => {
                        self.inner.lock().unwrap().updating = false;
                        let _ = app.emit("popup-connection", false);
                    }
                    Ok(Event::HostOutdated) => {
                        let visible = app.get_webview_window("popup").is_some_and(|w| {
                            w.is_visible().unwrap_or(false) || w.is_minimized().unwrap_or(false)
                        });
                        let retire_idle = self.mark_outdated(visible);
                        let _ = app.emit("popup-host-outdated", true);
                        if retire_idle {
                            self.announce_idle();
                        }
                    }
                    Ok(Event::HostReload { handoff_id }) => {
                        let accepted = {
                            let mut state = self.inner.lock().unwrap();
                            if state.reloading.is_some() {
                                false
                            } else {
                                state.reloading = Some(handoff_id.clone());
                                true
                            }
                        };
                        if accepted {
                            let _ = app.emit(
                                "popup-host-reload",
                                serde_json::json!({ "handoffId": handoff_id }),
                            );
                        }
                    }
                    Ok(Event::HostReloadResult { message, .. }) => {
                        self.inner.lock().unwrap().reloading = None;
                        let _ = app.emit("popup-host-reload-aborted", message);
                    }
                    _ => {}
                }
            }
            ServerMsg::Show(show) => {
                let mut state = self.inner.lock().unwrap();
                if !state.insert(show.clone()) {
                    return;
                }
                drop(state);
                let _ = app.emit("popup-inbox-show", show);
            }
            ServerMsg::PopupSessionTitle { request_id, title } => {
                if self
                    .inner
                    .lock()
                    .unwrap()
                    .set_session_title(&request_id, &title)
                {
                    let _ = app.emit(
                        "popup-session-title",
                        serde_json::json!({ "requestId": request_id, "title": title }),
                    );
                }
            }
            ServerMsg::DesktopV7(event) => match *event {
                crate::ipc::DesktopEvent::PopupSubmissionAck {
                    request,
                    status,
                    this_desktop_won,
                    winner,
                    error,
                    ..
                } => {
                    if matches!(
                        status.as_str(),
                        "accepted" | "lost" | "expired" | "unresolved"
                    ) {
                        let cancel_reason =
                            (status == "unresolved").then(|| "origin_unresolved".to_string());
                        self.finish_decision(
                            app,
                            request.ui_key,
                            winner.unwrap_or_else(|| {
                                if this_desktop_won {
                                    "popup".into()
                                } else {
                                    "remote".into()
                                }
                            }),
                            this_desktop_won,
                            false,
                            cancel_reason,
                        );
                    } else if matches!(status.as_str(), "invalid" | "retry" | "timeout" | "failed")
                    {
                        self.inner
                            .lock()
                            .unwrap()
                            .reject(&request.ui_key, error.unwrap_or_else(|| status.clone()));
                    }
                }
                crate::ipc::DesktopEvent::Cancel {
                    request,
                    winner,
                    this_desktop_won,
                    keep_draft,
                    cancel_reason,
                    ..
                } => self.finish_decision(
                    app,
                    request.ui_key,
                    winner.unwrap_or_else(|| {
                        if this_desktop_won {
                            "popup".into()
                        } else {
                            "remote".into()
                        }
                    }),
                    this_desktop_won,
                    keep_draft,
                    cancel_reason,
                ),
                crate::ipc::DesktopEvent::PopupBodyState {
                    request,
                    generation,
                    status,
                    view,
                    error,
                } => {
                    let status_str = match status {
                        crate::ipc::BodyStatus::Loading => "loading",
                        crate::ipc::BodyStatus::Ready => "ready",
                        crate::ipc::BodyStatus::Failed => "failed",
                    };
                    let updated_show = {
                        let mut state = self.inner.lock().unwrap();
                        if let Some(show) = state.requests.get_mut(&request.ui_key) {
                            if let Some(crate::ipc::PopupOrigin::Remote(origin)) =
                                show.origin.as_mut()
                            {
                                origin.body_state = status_str.into();
                                if let Some(v) = view.as_ref() {
                                    if origin.view.is_none() {
                                        origin.view = Some((**v).clone());
                                    }
                                }
                            }
                            Some(show.clone())
                        } else {
                            None
                        }
                    };
                    let _ = app.emit(
                        "popup-body-state",
                        serde_json::json!({
                            "requestId": request.ui_key,
                            "generation": generation,
                            "status": status_str,
                            "error": error,
                            "show": updated_show,
                        }),
                    );
                }
                event @ crate::ipc::DesktopEvent::PopupAssetLinkResult { .. } => {
                    let _ = self.asset_link_events.send(event);
                }
                event @ crate::ipc::DesktopEvent::PopupAssetResult { .. } => {
                    let _ = self.asset_events.send(event);
                }
                event @ crate::ipc::DesktopEvent::PopupTodoResult { .. } => {
                    let _ = self.todo_events.send(event);
                }
                event @ crate::ipc::DesktopEvent::PopupSessionHistoryResult { .. }
                | event @ crate::ipc::DesktopEvent::PopupSessionHistoryAssetResult { .. } => {
                    let _ = self.history_events.send(event);
                }
                crate::ipc::DesktopEvent::UploadResult { host_id, body } => {
                    if let Ok(ack) = serde_json::from_value(body) {
                        let _ = self.upload_events.send((host_id, ack));
                    }
                }
                other => {
                    let _ = app.emit("desktop-event", other);
                }
            },
            ServerMsg::PopupSubmissionAck {
                request_id,
                winner,
                error,
            } => {
                if let Some(error) = error {
                    if request_id.starts_with("remote/") {
                        return;
                    }
                    self.inner.lock().unwrap().reject(&request_id, error);
                } else {
                    self.finish(
                        app,
                        request_id,
                        winner.unwrap_or_else(|| "system".into()),
                        false,
                    );
                }
            }
            ServerMsg::Cancel {
                request_id,
                winner,
                keep_draft,
            } => self.finish(app, request_id, winner, keep_draft),
            ServerMsg::PresentPopup { request_id, .. } => {
                let mut state = self.inner.lock().unwrap();
                if state.presented || state.active.as_deref() != Some(&request_id) {
                    return;
                }
                state.presented = true;
                if state.persistent {
                    drop(state);
                    let _ = app.emit("popup-inbox-presented", ());
                    return;
                }
                let cycle = state.cycle;
                let instant_reload = state.reloaded_from_handoff;
                // A question in the opening batch takes precedence over quiet notes.
                let quiet = state.requests.values().all(quiet_note);
                let alert = !instant_reload && !(self.recovered && cycle == 0) && state.requests.values().any(|request| {
                    !matches!(&request.origin, Some(crate::ipc::PopupOrigin::Remote(origin)) if origin.from_snapshot)
                        && !quiet_note(request)
                });
                let restore_focus = std::mem::take(&mut state.reload_focus_pending);
                drop(state);
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Some(window) = app.get_webview_window("popup") {
                        let inbox = app.state::<Inbox>();
                        if !inbox.current_cycle(cycle) {
                            return;
                        }
                        #[cfg(target_os = "macos")]
                        crate::macos_dock_icon::set_activation_policy(
                            &app,
                            tauri::ActivationPolicy::Regular,
                        );
                        let config = crate::config::AppConfig::load_without_secrets();
                        let _ = window.set_always_on_top(config.general.always_on_top && !quiet);
                        #[cfg(target_os = "macos")]
                        {
                            let behavior = if instant_reload || quiet {
                                crate::config::PopupAnimation::None.ns_animation_behavior()
                            } else {
                                config.general.appear_animation.ns_animation_behavior()
                            };
                            let _ = super::popup_transition::appear(&window, behavior).await;
                        }
                        #[cfg(not(target_os = "macos"))]
                        let _ = super::popup_transition::front(&window).await;
                        if instant_reload && restore_focus {
                            let _ = window.set_focus();
                        }
                        let _ = app.emit("popup-inbox-presented", ());
                        if alert {
                            inbox.notify_arrival(&window);
                        }
                    }
                });
            }
            ServerMsg::FocusPopup {
                request_id,
                settings_tab,
            } => {
                if let Some(tab) = settings_tab {
                    self.open_settings(app, tab);
                } else {
                    if request_id.is_empty() {
                        self.apply_disk_persistent(app);
                    }
                    self.request_focus(app, request_id);
                }
            }
            ServerMsg::AgentResolved {
                request_id: Some(id),
                kind,
                pid,
                launch_id,
                reply_mode,
            } => {
                let mut state = self.inner.lock().unwrap();
                if let Some(launch) = launch_id.as_ref() {
                    state.launch_ids.insert(id.clone(), launch.clone());
                }
                if let Some(show) = state.requests.get_mut(&id) {
                    show.agent_kind = kind.clone().or(show.agent_kind.take());
                    show.agent_pid = pid.or(show.agent_pid);
                    if let (Some(mode), crate::models::InteractionRequest::Ask(ask)) =
                        (reply_mode, &mut show.interaction)
                    {
                        ask.reply_mode = Some(mode);
                    }
                    drop(state);
                    let mut payload = serde_json::json!({ "requestId": id, "kind": kind, "pid": pid, "launchId": launch_id });
                    if let Some(mode) = reply_mode {
                        payload["replyMode"] = serde_json::json!(mode);
                    }
                    let _ = app.emit("agent-resolved", payload);
                }
            }
            ServerMsg::PopupHostIdleAck {
                generation,
                keep_warm,
            } if generation == self.generation => {
                if let Some(waiter) = self.inner.lock().unwrap().idle_ack.take() {
                    let _ = waiter.send(keep_warm);
                    if !keep_warm {
                        return;
                    }
                }
                if !keep_warm {
                    self.exit(app);
                }
            }
            ServerMsg::PopupHostShutdown => self.exit(app),
            ServerMsg::UpdateState {
                available,
                latest_version,
                pending,
            } => {
                let update = crate::commands::PushedUpdateState {
                    available,
                    latest_version,
                    pending,
                    apply_mode: crate::update::apply_mode(),
                };
                crate::commands::set_pushed_update(update.clone());
                let _ = app.emit("update-state", update);
            }
            ServerMsg::ConfigChanged { general } => {
                refresh_task_support(app.clone());
                if let Some(next) = general
                    .get("newWindowDesign")
                    .and_then(serde_json::Value::as_bool)
                {
                    self.inner.lock().unwrap().preferred_persistent = next;
                    let _ = app.emit("popup-inbox-preferred-mode", next);
                    if self.settle_mode(app) && !next {
                        self.idle(app);
                    }
                }
                if let Some(raise) = general.get("inboxRaiseOnAsk").and_then(|v| v.as_bool()) {
                    self.inner.lock().unwrap().raise_on_ask = raise;
                }
                if let Some(style) = general
                    .get("inboxMiniStyle")
                    .and_then(|value| serde_json::from_value(value.clone()).ok())
                {
                    super::inbox_window::update_style(app, style);
                }
                if let Some(enabled) = general
                    .get("inboxSystemNotifications")
                    .and_then(serde_json::Value::as_bool)
                {
                    let warmup = {
                        let mut state = self.inner.lock().unwrap();
                        let was_enabled =
                            std::mem::replace(&mut state.system_notifications, enabled);
                        !was_enabled && state.persistent && state.preferred_persistent
                    };
                    if enabled {
                        super::macos_notify::warmup(app, warmup);
                    } else {
                        super::macos_notify::clear_all(app);
                    }
                }
                // Native materials must follow the theme before the WebView updates its colors.
                if let Some(theme) = general.get("theme").and_then(serde_json::Value::as_str) {
                    crate::commands::apply_theme_to_windows(app, theme);
                }
                if let Some(effect) = general
                    .get("windowEffect")
                    .and_then(serde_json::Value::as_str)
                    .and_then(super::parse_window_effect)
                {
                    super::apply_window_effect_to_all(app, effect);
                }
                if let Some(always_on_top) = general
                    .get("alwaysOnTop")
                    .and_then(serde_json::Value::as_bool)
                {
                    // Unrelated saves must not re-pin a quiet window or override a manual pin.
                    let changed = {
                        let mut state = self.inner.lock().unwrap();
                        std::mem::replace(&mut state.pin_preference, always_on_top) != always_on_top
                    };
                    if changed && !self.persistent() {
                        if let Some(window) = app.get_webview_window("popup") {
                            let _ = window.set_always_on_top(always_on_top);
                        }
                    }
                    if !always_on_top && !self.persistent() {
                        unpin_auxiliary_windows(app);
                    }
                }
                super::app_menu::refresh_from_general(app, &general);
                let _ = app.emit("settings-updated", general);
            }
            _ => {}
        }
    }
    fn current_cycle(&self, cycle: u64) -> bool {
        let state = self.inner.lock().unwrap();
        (state.presented || state.persistent) && state.cycle == cycle && !state.requests.is_empty()
    }
    pub fn notify_arrival(&self, window: &tauri::WebviewWindow) {
        let (cycle, arrival) = {
            let mut state = self.inner.lock().unwrap();
            state.arrival = state.arrival.wrapping_add(1);
            (state.cycle, state.arrival)
        };
        let window = window.clone();
        tauri::async_runtime::spawn(async move {
            // A burst produces one sound after the final geometry transaction.
            tokio::time::sleep(std::time::Duration::from_millis(180)).await;
            let inbox = window.state::<Inbox>();
            if !inbox.current_cycle(cycle) || inbox.inner.lock().unwrap().arrival != arrival {
                return;
            }
            let config = crate::config::AppConfig::load_without_secrets();
            crate::sound::play(&config.general.popup_sound);
        });
    }
}

/// Cold launcher probes may run the account shell. Keep them off popup setup and IPC delivery.
fn refresh_task_support(app: AppHandle) {
    tauri::async_runtime::spawn_blocking(move || {
        let terminal = crate::config::AppConfig::load_without_secrets()
            .agent_tasks
            .terminal;
        let supported = crate::integrations::agent_start::has_launcher(terminal);
        let inbox = app.state::<Inbox>();
        if !inbox.inner.lock().unwrap().set_task_support(supported) {
            return;
        }
        if let Err(error) = app.emit_to(
            "popup",
            "settings-updated",
            serde_json::json!({ "newTaskSupported": supported }),
        ) {
            eprintln!("[popup] update task support: {error}");
        }
    });
}

pub(super) fn setup(
    app: &mut tauri::App,
    ipc: super::PopupIpc,
    persistent: bool,
    raise_on_ask: bool,
    pin_preference: bool,
    inbox_pinned: bool,
) -> tauri::Result<()> {
    let (generation, recovered) = ipc.host.expect("shared popup requires a host lease");
    app.manage(super::inbox_window::Mini::default());
    app.manage(super::macos_notify::MacNotifier::new());
    app.manage(
        Inbox::new(ipc.gui_tx, generation, recovered)
            .with_recovery(ipc.recoverable)
            .with_reload_handoff(ipc.reload_handoff),
    );
    let notifications = app
        .state::<super::AppState>()
        .config
        .experimental
        .inbox_system_notifications;
    {
        let inbox = app.state::<Inbox>();
        let mut state = inbox.inner.lock().unwrap();
        state.persistent = persistent;
        state.preferred_persistent = persistent;
        state.raise_on_ask = raise_on_ask;
        state.system_notifications = notifications;
        state.pin_preference = pin_preference;
        state.inbox_pinned = inbox_pinned;
    }
    let app = app.handle().clone();
    refresh_task_support(app.clone());
    super::macos_notify::warmup(&app, persistent && notifications);
    super::gui_host::watch_setup_changes(app.clone());
    super::session_marks_watch::start(app.clone());
    super::agent_refs_watch::start(app.clone());
    crate::preferences_sync::watch_settings(app.clone());
    tauri::async_runtime::spawn(async move {
        let mut reader = ipc.reader;
        loop {
            match crate::ipc::read_msg::<_, ServerMsg>(&mut reader).await {
                Ok(Some(message)) => app.state::<Inbox>().receive(&app, message),
                Ok(None) | Err(_) => {
                    // The daemon is gone (a stop closes the connection after cancelling): a draft
                    // it just handed over is still worth the few moments it takes to keep.
                    app.state::<Inbox>().exit(&app);
                    break;
                }
            }
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    fn show(id: &str) -> ShowPayload {
        serde_json::from_value(serde_json::json!({
            "requestId": id, "source": "test", "lang": "en", "project": "/test",
            "interaction": { "type": "ask", "request": {
                "id": id, "message": { "text": "test", "files": [] }, "questions": [],
                "isMarkdown": true, "selectOnly": false, "single": false, "outputFormat": "text"
            }}
        }))
        .unwrap()
    }
    fn message(id: &str) -> ClientMsg {
        ClientMsg::Answer {
            request_id: id.into(),
            action: crate::models::ChannelAction::Cancel,
            answers: vec![],
            directive: None,
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            wake: false,
        }
    }
    fn key(session: &str) -> DraftKey {
        DraftKey {
            session_key: Some(session.into()),
            fingerprint: "f".into(),
        }
    }
    /// An Ask card, which names its question (a permission card does not).
    fn keyed(id: &str, session: &str) -> ShowPayload {
        let mut show = show(id);
        show.draft_key = Some(key(session));
        show
    }
    #[test]
    fn a_quiet_opening_batch_yields_to_a_question_or_an_alerting_note() {
        let mut queue = Inner::default();
        let mut note = show("n");
        let crate::models::InteractionRequest::Ask(ask) = &mut note.interaction else {
            unreachable!()
        };
        ask.r#async = true;
        queue.insert(note.clone());
        assert!(queue.requests.values().all(quiet_note));
        queue.insert(show("q"));
        assert!(!queue.requests.values().all(quiet_note));
        queue.finish("q", "popup");
        let crate::models::InteractionRequest::Ask(ask) = &mut note.interaction else {
            unreachable!()
        };
        ask.note_alert = true;
        queue.insert(note);
        assert!(!queue.requests.values().all(quiet_note));
    }
    #[test]
    fn workspace_snapshot_includes_the_notification_preference() {
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        for enabled in [true, false] {
            inbox.inner.lock().unwrap().system_notifications = enabled;
            let snapshot = serde_json::to_value(inbox.snapshot()).unwrap();
            assert_eq!(snapshot["systemNotifications"], enabled);
        }
    }

    #[test]
    fn task_support_is_published_in_the_snapshot_then_on_changes() {
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        assert!(!inbox.inner.lock().unwrap().set_task_support(true));
        assert!(inbox.snapshot().new_task_supported);
        assert!(!inbox.inner.lock().unwrap().set_task_support(true));
        assert!(inbox.inner.lock().unwrap().set_task_support(false));
        assert!(!inbox.snapshot().new_task_supported);
    }

    #[test]
    fn classic_round_defers_the_workspace_switch_until_after_idle_reset() {
        let inbox = presented_inbox(&[]);
        inbox.inner.lock().unwrap().preferred_persistent = true;
        let settle = || inbox.inner.lock().unwrap().settle_mode().is_some();
        assert!(!inbox.end_round_with(settle, || unreachable!()));
        assert!(!inbox.persistent());
        assert!(!inbox.adopts_workspace_frame());

        assert!(settle());
        assert!(inbox.persistent());
        assert!(inbox.adopts_workspace_frame());
    }

    #[test]
    fn settings_destination_is_consumed_by_the_first_snapshot_only() {
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        inbox.inner.lock().unwrap().pending_settings = Some("popup#speech".into());
        assert_eq!(
            inbox.snapshot().settings_tab.as_deref(),
            Some("popup#speech")
        );
        assert!(inbox.inner.lock().unwrap().frontend_ready);
        assert!(inbox.snapshot().settings_tab.is_none());
    }

    #[test]
    fn a_reopened_notice_requires_a_pending_request() {
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, true);
        assert!(!inbox.snapshot().recovered);
        inbox.inner.lock().unwrap().insert(show("restored"));
        assert!(inbox.snapshot().recovered);
    }

    #[test]
    fn session_titles_survive_snapshots_and_cannot_revive_finished_requests() {
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        let mut state = inbox.inner.lock().unwrap();
        state.insert(show("a"));
        state.insert(show("b"));
        assert!(state.set_session_title("a", "Task A"));
        assert!(!state.set_session_title("b", "  "));
        assert!(!state.set_session_title("missing", "Other task"));
        drop(state);
        let snapshot = inbox.snapshot();
        let a = snapshot
            .requests
            .iter()
            .find(|show| show.request_id == "a")
            .unwrap();
        let b = snapshot
            .requests
            .iter()
            .find(|show| show.request_id == "b")
            .unwrap();
        assert_eq!(a.agent_session_title.as_deref(), Some("Task A"));
        assert!(b.agent_session_title.is_none());
        let mut state = inbox.inner.lock().unwrap();
        state.finish("a", "popup");
        assert!(!state.set_session_title("a", "Late title"));
        assert!(!state.insert(show("a")));
    }
    #[test]
    fn ended_requests_cannot_be_replayed_or_activated() {
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        inbox.inner.lock().unwrap().insert(show("a"));
        inbox.activate("a").unwrap();
        assert!(inbox.inner.lock().unwrap().finish("a", "popup").is_some());
        assert!(!inbox.inner.lock().unwrap().insert(show("a")));
        assert!(inbox.activate("a").is_err());
        assert!(inbox.snapshot().requests.is_empty());
    }
    fn presented_inbox(ids: &[&str]) -> Inbox {
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        let mut state = inbox.inner.lock().unwrap();
        for id in ids {
            state.insert(show(id));
        }
        state.presented = true;
        drop(state);
        inbox
    }
    fn names(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    /// A session's notes are shown on one page, and each card on it previews and opens its own
    /// attachments: every request on the page is as current as the one the page was opened by.
    #[test]
    fn every_request_on_the_open_page_is_active() {
        let inbox = presented_inbox(&["a", "b", "c", "other"]);
        inbox.activate_page("a", &names(&["a", "b", "c"])).unwrap();
        for id in ["a", "b", "c"] {
            assert!(inbox.active(id), "{id} is on the page");
        }
        assert!(
            !inbox.active("other"),
            "a request off the page stays inactive"
        );
        assert!(!inbox.active("missing"));
    }

    #[test]
    fn activating_a_request_alone_ends_the_page() {
        let inbox = presented_inbox(&["a", "b", "c"]);
        inbox.activate_page("a", &names(&["a", "b", "c"])).unwrap();
        inbox.activate("b").unwrap();
        assert!(inbox.active("b"));
        assert!(!inbox.active("a"));
        assert!(!inbox.active("c"));
        inbox.activate_page("a", &names(&["a", "b"])).unwrap();
        inbox.activate_page("c", &[]).unwrap();
        assert!(inbox.active("c"));
        assert!(!inbox.active("a") && !inbox.active("b"));
    }

    #[test]
    fn a_request_that_ended_leaves_the_page_and_the_rest_stay() {
        let inbox = presented_inbox(&["a", "b", "c"]);
        inbox.activate_page("a", &names(&["a", "b", "c"])).unwrap();
        assert!(inbox.inner.lock().unwrap().finish("b", "popup").is_some());
        assert!(!inbox.active("b"));
        assert!(!inbox.inner.lock().unwrap().page.contains("b"));
        assert!(inbox.active("a") && inbox.active("c"));
        // The request the page was opened by may end too: the others are still on the page.
        assert!(inbox.inner.lock().unwrap().finish("a", "popup").is_some());
        assert!(!inbox.active("a"));
        assert!(inbox.active("c"));
    }

    #[test]
    fn only_a_pending_request_can_share_the_page() {
        let inbox = presented_inbox(&["a", "b"]);
        inbox
            .activate_page("a", &names(&["a", "b", "ghost"]))
            .unwrap();
        assert!(!inbox.active("ghost"));
        assert!(!inbox.inner.lock().unwrap().page.contains("ghost"));
        assert!(inbox.activate_page("ghost", &names(&["a"])).is_err());
        // A refused activation changes nothing.
        assert!(inbox.active("a") && inbox.active("b"));
    }

    #[test]
    fn auxiliary_windows_follow_only_the_current_modes_pin() {
        let inbox = presented_inbox(&["a"]);
        for pinned in [true, false] {
            {
                let mut state = inbox.inner.lock().unwrap();
                state.persistent = true;
                state.inbox_pinned = pinned;
                state.pin_preference = !pinned;
            }
            inbox.set_inbox_visible(false);
            assert!(!inbox.auxiliary_pin());
            inbox.set_inbox_visible(true);
            assert_eq!(inbox.auxiliary_pin(), pinned);
            inbox.inner.lock().unwrap().persistent = false;
            assert_eq!(inbox.auxiliary_pin(), !pinned);
        }
    }

    #[test]
    fn nothing_is_active_while_the_window_is_not_presented() {
        let inbox = presented_inbox(&["a", "b"]);
        inbox.activate_page("a", &names(&["a", "b"])).unwrap();
        inbox.inner.lock().unwrap().presented = false;
        assert!(!inbox.active("a") && !inbox.active("b"));
        inbox.inner.lock().unwrap().presented = true;
        assert!(inbox.active("a") && inbox.active("b"));
    }

    #[test]
    fn completion_feedback_requires_a_local_committed_answer() {
        for (winner, completion, expected) in [
            ("popup", Some(CompletionFeedback::Sent), Some("sent")),
            (
                "popup",
                Some(CompletionFeedback::Submitted),
                Some("submitted"),
            ),
            (
                "popup",
                Some(CompletionFeedback::Cancelled),
                Some("cancelled"),
            ),
            ("popup", None, None),
            ("slack", Some(CompletionFeedback::Sent), None),
            ("system", Some(CompletionFeedback::Submitted), None),
            ("slack", Some(CompletionFeedback::Cancelled), None),
        ] {
            let mut state = Inner::default();
            state.insert(show("a"));
            let (reply, _) = oneshot::channel();
            state.submissions.insert(
                "a".into(),
                PendingSubmission {
                    reply: Some(reply),
                    completion,
                },
            );
            let terminal = state.finish("a", winner).unwrap();
            let payload = serde_json::to_value(terminal).unwrap();
            assert_eq!(payload["requestId"], "a");
            assert_eq!(
                payload.get("completion").and_then(|value| value.as_str()),
                expected
            );
            assert!(
                state.finish("a", winner).is_none(),
                "Cancel and Ack must emit only once"
            );
        }
    }
    #[test]
    fn explicit_cancelled_completion_replaces_stale_submission_for_local_dismiss() {
        let mut state = Inner::default();
        state.insert(show("a"));
        state.submissions.insert(
            "a".into(),
            PendingSubmission {
                reply: None,
                completion: Some(CompletionFeedback::Sent),
            },
        );
        state.submissions.remove("a");
        let terminal = state
            .finish_decision_with_completion(
                "a",
                "popup",
                true,
                false,
                Some("local_dismiss".into()),
                Some(CompletionFeedback::Cancelled),
            )
            .unwrap();
        assert_eq!(terminal.completion, Some(CompletionFeedback::Cancelled));
        assert_eq!(terminal.cancel_reason.as_deref(), Some("local_dismiss"));

        state.insert(show("b"));
        let remote_won = state
            .finish_decision_with_completion(
                "b",
                "remote",
                false,
                false,
                None,
                Some(CompletionFeedback::Cancelled),
            )
            .unwrap();
        assert_eq!(remote_won.completion, None);
    }
    #[test]
    fn late_terminal_retains_timed_out_intent_but_rejection_clears_it() {
        let mut state = Inner::default();
        for id in ["a", "b"] {
            state.insert(show(id));
            let (reply, _) = oneshot::channel();
            state.submissions.insert(
                id.into(),
                PendingSubmission {
                    reply: Some(reply),
                    completion: Some(CompletionFeedback::Sent),
                },
            );
            state.expire_submission(id);
        }
        assert_eq!(
            state.finish("a", "popup").unwrap().completion,
            Some(CompletionFeedback::Sent)
        );
        state.reject("b", "invalid".into());
        assert!(state.requests.contains_key("b"));
        assert_eq!(state.finish("b", "popup").unwrap().completion, None);
    }
    #[tokio::test]
    async fn rejection_keeps_the_pending_form_and_allows_retry() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Arc::new(Inbox::new(tx, 1, false));
        inbox.inner.lock().unwrap().insert(show("a"));
        let submit = {
            let inbox = inbox.clone();
            tokio::spawn(async move { inbox.submit("a", message("a")).await })
        };
        rx.recv().await.unwrap();
        assert!(inbox
            .submit("a", message("a"))
            .await
            .unwrap_err()
            .contains("already being sent"));
        inbox
            .inner
            .lock()
            .unwrap()
            .reject("a", "invalid choice".into());
        assert_eq!(submit.await.unwrap(), Err("invalid choice".into()));
        assert!(inbox.request("a").is_ok());
        assert!(!inbox.inner.lock().unwrap().submissions.contains_key("a"));
    }
    #[tokio::test]
    async fn note_activation_and_rejection_keep_the_exact_popup_contract() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Arc::new(Inbox::new(tx, 1, false));
        let mut note = show("note");
        let crate::models::InteractionRequest::Ask(ask) = &mut note.interaction else {
            panic!("expected an ask");
        };
        ask.r#async = true;
        inbox.inner.lock().unwrap().insert(note);
        inbox.inner.lock().unwrap().insert(show("ordinary"));
        inbox.activate("ordinary").unwrap();
        assert!(rx.try_recv().is_err());
        inbox.activate("note").unwrap();
        assert!(
            matches!(rx.recv().await.unwrap(), ClientMsg::PopupFocused { request_id } if request_id == "note")
        );
        for code in ["needsWake", "unavailable"] {
            let submit = {
                let inbox = inbox.clone();
                tokio::spawn(async move { inbox.submit("note", message("note")).await })
            };
            rx.recv().await.unwrap();
            inbox.inner.lock().unwrap().reject("note", code.into());
            assert_eq!(submit.await.unwrap(), Err(code.into()));
            assert!(inbox.request("note").is_ok());
        }
    }

    #[tokio::test]
    async fn acknowledgements_are_per_request_and_unknown_ids_are_rejected() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Arc::new(Inbox::new(tx, 1, false));
        for id in ["a", "b"] {
            inbox.inner.lock().unwrap().insert(show(id));
        }
        let a = {
            let inbox = inbox.clone();
            tokio::spawn(async move { inbox.submit("a", message("a")).await })
        };
        let b = {
            let inbox = inbox.clone();
            tokio::spawn(async move { inbox.submit("b", message("b")).await })
        };
        rx.recv().await.unwrap();
        rx.recv().await.unwrap();
        assert!(inbox.inner.lock().unwrap().finish("b", "popup").is_some());
        assert_eq!(b.await.unwrap(), Ok(()));
        assert!(inbox.request("a").is_ok());
        assert!(!a.is_finished());
        assert!(inbox.inner.lock().unwrap().finish("a", "popup").is_some());
        assert_eq!(a.await.unwrap(), Ok(()));
        assert!(inbox.submit("missing", message("missing")).await.is_err());
    }

    /// Spec popup-draft-on-cancel D1/D5: only an ask card that is closed because its caller went
    /// away is asked for its draft; every other ending is exactly what it was.
    #[test]
    fn only_an_abandoned_ask_card_is_asked_for_its_draft() {
        let mut state = Inner::default();
        for id in ["abandoned", "answered", "permission"] {
            if id == "permission" {
                state.insert(show(id));
            } else {
                state.insert(keyed(id, "sid:a"));
            }
        }
        let abandoned = state.finish_with("abandoned", "caller", true).unwrap();
        assert!(abandoned.keep_draft);
        assert_eq!(
            state.drafts.get("abandoned").map(|draft| draft.key.clone()),
            Some(key("sid:a"))
        );
        let wire = serde_json::to_value(&abandoned).unwrap();
        assert_eq!(wire["keepDraft"], true);
        assert_eq!(wire["winner"], "caller");

        // Answered elsewhere: the flag is not set, so the user already said what they meant.
        let answered = state.finish_with("answered", "telegram", false).unwrap();
        assert!(!answered.keep_draft);
        assert!(serde_json::to_value(&answered)
            .unwrap()
            .get("keepDraft")
            .is_none());
        // A card with no key (a permission card) has no draft to keep, whatever was asked.
        let permission = state.finish_with("permission", "caller", true).unwrap();
        assert!(!permission.keep_draft);
        // A request the host never held has none either.
        let unknown = state.finish_with("unknown", "system", true).unwrap();
        assert!(!unknown.keep_draft);
        assert_eq!(state.drafts.len(), 1);
        // The ordinary finish never keeps a draft.
        state.insert(keyed("plain", "sid:a"));
        assert!(!state.finish("plain", "popup").unwrap().keep_draft);
        assert_eq!(state.drafts.len(), 1);
        // Ending twice reports once, and the pending draft stays as it was.
        assert!(state.finish_with("abandoned", "caller", true).is_none());
        assert_eq!(state.drafts.len(), 1);
    }

    /// What holds the host: drafts of the asked question only, and only until their time is up.
    #[test]
    fn a_draft_holds_things_up_only_for_its_own_question_and_only_for_a_while() {
        let mut state = Inner::default();
        let start = Instant::now();
        assert_eq!(state.drafts_due(None, start), None);
        state.insert(keyed("a", "sid:a"));
        state.insert(keyed("b", "sid:b"));
        state.finish_with("a", "caller", true).unwrap();
        state.drafts.get_mut("a").unwrap().since = start;
        state.finish_with("b", "caller", true).unwrap();
        state.drafts.get_mut("b").unwrap().since = start + Duration::from_secs(1);

        assert_eq!(
            state.drafts_due(Some(&key("sid:a")), start),
            Some(start + DRAFT_SETTLE)
        );
        assert_eq!(
            state.drafts_due(None, start),
            Some(start + Duration::from_secs(1) + DRAFT_SETTLE),
            "the last one to run out"
        );
        assert_eq!(state.drafts_due(Some(&key("sid:c")), start), None);
        let other_question = DraftKey {
            session_key: Some("sid:a".into()),
            fingerprint: "g".into(),
        };
        assert_eq!(state.drafts_due(Some(&other_question), start), None);
        // Time is up for a: it no longer holds anything, b still does.
        let after_a = start + DRAFT_SETTLE;
        assert_eq!(state.drafts_due(Some(&key("sid:a")), after_a), None);
        assert!(state.drafts_due(None, after_a).is_some());
        assert_eq!(
            state.drafts_due(None, start + Duration::from_secs(1) + DRAFT_SETTLE),
            None
        );
    }

    fn inbox_with_drafts(sessions: &[&str]) -> Arc<Inbox> {
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Arc::new(Inbox::new(tx, 1, false));
        let mut state = inbox.inner.lock().unwrap();
        for session in sessions {
            state.insert(keyed(session, session));
            state.finish_with(session, "caller", true).unwrap();
        }
        drop(state);
        inbox
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_waits_when_nothing_is_being_kept() {
        let inbox = inbox_with_drafts(&[]);
        let start = Instant::now();
        assert!(inbox.drafts_kept(None).await);
        assert_eq!(start.elapsed(), Duration::ZERO);
        // A late or repeated report for a request that is not being kept changes nothing.
        assert!(inbox.pending_draft("zzz").is_none());
        inbox.settle_draft("zzz");
    }

    #[tokio::test(start_paused = true)]
    async fn the_host_waits_for_the_draft_to_be_kept_and_not_a_moment_longer() {
        let inbox = inbox_with_drafts(&["sid:a"]);
        assert_eq!(inbox.pending_draft("sid:a"), Some(key("sid:a")));
        let start = Instant::now();
        let waiter = {
            let inbox = inbox.clone();
            tokio::spawn(async move { inbox.drafts_kept(None).await })
        };
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!waiter.is_finished(), "still being kept");
        inbox.settle_draft("sid:a");
        assert!(waiter.await.unwrap(), "kept in time");
        assert_eq!(start.elapsed(), Duration::from_millis(500));
        assert!(inbox.pending_draft("sid:a").is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn a_page_that_never_answers_holds_the_host_for_a_bounded_time() {
        let inbox = inbox_with_drafts(&["sid:a"]);
        let start = Instant::now();
        assert!(!inbox.drafts_kept(None).await, "gave up, not kept");
        assert_eq!(start.elapsed(), DRAFT_SETTLE);
        // It is given up for good: the next wait does not start the clock again.
        let again = Instant::now();
        assert!(inbox.drafts_kept(None).await);
        assert_eq!(again.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_card_waits_only_for_the_draft_of_its_own_question() {
        let inbox = inbox_with_drafts(&["sid:a", "sid:b"]);
        let start = Instant::now();
        let waiter = {
            let inbox = inbox.clone();
            tokio::spawn(async move { inbox.drafts_kept(Some(&key("sid:a"))).await })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!waiter.is_finished());
        inbox.settle_draft("sid:b");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!waiter.is_finished(), "another question's draft is not its");
        inbox.settle_draft("sid:a");
        assert!(waiter.await.unwrap());
        assert_eq!(start.elapsed(), Duration::from_millis(200));
        // A question with no draft pending at all does not wait either.
        assert!(inbox.drafts_kept(Some(&key("sid:c"))).await);
    }

    #[tokio::test(start_paused = true)]
    async fn every_waiter_hears_that_a_draft_was_kept() {
        let inbox = inbox_with_drafts(&["sid:a"]);
        let waiters: Vec<_> = (0..3)
            .map(|_| {
                let inbox = inbox.clone();
                tokio::spawn(async move { inbox.drafts_kept(Some(&key("sid:a"))).await })
            })
            .collect();
        tokio::time::sleep(Duration::from_millis(50)).await;
        inbox.settle_draft("sid:a");
        for waiter in waiters {
            assert!(waiter.await.unwrap());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn remote_submission_respects_fallback_timeout_even_when_recoverable() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Arc::new(Inbox::new(tx, 1, false).with_recovery(true));
        let mut remote = show("remote/r-timeout");
        remote.origin = Some(crate::ipc::PopupOrigin::Remote(Box::new(
            crate::ipc::RemoteOrigin {
                host_id: "mac-a".into(),
                host_name: "Mac A".into(),
                host_icon: None,
                origin_request_id: "orig-1".into(),
                origin_project_key: "/repo".into(),
                origin_repo: None,
                display_project: "repo".into(),
                origin_sequence: None,
                agent_key: None,
                body_state: "ready".into(),
                popup_kind: "ask".into(),
                from_snapshot: false,
                draft_fingerprint: String::new(),
                view: None,
                attachments: vec![],
            },
        )));
        inbox.inner.lock().unwrap().insert(remote);
        // Pause during daemon updating, then verify the bounded fallback fires once updating ends.
        inbox.inner.lock().unwrap().updating = true;
        let submit = {
            let inbox = inbox.clone();
            tokio::spawn(async move {
                inbox
                    .submit("remote/r-timeout", message("remote/r-timeout"))
                    .await
            })
        };
        let sent = rx.recv().await.unwrap();
        assert!(matches!(sent, ClientMsg::DesktopV7(_)));
        tokio::time::advance(Duration::from_secs(60)).await;
        tokio::task::yield_now().await;
        assert!(
            !submit.is_finished(),
            "must pause timeout while daemon is updating"
        );
        inbox.inner.lock().unwrap().updating = false;
        tokio::time::advance(Duration::from_secs(36)).await;
        assert_eq!(submit.await.unwrap(), Err("timeout".into()));
    }

    #[test]
    fn outdated_host_retires_immediately_only_when_idle_and_hidden() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, true);
        assert!(inbox.mark_outdated(false));
        assert!(inbox.inner.lock().unwrap().outdated);
        // A visible persistent workspace stays open so the user sees the docked reload prompt.
        assert!(!inbox.mark_outdated(true));

        inbox.inner.lock().unwrap().settings_open = true;
        assert!(!inbox.mark_outdated(false));
        inbox.inner.lock().unwrap().settings_open = false;

        inbox.inner.lock().unwrap().presented = true;
        assert!(!inbox.mark_outdated(false));
        inbox.inner.lock().unwrap().presented = false;

        inbox.inner.lock().unwrap().insert(show("r1"));
        assert!(!inbox.mark_outdated(false));
    }
}
