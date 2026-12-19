//! A popup keeps its UI and immutable submissions while the daemon changes underneath it.
use crate::daemon::recovery::{ClientOperation, Event, VERSION};
use crate::ipc::{self, transport, ClientMsg, ServerMsg};
use std::collections::{HashMap, HashSet};
use std::pin::Pin;
use std::time::Duration;
use tokio::io::{AsyncBufRead, BufReader};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

type Reader = BufReader<transport::OwnedReadHalf>;
type Writer = transport::OwnedWriteHalf;

pub(super) enum Kind {
    Host {
        token: String,
        persistent: bool,
        accepts_popup_rows: bool,
    },
    Independent {
        token: Option<String>,
        request_id: Option<String>,
    },
}

impl Kind {
    fn accepts_rows(&self) -> bool {
        matches!(
            self,
            Self::Host {
                accepts_popup_rows: true,
                ..
            }
        )
    }
}

pub(super) fn operation(operation: ClientOperation) -> ClientMsg {
    ClientMsg::Recover {
        version: VERSION,
        operation: serde_json::to_value(operation).expect("popup recovery operation serializes"),
    }
}

pub(super) async fn host_hello(
    token: &str,
    known_ids: Vec<String>,
    persistent: bool,
) -> (ClientMsg, bool) {
    let supported = crate::client::recovery::available().await;
    let hello = if supported {
        operation(ClientOperation::PopupHostV7 {
            desktop_protocol: ipc::PROTOCOL_VERSION,
            effective_persistent: Some(persistent),
            known_refs: vec![],
            pending_ids: vec![],
            token: token.into(),
            pid: std::process::id(),
            known_ids,
            reload_handoff: true,
        })
    } else {
        ClientMsg::PopupHostHelloV7 {
            effective_persistent: Some(persistent),
            token: token.into(),
        }
    };
    (hello, supported)
}

pub(super) async fn independent_hello(token: &str) -> (ClientMsg, bool) {
    let supported = crate::client::recovery::available().await;
    let hello = if supported {
        operation(ClientOperation::Popup {
            token: token.into(),
            pid: std::process::id(),
            request_id: None,
        })
    } else {
        ClientMsg::GuiHello {
            token: token.into(),
        }
    };
    (hello, supported)
}

fn pending_id(message: &ClientMsg) -> Option<String> {
    let ClientMsg::DesktopV7(op) = message else {
        return None;
    };
    op.submission_id().map(str::to_owned)
}
fn id_of(message: &ClientMsg) -> Option<&str> {
    match message {
        ClientMsg::DesktopV7(op) => op.request().map(|r| r.ui_key.as_str()),
        ClientMsg::Answer { request_id, .. }
        | ClientMsg::ConfirmAnswer { request_id, .. }
        | ClientMsg::PopupReady { request_id, .. }
        | ClientMsg::ConfirmReady { request_id } => Some(request_id),
        _ => None,
    }
}

fn handle_outgoing_state(
    message: &ClientMsg,
    known: &mut HashSet<String>,
    refs: &mut HashMap<String, ipc::PopupRef>,
    pending: &mut HashMap<String, ClientMsg>,
    ready: &mut HashMap<String, Vec<ClientMsg>>,
) {
    if let Some(id) = id_of(message).map(str::to_owned) {
        match message {
            ClientMsg::DesktopV7(op)
                if matches!(op.as_ref(), ipc::DesktopOp::PopupClosed { .. }) =>
            {
                known.remove(&id);
                refs.remove(&id);
                ready.remove(&id);
                pending.remove(&id);
            }
            ClientMsg::DesktopV7(_) if pending_id(message).is_some() => {
                pending.insert(id, message.clone());
            }
            ClientMsg::Answer { .. } | ClientMsg::ConfirmAnswer { .. } => {
                pending.insert(id, message.clone());
            }
            ClientMsg::PopupReady { .. } | ClientMsg::ConfirmReady { .. } => {
                let list = ready.entry(id).or_default();
                let discriminant = std::mem::discriminant(message);
                list.retain(|previous| std::mem::discriminant(previous) != discriminant);
                list.push(message.clone());
            }
            _ => {}
        }
    }
}

/// Apply a DesktopV7 event to bridge tracking state. Returns `true` when the event should be
/// swallowed (transient retry) rather than forwarded to the popup inbox.
fn handle_desktop_v7_event(
    event: &ipc::DesktopEvent,
    known: &mut HashSet<String>,
    refs: &mut HashMap<String, ipc::PopupRef>,
    pending: &mut HashMap<String, ClientMsg>,
    ready: &mut HashMap<String, Vec<ClientMsg>>,
) -> bool {
    match event {
        ipc::DesktopEvent::Cancel { request, .. } => {
            refs.remove(&request.ui_key);
            pending.remove(&request.ui_key);
            ready.remove(&request.ui_key);
            known.remove(&request.ui_key);
            false
        }
        ipc::DesktopEvent::PopupSubmissionAck {
            request,
            client_msg_id,
            status,
            ..
        } if pending.get(&request.ui_key).and_then(pending_id).as_ref() == Some(client_msg_id) => {
            if status == "retry" {
                return true;
            }
            pending.remove(&request.ui_key);
            if matches!(
                status.as_str(),
                "accepted" | "lost" | "expired" | "unresolved"
            ) {
                refs.remove(&request.ui_key);
                ready.remove(&request.ui_key);
                known.remove(&request.ui_key);
            }
            false
        }
        _ => false,
    }
}

pub(super) fn bridge(
    reader: Reader,
    writer: Writer,
    mut kind: Kind,
    supported: bool,
) -> (
    UnboundedSender<ClientMsg>,
    Pin<Box<dyn AsyncBufRead + Send>>,
) {
    let (tx, mut messages) = unbounded_channel::<ClientMsg>();
    let (output, mut input) = tokio::io::duplex(128 * 1024);
    tauri::async_runtime::spawn(async move {
        let mut reader = ipc::MessageReader::new(reader);
        let mut writer = writer;
        let mut known = HashSet::<String>::new();
        if let Kind::Independent {
            request_id: Some(id),
            ..
        } = &kind
        {
            known.insert(id.clone());
        }
        let mut refs = HashMap::<String, ipc::PopupRef>::new();
        let mut pending = HashMap::<String, ClientMsg>::new();
        let mut ready = HashMap::<String, Vec<ClientMsg>>::new();
        let mut folded_rows = None;
        let mut updating = false;
        let mut reloading = false;
        let mut retry = tokio::time::interval(Duration::from_secs(1));
        retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let incoming = tokio::select! {
                _ = retry.tick(), if supported && !pending.is_empty() => {
                    let mut disconnected = false;
                    for message in pending.values() { if ipc::write_msg(&mut writer, message).await.is_err() { disconnected = true; break; } }
                    if !disconnected { continue; }
                    continue;
                }
                message = reader.read::<ServerMsg>() => message,
                outgoing = messages.recv() => {
                    let Some(message) = outgoing else { return; };
                    if let ClientMsg::PopupRows { effective_persistent, .. } = &message {
                        if let (Kind::Host { persistent, .. }, Some(next)) = (&mut kind, effective_persistent) {
                            *persistent = *next;
                        }
                        folded_rows = Some(message.clone());
                        if !kind.accepts_rows() {
                            continue;
                        }
                    }
                    handle_outgoing_state(&message, &mut known, &mut refs, &mut pending, &mut ready);
                    if ipc::write_msg(&mut writer, &message).await.is_ok() { continue; }
                    continue;
                }
            };
            let message = match incoming {
                Ok(Some(message)) => message,
                Ok(None) | Err(_) => {
                    if !supported || !updating || reloading || known.is_empty() {
                        return;
                    }
                    let mut delay = Duration::from_millis(100);
                    loop {
                        crate::client::recovery::start_if_missing().await;
                        if crate::client::recovery::available().await {
                            if let Ok(stream) = crate::client::connect_stream().await {
                                let (read, mut write) = stream.into_split();
                                let hello = match &kind {
                                    Kind::Host {
                                        token, persistent, ..
                                    } => operation(ClientOperation::PopupHostV7 {
                                        desktop_protocol: ipc::PROTOCOL_VERSION,
                                        effective_persistent: Some(*persistent),
                                        known_refs: refs.values().cloned().collect(),
                                        pending_ids: pending
                                            .values()
                                            .filter_map(pending_id)
                                            .collect(),
                                        token: token.clone(),
                                        pid: std::process::id(),
                                        known_ids: known.iter().cloned().collect(),
                                        reload_handoff: true,
                                    }),
                                    Kind::Independent {
                                        token: Some(token),
                                        request_id,
                                    } => operation(ClientOperation::Popup {
                                        token: token.clone(),
                                        pid: std::process::id(),
                                        request_id: request_id.clone(),
                                    }),
                                    Kind::Independent { token: None, .. } => return,
                                };
                                if ipc::write_msg(&mut write, &hello).await.is_ok() {
                                    reader = ipc::MessageReader::new(BufReader::new(read));
                                    if let Kind::Host {
                                        accepts_popup_rows, ..
                                    } = &mut kind
                                    {
                                        let Ok(Some(ServerMsg::PopupHostAccepted {
                                            protocol_version: ipc::PROTOCOL_VERSION,
                                            accepts_popup_rows: supported_rows,
                                            ..
                                        })) = reader.read::<ServerMsg>().await
                                        else {
                                            tokio::time::sleep(delay).await;
                                            continue;
                                        };
                                        *accepts_popup_rows = supported_rows;
                                        if let Some(rows) =
                                            folded_rows.as_ref().filter(|_| supported_rows)
                                        {
                                            let _ = ipc::write_msg(&mut write, rows).await;
                                        }
                                        let updated = ServerMsg::Recovery {
                                            version: VERSION,
                                            event: serde_json::to_value(Event::Updated).unwrap(),
                                        };
                                        if ipc::write_msg(&mut input, &updated).await.is_err() {
                                            return;
                                        }
                                        updating = false;
                                    }
                                    writer = write;
                                    for list in ready.values() {
                                        for message in list {
                                            let _ = ipc::write_msg(&mut writer, message).await;
                                        }
                                    }
                                    for message in pending.values() {
                                        let _ = ipc::write_msg(&mut writer, message).await;
                                    }
                                    break;
                                }
                            }
                        }
                        tokio::time::sleep(delay).await;
                        delay = delay.saturating_mul(2).min(Duration::from_secs(3));
                    }
                    continue;
                }
            };
            let mut finished = false;
            match &message {
                ServerMsg::Recovery {
                    version: VERSION,
                    event,
                } => match serde_json::from_value::<Event>(event.clone()) {
                    Ok(Event::Updating) => updating = true,
                    Ok(Event::Updated) => updating = false,
                    Ok(Event::HostReload { .. }) => reloading = true,
                    Ok(Event::HostReloadResult { .. }) => reloading = false,
                    Ok(Event::PopupLease { token }) => {
                        if let Kind::Independent { token: current, .. } = &mut kind {
                            *current = Some(token);
                        }
                        continue;
                    }
                    _ => {}
                },
                ServerMsg::Show(show) => {
                    if let Some(ipc::PopupOrigin::Remote(origin)) = &show.origin {
                        refs.insert(
                            show.request_id.clone(),
                            ipc::PopupRef {
                                ui_key: show.request_id.clone(),
                                target_host: origin.host_id.clone(),
                                origin_request_id: origin.origin_request_id.clone(),
                            },
                        );
                    }
                    if let Kind::Independent { request_id, .. } = &mut kind {
                        *request_id = Some(show.request_id.clone());
                    }
                    let existed = !known.insert(show.request_id.clone());
                    if updating {
                        let updated = ServerMsg::Recovery {
                            version: VERSION,
                            event: serde_json::to_value(Event::Updated).unwrap(),
                        };
                        if ipc::write_msg(&mut input, &updated).await.is_err() {
                            return;
                        }
                        updating = false;
                    }
                    if existed && !refs.contains_key(&show.request_id) {
                        continue;
                    }
                }
                ServerMsg::PopupHostAccepted { .. } => {
                    if updating {
                        let updated = ServerMsg::Recovery {
                            version: VERSION,
                            event: serde_json::to_value(Event::Updated).unwrap(),
                        };
                        if ipc::write_msg(&mut input, &updated).await.is_err() {
                            return;
                        }
                        updating = false;
                    }
                    continue;
                }
                ServerMsg::PopupSubmissionAck {
                    request_id, error, ..
                } => {
                    if !refs.contains_key(request_id) || error.is_none() {
                        pending.remove(request_id);
                    }
                    if error.is_none() {
                        known.remove(request_id);
                        ready.remove(request_id);
                    }
                }
                ServerMsg::DesktopV7(event) => {
                    if handle_desktop_v7_event(
                        event.as_ref(),
                        &mut known,
                        &mut refs,
                        &mut pending,
                        &mut ready,
                    ) {
                        continue;
                    }
                }
                ServerMsg::Cancel { request_id, .. } => {
                    known.remove(request_id);
                    pending.remove(request_id);
                    ready.remove(request_id);
                    finished = matches!(kind, Kind::Independent { .. });
                }
                ServerMsg::PopupHostShutdown
                | ServerMsg::PopupHostIdleAck {
                    keep_warm: false, ..
                } => finished = true,
                _ => {}
            }
            if ipc::write_msg(&mut input, &message).await.is_err() || finished {
                return;
            }
        }
    });
    (tx, Box::pin(BufReader::new(output)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popup_rows_require_an_explicit_offer_even_on_protocol_seven() {
        for offer in [None, Some(false), Some(true)] {
            let mut frame = serde_json::json!({
                "type": "popupHostAccepted", "protocol_version": 7, "generation": 1, "recovered": false
            });
            if let Some(value) = offer {
                frame["accepts_popup_rows"] = value.into();
            }
            let ServerMsg::PopupHostAccepted {
                accepts_popup_rows, ..
            } = serde_json::from_value(frame).unwrap()
            else {
                panic!()
            };
            let host = Kind::Host {
                token: "test".into(),
                persistent: true,
                accepts_popup_rows,
            };
            assert_eq!(host.accepts_rows(), offer == Some(true));
        }
    }

    #[test]
    fn desktop_v7_handler_swallows_retry_forwards_timeout_and_clears_on_closed() {
        let req = ipc::PopupRef {
            ui_key: "remote/u1".into(),
            target_host: "mac-a".into(),
            origin_request_id: "orig-1".into(),
        };
        let mut known = HashSet::from([req.ui_key.clone()]);
        let mut refs = HashMap::from([(req.ui_key.clone(), req.clone())]);
        let mut pending = HashMap::new();
        let mut ready = HashMap::new();

        let submit = ClientMsg::DesktopV7(Box::new(ipc::DesktopOp::PopupAnswer {
            request: req.clone(),
            submission: serde_json::from_value(serde_json::json!({
                "clientMsgId": "op-1",
                "requestId": "orig-1",
                "action": "send",
                "answers": []
            }))
            .unwrap(),
        }));
        handle_outgoing_state(&submit, &mut known, &mut refs, &mut pending, &mut ready);
        assert!(pending.contains_key(&req.ui_key));

        let retry_ack = ipc::DesktopEvent::PopupSubmissionAck {
            request: req.clone(),
            client_msg_id: "op-1".into(),
            status: "retry".into(),
            this_desktop_won: false,
            winner: None,
            error: Some("waiting for Origin reconciliation".into()),
        };
        assert!(handle_desktop_v7_event(
            &retry_ack,
            &mut known,
            &mut refs,
            &mut pending,
            &mut ready
        ));
        assert!(pending.contains_key(&req.ui_key));

        let timeout_ack = ipc::DesktopEvent::PopupSubmissionAck {
            request: req.clone(),
            client_msg_id: "op-1".into(),
            status: "timeout".into(),
            this_desktop_won: false,
            winner: None,
            error: Some("timeout".into()),
        };
        assert!(!handle_desktop_v7_event(
            &timeout_ack,
            &mut known,
            &mut refs,
            &mut pending,
            &mut ready
        ));
        assert!(!pending.contains_key(&req.ui_key));
        assert!(known.contains(&req.ui_key));
        assert!(refs.contains_key(&req.ui_key));

        // Local dismissal clears all tracking including any pending submission.
        handle_outgoing_state(&submit, &mut known, &mut refs, &mut pending, &mut ready);
        let close = ClientMsg::DesktopV7(Box::new(ipc::DesktopOp::PopupClosed {
            request: req.clone(),
        }));
        handle_outgoing_state(&close, &mut known, &mut refs, &mut pending, &mut ready);
        assert!(!pending.contains_key(&req.ui_key));
        assert!(!known.contains(&req.ui_key));
        assert!(!refs.contains_key(&req.ui_key));
    }
}
