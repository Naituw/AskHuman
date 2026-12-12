//! One-shot, request-scoped draft and view-state handoff for lossless Popup Host reloads.
//!
//! When the user explicitly reloads an adopted (outdated) Popup Host, the retiring process writes
//! every mounted card's in-progress edits and the inbox view state into a private directory under
//! `state/popup-reload-handoff/<handoff_id>/`, then exits once the daemon acknowledges it. The
//! replacement Popup Host loads the handoff once at startup, deletes the directory immediately,
//! and serves per-request drafts strictly by `request_id` without touching reply history or
//! requiring a `session_key`.

use crate::annotations::{
    sanitize, sanitize_attachments, AttachmentAnnotationGroup, UserAnnotation,
};
use crate::app::popup_draft::{self, LoadedAnswer};
use crate::i18n::Lang;
use crate::models::QuestionAnswer;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const HANDOFF_VERSION: u32 = 1;
const HANDOFF_TTL_MS: u64 = 60_000;
const MAX_SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReloadViewState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_browsed: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visited: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secondary: Vec<String>,
    #[serde(default = "default_view")]
    pub view: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac_filter: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub group_order: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<WorkspaceView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceView {
    pub open: bool,
    pub minimized: bool,
    #[serde(default)]
    pub mini: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<WorkspacePreview>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspacePreview {
    pub request_id: String,
    pub index: usize,
    pub question: Option<usize>,
}

fn default_view() -> String {
    "expanded".into()
}

/// Ask or note card state sent from the retiring WebView (images still inline as data URLs).
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskReloadInput {
    #[serde(default)]
    pub answers: Vec<QuestionAnswer>,
    #[serde(default)]
    pub annotations: Vec<UserAnnotation>,
    #[serde(default)]
    pub attachment_annotations: Vec<AttachmentAnnotationGroup>,
    #[serde(default)]
    pub current_question: Option<usize>,
    #[serde(default)]
    pub todo_chosen_ids: Vec<String>,
    #[serde(default)]
    pub directive: Option<crate::daemon::away::Directive>,
}

/// Confirm card state sent from the retiring WebView.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmReloadState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant_level: Option<u8>,
    #[serde(default)]
    pub comment: String,
}

/// Full snapshot submitted by the retiring Popup Host WebView right before exit.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReloadSnapshotInput {
    #[serde(default)]
    pub asks: HashMap<String, AskReloadInput>,
    #[serde(default)]
    pub confirms: HashMap<String, ConfirmReloadState>,
    #[serde(default)]
    pub view: ReloadViewState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedAnswer {
    #[serde(default)]
    selected_options: Vec<String>,
    #[serde(default)]
    user_input: String,
    #[serde(default)]
    images: Vec<SavedImage>,
    #[serde(default)]
    files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedImage {
    path: String,
    media_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    filename: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedAskState {
    #[serde(default)]
    answers: Vec<SavedAnswer>,
    #[serde(default)]
    annotations: Vec<UserAnnotation>,
    #[serde(default)]
    attachment_annotations: Vec<AttachmentAnnotationGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    current_question: Option<usize>,
    #[serde(default)]
    todo_chosen_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    directive: Option<crate::daemon::away::Directive>,
}

/// Native window frame and layout-anchor geometry captured right before reload.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ReloadWindowGeometry {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_y: Option<f64>,
    #[serde(default)]
    pub drift: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_main_width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_main_height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_sidebar: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_preview: Option<f64>,
    #[serde(default)]
    pub focused: bool,
}

impl ReloadWindowGeometry {
    pub fn is_valid(&self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
            && self.width >= 1.0
            && self.height >= 1.0
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedHandoff {
    version: u32,
    handoff_id: String,
    created_at_ms: u64,
    #[serde(default)]
    asks: HashMap<String, SavedAskState>,
    #[serde(default)]
    confirms: HashMap<String, ConfirmReloadState>,
    #[serde(default)]
    view: ReloadViewState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    window: Option<ReloadWindowGeometry>,
}

/// Ask or note draft restored in memory for the replacement Popup Host.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedAskReload {
    pub answers: Vec<LoadedAnswer>,
    pub annotations: Vec<UserAnnotation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachment_annotations: Vec<AttachmentAnnotationGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_question: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub todo_chosen_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directive: Option<crate::daemon::away::Directive>,
    pub missing_images: usize,
}

/// Request-scoped draft returned by `popup_reload_draft_take`.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ReloadDraftPayload {
    Ask(LoadedAskReload),
    Confirm(ConfirmReloadState),
}

/// Consumed handoff kept solely in memory by the replacement Popup Host.
#[derive(Debug, Default)]
pub struct LoadedHandoff {
    pub view: ReloadViewState,
    pub window: Option<ReloadWindowGeometry>,
    asks: HashMap<String, LoadedAskReload>,
    confirms: HashMap<String, ConfirmReloadState>,
}

impl LoadedHandoff {
    pub fn take_draft(&mut self, request_id: &str) -> Option<ReloadDraftPayload> {
        if let Some(ask) = self.asks.remove(request_id) {
            return Some(ReloadDraftPayload::Ask(ask));
        }
        if let Some(confirm) = self.confirms.remove(request_id) {
            return Some(ReloadDraftPayload::Confirm(confirm));
        }
        None
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn validate_handoff_id(id: &str) -> Result<(), String> {
    let parsed = uuid::Uuid::parse_str(id).map_err(|_| "invalid popup reload handoff id")?;
    if parsed.to_string() != id {
        return Err("non-canonical popup reload handoff id".into());
    }
    Ok(())
}

fn base_dir() -> PathBuf {
    crate::paths::state_dir().join("popup-reload-handoff")
}

fn handoff_dir_in(base: &Path, handoff_id: &str) -> Result<PathBuf, String> {
    validate_handoff_id(handoff_id)?;
    Ok(base.join(handoff_id))
}

fn sweep_expired_in(base: &Path, now: u64) {
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let snapshot_path = path.join("snapshot.json");
        let stale = match std::fs::read(&snapshot_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<PersistedHandoff>(&bytes).ok())
        {
            Some(handoff) => now.saturating_sub(handoff.created_at_ms) > HANDOFF_TTL_MS,
            None => std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .is_some_and(|d| now.saturating_sub(d.as_millis() as u64) > HANDOFF_TTL_MS),
        };
        if stale {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

#[cfg(unix)]
fn set_private_dir(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
fn set_private_dir(_path: &Path) {}

#[cfg(unix)]
fn set_private_file(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn set_private_file(_path: &Path) {}

/// Write the retiring host's snapshot atomically under `state/popup-reload-handoff/<handoff_id>`.
pub fn write_handoff(
    handoff_id: &str,
    snapshot: ReloadSnapshotInput,
    window: Option<ReloadWindowGeometry>,
    lang: Lang,
) -> Result<(), String> {
    write_handoff_in(&base_dir(), handoff_id, snapshot, window, lang, now_ms())
}

fn write_handoff_in(
    base: &Path,
    handoff_id: &str,
    snapshot: ReloadSnapshotInput,
    window: Option<ReloadWindowGeometry>,
    lang: Lang,
    created_at_ms: u64,
) -> Result<(), String> {
    sweep_expired_in(base, created_at_ms);
    let dir = handoff_dir_in(base, handoff_id)?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create handoff dir: {e}"))?;
    set_private_dir(base);
    set_private_dir(&dir);

    let images_root = dir.join("images");
    let mut asks = HashMap::new();
    for (idx, (request_id, ask)) in snapshot.asks.into_iter().enumerate() {
        let annotations = sanitize(ask.annotations, true);
        let attachment_annotations =
            sanitize_attachments(ask.attachment_annotations, true, annotations.len());
        let mut saved_answers = Vec::with_capacity(ask.answers.len());
        for (q_idx, answer) in ask.answers.into_iter().enumerate() {
            let mut saved_images = Vec::new();
            if !answer.images.is_empty() {
                let q_dir = images_root.join(format!("r{idx}-q{q_idx}"));
                if std::fs::create_dir_all(&q_dir).is_ok() {
                    set_private_dir(&images_root);
                    set_private_dir(&q_dir);
                    if let Ok(paths) =
                        crate::cli::image_writer::save_into_dir(&answer.images, &q_dir, lang)
                    {
                        for (path, original) in paths.into_iter().zip(answer.images.iter()) {
                            set_private_file(Path::new(&path));
                            saved_images.push(SavedImage {
                                path,
                                media_type: original.media_type.clone(),
                                filename: original.filename.clone(),
                            });
                        }
                    }
                }
            }
            saved_answers.push(SavedAnswer {
                selected_options: answer.selected_options,
                user_input: answer.user_input.unwrap_or_default(),
                images: saved_images,
                files: answer.files,
            });
        }
        let has_content = !annotations.is_empty()
            || !attachment_annotations.is_empty()
            || !ask.todo_chosen_ids.is_empty()
            || ask.directive.is_some()
            || ask.current_question.is_some_and(|q| q > 0)
            || saved_answers.iter().any(|a| {
                !a.selected_options.is_empty()
                    || !a.user_input.is_empty()
                    || !a.images.is_empty()
                    || !a.files.is_empty()
            });
        if has_content {
            asks.insert(
                request_id,
                SavedAskState {
                    answers: saved_answers,
                    annotations,
                    attachment_annotations,
                    current_question: ask.current_question,
                    todo_chosen_ids: ask.todo_chosen_ids,
                    directive: ask.directive,
                },
            );
        }
    }

    let confirms: HashMap<String, ConfirmReloadState> = snapshot
        .confirms
        .into_iter()
        .filter(|(_, confirm)| {
            confirm.choice_index.is_some()
                || confirm.variant_level.is_some()
                || !confirm.comment.is_empty()
        })
        .collect();

    let persisted = PersistedHandoff {
        version: HANDOFF_VERSION,
        handoff_id: handoff_id.to_string(),
        created_at_ms,
        asks,
        confirms,
        view: snapshot.view,
        window: window.filter(ReloadWindowGeometry::is_valid),
    };
    let bytes =
        serde_json::to_vec(&persisted).map_err(|e| format!("cannot encode reload handoff: {e}"))?;
    crate::ios::store::write_private(&dir.join("snapshot.json"), &bytes)
        .map_err(|e| format!("cannot save reload handoff: {e}"))?;
    Ok(())
}

/// Load a one-shot handoff into memory and immediately remove its files from disk.
pub fn load_and_consume(handoff_id: &str) -> Option<LoadedHandoff> {
    load_and_consume_in(&base_dir(), handoff_id, now_ms())
}

fn load_and_consume_in(base: &Path, handoff_id: &str, now: u64) -> Option<LoadedHandoff> {
    sweep_expired_in(base, now);
    let dir = handoff_dir_in(base, handoff_id).ok()?;
    let snapshot_path = dir.join("snapshot.json");
    let loaded = (|| -> Option<LoadedHandoff> {
        let meta = std::fs::metadata(&snapshot_path).ok()?;
        if meta.len() as usize > MAX_SNAPSHOT_BYTES {
            return None;
        }
        let bytes = std::fs::read(&snapshot_path).ok()?;
        let persisted: PersistedHandoff = serde_json::from_slice(&bytes).ok()?;
        if persisted.version != HANDOFF_VERSION || persisted.handoff_id != handoff_id {
            return None;
        }
        if now.saturating_sub(persisted.created_at_ms) > HANDOFF_TTL_MS {
            return None;
        }
        let mut asks = HashMap::with_capacity(persisted.asks.len());
        for (request_id, saved) in persisted.asks {
            let mut missing_images = 0usize;
            let answers = saved
                .answers
                .into_iter()
                .map(|answer| {
                    let mut images = Vec::with_capacity(answer.images.len());
                    for saved_image in answer.images {
                        match popup_draft::read_image(&saved_image.path) {
                            Ok(mut img) => {
                                if !saved_image.media_type.is_empty() {
                                    img.media_type = saved_image.media_type;
                                }
                                if saved_image.filename.is_some() {
                                    img.filename = saved_image.filename;
                                }
                                images.push(img);
                            }
                            Err(_) => missing_images += 1,
                        }
                    }
                    LoadedAnswer {
                        selected_options: answer.selected_options,
                        user_input: answer.user_input,
                        images,
                        files: answer
                            .files
                            .into_iter()
                            .filter(|path| !popup_draft::file_gone(path))
                            .collect(),
                    }
                })
                .collect();
            asks.insert(
                request_id,
                LoadedAskReload {
                    answers,
                    annotations: saved.annotations,
                    attachment_annotations: saved.attachment_annotations,
                    current_question: saved.current_question,
                    todo_chosen_ids: saved.todo_chosen_ids,
                    directive: saved.directive,
                    missing_images,
                },
            );
        }
        Some(LoadedHandoff {
            view: persisted.view,
            window: persisted.window.filter(ReloadWindowGeometry::is_valid),
            asks,
            confirms: persisted.confirms,
        })
    })();
    let _ = std::fs::remove_dir_all(&dir);
    loaded
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    #[test]
    fn roundtrip_preserves_ask_confirm_images_annotations_and_consumes_once() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("handoff");
        let reply_file = temp.path().join("kept.txt");
        let gone_file = temp.path().join("missing.txt");
        std::fs::write(&reply_file, b"hello").unwrap();

        let handoff_id = uuid::Uuid::new_v4().to_string();
        let png_b64 = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\nbody");
        let input: ReloadSnapshotInput = serde_json::from_value(serde_json::json!({
            "asks": {
                "req-ask": {
                    "answers": [{
                        "selectedOptions": ["Option A"],
                        "userInput": "typed in progress",
                        "images": [{
                            "data": format!("data:image/png;base64,{png_b64}"),
                            "mediaType": "image/png",
                            "filename": "clip.png"
                        }],
                        "files": [reply_file.to_string_lossy(), gone_file.to_string_lossy()]
                    }],
                    "annotations": [{"quote": "hello", "note": "check this"}],
                    "attachmentAnnotations": [{
                        "kind": "text",
                        "target": {"kind": "attachment", "index": 0, "path": "/a.md"},
                        "entries": [{"quote": "line", "note": "fix"}]
                    }],
                    "currentQuestion": 1,
                    "todoChosenIds": ["todo-1"],
                    "directive": {"kind": "away", "scope": "global", "note": "stepping out"}
                }
            },
            "confirms": {
                "req-confirm": {
                    "choiceIndex": 1,
                    "variantLevel": 2,
                    "comment": "only for this path"
                }
            },
            "view": {
                "activeRequestId": "req-ask",
                "workspace": {
                    "open": true, "minimized": true, "mini": true,
                    "preview": { "requestId": "req-ask", "index": 0 }
                },
                "lastBrowsed": "req-confirm",
                "visited": ["req-ask", "req-confirm"],
                "secondary": ["req-confirm"],
                "view": "expanded",
                "macFilter": "all",
                "groupOrder": ["/repo"]
            }
        }))
        .unwrap();

        let window = ReloadWindowGeometry {
            x: 420.0,
            y: 180.0,
            width: 886.0,
            height: 700.0,
            anchor_x: Some(666.0),
            anchor_y: Some(180.0),
            drift: 12.0,
            preferred_main_width: Some(640.0),
            preferred_main_height: Some(700.0),
            preferred_sidebar: Some(240.0),
            preferred_preview: Some(460.0),
            focused: true,
        };
        write_handoff_in(
            &base,
            &handoff_id,
            input,
            Some(window.clone()),
            Lang::En,
            10_000,
        )
        .unwrap();
        assert!(base.join(&handoff_id).join("snapshot.json").is_file());

        let mut loaded = load_and_consume_in(&base, &handoff_id, 10_500).unwrap();
        assert_eq!(loaded.window, Some(window));
        let workspace = loaded.view.workspace.as_ref().unwrap();
        assert!(workspace.open && workspace.minimized && workspace.mini);
        assert_eq!(workspace.preview.as_ref().unwrap().request_id, "req-ask");
        assert!(
            !base.join(&handoff_id).exists(),
            "handoff directory must be purged immediately after loading"
        );
        assert!(
            load_and_consume_in(&base, &handoff_id, 10_600).is_none(),
            "handoff is strictly single-use"
        );
        assert_eq!(loaded.view.active_request_id.as_deref(), Some("req-ask"));
        assert_eq!(loaded.view.visited, vec!["req-ask", "req-confirm"]);
        assert_eq!(loaded.view.secondary, vec!["req-confirm"]);

        let Some(ReloadDraftPayload::Ask(ask)) = loaded.take_draft("req-ask") else {
            panic!("expected Ask reload draft");
        };
        assert_eq!(ask.answers[0].selected_options, vec!["Option A"]);
        assert_eq!(ask.answers[0].user_input, "typed in progress");
        assert_eq!(ask.answers[0].images.len(), 1);
        assert_eq!(
            ask.answers[0].images[0].filename.as_deref(),
            Some("clip.png")
        );
        assert!(ask.answers[0].images[0].data.contains(&png_b64));
        assert_eq!(
            ask.answers[0].files,
            vec![reply_file.to_string_lossy().to_string()]
        );
        assert_eq!(ask.annotations.len(), 1);
        assert_eq!(ask.attachment_annotations.len(), 1);
        assert_eq!(ask.current_question, Some(1));
        assert_eq!(ask.todo_chosen_ids, vec!["todo-1"]);
        assert!(ask.directive.is_some());
        assert_eq!(ask.missing_images, 0);
        assert!(loaded.take_draft("req-ask").is_none());

        let Some(ReloadDraftPayload::Confirm(confirm)) = loaded.take_draft("req-confirm") else {
            panic!("expected Confirm reload draft");
        };
        assert_eq!(confirm.choice_index, Some(1));
        assert_eq!(confirm.variant_level, Some(2));
        assert_eq!(confirm.comment, "only for this path");
    }

    #[test]
    fn rejects_invalid_ids_and_sweeps_expired_handoffs() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("handoff");
        assert!(write_handoff_in(
            &base,
            "../escape",
            ReloadSnapshotInput::default(),
            None,
            Lang::En,
            1000
        )
        .is_err());

        let stale_id = uuid::Uuid::new_v4().to_string();
        write_handoff_in(
            &base,
            &stale_id,
            ReloadSnapshotInput::default(),
            None,
            Lang::En,
            1_000,
        )
        .unwrap();
        assert!(load_and_consume_in(&base, &stale_id, 1_000 + HANDOFF_TTL_MS + 1).is_none());
        assert!(!base.join(&stale_id).exists());
    }
}
