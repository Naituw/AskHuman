use super::conversation::presentation_fixture;
use crate::config::{FeishuChannelConfig, SlackChannelConfig, TelegramChannelConfig};
use crate::dingtalk::router::{DdInbound, DdRouter};
use crate::dingtalk::stream::{TOPIC_BOT_MESSAGE, TOPIC_CARD_CALLBACK};
use crate::feishu::router::{FsInbound, FsRouter};
use crate::feishu::ws::PbFrame;
use crate::slack::router::{SlInbound, SlRouter};
use crate::telegram::router::{TgInbound, TgRouter};
use futures_util::SinkExt;
use prost::Message as _;
use serde_json::{json, Value};
use std::{future::Future, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{accept_async, tungstenite::Message, WebSocketStream};

async fn respond(listener: &TcpListener, body: Value) {
    let (mut stream, _) = listener.accept().await.unwrap();
    let mut request = BufReader::new(&mut stream);
    let mut length = 0;
    loop {
        let mut line = String::new();
        assert_ne!(request.read_line(&mut line).await.unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap();
            }
        }
    }
    request.read_exact(&mut vec![0; length]).await.unwrap();
    let body = body.to_string();
    let wire = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(wire.as_bytes()).await.unwrap();
}

async fn connect<R>(
    listener: &TcpListener,
    endpoint: Value,
    router: impl Future<Output = Result<R, String>>,
) -> (WebSocketStream<TcpStream>, R) {
    let (socket, router) = tokio::join!(
        async {
            respond(listener, endpoint).await;
            let (stream, _) = listener.accept().await.unwrap();
            accept_async(stream).await.unwrap()
        },
        router
    );
    (socket, router.unwrap())
}

// The Slack and DingTalk clients read their API base from the process environment.
// Give each its own process so other tests can use their own endpoints concurrently.
fn isolated_test() -> bool {
    const MARKER: &str = "ASKHUMAN_ROUTING_TEST";
    let thread = std::thread::current();
    let name = thread.name().unwrap();
    if std::env::var(MARKER).as_deref() == Ok(name) {
        return true;
    }
    assert!(std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name])
        .env(MARKER, name)
        .status()
        .unwrap()
        .success());
    false
}

async fn receive<T>(future: impl Future<Output = Option<T>>) -> T {
    tokio::time::timeout(Duration::from_secs(2), future)
        .await
        .expect("event did not reach its registered card")
        .unwrap()
}

// These routers all deliver both text and files as a sender-addressed message.
// Drive them through each service's wire protocol and the channel's real registration.
macro_rules! check_routes {
    ($socket:ident, $router:ident, $register:path, $input:path, $callback:pat,
     $text:expr, $attachment:expr, $button:expr) => {{
        let ctx = presentation_fixture("", &[]);
        let mut question = $router.register();
        $register(&question, &ctx, "question", "user");
        let mut note = $router.register();
        $register(
            &note,
            &super::conversation::QuestionCtx { note: true, ..ctx },
            "note",
            "user",
        );
        let text = $text;
        $socket.send(text.clone()).await.unwrap();
        $socket.send($attachment).await.unwrap();
        $socket.send($button).await.unwrap();
        assert!(matches!(receive(question.recv()).await, $input(_)));
        assert!(matches!(receive(question.recv()).await, $input(_)));
        assert!(matches!(receive(note.recv()).await, $callback));
        note.clear_active(Some("note"), "user");
        $socket.send(text).await.unwrap();
        assert!(matches!(receive(question.recv()).await, $input(_)));
    }};
}

#[tokio::test]
async fn slack_note_preserves_question_routing() {
    if !isolated_test() {
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    std::env::set_var("ASKHUMAN_SLACK_API_BASE", format!("http://{addr}"));
    let config = SlackChannelConfig {
        bot_token: "bot".into(),
        app_token: "app".into(),
        user_id: "user".into(),
        ..Default::default()
    };
    let (mut socket, router) = connect(
        &listener,
        json!({"ok":true,"url":format!("ws://{addr}")}),
        SlRouter::connect(&config),
    )
    .await;
    let message =
        |event| Message::text(json!({"type":"events_api","payload":{"event":event}}).to_string());
    check_routes!(socket, router, super::slack::register_card, SlInbound::Message, SlInbound::Interactive(_),
        message(json!({"type":"message","user":"user","text":"hello"})),
        message(json!({"type":"message","user":"user","subtype":"file_share","files":[{"id":"F1"}]})),
        Message::text(json!({"type":"interactive","payload":{"type":"block_actions","container":{"message_ts":"note"},"actions":[{"action_id":"submit"}]}}).to_string()));
}

#[tokio::test]
async fn feishu_note_preserves_question_routing() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let config = FeishuChannelConfig {
        base_url: format!("http://{addr}"),
        app_id: "app".into(),
        app_secret: "secret".into(),
        ..Default::default()
    };
    let (mut socket, router) = connect(
        &listener,
        json!({"code":0,"data":{"URL":format!("ws://{addr}/?service_id=1")}}),
        FsRouter::connect(&config),
    )
    .await;
    let frame = |kind: &str, event| {
        Message::binary(
            PbFrame {
                method: 1,
                payload: Some(
                    serde_json::to_vec(&json!({"header":{"event_type":kind},"event":event}))
                        .unwrap(),
                ),
                ..Default::default()
            }
            .encode_to_vec(),
        )
    };
    let message = |kind: &str| {
        frame(
            "im.message.receive_v1",
            json!({"sender":{"sender_id":{"open_id":"user"}},"message":{"message_type":kind}}),
        )
    };
    check_routes!(
        socket,
        router,
        super::feishu::register_card,
        FsInbound::Message,
        FsInbound::Card { .. },
        message("text"),
        message("file"),
        frame(
            "card.action.trigger",
            json!({"context":{"open_message_id":"note"},"action":{"tag":"button","value":{"action":"submit"}}})
        )
    );
}

#[tokio::test]
async fn dingding_note_preserves_question_routing() {
    if !isolated_test() {
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    std::env::set_var("ASKHUMAN_DINGTALK_API_BASE", format!("http://{addr}"));
    let (mut socket, router) = connect(
        &listener,
        json!({"endpoint":format!("ws://{addr}/"),"ticket":"test"}),
        DdRouter::connect("client", "secret"),
    )
    .await;
    let frame = |topic: &str, data: Value| {
        Message::text(json!({"type":"CALLBACK","headers":{"topic":topic,"messageId":"id"},"data":data.to_string()}).to_string())
    };
    let message = |kind: &str| {
        frame(
            TOPIC_BOT_MESSAGE,
            json!({"senderStaffId":"user","msgtype":kind}),
        )
    };
    check_routes!(
        socket,
        router,
        super::dingding::register_card,
        DdInbound::Bot,
        DdInbound::Card { .. },
        message("text"),
        message("file"),
        frame(
            TOPIC_CARD_CALLBACK,
            json!({"outTrackId":"note","value":{"cardPrivateData":{"actionIds":["select"],"params":{"sid":"0"}}}})
        )
    );
}

#[tokio::test]
async fn telegram_note_preserves_question_routing() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = TelegramChannelConfig {
        chat_id: "123".into(),
        bot_token: "token".into(),
        api_base_url: format!("http://{}", listener.local_addr().unwrap()),
        ..Default::default()
    };
    let router = TgRouter::connect(&config).await.unwrap();
    let ctx = presentation_fixture("", &[]);
    let mut question = router.register();
    super::telegram::register_card(&question, &ctx, 1, 123);
    let mut note = router.register();
    super::telegram::register_card(
        &note,
        &super::conversation::QuestionCtx { note: true, ..ctx },
        2,
        123,
    );
    let text =
        json!({"message":{"chat":{"id":123},"from":{"id":123},"message_id":3,"text":"hello"}});
    let spoofed_text =
        json!({"message":{"chat":{"id":123},"from":{"id":999},"message_id":5,"text":"spoof"}});
    let button = json!({"callback_query":{"from":{"id":123},"message":{"chat":{"id":123},"message_id":2},"data":"submit"}});
    let spoofed_button = json!({"callback_query":{"from":{"id":999},"message":{"chat":{"id":123},"message_id":2},"data":"submit"}});
    // Telegram supports inbound text only. A document must not become a text event.
    let file = json!({"message":{"chat":{"id":123},"from":{"id":123},"message_id":4,"document":{"file_id":"file"}}});
    respond(
        &listener,
        json!({"ok":true,"result":[spoofed_text,spoofed_button,text,file,button]}),
    )
    .await;
    assert!(
        matches!(receive(question.recv()).await, TgInbound::Text { text, .. } if text == "hello")
    );
    assert!(matches!(receive(note.recv()).await, TgInbound::Callback(_)));
    assert!(question.try_recv().is_none());
    note.clear_active(2);
    respond(&listener, json!({"ok":true,"result":[text]})).await;
    assert!(
        matches!(receive(question.recv()).await, TgInbound::Text { text, .. } if text == "hello")
    );
}
