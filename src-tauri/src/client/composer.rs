//! 插话 composer 窗口 ↔ daemon 的连接管理（spec agent-interject D7）。
//!
//! 每个插话窗口持一条到 daemon 的专属连接（`InterjectComposer` 登记「composer 打开中」，
//! 此后该 session 的 PreToolUse hook 会挂起等待）；**连接生命周期与窗口一致**——窗口销毁 /
//! 取消即断开，daemon 视为 composer 关闭并放行等待中的 hook。进程内按窗口 label 索引
//! （同一 GUI 宿主可同时开多个 session 的 composer）。
//!
//! 所有函数 best-effort：daemon 不可达时窗口仍可用（提交走一次性连接兜底）。

use crate::ipc::{self, ClientMsg, ServerMsg};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncWrite};
use tokio::sync::{mpsc, Notify};

type Prefill = (String, usize, Vec<crate::models::FileAttachment>);

enum ComposerSlot {
    Opening(Arc<Notify>),
    Ready(mpsc::UnboundedSender<ClientMsg>),
}

static CONNS: OnceLock<Mutex<HashMap<String, ComposerSlot>>> = OnceLock::new();

fn conns() -> &'static Mutex<HashMap<String, ComposerSlot>> {
    CONNS.get_or_init(|| Mutex::new(HashMap::new()))
}

const QUERY_TIMEOUT: Duration = Duration::from_secs(3);

/// Reserve the label before loading window settings. A close before the first
/// poll leaves a permit for the opening task.
pub(crate) fn begin_open(session_id: &str) -> Arc<Notify> {
    let label = crate::gui_host::interject_label(session_id);
    let token = Arc::new(Notify::new());
    let previous = conns()
        .lock()
        .unwrap()
        .insert(label, ComposerSlot::Opening(Arc::clone(&token)));
    if let Some(ComposerSlot::Opening(old)) = previous {
        old.notify_one();
    }
    token
}

pub(crate) async fn open(session_id: &str, token: Arc<Notify>) -> Prefill {
    open_with(session_id, token, super::open_for_subscribe()).await
}

pub(crate) async fn open_with<R, W>(
    session_id: &str,
    token: Arc<Notify>,
    connect: impl Future<Output = std::io::Result<(R, W)>>,
) -> Prefill
where
    R: AsyncBufRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let init = async {
        let (reader, mut writer) = connect.await.ok()?;
        let mut reader = ipc::MessageReader::new(reader);
        let register = ClientMsg::InterjectComposer {
            session_id: session_id.to_string(),
        };
        ipc::write_msg(&mut writer, &register).await.ok()?;
        let query = ClientMsg::InterjectQuery {
            session_id: session_id.to_string(),
        };
        ipc::write_msg(&mut writer, &query).await.ok()?;
        let prefill =
            match tokio::time::timeout(QUERY_TIMEOUT, read_interject_state(&mut reader)).await {
                Ok(Some(prefill)) => prefill,
                Ok(None) => return None,
                Err(_) => Prefill::default(),
            };
        Some((reader, writer, prefill))
    };
    let result = tokio::select! {
        biased;
        _ = token.notified() => return Prefill::default(),
        result = init => result,
    };

    // A close or replacement can win between the last read and this lock.
    let label = crate::gui_host::interject_label(session_id);
    let mut slots = conns().lock().unwrap();
    if !matches!(slots.get(&label), Some(ComposerSlot::Opening(current)) if Arc::ptr_eq(current, &token))
    {
        return Prefill::default();
    }
    let Some((reader, writer, prefill)) = result else {
        slots.remove(&label);
        return Prefill::default();
    };

    let (tx, rx) = mpsc::unbounded_channel();
    slots.insert(label.clone(), ComposerSlot::Ready(tx));
    drop(slots);
    tokio::spawn(run_connection(label, reader, writer, rx));
    prefill
}

async fn run_connection<R, W>(
    label: String,
    mut reader: ipc::MessageReader<R>,
    mut writer: W,
    mut rx: mpsc::UnboundedReceiver<ClientMsg>,
) where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    loop {
        tokio::select! {
            m = rx.recv() => match m {
                Some(msg) => {
                    if let Err(error) = ipc::write_msg(&mut writer, &msg).await {
                        eprintln!("[askhuman-ipc] composer {label} write failed: {}", ipc::error_summary(&error));
                        break;
                    }
                }
                None => break,
            },
            r = reader.read::<ServerMsg>() => {
                match r {
                    Ok(Some(_)) => {}
                    Ok(None) => { eprintln!("[askhuman-ipc] composer {label} disconnected: eof"); break; }
                    Err(error) => {
                        eprintln!("[askhuman-ipc] composer {label} disconnected: {}", ipc::error_summary(&error));
                        break;
                    }
                }
            }
        }
    }
}

/// 提交插话文本与附件（整体覆盖该 session 的待送达队列；两者都为空＝清空，spec D2）。
/// 优先走 composer 连接（保证 daemon 先见提交、后见关窗，等待中的 hook 能当场拿到消息）；
/// 连接已死（daemon 重启等）则用一次性连接兜底，消息不丢。
pub async fn submit(session_id: &str, text: &str, attachments: Vec<crate::models::FileAttachment>) {
    let label = crate::gui_host::interject_label(session_id);
    let msg = ClientMsg::InterjectSubmit {
        session_id: session_id.to_string(),
        text: text.to_string(),
        attachments,
    };
    let sent = matches!(
        conns().lock().unwrap().get(&label),
        Some(ComposerSlot::Ready(tx)) if tx.send(msg.clone()).is_ok()
    );
    if !sent {
        one_shot(msg).await;
    }
}

/// 关闭某 session 的 composer 连接（取消 / 提交后收尾）。幂等。
pub fn close(session_id: &str) {
    close_by_label(&crate::gui_host::interject_label(session_id));
}

/// 按窗口 label 关闭（窗口 Destroyed 事件兜底用，label 无法反推 session）。幂等。
pub fn close_by_label(label: &str) {
    let previous = conns().lock().unwrap().remove(label);
    if let Some(ComposerSlot::Opening(token)) = previous {
        token.notify_one();
    }
}

/// 一次性连接发送（composer 连接不可用时的兜底；`InterjectSubmit`/`InterjectClear`
/// 在 daemon 控制环即发即走处理）。
pub async fn one_shot(msg: ClientMsg) {
    let _ = super::ensure_running().await;
    if let Ok((_reader, mut writer)) = super::connect_split().await {
        let _ = ipc::write_msg(&mut writer, &msg).await;
    }
}

/// 读到下一帧 `InterjectState`（跳过其它帧）；EOF/错误返回 None。
async fn read_interject_state<R>(reader: &mut ipc::MessageReader<R>) -> Option<Prefill>
where
    R: AsyncBufRead + Unpin,
{
    loop {
        match reader.read::<ServerMsg>().await {
            Ok(Some(ServerMsg::InterjectState {
                text,
                entries,
                attachments,
            })) => return Some((text, entries, attachments)),
            Ok(Some(_)) => continue,
            Ok(None) | Err(_) => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui_host::interject_label;
    use futures_util::FutureExt;
    use tokio::io::{AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf};
    use tokio::sync::oneshot;

    type Transport = (BufReader<ReadHalf<DuplexStream>>, WriteHalf<DuplexStream>);
    type Peer = BufReader<DuplexStream>;

    fn connection() -> (Transport, Peer) {
        let (client, peer) = tokio::io::duplex(1024);
        let (reader, writer) = tokio::io::split(client);
        ((BufReader::new(reader), writer), BufReader::new(peer))
    }

    async fn registered(
        session: &'static str,
        token: Arc<Notify>,
    ) -> (tokio::task::JoinHandle<Prefill>, Peer) {
        let (transport, mut peer) = connection();
        let task = tokio::spawn(open_with(session, token, std::future::ready(Ok(transport))));
        assert!(matches!(
            ipc::read_msg(&mut peer).await.unwrap(),
            Some(ClientMsg::InterjectComposer { session_id }) if session_id == session
        ));
        assert!(matches!(
            ipc::read_msg(&mut peer).await.unwrap(),
            Some(ClientMsg::InterjectQuery { session_id }) if session_id == session
        ));
        (task, peer)
    }

    async fn reply(peer: &mut Peer, text: &str) {
        ipc::write_msg(
            peer,
            &ServerMsg::InterjectState {
                text: text.into(),
                entries: 1,
                attachments: vec![],
            },
        )
        .await
        .unwrap();
    }

    async fn ready(session: &'static str) -> Peer {
        let (task, mut peer) = registered(session, begin_open(session)).await;
        reply(&mut peer, "draft").await;
        assert_eq!(task.await.unwrap(), ("draft".into(), 1, vec![]));
        peer
    }

    fn assert_closed(session: &str, peer: &mut Peer) {
        assert!(!conns()
            .lock()
            .unwrap()
            .contains_key(&interject_label(session)));
        assert!(matches!(
            ipc::read_msg::<_, ClientMsg>(peer).now_or_never(),
            Some(Ok(None))
        ));
    }

    /// close 幂等：未注册的 label 关闭不 panic。
    #[test]
    fn close_unknown_is_noop() {
        close("no-such-session");
        close_by_label("interject-deadbeef");
    }

    /// 注册后 close 移除发送端（任务收到 None 退出 → 连接关闭）。
    #[tokio::test]
    async fn close_drops_sender() {
        let (tx, mut rx) = mpsc::unbounded_channel::<ClientMsg>();
        conns()
            .lock()
            .unwrap()
            .insert("interject-test".into(), ComposerSlot::Ready(tx));
        close_by_label("interject-test");
        assert!(rx.recv().await.is_none());
    }

    #[tokio::test]
    async fn close_before_first_poll_skips_connect() {
        let session = "cancel-during-config";
        let token = begin_open(session);
        let (transport, mut peer) = connection();
        close(session);
        let connect = async move { Ok(transport) }.inspect(|_| panic!("connected after close"));
        assert_eq!(open_with(session, token, connect).await, Prefill::default());
        assert_closed(session, &mut peer);
    }

    #[tokio::test(start_paused = true)]
    async fn close_cancels_pending_connect() {
        let session = "cancel-connect";
        let (transport, mut peer) = connection();
        let (started, connecting) = oneshot::channel();
        let (resume, wait) = oneshot::channel();
        let task = tokio::spawn(open_with(session, begin_open(session), async move {
            started.send(()).unwrap();
            wait.await.unwrap();
            Ok(transport)
        }));
        connecting.await.unwrap();
        close(session);
        let result = tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap();
        assert_eq!(result.unwrap(), Prefill::default());
        assert!(resume.send(()).is_err());
        assert_closed(session, &mut peer);
    }

    #[tokio::test(start_paused = true)]
    async fn destroy_during_prefill_closes_the_registered_socket() {
        let session = "destroy-prefill";
        let (task, mut peer) = registered(session, begin_open(session)).await;
        close_by_label(&interject_label(session));
        let result = tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap();
        assert_eq!(result.unwrap(), Prefill::default());
        assert_closed(session, &mut peer);
    }

    #[tokio::test(start_paused = true)]
    async fn prefill_timeout_keeps_the_composer_open_and_eof_removes_the_reservation() {
        let session = "timeout-prefill";
        let (task, mut peer) = registered(session, begin_open(session)).await;
        tokio::time::advance(QUERY_TIMEOUT).await;
        assert_eq!(task.await.unwrap(), Prefill::default());
        assert!(matches!(
            conns().lock().unwrap().get(&interject_label(session)),
            Some(ComposerSlot::Ready(_))
        ));
        close(session);
        assert!(ipc::read_msg::<_, ClientMsg>(&mut peer)
            .await
            .unwrap()
            .is_none());

        let eof_session = "eof-prefill";
        let (task, mut eof_peer) = registered(eof_session, begin_open(eof_session)).await;
        eof_peer.shutdown().await.unwrap();
        assert_eq!(task.await.unwrap(), Prefill::default());
        assert_closed(eof_session, &mut eof_peer);
    }

    #[tokio::test]
    async fn late_success_or_failure_cannot_displace_the_new_composer() {
        let other = "unrelated";
        let mut unrelated = ready(other).await;
        for (session, success) in [("late-success", true), ("late-failure", false)] {
            let old = begin_open(session);
            let mut current = ready(session).await;
            // Consume the permit to exercise the race where initialization won
            // the select just before the replacement took the lock.
            assert!(old.notified().now_or_never().is_some());
            let (task, mut stale) = registered(session, old).await;
            if success {
                reply(&mut stale, "stale").await;
            } else {
                stale.shutdown().await.unwrap();
            }
            assert_eq!(task.await.unwrap(), Prefill::default());
            assert!(matches!(
                ipc::read_msg::<_, ClientMsg>(&mut stale).now_or_never(),
                Some(Ok(None))
            ));
            for id in [session, other] {
                assert!(matches!(
                    conns().lock().unwrap().get(&interject_label(id)),
                    Some(ComposerSlot::Ready(_))
                ));
            }
            close(session);
            assert!(ipc::read_msg::<_, ClientMsg>(&mut current)
                .await
                .unwrap()
                .is_none());
        }
        close(other);
        assert!(ipc::read_msg::<_, ClientMsg>(&mut unrelated)
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn immediate_close_drains_the_submit_before_eof() {
        let session = "submit-close";
        let mut peer = ready(session).await;
        submit(session, "send this", vec![]).await;
        close(session);
        assert!(matches!(
            ipc::read_msg(&mut peer).await.unwrap(),
            Some(ClientMsg::InterjectSubmit { session_id, text, .. })
                if session_id == session && text == "send this"
        ));
        assert!(ipc::read_msg::<_, ClientMsg>(&mut peer)
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn prefill_timeout_keeps_the_partial_response_for_the_connection() {
        let expected = "late prefill".repeat(2048);
        let message = ServerMsg::InterjectState {
            text: expected.clone(),
            entries: 2,
            attachments: vec![],
        };
        let mut bytes = serde_json::to_vec(&message).unwrap();
        bytes.push(b'\n');
        let (mut writer, reader) = tokio::io::duplex(8192);
        let mut reader = ipc::MessageReader::new(tokio::io::BufReader::new(reader));
        writer.write_all(&bytes[..1024]).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(20), read_interject_state(&mut reader))
                .await
                .is_err()
        );
        let tail = tokio::spawn(async move {
            writer.write_all(&bytes[1024..]).await.unwrap();
        });
        let (text, entries, _) = read_interject_state(&mut reader).await.unwrap();
        assert_eq!(text, expected);
        assert_eq!(entries, 2);
        tail.await.unwrap();
    }

    #[tokio::test]
    async fn outgoing_messages_preserve_an_incoming_partial_frame() {
        let (client, server) = tokio::io::duplex(128);
        let (read, write) = tokio::io::split(client);
        let (read_server, mut write_server) = tokio::io::split(server);
        let mut read_server = ipc::MessageReader::new(tokio::io::BufReader::new(read_server));
        let (tx, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(run_connection(
            "isolated-test".into(),
            ipc::MessageReader::new(tokio::io::BufReader::new(read)),
            write,
            rx,
        ));
        let mut bytes = serde_json::to_vec(&ServerMsg::InterjectState {
            text: "state".repeat(4096),
            entries: 1,
            attachments: vec![],
        })
        .unwrap();
        bytes.push(b'\n');
        // A tiny duplex buffer makes write_all wait until the reader has consumed the prefix.
        write_server.write_all(&bytes[..1024]).await.unwrap();
        for (text, remaining) in [("first", Some(&bytes[1024..])), ("second", None)] {
            tx.send(ClientMsg::InterjectSubmit {
                session_id: "test".into(),
                text: text.into(),
                attachments: vec![],
            })
            .unwrap();
            let message =
                tokio::time::timeout(Duration::from_secs(2), read_server.read::<ClientMsg>())
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap();
            assert!(
                matches!(message, ClientMsg::InterjectSubmit { text: received, .. } if received == text)
            );
            if let Some(remaining) = remaining {
                write_server.write_all(remaining).await.unwrap();
            }
        }
        drop(tx);
        task.await.unwrap();
    }
}
