//! Translate the native popup form to an Origin-owned operation before crossing IPC.
use super::popup_inbox::Inbox;
use crate::ios::wire;
use crate::ipc::{ClientMsg, DesktopOp, PopupOrigin, PopupRef};
use base64::Engine as _;
use sha2::{Digest, Sha256};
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
        let view = origin
            .view
            .ok_or("waiting for the complete request from Origin")?;
        let op_id = uuid::Uuid::new_v4().to_string();
        let op = match message {
            ClientMsg::Answer {
                action,
                answers,
                directive,
                annotations,
                wake,
                ..
            } => {
                let ask = view.ask.ok_or("this request is a confirmation")?;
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
        if bytes.len() as u64 > wire::MAX_ASSET_BYTES {
            return Err("attachment too large".into());
        }
        let id = uuid::Uuid::new_v4().to_string();
        let mut events = self.upload_events.subscribe();
        let chunks = bytes.chunks(wire::ASSET_CHUNK_BYTES);
        let upload = wire::UploadBegin {
            upload_id: id.clone(),
            name: name.into(),
            mime: mime.into(),
            size: bytes.len() as u64,
            chunks: chunks.len() as u64,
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
                        let (host, ack) = events.recv().await.map_err(|e| e.to_string())?;
                        if host == request.target_host && ack.upload_id == id {
                            return Ok::<_, String>(ack);
                        }
                    }
                })
                .await
                .map_err(|_| "upload acknowledgement timed out")??;
                match ack.status.as_str() {
                    "complete" => return Ok(id.clone()),
                    "ok" => {
                        let chunk = chunks
                            .clone()
                            .nth(ack.next_index as usize)
                            .ok_or("invalid upload acknowledgement")?;
                        self.send(ClientMsg::DesktopV7(Box::new(
                            DesktopOp::PopupUploadChunk {
                                request: request.clone(),
                                upload_id: id.clone(),
                                index: ack.next_index,
                                data: base64::engine::general_purpose::STANDARD.encode(chunk),
                            },
                        )))?;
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
}
