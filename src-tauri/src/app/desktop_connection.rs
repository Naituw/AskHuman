//! Every `desktop_v7_connect` opens its own negotiated control stream with its own focus subscription.
//! A window may hold several (the Agents window and the new-task form embedded in it each open one),
//! so the frontend addresses a stream by the connection id that `desktop_v7_connect` returned, and
//! ending or losing one never touches another.
use crate::ios::wire;
use crate::ipc::{self, ClientMsg, DesktopEvent, DesktopOp, HelloStatus, ServerMsg};
use base64::Engine as _;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
    time::Duration,
};
use tauri::{Manager, WebviewWindow};
use tokio::sync::{
    broadcast,
    mpsc::{unbounded_channel, UnboundedSender},
};

#[derive(Clone)]
struct ConnectionEntry {
    /// The window that opened the stream; no other window may use or close it.
    label: String,
    tx: UnboundedSender<DesktopOp>,
    uploads: broadcast::Sender<(String, wire::UploadAck)>,
}

/// The live streams of every window, by connection id.
#[derive(Default)]
struct Registry {
    last_id: u64,
    entries: HashMap<u64, ConnectionEntry>,
    /// Windows whose destruction is already hooked to end their streams.
    watched: HashSet<String>,
}

impl Registry {
    /// Registers a stream of window `label`. Ids are never reused, so a handle that outlived its
    /// stream can never address a newer one.
    fn insert(
        &mut self,
        label: &str,
        tx: UnboundedSender<DesktopOp>,
        uploads: broadcast::Sender<(String, wire::UploadAck)>,
    ) -> u64 {
        self.last_id += 1;
        self.entries.insert(
            self.last_id,
            ConnectionEntry {
                label: label.to_owned(),
                tx,
                uploads,
            },
        );
        self.last_id
    }

    /// The stream `id`, as seen from window `label`: another window's stream does not exist.
    fn get(&self, label: &str, id: u64) -> Option<&ConnectionEntry> {
        self.entries.get(&id).filter(|entry| entry.label == label)
    }

    /// Ends the stream `id` of window `label` (dropping its sender makes its reader loop finish).
    fn remove(&mut self, label: &str, id: u64) {
        if self.get(label, id).is_some() {
            self.entries.remove(&id);
        }
    }

    /// Ends every stream of a destroyed window and forgets that it was watched.
    fn close_window(&mut self, label: &str) {
        self.entries.retain(|_, entry| entry.label != label);
        self.watched.remove(label);
    }

    /// True the first time it is asked for a window: that window's destruction needs hooking.
    fn watch(&mut self, label: &str) -> bool {
        self.watched.insert(label.to_owned())
    }
}

#[derive(Default)]
struct Connections(Mutex<Registry>);

fn connection_of(window: &WebviewWindow, id: u64) -> Result<ConnectionEntry, String> {
    window
        .try_state::<Connections>()
        .ok_or("connect the desktop window first")?
        .0
        .lock()
        .unwrap()
        .get(window.label(), id)
        .cloned()
        .ok_or_else(|| "window is disconnected".to_string())
}

/// Opens a control stream for this window and returns its connection id.
#[tauri::command]
pub async fn desktop_v7_connect(
    window: WebviewWindow,
    events: tauri::ipc::Channel<ServerMsg>,
) -> Result<u64, String> {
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
    // The registry holds the only sender: removing the entry (disconnect, window destroyed) ends the loop.
    let (id, first_of_window) = {
        let connections = app.state::<Connections>();
        let mut registry = connections.0.lock().unwrap();
        (
            registry.insert(&label, tx, uploads.clone()),
            registry.watch(&label),
        )
    };
    if first_of_window {
        let destroyed = app.clone();
        let closing_label = label.clone();
        window.on_window_event(move |event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                destroyed
                    .state::<Connections>()
                    .0
                    .lock()
                    .unwrap()
                    .close_window(&closing_label);
            }
        });
    }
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
        app.state::<Connections>()
            .0
            .lock()
            .unwrap()
            .remove(&label, id);
    });
    Ok(id)
}

/// Ends the stream `connection` of this window; ending one that is already gone is not an error.
#[tauri::command]
pub fn desktop_v7_disconnect(window: WebviewWindow, connection: u64) -> Result<(), String> {
    if let Some(connections) = window.try_state::<Connections>() {
        connections
            .0
            .lock()
            .unwrap()
            .remove(window.label(), connection);
    }
    Ok(())
}

#[tauri::command]
pub fn desktop_v7_send(
    window: WebviewWindow,
    connection: u64,
    operation: DesktopOp,
) -> Result<(), String> {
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
    connection_of(&window, connection)?
        .tx
        .send(operation)
        .map_err(|_| "window is disconnected".into())
}

#[tauri::command]
pub async fn desktop_v7_upload_files(
    window: WebviewWindow,
    connection: u64,
    target_host: String,
    agent_key: Option<String>,
    task_id: Option<String>,
    file_paths: Vec<String>,
    pasted_images: Vec<crate::models::ImageAttachment>,
) -> Result<Vec<String>, String> {
    if target_host.is_empty() || target_host == "local" {
        return Err("target upload requires a remote device".into());
    }
    if agent_key.is_some() == task_id.is_some() {
        return Err("select one composer upload scope".into());
    }
    let entry = connection_of(&window, connection)?;
    let batch = prepare_upload_batch(file_paths, pasted_images).await?;
    upload_batch(&entry, &target_host, agent_key, task_id, batch).await
}

#[derive(Debug)]
struct PreparedUpload {
    name: String,
    mime: String,
    bytes: Vec<u8>,
}

async fn prepare_upload_batch(
    file_paths: Vec<String>,
    pasted_images: Vec<crate::models::ImageAttachment>,
) -> Result<Vec<PreparedUpload>, String> {
    if file_paths.len().saturating_add(pasted_images.len()) > wire::MAX_REPLY_ATTACHMENTS {
        return Err("tooMany".into());
    }
    let mut batch = Vec::with_capacity(file_paths.len() + pasted_images.len());
    for raw_path in file_paths {
        let path = std::path::Path::new(&raw_path);
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("invalid attachment name")?
            .to_owned();
        let meta = tokio::fs::metadata(path).await.map_err(|e| e.to_string())?;
        if meta.len() == 0 {
            return Err("empty attachment".into());
        }
        if meta.len() > wire::MAX_ASSET_BYTES {
            return Err("attachment too large".into());
        }
        let bytes = tokio::fs::read(path).await.map_err(|e| e.to_string())?;
        if bytes.is_empty() {
            return Err("empty attachment".into());
        }
        if bytes.len() as u64 > wire::MAX_ASSET_BYTES {
            return Err("attachment too large".into());
        }
        let mime = crate::ios::views::mime_for(&name).to_owned();
        batch.push(PreparedUpload { name, mime, bytes });
    }
    for (idx, img) in pasted_images.into_iter().enumerate() {
        let data = img
            .data
            .split_once(',')
            .map_or(img.data.as_str(), |(_, s)| s);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| e.to_string())?;
        if bytes.is_empty() {
            return Err("empty attachment".into());
        }
        if bytes.len() as u64 > wire::MAX_ASSET_BYTES {
            return Err("attachment too large".into());
        }
        let name = img
            .filename
            .unwrap_or_else(|| format!("image-{}.png", idx + 1));
        batch.push(PreparedUpload {
            name,
            mime: img.media_type,
            bytes,
        });
    }
    Ok(batch)
}

async fn upload_batch(
    entry: &ConnectionEntry,
    target_host: &str,
    agent_key: Option<String>,
    task_id: Option<String>,
    batch: Vec<PreparedUpload>,
) -> Result<Vec<String>, String> {
    let mut uploaded_ids = Vec::with_capacity(batch.len());
    for item in batch {
        match upload_one(
            entry,
            target_host,
            agent_key.clone(),
            task_id.clone(),
            item.name,
            item.mime,
            item.bytes,
        )
        .await
        {
            Ok(id) => uploaded_ids.push(id),
            Err(error) => {
                // Cancel earlier completed uploads in this batch so abandoned retries do not leak
                // the peer's staged-upload quota.
                for id in uploaded_ids {
                    let _ = entry.tx.send(DesktopOp::TargetUploadCancel {
                        target_host: target_host.to_owned(),
                        upload_id: id,
                    });
                }
                return Err(error);
            }
        }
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
                    let window_end =
                        (ack.next_index + wire::UPLOAD_ACK_EVERY_CHUNKS).min(total_chunks);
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

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::{error::TryRecvError, UnboundedReceiver};

    /// Opens a stream of window `label`; the receiver is what the stream's reader loop would drain.
    fn open(registry: &mut Registry, label: &str) -> (u64, UnboundedReceiver<DesktopOp>) {
        let (tx, rx) = unbounded_channel();
        let (uploads, _) = broadcast::channel(1);
        (registry.insert(label, tx, uploads), rx)
    }

    fn op() -> DesktopOp {
        DesktopOp::TargetUploadCancel {
            target_host: "host".into(),
            upload_id: "upload".into(),
        }
    }

    /// Sends one operation on stream `id` as `desktop_v7_send` does.
    fn send(registry: &Registry, label: &str, id: u64) -> bool {
        registry
            .get(label, id)
            .is_some_and(|entry| entry.tx.send(op()).is_ok())
    }

    fn idle(rx: &mut UnboundedReceiver<DesktopOp>) -> bool {
        matches!(rx.try_recv(), Err(TryRecvError::Empty))
    }

    fn ended(rx: &mut UnboundedReceiver<DesktopOp>) -> bool {
        matches!(rx.try_recv(), Err(TryRecvError::Disconnected))
    }

    /// The Agents window and the new-task form embedded in it each open a stream. Opening the
    /// second one used to end the first (the registry kept one stream per window), whose loss
    /// reconnected the first and ended the second in turn, so the form never saw its task results.
    #[test]
    fn a_window_holds_several_streams_and_each_operation_reaches_its_own() {
        let mut registry = Registry::default();
        let (agents, mut agents_rx) = open(&mut registry, "agents");
        let (form, mut form_rx) = open(&mut registry, "agents");
        assert_ne!(agents, form);

        assert!(send(&registry, "agents", agents));
        assert!(agents_rx.try_recv().is_ok());
        assert!(idle(&mut agents_rx));
        assert!(idle(&mut form_rx));

        assert!(send(&registry, "agents", form));
        assert!(form_rx.try_recv().is_ok());
        assert!(idle(&mut form_rx));
        assert!(idle(&mut agents_rx));
    }

    #[test]
    fn ending_one_stream_leaves_the_others_of_its_window_open() {
        let mut registry = Registry::default();
        let (agents, mut agents_rx) = open(&mut registry, "agents");
        let (form, mut form_rx) = open(&mut registry, "agents");
        assert!(idle(&mut agents_rx));
        assert!(idle(&mut form_rx));

        registry.remove("agents", agents);
        assert!(ended(&mut agents_rx));
        assert!(!send(&registry, "agents", agents));
        assert!(idle(&mut form_rx));
        assert!(send(&registry, "agents", form));
        assert!(form_rx.try_recv().is_ok());
    }

    #[test]
    fn a_stream_belongs_to_the_window_that_opened_it() {
        let mut registry = Registry::default();
        let (id, mut rx) = open(&mut registry, "agents");

        assert!(registry.get("interject", id).is_none());
        assert!(!send(&registry, "interject", id));
        registry.remove("interject", id);
        assert!(idle(&mut rx));
        assert!(send(&registry, "agents", id));
    }

    /// A handle that outlived its stream must never address a stream opened later.
    #[test]
    fn a_connection_id_is_never_reused() {
        let mut registry = Registry::default();
        let (old, _old_rx) = open(&mut registry, "agents");
        registry.remove("agents", old);
        let (new, mut new_rx) = open(&mut registry, "agents");

        assert_ne!(old, new);
        assert!(!send(&registry, "agents", old));
        assert!(idle(&mut new_rx));
    }

    #[test]
    fn a_destroyed_window_ends_all_of_its_streams_and_only_those() {
        let mut registry = Registry::default();
        assert!(registry.watch("agents"));
        assert!(registry.watch("interject"));
        let (_, mut agents_rx) = open(&mut registry, "agents");
        let (_, mut form_rx) = open(&mut registry, "agents");
        let (kept, mut kept_rx) = open(&mut registry, "interject");
        assert!(idle(&mut agents_rx));
        assert!(idle(&mut form_rx));

        registry.close_window("agents");

        assert!(ended(&mut agents_rx));
        assert!(ended(&mut form_rx));
        assert!(idle(&mut kept_rx));
        assert!(send(&registry, "interject", kept));
        // A window that is created again under the same label needs its destruction hooked again.
        assert!(registry.watch("agents"));
        assert!(!registry.watch("interject"));
    }

    #[test]
    fn a_window_is_hooked_once_however_many_streams_it_opens() {
        let mut registry = Registry::default();
        assert!(registry.watch("agents"));
        assert!(!registry.watch("agents"));
    }

    #[tokio::test]
    async fn upload_batch_cancels_earlier_uploads_when_a_later_file_fails() {
        let (tx, mut rx) = unbounded_channel();
        let (uploads, _) = broadcast::channel(8);
        let entry = ConnectionEntry {
            label: "agents".into(),
            tx,
            uploads: uploads.clone(),
        };
        let peer = tokio::spawn(async move {
            let mut began = Vec::new();
            let mut cancelled = Vec::new();
            while let Some(op) = rx.recv().await {
                match op {
                    DesktopOp::TargetUploadBegin {
                        target_host,
                        upload,
                    } => {
                        let index = began.len();
                        began.push(upload.upload_id.clone());
                        let ack = if index == 0 {
                            wire::UploadAck {
                                upload_id: upload.upload_id,
                                next_index: 1,
                                status: "complete".into(),
                                reason: None,
                            }
                        } else {
                            wire::UploadAck {
                                upload_id: upload.upload_id,
                                next_index: 0,
                                status: "error".into(),
                                reason: Some("busy".into()),
                            }
                        };
                        let _ = uploads.send((target_host, ack));
                    }
                    DesktopOp::TargetUploadCancel { upload_id, .. } => {
                        cancelled.push(upload_id);
                        if cancelled.len() >= 2 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            (began, cancelled)
        });

        let batch = vec![
            PreparedUpload {
                name: "one.txt".into(),
                mime: "text/plain".into(),
                bytes: b"first".to_vec(),
            },
            PreparedUpload {
                name: "two.txt".into(),
                mime: "text/plain".into(),
                bytes: b"second".to_vec(),
            },
        ];
        let err = upload_batch(&entry, "remote-mac", None, Some("task-1".into()), batch)
            .await
            .unwrap_err();
        assert_eq!(err, "busy");
        drop(entry);
        let (began, cancelled) = peer.await.unwrap();
        assert_eq!(began.len(), 2);
        assert!(cancelled.contains(&began[0]));
        assert!(cancelled.contains(&began[1]));
    }

    #[tokio::test]
    async fn prepare_upload_batch_rejects_over_wire_limit_before_reading_files() {
        let paths: Vec<String> = (0..=wire::MAX_REPLY_ATTACHMENTS)
            .map(|i| format!("/nonexistent/file-{i}.bin"))
            .collect();
        let err = prepare_upload_batch(paths, Vec::new()).await.unwrap_err();
        assert_eq!(err, "tooMany");
    }

    #[test]
    fn replacing_a_disposed_form_preserves_its_parent_until_window_close() {
        let mut registry = Registry::default();
        let (agents, mut parent) = open(&mut registry, "agents");
        let (v1, mut old) = open(&mut registry, "agents");
        let (_, mut other) = open(&mut registry, "settings");
        registry.remove("agents", v1);
        let (v2, mut retry) = open(&mut registry, "agents");
        assert_ne!(v1, v2);
        assert!(ended(&mut old));
        assert!(!send(&registry, "agents", v1));
        assert!(send(&registry, "agents", agents));
        parent.try_recv().unwrap();
        assert!(idle(&mut retry));
        assert!(send(&registry, "agents", v2));
        retry.try_recv().unwrap();
        assert!(idle(&mut parent));
        registry.close_window("agents");
        assert!(ended(&mut parent));
        assert!(ended(&mut retry));
        assert!(idle(&mut other));
    }

    #[tokio::test(start_paused = true)]
    async fn upload_ignores_foreign_acks_and_cancels_on_lost_ack_stream() {
        for disconnect in [false, true] {
            let mut registry = Registry::default();
            let (tx, mut rx) = unbounded_channel();
            let (uploads, _) = broadcast::channel(8);
            let stream = registry.insert("agents", tx, uploads.clone());
            let entry = registry.get("agents", stream).unwrap().clone();
            let file = PreparedUpload {
                name: "sample.txt".into(),
                mime: "text/plain".into(),
                bytes: vec![42],
            };
            let peer = async {
                let Some(DesktopOp::TargetUploadBegin { upload, .. }) = rx.recv().await else {
                    panic!("expected upload");
                };
                let id = upload.upload_id;
                let ack = |host: &str, key: &str, status: &str| {
                    uploads
                        .send((
                            host.into(),
                            wire::UploadAck {
                                upload_id: key.into(),
                                next_index: 0,
                                status: status.into(),
                                reason: None,
                            },
                        ))
                        .unwrap();
                };
                ack("mac", "obsolete", "error");
                ack("mac", &id, "ok");
                assert!(
                    matches!(rx.recv().await, Some(DesktopOp::TargetUploadChunk { upload_id, .. }) if upload_id == id)
                );
                ack("other", &id, "error");
                if disconnect {
                    registry.remove("agents", stream);
                } else {
                    ack("mac", &id, "complete");
                }
                id
            };
            let (result, id) =
                tokio::join!(upload_batch(&entry, "mac", None, None, vec![file]), peer);
            if disconnect {
                // The in-flight entry holds its own sender, so silence expires on the paused clock.
                assert_eq!(result.unwrap_err(), "upload acknowledgement timed out");
                assert!(
                    matches!(rx.try_recv(), Ok(DesktopOp::TargetUploadCancel { target_host, upload_id }) if target_host == "mac" && upload_id == id)
                );
            } else {
                assert_eq!(result.unwrap(), vec![id]);
            }
            assert!(idle(&mut rx));
        }
    }
}
