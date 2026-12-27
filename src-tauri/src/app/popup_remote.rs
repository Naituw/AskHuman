//! Translate the native popup form to an Origin-owned operation before crossing IPC.
use super::attachment_owner::{parse_popup_remote_history_owner, underlying_request_id};
use super::popup_inbox::{Inbox, RemoteAssetKey, RemoteInflight, RemoteSavedInfo};
use crate::ios::wire;
use crate::ipc::{ClientMsg, DesktopEvent, DesktopOp, PopupOrigin, PopupRef};
use crate::models::FileAttachment;
use base64::Engine as _;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

const EXPORT_CACHE_TTL_SECS: u64 = 24 * 60 * 60;
const EXPORT_CACHE_MAX_BYTES: u64 = 200 * 1024 * 1024;
const EXPORT_PRUNE_INTERVAL_SECS: u64 = 5 * 60;
const EXPORT_PRUNE_BYTE_THRESHOLD: u64 = 32 * 1024 * 1024;
const MAX_FILENAME_BYTES: usize = 180;
const MAX_EXTENSION_BYTES: usize = 32;

#[derive(Clone, Debug)]
pub struct RemoteAssetMeta {
    pub name: String,
    pub too_large: bool,
    pub gone: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDocumentImageResult {
    pub index: usize,
    pub asset_id: String,
    pub name: String,
    pub size: u64,
    pub thumb_data_url: Option<String>,
    pub ready_export_path: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFetchResult {
    pub export_path: String,
    pub name: String,
    pub size: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDownloadResult {
    pub path: String,
    pub file_name: String,
    pub export_path: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAttachmentStates {
    pub ready_paths: HashMap<usize, String>,
    pub saved_files: HashMap<usize, RemoteSavedInfo>,
    pub history_ready_paths: HashMap<String, String>,
}

struct InflightGuard<'a> {
    map: &'a std::sync::Mutex<HashMap<RemoteAssetKey, Arc<RemoteInflight>>>,
    key: RemoteAssetKey,
    generation: u64,
}

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        let mut guard = self.map.lock().unwrap();
        if guard
            .get(&self.key)
            .is_some_and(|entry| entry.generation == self.generation)
        {
            guard.remove(&self.key);
        }
    }
}

/// Classify backend remote-download errors into preview `Unavailable` reasons when applicable.
pub fn classify_remote_preview_error(err: &str) -> Option<&'static str> {
    let lower = err.to_ascii_lowercase();
    if lower.contains("toolarge")
        || lower.contains("too_large")
        || lower.contains("transfer limit")
        || lower.contains("size limit")
    {
        return Some("tooLarge");
    }
    if lower.contains("no longer available")
        || lower.contains("does not exist")
        || lower.contains("notfound")
        || lower.contains("not_found")
        || lower == "gone"
    {
        return Some("missing");
    }
    None
}

impl Inbox {
    pub(super) async fn address_submission(
        &self,
        id: &str,
        message: ClientMsg,
    ) -> Result<ClientMsg, String> {
        let show = self.request(id)?;
        let Some(request) = show.remote_ref() else {
            return Ok(message);
        };
        let Some(PopupOrigin::Remote(origin)) = show.origin else {
            unreachable!()
        };
        let op_id = uuid::Uuid::new_v4().to_string();
        if let ClientMsg::Answer {
            action: crate::models::ChannelAction::Cancel,
            ..
        } = &message
        {
            if origin.view.is_none() {
                let op = if matches!(origin.popup_kind.as_str(), "confirm" | "permission") {
                    DesktopOp::PopupConfirm {
                        submission: wire::ConfirmDecide {
                            client_msg_id: op_id,
                            request_id: request.origin_request_id.clone(),
                            wire_index: None,
                            dismiss: true,
                            input: None,
                        },
                        request,
                    }
                } else {
                    DesktopOp::PopupAnswer {
                        submission: wire::AnswerSubmit {
                            client_msg_id: op_id,
                            request_id: request.origin_request_id.clone(),
                            action: "cancel".into(),
                            answers: Vec::new(),
                            todo_ids: Vec::new(),
                            directive: None,
                            annotations: Vec::new(),
                            attachment_annotations: Vec::new(),
                            wake: false,
                        },
                        request,
                    }
                };
                return Ok(ClientMsg::DesktopV7(Box::new(op)));
            }
        }
        let view = origin
            .view
            .ok_or("waiting for the complete request from Origin")?;
        let op = match message {
            ClientMsg::Answer {
                action,
                answers,
                directive,
                annotations,
                attachment_annotations,
                wake,
                ..
            } => {
                let ask = view.ask.as_ref().ok_or("this request is a confirmation")?;
                let mut items = Vec::new();
                let mut todo_ids = Vec::new();
                for (q, answer) in answers.into_iter().enumerate() {
                    let question = ask.questions.get(q).ok_or("unknown question")?;
                    let mut sel = Vec::new();
                    for text in answer.selected_options {
                        sel.push(
                            question
                                .options
                                .iter()
                                .position(|o| o.text == text)
                                .ok_or("unknown choice")?,
                        );
                    }
                    let mut files = Vec::new();
                    for path in answer.files {
                        let path = std::path::Path::new(&path);
                        let name = path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .ok_or("invalid attachment name")?;
                        let metadata =
                            tokio::fs::metadata(path).await.map_err(|e| e.to_string())?;
                        if metadata.len() > wire::MAX_ASSET_BYTES {
                            return Err("attachment too large".into());
                        }
                        files.push(
                            self.upload(
                                &request,
                                name,
                                crate::ios::views::mime_for(name),
                                tokio::fs::read(path).await.map_err(|e| e.to_string())?,
                            )
                            .await?,
                        );
                    }
                    let mut images = Vec::new();
                    for image in answer.images {
                        let data = image
                            .data
                            .split_once(',')
                            .map_or(image.data.as_str(), |(_, s)| s);
                        let bytes = base64::engine::general_purpose::STANDARD
                            .decode(data)
                            .map_err(|e| e.to_string())?;
                        images.push(
                            self.upload(
                                &request,
                                image.filename.as_deref().unwrap_or("image"),
                                &image.media_type,
                                bytes,
                            )
                            .await?,
                        );
                    }
                    todo_ids.extend(answer.todo_ids);
                    items.push(wire::AnswerItem {
                        q,
                        sel,
                        text: answer.user_input,
                        files,
                        images,
                    });
                }
                let directive = directive
                    .map(|d| serde_json::from_value(serde_json::json!(d)))
                    .transpose()
                    .map_err(|e| e.to_string())?;
                let mapped_attachment_annotations = {
                    let assets = self.remote_dynamic_assets.lock().unwrap();
                    map_remote_attachment_annotations(
                        &view,
                        &origin.attachments,
                        assets.get(id).map(Vec::as_slice).unwrap_or_default(),
                        &items,
                        attachment_annotations,
                    )
                };
                DesktopOp::PopupAnswer {
                    submission: wire::AnswerSubmit {
                        client_msg_id: op_id,
                        request_id: view.id,
                        action: match action {
                            crate::models::ChannelAction::Send => "send",
                            crate::models::ChannelAction::Cancel => "cancel",
                        }
                        .into(),
                        answers: items,
                        todo_ids,
                        directive,
                        annotations,
                        attachment_annotations: mapped_attachment_annotations,
                        wake,
                    },
                    request,
                }
            }
            ClientMsg::ConfirmAnswer {
                choice_index,
                comment,
                ..
            } => {
                let confirm = view.confirm.ok_or("this request is a question")?;
                let wire_index = confirm
                    .choices
                    .get(choice_index)
                    .ok_or("unknown confirmation choice")?
                    .wire_index;
                DesktopOp::PopupConfirm {
                    submission: wire::ConfirmDecide {
                        client_msg_id: op_id,
                        request_id: view.id,
                        wire_index: Some(wire_index),
                        dismiss: false,
                        input: comment,
                    },
                    request,
                }
            }
            ClientMsg::DesktopV7(op) if op.request() == Some(&request) => {
                return Ok(ClientMsg::DesktopV7(op))
            }
            _ => return Err("unexpected remote form operation".into()),
        };
        Ok(ClientMsg::DesktopV7(Box::new(op)))
    }
    async fn upload(
        &self,
        request: &PopupRef,
        name: &str,
        mime: &str,
        bytes: Vec<u8>,
    ) -> Result<String, String> {
        if bytes.is_empty() {
            return Err("empty attachment".into());
        }
        if bytes.len() as u64 > wire::MAX_ASSET_BYTES {
            return Err("attachment too large".into());
        }
        let id = crate::ios::crypto::new_id();
        let mut events = self.upload_events.subscribe();
        let chunks: Vec<&[u8]> = bytes.chunks(wire::ASSET_CHUNK_BYTES).collect();
        let total_chunks = chunks.len() as u64;
        let upload = wire::UploadBegin {
            upload_id: id.clone(),
            name: name.into(),
            mime: mime.into(),
            size: bytes.len() as u64,
            chunks: total_chunks,
            sha256: format!("{:x}", Sha256::digest(&bytes)),
            scope: wire::UploadScope {
                request_id: Some(request.origin_request_id.clone()),
                agent_key: None,
                task_id: None,
            },
        };
        self.send(ClientMsg::DesktopV7(Box::new(
            DesktopOp::PopupUploadBegin {
                request: request.clone(),
                upload,
            },
        )))?;
        let result = async {
            loop {
                let ack = tokio::time::timeout(Duration::from_secs(15), async {
                    loop {
                        match events.recv().await {
                            Ok((host, ack))
                                if host == request.target_host && ack.upload_id == id =>
                            {
                                return Ok::<_, String>(ack);
                            }
                            Ok(_) => continue,
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(_) => return Err("upload channel closed".into()),
                        }
                    }
                })
                .await
                .map_err(|_| "upload acknowledgement timed out")??;
                match ack.status.as_str() {
                    "complete" => return Ok(id.clone()),
                    "ok" => {
                        if ack.next_index >= total_chunks {
                            return Err("invalid upload acknowledgement".into());
                        }
                        let window_end =
                            (ack.next_index + wire::UPLOAD_ACK_EVERY_CHUNKS).min(total_chunks);
                        for idx in ack.next_index..window_end {
                            let chunk = chunks
                                .get(idx as usize)
                                .ok_or("invalid upload acknowledgement")?;
                            self.send(ClientMsg::DesktopV7(Box::new(
                                DesktopOp::PopupUploadChunk {
                                    request: request.clone(),
                                    upload_id: id.clone(),
                                    index: idx,
                                    data: base64::engine::general_purpose::STANDARD.encode(chunk),
                                },
                            )))?;
                        }
                    }
                    _ => return Err(ack.reason.unwrap_or_else(|| "upload rejected".into())),
                }
            }
        }
        .await;
        if result.is_err() {
            let _ = self.send(ClientMsg::DesktopV7(Box::new(
                DesktopOp::PopupUploadCancel {
                    request: request.clone(),
                    upload_id: id,
                },
            )));
        }
        result
    }

    pub(super) fn clear_remote_assets_for(&self, id: &str) -> tauri::async_runtime::JoinHandle<()> {
        // Revoke transient preview caches and wake any in-flight waiters before the terminal
        // event. Exported drag/open files remain on disk under `remote_export_root` (bounded by
        // TTL/size pruning) so dropped paths in terminals or external apps stay valid after the
        // popup closes.
        self.remote_dynamic_assets.lock().unwrap().remove(id);
        self.remote_assets
            .lock()
            .unwrap()
            .retain(|(req_id, _, _), _| req_id != id);
        self.remote_history_assets
            .lock()
            .unwrap()
            .retain(|(req_id, _), _| req_id != id);
        self.remote_history_asset_meta
            .lock()
            .unwrap()
            .retain(|(req_id, _), _| req_id != id);
        self.remote_history_inline_assets
            .lock()
            .unwrap()
            .retain(|(req_id, _), _| req_id != id);
        self.remote_exported_paths
            .lock()
            .unwrap()
            .retain(|key, _| key.request_id() != id);
        self.remote_saved_paths
            .lock()
            .unwrap()
            .retain(|key, _| key.request_id() != id);
        self.remote_active_preview_gens
            .lock()
            .unwrap()
            .retain(|owner_id, _| underlying_request_id(owner_id) != id);
        let retired: Vec<Arc<RemoteInflight>> = {
            let mut map = self.remote_inflight.lock().unwrap();
            let keys: Vec<RemoteAssetKey> = map
                .keys()
                .filter(|key| key.request_id() == id)
                .cloned()
                .collect();
            keys.into_iter().filter_map(|k| map.remove(&k)).collect()
        };
        for entry in retired {
            entry.tx.send_if_modified(|slot| {
                if slot.is_none() {
                    *slot = Some(Err("popup request is no longer pending".into()));
                    true
                } else {
                    false
                }
            });
        }
        let req_dir = self.remote_request_dir(id);
        tauri::async_runtime::spawn_blocking(move || {
            let _ = std::fs::remove_dir_all(req_dir);
        })
    }

    pub(super) fn clear_all_remote_assets(&self) {
        self.remote_dynamic_assets.lock().unwrap().clear();
        self.remote_assets.lock().unwrap().clear();
        self.remote_history_assets.lock().unwrap().clear();
        self.remote_history_asset_meta.lock().unwrap().clear();
        self.remote_history_inline_assets.lock().unwrap().clear();
        self.remote_exported_paths.lock().unwrap().clear();
        self.remote_saved_paths.lock().unwrap().clear();
        self.remote_active_preview_gens.lock().unwrap().clear();
        let retired: Vec<Arc<RemoteInflight>> = self
            .remote_inflight
            .lock()
            .unwrap()
            .drain()
            .map(|(_, entry)| entry)
            .collect();
        for entry in retired {
            entry.tx.send_if_modified(|slot| {
                if slot.is_none() {
                    *slot = Some(Err("popup request is no longer pending".into()));
                    true
                } else {
                    false
                }
            });
        }
        let _ = std::fs::remove_dir_all(&self.remote_asset_root);
    }

    fn remote_request_dir(&self, id: &str) -> PathBuf {
        let hash = format!("{:x}", Sha256::digest(id.as_bytes()));
        self.remote_asset_root.join(&hash[..24])
    }

    fn next_remote_transfer_generation(&self) -> u64 {
        self.remote_transfer_gen.fetch_add(1, Ordering::Relaxed)
    }

    /// Allocate a globally unique transport generation for a preview read and supersede any
    /// previous preview transfer belonging to the same preview owner.
    pub fn begin_remote_preview_transfer(&self, owner_id: &str, ui_generation: u64) -> u64 {
        let wire_gen = self.next_remote_transfer_generation();
        let superseded = {
            let mut gens = self.remote_active_preview_gens.lock().unwrap();
            match gens.get(owner_id).copied() {
                Some((prev_ui, _)) if prev_ui > ui_generation => None,
                Some((_, prev_wire)) => {
                    gens.insert(owner_id.to_owned(), (ui_generation, wire_gen));
                    Some(prev_wire)
                }
                None => {
                    gens.insert(owner_id.to_owned(), (ui_generation, wire_gen));
                    None
                }
            }
        };
        if let Some(prev_wire) = superseded {
            self.cancel_remote_preview_wire(owner_id, prev_wire);
        }
        wire_gen
    }

    /// Clear the active preview transfer mapping once `wire_generation` finishes.
    pub fn finish_remote_preview_transfer(&self, owner_id: &str, wire_generation: u64) {
        let mut gens = self.remote_active_preview_gens.lock().unwrap();
        if gens
            .get(owner_id)
            .is_some_and(|(_, wire)| *wire == wire_generation)
        {
            gens.remove(owner_id);
        }
    }

    /// Cancel the active preview transfer for `owner_id` if it was started at or before
    /// `ui_generation` (for example when closing the preview panel increments the UI token).
    pub fn cancel_remote_preview_transfer(&self, owner_id: &str, ui_generation: u64) {
        let wire_to_cancel = {
            let mut gens = self.remote_active_preview_gens.lock().unwrap();
            match gens.get(owner_id).copied() {
                Some((active_ui, active_wire)) if active_ui <= ui_generation => {
                    gens.remove(owner_id);
                    Some(active_wire)
                }
                _ => None,
            }
        };
        if let Some(wire_gen) = wire_to_cancel {
            self.cancel_remote_preview_wire(owner_id, wire_gen);
        }
    }

    /// Cancel a specific transport generation unless a non-preview action promoted it.
    pub fn cancel_remote_preview_wire(&self, owner_id: &str, wire_generation: u64) {
        self.finish_remote_preview_transfer(owner_id, wire_generation);
        let req_id = underlying_request_id(owner_id);
        let retired = {
            let mut map = self.remote_inflight.lock().unwrap();
            let matching_key = map
                .iter()
                .find(|(key, entry)| {
                    key.request_id() == req_id && entry.generation == wire_generation
                })
                .map(|(key, _)| key.clone());
            if let Some(key) = matching_key {
                if let Some(entry) = map.get(&key) {
                    if !entry.cancelable.load(Ordering::Acquire) {
                        return;
                    }
                }
                map.remove(&key)
            } else {
                None
            }
        };
        if let Some(entry) = retired {
            entry.tx.send_if_modified(|slot| {
                if slot.is_none() {
                    *slot = Some(Err("remote attachment download cancelled".into()));
                    true
                } else {
                    false
                }
            });
        }
        if let Ok(show) = self.request(req_id) {
            if let Some(request) = show.remote_ref() {
                let _ = self.send(ClientMsg::DesktopV7(Box::new(DesktopOp::PopupLoadCancel {
                    request,
                    generation: wire_generation,
                })));
            }
        }
    }

    pub fn cached_remote_preview_file(
        &self,
        id: &str,
        index: usize,
    ) -> Result<FileAttachment, String> {
        let show = self.request(id)?;
        let Some(PopupOrigin::Remote(origin)) = show.origin else {
            return Err("not a remote popup".into());
        };
        let asset = self
            .remote_asset_at(id, &origin, index)
            .ok_or_else(|| "invalid attachment index".to_string())?;
        let path = self
            .remote_assets
            .lock()
            .unwrap()
            .get(&(id.to_owned(), index, None))
            .cloned()
            .filter(|path| path.is_file())
            .ok_or_else(|| "remote attachment has not been downloaded yet".to_string())?;
        Ok(FileAttachment {
            path: path.to_string_lossy().into_owned(),
            name: asset.name.clone(),
            size: asset.size,
            is_image: asset.is_image,
        })
    }

    pub async fn resolve_remote_preview_file(
        &self,
        id: &str,
        index: usize,
        generation: u64,
        variant: Option<String>,
    ) -> Result<FileAttachment, String> {
        self.resolve_remote_preview_file_inner(id, index, generation, variant, true)
            .await
    }

    async fn resolve_remote_preview_file_inner(
        &self,
        id: &str,
        index: usize,
        generation: u64,
        variant: Option<String>,
        cancelable: bool,
    ) -> Result<FileAttachment, String> {
        let show = self.request(id)?;
        let request = show
            .remote_ref()
            .ok_or_else(|| "not a remote popup".to_string())?;
        let Some(PopupOrigin::Remote(origin)) = show.origin else {
            unreachable!()
        };
        let asset = self
            .remote_asset_at(id, &origin, index)
            .ok_or_else(|| "invalid attachment index".to_string())?;
        if asset.gone {
            return Err("remote attachment is no longer available".into());
        }
        if asset.too_large {
            return Err("remote attachment exceeds transfer limit".into());
        }
        let cache_key = (id.to_owned(), index, variant.clone());
        let inflight_key = RemoteAssetKey::Request {
            id: id.to_owned(),
            index,
            variant: variant.clone(),
        };

        for _ in 0..2 {
            if let Some(existing) = self.remote_assets.lock().unwrap().get(&cache_key).cloned() {
                if existing.is_file() {
                    return Ok(FileAttachment {
                        path: existing.to_string_lossy().into_owned(),
                        name: asset.name,
                        size: asset.size,
                        is_image: asset.is_image,
                    });
                }
            }

            let slot = {
                let mut map = self.remote_inflight.lock().unwrap();
                if let Some(entry) = map.get(&inflight_key) {
                    if !cancelable {
                        entry.cancelable.store(false, Ordering::Release);
                    }
                    Err(entry.rx.clone())
                } else {
                    let (tx, rx) = tokio::sync::watch::channel(None);
                    let entry = Arc::new(RemoteInflight {
                        generation,
                        cancelable: AtomicBool::new(cancelable),
                        tx,
                        rx,
                    });
                    map.insert(inflight_key.clone(), entry.clone());
                    Ok(entry)
                }
            };

            match slot {
                Ok(entry) => {
                    let _guard = InflightGuard {
                        map: &self.remote_inflight,
                        key: inflight_key.clone(),
                        generation,
                    };
                    let mut cancel_rx = entry.rx.clone();
                    let result = self
                        .fetch_remote_preview_bytes(
                            id,
                            &request,
                            index,
                            generation,
                            variant.clone(),
                            &asset,
                            &mut cancel_rx,
                        )
                        .await;
                    entry.tx.send_if_modified(|slot| {
                        if slot.is_none() {
                            *slot = Some(result.clone());
                            true
                        } else {
                            false
                        }
                    });
                    return result;
                }
                Err(mut rx) => {
                    if rx.wait_for(|v| v.is_some()).await.is_ok() {
                        if let Some(res) = rx.borrow().clone() {
                            return res;
                        }
                    }
                    // Initiator future dropped before producing a result; retry as the new initiator.
                }
            }
        }
        Err("remote attachment download cancelled".into())
    }

    #[allow(clippy::too_many_arguments)]
    async fn fetch_remote_preview_bytes(
        &self,
        id: &str,
        request: &PopupRef,
        index: usize,
        generation: u64,
        variant: Option<String>,
        asset: &wire::AssetRef,
        cancel_rx: &mut tokio::sync::watch::Receiver<Option<Result<FileAttachment, String>>>,
    ) -> Result<FileAttachment, String> {
        let mut events = self.asset_events.subscribe();
        self.send(ClientMsg::DesktopV7(Box::new(DesktopOp::PopupAssetGet {
            request: request.clone(),
            asset_id: Some(asset.asset_id.clone()),
            index,
            generation,
            variant: variant.clone(),
        })))?;
        let event = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                tokio::select! {
                    biased;
                    changed = cancel_rx.wait_for(|v| v.is_some()) => {
                        return match changed {
                            Ok(val) => match val.as_ref() {
                                Some(Err(err)) => Err(err.clone()),
                                _ => Err("remote attachment download cancelled".into()),
                            },
                            Err(_) => Err("remote attachment download cancelled".into()),
                        };
                    }
                    msg = events.recv() => match msg {
                        Ok(DesktopEvent::PopupAssetResult {
                            request: ev_req,
                            index: ev_index,
                            generation: ev_gen,
                            variant: ev_variant,
                            data,
                            error,
                        }) if ev_req == *request
                            && ev_index == index
                            && ev_gen == generation
                            && (variant.is_none() || ev_variant == variant || ev_variant.is_none()) =>
                        {
                            return Ok::<_, String>((data, error));
                        }
                        Ok(_) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => return Err("remote attachment channel closed".into()),
                    }
                }
            }
        })
        .await
        .map_err(|_| "remote attachment download timed out".to_string())??;
        let (data, error) = event;
        if let Some(err) = error {
            return Err(err);
        }
        let encoded = data.ok_or_else(|| "remote attachment response was empty".to_string())?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&encoded)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > wire::MAX_ASSET_BYTES {
            return Err("remote attachment exceeds size limit".into());
        }
        let dir = self
            .remote_request_dir(id)
            .join(format!("{index}-{}", variant.as_deref().unwrap_or("orig")));
        let file_name = sanitized_preview_filename(&asset.name, index);
        let path = write_private_preview_file(&dir, &file_name, &bytes)?;
        let cache_key = (id.to_owned(), index, variant);
        // Verify the request is still pending while inserting into the cache so a concurrent
        // terminal cleanup cannot race ahead and orphan this file on disk.
        let still_pending = self.commit_remote_asset(id, cache_key, path.clone());
        if !still_pending {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_dir_all(&dir);
            return Err("popup request is no longer pending".into());
        }
        Ok(FileAttachment {
            path: path.to_string_lossy().into_owned(),
            name: asset.name.clone(),
            size: bytes.len() as u64,
            is_image: asset.is_image,
        })
    }

    fn remote_asset_at(
        &self,
        id: &str,
        origin: &crate::ipc::RemoteOrigin,
        index: usize,
    ) -> Option<wire::AssetRef> {
        let dynamic = self.remote_dynamic_assets.lock().unwrap();
        let mut assets = remote_assets(
            origin.view.as_ref(),
            &origin.attachments,
            dynamic.get(id).map(Vec::as_slice).unwrap_or_default(),
        );
        assets.nth(index).cloned()
    }

    pub async fn resolve_remote_document_image(
        &self,
        id: &str,
        parent_index: usize,
        ref_key: &str,
    ) -> Result<RemoteDocumentImageResult, String> {
        let show = self.request(id)?;
        let request = show.remote_ref().ok_or("not a remote popup")?;
        let Some(PopupOrigin::Remote(origin)) = show.origin else {
            unreachable!()
        };
        let parent = self
            .remote_asset_at(id, &origin, parent_index)
            .ok_or("invalid attachment index")?;
        let op_id = uuid::Uuid::new_v4().to_string();
        let mut events = self.asset_link_events.subscribe();
        self.send(ClientMsg::DesktopV7(Box::new(
            DesktopOp::PopupAssetLinkGet {
                request: request.clone(),
                op_id: op_id.clone(),
                asset_id: parent.asset_id,
                ref_key: ref_key.to_owned(),
                image: true,
            },
        )))?;
        let asset = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                match events.recv().await {
                    Ok(DesktopEvent::PopupAssetLinkResult {
                        request: r,
                        op_id: op,
                        asset,
                        reason,
                    }) if r == request && op == op_id => {
                        return asset.ok_or_else(|| reason.unwrap_or_else(|| "notFound".into()));
                    }
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => return Err("remote image channel closed".into()),
                }
            }
        })
        .await
        .map_err(|_| {
            let _ = self.send(ClientMsg::DesktopV7(Box::new(
                DesktopOp::PopupAssetLinkCancel { request, op_id },
            )));
            "remote document image request timed out"
        })??;
        let index = self.register_document_asset(id, &asset)?;
        let key = RemoteAssetKey::Request {
            id: id.to_owned(),
            index,
            variant: None,
        };
        let ready_export_path = self
            .remote_exported_paths
            .lock()
            .unwrap()
            .get(&key)
            .filter(|p| p.is_file())
            .map(|p| p.to_string_lossy().into_owned());
        Ok(RemoteDocumentImageResult {
            index,
            asset_id: asset.asset_id,
            name: asset.name,
            size: asset.size,
            thumb_data_url: asset.thumb.as_deref().and_then(wire_thumb_data_url),
            ready_export_path,
        })
    }

    pub async fn remote_cached_image(
        &self,
        registry: &crate::local_image::Registry,
        window_label: &str,
        id: &str,
        index: usize,
        thumbnail: bool,
    ) -> Result<Option<crate::local_image::Prepared>, String> {
        let path = self
            .remote_assets
            .lock()
            .unwrap()
            .get(&(id.to_owned(), index, None))
            .cloned();
        let Some(path) = path else {
            return Ok(None);
        };
        match registry
            .prepare_remote_cached(window_label, id, path, thumbnail)
            .await
        {
            Err(reason) if reason == "notFound" => Ok(None),
            result => result.map(Some),
        }
    }

    pub async fn remote_thumbnail(&self, id: &str, index: usize) -> Result<Option<String>, String> {
        let show = self.request(id)?;
        let Some(PopupOrigin::Remote(origin)) = show.origin else {
            return Err("not a remote popup".into());
        };
        let asset = self
            .remote_asset_at(id, &origin, index)
            .ok_or_else(|| "invalid attachment index".to_string())?;
        if let Some(url) = asset.thumb.as_deref().and_then(wire_thumb_data_url) {
            return Ok(Some(url));
        }
        let key = (id.to_owned(), index, None);
        let cached = self.remote_assets.lock().unwrap().get(&key).cloned();
        let Some(path) = cached else {
            return Ok(None);
        };
        let image = crate::attachment_preview::thumbnail_async(path.clone()).await?;
        if !self.remote_request_pending(id)
            || self.remote_assets.lock().unwrap().get(&key) != Some(&path)
        {
            return Ok(None);
        }
        Ok(image)
    }

    pub async fn remote_history_thumbnail(
        &self,
        id: &str,
        asset_id: &str,
    ) -> Result<Option<String>, String> {
        let Some((path, _)) = self.lookup_cached_history_file(id, asset_id)? else {
            return Ok(None);
        };
        let image = crate::attachment_preview::thumbnail_async(path.clone()).await?;
        let key = (id.to_owned(), asset_id.to_owned());
        if !self.remote_request_pending(id)
            || self.remote_history_assets.lock().unwrap().get(&key) != Some(&path)
        {
            return Ok(None);
        }
        Ok(image)
    }

    /// Drawer entries carry an asset ID; Markdown links carry the original href.
    pub fn resolve_remote_inline_link(
        &self,
        id: &str,
        raw_path: &str,
    ) -> Result<crate::app::linked_files::Linked, String> {
        use crate::app::linked_files::Linked;
        let show = self.request(id)?;
        let Some(PopupOrigin::Remote(origin)) = show.origin else {
            return Err("not a remote popup".into());
        };
        let linked_file = |index: usize, asset: &wire::AssetRef| -> Result<Linked, String> {
            if asset.gone {
                return Err("file is no longer available on origin Mac".into());
            }
            if asset.too_large {
                return Err("file exceeds 10 MB transfer limit".into());
            }
            Ok(Linked::File {
                index,
                file: FileAttachment {
                    path: asset.asset_id.clone(),
                    name: asset.name.clone(),
                    size: asset.size,
                    is_image: asset.is_image,
                },
            })
        };
        let path = raw_path.trim();
        let asset_id = path
            .strip_prefix(&format!("remote:{}:", origin.host_id))
            .unwrap_or(path);
        {
            let dynamic = self.remote_dynamic_assets.lock().unwrap();
            let mut assets = remote_assets(
                origin.view.as_ref(),
                &origin.attachments,
                dynamic.get(id).map(Vec::as_slice).unwrap_or_default(),
            )
            .enumerate();
            if let Some((index, asset)) = assets.find(|(_, asset)| asset.asset_id == asset_id) {
                return linked_file(index, asset);
            }
        }
        let Some(view) = origin.view.as_ref() else {
            return Err("waiting for the complete request from Origin".into());
        };
        let norm = crate::inline_links::normalize_inline_href(raw_path)
            .ok_or_else(|| "file does not exist on origin Mac".to_string())?;
        let Some((index_opt, entry)) = view.remote_inline_asset(&norm.ref_key) else {
            return Err("file does not exist on origin Mac".into());
        };
        match entry.status {
            wire::InlineAssetStatus::File => {
                let (Some(index), Some(asset)) = (index_opt, entry.asset.as_ref()) else {
                    return Err("remote inline asset unavailable".into());
                };
                linked_file(index, asset)
            }
            wire::InlineAssetStatus::Directory => Ok(Linked::Other),
            wire::InlineAssetStatus::Missing => Err("file does not exist on origin Mac".into()),
            wire::InlineAssetStatus::TooLarge => Err("file exceeds 10 MB transfer limit".into()),
        }
    }

    pub async fn remote_session_history_get(
        &self,
        id: &str,
        before_ms: i64,
        before_id: Option<String>,
        limit: u32,
    ) -> Result<wire::SessionHistory, String> {
        let request = self
            .request(id)?
            .remote_ref()
            .ok_or_else(|| "not a remote popup".to_string())?;
        let op_id = uuid::Uuid::new_v4().to_string();
        let mut events = self.history_events.subscribe();
        self.send(ClientMsg::DesktopV7(Box::new(
            DesktopOp::PopupSessionHistoryGet {
                request: request.clone(),
                op_id: op_id.clone(),
                before_ms,
                before_id,
                limit,
            },
        )))?;
        let result = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                match events.recv().await {
                    Ok(DesktopEvent::PopupSessionHistoryResult {
                        request: ev_req,
                        op_id: ev_op,
                        page,
                        error,
                    }) if ev_req == request && ev_op == op_id => {
                        return Ok::<_, String>((page, error));
                    }
                    Ok(_) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => return Err("remote session history channel closed".into()),
                }
            }
        })
        .await
        .map_err(|_| "remote session history request timed out".to_string())??;
        let (page, error) = result;
        if let Some(err) = error {
            return Err(err);
        }
        let page = page.ok_or_else(|| "remote session history response was empty".to_string())?;
        if self.request(id).is_ok() {
            let mut meta = self.remote_history_asset_meta.lock().unwrap();
            let mut inline_map = self.remote_history_inline_assets.lock().unwrap();
            for exchange in &page.items {
                for pic in &exchange.pictures {
                    meta.insert((id.to_owned(), pic.asset_id.clone()), pic.clone());
                }
                for q in &exchange.qs {
                    for pic in &q.pictures {
                        meta.insert((id.to_owned(), pic.asset_id.clone()), pic.clone());
                    }
                }
                for inline in &exchange.inline_assets {
                    if let Some(asset) = inline.asset.as_ref() {
                        meta.insert((id.to_owned(), asset.asset_id.clone()), asset.clone());
                    }
                }
                if !exchange.inline_assets.is_empty() {
                    inline_map.insert(
                        (id.to_owned(), exchange.id.clone()),
                        exchange.inline_assets.clone(),
                    );
                }
            }
        }
        Ok(page)
    }

    pub fn cached_remote_history_preview_file(
        &self,
        id: &str,
        asset_id: &str,
    ) -> Result<FileAttachment, String> {
        let (path, asset) = self
            .lookup_cached_history_file(id, asset_id)?
            .filter(|(path, _)| path.is_file())
            .ok_or_else(|| "remote history attachment has not been downloaded yet".to_string())?;
        Ok(FileAttachment {
            path: path.to_string_lossy().into_owned(),
            name: asset.name,
            size: asset.size,
            is_image: asset.is_image,
        })
    }

    fn lookup_cached_history_file(
        &self,
        id: &str,
        asset_id: &str,
    ) -> Result<Option<(PathBuf, wire::AssetRef)>, String> {
        let _ = self
            .request(id)?
            .remote_ref()
            .ok_or_else(|| "not a remote popup".to_string())?;
        let key = (id.to_owned(), asset_id.to_owned());
        let asset = self
            .remote_history_asset_meta
            .lock()
            .unwrap()
            .get(&key)
            .cloned()
            .ok_or_else(|| "unknown remote history attachment".to_string())?;
        let path = self
            .remote_history_assets
            .lock()
            .unwrap()
            .get(&key)
            .cloned();
        Ok(path.map(|path| (path, asset)))
    }

    pub async fn resolve_remote_history_preview_file(
        &self,
        id: &str,
        asset_id: &str,
        generation: u64,
    ) -> Result<FileAttachment, String> {
        self.resolve_remote_history_preview_file_inner(id, asset_id, generation, true)
            .await
    }

    async fn resolve_remote_history_preview_file_inner(
        &self,
        id: &str,
        asset_id: &str,
        generation: u64,
        cancelable: bool,
    ) -> Result<FileAttachment, String> {
        let request = self
            .request(id)?
            .remote_ref()
            .ok_or_else(|| "not a remote popup".to_string())?;
        let asset = self
            .remote_history_asset_meta
            .lock()
            .unwrap()
            .get(&(id.to_owned(), asset_id.to_owned()))
            .cloned()
            .ok_or_else(|| "unknown remote history attachment".to_string())?;
        if asset.gone {
            return Err("remote attachment is no longer available".into());
        }
        if asset.too_large {
            return Err("remote attachment exceeds transfer limit".into());
        }
        let cache_key = (id.to_owned(), asset_id.to_owned());
        let inflight_key = RemoteAssetKey::History {
            id: id.to_owned(),
            asset_id: asset_id.to_owned(),
        };

        for _ in 0..2 {
            if let Some(existing) = self
                .remote_history_assets
                .lock()
                .unwrap()
                .get(&cache_key)
                .cloned()
            {
                if existing.is_file() {
                    return Ok(FileAttachment {
                        path: existing.to_string_lossy().into_owned(),
                        name: asset.name,
                        size: asset.size,
                        is_image: asset.is_image,
                    });
                }
            }

            let slot = {
                let mut map = self.remote_inflight.lock().unwrap();
                if let Some(entry) = map.get(&inflight_key) {
                    if !cancelable {
                        entry.cancelable.store(false, Ordering::Release);
                    }
                    Err(entry.rx.clone())
                } else {
                    let (tx, rx) = tokio::sync::watch::channel(None);
                    let entry = Arc::new(RemoteInflight {
                        generation,
                        cancelable: AtomicBool::new(cancelable),
                        tx,
                        rx,
                    });
                    map.insert(inflight_key.clone(), entry.clone());
                    Ok(entry)
                }
            };

            match slot {
                Ok(entry) => {
                    let _guard = InflightGuard {
                        map: &self.remote_inflight,
                        key: inflight_key.clone(),
                        generation,
                    };
                    let mut cancel_rx = entry.rx.clone();
                    let result = self
                        .fetch_remote_history_bytes(
                            id,
                            &request,
                            asset_id,
                            generation,
                            &asset,
                            &mut cancel_rx,
                        )
                        .await;
                    entry.tx.send_if_modified(|slot| {
                        if slot.is_none() {
                            *slot = Some(result.clone());
                            true
                        } else {
                            false
                        }
                    });
                    return result;
                }
                Err(mut rx) => {
                    if rx.wait_for(|v| v.is_some()).await.is_ok() {
                        if let Some(res) = rx.borrow().clone() {
                            return res;
                        }
                    }
                }
            }
        }
        Err("remote attachment download cancelled".into())
    }

    async fn fetch_remote_history_bytes(
        &self,
        id: &str,
        request: &PopupRef,
        asset_id: &str,
        generation: u64,
        asset: &wire::AssetRef,
        cancel_rx: &mut tokio::sync::watch::Receiver<Option<Result<FileAttachment, String>>>,
    ) -> Result<FileAttachment, String> {
        let mut events = self.history_events.subscribe();
        self.send(ClientMsg::DesktopV7(Box::new(
            DesktopOp::PopupSessionHistoryAssetGet {
                request: request.clone(),
                asset_id: asset_id.to_owned(),
                generation,
                variant: None,
            },
        )))?;
        let event = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                tokio::select! {
                    biased;
                    changed = cancel_rx.wait_for(|v| v.is_some()) => {
                        return match changed {
                            Ok(val) => match val.as_ref() {
                                Some(Err(err)) => Err(err.clone()),
                                _ => Err("remote attachment download cancelled".into()),
                            },
                            Err(_) => Err("remote attachment download cancelled".into()),
                        };
                    }
                    msg = events.recv() => match msg {
                        Ok(DesktopEvent::PopupSessionHistoryAssetResult {
                            request: ev_req,
                            asset_id: ev_asset,
                            generation: ev_gen,
                            data,
                            error,
                            ..
                        }) if ev_req == *request && ev_asset == asset_id && ev_gen == generation => {
                            return Ok::<_, String>((data, error));
                        }
                        Ok(_) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => return Err("remote history attachment channel closed".into()),
                    }
                }
            }
        })
        .await
        .map_err(|_| "remote attachment download timed out".to_string())??;
        let (data, error) = event;
        if let Some(err) = error {
            return Err(err);
        }
        let encoded = data.ok_or_else(|| "remote attachment response was empty".to_string())?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&encoded)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > wire::MAX_ASSET_BYTES {
            return Err("remote attachment exceeds size limit".into());
        }
        let asset_hash = format!("{:x}", Sha256::digest(asset_id.as_bytes()));
        let dir = self
            .remote_request_dir(id)
            .join("history")
            .join(&asset_hash[..24]);
        let file_name = sanitized_preview_filename(&asset.name, 0);
        let path = write_private_preview_file(&dir, &file_name, &bytes)?;
        let still_pending = self.commit_remote_history_asset(id, asset_id.to_owned(), path.clone());
        if !still_pending {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_dir_all(&dir);
            return Err("popup request is no longer pending".into());
        }
        Ok(FileAttachment {
            path: path.to_string_lossy().into_owned(),
            name: asset.name.clone(),
            size: bytes.len() as u64,
            is_image: asset.is_image,
        })
    }

    fn remote_owner_key(&self, owner_id: &str, index: usize) -> Result<RemoteAssetKey, String> {
        if let Some((req_id, asset_id)) = parse_popup_remote_history_owner(owner_id) {
            if index != 0 {
                return Err("invalid attachment index".into());
            }
            Ok(RemoteAssetKey::History {
                id: req_id.to_owned(),
                asset_id: asset_id.to_owned(),
            })
        } else {
            Ok(RemoteAssetKey::Request {
                id: owner_id.to_owned(),
                index,
                variant: None,
            })
        }
    }

    pub fn remote_owner_meta(
        &self,
        owner_id: &str,
        index: usize,
    ) -> Result<RemoteAssetMeta, String> {
        if let Some((req_id, asset_id)) = parse_popup_remote_history_owner(owner_id) {
            if index != 0 {
                return Err("invalid attachment index".into());
            }
            let _ = self
                .request(req_id)?
                .remote_ref()
                .ok_or_else(|| "not a remote popup".to_string())?;
            let asset = self
                .remote_history_asset_meta
                .lock()
                .unwrap()
                .get(&(req_id.to_owned(), asset_id.to_owned()))
                .cloned()
                .ok_or_else(|| "unknown remote history attachment".to_string())?;
            return Ok(RemoteAssetMeta {
                name: asset.name,
                too_large: asset.too_large,
                gone: asset.gone,
            });
        }
        let show = self.request(owner_id)?;
        let Some(PopupOrigin::Remote(origin)) = show.origin else {
            return Err("not a remote popup".into());
        };
        let asset = self
            .remote_asset_at(owner_id, &origin, index)
            .ok_or_else(|| "invalid attachment index".to_string())?;
        Ok(RemoteAssetMeta {
            name: asset.name.clone(),
            too_large: asset.too_large,
            gone: asset.gone,
        })
    }

    pub fn remote_owner_states(&self, owner_id: &str) -> Result<RemoteAttachmentStates, String> {
        if let Some((req_id, asset_id)) = parse_popup_remote_history_owner(owner_id) {
            let _ = self
                .request(req_id)?
                .remote_ref()
                .ok_or_else(|| "not a remote popup".to_string())?;
            let key = RemoteAssetKey::History {
                id: req_id.to_owned(),
                asset_id: asset_id.to_owned(),
            };
            let mut ready_paths = HashMap::new();
            // Scope the mutex lookup before falling back to materialization so Rust 2021
            // temporary drop rules cannot hold `remote_exported_paths` across the `else` branch.
            let existing_export = self
                .remote_exported_paths
                .lock()
                .unwrap()
                .get(&key)
                .cloned();
            if let Some(path) = existing_export.filter(|p| p.is_file()) {
                ready_paths.insert(0, path.to_string_lossy().into_owned());
            } else if let Ok(result) = self.materialize_cached_remote_owner(owner_id, 0) {
                ready_paths.insert(0, result.export_path);
            }
            let mut saved_files = HashMap::new();
            let existing_saved = self.remote_saved_paths.lock().unwrap().get(&key).cloned();
            if let Some(info) = existing_saved.filter(|info| Path::new(&info.path).is_file()) {
                saved_files.insert(0, info);
            }
            return Ok(RemoteAttachmentStates {
                ready_paths,
                saved_files,
                history_ready_paths: HashMap::new(),
            });
        }

        let _ = self
            .request(owner_id)?
            .remote_ref()
            .ok_or_else(|| "not a remote popup".to_string())?;

        // Ensure any cached preview/history files that predate an export request also have
        // materialized export paths available for immediate drag-and-drop.
        let cached_indices: Vec<usize> = self
            .remote_assets
            .lock()
            .unwrap()
            .iter()
            .filter_map(|((req_id, idx, variant), path)| {
                (req_id == owner_id && variant.is_none() && path.is_file()).then_some(*idx)
            })
            .collect();
        for idx in cached_indices {
            let key = RemoteAssetKey::Request {
                id: owner_id.to_owned(),
                index: idx,
                variant: None,
            };
            let has_export = self
                .remote_exported_paths
                .lock()
                .unwrap()
                .get(&key)
                .cloned()
                .is_some_and(|p| p.is_file());
            if !has_export {
                let _ = self.materialize_cached_remote_owner(owner_id, idx);
            }
        }
        let cached_history_ids: Vec<String> = self
            .remote_history_assets
            .lock()
            .unwrap()
            .iter()
            .filter_map(|((req_id, asset_id), path)| {
                (req_id == owner_id && path.is_file()).then_some(asset_id.clone())
            })
            .collect();
        for asset_id in cached_history_ids {
            let key = RemoteAssetKey::History {
                id: owner_id.to_owned(),
                asset_id: asset_id.clone(),
            };
            let has_export = self
                .remote_exported_paths
                .lock()
                .unwrap()
                .get(&key)
                .cloned()
                .is_some_and(|p| p.is_file());
            if !has_export {
                let history_owner = format!(
                    "{}{owner_id}::{asset_id}",
                    super::attachment_owner::POPUP_REMOTE_HISTORY_PREFIX
                );
                let _ = self.materialize_cached_remote_owner(&history_owner, 0);
            }
        }

        // Filter by `owner_id` before hitting the filesystem so unrelated cards are never stat'd.
        let owned_exports: Vec<(RemoteAssetKey, PathBuf)> = self
            .remote_exported_paths
            .lock()
            .unwrap()
            .iter()
            .filter(|(key, _)| key.request_id() == owner_id)
            .map(|(key, path)| (key.clone(), path.clone()))
            .collect();
        let mut ready_paths = HashMap::new();
        let mut history_ready_paths = HashMap::new();
        for (key, path) in owned_exports {
            if !path.is_file() {
                continue;
            }
            match key {
                RemoteAssetKey::Request {
                    index,
                    variant: None,
                    ..
                } => {
                    ready_paths.insert(index, path.to_string_lossy().into_owned());
                }
                RemoteAssetKey::History { asset_id, .. } => {
                    history_ready_paths.insert(asset_id, path.to_string_lossy().into_owned());
                }
                _ => {}
            }
        }

        let owned_saved: Vec<(usize, RemoteSavedInfo)> = self
            .remote_saved_paths
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(key, info)| match key {
                RemoteAssetKey::Request {
                    id,
                    index,
                    variant: None,
                } if id == owner_id => Some((*index, info.clone())),
                _ => None,
            })
            .collect();
        let mut saved_files = HashMap::new();
        for (index, info) in owned_saved {
            if Path::new(&info.path).is_file() {
                saved_files.insert(index, info);
            }
        }

        Ok(RemoteAttachmentStates {
            ready_paths,
            saved_files,
            history_ready_paths,
        })
    }

    pub fn saved_remote_owner_path(&self, owner_id: &str, index: usize) -> Result<PathBuf, String> {
        let key = self.remote_owner_key(owner_id, index)?;
        let info = self
            .remote_saved_paths
            .lock()
            .unwrap()
            .get(&key)
            .cloned()
            .ok_or_else(|| "remote attachment has not been saved yet".to_string())?;
        let path = PathBuf::from(&info.path);
        if !path.is_file() {
            self.remote_saved_paths.lock().unwrap().remove(&key);
            return Err("saved attachment no longer exists".into());
        }
        Ok(path)
    }

    pub fn has_saved_remote_owner_file(&self, owner_id: &str, index: usize) -> bool {
        self.saved_remote_owner_path(owner_id, index).is_ok()
    }

    /// Returns true only for paths materialized by this host for a pending remote attachment.
    pub fn is_exported_remote_path(&self, path: &str) -> bool {
        let candidate = Path::new(path);
        self.remote_exported_paths
            .lock()
            .unwrap()
            .values()
            .any(|exported| exported == candidate && exported.is_file())
    }

    fn active_export_dir_names(&self, extra_keep: &str) -> HashSet<String> {
        let mut keep = HashSet::new();
        keep.insert(extra_keep.to_owned());
        for path in self.remote_exported_paths.lock().unwrap().values() {
            if let Some(dir_name) = path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
            {
                keep.insert(dir_name.to_owned());
            }
        }
        keep
    }

    fn materialize_export_for_key(
        &self,
        key: RemoteAssetKey,
        file: &FileAttachment,
        fallback_index: usize,
    ) -> Result<PathBuf, String> {
        let existing = self
            .remote_exported_paths
            .lock()
            .unwrap()
            .get(&key)
            .cloned();
        if let Some(existing) = existing {
            if existing.is_file() {
                touch_file_mtime(&existing);
                return Ok(existing);
            }
        }
        let (path, dir_name, bytes_written) = materialize_remote_export_file(
            &self.remote_export_root,
            Path::new(&file.path),
            &file.name,
            fallback_index,
        )?;
        if !self.commit_remote_exported_path(key, path.clone()) {
            return Err("popup request is no longer pending".into());
        }
        let protected = self.active_export_dir_names(&dir_name);
        maybe_prune_export_cache(&self.remote_export_root, protected, bytes_written);
        Ok(path)
    }

    /// Materialize a persistent export file from an already-cached remote preview file.
    pub fn materialize_cached_remote_owner(
        &self,
        owner_id: &str,
        index: usize,
    ) -> Result<RemoteFetchResult, String> {
        let (file, key, fallback_index) =
            if let Some((req_id, asset_id)) = parse_popup_remote_history_owner(owner_id) {
                if index != 0 {
                    return Err("invalid attachment index".into());
                }
                let file = self.cached_remote_history_preview_file(req_id, asset_id)?;
                (
                    file,
                    RemoteAssetKey::History {
                        id: req_id.to_owned(),
                        asset_id: asset_id.to_owned(),
                    },
                    0,
                )
            } else {
                let file = self.cached_remote_preview_file(owner_id, index)?;
                (
                    file,
                    RemoteAssetKey::Request {
                        id: owner_id.to_owned(),
                        index,
                        variant: None,
                    },
                    index,
                )
            };
        let export_path = self.materialize_export_for_key(key, &file, fallback_index)?;
        Ok(RemoteFetchResult {
            export_path: export_path.to_string_lossy().into_owned(),
            name: file.name,
            size: file.size,
        })
    }

    async fn ensure_remote_owner_file(
        &self,
        owner_id: &str,
        index: usize,
    ) -> Result<(FileAttachment, PathBuf, RemoteAssetKey), String> {
        let generation = self.next_remote_transfer_generation();
        let (file, key, fallback_index) =
            if let Some((req_id, asset_id)) = parse_popup_remote_history_owner(owner_id) {
                if index != 0 {
                    return Err("invalid attachment index".into());
                }
                let file = self
                    .resolve_remote_history_preview_file_inner(req_id, asset_id, generation, false)
                    .await?;
                (
                    file,
                    RemoteAssetKey::History {
                        id: req_id.to_owned(),
                        asset_id: asset_id.to_owned(),
                    },
                    0,
                )
            } else {
                let file = self
                    .resolve_remote_preview_file_inner(owner_id, index, generation, None, false)
                    .await?;
                (
                    file,
                    RemoteAssetKey::Request {
                        id: owner_id.to_owned(),
                        index,
                        variant: None,
                    },
                    index,
                )
            };
        let export_path = self.materialize_export_for_key(key.clone(), &file, fallback_index)?;
        Ok((file, export_path, key))
    }

    /// Fetch a remote attachment into local cache and materialize its persistent export path.
    pub async fn fetch_remote_owner_file(
        &self,
        owner_id: &str,
        index: usize,
    ) -> Result<RemoteFetchResult, String> {
        let (file, export_path, _) = self.ensure_remote_owner_file(owner_id, index).await?;
        Ok(RemoteFetchResult {
            export_path: export_path.to_string_lossy().into_owned(),
            name: file.name,
            size: file.size,
        })
    }

    /// Download a remote attachment into the user's system Downloads directory with automatic
    /// collision avoidance (`name (1).ext`).
    pub async fn download_remote_owner_to_downloads(
        &self,
        owner_id: &str,
        index: usize,
    ) -> Result<RemoteDownloadResult, String> {
        let downloads_dir = default_downloads_dir()
            .ok_or_else(|| "could not locate the system Downloads directory".to_string())?;
        self.download_remote_owner_to_dir(owner_id, index, &downloads_dir)
            .await
    }

    pub(crate) async fn download_remote_owner_to_dir(
        &self,
        owner_id: &str,
        index: usize,
        dir: &Path,
    ) -> Result<RemoteDownloadResult, String> {
        let (file, export_path, key) = self.ensure_remote_owner_file(owner_id, index).await?;
        let fallback_index = if parse_popup_remote_history_owner(owner_id).is_some() {
            0
        } else {
            index
        };
        let safe_name = sanitized_preview_filename(&file.name, fallback_index);
        let dest_dir = dir.to_path_buf();
        // Always copy from the private 0600 preview source so external edits to an opened export
        // can never alter subsequent downloads.
        let src = PathBuf::from(&file.path);
        let (saved_path, actual_name) = tauri::async_runtime::spawn_blocking(move || {
            let bytes = std::fs::read(&src).map_err(|e| e.to_string())?;
            write_unique_download_file(&dest_dir, &safe_name, &bytes)
        })
        .await
        .map_err(|e| e.to_string())??;
        let path_str = saved_path.to_string_lossy().into_owned();
        self.commit_remote_saved_path(
            key,
            RemoteSavedInfo {
                path: path_str.clone(),
                file_name: actual_name.clone(),
            },
        );
        Ok(RemoteDownloadResult {
            path: path_str,
            file_name: actual_name,
            export_path: export_path.to_string_lossy().into_owned(),
        })
    }

    /// Fetch (if needed) and save a remote attachment to a user-selected destination path.
    pub async fn save_remote_owner_to_path(
        &self,
        owner_id: &str,
        index: usize,
        dest: &Path,
    ) -> Result<RemoteDownloadResult, String> {
        let (file, export_path, key) = self.ensure_remote_owner_file(owner_id, index).await?;
        // Read from the private 0600 preview source rather than the externally openable export.
        let src = PathBuf::from(&file.path);
        let dest_buf = dest.to_path_buf();
        tauri::async_runtime::spawn_blocking(move || {
            let bytes = std::fs::read(&src).map_err(|e| e.to_string())?;
            write_atomic_file(&dest_buf, &bytes)
        })
        .await
        .map_err(|e| e.to_string())??;
        let file_name = dest
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("attachment")
            .to_owned();
        let path_str = dest.to_string_lossy().into_owned();
        self.commit_remote_saved_path(
            key,
            RemoteSavedInfo {
                path: path_str.clone(),
                file_name: file_name.clone(),
            },
        );
        Ok(RemoteDownloadResult {
            path: path_str,
            file_name,
            export_path: export_path.to_string_lossy().into_owned(),
        })
    }

    pub fn resolve_remote_history_inline_link(
        &self,
        id: &str,
        exchange_id: &str,
        raw_path: &str,
    ) -> Result<crate::app::linked_files::Linked, String> {
        use crate::app::linked_files::Linked;
        let _ = self
            .request(id)?
            .remote_ref()
            .ok_or_else(|| "not a remote popup".to_string())?;
        let norm = crate::inline_links::normalize_inline_href(raw_path)
            .ok_or_else(|| "file does not exist on origin Mac".to_string())?;
        let inline_assets = self
            .remote_history_inline_assets
            .lock()
            .unwrap()
            .get(&(id.to_owned(), exchange_id.to_owned()))
            .cloned()
            .unwrap_or_default();
        let entry = inline_assets
            .iter()
            .find(|item| item.ref_keys.iter().any(|key| key == &norm.ref_key))
            .ok_or_else(|| "file does not exist on origin Mac".to_string())?;
        match entry.status {
            wire::InlineAssetStatus::File => {
                let asset = entry
                    .asset
                    .as_ref()
                    .ok_or_else(|| "remote inline asset unavailable".to_string())?;
                if asset.gone {
                    return Err("file is no longer available on origin Mac".into());
                }
                if asset.too_large {
                    return Err("file exceeds 10 MB transfer limit".into());
                }
                Ok(Linked::File {
                    index: 0,
                    file: FileAttachment {
                        path: asset.asset_id.clone(),
                        name: asset.name.clone(),
                        size: asset.size,
                        is_image: asset.is_image,
                    },
                })
            }
            wire::InlineAssetStatus::Directory => Ok(Linked::Other),
            wire::InlineAssetStatus::Missing => Err("file does not exist on origin Mac".into()),
            wire::InlineAssetStatus::TooLarge => Err("file exceeds 10 MB transfer limit".into()),
        }
    }

    pub fn remote_seen(&self, id: &str) -> Result<(), String> {
        let request = self
            .request(id)?
            .remote_ref()
            .ok_or_else(|| "not a remote popup".to_string())?;
        self.send(ClientMsg::DesktopV7(Box::new(DesktopOp::PopupSeen {
            request,
        })))
    }

    /// Dismiss a remote popup card locally on this Mac without cancelling the Origin request.
    pub fn remote_dismiss(&self, app: &tauri::AppHandle, id: &str) -> Result<(), String> {
        use tauri::Manager;
        self.begin_remote_dismiss(app.state::<crate::local_image::Registry>().inner(), id)?;
        // Mark locally won with cancelled feedback so the inbox runs its local exit transition
        // without showing an "ended elsewhere" chip.
        self.finish_local_dismiss(app, id.to_owned());
        Ok(())
    }

    fn begin_remote_dismiss(
        &self,
        registry: &crate::local_image::Registry,
        id: &str,
    ) -> Result<(), String> {
        let request = self
            .request(id)?
            .remote_ref()
            .ok_or_else(|| "not a remote popup".to_string())?;
        let _ = self.send(ClientMsg::DesktopV7(Box::new(DesktopOp::PopupClosed {
            request,
        })));
        // Issued image URLs must stop working before terminal cleanup queues directory deletion.
        registry.release_remote_request(id);
        Ok(())
    }

    pub fn remote_retry_body(&self, id: &str, generation: u64) -> Result<(), String> {
        let request = self
            .request(id)?
            .remote_ref()
            .ok_or_else(|| "not a remote popup".to_string())?;
        self.send(ClientMsg::DesktopV7(Box::new(DesktopOp::PopupBodyGet {
            request,
            generation,
        })))
    }

    /// The origin of a remote popup, for commands that need more than the navigation data of the form.
    pub fn remote_origin(&self, id: &str) -> Result<crate::ipc::RemoteOrigin, String> {
        match self.request(id)?.origin {
            Some(PopupOrigin::Remote(origin)) => Ok(*origin),
            _ => Err("not a remote popup".to_string()),
        }
    }

    pub async fn remote_todos_get(&self, id: &str) -> Result<serde_json::Value, String> {
        let request = self
            .request(id)?
            .remote_ref()
            .ok_or_else(|| "not a remote popup".to_string())?;
        let op_id = uuid::Uuid::new_v4().to_string();
        let mut events = self.todo_events.subscribe();
        self.send(ClientMsg::DesktopV7(Box::new(DesktopOp::PopupTodosGet {
            request: request.clone(),
            op_id: op_id.clone(),
        })))?;
        self.await_todo_event(&request, &op_id, &mut events).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn remote_todo_op(
        &self,
        id: &str,
        op: String,
        todo_id: Option<String>,
        text: Option<String>,
        order: Option<Vec<String>>,
        client_msg_id: Option<String>,
    ) -> Result<serde_json::Value, String> {
        let show = self.request(id)?;
        let request = show
            .remote_ref()
            .ok_or_else(|| "not a remote popup".to_string())?;
        let Some(PopupOrigin::Remote(origin)) = show.origin else {
            unreachable!()
        };
        let project_id = crate::ios::todos_view::project_id(&origin.origin_project_key);
        let client_msg_id = client_msg_id
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let mut events = self.todo_events.subscribe();
        self.send(ClientMsg::DesktopV7(Box::new(DesktopOp::PopupTodoOp {
            request: request.clone(),
            operation: wire::TodoOp {
                client_msg_id: client_msg_id.clone(),
                id: project_id,
                op,
                todo_id,
                text,
                // The ⚡ flag is retired; the wire field stays for older peers.
                auto: None,
                order,
                on: None,
            },
        })))?;
        let body = self
            .await_todo_event(&request, &client_msg_id, &mut events)
            .await?;
        if let Some(status) = body.get("status").and_then(|s| s.as_str()) {
            if status != "ok" {
                let reason = body
                    .get("reason")
                    .and_then(|r| r.as_str())
                    .unwrap_or(status);
                return Err(reason.to_string());
            }
        }
        Ok(body)
    }

    async fn await_todo_event(
        &self,
        request: &PopupRef,
        op_id: &str,
        events: &mut tokio::sync::broadcast::Receiver<DesktopEvent>,
    ) -> Result<serde_json::Value, String> {
        let body = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                match events.recv().await {
                    Ok(DesktopEvent::PopupTodoResult {
                        request: ev_req,
                        op_id: ev_op,
                        body,
                    }) if ev_req == *request && ev_op == op_id => {
                        return Ok::<_, String>(body);
                    }
                    Ok(_) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => return Err("remote todo channel closed".into()),
                }
            }
        })
        .await
        .map_err(|_| "remote todo request timed out".to_string())??;
        if let Some(error) = body.get("error").and_then(|e| e.as_str()) {
            return Err(error.to_string());
        }
        Ok(body)
    }
}

pub fn default_downloads_dir() -> Option<PathBuf> {
    dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
        .or_else(dirs::desktop_dir)
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn is_windows_reserved_stem(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Sanitize a remote filename for safe local preview, drag-out, and download while preserving
/// Unicode characters, spaces, and punctuation allowed by macOS, Windows, and Linux filesystems.
pub fn sanitized_preview_filename(raw_name: &str, index: usize) -> String {
    let base = raw_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control() && *c != '\0')
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            _ => c,
        })
        .collect::<String>();
    let cleaned = base.trim().trim_end_matches(['.', ' ']).trim();
    if cleaned.is_empty() || cleaned.chars().all(|c| c == '.' || c == '_') {
        return format!("attachment-{index}");
    }

    let (raw_stem, raw_ext) = match cleaned.rfind('.') {
        Some(dot) if dot > 0 => {
            let ext = &cleaned[dot + 1..];
            if !ext.is_empty()
                && ext.len() <= MAX_EXTENSION_BYTES
                && !ext.chars().any(char::is_whitespace)
            {
                (&cleaned[..dot], Some(ext))
            } else {
                (cleaned, None)
            }
        }
        _ => (cleaned, None),
    };

    let stem_trimmed = raw_stem.trim().trim_end_matches(['.', ' ']);
    let mut stem = if stem_trimmed.is_empty() || stem_trimmed.chars().all(|c| c == '.' || c == '_')
    {
        format!("attachment-{index}")
    } else if is_windows_reserved_stem(stem_trimmed) {
        format!("_{stem_trimmed}")
    } else {
        stem_trimmed.to_owned()
    };

    let max_stem_bytes = match raw_ext {
        Some(ext) => MAX_FILENAME_BYTES.saturating_sub(ext.len() + 1),
        None => MAX_FILENAME_BYTES,
    };
    if stem.len() > max_stem_bytes {
        stem = truncate_utf8_bytes(&stem, max_stem_bytes)
            .trim_end_matches(['.', ' '])
            .to_owned();
        if stem.is_empty() {
            stem = format!("attachment-{index}");
        }
    }

    match raw_ext {
        Some(ext) => format!("{stem}.{ext}"),
        None => stem,
    }
}

fn split_filename_stem_ext(name: &str) -> (&str, Option<&str>) {
    match name.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < name.len() => (&name[..dot], Some(&name[dot + 1..])),
        _ => (name, None),
    }
}

fn write_unique_download_file(
    dir: &Path,
    safe_name: &str,
    bytes: &[u8],
) -> Result<(PathBuf, String), String> {
    use std::io::Write;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let (stem, ext) = split_filename_stem_ext(safe_name);
    for n in 0usize..10_000 {
        let candidate = if n == 0 {
            safe_name.to_owned()
        } else {
            match ext {
                Some(ext) => format!("{stem} ({n}).{ext}"),
                None => format!("{stem} ({n})"),
            }
        };
        let path = dir.join(&candidate);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                if let Err(err) = file.write_all(bytes).and_then(|_| file.flush()) {
                    drop(file);
                    let _ = std::fs::remove_file(&path);
                    return Err(err.to_string());
                }
                return Ok((path, candidate));
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.to_string()),
        }
    }
    Err("could not allocate a unique filename in Downloads".into())
}

fn touch_file_mtime(path: &Path) {
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

fn write_atomic_file(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let tmp = dest.with_file_name(format!(".askhuman-save-{}.tmp", uuid::Uuid::new_v4()));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.flush()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err.to_string());
    }
    if let Err(err) = std::fs::rename(&tmp, dest) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err.to_string());
    }
    Ok(())
}

fn materialize_remote_export_file(
    export_root: &Path,
    source: &Path,
    raw_name: &str,
    fallback_index: usize,
) -> Result<(PathBuf, String, u64), String> {
    let bytes = std::fs::read(source).map_err(|e| e.to_string())?;
    let file_name = sanitized_preview_filename(raw_name, fallback_index);
    // Include the sanitized filename in the hash so identical payloads under different names
    // live in separate export directories and prune independently.
    let mut hasher = Sha256::new();
    hasher.update(file_name.as_bytes());
    hasher.update([0u8]);
    hasher.update(&bytes);
    let hash = format!("{:x}", hasher.finalize());
    let dir_name = hash[..16].to_owned();
    let dir = export_root.join(&dir_name);
    let target = dir.join(&file_name);

    create_private_dir(export_root)?;
    create_private_dir(&dir)?;

    let already_matches = std::fs::metadata(&target)
        .map(|meta| meta.is_file() && meta.len() == bytes.len() as u64)
        .unwrap_or(false);
    if already_matches {
        touch_file_mtime(&target);
        return Ok((target, dir_name, 0));
    }

    let tmp = dir.join(format!(".tmp-{}", uuid::Uuid::new_v4()));
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        if let Err(err) = f.write_all(&bytes).and_then(|_| f.flush()) {
            drop(f);
            let _ = std::fs::remove_file(&tmp);
            return Err(err.to_string());
        }
    }
    #[cfg(not(unix))]
    {
        if let Err(err) = std::fs::write(&tmp, &bytes) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err.to_string());
        }
    }
    if let Err(err) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err.to_string());
    }
    Ok((target, dir_name, bytes.len() as u64))
}

fn maybe_prune_export_cache(
    export_root: &Path,
    protected_dirs: HashSet<String>,
    bytes_written: u64,
) {
    static LAST_PRUNE_SECS: AtomicU64 = AtomicU64::new(0);
    static BYTES_SINCE_PRUNE: AtomicU64 = AtomicU64::new(0);
    static PRUNE_RUNNING: AtomicBool = AtomicBool::new(false);

    let accumulated = if bytes_written > 0 {
        BYTES_SINCE_PRUNE.fetch_add(bytes_written, Ordering::Relaxed) + bytes_written
    } else {
        BYTES_SINCE_PRUNE.load(Ordering::Relaxed)
    };
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let prev = LAST_PRUNE_SECS.load(Ordering::Relaxed);
    let due_by_time = now.saturating_sub(prev) >= EXPORT_PRUNE_INTERVAL_SECS;
    let due_by_bytes = accumulated >= EXPORT_PRUNE_BYTE_THRESHOLD;
    if !due_by_time && !due_by_bytes {
        return;
    }
    if PRUNE_RUNNING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    LAST_PRUNE_SECS.store(now, Ordering::Release);
    BYTES_SINCE_PRUNE.store(0, Ordering::Release);
    let root = export_root.to_path_buf();
    let spawned = std::thread::Builder::new()
        .name("ah-export-prune".into())
        .spawn(move || {
            prune_export_cache_now(
                &root,
                &protected_dirs,
                Duration::from_secs(EXPORT_CACHE_TTL_SECS),
                EXPORT_CACHE_MAX_BYTES,
            );
            PRUNE_RUNNING.store(false, Ordering::Release);
        });
    if spawned.is_err() {
        PRUNE_RUNNING.store(false, Ordering::Release);
    }
}

fn dir_size_and_mtime(dir: &Path) -> (u64, SystemTime) {
    let mut size = 0u64;
    let mut newest = std::fs::metadata(dir)
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    size = size.saturating_add(meta.len());
                }
                if let Ok(modified) = meta.modified() {
                    if modified > newest {
                        newest = modified;
                    }
                }
            }
        }
    }
    (size, newest)
}

fn prune_export_cache_now(
    export_root: &Path,
    protected_dirs: &HashSet<String>,
    max_age: Duration,
    max_bytes: u64,
) {
    let Ok(entries) = std::fs::read_dir(export_root) else {
        return;
    };
    let now = SystemTime::now();
    let mut remaining: Vec<(PathBuf, u64, SystemTime, bool)> = Vec::new();
    let mut total_bytes = 0u64;

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let is_keep = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| protected_dirs.contains(n));
        let (size, modified) = dir_size_and_mtime(&path);
        let expired = !is_keep
            && now
                .duration_since(modified)
                .map(|age| age > max_age)
                .unwrap_or(false);
        if expired {
            let _ = std::fs::remove_dir_all(&path);
            continue;
        }
        total_bytes = total_bytes.saturating_add(size);
        remaining.push((path, size, modified, is_keep));
    }

    if total_bytes <= max_bytes {
        return;
    }
    remaining.sort_by_key(|(_, _, modified, _)| *modified);
    for (path, size, _, is_keep) in remaining {
        if total_bytes <= max_bytes {
            break;
        }
        if is_keep {
            continue;
        }
        if std::fs::remove_dir_all(&path).is_ok() {
            total_bytes = total_bytes.saturating_sub(size);
        }
    }
}

fn wire_thumb_data_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("data:") {
        return Some(trimmed.to_owned());
    }
    // Wire thumbnails are encoded with unpadded base64url (`crypto::b64u`), whereas WebKit data URLs
    // require standard padded base64 (`+`, `/`, `=`).
    let bytes = crate::ios::crypto::b64u_decode(trimmed).or_else(|| {
        base64::engine::general_purpose::STANDARD
            .decode(trimmed)
            .ok()
    })?;
    Some(format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

fn create_private_dir(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| e.to_string())?;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn write_private_preview_file(
    dir: &Path,
    file_name: &str,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    if let Some(parent) = dir.parent() {
        if let Some(root) = parent.parent() {
            create_private_dir(root)?;
        }
        create_private_dir(parent)?;
    }
    create_private_dir(dir)?;
    let path = dir.join(file_name);
    let _ = std::fs::remove_file(&path);
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| e.to_string())?;
        f.write_all(bytes).map_err(|e| e.to_string())?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    }
    Ok(path)
}

/// Keep explicit popup metadata while using the wire view's deduplicated index space.
pub(super) fn remote_assets<'a>(
    view: Option<&'a wire::RequestView>,
    attachments: &'a [wire::AssetRef],
    dynamic: &'a [wire::AssetRef],
) -> impl Iterator<Item = &'a wire::AssetRef> {
    (0..)
        .map_while(move |index| match view {
            Some(view) => view
                .remote_asset_at(index)
                .map(|asset| attachments.get(index).unwrap_or(asset)),
            None => attachments.get(index),
        })
        .chain(dynamic)
}

/// Maps local popup attachment/reply-image targets onto wire `assetId` / `uploadId` identifiers
/// when forwarding a remote console answer to the origin Mac for local baking.
fn map_remote_attachment_annotations(
    view: &wire::RequestView,
    attachments: &[wire::AssetRef],
    dynamic: &[wire::AssetRef],
    items: &[wire::AnswerItem],
    groups: Vec<crate::annotations::AttachmentAnnotationGroup>,
) -> Vec<crate::annotations::AttachmentAnnotationGroup> {
    use crate::annotations::{AttachmentAnnotationGroup, AttachmentAnnotationTarget};

    let map_target = |target: AttachmentAnnotationTarget| -> AttachmentAnnotationTarget {
        match target {
            AttachmentAnnotationTarget::Attachment {
                index,
                path,
                asset_id,
                name,
            } => {
                let asset =
                    index.and_then(|i| remote_assets(Some(view), attachments, dynamic).nth(i));
                let resolved_asset = asset_id.or_else(|| asset.map(|f| f.asset_id.clone()));
                let resolved_name = name.or_else(|| asset.map(|f| f.name.clone()));
                AttachmentAnnotationTarget::Attachment {
                    index,
                    path,
                    asset_id: resolved_asset,
                    name: resolved_name,
                }
            }
            AttachmentAnnotationTarget::LinkedFile { path, name } => {
                // On a remote popup, a linked file's `path` is either an `asset_id` or a raw href
                // whose normalized `ref_key` matches an inline asset in `view.inline_assets`.
                if let Some(inline_asset) = view
                    .inline_assets
                    .iter()
                    .filter_map(|e| e.asset.as_ref())
                    .chain(dynamic.iter())
                    .find(|a| a.asset_id == path)
                    .or_else(|| {
                        crate::inline_links::normalize_inline_href(&path)
                            .and_then(|n| view.remote_inline_asset(&n.ref_key))
                            .and_then(|(_, e)| e.asset.as_ref())
                    })
                {
                    return AttachmentAnnotationTarget::Attachment {
                        index: None,
                        path: None,
                        asset_id: Some(inline_asset.asset_id.clone()),
                        name: name.or_else(|| Some(inline_asset.name.clone())),
                    };
                }
                AttachmentAnnotationTarget::LinkedFile { path, name }
            }
            AttachmentAnnotationTarget::ReplyImage {
                question_index,
                image_index,
                image_id,
                upload_id,
                filename,
            } => {
                let resolved_upload = upload_id.or_else(|| {
                    image_index.and_then(|idx| {
                        items
                            .iter()
                            .find(|item| item.q == question_index)
                            .and_then(|item| item.images.get(idx))
                            .cloned()
                    })
                });
                AttachmentAnnotationTarget::ReplyImage {
                    question_index,
                    image_index,
                    image_id,
                    upload_id: resolved_upload,
                    filename,
                }
            }
            AttachmentAnnotationTarget::InlineHtml { block_index, label } => {
                AttachmentAnnotationTarget::InlineHtml { block_index, label }
            }
        }
    };

    groups
        .into_iter()
        .map(|group| match group {
            AttachmentAnnotationGroup::Text { target, entries } => {
                AttachmentAnnotationGroup::Text {
                    target: map_target(target),
                    entries,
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
                target: map_target(target),
                marks,
                annotated_path,
                original_path,
                baked_width,
                baked_height,
                natural_width,
                natural_height,
            },
            AttachmentAnnotationGroup::Html {
                target,
                viewport,
                entries,
            } => AttachmentAnnotationGroup::Html {
                target: map_target(target),
                viewport,
                entries,
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitized_preview_filename_strips_traversal_and_preserves_unicode() {
        assert_eq!(sanitized_preview_filename("../../etc/passwd", 0), "passwd");
        assert_eq!(
            sanitized_preview_filename("/Users/me/my report (1).pdf", 2),
            "my report (1).pdf"
        );
        assert_eq!(
            sanitized_preview_filename(r"C:\secret\notes:1.txt", 4),
            "notes_1.txt"
        );
        assert_eq!(sanitized_preview_filename("...", 3), "attachment-3");
        assert_eq!(sanitized_preview_filename("中文图.PNG", 1), "中文图.PNG");
        assert_eq!(sanitized_preview_filename("CON.txt", 5), "_CON.txt");
        assert_eq!(sanitized_preview_filename(".gitignore", 6), ".gitignore");
    }

    #[test]
    fn write_private_preview_file_sets_0600_and_cleans_up() {
        let root = std::env::temp_dir().join(format!(
            "askhuman-remote-preview-unit-{}",
            uuid::Uuid::new_v4()
        ));
        let dir = root.join("req").join("0-orig");
        let path = write_private_preview_file(&dir, "doc.txt", b"hello").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"hello");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
            let dir_mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    fn sample_remote_show(
        ui_key: &str,
        with_view: bool,
        popup_kind: &str,
    ) -> crate::ipc::ShowPayload {
        let view = with_view.then(|| {
            serde_json::from_value::<wire::RequestView>(serde_json::json!({
                "id": "orig-1",
                "kind": "ask",
                "popupKind": popup_kind,
                "project": { "key": "/repo", "name": "repo" },
                "agent": { "kind": "claude", "label": "Claude" },
                "source": "Claude",
                "createdAt": 1000,
                "contentHash": "abc",
                "ask": {
                    "message": {
                        "text": "hello",
                        "files": [{
                            "assetId": "asset-1",
                            "name": "doc.txt",
                            "size": 5,
                            "mime": "text/plain",
                            "isImage": false
                        }]
                    },
                    "questions": [{ "text": "Q1", "options": [] }],
                    "isMarkdown": true,
                    "selectOnly": false,
                    "single": false
                }
            }))
            .unwrap()
        });
        let attachments = view
            .as_ref()
            .and_then(|v| v.ask.as_ref())
            .map(|a| a.message.files.clone())
            .unwrap_or_default();
        crate::ipc::ShowPayload {
            origin: Some(PopupOrigin::Remote(Box::new(crate::ipc::RemoteOrigin {
                host_id: "mac-a".into(),
                host_name: "Mac A".into(),
                host_icon: None,
                origin_request_id: "orig-1".into(),
                origin_project_key: "/repo".into(),
                origin_repo: None,
                display_project: "repo".into(),
                origin_sequence: Some(0),
                agent_key: Some("claude:s:1".into()),
                popup_kind: popup_kind.into(),
                body_state: if with_view { "ready" } else { "loading" }.into(),
                from_snapshot: false,
                draft_fingerprint: String::new(),
                attachments,
                view,
            }))),
            request_id: ui_key.into(),
            sequence: 1,
            kind: crate::ipc::PopupRequestKind::Ask,
            interaction: crate::models::InteractionRequest::Ask(crate::models::AskRequest::new(
                crate::models::MessagePrompt::new("hello".into(), vec![]),
                vec![],
                true,
            )),
            caller_cwd: None,
            popup_edit: None,
            source: "Claude".into(),
            lang: "en".into(),
            project: "mac:mac-a:/repo".into(),
            agent_kind: Some("claude".into()),
            agent_session_id: Some("s:1".into()),
            agent_session_title: None,
            mcp_instance_id: None,
            agent_pid: None,
            agent_console_session_id: None,
            perf_id: String::new(),
            perf_autodismiss: false,
            created_at_ms: 1000,
            draft_key: None,
        }
    }

    #[tokio::test]
    async fn allow_local_files_respects_active_page_when_mixed_with_remote() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        let mut local = sample_remote_show("local-1", false, "ask");
        local.origin = None;
        local.project = "/local/repo".into();
        let remote = sample_remote_show("remote/r1", true, "ask");
        inbox.insert_for_test(local);
        inbox.insert_for_test(remote);
        inbox.activate_page("local-1", &[]).unwrap();
        assert!(inbox.allow_local_files(None).is_ok());
        assert!(inbox.allow_local_files(Some("local-1")).is_ok());
        assert!(inbox.allow_local_files(Some("remote/r1")).is_err());
        inbox.activate_page("remote/r1", &[]).unwrap();
        assert!(inbox.allow_local_files(None).is_err());
    }

    #[tokio::test]
    async fn cancel_succeeds_before_remote_body_finishes_loading() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        inbox.insert_for_test(sample_remote_show("remote/r-ask", false, "ask"));
        inbox.insert_for_test(sample_remote_show("remote/r-perm", false, "permission"));

        let ask_cancel = inbox
            .address_submission(
                "remote/r-ask",
                ClientMsg::Answer {
                    request_id: "remote/r-ask".into(),
                    action: crate::models::ChannelAction::Cancel,
                    answers: vec![],
                    directive: None,
                    annotations: vec![],
                    attachment_annotations: vec![],
                    wake: false,
                },
            )
            .await
            .unwrap();
        assert!(matches!(
            ask_cancel,
            ClientMsg::DesktopV7(op) if matches!(*op, DesktopOp::PopupAnswer { ref submission, .. } if submission.action == "cancel")
        ));

        let perm_cancel = inbox
            .address_submission(
                "remote/r-perm",
                ClientMsg::Answer {
                    request_id: "remote/r-perm".into(),
                    action: crate::models::ChannelAction::Cancel,
                    answers: vec![],
                    directive: None,
                    annotations: vec![],
                    attachment_annotations: vec![],
                    wake: false,
                },
            )
            .await
            .unwrap();
        assert!(matches!(
            perm_cancel,
            ClientMsg::DesktopV7(op) if matches!(*op, DesktopOp::PopupConfirm { ref submission, .. } if submission.dismiss)
        ));
    }

    #[tokio::test]
    async fn popup_reply_upload_ids_fit_the_receiving_mac_binary_envelope() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        let show = sample_remote_show("remote/r-att", true, "ask");
        let request = show.remote_ref().unwrap();
        inbox.insert_for_test(show);

        for (name, mime) in [("shot.png", "image/png"), ("notes.txt", "text/plain")] {
            let begin = tokio::select! {
                result = inbox.upload(&request, name, mime, vec![1, 2, 3]) => panic!("unexpected upload result: {result:?}"),
                message = rx.recv() => message.unwrap(),
            };
            let ClientMsg::DesktopV7(op) = begin else {
                panic!("expected a desktop operation");
            };
            let DesktopOp::PopupUploadBegin { upload, .. } = *op else {
                panic!("expected an upload");
            };
            assert_eq!(upload.scope.request_id.as_deref(), Some("orig-1"));
            assert!(crate::ios::crypto::id_to_bytes(&upload.upload_id).is_some());
        }
    }

    #[tokio::test]
    async fn popup_reply_upload_sends_full_ack_window_for_multichunk_attachments() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        let show = sample_remote_show("remote/r-multi", true, "ask");
        let request = show.remote_ref().unwrap();
        inbox.insert_for_test(show);

        // 5 chunks: gateway only ACKs after chunk 3 (next_index = 4) and after the final chunk 4.
        let payload = vec![0x5Au8; wire::ASSET_CHUNK_BYTES * 4 + 123];
        let upload_tx = inbox.upload_events.clone();
        let target_host = request.target_host.clone();
        let responder = tokio::spawn(async move {
            let ClientMsg::DesktopV7(begin_op) = rx.recv().await.unwrap() else {
                panic!("expected upload begin");
            };
            let DesktopOp::PopupUploadBegin { upload, .. } = *begin_op else {
                panic!("expected PopupUploadBegin");
            };
            assert_eq!(upload.chunks, 5);
            let upload_id = upload.upload_id.clone();

            let _ = upload_tx.send((
                target_host.clone(),
                wire::UploadAck {
                    upload_id: upload_id.clone(),
                    next_index: 0,
                    status: "ok".into(),
                    reason: None,
                },
            ));

            // Receive the entire 4-chunk window before sending the next ACK.
            for expected_idx in 0..wire::UPLOAD_ACK_EVERY_CHUNKS {
                let msg = tokio::time::timeout(Duration::from_secs(2), rx.recv())
                    .await
                    .expect("sender must fill the full ACK window without waiting per chunk")
                    .unwrap();
                let ClientMsg::DesktopV7(chunk_op) = msg else {
                    panic!("expected chunk op");
                };
                let DesktopOp::PopupUploadChunk { index, .. } = *chunk_op else {
                    panic!("expected PopupUploadChunk");
                };
                assert_eq!(index, expected_idx);
            }

            let _ = upload_tx.send((
                target_host.clone(),
                wire::UploadAck {
                    upload_id: upload_id.clone(),
                    next_index: wire::UPLOAD_ACK_EVERY_CHUNKS,
                    status: "ok".into(),
                    reason: None,
                },
            ));

            // Final chunk (index 4).
            let msg = tokio::time::timeout(Duration::from_secs(2), rx.recv())
                .await
                .expect("sender must send final chunk")
                .unwrap();
            let ClientMsg::DesktopV7(chunk_op) = msg else {
                panic!("expected final chunk op");
            };
            let DesktopOp::PopupUploadChunk { index, .. } = *chunk_op else {
                panic!("expected PopupUploadChunk");
            };
            assert_eq!(index, 4);

            let _ = upload_tx.send((
                target_host,
                wire::UploadAck {
                    upload_id: upload_id.clone(),
                    next_index: 5,
                    status: "complete".into(),
                    reason: None,
                },
            ));
            upload_id
        });

        let finished_id = inbox
            .upload(&request, "retina.png", "image/png", payload)
            .await
            .unwrap();
        let expected_id = responder.await.unwrap();
        assert_eq!(finished_id, expected_id);
    }

    #[tokio::test]
    async fn document_images_reuse_static_and_dynamic_indices() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        let id = "remote/document";
        let mut show = sample_remote_show(id, true, "ask");
        let Some(PopupOrigin::Remote(origin)) = &mut show.origin else {
            unreachable!()
        };
        let explicit = origin.attachments[0].clone();
        let mut inline = explicit.clone();
        inline.asset_id = "inline".into();
        let view = origin.view.as_mut().unwrap();
        for asset in [&explicit, &inline, &inline] {
            view.inline_assets.push(wire::InlineAssetRef {
                ref_keys: vec![],
                status: wire::InlineAssetStatus::File,
                asset: Some(asset.clone()),
                name: None,
            });
        }
        let mut image = inline.clone();
        image.asset_id = "figure".into();
        image.name = "figure.png".into();
        image.is_image = true;
        image.mime = "image/png".into();
        image.thumb = Some(crate::ios::crypto::b64u(b"jpeg"));
        inbox.insert_for_test(show);
        assert_eq!(inbox.register_document_asset(id, &explicit).unwrap(), 0);
        assert_eq!(inbox.register_document_asset(id, &inline).unwrap(), 1);
        let links = inbox.asset_link_events.clone();
        let assets = inbox.asset_events.clone();
        let responder = tokio::spawn(async move {
            for _ in 0..2 {
                let Some(ClientMsg::DesktopV7(op)) = rx.recv().await else {
                    panic!("missing link request")
                };
                let DesktopOp::PopupAssetLinkGet {
                    request,
                    op_id,
                    asset_id,
                    ref_key,
                    image: true,
                } = *op
                else {
                    panic!("expected image link request")
                };
                assert_eq!(asset_id, "asset-1");
                assert_eq!(ref_key, "figure-key");
                links
                    .send(DesktopEvent::PopupAssetLinkResult {
                        request,
                        op_id,
                        asset: Some(image.clone()),
                        reason: None,
                    })
                    .unwrap();
            }
            let Some(ClientMsg::DesktopV7(op)) = rx.recv().await else {
                panic!("missing asset request")
            };
            let DesktopOp::PopupAssetGet {
                request,
                asset_id,
                index,
                generation,
                variant,
            } = *op
            else {
                panic!("expected asset request")
            };
            assert_eq!(asset_id.as_deref(), Some("figure"));
            assert_eq!(index, 2);
            assets
                .send(DesktopEvent::PopupAssetResult {
                    request,
                    index,
                    generation,
                    variant,
                    data: Some(base64::engine::general_purpose::STANDARD.encode(b"image")),
                    error: None,
                })
                .unwrap();
        });
        for _ in 0..2 {
            let result = inbox
                .resolve_remote_document_image(id, 0, "figure-key")
                .await
                .unwrap();
            assert_eq!(result.index, 2);
            assert_eq!(
                result.thumb_data_url,
                inbox.remote_thumbnail(id, 2).await.unwrap()
            );
            assert_eq!(inbox.remote_owner_meta(id, 2).unwrap().name, "figure.png");
        }
        assert_eq!(inbox.remote_dynamic_assets.lock().unwrap()[id].len(), 1);
        let file = inbox
            .resolve_remote_preview_file(id, 2, 1, None)
            .await
            .unwrap();
        assert_eq!(std::fs::read(file.path).unwrap(), b"image");
        responder.await.unwrap();
        inbox.clear_remote_assets_for(id).await.unwrap();
        assert!(!inbox.remote_dynamic_assets.lock().unwrap().contains_key(id));
    }

    #[test]
    fn annotation_navigation_reopens_document_images_by_asset_id() {
        use crate::app::linked_files::Linked;
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        let id = "remote/annotation";
        let show = sample_remote_show(id, true, "ask");
        inbox.insert_for_test(show);
        let mut image = inbox.remote_origin(id).unwrap().attachments[0].clone();
        image.asset_id = "figure".into();
        image.name = "figure.png".into();
        image.is_image = true;
        assert_eq!(inbox.register_document_asset(id, &image).unwrap(), 1);
        for path in ["figure", " remote:mac-a:figure "] {
            let Linked::File { index, file } = inbox.resolve_remote_inline_link(id, path).unwrap()
            else {
                panic!("expected a document image");
            };
            assert_eq!(index, 1);
            assert_eq!(file.path, "figure");
            assert!(file.is_image);
        }
        assert!(inbox
            .resolve_remote_inline_link(id, "remote:other:figure")
            .is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn document_image_timeout_cancels_the_matching_lookup() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        let id = "remote/timeout";
        inbox.insert_for_test(sample_remote_show(id, true, "ask"));
        assert_eq!(
            inbox
                .resolve_remote_document_image(id, 0, "key")
                .await
                .unwrap_err(),
            "remote document image request timed out"
        );
        let ClientMsg::DesktopV7(get) = rx.try_recv().unwrap() else {
            panic!("missing lookup")
        };
        let DesktopOp::PopupAssetLinkGet { request, op_id, .. } = *get else {
            panic!("expected lookup")
        };
        let ClientMsg::DesktopV7(cancel) = rx.try_recv().unwrap() else {
            panic!("missing cancellation")
        };
        assert!(matches!(*cancel, DesktopOp::PopupAssetLinkCancel {
            request: r, op_id: op,
        } if r == request && op == op_id));
    }

    #[tokio::test]
    async fn cached_popup_and_history_thumbnails_release_locks_before_rendering() {
        use crate::image_thumbnail::{DESKTOP_MAX_EDGE, DESKTOP_MAX_OUTPUT_BYTES, WORKERS};
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        let id = "remote/screenshots";
        let asset_id = "hp:ex-1:m:0";
        let mut show = sample_remote_show(id, true, "ask");
        let Some(PopupOrigin::Remote(origin)) = &mut show.origin else {
            unreachable!()
        };
        let asset = &mut origin.attachments[0];
        asset.is_image = true;
        asset.name = "screenshot.png".into();
        asset.mime = "image/png".into();
        let mut history = asset.clone();
        history.asset_id = asset_id.into();
        inbox.insert_for_test(show);
        inbox
            .remote_history_asset_meta
            .lock()
            .unwrap()
            .insert((id.into(), asset_id.into()), history);
        assert!(inbox.remote_thumbnail(id, 0).await.unwrap().is_none());
        assert!(inbox
            .remote_history_thumbnail(id, asset_id)
            .await
            .unwrap()
            .is_none());
        assert!(inbox
            .remote_history_thumbnail("unknown", asset_id)
            .await
            .is_err());
        assert!(inbox.remote_history_thumbnail(id, "unknown").await.is_err());
        assert!(inbox.remote_thumbnail(id, 1).await.is_err());

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("screenshot.png");
        let history_path = dir.path().join("history.png");
        image::RgbImage::new(1440, 3120).save(&path).unwrap();
        std::fs::copy(&path, &history_path).unwrap();
        assert!(inbox.commit_remote_asset(id, (id.into(), 0, None), path));
        assert!(inbox.commit_remote_history_asset(id, asset_id.into(), history_path));

        // Pause both jobs at the worker boundary so lock assertions never depend on timing.
        let permits = WORKERS.acquire_many(4).await.unwrap();
        let mut active = std::pin::pin!(inbox.remote_thumbnail(id, 0));
        let mut history = std::pin::pin!(inbox.remote_history_thumbnail(id, asset_id));
        assert!(futures_util::poll!(&mut active).is_pending());
        assert!(futures_util::poll!(&mut history).is_pending());
        assert!(inbox.remote_assets.try_lock().is_ok());
        assert!(inbox.remote_history_assets.try_lock().is_ok());
        assert!(inbox.remote_history_asset_meta.try_lock().is_ok());
        drop(permits);
        let (active, history) = tokio::join!(active, history);
        for result in [active, history] {
            let url = result.unwrap().unwrap();
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(url.strip_prefix("data:image/jpeg;base64,").unwrap())
                .unwrap();
            assert!(bytes.len() <= DESKTOP_MAX_OUTPUT_BYTES);
            let image = image::load_from_memory(&bytes).unwrap();
            assert_eq!(image.height(), DESKTOP_MAX_EDGE);
            assert!(image.width().abs_diff(236) <= 1);
        }
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn queued_thumbnails_are_revoked_before_cached_files_are_deleted() {
        use crate::image_thumbnail::WORKERS;
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        let id = "remote/queued";
        let asset_id = "hp:ex-1:m:0";
        inbox.insert_for_test(sample_remote_show(id, true, "ask"));
        let mut asset = inbox.remote_origin(id).unwrap().attachments[0].clone();
        asset.asset_id = asset_id.into();
        asset.name = "picture.png".into();
        asset.is_image = true;
        let history_key = (id.to_owned(), asset_id.to_owned());
        inbox
            .remote_history_asset_meta
            .lock()
            .unwrap()
            .insert(history_key.clone(), asset);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("picture.png");
        image::RgbImage::new(16, 8).save(&path).unwrap();
        assert!(inbox.commit_remote_asset(id, (id.into(), 0, None), path.clone()));
        assert!(inbox.commit_remote_history_asset(id, asset_id.into(), path.clone()));

        // An individual history asset can be revoked while its request is still pending.
        let permits = WORKERS.acquire_many(4).await.unwrap();
        let mut removed = std::pin::pin!(inbox.remote_history_thumbnail(id, asset_id));
        assert!(futures_util::poll!(&mut removed).is_pending());
        inbox
            .remote_history_assets
            .lock()
            .unwrap()
            .remove(&history_key);
        drop(permits);
        assert!(removed.await.unwrap().is_none());

        assert!(inbox.commit_remote_history_asset(id, asset_id.into(), path.clone()));
        let permits = WORKERS.acquire_many(4).await.unwrap();
        let mut active = std::pin::pin!(inbox.remote_thumbnail(id, 0));
        let mut history = std::pin::pin!(inbox.remote_history_thumbnail(id, asset_id));
        assert!(futures_util::poll!(&mut active).is_pending());
        assert!(futures_util::poll!(&mut history).is_pending());
        inbox
            .begin_remote_dismiss(&crate::local_image::Registry::default(), id)
            .unwrap();
        inbox.finish_for_test(id);
        drop(permits);
        let (active, history) = tokio::join!(active, history);
        assert!(active.unwrap().is_none());
        assert!(history.unwrap().is_none());
        assert!(path.is_file());
        assert!(inbox
            .remote_history_assets
            .lock()
            .unwrap()
            .contains_key(&history_key));
    }

    #[tokio::test]
    async fn remote_cached_images_treat_missing_files_and_directories_as_cache_misses() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        let id = "remote/missing";
        inbox.insert_for_test(sample_remote_show(id, true, "ask"));
        let registry = crate::local_image::Registry::default();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.png");
        for cached in [dir.path(), path.as_path()] {
            assert!(inbox.commit_remote_asset(id, (id.into(), 0, None), cached.to_owned()));
            for thumbnail in [false, true] {
                assert!(inbox
                    .remote_cached_image(&registry, "popup", id, 0, thumbnail)
                    .await
                    .unwrap()
                    .is_none());
            }
        }
        std::fs::write(&path, b"invalid image").unwrap();
        assert_eq!(
            inbox
                .remote_cached_image(&registry, "popup", id, 0, true)
                .await
                .unwrap_err(),
            "imageFailed"
        );
    }

    #[tokio::test]
    async fn cached_image_only_serves_the_original_until_request_release() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        let id = "remote/cached";
        inbox.insert_for_test(sample_remote_show(id, true, "ask"));
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("cached.png");
        image::RgbImage::new(4, 3).save(&path).unwrap();
        let registry = crate::local_image::Registry::default();
        inbox.commit_remote_asset(id, (id.into(), 0, Some("preview".into())), path.clone());
        assert!(inbox
            .remote_cached_image(&registry, "popup", id, 0, false)
            .await
            .unwrap()
            .is_none());
        inbox.commit_remote_asset(id, (id.into(), 0, None), path);
        let prepared = inbox
            .remote_cached_image(&registry, "popup", id, 0, false)
            .await
            .unwrap()
            .unwrap();
        let thumb = inbox
            .remote_cached_image(&registry, "popup", id, 0, true)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(thumb.token, prepared.token);
        let thumbnail_request = tauri::http::Request::builder()
            .uri(format!(
                "{}://localhost/{}",
                crate::local_image::SCHEME,
                thumb.token
            ))
            .body(Vec::new())
            .unwrap();
        assert_eq!(
            registry.respond("popup", &thumbnail_request).headers()["Content-Type"],
            "image/jpeg"
        );
        let request = tauri::http::Request::builder()
            .uri(format!(
                "{}://localhost/{}",
                crate::local_image::SCHEME,
                prepared.token
            ))
            .body(Vec::new())
            .unwrap();
        assert_eq!(
            registry.respond("popup", &request).status(),
            tauri::http::StatusCode::OK
        );
        assert_eq!(
            registry.respond("history", &request).status(),
            tauri::http::StatusCode::NOT_FOUND
        );
        registry.release_remote_request(id);
        assert_eq!(
            registry.respond("popup", &thumbnail_request).status(),
            tauri::http::StatusCode::NOT_FOUND
        );
        assert_eq!(
            registry.respond("popup", &request).status(),
            tauri::http::StatusCode::NOT_FOUND
        );
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn remote_preview_downloads_caches_and_cleans_up_on_clear() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        let show = sample_remote_show("remote/r-att", true, "ask");
        let expected_ref = show.remote_ref().unwrap();
        inbox.insert_for_test(show);

        let asset_tx = inbox.asset_events.clone();
        let responder = tokio::spawn(async move {
            let msg = rx.recv().await.unwrap();
            assert!(matches!(
                msg,
                ClientMsg::DesktopV7(op) if matches!(*op, DesktopOp::PopupAssetGet { index: 0, generation: 1, .. })
            ));
            let _ = asset_tx.send(DesktopEvent::PopupAssetResult {
                request: expected_ref,
                index: 0,
                generation: 1,
                variant: None,
                data: Some(base64::engine::general_purpose::STANDARD.encode(b"hello")),
                error: None,
            });
        });

        let file = inbox
            .resolve_remote_preview_file("remote/r-att", 0, 1, None)
            .await
            .unwrap();
        responder.await.unwrap();
        assert_eq!(std::fs::read(&file.path).unwrap(), b"hello");

        // Second lookup hits cache without sending another IPC message.
        let cached = inbox.cached_remote_preview_file("remote/r-att", 0).unwrap();
        assert_eq!(cached.path, file.path);

        let cleanup = inbox.clear_remote_assets_for("remote/r-att");
        assert!(inbox.cached_remote_preview_file("remote/r-att", 0).is_err());
        cleanup.await.unwrap();
        assert!(!inbox.remote_request_dir("remote/r-att").exists());
        assert!(!Path::new(&file.path).exists());
    }

    #[tokio::test]
    async fn remote_image_stays_servable_across_message_switch_until_cleared() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        let mut remote = sample_remote_show("remote/r-img", true, "ask");
        if let Some(PopupOrigin::Remote(ref mut origin)) = remote.origin {
            origin.attachments[0].name = "shot.png".into();
            origin.attachments[0].mime = "image/png".into();
            origin.attachments[0].is_image = true;
            if let Some(ask) = origin.view.as_mut().and_then(|v| v.ask.as_mut()) {
                ask.message.files[0].name = "shot.png".into();
                ask.message.files[0].mime = "image/png".into();
                ask.message.files[0].is_image = true;
            }
        }
        let expected_ref = remote.remote_ref().unwrap();
        let mut other = sample_remote_show("local-b", false, "ask");
        other.origin = None;
        other.project = "/local/repo".into();
        inbox.insert_for_test(remote);
        inbox.insert_for_test(other);
        inbox.activate_page("remote/r-img", &[]).unwrap();

        let mut png_bytes = Vec::new();
        image::RgbaImage::new(4, 3)
            .write_to(
                &mut std::io::Cursor::new(&mut png_bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        let expected_png = png_bytes.clone();

        let asset_tx = inbox.asset_events.clone();
        let responder = tokio::spawn(async move {
            loop {
                let msg = rx.recv().await.unwrap();
                if matches!(
                    msg,
                    ClientMsg::DesktopV7(ref op)
                        if matches!(**op, DesktopOp::PopupAssetGet { index: 0, generation: 1, .. })
                ) {
                    let _ = asset_tx.send(DesktopEvent::PopupAssetResult {
                        request: expected_ref,
                        index: 0,
                        generation: 1,
                        variant: None,
                        data: Some(base64::engine::general_purpose::STANDARD.encode(&png_bytes)),
                        error: None,
                    });
                    break;
                }
            }
            rx
        });

        let file = inbox
            .resolve_remote_preview_file("remote/r-img", 0, 1, None)
            .await
            .unwrap();
        let mut rx = responder.await.unwrap();

        let registry = crate::local_image::Registry::default();
        let crate::attachment_preview::Content::Image { url: token, .. } =
            crate::attachment_preview::load_url(
                &file.path,
                &registry.for_remote_request("remote/r-img"),
                "popup",
            )
        else {
            panic!("expected image preview content");
        };
        let image_req = tauri::http::Request::builder()
            .uri(format!(
                "{}://localhost/{token}",
                crate::local_image::SCHEME
            ))
            .body(Vec::new())
            .unwrap();
        let first_resp = registry.respond("popup", &image_req);
        assert_eq!(first_resp.status(), tauri::http::StatusCode::OK);
        assert_eq!(first_resp.body(), &expected_png);

        // Switching to another message and back must keep the downloaded temp file and
        // its already-issued `local_image` token servable without re-downloading.
        inbox.activate_page("local-b", &[]).unwrap();
        assert!(Path::new(&file.path).is_file());
        assert_eq!(
            inbox
                .cached_remote_preview_file("remote/r-img", 0)
                .unwrap()
                .path,
            file.path
        );
        inbox.activate_page("remote/r-img", &[]).unwrap();
        while rx.try_recv().is_ok() {}

        let reopened_resp = registry.respond("popup", &image_req);
        assert_eq!(reopened_resp.status(), tauri::http::StatusCode::OK);
        assert_eq!(reopened_resp.body(), &expected_png);

        let reused = inbox
            .resolve_remote_preview_file("remote/r-img", 0, 2, None)
            .await
            .unwrap();
        assert_eq!(reused.path, file.path);
        assert!(rx.try_recv().is_err());

        // Revocation must work even when the deletion worker has not started yet.
        inbox
            .begin_remote_dismiss(&registry, "remote/r-img")
            .unwrap();
        assert!(Path::new(&file.path).is_file());
        assert_eq!(
            registry.respond("popup", &image_req).status(),
            tauri::http::StatusCode::NOT_FOUND
        );
        let cleanup = inbox.clear_remote_assets_for("remote/r-img");
        assert!(inbox.cached_remote_preview_file("remote/r-img", 0).is_err());
        cleanup.await.unwrap();
        assert!(!Path::new(&file.path).exists());
    }

    #[tokio::test]
    async fn remote_assets_survive_multi_member_activation_and_check_disk_existence() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        let note = sample_remote_show("remote/r-note", true, "note");
        let note_ref = note.remote_ref().unwrap();
        let ask = sample_remote_show("remote/r-ask", true, "ask");
        inbox.insert_for_test(note);
        inbox.insert_for_test(ask);
        inbox.activate_page("remote/r-note", &[]).unwrap();

        let asset_tx = inbox.asset_events.clone();
        let responder = tokio::spawn(async move {
            loop {
                let msg = rx.recv().await.unwrap();
                if matches!(
                    msg,
                    ClientMsg::DesktopV7(ref op)
                        if matches!(**op, DesktopOp::PopupAssetGet { index: 0, generation: 1, .. })
                ) {
                    let _ = asset_tx.send(DesktopEvent::PopupAssetResult {
                        request: note_ref,
                        index: 0,
                        generation: 1,
                        variant: None,
                        data: Some(base64::engine::general_purpose::STANDARD.encode(b"note-body")),
                        error: None,
                    });
                    break;
                }
            }
            rx
        });

        let file = inbox
            .resolve_remote_preview_file("remote/r-note", 0, 1, None)
            .await
            .unwrap();
        let _rx = responder.await.unwrap();

        // Activating the sibling card alone before declaring the combined page must keep the note's file.
        inbox.activate_page("remote/r-ask", &[]).unwrap();
        inbox
            .activate_page(
                "remote/r-ask",
                &["remote/r-note".to_string(), "remote/r-ask".to_string()],
            )
            .unwrap();
        assert_eq!(
            inbox
                .cached_remote_preview_file("remote/r-note", 0)
                .unwrap()
                .path,
            file.path
        );

        // Committing a finished download works for any still-pending request and rejects ended ones.
        let extra = PathBuf::from(&file.path);
        assert!(inbox.commit_remote_asset(
            "remote/r-note",
            ("remote/r-note".into(), 1, None),
            extra.clone(),
        ));
        assert!(!inbox.commit_remote_asset(
            "remote/ended",
            ("remote/ended".into(), 0, None),
            extra,
        ));

        // If the temp file disappears externally, cached_remote_preview_file reports it missing.
        std::fs::remove_file(&file.path).unwrap();
        assert!(inbox
            .cached_remote_preview_file("remote/r-note", 0)
            .is_err());
    }

    #[tokio::test]
    async fn remote_session_history_fetches_page_caches_picture_and_resolves_inline_link() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        let show = sample_remote_show("remote/r-hist", true, "ask");
        let expected_ref = show.remote_ref().unwrap();
        inbox.insert_for_test(show);

        let history_tx = inbox.history_events.clone();
        let responder = tokio::spawn(async move {
            let msg = rx.recv().await.unwrap();
            let ClientMsg::DesktopV7(op) = msg else {
                panic!("expected DesktopV7");
            };
            let DesktopOp::PopupSessionHistoryGet { op_id, limit, .. } = *op else {
                panic!("expected PopupSessionHistoryGet");
            };
            assert_eq!(limit, 5);
            let pic = wire::AssetRef {
                asset_id: "hp:ex-1:m:0".into(),
                name: "diagram.png".into(),
                size: 4,
                mime: "image/png".into(),
                is_image: true,
                thumb: None,
                too_large: false,
                gone: false,
                preview: false,
                project_file_links: false,
                sha256: None,
            };
            let inline_doc = wire::AssetRef {
                asset_id: "hi:ex-1:0".into(),
                name: "spec.md".into(),
                size: 6,
                mime: "text/markdown".into(),
                is_image: false,
                thumb: None,
                too_large: false,
                gone: false,
                preview: false,
                project_file_links: false,
                sha256: None,
            };
            let _ = history_tx.send(DesktopEvent::PopupSessionHistoryResult {
                request: expected_ref.clone(),
                op_id: op_id.clone(),
                page: Some(wire::SessionHistory {
                    req_id: op_id,
                    agent_key: "claude:s1".into(),
                    items: vec![wire::SessionExchange {
                        id: "ex-1".into(),
                        at: 1000,
                        asked_at: None,
                        channel: "popup".into(),
                        markdown: true,
                        message: "See [spec](docs/spec.md)".into(),
                        attachments: 1,
                        pictures: vec![pic],
                        qs: Vec::new(),
                        notes: 0,
                        attachment_annotations: Vec::new(),
                        r#async: false,
                        away_report: false,
                        note_reply: None,
                        inline_assets: vec![wire::InlineAssetRef {
                            ref_keys: vec![
                                crate::inline_links::normalize_inline_href("docs/spec.md")
                                    .unwrap()
                                    .ref_key,
                            ],
                            status: wire::InlineAssetStatus::File,
                            asset: Some(inline_doc),
                            name: Some("spec.md".into()),
                        }],
                        refs: Vec::new(),
                    }],
                    more: false,
                    title_history: Vec::new(),
                }),
                error: None,
            });

            // Second IPC call downloads the history picture on demand.
            let msg2 = rx.recv().await.unwrap();
            let ClientMsg::DesktopV7(op2) = msg2 else {
                panic!("expected DesktopV7");
            };
            let DesktopOp::PopupSessionHistoryAssetGet {
                asset_id,
                generation,
                ..
            } = *op2
            else {
                panic!("expected PopupSessionHistoryAssetGet");
            };
            assert_eq!(asset_id, "hp:ex-1:m:0");
            assert_eq!(generation, 1);
            let _ = history_tx.send(DesktopEvent::PopupSessionHistoryAssetResult {
                request: expected_ref,
                asset_id,
                generation,
                data: Some(base64::engine::general_purpose::STANDARD.encode(b"PNG!")),
                variant: None,
                error: None,
            });
        });

        let page = inbox
            .remote_session_history_get("remote/r-hist", 2000, None, 5)
            .await
            .unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].id, "ex-1");

        let linked = inbox
            .resolve_remote_history_inline_link("remote/r-hist", "ex-1", "docs/spec.md")
            .unwrap();
        assert!(matches!(
            linked,
            crate::app::linked_files::Linked::File { index: 0, ref file } if file.path == "hi:ex-1:0" && file.name == "spec.md"
        ));

        let file = inbox
            .resolve_remote_history_preview_file("remote/r-hist", "hp:ex-1:m:0", 1)
            .await
            .unwrap();
        responder.await.unwrap();
        assert_eq!(std::fs::read(&file.path).unwrap(), b"PNG!");
        assert_eq!(
            inbox
                .cached_remote_history_preview_file("remote/r-hist", "hp:ex-1:m:0")
                .unwrap()
                .path,
            file.path
        );

        // Unknown asset ids not returned by Origin are rejected.
        assert!(inbox
            .resolve_remote_history_preview_file("remote/r-hist", "hp:evil:m:0", 2)
            .await
            .is_err());

        // Cleanup removes the cached file and metadata.
        let cleanup = inbox.clear_remote_assets_for("remote/r-hist");
        assert!(inbox
            .cached_remote_history_preview_file("remote/r-hist", "hp:ex-1:m:0")
            .is_err());
        cleanup.await.unwrap();
        assert!(!Path::new(&file.path).exists());
    }

    #[tokio::test]
    async fn remote_thumbnail_converts_base64url_wire_thumb_to_standard_data_url() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        let mut show = sample_remote_show("remote/r-thumb", true, "ask");
        // Raw bytes whose base64url encoding contains both `-` and `_` and requires `=` padding.
        let raw_jpeg = [0xFB, 0xEF, 0xBE, 0xFF, 0xFF];
        let b64u_thumb = crate::ios::crypto::b64u(&raw_jpeg);
        assert!(b64u_thumb.contains('-') && b64u_thumb.contains('_') && !b64u_thumb.contains('='));
        if let Some(PopupOrigin::Remote(ref mut origin)) = show.origin {
            origin.attachments[0].is_image = true;
            origin.attachments[0].thumb = Some(b64u_thumb);
        }
        inbox.insert_for_test(show);

        let url = inbox
            .remote_thumbnail("remote/r-thumb", 0)
            .await
            .unwrap()
            .expect("thumbnail data url");
        assert_eq!(
            url,
            format!(
                "data:image/jpeg;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(raw_jpeg)
            )
        );
    }

    #[test]
    fn write_unique_download_file_avoids_collisions_and_preserves_unicode() {
        let dir =
            std::env::temp_dir().join(format!("askhuman-remote-dl-unit-{}", uuid::Uuid::new_v4()));
        let (p0, n0) = write_unique_download_file(&dir, "架构图.png", b"a").unwrap();
        let (p1, n1) = write_unique_download_file(&dir, "架构图.png", b"b").unwrap();
        let (p2, n2) = write_unique_download_file(&dir, "架构图.png", b"c").unwrap();
        let (_, m0) = write_unique_download_file(&dir, "Makefile", b"1").unwrap();
        let (_, m1) = write_unique_download_file(&dir, "Makefile", b"2").unwrap();
        assert_eq!(n0, "架构图.png");
        assert_eq!(n1, "架构图 (1).png");
        assert_eq!(n2, "架构图 (2).png");
        assert_eq!(m0, "Makefile");
        assert_eq!(m1, "Makefile (1)");
        assert_eq!(std::fs::read(&p0).unwrap(), b"a");
        assert_eq!(std::fs::read(&p1).unwrap(), b"b");
        assert_eq!(std::fs::read(&p2).unwrap(), b"c");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn classify_remote_preview_error_maps_limit_and_missing_cleanly() {
        assert_eq!(
            classify_remote_preview_error("remote attachment exceeds transfer limit"),
            Some("tooLarge")
        );
        assert_eq!(classify_remote_preview_error("tooLarge"), Some("tooLarge"));
        assert_eq!(
            classify_remote_preview_error("remote attachment is no longer available"),
            Some("missing")
        );
        assert_eq!(classify_remote_preview_error("notFound"), Some("missing"));
        assert_eq!(classify_remote_preview_error("network timeout"), None);
    }

    #[tokio::test]
    async fn concurrent_remote_fetches_deduplicate_and_resist_preview_cancel() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = std::sync::Arc::new(Inbox::new(tx, 1, false));
        let mut show = sample_remote_show("remote/r-dedup", true, "ask");
        if let Some(PopupOrigin::Remote(ref mut origin)) = show.origin {
            origin.attachments[0].name = "架构图.png".into();
        }
        inbox.insert_for_test(show);

        let inbox_preview = inbox.clone();
        let preview_task = tokio::spawn(async move {
            inbox_preview
                .resolve_remote_preview_file("remote/r-dedup", 0, 1, None)
                .await
        });
        let first_req = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        let req_ref = match first_req {
            ClientMsg::DesktopV7(op) => match *op {
                DesktopOp::PopupAssetGet {
                    request,
                    index: 0,
                    generation: 1,
                    variant: None,
                    asset_id: Some(asset_id),
                } if asset_id == "asset-1" => request,
                other => panic!("unexpected op: {other:?}"),
            },
            other => panic!("unexpected msg: {other:?}"),
        };

        // Second non-preview fetch joins the same in-flight transfer and marks it non-cancelable.
        let inbox_fetch = inbox.clone();
        let fetch_task = tokio::spawn(async move {
            inbox_fetch
                .fetch_remote_owner_file("remote/r-dedup", 0)
                .await
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        // A preview cancel for generation 1 must NOT send PopupLoadCancel now.
        inbox.cancel_remote_preview_wire("remote/r-dedup", 1);
        assert!(
            rx.try_recv().is_err(),
            "deduped non-preview fetch must neither re-request nor send PopupLoadCancel"
        );

        let _ = inbox.asset_events.send(DesktopEvent::PopupAssetResult {
            request: req_ref,
            index: 0,
            generation: 1,
            variant: None,
            data: Some(base64::engine::general_purpose::STANDARD.encode(b"IMGDATA")),
            error: None,
        });

        let preview_file = preview_task.await.unwrap().unwrap();
        let fetched = fetch_task.await.unwrap().unwrap();
        assert_eq!(std::fs::read(&preview_file.path).unwrap(), b"IMGDATA");
        assert_eq!(std::fs::read(&fetched.export_path).unwrap(), b"IMGDATA");
        assert!(fetched.export_path.ends_with("架构图.png"));
        assert!(inbox.is_exported_remote_path(&fetched.export_path));

        // Cleanup removes the transient preview cache but keeps the exported file alive on disk.
        let cleanup = inbox.clear_remote_assets_for("remote/r-dedup");
        cleanup.await.unwrap();
        assert!(!Path::new(&preview_file.path).exists());
        assert!(!inbox.is_exported_remote_path(&fetched.export_path));
        assert!(Path::new(&fetched.export_path).is_file());
        assert_eq!(std::fs::read(&fetched.export_path).unwrap(), b"IMGDATA");
    }

    #[tokio::test]
    async fn download_save_as_and_states_hydrate_active_and_history_remote_assets() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = std::sync::Arc::new(Inbox::new(tx, 1, false));
        let mut show = sample_remote_show("remote/r-dl", true, "ask");
        if let Some(PopupOrigin::Remote(ref mut origin)) = show.origin {
            origin.attachments[0].name = "中文报告 (1).pdf".into();
        }
        inbox.insert_for_test(show);

        let inbox_resp = inbox.clone();
        let responder = tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                if let ClientMsg::DesktopV7(op) = msg {
                    if let DesktopOp::PopupAssetGet {
                        request,
                        index,
                        generation,
                        variant,
                        ..
                    } = *op
                    {
                        let _ = inbox_resp
                            .asset_events
                            .send(DesktopEvent::PopupAssetResult {
                                request,
                                index,
                                generation,
                                variant,
                                data: Some(
                                    base64::engine::general_purpose::STANDARD.encode(b"PDF-BYTES"),
                                ),
                                error: None,
                            });
                        break;
                    }
                }
            }
        });

        let dl_dir =
            std::env::temp_dir().join(format!("askhuman-remote-dl-test-{}", uuid::Uuid::new_v4()));
        let saved = inbox
            .download_remote_owner_to_dir("remote/r-dl", 0, &dl_dir)
            .await
            .unwrap();
        responder.await.unwrap();
        assert_eq!(saved.file_name, "中文报告 (1).pdf");
        assert_eq!(std::fs::read(&saved.path).unwrap(), b"PDF-BYTES");
        assert_eq!(
            inbox.saved_remote_owner_path("remote/r-dl", 0).unwrap(),
            PathBuf::from(&saved.path)
        );

        // Second download hits cache (no second peer op) and auto-disambiguates the filename.
        let saved2 = inbox
            .download_remote_owner_to_dir("remote/r-dl", 0, &dl_dir)
            .await
            .unwrap();
        assert_eq!(saved2.file_name, "中文报告 (1) (1).pdf");

        // Save As writes atomically to an explicit path.
        let custom_dest = dl_dir.join("custom/out.pdf");
        let saved_as = inbox
            .save_remote_owner_to_path("remote/r-dl", 0, &custom_dest)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&saved_as.path).unwrap(), b"PDF-BYTES");

        // Hydration reports both ready_paths and saved_files.
        let states = inbox.remote_owner_states("remote/r-dl").unwrap();
        assert_eq!(states.ready_paths.get(&0), Some(&saved.export_path));
        assert_eq!(
            states.saved_files.get(&0).map(|s| s.path.as_str()),
            Some(saved_as.path.as_str())
        );

        let _ = std::fs::remove_dir_all(&dl_dir);
    }

    #[test]
    fn prune_export_cache_enforces_size_limit_while_sparing_protected_dirs() {
        let root = std::env::temp_dir().join(format!(
            "askhuman-export-prune-unit-{}",
            uuid::Uuid::new_v4()
        ));
        let old_dir = root.join("aaaa000000000001");
        let keep_dir = root.join("bbbb000000000002");
        let other_active = root.join("cccc000000000003");
        std::fs::create_dir_all(&old_dir).unwrap();
        std::fs::write(old_dir.join("old.bin"), vec![1u8; 64]).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        std::fs::create_dir_all(&other_active).unwrap();
        std::fs::write(other_active.join("active.bin"), vec![3u8; 64]).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        std::fs::create_dir_all(&keep_dir).unwrap();
        std::fs::write(keep_dir.join("new.bin"), vec![2u8; 64]).unwrap();

        let protected =
            HashSet::from(["bbbb000000000002".to_owned(), "cccc000000000003".to_owned()]);
        prune_export_cache_now(&root, &protected, Duration::from_secs(3600), 130);
        assert!(!old_dir.exists());
        assert!(keep_dir.join("new.bin").is_file());
        assert!(other_active.join("active.bin").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn history_owner_states_materializes_cached_file_without_deadlock() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        let show = sample_remote_show("remote/r-hstate", true, "ask");
        inbox.insert_for_test(show);
        let asset: wire::AssetRef = serde_json::from_value(serde_json::json!({
            "assetId": "hp:ex-1:m:0",
            "name": "diagram.png",
            "size": 4,
            "mime": "image/png",
            "isImage": true
        }))
        .unwrap();
        inbox
            .remote_history_asset_meta
            .lock()
            .unwrap()
            .insert(("remote/r-hstate".into(), "hp:ex-1:m:0".into()), asset);
        let dir = inbox.remote_request_dir("remote/r-hstate").join("history");
        let cached = write_private_preview_file(&dir, "diagram.png", b"PNG!").unwrap();
        assert!(inbox.commit_remote_history_asset("remote/r-hstate", "hp:ex-1:m:0".into(), cached));

        let owner = format!(
            "{}remote/r-hstate::hp:ex-1:m:0",
            super::super::attachment_owner::POPUP_REMOTE_HISTORY_PREFIX
        );
        let states = inbox.remote_owner_states(&owner).unwrap();
        let exported = states.ready_paths.get(&0).expect("export materialized");
        assert_eq!(std::fs::read(exported).unwrap(), b"PNG!");
    }

    #[tokio::test]
    async fn editing_opened_export_does_not_corrupt_subsequent_downloads() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Inbox::new(tx, 1, false);
        let show = sample_remote_show("remote/r-edit", true, "ask");
        inbox.insert_for_test(show);
        let dir = inbox.remote_request_dir("remote/r-edit").join("0-orig");
        let cached = write_private_preview_file(&dir, "doc.txt", b"ORIGINAL").unwrap();
        assert!(inbox.commit_remote_asset(
            "remote/r-edit",
            ("remote/r-edit".into(), 0, None),
            cached
        ));

        let first = inbox
            .fetch_remote_owner_file("remote/r-edit", 0)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&first.export_path).unwrap(), b"ORIGINAL");

        // Simulate an external editor modifying the opened export file in place.
        std::fs::write(&first.export_path, b"TAMPERED").unwrap();

        let dl_dir =
            std::env::temp_dir().join(format!("askhuman-remote-edit-dl-{}", uuid::Uuid::new_v4()));
        let downloaded = inbox
            .download_remote_owner_to_dir("remote/r-edit", 0, &dl_dir)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&downloaded.path).unwrap(), b"ORIGINAL");

        let save_dest = dl_dir.join("saved-copy.txt");
        let saved = inbox
            .save_remote_owner_to_path("remote/r-edit", 0, &save_dest)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&saved.path).unwrap(), b"ORIGINAL");

        let _ = std::fs::remove_dir_all(&dl_dir);
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_file_preserves_existing_file_on_write_error() {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("askhuman-atomic-err-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("important.txt");
        std::fs::write(&dest, b"KEEP-ME").unwrap();
        // Make parent directory read-only so creating the sibling temp file fails while the
        // destination file itself remains writable (a direct `fs::write` fallback would truncate it).
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let res = write_atomic_file(&dest, b"OVERWRITE");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(res.is_err());
        assert_eq!(std::fs::read(&dest).unwrap(), b"KEEP-ME");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn preview_transfer_cancel_targets_exact_wire_gen_and_wakes_immediately() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = std::sync::Arc::new(Inbox::new(tx, 1, false));
        inbox.insert_for_test(sample_remote_show("remote/r-cancel", true, "ask"));

        let wire1 = inbox.begin_remote_preview_transfer("remote/r-cancel", 1);
        let inbox_bg = inbox.clone();
        let task = tokio::spawn(async move {
            inbox_bg
                .resolve_remote_preview_file("remote/r-cancel", 0, wire1, None)
                .await
        });

        let get_msg = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            get_msg,
            ClientMsg::DesktopV7(op) if matches!(*op, DesktopOp::PopupAssetGet { generation, .. } if generation == wire1)
        ));

        // Closing the preview panel sends UI generation 2 (> 1); cancel must retire wire1.
        inbox.cancel_remote_preview_transfer("remote/r-cancel", 2);

        let cancel_msg = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            cancel_msg,
            ClientMsg::DesktopV7(op) if matches!(*op, DesktopOp::PopupLoadCancel { generation, .. } if generation == wire1)
        ));

        let res = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("cancelled task must wake immediately without waiting 20s")
            .unwrap();
        assert!(res.is_err());
    }
}
