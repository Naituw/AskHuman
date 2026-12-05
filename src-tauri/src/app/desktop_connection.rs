//! Each desktop window owns its negotiated control stream and its focus subscription.
use crate::ipc::{self, ClientMsg, DesktopOp, HelloStatus, ServerMsg};
use std::{collections::HashMap, sync::Mutex};
use tauri::{Manager, WebviewWindow};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

#[derive(Default)]
struct Connections(Mutex<HashMap<String, UnboundedSender<DesktopOp>>>);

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
    let app = window.app_handle().clone();
    let label = window.label().to_owned();
    app.state::<Connections>()
        .0
        .lock()
        .unwrap()
        .insert(label.clone(), tx.clone());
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
                message=reader.read::<ServerMsg>()=>match message{Ok(Some(msg)) if events.send(msg.clone()).is_ok()=>{},_=>break},
                op=ops.recv()=>match op {Some(op)=>if ipc::write_msg(&mut w,&ClientMsg::DesktopV7(Box::new(op))).await.is_err(){break},None=>break}
            }
        }
        let connections = app.state::<Connections>();
        let mut map = connections.0.lock().unwrap();
        if weak
            .upgrade()
            .is_some_and(|tx| map.get(&label).is_some_and(|t| t.same_channel(&tx)))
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
        .cloned()
        .ok_or("window is disconnected")?;
    tx.send(operation)
        .map_err(|_| "window is disconnected".into())
}
