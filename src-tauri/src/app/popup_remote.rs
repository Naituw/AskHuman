//! Translate the native popup form to an Origin-owned operation before crossing IPC.
use super::popup_inbox::Inbox;
use crate::ios::wire;
use crate::ipc::{ClientMsg, DesktopEvent, DesktopOp, PopupOrigin, PopupRef};
use crate::models::FileAttachment;
use base64::Engine as _;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;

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
                let mapped_attachment_annotations =
                    map_remote_attachment_annotations(&view, &items, attachment_annotations);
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
        // Revoke both caches before the terminal event. Both writers use the same request subtree.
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
        let req_dir = self.remote_request_dir(id);
        tauri::async_runtime::spawn_blocking(move || {
            let _ = std::fs::remove_dir_all(req_dir);
        })
    }

    pub(super) fn clear_all_remote_assets(&self) {
        self.remote_assets.lock().unwrap().clear();
        self.remote_history_assets.lock().unwrap().clear();
        self.remote_history_asset_meta.lock().unwrap().clear();
        self.remote_history_inline_assets.lock().unwrap().clear();
        let _ = std::fs::remove_dir_all(&self.remote_asset_root);
    }

    fn remote_request_dir(&self, id: &str) -> PathBuf {
        let hash = format!("{:x}", Sha256::digest(id.as_bytes()));
        self.remote_asset_root.join(&hash[..24])
    }

    pub fn cancel_remote_read(&self, id: &str, generation: u64) {
        if let Ok(show) = self.request(id) {
            if let Some(request) = show.remote_ref() {
                let _ = self.send(ClientMsg::DesktopV7(Box::new(DesktopOp::PopupLoadCancel {
                    request,
                    generation,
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
        let asset = origin_asset_at(&origin, index)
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
        let show = self.request(id)?;
        let request = show
            .remote_ref()
            .ok_or_else(|| "not a remote popup".to_string())?;
        let Some(PopupOrigin::Remote(origin)) = show.origin else {
            unreachable!()
        };
        let asset = origin_asset_at(&origin, index)
            .cloned()
            .ok_or_else(|| "invalid attachment index".to_string())?;
        if asset.gone {
            return Err("remote attachment is no longer available".into());
        }
        if asset.too_large {
            return Err("remote attachment exceeds transfer limit".into());
        }
        let cache_key = (id.to_owned(), index, variant.clone());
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
        let mut events = self.asset_events.subscribe();
        self.send(ClientMsg::DesktopV7(Box::new(DesktopOp::PopupAssetGet {
            request: request.clone(),
            index,
            generation,
            variant: variant.clone(),
        })))?;
        let event = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                match events.recv().await {
                    Ok(DesktopEvent::PopupAssetResult {
                        request: ev_req,
                        index: ev_index,
                        generation: ev_gen,
                        variant: ev_variant,
                        data,
                        error,
                    }) if ev_req == request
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
            name: asset.name,
            size: bytes.len() as u64,
            is_image: asset.is_image,
        })
    }

    pub fn remote_thumbnail(&self, id: &str, index: usize) -> Result<Option<String>, String> {
        let show = self.request(id)?;
        let Some(PopupOrigin::Remote(origin)) = show.origin else {
            return Err("not a remote popup".into());
        };
        let asset = origin_asset_at(&origin, index)
            .ok_or_else(|| "invalid attachment index".to_string())?;
        if let Some(url) = asset.thumb.as_deref().and_then(wire_thumb_data_url) {
            return Ok(Some(url));
        }
        if let Some(cached) = self
            .remote_assets
            .lock()
            .unwrap()
            .get(&(id.to_owned(), index, None))
            .cloned()
        {
            if cached.is_file() {
                return Ok(crate::attachment_preview::thumbnail(
                    &cached.to_string_lossy(),
                ));
            }
        }
        Ok(None)
    }

    /// Resolve a clicked Markdown local link on a remote Mac-to-Mac popup against the
    /// origin Mac's `inline_assets` sidecar without ever probing the receiver's local disk.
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
        let _ = self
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
        let path = self
            .remote_history_assets
            .lock()
            .unwrap()
            .get(&(id.to_owned(), asset_id.to_owned()))
            .cloned()
            .filter(|path| path.is_file())
            .ok_or_else(|| "remote history attachment has not been downloaded yet".to_string())?;
        Ok(FileAttachment {
            path: path.to_string_lossy().into_owned(),
            name: asset.name,
            size: asset.size,
            is_image: asset.is_image,
        })
    }

    pub async fn resolve_remote_history_preview_file(
        &self,
        id: &str,
        asset_id: &str,
        generation: u64,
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
                match events.recv().await {
                    Ok(DesktopEvent::PopupSessionHistoryAssetResult {
                        request: ev_req,
                        asset_id: ev_asset,
                        generation: ev_gen,
                        data,
                        error,
                        ..
                    }) if ev_req == request && ev_asset == asset_id && ev_gen == generation => {
                        return Ok::<_, String>((data, error));
                    }
                    Ok(_) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => return Err("remote history attachment channel closed".into()),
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
            name: asset.name,
            size: bytes.len() as u64,
            is_image: asset.is_image,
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

fn sanitized_preview_filename(raw_name: &str, index: usize) -> String {
    let base = Path::new(raw_name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let ext = Path::new(base)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            e.chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .take(16)
                .collect::<String>()
        })
        .filter(|e| !e.is_empty());
    let stem = Path::new(base)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(|s| {
            s.chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                        c
                    } else {
                        '_'
                    }
                })
                .take(48)
                .collect::<String>()
        })
        .filter(|s| !s.is_empty() && !s.chars().all(|c| c == '_'))
        .unwrap_or_else(|| format!("attachment-{index}"));
    match ext {
        Some(ext) => format!("{stem}.{ext}"),
        None => stem,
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

fn origin_asset_at(origin: &crate::ipc::RemoteOrigin, index: usize) -> Option<&wire::AssetRef> {
    origin
        .attachments
        .get(index)
        .or_else(|| origin.view.as_ref().and_then(|v| v.remote_asset_at(index)))
}

/// Maps local popup attachment/reply-image targets onto wire `assetId` / `uploadId` identifiers
/// when forwarding a remote console answer to the origin Mac for local baking.
fn map_remote_attachment_annotations(
    view: &wire::RequestView,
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
                let resolved_asset = asset_id.or_else(|| {
                    index
                        .and_then(|i| view.remote_asset_at(i))
                        .map(|f| f.asset_id.clone())
                });
                let resolved_name = name.or_else(|| {
                    index
                        .and_then(|i| view.remote_asset_at(i))
                        .map(|f| f.name.clone())
                });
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
    fn sanitized_preview_filename_strips_traversal_and_preserves_extension() {
        assert_eq!(sanitized_preview_filename("../../etc/passwd", 0), "passwd");
        assert_eq!(
            sanitized_preview_filename("/Users/alice/my report (1).pdf", 2),
            "my_report__1_.pdf"
        );
        assert_eq!(sanitized_preview_filename("...", 3), "attachment-3");
        assert_eq!(
            sanitized_preview_filename("中文图.PNG", 1),
            "attachment-1.PNG"
        );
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

    #[test]
    fn remote_thumbnail_converts_base64url_wire_thumb_to_standard_data_url() {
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
}
