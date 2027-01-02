//! Let modern stdio clients probe before falling back to the SDK's legacy handshake.

use std::future::Future;

use rmcp::{
    model::{ClientJsonRpcMessage, ClientRequest, ErrorCode, ErrorData, ServerJsonRpcMessage},
    transport::Transport,
    RoleServer,
};

pub(super) struct LegacyDiscoveryTransport<T> {
    inner: T,
    awaiting_initialize: bool,
}

impl<T> LegacyDiscoveryTransport<T> {
    pub(super) fn new(inner: T) -> Self {
        Self {
            inner,
            awaiting_initialize: true,
        }
    }
}

impl<T: Transport<RoleServer>> Transport<RoleServer> for LegacyDiscoveryTransport<T> {
    type Error = T::Error;

    fn send(
        &mut self,
        item: ServerJsonRpcMessage,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
        self.inner.send(item)
    }

    async fn receive(&mut self) -> Option<ClientJsonRpcMessage> {
        loop {
            let message = self.inner.receive().await?;
            if self.awaiting_initialize {
                // A client can announce workspace roots while probing. rmcp expects a
                // request here, and pre-init notifications have no session to act on.
                if matches!(message, ClientJsonRpcMessage::Notification(_)) {
                    continue;
                }
                if let ClientJsonRpcMessage::Request(request) = &message {
                    if matches!(request.request, ClientRequest::DiscoverRequest(_)) {
                        // MCP 2026-07-28 stdio probing permits an error to trigger the
                        // legacy initialize flow. Do not advertise modern semantics.
                        let error = ErrorData::new(
                            ErrorCode::METHOD_NOT_FOUND,
                            "server/discover is unsupported; use initialize",
                            None,
                        );
                        self.inner
                            .send(ServerJsonRpcMessage::error(error, Some(request.id.clone())))
                            .await
                            .ok()?;
                        continue;
                    }
                    if matches!(request.request, ClientRequest::InitializeRequest(_)) {
                        self.awaiting_initialize = false;
                    }
                }
            }
            return Some(message);
        }
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        self.inner.close().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::{model::ClientNotification, transport::IntoTransport, ServiceExt};
    use serde_json::{json, Value};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    fn discover(id: Value) -> Value {
        json!({"jsonrpc":"2.0","id":id,"method":"server/discover","params":{"_meta":{
            "io.modelcontextprotocol/protocolVersion":"2026-07-28",
            "io.modelcontextprotocol/clientInfo":{"name":"discovery-test","version":"0"},
            "io.modelcontextprotocol/clientCapabilities":{
                "elicitation":{"form":{},"url":{}},"roots":{"listChanged":true}
            }
        }}})
    }

    fn roots_changed() -> Value {
        json!({"jsonrpc":"2.0","method":"notifications/roots/list_changed","params":{}})
    }

    fn initialize(version: &str) -> Value {
        json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{
            "protocolVersion":version,"capabilities":{
                "elicitation":{"form":{},"url":{}},"roots":{"listChanged":true}
            },
            "clientInfo":{"name":"discovery-test","version":"0"}}})
    }

    async fn handshake_and_list(
        prelude: &[Value],
        requested_version: &str,
        negotiated_version: &str,
        collaboration: bool,
    ) {
        let (server_io, client_io) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move {
            let mut server = super::super::ask::AskServer::new();
            server.configure_collaboration(collaboration);
            server
                .serve(LegacyDiscoveryTransport::new(server_io.into_transport()))
                .await
                .unwrap()
                .waiting()
                .await
                .unwrap();
        });
        let (read, mut write) = tokio::io::split(client_io);
        let mut reader = BufReader::new(read);
        // Pipeline the entire prelude before reading the discovery reply, as agy does.
        for message in prelude {
            write
                .write_all(format!("{message}\n").as_bytes())
                .await
                .unwrap();
        }
        for request in prelude.iter().filter(|msg| msg.get("id").is_some()) {
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let reply: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(reply["id"], request["id"]);
            if request["method"] == "ping" {
                assert_eq!(reply["result"], json!({}));
            } else {
                assert_eq!(reply["error"]["code"], -32601);
                assert!(reply.get("result").is_none());
            }
        }
        let request = initialize(requested_version);
        write
            .write_all(format!("{request}\n").as_bytes())
            .await
            .unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["result"]["protocolVersion"], negotiated_version);
        write.write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/list\"}\n").await.unwrap();
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        let tools = reply["result"]["tools"].as_array().unwrap();
        let mut names: Vec<_> = tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        names.sort_unstable();
        let mut expected = vec!["ask", "set_session_title", "show_last", "todo"];
        if collaboration {
            expected.insert(0, "agents");
        }
        assert_eq!(names, expected);
        drop(write);
        drop(reader);
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn discovery_probe_falls_back_to_real_sdk_handshake() {
        tokio::time::timeout(
            std::time::Duration::from_secs(3),
            handshake_and_list(
                &[discover(json!(1)), discover(json!("retry"))],
                "2025-11-25",
                "2025-11-25",
                true,
            ),
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn discovery_omits_agents_when_collaboration_is_disabled() {
        tokio::time::timeout(
            std::time::Duration::from_secs(3),
            handshake_and_list(&[discover(json!(1))], "2025-11-25", "2025-11-25", false),
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn legacy_client_handshake_remains_supported() {
        for version in ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"] {
            tokio::time::timeout(
                std::time::Duration::from_secs(3),
                handshake_and_list(&[], version, version, true),
            )
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn newer_initialize_version_negotiates_the_existing_lifecycle() {
        tokio::time::timeout(
            std::time::Duration::from_secs(3),
            handshake_and_list(&[], "2026-07-28", "2025-11-25", true),
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn roots_change_pipelined_with_discovery_preserves_handshake() {
        tokio::time::timeout(
            std::time::Duration::from_secs(3),
            handshake_and_list(
                &[discover(json!(1)), roots_changed()],
                "2025-11-25",
                "2025-11-25",
                true,
            ),
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn early_notification_without_discovery_preserves_handshake() {
        handshake_and_list(&[roots_changed()], "2025-11-25", "2025-11-25", true).await;
    }

    #[tokio::test]
    async fn early_notifications_and_ping_leave_discovery_active() {
        let prelude = [
            json!({"jsonrpc":"2.0","id":0,"method":"ping"}),
            json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":42}}),
            json!({"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":1,"progress":1}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            discover(json!(1)),
        ];
        tokio::time::timeout(
            std::time::Duration::from_secs(3),
            handshake_and_list(&prelude, "2025-11-25", "2025-11-25", true),
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn only_notifications_after_initialize_are_forwarded() {
        let (server, mut client) = tokio::io::duplex(4096);
        let mut transport = LegacyDiscoveryTransport::new(server.into_transport());
        let init = initialize("2025-11-25");
        let roots = roots_changed();
        client
            .write_all(format!("{roots}\n{init}\n{roots}\n").as_bytes())
            .await
            .unwrap();
        client.shutdown().await.unwrap();
        assert!(matches!(
            transport.receive().await,
            Some(ClientJsonRpcMessage::Request(request))
                if matches!(request.request, ClientRequest::InitializeRequest(_))
        ));
        assert!(matches!(
            transport.receive().await,
            Some(ClientJsonRpcMessage::Notification(notification))
                if matches!(notification.notification, ClientNotification::RootsListChangedNotification(_))
        ));
        assert!(transport.receive().await.is_none());
    }

    #[tokio::test]
    async fn pre_initialize_responses_and_errors_still_fail_the_handshake() {
        for message in [
            json!({"jsonrpc":"2.0","id":1,"result":{}}),
            json!({"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"missing"}}),
        ] {
            let (server, mut client) = tokio::io::duplex(4096);
            client
                .write_all(format!("{message}\n").as_bytes())
                .await
                .unwrap();
            client.shutdown().await.unwrap();
            let result = super::super::ask::AskServer::new()
                .serve(LegacyDiscoveryTransport::new(server.into_transport()))
                .await;
            let Err(rmcp::service::ServerInitializeError::ExpectedInitializeRequest(Some(actual))) =
                result
            else {
                panic!("expected rmcp to reject a pre-initialize response or error");
            };
            assert_eq!(serde_json::to_value(actual).unwrap(), message);
        }
    }
}
