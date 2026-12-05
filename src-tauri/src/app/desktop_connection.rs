//! Each desktop window owns its negotiated control stream and its focus subscription.
use crate::ios::wire;
use crate::ipc::{self, ClientMsg, DesktopEvent, DesktopOp, HelloStatus, ServerMsg};
use base64::Engine as _;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::Mutex, time::Duration};
use tauri::{Manager, WebviewWindow};
use tokio::sync::{
    broadcast,
    mpsc::{unbounded_channel, UnboundedSender},
};

#[derive(Clone)]
struct ConnectionEntry {
    tx: UnboundedSender<DesktopOp>,
    uploads: broadcast::Sender<(String, wire::UploadAck)>,
}

#[derive(Default)]
struct Connections(Mutex<HashMap<String, ConnectionEntry>>);

#[tauri::command]
pub async fn desktop_v7_connect(
    window: WebviewWindow,
    events: tauri::ipc::Channel<ServerMsg>,
) -> Result<(), String> {
    let stream = crate::client::connect_stream()
        .await
        .map_err(|e| e.to_string())?;
    let (r, mut w) = stream.into_split();
    let mut reader = ipc::MessageReader::new(tokio::io::BufReader::new(r));
    ipc::write_msg(
        &mut w,
        &ClientMsg::DesktopHello {
            protocol_version: ipc::PROTOCOL_VERSION,
        },
    )
    .await
    .map_err(|e| e.to_string())?;
    if !matches!(reader.read::<ServerMsg>().await,Ok(Some(ServerMsg::HelloAck(ack))) if ack.protocol_version==ipc::PROTOCOL_VERSION && ack.status==HelloStatus::Ok)
    {
        return Err("the daemon requires a different desktop protocol".into());
    }
    window.manage(Connections::default());
    let (tx, mut ops) = unbounded_channel();
    let (uploads, _) = broadcast::channel(32);
    let app = window.app_handle().clone();
    let label = window.label().to_owned();
    app.state::<Connections>().0.lock().unwrap().insert(
        label.clone(),
        ConnectionEntry {
            tx: tx.clone(),
            uploads: uploads.clone(),
        },
    );
    let destroyed = app.clone();
    let closing_label = label.clone();
    window.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Destroyed) {
            destroyed
                .state::<Connections>()
                .0
                .lock()
                .unwrap()
                .remove(&closing_label);
        }
    });
    let weak = tx.downgrade();
    drop(tx);
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::select! {
                message=reader.read::<ServerMsg>()=>match message{
                    Ok(Some(msg)) => {
                        if let ServerMsg::DesktopV7(ref ev) = msg {
                            if let DesktopEvent::UploadResult { host_id, body } = ev.as_ref() {
                                if let Ok(ack) = serde_json::from_value::<wire::UploadAck>(body.clone()) {
                                    let _ = uploads.send((host_id.clone(), ack));
                                }
                            }
                        }
                        if events.send(msg).is_err() {
                            break;
                        }
                    }
                    _=>break,
                },
                op=ops.recv()=>match op {Some(op)=>if ipc::write_msg(&mut w,&ClientMsg::DesktopV7(Box::new(op))).await.is_err(){break},None=>break}
            }
        }
        let _ = events.send(ServerMsg::DesktopV7(Box::new(
            DesktopEvent::OperationError {
                host_id: "__daemon__".into(),
                op_id: "__disconnected__".into(),
                error: "disconnected".into(),
            },
        )));
        let connections = app.state::<Connections>();
        let mut map = connections.0.lock().unwrap();
        if weak
            .upgrade()
            .is_some_and(|tx| map.get(&label).is_some_and(|e| e.tx.same_channel(&tx)))
        {
            map.remove(&label);
        }
    });
    Ok(())
}
#[tauri::command]
pub fn desktop_v7_send(window: WebviewWindow, operation: DesktopOp) -> Result<(), String> {
    if let Some(request) = operation.request() {
        if window.label() != "popup" {
            return Err("request requires its popup window".into());
        }
        let inbox = window
            .try_state::<super::popup_inbox::Inbox>()
            .ok_or("popup host unavailable")?;
        if inbox.request(&request.ui_key)?.remote_ref().as_ref() != Some(request) {
            return Err("unknown popup reference".into());
        }
        return inbox.send(ClientMsg::DesktopV7(Box::new(operation)));
    }
    let connections = window
        .try_state::<Connections>()
        .ok_or("connect the desktop window first")?;
    let tx = connections
        .0
        .lock()
        .unwrap()
        .get(window.label())
        .map(|e| e.tx.clone())
        .ok_or("window is disconnected")?;
    tx.send(operation)
        .map_err(|_| "window is disconnected".into())
}

#[tauri::command]
pub async fn desktop_v7_upload_files(
    window: WebviewWindow,
    target_host: String,
    agent_key: Option<String>,
    task_id: Option<String>,
    file_paths: Vec<String>,
    pasted_images: Vec<crate::models::ImageAttachment>,
) -> Result<Vec<String>, String> {
    if target_host.is_empty() || target_host == "local" {
        return Err("target upload requires a remote Mac host".into());
    }
    if agent_key.is_some() == task_id.is_some() {
        return Err("select one composer upload scope".into());
    }
    let entry = window
        .try_state::<Connections>()
        .ok_or("connect the desktop window first")?
        .0
        .lock()
        .unwrap()
        .get(window.label())
        .cloned()
        .ok_or("window is disconnected")?;

    let mut uploaded_ids = Vec::with_capacity(file_paths.len() + pasted_images.len());
    for raw_path in file_paths {
        let path = std::path::Path::new(&raw_path);
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("invalid attachment name")?
            .to_owned();
        let meta = tokio::fs::metadata(path).await.map_err(|e| e.to_string())?;
        if meta.len() > wire::MAX_ASSET_BYTES {
            return Err("attachment too large".into());
        }
        let bytes = tokio::fs::read(path).await.map_err(|e| e.to_string())?;
        let mime = crate::ios::views::mime_for(&name).to_owned();
        let id = upload_one(
            &entry,
            &target_host,
            agent_key.clone(),
            task_id.clone(),
            name,
            mime,
            bytes,
        )
        .await?;
        uploaded_ids.push(id);
    }
    for (idx, img) in pasted_images.into_iter().enumerate() {
        let data = img
            .data
            .split_once(',')
            .map_or(img.data.as_str(), |(_, s)| s);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| e.to_string())?;
        let name = img
            .filename
            .unwrap_or_else(|| format!("image-{}.png", idx + 1));
        let id = upload_one(
            &entry,
            &target_host,
            agent_key.clone(),
            task_id.clone(),
            name,
            img.media_type,
            bytes,
        )
        .await?;
        uploaded_ids.push(id);
    }
    Ok(uploaded_ids)
}

async fn upload_one(
    entry: &ConnectionEntry,
    target_host: &str,
    agent_key: Option<String>,
    task_id: Option<String>,
    name: String,
    mime: String,
    bytes: Vec<u8>,
) -> Result<String, String> {
    if bytes.is_empty() {
        return Err("empty attachment".into());
    }
    if bytes.len() as u64 > wire::MAX_ASSET_BYTES {
        return Err("attachment too large".into());
    }
    let id = crate::ios::crypto::new_id();
    let mut events = entry.uploads.subscribe();
    let chunks: Vec<&[u8]> = bytes.chunks(wire::ASSET_CHUNK_BYTES).collect();
    let total_chunks = chunks.len() as u64;
    let upload = wire::UploadBegin {
        upload_id: id.clone(),
        name,
        mime,
        size: bytes.len() as u64,
        chunks: total_chunks,
        sha256: format!("{:x}", Sha256::digest(&bytes)),
        scope: wire::UploadScope {
            request_id: None,
            agent_key,
            task_id,
        },
    };
    entry
        .tx
        .send(DesktopOp::TargetUploadBegin {
            target_host: target_host.to_owned(),
            upload,
        })
        .map_err(|_| "window is disconnected".to_string())?;
    let result = async {
        const UPLOAD_WINDOW_CHUNKS: u64 = 4;
        loop {
            let ack = tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    match events.recv().await {
                        Ok((host, ack)) if host == target_host && ack.upload_id == id => {
                            return Ok::<_, String>(ack);
                        }
                        Ok(_) => continue,
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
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
                    let window_end = (ack.next_index + UPLOAD_WINDOW_CHUNKS).min(total_chunks);
                    for idx in ack.next_index..window_end {
                        let chunk = chunks
                            .get(idx as usize)
                            .ok_or("invalid upload acknowledgement")?;
                        entry
                            .tx
                            .send(DesktopOp::TargetUploadChunk {
                                target_host: target_host.to_owned(),
                                upload_id: id.clone(),
                                index: idx,
                                data: base64::engine::general_purpose::STANDARD.encode(chunk),
                            })
                            .map_err(|_| "window is disconnected".to_string())?;
                    }
                }
                _ => return Err(ack.reason.unwrap_or_else(|| "upload rejected".into())),
            }
        }
    }
    .await;
    if result.is_err() {
        let _ = entry.tx.send(DesktopOp::TargetUploadCancel {
            target_host: target_host.to_owned(),
            upload_id: id,
        });
    }
    result
}
