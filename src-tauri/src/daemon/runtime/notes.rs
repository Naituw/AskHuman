//! A durable note releases its caller before the user acknowledges the card.

use super::*;
use crate::daemon::recovery::{RequestContext, Task};
use anyhow::{Context, Result};

const PREFIX: &str = "note/";

pub(super) fn is_note(id: Option<&str>) -> bool {
    id.is_some_and(|id| id.starts_with(PREFIX))
}

fn is_submission(task: &TaskRequest) -> bool {
    task.r#async && task.native_request_id.is_none()
}

pub(super) fn saved_receipt(
    task: &TaskRequest,
    context: Option<&RequestContext>,
) -> Result<Option<String>> {
    let Some(context) = context.filter(|_| is_submission(task)) else {
        return Ok(None);
    };
    let exists = context
        .store
        .owned_exists(&format!("{PREFIX}{}", context.id))?;
    Ok(exists.then(|| context.id.clone()))
}

/// Keeps a note as an owned call before its caller is released; `maintain` presents the card.
/// Returns the identity the receipt carries.
pub(super) fn intercept(
    state: &ServerState,
    task: &TaskRequest,
    context: Option<&RequestContext>,
) -> Result<Option<String>> {
    if !is_submission(task) {
        return Ok(None);
    }
    let runtime = state
        .recovery
        .as_ref()
        .context("recovery storage is unavailable")?;
    let id = context
        .map(|context| context.id.clone())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let key = format!("{PREFIX}{id}");
    let mut card = task.clone();
    card.native_request_id = Some(key.clone());
    card.caller_pid = 0;
    card.agent_pid = None;
    card.perf_id.clear();
    card.perf_autodismiss = false;
    runtime.store.owned(&key, &Task::Ask(Box::new(card)))?;
    Ok(Some(id))
}

/// Returns whether the submission ended as a note receipt or storage error.
pub(super) async fn finish_receipt(writer: &mut Writer, result: Result<Option<String>>) -> bool {
    let written = match result {
        Ok(None) => return false,
        Ok(Some(id)) => write_receipt(writer, id).await,
        Err(error) => {
            log(&format!("cannot retain note: {error:#}"));
            write_failure(writer, error).await
        }
    };
    if let Err(error) = written {
        log(&format!("cannot return note result: {error}"));
    }
    true
}

async fn write_receipt(writer: &mut Writer, request_id: String) -> std::io::Result<()> {
    ipc::write_msg(writer, &ServerMsg::Accepted { request_id }).await?;
    ipc::write_msg(
        writer,
        &ServerMsg::Final {
            stdout: crate::prompts::async_message_receipt(),
            exit_code: 0,
        },
    )
    .await
}

async fn write_failure(writer: &mut Writer, error: anyhow::Error) -> std::io::Result<()> {
    ipc::write_msg(
        writer,
        &ServerMsg::Warn {
            text: format!("Cannot retain note: {error:#}"),
        },
    )
    .await?;
    ipc::write_msg(
        writer,
        &ServerMsg::Final {
            stdout: String::new(),
            exit_code: 1,
        },
    )
    .await
}

pub(super) async fn maintain(state: &Arc<ServerState>) -> Result<()> {
    super::live_update::maintain_owned_asks(state, PREFIX).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::LifecycleEvent;
    use crate::daemon::recovery::{Call, Event, Outcome, OwnedEffect, Request};
    use serde_json::json;
    use sha2::{Digest, Sha256};

    const RECEIPT: &str = concat!(
        "[async_message_delivered]\n",
        "Your message was delivered to the user. No reply is expected from this call: continue your work.\n",
        "If the user replies, it reaches you as a [USER INTERJECTION] before your next tool call,\n",
        "or together with the answer to your next AskHuman question.",
    );

    fn task() -> TaskRequest {
        serde_json::from_value(json!({
            "message": {
                "text": "For later",
                "files": [{"path": "/report.md", "name": "report.md", "size": 4, "isImage": false}]
            },
            "questions": [{"message": "", "predefinedOptions": ["Received"]}],
            "isMarkdown": true, "source": "Claude Code", "lang": "en",
            "async": true, "selectOnly": true, "single": true,
            "agentKind": "claude", "agentSessionId": "session", "fromMcp": true,
        }))
        .unwrap()
    }

    fn state(directory: &std::path::Path) -> Arc<ServerState> {
        let mut state = test_state(directory);
        let server = Arc::get_mut(&mut state).unwrap();
        server.recovery =
            Some(live_update::Runtime::open_at(&directory.join("requests.sqlite3")).unwrap());
        server.config.get_mut().unwrap().channels.popup.enabled = false;
        server.draining.store(false, Ordering::SeqCst);
        state
    }

    async fn receipt(result: Result<Option<String>>) -> (String, String, i32) {
        let (reader, writer) = tokio::io::duplex(1024);
        let mut writer: Writer = Box::new(writer);
        assert!(finish_receipt(&mut writer, result).await);
        let mut reader = BufReader::new(reader);
        let Some(ServerMsg::Accepted { request_id }) = ipc::read_msg(&mut reader).await.unwrap()
        else {
            panic!("expected the receipt identity");
        };
        let Some(ServerMsg::Final { stdout, exit_code }) =
            ipc::read_msg(&mut reader).await.unwrap()
        else {
            panic!("expected the note receipt");
        };
        (request_id, stdout, exit_code)
    }

    #[tokio::test]
    async fn restart_recovers_the_same_receipt_and_recreates_the_pending_note_card() {
        let directory = tempfile::tempdir().unwrap();
        let task = task();
        let wire_task = Box::new(task.clone());
        assert_eq!(serde_json::to_value(&wire_task).unwrap()["async"], true);
        let call = Call::new();
        let original = Request {
            id: call.id.clone(),
            task: Task::Ask(wire_task),
            show: None,
            created_at_ms: now_ms(),
        };
        let hash = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&original.task).unwrap())
        );
        let first_receipt = {
            let state = state(directory.path());
            let store = state.recovery.as_ref().unwrap().store.clone();
            store.accept(&original, &call, &hash).unwrap();
            let context = RequestContext::new(store.clone(), original.id.clone(), false);
            assert!(saved_receipt(&task, Some(&context)).unwrap().is_none());
            let outcome = receipt(intercept(&state, &task, Some(&context))).await;
            assert_eq!(outcome, (original.id.clone(), RECEIPT.into(), 0));
            assert_eq!(store.owned_records(PREFIX).unwrap().len(), 1);
            outcome
        };

        let state = state(directory.path());
        let runtime = state.recovery.as_ref().unwrap();
        let context = RequestContext::new(runtime.store.clone(), original.id.clone(), true);
        assert_eq!(
            receipt(saved_receipt(&task, Some(&context))).await,
            first_receipt
        );
        let saved = runtime.store.request(&original.id).unwrap().unwrap();
        let Task::Ask(saved_original) = saved.request.task else {
            panic!("expected a saved note submission");
        };
        assert!(saved_original.r#async);
        assert!(saved_original.native_request_id.is_none());
        runtime.restore(&state).await.unwrap();
        let mut events = runtime.submit(&call, original.task, &state).await.unwrap();
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            events.wait_for(|event| matches!(event, Some(Event::Final { .. }))),
        )
        .await
        .unwrap()
        .unwrap();
        let Some(Event::Final {
            outcome: Outcome::Ask(outcome),
        }) = result.as_ref()
        else {
            panic!("expected the recovered CLI receipt");
        };
        assert_eq!(outcome.stdout, RECEIPT);
        assert_eq!(outcome.exit_code, 0);

        for event in [LifecycleEvent::SessionStart, LifecycleEvent::TurnEnd] {
            state
                .agents
                .apply_event(AgentKind::Claude, event, "session", None, None, 10);
        }
        let before = state.agents.snapshot()[0]["lastActivity"].clone();
        let records = runtime.store.owned_records(PREFIX).unwrap();
        let [(key, owned)] = records.as_slice() else {
            panic!("expected one durable note");
        };
        assert!(owned.effect == OwnedEffect::Waiting);
        assert_eq!(*key, format!("{PREFIX}{}", original.id));
        let Some(Task::Ask(card)) = &owned.task else {
            panic!("expected the durable note card");
        };
        assert!(card.r#async);
        assert!(is_note(card.native_request_id.as_deref()));
        assert!(!marks_session_working(
            true,
            false,
            card.native_request_id.as_deref()
        ));
        assert!(intercept(&state, card, None).unwrap().is_none());
        maintain(&state).await.unwrap();
        let saved = runtime.store.request(&owned.call.id).unwrap().unwrap();
        let show = saved.request.show.unwrap();
        assert_eq!(show.kind, ipc::PopupRequestKind::Ask);
        let wire = serde_json::to_value(&show.interaction).unwrap();
        let ask = show.interaction.ask().unwrap();
        assert_eq!(wire["request"]["async"], true);
        assert!(ask.r#async && ask.single && ask.select_only);
        assert!(ask.questions[0].message.is_empty());
        assert_eq!(ask.questions[0].predefined_options[0].text, "Received");
        assert_eq!(ask.message.files[0].path, "/report.md");
        assert_eq!(state.agents.snapshot()[0]["lastActivity"], before);
        assert!(!state.registry.waiting_for_session("session"));
    }

    #[tokio::test]
    async fn unavailable_storage_returns_an_error_without_a_delivery_receipt() {
        let directory = tempfile::tempdir().unwrap();
        let state = test_state(directory.path());
        let (reader, writer) = tokio::io::duplex(1024);
        let mut writer: Writer = Box::new(writer);
        assert!(finish_receipt(&mut writer, intercept(&state, &task(), None)).await);
        let mut reader = BufReader::new(reader);
        let Some(ServerMsg::Warn { text }) = ipc::read_msg(&mut reader).await.unwrap() else {
            panic!("expected a storage error");
        };
        assert!(text.contains("recovery storage is unavailable"));
        let Some(ServerMsg::Final { stdout, exit_code }) =
            ipc::read_msg(&mut reader).await.unwrap()
        else {
            panic!("expected an error result");
        };
        assert!(stdout.is_empty());
        assert_eq!(exit_code, 1);
    }
}
