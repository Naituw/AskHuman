//! A numbered Feishu command can use a verified, retained CLI registration.
//! Keep the shared transport plan and operation journal. Discovery, the
//! submission and confirmation all refer to one already-loaded thread.
use super::*;
use codex_cli::{CodexCliSend, SubmitOutcome};
use std::path::Path;

fn messenger_for_cli(
    state: &ServerState,
    row: &Value,
    effective: EffectiveState,
    verified: bool,
) -> Option<AgentMessenger> {
    let mut target = messenger_for_state(
        state,
        row,
        &LiveChats,
        &cached_chat,
        effective,
        |kind, sid| state.agent_controls.pending(kind, sid),
    )?;
    if target.kind != AgentKind::Codex || target.legacy_desktop {
        return None;
    }
    // Discovery covers all applicable profiles. The cached default socket
    // cannot establish ownership for a numbered operation.
    target.codex_cli = verified;
    target.native = false;
    target.rex &= !effective.wakes() && !verified;
    Some(target)
}

/// A cancelled task must never leave a pending operation blocking the thread.
/// The marker remains authoritative even if persisting a receipt fails.
pub(crate) struct Submission {
    state: Arc<ServerState>,
    id: String,
    settled: bool,
}

impl Submission {
    fn reserve(state: &Arc<ServerState>, operation: Operation) -> Result<Self, SubmitOutcome> {
        let id = operation.id.clone();
        let store = &state.agent_controls;
        if !matches!(store.existing(&id), Ok(None)) || store.begin(operation).is_err() {
            return Err(SubmitOutcome::Rejected);
        }
        Ok(Self {
            state: state.clone(),
            id,
            settled: false,
        })
    }

    fn save(&self, result: anyhow::Result<()>) {
        if let Err(error) = result {
            log(&format!("cannot save numbered delivery receipt: {error:#}"));
        }
    }

    fn reject(mut self) {
        self.save(self.state.agent_controls.reject(&self.id, "stateChanged"));
        self.settled = true;
    }

    pub(crate) fn accepted(&self) {
        self.save(self.state.agent_controls.finish(&self.id, "accepted", None));
    }

    pub(crate) fn finish(mut self, outcome: SubmitOutcome, turn: Option<String>) {
        let store = &self.state.agent_controls;
        let result = match outcome {
            SubmitOutcome::Started => store.finish(&self.id, "started", turn),
            SubmitOutcome::Interjected => store.confirm_mid_turn(&self.id),
            SubmitOutcome::Unknown => store.finish(&self.id, "unknown", None),
            _ => store.reject(&self.id, "stateChanged"),
        };
        self.save(result);
        self.settled = true;
    }
}

impl Drop for Submission {
    fn drop(&mut self) {
        if !self.settled {
            self.save(self.state.agent_controls.finish(&self.id, "unknown", None));
        }
    }
}

/// Invoked inside the CLI adapter, after its last read and before its one write.
/// The second check sees the same retained registration, including after expiry.
pub(crate) fn reserve_idle(
    state: &Arc<ServerState>,
    row: &Value,
    request: &MessageRequest,
    recheck: impl FnOnce() -> Result<(), SubmitOutcome>,
) -> Result<Submission, SubmitOutcome> {
    let target =
        messenger_for_cli(state, row, EffectiveState::Idle, true).ok_or(SubmitOutcome::Rejected)?;
    if !request.allow_wake
        || row["sessionId"] != request.session_id
        || target.can_send(&request.sender) != Ok(Transport::CodexCli)
    {
        return Err(SubmitOutcome::Rejected);
    }
    // Keep the original command in the journal. Earlier unread items keep
    // their own operation IDs and return to the queue on a cancelled wake.
    let operation = delivery_operation(request, Transport::CodexCli, "queued", true);
    let submission = Submission::reserve(state, operation)?;
    if let Err(reason) = recheck() {
        submission.reject();
        return Err(reason);
    }
    match state
        .agent_controls
        .dispatch_optional(&request.operation_id, None)
    {
        Ok(true) => Ok(submission),
        Ok(false) => {
            // Only a TurnStart that cancelled a still-queued operation
            // authorizes re-evaluating a working route.
            let cancelled = matches!(state.agent_controls.existing(&request.operation_id),
                Ok(Some(op)) if op.status == "rejected" && op.reason.as_deref() == Some("stateChanged"));
            drop(submission);
            Err(if cancelled {
                SubmitOutcome::Working
            } else {
                SubmitOutcome::Rejected
            })
        }
        Err(_) => Err(SubmitOutcome::Rejected),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkMode {
    Live,
    Hook,
    CancelledWake,
}

fn can_queue_after_refusal(adapter: Transport, reason: &str) -> bool {
    match adapter {
        Transport::Rex => !matches!(
            reason,
            "notWorking" | "stateChanged" | "terminalLeftover" | "controlUnknown"
        ),
        Transport::CodexCli => matches!(reason, "nativeUnavailable" | "hookOnly"),
        _ => false,
    }
}

pub(crate) enum Working<R> {
    Immediate(DeliveryOutcome),
    Queued(usize, R),
    Refused(String),
}

/// Only a verified running turn can be steered. An independent working CLI
/// can still use the upstream no-wake Rex route or an ordinary hook.
pub(crate) async fn working<R>(
    state: &Arc<ServerState>,
    request: &MessageRequest,
    row: &Value,
    running: Option<(&Path, &str)>,
    mode: WorkMode,
    current: impl Fn(Transport) -> bool,
    append: impl FnOnce() -> Result<(usize, R), String>,
) -> Result<Working<R>, SubmitOutcome> {
    use SubmitOutcome::{Rejected, Unknown};
    let sid = &request.session_id;
    let store = &state.agent_controls;
    let gate = store.send_gate.lock().await;
    if row["sessionId"] != *sid {
        return Err(Rejected);
    }
    let queued = || state.interject.has_pending_delivery(sid);
    let waiting = || {
        state
            .registry
            .waiting_for_agent(sid, Some(AgentKind::Codex))
    };
    let effective = if mode != WorkMode::Live || waiting() || queued() {
        EffectiveState::WaitingHuman
    } else {
        EffectiveState::Working
    };
    let target = messenger_for_cli(state, row, effective, running.is_some()).ok_or(Rejected)?;
    let mut plan = target.plan(&request.sender);
    let first = plan.next().ok_or(Rejected)?;
    if !current(first) {
        return Err(Rejected);
    }
    let hook = Transport::Lossless;
    let is_hook = first == hook;
    let operation = delivery_operation(
        request,
        first,
        if is_hook { "hookPending" } else { "steering" },
        false,
    );
    let mut submission = if mode == WorkMode::CancelledWake {
        store
            .interject_cancelled_cli_wake(operation)
            .map_err(|_| Rejected)?;
        Submission {
            state: state.clone(),
            id: request.operation_id.clone(),
            settled: false,
        }
    } else {
        Submission::reserve(state, operation)?
    };
    drop(gate);
    let id = &request.operation_id;
    if !is_hook {
        let outcome = match (first, running) {
            // The reservation may have waited on disk while a question
            // arrived. Fall back only before the first transport write.
            _ if waiting() || queued() => {
                store.reject(id, "hookOnly").map_err(|_| Unknown)?;
                DeliveryOutcome::rejected("hookOnly")
            }
            _ if !current(first) => {
                submission.reject();
                return Err(Rejected);
            }
            (Transport::CodexCli, Some((home, turn))) => {
                let before_write = || {
                    if waiting() || queued() {
                        Err("hookOnly")
                    } else if !current(first) {
                        Err("stateChanged")
                    } else {
                        Ok(())
                    }
                };
                match codex_cli::steer_working_turn(
                    home,
                    sid,
                    id,
                    &request.text,
                    turn,
                    before_write,
                )
                .await
                {
                    CodexCliSend::Delivered { .. } => {
                        submission.finish(SubmitOutcome::Interjected, None);
                        return Ok(Working::Immediate(DeliveryOutcome::Delivered {
                            tier: first.tier(),
                            transport: first.name(),
                            woke: false,
                            started_control: None,
                        }));
                    }
                    CodexCliSend::NotSent(reason) => {
                        store.reject(id, reason).map_err(|_| Unknown)?;
                        DeliveryOutcome::rejected(reason)
                    }
                    _ => return Err(Unknown),
                }
            }
            (Transport::Rex, None) => {
                let mode = DeliveryMode::WorkingSteerNoWake;
                match terminal_owner(state, &LiveChats, request, mode) {
                    Ok(pid) => {
                        let op = send_to_terminal(
                            state,
                            &LiveChats,
                            request,
                            pid,
                            &request.text,
                            mode,
                            || current(first) && !waiting() && !queued(),
                        )
                        .await
                        .map_err(|_| Unknown)?;
                        saved_outcome(state, &op)
                    }
                    Err(reason) => {
                        store.reject(id, reason).map_err(|_| Unknown)?;
                        DeliveryOutcome::rejected(reason)
                    }
                }
            }
            _ => {
                submission.reject();
                return Err(Rejected);
            }
        };
        submission.settled = true;
        match outcome {
            DeliveryOutcome::Rejected { reason }
                if can_queue_after_refusal(first, &reason)
                    && plan.next() == Some(hook)
                    && current(hook) =>
            {
                store
                    .fallback(id, hook, "hookPending")
                    .map_err(|_| Rejected)?;
                submission.settled = false;
            }
            DeliveryOutcome::Unknown { .. } => return Err(Unknown),
            other => return Ok(Working::Immediate(other)),
        }
    }
    if !current(hook) {
        submission.reject();
        return Err(Rejected);
    }
    match append() {
        Ok((count, receipt)) => {
            submission.save(store.finish(id, "hookQueued", None));
            submission.settled = true;
            broadcast_agents_state(state);
            Ok(Working::Queued(count, receipt))
        }
        Err(reason) => {
            submission.reject();
            Ok(Working::Refused(reason))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clean_non_submission_can_fall_back_to_a_hook() {
        for reason in [
            "terminalDraft",
            "terminalUnavailable",
            "terminalNotReady",
            "terminalRefusedText",
        ] {
            assert!(can_queue_after_refusal(Transport::Rex, reason));
        }
        for reason in [
            "terminalLeftover",
            "controlUnknown",
            "stateChanged",
            "notWorking",
        ] {
            assert!(!can_queue_after_refusal(Transport::Rex, reason));
            assert!(!can_queue_after_refusal(Transport::CodexCli, reason));
        }
        assert!(can_queue_after_refusal(Transport::CodexCli, "hookOnly"));
    }

    #[tokio::test]
    async fn a_local_start_during_reservation_uses_the_same_command_once() {
        for before_recheck in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path());
            let sid = "local-start";
            let row = json!({"kind":"codex", "sessionId":sid, "state":"idle"});
            let mut request = MessageRequest::new(
                AgentKind::Codex,
                sid,
                Sender::human("im:feishu"),
                "new input",
                vec![],
            );
            let result = reserve_idle(&state, &row, &request, || {
                assert!(state.agent_controls.pending(AgentKind::Codex, sid));
                state
                    .agent_controls
                    .cancel_unsubmitted(AgentKind::Codex, sid);
                if before_recheck {
                    Err(SubmitOutcome::Working)
                } else {
                    Ok(())
                }
            });
            assert!(matches!(result, Err(SubmitOutcome::Working)));
            request.allow_wake = false;
            let queue = || {
                working(
                    &state,
                    &request,
                    &row,
                    None,
                    WorkMode::CancelledWake,
                    |_| true,
                    || Ok((1, ())),
                )
            };
            assert!(matches!(queue().await, Ok(Working::Queued(1, ()))));
            assert!(matches!(queue().await, Err(SubmitOutcome::Rejected)));
            let op = state
                .agent_controls
                .existing(&request.operation_id)
                .unwrap()
                .unwrap();
            assert_eq!(op.status, "hookQueued");
            assert_eq!(op.transport, Some(Transport::Lossless));
            assert_eq!(op.text, "new input");
            assert!(!op.wakes && !op.pending());
        }
    }

    #[test]
    fn losing_a_dispatched_task_never_authorizes_another_write() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let sid = "interrupted";
        let row = json!({"kind":"codex", "sessionId":sid, "state":"idle"});
        let request = MessageRequest::new(
            AgentKind::Codex,
            sid,
            Sender::human("im:feishu"),
            "one",
            vec![],
        );
        let op = reserve_idle(&state, &row, &request, || Ok(())).unwrap();
        state
            .agent_controls
            .cancel_unsubmitted(AgentKind::Codex, sid);
        drop(op);
        let saved = state
            .agent_controls
            .existing(&request.operation_id)
            .unwrap()
            .unwrap();
        assert_eq!(saved.status, "unknown");
        assert!(!saved.pending());
        assert!(reserve_idle(&state, &row, &request, || Ok(())).is_err());
    }
}
