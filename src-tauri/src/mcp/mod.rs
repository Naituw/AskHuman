//! `AskHuman mcp`: runs an MCP server over STDIO that exposes `ask`, `show_last`, `todo` and optional tools.
//! `agents` sends collaboration actions to the daemon when collaboration is enabled.
//!
//! `ask` is a thin shell: every tool call spawns an existing `AskHuman …` child process (text
//! mode), reusing the whole ask flow (popup / IM / first answer wins / history / persistence /
//! draining and automatic reconnect), then reads the images the human attached back into MCP
//! `ImageContent` and returns them as well. `todo` writes `todos.json` directly inside the MCP
//! process, through the todo command layer (`crate::todo_command`). The end-of-task handoff is the
//! `whats_next` parameter of `ask` (docs/specs/ask-call-shapes.md); the old standalone `whats_next`
//! tool and the old `todo_add` / `todo_list` / `todo_update` / `todo_complete` tools are no longer
//! listed but can still be called. One implementation for every platform; after the daemon is replaced or
//! restarted the next ask call reconnects automatically (every call starts a new child process and
//! connects to the daemon afresh, so the MCP server process can live long and survive daemon
//! restarts).
//!
//! `set_session_title` names the conversation like `AskHuman agents title` does (same layers, same
//! cleaning); the server withdraws it when "Let Agents update the session title" is off.

pub(crate) mod agents;
pub(crate) mod ask;
pub(crate) mod todo;
mod transport;

use rmcp::{
    model::ClientJsonRpcMessage,
    service::ServerInitializeError,
    transport::{stdio, IntoTransport},
    ServiceExt,
};

// (For the handoff see spec todo-whats-next D2: it is called once the task is done, and its result
// is either the next task or approval to end.)

/// 进入 STDIO MCP server 事件循环（不返回）。
pub fn run() -> ! {
    let code = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt.block_on(serve()),
        Err(_) => 3,
    };
    std::process::exit(code);
}

/// 建 server、握手、等关闭。返回进程退出码。
async fn serve() -> i32 {
    #[cfg(windows)]
    let parent = mcp_parent_process();
    let server = ask::AskServer::new();
    server.register_instance().await;
    let transport = transport::LegacyDiscoveryTransport::new(stdio().into_transport());
    match server.serve(transport).await {
        Ok(service) => {
            #[cfg(windows)]
            let parent_watcher = parent.map(|parent| {
                let cancellation = service.cancellation_token();
                tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
                    wait_for_parent_exit(&parent).await;
                    // Cancelling the rmcp service also cancels every request child token. The ask
                    // handler then drops its kill-on-drop CLI child, producing the daemon socket
                    // EOF that finalizes popup and IM cancellation before this process exits.
                    cancellation.cancel();
                }))
            });
            let _ = service.waiting().await;
            #[cfg(windows)]
            drop(parent_watcher);
            0
        }
        Err(err) => {
            use std::io::Write;
            let _ = writeln!(std::io::stderr(), "{}", handshake_diagnostic(&err));
            3
        }
    }
}

fn handshake_diagnostic(err: &ServerInitializeError) -> String {
    // Even Display on an rmcp error can include the entire client message.
    let (category, message) = match err {
        ServerInitializeError::ExpectedInitializeRequest(message) => {
            let kind = match message {
                Some(ClientJsonRpcMessage::Request(_)) => "request",
                Some(ClientJsonRpcMessage::Notification(_)) => "notification",
                Some(ClientJsonRpcMessage::Response(_)) => "response",
                Some(ClientJsonRpcMessage::Error(_)) => "error",
                None => "eof",
            };
            ("expected_initialize_request", kind)
        }
        ServerInitializeError::ConnectionClosed(_) => ("connection_closed", "eof"),
        ServerInitializeError::UnexpectedInitializeResponse(_) => {
            ("unexpected_initialize_response", "response")
        }
        ServerInitializeError::InitializeFailed(_) => ("initialize_failed", "request"),
        ServerInitializeError::TransportError { .. } => ("transport_error", "unknown"),
        ServerInitializeError::Cancelled => ("cancelled", "unknown"),
        _ => ("unknown", "unknown"),
    };
    format!("MCP handshake failed phase=initialize category={category} message={message}")
}

#[cfg(windows)]
fn mcp_parent_process() -> Option<crate::agents::detect::ProcessIdentity> {
    let parent_pid = crate::agents::detect::parent_pid(std::process::id())?;
    crate::agents::detect::inspect_process(parent_pid)
}

#[cfg(windows)]
async fn wait_for_parent_exit(parent: &crate::agents::detect::ProcessIdentity) {
    let mut interval = tokio::time::interval(std::time::Duration::from_millis(500));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        if !original_parent_alive(parent) {
            return;
        }
    }
}

#[cfg(windows)]
fn original_parent_alive(expected: &crate::agents::detect::ProcessIdentity) -> bool {
    if !crate::agents::detect::pid_alive(expected.pid) {
        return false;
    }
    let Some(current) = crate::agents::detect::inspect_process(expected.pid) else {
        // Access restrictions are not evidence of process death. Fail open until pid_alive says
        // otherwise rather than cancelling a healthy Agent session.
        return true;
    };
    process_instance_matches(expected, &current)
}

// Only the Windows build calls this; it stays target-independent so its tests run everywhere.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn process_instance_matches(
    expected: &crate::agents::detect::ProcessIdentity,
    current: &crate::agents::detect::ProcessIdentity,
) -> bool {
    expected.pid == current.pid
        && match (expected.creation_time, current.creation_time) {
            (Some(expected), Some(current)) => expected == current,
            _ => true,
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_diagnostic_omits_client_payloads_and_error_details() {
        let message = serde_json::from_value(serde_json::json!({
            "jsonrpc": "2.0", "method": "notifications/cancelled",
            "params": {"requestId": "private-id", "reason": "private-reason",
                       "_meta": {"token": "private-metadata"}}
        }))
        .unwrap();
        let err = ServerInitializeError::ExpectedInitializeRequest(Some(message));
        let line = handshake_diagnostic(&err);
        assert_eq!(
            line,
            "MCP handshake failed phase=initialize category=expected_initialize_request message=notification"
        );
        assert!(!line.contains("private-"));
        let err = ServerInitializeError::InitializeFailed(rmcp::model::ErrorData::internal_error(
            "private-error",
            None,
        ));
        assert_eq!(
            handshake_diagnostic(&err),
            "MCP handshake failed phase=initialize category=initialize_failed message=request"
        );
    }

    fn identity(pid: u32, creation_time: Option<u64>) -> crate::agents::detect::ProcessIdentity {
        crate::agents::detect::ProcessIdentity {
            pid,
            parent_pid: 1,
            executable: None,
            command_line: None,
            session_id: None,
            creation_time,
        }
    }

    #[test]
    fn parent_identity_rejects_pid_reuse_and_accepts_unavailable_creation_time() {
        assert!(process_instance_matches(
            &identity(42, Some(100)),
            &identity(42, Some(100))
        ));
        assert!(!process_instance_matches(
            &identity(42, Some(100)),
            &identity(42, Some(101))
        ));
        assert!(!process_instance_matches(
            &identity(42, Some(100)),
            &identity(43, Some(100))
        ));
        assert!(process_instance_matches(
            &identity(42, None),
            &identity(42, Some(100))
        ));
    }
}
