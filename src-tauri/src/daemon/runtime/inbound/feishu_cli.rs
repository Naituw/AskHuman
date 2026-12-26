//! A numbered Feishu command can reach the local CLI, but no generic composer can.
use super::super::agent_control::numbered::{self, Working};
use super::*;
use crate::agents::codex_cli::{self, SubmitOutcome, ThreadState};
use crate::agents::messenger::{MessageRequest, Sender, Transport};
use crate::development::session;
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

type Homes = Result<Vec<PathBuf>, SubmitOutcome>;

fn profile_roots(prepared: Option<PathBuf>, dev: bool, extra: impl FnOnce() -> Homes) -> Homes {
    if dev {
        return Ok(prepared.into_iter().collect());
    }
    let mut roots = vec![crate::paths::codex_dir()];
    for root in extra()? {
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    Ok(roots)
}

fn homes_for(sid: &str) -> Homes {
    let prepared = session::for_native(AgentKind::Codex, sid)
        .filter(|p| p.prepared && p.kind == AgentKind::Codex)
        .map(|p| p.directory);
    profile_roots(
        prepared,
        crate::dev_instance::is_dev_instance_context(),
        || {
            crate::integrations::agent_profiles::codex_roots_for_delivery()
                .map_err(|_| SubmitOutcome::Ambiguous)
        },
    )
}

fn is_cli(record: &Value) -> bool {
    record["kind"] == "codex" && !crate::codex_desktop::is_desktop_session(record)
}

// Queue-only Desktop installations may not have supplied a display marker.
pub(super) fn cli_target(record: &Value, desktop_queue: impl FnOnce(&str) -> bool) -> bool {
    is_cli(record) && !record["sessionId"].as_str().is_some_and(desktop_queue)
}

fn eligible(record: &Value) -> bool {
    is_cli(record)
        && matches!(record["state"].as_str(), Some("idle" | "ended" | "working"))
        && record["waitingRequestId"]
            .as_str()
            .is_none_or(str::is_empty)
}

fn waiting(state: &ServerState, sid: &str) -> bool {
    state
        .registry
        .waiting_for_agent(sid, Some(AgentKind::Codex))
        || state.agent_controls.pending(AgentKind::Codex, sid)
}

fn target(state: &ServerState, seq: u64) -> Option<Value> {
    let (snapshot, retired) = state.agents.feishu_snapshot();
    crate::autochannel::find_by_seq(&snapshot, seq)
        .cloned()
        .or_else(|| retired.into_iter().find(|r| r["seq"] == seq))
}

// The registry already checked the native binding. Queue management needs
// neither a server connection nor a turn. Limit it to this bot and sender.
pub(super) fn retired_queue_reply(
    state: &Arc<ServerState>,
    row: &Value,
    action: &MsgAction,
    config: &AppConfig,
    lang: Lang,
) -> Option<String> {
    if !status_binding_current(state, "feishu", config) {
        return None;
    }
    let sid = row["sessionId"].as_str()?;
    if !state.interject.recovery_available() {
        return Some(match lang {
            Lang::Zh => "无法读取待送达队列，请检查本机队列并重启 AskHuman。".into(),
            Lang::En => {
                "Cannot read pending messages. Check the local queue and restart AskHuman.".into()
            }
        });
    }
    let owner = feishu_queue_owner(config);
    match action {
        MsgAction::Inspect => Some(pending_text(
            state.interject.view_numbered_feishu(sid, &owner),
            lang,
        )),
        MsgAction::Withdraw => Some(
            match state.interject.withdraw_numbered_feishu(sid, &owner) {
                Ok(true) => {
                    broadcast_agents_state(state);
                    crate::i18n::tr(lang, "autoChannel.msgCleared").to_owned()
                }
                Ok(false) => crate::i18n::tr(lang, "autoChannel.msgNone").to_owned(),
                Err(_) => match lang {
                    Lang::Zh => "撤回失败，消息正在交付或无法保存待送达队列。".into(),
                    Lang::En => "Withdrawal failed. Delivery is in progress or the queue could not be saved.".into(),
                },
            },
        ),
        MsgAction::Send(_) => None,
    }
}

/// Only the status view changes. A registration revived in the ordinary list
/// takes precedence over a stale match from the retired set.
fn project(mut snapshot: Value, retired: Vec<Value>, available: &HashSet<String>) -> Value {
    let Some(records) = snapshot.as_array_mut() else {
        return snapshot;
    };
    let mut missing: HashMap<_, _> = retired
        .iter()
        .filter_map(|r| {
            let sid = r["sessionId"].as_str()?;
            available.contains(sid).then_some((sid, r))
        })
        .collect();
    for row in records.iter_mut().filter(|r| is_cli(r)) {
        let Some(sid) = row["sessionId"].as_str() else {
            continue;
        };
        let candidate = missing.remove(sid);
        if eligible(row)
            && match row["state"].as_str() {
                Some("working") => candidate.is_none() && available.contains(sid),
                Some("ended") => candidate.is_some_and(|r| row["seq"] == r["seq"]),
                _ => false,
            }
        {
            row["state"] = "idle".into();
            if let Some(record) = row.as_object_mut() {
                record.remove("currentTool");
            }
        }
    }
    for mut row in retired
        .iter()
        .filter(|r| {
            r["sessionId"]
                .as_str()
                .is_some_and(|sid| missing.contains_key(sid))
        })
        .cloned()
    {
        row["state"] = "idle".into();
        records.push(row);
    }
    snapshot
}

pub(super) async fn status(state: &ServerState) -> Value {
    status_with(state, |groups| lookup(state, groups)).await
}

type Candidates = HashMap<Vec<PathBuf>, Vec<String>>;
// Revalidate every displayed candidate after the whole batch has finished.
type Observations = HashMap<String, u64>;

async fn status_with<F: std::future::Future<Output = Observations>>(
    state: &ServerState,
    lookup: impl FnOnce(Candidates) -> F,
) -> Value {
    let (snapshot, retired) = state.agents.feishu_snapshot();
    let working = snapshot
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["state"] == "working" && eligible(r));
    let mut groups = Candidates::new();
    // System profiles are common to every entry. Dev bindings are per session.
    let system = std::cell::OnceCell::new();
    let isolated = crate::dev_instance::is_dev_instance_context();
    for row in retired.iter().chain(working) {
        let Some(sid) = row["sessionId"].as_str() else {
            continue;
        };
        if waiting(state, sid) {
            continue;
        }
        let homes = if isolated {
            homes_for(sid)
        } else {
            system.get_or_init(|| homes_for(sid)).clone()
        };
        let Ok(homes) = homes else { continue };
        if !homes.is_empty() {
            groups.entry(homes).or_default().push(sid.to_owned());
        }
    }
    let available = lookup(groups)
        .await
        .into_iter()
        .filter_map(|(sid, check)| {
            if waiting(state, &sid)
                || state.agents.codex_check_state(&sid, check) != Some(ThreadState::Idle)
            {
                return None;
            }
            Some(sid)
        })
        .collect();
    project(snapshot, retired, &available)
}

fn record_status(
    state: &ServerState,
    available: &mut Observations,
    sid: &str,
    check: Option<u64>,
    status: ThreadState,
    turn_id: Option<&str>,
) {
    // A new question suppresses display but cannot erase evidence of unload.
    let Some(check) = check else { return };
    if state.agents.record_codex_check(sid, check, status, turn_id)
        && status == ThreadState::Idle
        && !waiting(state, sid)
    {
        available.insert(sid.to_owned(), check);
    }
}

async fn lookup(state: &ServerState, groups: Candidates) -> Observations {
    let mut idle = Observations::new();
    for (homes, ids) in groups {
        codex_cli::inspect_threads(
            &homes,
            &ids,
            |sid| state.agents.begin_codex_check(sid),
            |sid, check, status, turn_id| {
                record_status(state, &mut idle, sid, check, status, turn_id)
            },
        )
        .await;
    }
    idle
}

fn operation_id(app: &str, sender: &str, id: &str) -> String {
    let scope = format!("feishu:{app}:{sender}");
    super::super::agent_control::operation_id(&scope, id)
}

fn marker(root: &Path, app: &str, sender: &str, id: &str) -> PathBuf {
    root.join(operation_id(app, sender, id))
}

// An event can be redelivered to another listener after a reconnect or a state
// transition. Reserve the original identity before any operation on the CLI or
// the interjection store. The private marker contains no text or raw identifier.
pub(super) fn claim(root: &Path, app: &str, sender: &str, id: &str) -> std::io::Result<bool> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    if id.trim().is_empty() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(root)?;
    match std::fs::OpenOptions::new()
        .write(true)
        .mode(0o600)
        .create_new(true)
        .open(marker(root, app, sender, id))
    {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

pub(super) fn authorized(event: &Value, config: &AppConfig) -> bool {
    let bot = &config.channels.feishu;
    bot.enabled
        && !bot.app_id.trim().is_empty()
        && !bot.open_id.trim().is_empty()
        && event["message"]["chat_type"] == "p2p"
        && event["message"]["message_type"] == "text"
        && event["sender"]["sender_id"]["open_id"] == bot.open_id.trim()
}

/// This decision is made before the only write. It cannot turn a transport
/// failure or a server rejection into a second attempt.
fn check_transition(observed: Option<ThreadState>, now_working: bool) -> Result<(), SubmitOutcome> {
    match observed {
        Some(ThreadState::Idle) => Ok(()),
        Some(ThreadState::Working) | None if now_working => Err(SubmitOutcome::Working),
        Some(state) => Err(work_refusal_reason(state)),
        None => Err(SubmitOutcome::Rejected),
    }
}

#[test]
fn a_local_turn_start_before_submission_uses_the_working_path() {
    assert_eq!(check_transition(None, true), Err(SubmitOutcome::Working));
    assert_eq!(check_transition(Some(ThreadState::Idle), true), Ok(()));
    assert_eq!(check_transition(None, false), Err(SubmitOutcome::Rejected));
    for state in [ThreadState::Mismatched, ThreadState::Unloaded] {
        assert_eq!(
            check_transition(Some(state), true),
            Err(SubmitOutcome::Unloaded)
        );
    }
    for state in [
        ThreadState::Unverified,
        ThreadState::HistoryUnavailable,
        ThreadState::Ambiguous,
    ] {
        for working in [true, false] {
            assert!(matches!(
                check_transition(Some(state), working),
                Err(SubmitOutcome::Unavailable | SubmitOutcome::Ambiguous)
            ));
        }
    }
}

pub(super) enum Handled {
    Other,
    Silent,
    Reply(String, Option<QueuedReceipt>),
    Idle(SubmitOutcome),
}

pub(super) async fn dispatch(
    state: &Arc<ServerState>,
    config: &AppConfig,
    event: &Value,
    seq: u64,
    body: &str,
    lang: Lang,
    claims: &Path,
) -> Handled {
    dispatch_in(state, config, event, seq, body, lang, (claims, homes_for)).await
}

async fn dispatch_in(
    state: &Arc<ServerState>,
    config: &AppConfig,
    event: &Value,
    seq: u64,
    body: &str,
    lang: Lang,
    (claims, profiles): (&Path, impl Fn(&str) -> Homes),
) -> Handled {
    let still_authorized = || super::feishu_command_current(state, config, event);
    if !still_authorized() {
        return Handled::Silent;
    }
    let bot = &config.channels.feishu;
    let id = event["message"]["message_id"].as_str().unwrap_or_default();
    // Even a failed lookup or a different agent must not allow the same
    // event to acquire a new meaning after a number is assigned again.
    match claim(claims, bot.app_id.trim(), bot.open_id.trim(), id) {
        Ok(true) => {}
        Ok(false) => return Handled::Silent,
        Err(_) => {
            let text = match lang {
                Lang::Zh => "消息未发送，无法确认飞书消息编号是否已处理。".into(),
                Lang::En => "Message not sent. Could not verify the Feishu message ID.".into(),
            };
            return Handled::Reply(text, None);
        }
    }

    let Some(record) = target(state, seq) else {
        let reason = crate::i18n::tr(lang, "autoChannel.statusDetailNotFound")
            .replace("{id}", &seq.to_string())
            .replace("{p}", "/");
        let text = match lang {
            Lang::Zh => format!("消息未发送。{reason}"),
            Lang::En => format!("Message not sent. {reason}"),
        };
        return Handled::Reply(text, None);
    };
    if !cli_target(&record, crate::codex_desktop::queue_send_available) {
        return Handled::Other;
    }
    let Some(sid) = record["sessionId"].as_str().filter(|s| !s.is_empty()) else {
        return Handled::Reply(receipt(SubmitOutcome::Rejected, lang), None);
    };

    // Neither direct submission nor an append can prove order without
    // the previous queue. Keep unrelated destinations on their usual path.
    if !state.interject.recovery_available() {
        let text = match lang {
            Lang::Zh => "消息未发送。无法读取待送达队列，请检查本机队列并重启 AskHuman。",
            Lang::En => "Message not sent. Check the unreadable local queue and restart AskHuman.",
        };
        return Handled::Reply(text.to_owned(), None);
    }

    let command = |allow_wake| {
        let mut request = MessageRequest::new(
            AgentKind::Codex,
            sid,
            Sender::Human {
                surface: "im:feishu".into(),
                receipt_channel: Some("feishu".into()),
            },
            body,
            vec![],
        );
        request.operation_id = operation_id(bot.app_id.trim(), bot.open_id.trim(), id);
        request.allow_wake = allow_wake;
        request
    };
    let request = command(true);
    let message = &request;
    let roots = &profiles;
    // Resolve the number again on each check, including after asynchronous discovery.
    let current_cli = |waking: bool| {
        target(state, seq).filter(|row| {
            row["sessionId"] == sid
                && (!waking || eligible(row))
                && cli_target(row, crate::codex_desktop::queue_send_available)
        })
    };
    struct ObservedWork {
        check_id: u64,
        turn_id: String,
        home: PathBuf,
        profiles: Vec<PathBuf>,
    }
    let working = |observed: Option<ObservedWork>, mode: numbered::WorkMode| async move {
        let Ok(_guard) = state.begin_feishu_request("feishu") else {
            return Handled::Silent;
        };
        if !still_authorized() {
            return Handled::Silent;
        }
        let Some(current) = current_cli(false) else {
            return Handled::Idle(SubmitOutcome::Rejected);
        };
        let observed = observed.as_ref();
        let check = observed.map(|work| (work.check_id, work.turn_id.as_str()));
        let running = observed.map(|work| (work.home.as_path(), work.turn_id.as_str()));
        let valid = |transport| {
            observed.is_none_or(|work| roots(sid).as_ref() == Ok(&work.profiles))
                && still_authorized()
                && (state
                    .agents
                    .with_codex_native_work(sid, check, || ())
                    .is_ok()
                    || (transport == Transport::Lossless
                        && state.registry.waiting_on_known_agent(sid, AgentKind::Codex)
                        && state.agents.with_waiting_codex(sid, check, || ()).is_ok()))
                && current_cli(false).is_some()
        };
        let append = || {
            QueuedReceipt::append(
                state,
                sid,
                body,
                (&feishu_queue_owner(config), &message.operation_id),
                lang,
                check,
                still_authorized,
            )
        };
        let steer = command(false);
        match numbered::working(state, &steer, &current, running, mode, valid, append).await {
            Ok(Working::Immediate(sent)) => Handled::Reply(msg_receipt(sent, lang), None),
            Ok(Working::Queued(count, receipt)) => {
                let text = crate::i18n::tr(lang, "autoChannel.msgQueued")
                    .replace("{n}", &count.to_string());
                Handled::Reply(text, Some(receipt))
            }
            Ok(Working::Refused(reason)) => Handled::Reply(reason, None),
            Err(reason) => Handled::Reply(receipt(reason, lang), None),
        }
    };
    let was_working = record["state"] == "working";
    if !eligible(&record) || waiting(state, sid) {
        return if was_working
            || (record["state"] == "idle"
                && state.registry.waiting_on_known_agent(sid, AgentKind::Codex))
        {
            working(None, numbered::WorkMode::Hook).await
        } else {
            Handled::Idle(SubmitOutcome::Rejected)
        };
    }
    let homes = match profiles(sid) {
        Ok(homes) => homes,
        Err(reason) => return Handled::Idle(reason),
    };
    // An owner was found even if its first metadata read fails. Do not
    // interpret that failure as a missing service and fall back to queueing.
    let mut observed_owner = false;
    let mut selected_home = None;
    let begin = |home: Option<&Path>| {
        observed_owner = true;
        selected_home = home.map(Path::to_path_buf);
        state.agents.begin_codex_check(sid)
    };
    let validate_target = |reserved: bool, waking: bool| {
        let current_homes = profiles(sid);
        let current = current_cli(waking).ok_or(SubmitOutcome::Rejected)?;
        if current_homes? != homes
            || (waking
                && state
                    .registry
                    .waiting_for_agent(sid, Some(AgentKind::Codex)))
            || (!reserved && state.agent_controls.pending(AgentKind::Codex, sid))
            || !still_authorized()
        {
            return Err(SubmitOutcome::Rejected);
        }
        Ok(current)
    };
    let mut running_turn = None;
    let observe = |check: Option<u64>, status, turn_id: Option<&str>| {
        // The read supersedes work reported before it, including during discovery.
        // New work during the read invalidates its check and keeps the working path.
        let accepted =
            check.filter(|id| state.agents.record_codex_check(sid, *id, status, turn_id));
        if let (ThreadState::Working, Some(turn)) = (status, turn_id) {
            // A new hook can supersede this check. Only its normal working
            // registration may then authorize an interjection.
            running_turn = accepted.map(|id| (id, turn.to_owned()));
        }
        Ok(())
    };

    // A prior turn can finish after its last tool and leave unread input. Only
    // claim it once the server has proved that direct submission is eligible.
    let mut older = None;
    let mut blocked = false;
    let mut operation = None;
    let mut cancelled_wake = false;
    let prepare = |check: Option<u64>, text: &str| {
        let prefix = state
            .interject
            .reserve_idle_feishu(sid, &feishu_queue_owner(config))
            .map_err(|()| {
                blocked = true;
                SubmitOutcome::Rejected
            })?;
        // Even an empty queue can wait behind another session's checkpoint.
        let revalidate = |reserved| {
            let current = validate_target(reserved, true)?;
            let observed = check.and_then(|id| state.agents.codex_check_state(sid, id));
            check_transition(observed, current["state"] == "working")?;
            Ok(current)
        };
        let current = revalidate(false)?;
        let text = match prefix.batch() {
            Some(batch) => crate::agents::interject::InterjectStore::merge_text(batch, text),
            None => text.to_owned(),
        };
        let reservation =
            numbered::reserve_idle(state, &current, &request, || revalidate(true).map(|_| ()));
        cancelled_wake = matches!(reservation, Err(SubmitOutcome::Working));
        operation = Some(reservation?);
        // The journal has crossed its cancellation boundary. Keep the old
        // input durable through all earlier discovery and eligibility checks.
        prefix.checkpoint().map_err(|_| {
            blocked = true;
            SubmitOutcome::Rejected
        })?;
        older = Some(prefix);
        // Both journal dispatch and the queue checkpoint can wait on disk.
        // Recheck after both, while the adapter still has not written a byte.
        if let Err(reason) = revalidate(true) {
            cancelled_wake = reason == SubmitOutcome::Working;
            return Err(reason);
        }
        Ok(text)
    };
    let submission = codex_cli::submit_idle(
        &homes,
        sid,
        &request.operation_id,
        body,
        begin,
        observe,
        prepare,
    )
    .await;
    let mut read = None;
    let queue_changed = older
        .as_ref()
        .is_some_and(|prefix| prefix.batch().is_some());
    if let Some(prefix) = older {
        match &submission {
            Ok(_) => {
                if let Some(batch) = prefix.batch() {
                    // Only confirmed consumption earns the previous queued receipt.
                    let (_, receipts) = take_with_receipts(state, sid, || ());
                    let targets = batch.read_receipts(vec!["feishu".into()]);
                    read = Some((state.clone(), sid.to_owned(), targets, receipts));
                }
            }
            Err(SubmitOutcome::Unknown) => {}
            Err(_) => {
                if let Err(error) = prefix.restore() {
                    log(&format!(
                        "cannot restore cancelled numbered input: {error:#}"
                    ));
                    drop(operation.take());
                    broadcast_agents_state(state);
                    let warning = match lang {
                        Lang::Zh => "消息未发送。无法确认较早的消息已保存，请在重启前检查原会话的队列。",
                        Lang::En => "Message not sent. Could not verify that earlier input was saved. Check the original queue before restarting.",
                    };
                    return Handled::Reply(warning.into(), None);
                }
            }
        }
    }
    // Restore earlier input before recording a definitive rejection. If
    // restoration failed, the operation above was left unknown instead.
    if let Err(reason) = &submission {
        if let Some(operation) = operation.take() {
            operation.finish(*reason, None);
        }
    }
    if queue_changed {
        broadcast_agents_state(state);
    }
    if blocked {
        let text = match lang {
            Lang::Zh => "消息未发送。原会话还有无法合并或正在交付的消息。",
            Lang::En => {
                "Message not sent. An earlier input is still being delivered or cannot be combined."
            }
        };
        return Handled::Reply(text.to_owned(), None);
    }
    let result = match submission {
        Ok(pending) => {
            // Keep submission ordered, but leave the listener free for other commands.
            // Finish the provisional send before delivering the verified result.
            let Some(operation) = operation else {
                return Handled::Idle(SubmitOutcome::Unknown);
            };
            operation.accepted();
            let config = config.clone();
            let state = state.clone();
            let Ok(request) = state.begin_feishu_request("feishu") else {
                return Handled::Silent;
            };
            tokio::spawn(async move {
                let _request = request;
                let turn_id = pending.turn_id().to_owned();
                let notice = async {
                    if status_binding_current(&state, "feishu", &config) {
                        send_receipt(&config, IdleReceipt::Submitted, lang).await;
                    }
                };
                let (_, outcome) = tokio::join!(notice, pending.confirm());
                operation.finish(outcome, Some(turn_id));
                if !status_binding_current(&state, "feishu", &config) {
                    return;
                }
                send_idle_receipt(&config, outcome, lang).await;
                if let Some((state, sid, targets, receipts)) = read {
                    if matches!(outcome, SubmitOutcome::Started | SubmitOutcome::Interjected) {
                        spawn_read_receipts(&state, &sid, targets, receipts);
                    }
                }
            });
            return Handled::Silent;
        }
        Err(outcome) => outcome,
    };
    if let (SubmitOutcome::Working, Some((check_id, turn_id))) = (result, running_turn) {
        // A human gate that appeared during the history read changes the
        // working plan to hook-only. It only vetoes the wake path.
        if let Err(reason) = validate_target(false, false) {
            return Handled::Idle(reason);
        }
        let Some(home) = selected_home else {
            return Handled::Idle(SubmitOutcome::Rejected);
        };
        return working(
            Some(ObservedWork {
                check_id,
                turn_id,
                home,
                profiles: homes,
            }),
            numbered::WorkMode::Live,
        )
        .await;
    }
    // An independent working CLI may never have appeared on a shared service.
    // A missing service cannot revive an already disproved working registration.
    let unobserved = was_working
        && !observed_owner
        && matches!(
            result,
            SubmitOutcome::Unavailable | SubmitOutcome::NotListed
        );
    if result == SubmitOutcome::Working || unobserved {
        match state.agents.with_codex_work(sid, || ()) {
            Ok(())
                if target(state, seq).is_some_and(|r| {
                    is_cli(&r) && r["sessionId"] == sid && r["state"] == "working"
                }) =>
            {
                let mode = if cancelled_wake {
                    numbered::WorkMode::CancelledWake
                } else if observed_owner {
                    numbered::WorkMode::Hook
                } else {
                    numbered::WorkMode::Live
                };
                return working(None, mode).await;
            }
            Err(ThreadState::Mismatched | ThreadState::Unloaded)
                if result == SubmitOutcome::Working =>
            {
                return Handled::Idle(SubmitOutcome::Unloaded);
            }
            _ => {}
        }
    }
    Handled::Idle(match result {
        SubmitOutcome::NotListed => SubmitOutcome::Unloaded,
        outcome => outcome,
    })
}

enum IdleReceipt {
    Submitted,
    Final(SubmitOutcome),
}

impl IdleReceipt {
    fn details(self, lang: Lang) -> (String, String) {
        match self {
            Self::Submitted => {
                let text = match lang {
                    Lang::Zh => "消息已提交，正在确认送达情况。",
                    Lang::En => "Message submitted. Checking delivery.",
                };
                ("Submitted".into(), text.into())
            }
            Self::Final(outcome) => (format!("{outcome:?}"), receipt(outcome, lang)),
        }
    }
}

pub(super) async fn send_idle_receipt(config: &AppConfig, outcome: SubmitOutcome, lang: Lang) {
    send_receipt(config, IdleReceipt::Final(outcome), lang).await;
}

/// Only a receipt crosses this boundary. A failed receipt must never
/// re-enter dispatch, submit another turn or append an interjection.
async fn send_receipt(config: &AppConfig, stage: IdleReceipt, lang: Lang) {
    use crate::feishu::client::{receipt_failure_kind, FeishuClient};

    let started = std::time::Instant::now();
    let (outcome, text) = stage.details(lang);
    // Each call creates a fresh UUID. Only retries of that same receipt reuse it.
    let result = match FeishuClient::new(&config.channels.feishu) {
        Ok(client) => client.send_cli_receipt(&text).await,
        Err(error) => Err(error),
    };
    let delivery = match &result {
        Ok(id) if id.is_empty() => "no-message-id",
        Ok(_) => "accepted",
        Err(error) => receipt_failure_kind(error),
    };
    log(&format!(
        "feishu CLI receipt: outcome={outcome} delivery={delivery} elapsed_ms={}",
        started.elapsed().as_millis()
    ));
}

fn work_refusal_reason(state: ThreadState) -> SubmitOutcome {
    match state {
        ThreadState::Mismatched | ThreadState::Unloaded => SubmitOutcome::Unloaded,
        ThreadState::Unverified | ThreadState::HistoryUnavailable => SubmitOutcome::Unavailable,
        ThreadState::Ambiguous => SubmitOutcome::Ambiguous,
        ThreadState::Idle | ThreadState::Working => SubmitOutcome::Rejected,
    }
}

pub(super) fn work_refusal(state: ThreadState, lang: Lang) -> String {
    receipt(work_refusal_reason(state), lang)
}

fn receipt(outcome: SubmitOutcome, lang: Lang) -> String {
    let (zh, en) = match outcome {
        SubmitOutcome::Started => ("消息已在原 Codex CLI 会话中开启新一轮对话。", "Your message started a new turn in the original Codex CLI conversation."),
        SubmitOutcome::Interjected => ("原会话已有新一轮对话，消息已作为插话送达。", "Your message was delivered as an interjection to the turn already in progress."),
        SubmitOutcome::Unknown => ("无法确认消息是否已送达。再次发送前，请先查看原 Codex CLI 会话。", "Delivery could not be confirmed. Check the original Codex CLI conversation before sending again."),
        SubmitOutcome::Unavailable => ("消息未发送，无法连接原 Codex CLI 服务或查询会话。", "Message not sent. The original Codex CLI service could not be reached or queried."),
        SubmitOutcome::Ambiguous => ("消息未发送，无法唯一确定原 Codex CLI 会话所在的服务。", "Message not sent. Could not determine which service owns the original Codex CLI session."),
        SubmitOutcome::NotListed | SubmitOutcome::Unloaded => ("消息未发送，原 Codex CLI 会话未加载或不可用。", "Message not sent. The original Codex CLI conversation is unloaded or unavailable."),
        SubmitOutcome::Working | SubmitOutcome::Rejected => ("消息未发送，原 Codex CLI 会话当前无法开启新一轮对话。", "Message not sent. The original Codex CLI conversation cannot start a turn right now."),
    };
    match lang {
        Lang::Zh => zh,
        Lang::En => en,
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::interject::{PollOutcome, QueueScope};
    use crate::autochannel::{classify, find_by_seq, Command, Parsed};
    use serde_json::json;

    // No inbound test may connect to the operator's Codex server.
    async fn dispatch(
        state: &Arc<ServerState>,
        config: &AppConfig,
        event: &Value,
        seq: u64,
        body: &str,
        lang: Lang,
        claims: &Path,
    ) -> Handled {
        dispatch_in(
            state,
            config,
            event,
            seq,
            body,
            lang,
            (claims, |_: &str| Ok(Vec::new())),
        )
        .await
    }

    fn observed(
        state: &ServerState,
        sid: &str,
        check: Option<u64>,
        status: ThreadState,
    ) -> Observations {
        let mut idle = Observations::new();
        record_status(state, &mut idle, sid, check, status, None);
        idle
    }

    #[tokio::test]
    async fn losing_a_verified_idle_thread_does_not_enqueue_against_a_stale_label() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let (home, server, sid) = codex_cli::missing_target_fixture(false);
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let view = status_with(&state, |_| async {
            let check = state.agents.begin_codex_check(sid);
            observed(&state, sid, check, ThreadState::Idle)
        })
        .await;
        assert_eq!(view[0]["state"], "idle");
        assert_eq!(state.agents.snapshot()[0]["state"], "working");
        let result = dispatch_in(
            &state,
            &config,
            &event("lost"),
            1,
            "hello",
            Lang::En,
            (dir.path(), |_: &str| Ok(vec![home.path().to_owned()])),
        )
        .await;
        server.await.unwrap();
        assert!(matches!(result, Handled::Idle(SubmitOutcome::Unloaded)));
        let unavailable = dispatch(
            &state,
            &config,
            &event("offline"),
            1,
            "hello",
            Lang::En,
            dir.path(),
        )
        .await;
        assert!(matches!(
            unavailable,
            Handled::Idle(SubmitOutcome::Unavailable)
        ));
        assert_eq!(state.interject.pending_count(sid), 0);

        // A fresh working report, even within the same second, supersedes the observation.
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let current = dispatch(
            &state,
            &config,
            &event("active"),
            1,
            "hello",
            Lang::En,
            dir.path(),
        )
        .await;
        assert!(matches!(current, Handled::Reply(..)));
        assert_eq!(state.interject.pending_count(sid), 1);
    }

    #[test]
    fn confirmed_idle_does_not_report_an_old_tool_as_running() {
        let snapshot = json!([{
            "kind": "codex", "state": "working", "sessionId": "stale",
            "seq": 1, "currentTool": {"name":"Read", "at": 1}
        }]);
        let view = project(
            snapshot.clone(),
            vec![],
            &HashSet::from(["stale".to_owned()]),
        );
        assert_eq!(view[0]["state"], "idle");
        assert!(view[0]["currentTool"].is_null());
        assert_eq!(snapshot[0]["currentTool"]["name"], "Read");
    }

    async fn check_incomplete_history(status_first: bool, malformed: bool) {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let (home, server, sid) = codex_cli::incomplete_idle_fixture(malformed);
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let homes = vec![home.path().to_owned()];
        if status_first {
            let ids = [sid.to_owned()];
            let mut rows = Observations::new();
            codex_cli::inspect_threads(
                &homes,
                &ids,
                |id| state.agents.begin_codex_check(id),
                |id, check, status, turn_id| {
                    record_status(&state, &mut rows, id, check, status, turn_id)
                },
            )
            .await;
            assert!(rows.is_empty());
        } else {
            let result = dispatch_in(
                &state,
                &config,
                &event("incomplete"),
                1,
                "hello",
                Lang::En,
                (dir.path(), |_: &str| Ok(homes.clone())),
            )
            .await;
            assert_eq!(state.interject.pending_count(sid), 0);
            assert!(matches!(
                result,
                Handled::Idle(SubmitOutcome::Unavailable | SubmitOutcome::Rejected)
            ));
        }
        server.await.unwrap();
        let send = |id| {
            let (state, config, claims) = (&state, &config, dir.path());
            async move { dispatch(state, config, &event(id), 1, "hello", Lang::En, claims).await }
        };
        let later = send("offline").await;
        assert_eq!(state.interject.pending_count(sid), 0);
        assert!(matches!(later, Handled::Idle(SubmitOutcome::Unavailable)));
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        assert!(matches!(send("new-work").await, Handled::Reply(..)));
        assert_eq!(state.interject.pending_count(sid), 1);
    }

    #[tokio::test]
    async fn loss_of_history_after_idle_metadata_cannot_queue_against_stale_work() {
        check_incomplete_history(false, false).await;
    }

    #[tokio::test]
    async fn malformed_history_after_idle_metadata_blocks_later_fallback() {
        check_incomplete_history(false, true).await;
    }

    #[tokio::test]
    async fn incomplete_history_during_status_blocks_stale_work_without_showing_idle() {
        check_incomplete_history(true, false).await;
        check_incomplete_history(true, true).await;
    }

    #[tokio::test]
    async fn ending_during_an_idle_check_preserves_the_loaded_target() {
        for end in [LifecycleEvent::TurnEnd, LifecycleEvent::SessionEnd] {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path());
            let config = configured(&state);
            let (home, server, sid, body) = codex_cli::idle_target_fixture();
            state
                .agents
                .upsert_working(AgentKind::Codex, sid, None, None);
            let first = std::cell::Cell::new(true);
            let profiles = |_: &str| {
                if !first.replace(false) {
                    state
                        .agents
                        .apply_event(AgentKind::Codex, end, sid, None, None, now_secs());
                }
                Ok(vec![home.path().to_owned()])
            };
            let result = dispatch_in(
                &state,
                &config,
                &event("ending"),
                1,
                body,
                Lang::En,
                (dir.path(), profiles),
            )
            .await;
            assert!(matches!(result, Handled::Silent));
            server.await.unwrap();
            assert_eq!(state.interject.pending_count(sid), 0);
        }
    }

    #[tokio::test]
    async fn ending_during_status_preserves_the_available_number() {
        for end in [LifecycleEvent::SessionEnd, LifecycleEvent::TurnEnd] {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path());
            let sid = "closing";
            state
                .agents
                .upsert_working(AgentKind::Codex, sid, None, None);
            let view = status_with(&state, |_| async {
                let check = state.agents.begin_codex_check(sid);
                state
                    .agents
                    .apply_event(AgentKind::Codex, end, sid, None, None, now_secs());
                observed(&state, sid, check, ThreadState::Idle)
            })
            .await;
            assert_eq!(view[0]["seq"], 1);
            assert_eq!(view[0]["state"], "idle");
            assert_eq!(target(&state, 1).unwrap()["sessionId"], sid);
        }
    }

    #[tokio::test]
    async fn explicit_not_loaded_never_falls_through_to_a_working_queue() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let (home, server, sid) = codex_cli::missing_target_fixture(true);
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let result = dispatch_in(
            &state,
            &config,
            &event("unloaded"),
            1,
            "hello",
            Lang::En,
            (dir.path(), |_: &str| Ok(vec![home.path().to_owned()])),
        )
        .await;
        server.await.unwrap();
        assert!(matches!(result, Handled::Idle(SubmitOutcome::Unloaded)));
        assert_eq!(state.interject.pending_count(sid), 0);
    }

    async fn check_unload_across_commands(status_first: bool) {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let (home, server, sid) = codex_cli::missing_target_fixture(true);
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        if status_first {
            let groups = HashMap::from([(vec![home.path().to_owned()], vec![sid.to_owned()])]);
            status_with(&state, |_| lookup(&state, groups)).await;
        } else {
            let result = dispatch_in(
                &state,
                &config,
                &event("first"),
                1,
                "hello",
                Lang::En,
                (dir.path(), |_: &str| Ok(vec![home.path().to_owned()])),
            )
            .await;
            assert!(matches!(result, Handled::Idle(SubmitOutcome::Unloaded)));
        }
        server.await.unwrap();
        let (other, service, _) = codex_cli::missing_target_fixture(false);
        let missing = dispatch_in(
            &state,
            &config,
            &event("absent"),
            1,
            "hello",
            Lang::En,
            (dir.path(), |_: &str| Ok(vec![other.path().to_owned()])),
        )
        .await;
        service.await.unwrap();
        let offline = dispatch(
            &state,
            &config,
            &event("offline"),
            1,
            "hello",
            Lang::En,
            dir.path(),
        )
        .await;
        assert_eq!(state.interject.pending_count(sid), 0);
        assert!(matches!(missing, Handled::Idle(SubmitOutcome::Unloaded)));
        assert!(matches!(offline, Handled::Idle(SubmitOutcome::Unavailable)));

        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let fresh = dispatch(
            &state,
            &config,
            &event("new"),
            1,
            "hello",
            Lang::En,
            dir.path(),
        )
        .await;
        assert!(matches!(fresh, Handled::Reply(..)));
        assert_eq!(state.interject.pending_count(sid), 1);
    }

    #[tokio::test]
    async fn explicit_unload_in_status_blocks_later_stale_delivery() {
        check_unload_across_commands(true).await;
    }

    #[tokio::test]
    async fn explicit_unload_in_dispatch_blocks_later_stale_delivery() {
        check_unload_across_commands(false).await;
    }

    async fn overlapping_status(sibling_first: bool) {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let sid = "cli";
        for name in [sid, "sibling"] {
            state
                .agents
                .upsert_working(AgentKind::Codex, name, None, None);
        }
        let ids = if sibling_first {
            ["sibling", sid]
        } else {
            [sid, "sibling"]
        };
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let (home, server) = codex_cli::paused_unload_fixture(&ids, barrier.clone());
        let groups =
            HashMap::from([(vec![home.path().to_owned()], ids.map(String::from).to_vec())]);
        let view = status_with(&state, |_| lookup(&state, groups));
        let message = event("offline");
        let offline = || dispatch(&state, &config, &message, 1, "hello", Lang::En, dir.path());
        let during = async {
            barrier.wait().await;
            let receipt = if sibling_first {
                let (active, service, _) = codex_cli::active_target_fixture();
                let concurrent =
                    HashMap::from([(vec![active.path().to_owned()], vec![sid.to_owned()])]);
                status_with(&state, |_| lookup(&state, concurrent)).await;
                service.await.unwrap();
                None
            } else {
                Some(offline().await)
            };
            barrier.wait().await;
            receipt
        };
        let (_, receipt) = tokio::join!(view, during);
        server.await.unwrap();
        let result = match receipt {
            Some(result) => result,
            None => offline().await,
        };
        assert_eq!(state.interject.pending_count(sid), 0);
        assert!(matches!(result, Handled::Idle(SubmitOutcome::Unavailable)));
    }

    #[tokio::test]
    async fn status_publishes_unloading_before_the_next_thread_read() {
        overlapping_status(false).await;
    }

    #[tokio::test]
    async fn status_orders_each_read_after_any_wait_for_other_threads() {
        overlapping_status(true).await;
    }

    #[tokio::test]
    async fn a_send_checks_work_after_enumerating_the_loaded_threads() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let sid = "cli";
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let (home, server) = codex_cli::paused_unload_fixture(&[sid], barrier.clone());
        let message = event("first");
        let first = dispatch_in(
            &state,
            &config,
            &message,
            1,
            "hello",
            Lang::En,
            (dir.path(), |_: &str| Ok(vec![home.path().to_owned()])),
        );
        let concurrent = async {
            barrier.wait().await;
            let (active, service, _) = codex_cli::active_target_fixture();
            let groups = HashMap::from([(vec![active.path().to_owned()], vec![sid.to_owned()])]);
            status_with(&state, |_| lookup(&state, groups)).await;
            service.await.unwrap();
            barrier.wait().await;
        };
        let (result, ()) = tokio::join!(first, concurrent);
        server.await.unwrap();
        assert!(matches!(result, Handled::Idle(SubmitOutcome::Unloaded)));
        let later = dispatch(
            &state,
            &config,
            &event("later"),
            1,
            "hello",
            Lang::En,
            dir.path(),
        )
        .await;
        assert_eq!(state.interject.pending_count(sid), 0);
        assert!(matches!(later, Handled::Idle(SubmitOutcome::Unavailable)));
    }

    #[tokio::test]
    async fn a_finished_turn_read_after_a_work_report_can_still_start() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let (home, server, sid, body) = codex_cli::idle_target_fixture();
        state.agents.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnEnd,
            sid,
            None,
            None,
            now_secs(),
        );
        let first = std::cell::Cell::new(true);
        let profiles = |_: &str| {
            if first.replace(false) {
                state.agents.apply_event(
                    AgentKind::Codex,
                    LifecycleEvent::TurnStart,
                    sid,
                    None,
                    None,
                    now_secs(),
                );
            }
            Ok(vec![home.path().to_owned()])
        };
        let result = dispatch_in(
            &state,
            &config,
            &event("after-work"),
            1,
            body,
            Lang::En,
            (dir.path(), profiles),
        )
        .await;
        assert_eq!(state.interject.pending_count(sid), 0);
        assert!(matches!(result, Handled::Silent));
        server.await.unwrap();
    }

    fn retire(state: &ServerState, sid: &str) {
        state.agents.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnEnd,
            sid,
            None,
            None,
            now_secs() - 7200,
        );
        assert!(state.agents.ttl_sweep(&mut Vec::new()));
        assert_eq!(target(state, 1).unwrap()["state"], "ended");
    }

    #[tokio::test]
    async fn a_queued_read_keeps_the_retired_number_and_original_sender() {
        for rebind in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path());
            let config = configured(&state);
            let sid = "retired";
            retire(&state, sid);
            state
                .interject
                .append_feishu(sid, "first", &feishu_queue_owner(&config));
            for i in 0..20 {
                state.agents.apply_event(
                    AgentKind::Claude,
                    LifecycleEvent::SessionEnd,
                    &format!("later-{i}"),
                    None,
                    None,
                    0,
                );
            }
            assert!(find_agent_by_session(&state.agents.snapshot(), sid).is_none());
            assert!(!state.agents.prune_interjections(&state.interject));
            let PollOutcome::Message {
                delivery,
                receipt_channels,
            } = state.interject.poll_codex(sid)
            else {
                panic!("retirement must preserve the pending message")
            };
            let reads = std::sync::Mutex::new(Vec::new());
            let (queued, pending) = tokio::sync::watch::channel(());
            let mut read = Box::pin(read_receipts(
                &state,
                sid,
                delivery.read_receipts(receipt_channels),
                vec![pending],
                async |channel: &str, to: &AppConfig, text: &str| {
                    assert_eq!(channel, "feishu");
                    assert_eq!(to.channels.feishu.open_id, config.channels.feishu.open_id);
                    reads.lock().unwrap().push(text.to_owned());
                    Ok(())
                },
            ));
            assert!(!receipt_ready(read.as_mut()));
            if rebind {
                state.config.lock().unwrap().channels.feishu.open_id = "other".into();
            }
            drop(queued);
            read.await;
            if rebind {
                assert!(reads.lock().unwrap().is_empty());
            } else {
                let expected = crate::i18n::tr(Lang::current(), "autoChannel.msgReadReceipt")
                    .replace("{id}", "1");
                assert_eq!(*reads.lock().unwrap(), [expected]);
            }
        }
    }

    #[tokio::test]
    async fn a_rebound_sender_gets_a_read_only_for_their_unnumbered_feishu_input() {
        for extra in [None, Some("slack"), Some("feishu")] {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path());
            let config = configured(&state);
            let sid = "working";
            state
                .agents
                .upsert_working(AgentKind::Codex, sid, None, None);
            state
                .interject
                .append_feishu(sid, "numbered", &feishu_queue_owner(&config));
            state.config.lock().unwrap().channels.feishu.open_id = "other".into();
            if let Some(channel) = extra {
                state
                    .interject
                    .append(sid, "unnumbered", vec![], Some(channel));
            }
            let PollOutcome::Message {
                delivery,
                receipt_channels,
            } = state.interject.poll_codex(sid)
            else {
                panic!("the hook must receive the queued batch")
            };
            let sent = std::sync::Mutex::new(Vec::new());
            read_receipts(
                &state,
                sid,
                delivery.read_receipts(receipt_channels),
                Vec::new(),
                async |channel: &str, to: &AppConfig, _: &str| {
                    assert_eq!(to.channels.feishu.open_id, "other");
                    sent.lock().unwrap().push(channel.to_owned());
                    Ok(())
                },
            )
            .await;
            assert_eq!(sent.into_inner().unwrap(), extra.as_slice());
        }
    }

    #[tokio::test]
    async fn an_answer_sends_one_read_only_to_a_current_sender_in_the_batch() {
        let mixed = &["first", "second", "second"][..];
        for (owners, app, sender, enabled, notify) in [
            (mixed, "example", "first", true, true),
            (mixed, "example", "second", true, true),
            (mixed, "example", "absent", true, false),
            (mixed, "other", "second", true, false),
            (mixed, "example", "second", false, false),
            (&[], "example", "legacy", true, true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path());
            let sid = "working";
            state
                .agents
                .upsert_working(AgentKind::Codex, sid, None, None);
            let mut config = configured(&state);
            for &owner in owners {
                config.channels.feishu.open_id = owner.into();
                state
                    .interject
                    .append_feishu(sid, "text", &feishu_queue_owner(&config));
            }
            if owners.is_empty() {
                state
                    .interject
                    .append(sid, "unnumbered", vec![], Some("feishu"));
            }
            let answer = Arc::new(());
            let ids: Vec<_> = state
                .interject
                .reserve_answer(sid, QueueScope::Codex, Arc::downgrade(&answer), None)
                .entries
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            assert_eq!(ids.len(), owners.len().max(1));
            let batch = state
                .interject
                .remove_delivered(sid, QueueScope::Codex, &ids)
                .unwrap();
            let sent = std::sync::Mutex::new(Vec::new());
            let (queued, pending) = tokio::sync::watch::channel(());
            let mut read = Box::pin(read_receipts(
                &state,
                sid,
                batch,
                vec![pending],
                async |channel: &str, to: &AppConfig, text: &str| {
                    assert_eq!(channel, "feishu");
                    assert_eq!(to.channels.feishu.app_id, app);
                    assert_eq!(to.channels.feishu.open_id, sender);
                    sent.lock().unwrap().push(text.to_owned());
                    Ok(())
                },
            ));
            assert!(!receipt_ready(read.as_mut()));
            {
                let mut current = state.config.lock().unwrap();
                let bot = &mut current.channels.feishu;
                bot.app_id = app.into();
                bot.open_id = sender.into();
                bot.enabled = enabled;
            }
            drop(queued);
            read.await;
            let text =
                crate::i18n::tr(Lang::current(), "autoChannel.msgReadReceipt").replace("{id}", "1");
            assert_eq!(*sent.lock().unwrap(), vec![text; usize::from(notify)]);
        }
    }

    #[tokio::test]
    async fn a_working_cli_gets_one_guarded_steer_and_never_a_second_hook_delivery() {
        for (reply, delivered) in [
            (json!({"turnId":"new"}), true),
            (json!({"error":{"code":-32603}}), false),
            (Value::Null, false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path());
            let config = configured(&state);
            let key = marker(dir.path(), "example", "sender", "working-native");
            let operation = key.file_name().unwrap().to_str().unwrap();
            let (home, server, sid, body) =
                codex_cli::steer_target_fixture(operation, Some(reply), None);
            state
                .agents
                .upsert_working(AgentKind::Codex, sid, None, None);
            let message = event("working-native");
            let result = dispatch_in(
                &state,
                &config,
                &message,
                1,
                body,
                Lang::En,
                (dir.path(), |_: &str| Ok(vec![home.path().to_owned()])),
            )
            .await;
            if delivered {
                assert!(matches!(
                    result,
                    Handled::Reply(text, None)
                        if text == crate::i18n::tr(Lang::En, "autoChannel.msgDeliveredNow")
                ));
            } else {
                assert!(
                    matches!(result, Handled::Reply(text, None) if text == receipt(SubmitOutcome::Unknown, Lang::En))
                );
            }
            tokio::time::timeout(std::time::Duration::from_secs(4), server)
                .await
                .unwrap()
                .unwrap();
            let record = state.agent_controls.existing(operation).unwrap().unwrap();
            assert_eq!(record.kind, AgentKind::Codex);
            assert_eq!(record.session_id, sid);
            assert!(!record.pending());
            let replay = dispatch(&state, &config, &message, 1, body, Lang::En, dir.path()).await;
            assert!(matches!(replay, Handled::Silent));
            assert_eq!(state.interject.pending_count(sid), 0);
            assert!(matches!(state.interject.poll_codex(sid), PollOutcome::None));
        }
    }

    #[tokio::test]
    async fn an_overlapping_active_status_does_not_cancel_a_live_steer() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let operation = operation_id("example", "sender", "status-overlap");
        let (home, server, sid, body) =
            codex_cli::steer_target_fixture(&operation, Some(json!({"turnId":"new"})), None);
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        // A status card finishes after the first history read, while the
        // command rechecks profile eligibility and before it reserves a write.
        let calls = std::cell::Cell::new(0);
        let profiles = |_: &str| {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                let check = state.agents.begin_codex_check(sid);
                record_status(
                    &state,
                    &mut Observations::new(),
                    sid,
                    check,
                    ThreadState::Working,
                    None,
                );
            }
            Ok(vec![home.path().to_owned()])
        };
        let result = dispatch_in(
            &state,
            &config,
            &event("status-overlap"),
            1,
            body,
            Lang::En,
            (dir.path(), profiles),
        )
        .await;
        assert!(calls.get() >= 2);
        assert!(matches!(
            result, Handled::Reply(text, None)
                if text == crate::i18n::tr(Lang::En, "autoChannel.msgDeliveredNow")
        ));
        server.await.unwrap();
        assert_eq!(state.interject.pending_count(sid), 0);
    }

    #[tokio::test]
    async fn a_question_during_the_first_history_read_preserves_the_hook_route() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let (home, server, sid) = codex_cli::running_target_fixture(Some(barrier.clone()));
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let message = event("first-history");
        let send = dispatch_in(
            &state,
            &config,
            &message,
            1,
            "note",
            Lang::En,
            (dir.path(), |_: &str| Ok(vec![home.path().to_owned()])),
        );
        let ask = async {
            barrier.wait().await;
            let task: TaskRequest = serde_json::from_value(json!({
                "message": {"text":"Test question","files":[]},
                "questions":[{"message":"Continue?","predefinedOptions":[]}],
                "isMarkdown":true,"source":"Codex","lang":"en","project":"/tmp/project",
                "agentKind":"codex","agentSessionId":sid
            }))
            .unwrap();
            let pending = state.registry.create(task, None);
            barrier.wait().await;
            pending
        };
        let (result, _pending) = tokio::join!(send, ask);
        server.await.unwrap();
        assert!(matches!(result, Handled::Reply(_, Some(_))));
        assert!(state.registry.waiting_on_known_agent(sid, AgentKind::Codex));
        assert_eq!(state.interject.queued_text(sid), "note");
    }

    #[tokio::test]
    async fn a_rebind_or_pending_question_during_the_second_history_read_blocks_steering() {
        for (rebind, refresh) in [(true, false), (false, false), (false, true)] {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path());
            let config = configured(&state);
            let operation = operation_id("example", "sender", "recheck-steer");
            let barrier = Arc::new(tokio::sync::Barrier::new(2));
            let (home, server, sid, body) =
                codex_cli::steer_target_fixture(&operation, None, Some(barrier.clone()));
            state
                .agents
                .upsert_working(AgentKind::Codex, sid, None, None);
            let message = event("recheck-steer");
            let mut send = std::pin::pin!(dispatch_in(
                &state,
                &config,
                &message,
                1,
                body,
                Lang::En,
                (dir.path(), |_: &str| Ok(vec![home.path().to_owned()])),
            ));
            tokio::select! {
                _ = barrier.wait() => {}
                _ = &mut send => panic!("dispatch ended before the second history read"),
            }
            let _pending = if rebind {
                state.config.lock().unwrap().channels.feishu.open_id = "other".into();
                None
            } else {
                let task: TaskRequest = serde_json::from_value(json!({
                    "message": {"text":"Test question","files":[]},
                    "questions":[{"message":"Continue?","predefinedOptions":[]}],
                    "isMarkdown":true,"source":"Codex","lang":"en","project":"/tmp/project",
                    "agentKind":"codex","agentSessionId":sid
                }))
                .unwrap();
                let pending = state.registry.create(task, None);
                if refresh {
                    state
                        .agents
                        .upsert_working(AgentKind::Codex, sid, None, None);
                }
                Some(pending)
            };
            barrier.wait().await;
            let result = send.await;
            server.await.unwrap();
            let record = state.agent_controls.existing(&operation).unwrap().unwrap();
            if rebind {
                assert_eq!(record.status, "rejected");
                assert_eq!(state.interject.pending_count(sid), 0);
                assert!(!matches!(result, Handled::Reply(_, Some(_))));
            } else {
                assert_eq!(record.status, "hookQueued");
                assert!(matches!(result, Handled::Reply(_, Some(_))));
                assert!(state
                    .registry
                    .waiting_for_agent(sid, Some(AgentKind::Codex)));
                assert_eq!(state.interject.pending_count(sid), 1);
                assert_eq!(state.interject.queued_text(sid), body);
            }
        }
    }

    #[tokio::test]
    async fn local_turn_before_the_first_hook_queues_once_without_reviving_the_cli() {
        for retired in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path());
            let config = configured(&state);
            let (home, server, sid) = codex_cli::running_target_fixture(None);
            if retired {
                retire(&state, sid);
            } else {
                state.agents.apply_event(
                    AgentKind::Codex,
                    LifecycleEvent::TurnEnd,
                    sid,
                    None,
                    None,
                    now_secs(),
                );
            }
            let before = target(&state, 1).unwrap();
            let ev = event("race");
            let result = dispatch_in(
                &state,
                &config,
                &ev,
                1,
                "hello",
                Lang::En,
                (dir.path(), |_: &str| Ok(vec![home.path().to_owned()])),
            )
            .await;
            server.await.unwrap();
            let Handled::Reply(text, Some(_receipt)) = result else {
                panic!("expected a queued interjection");
            };
            assert_eq!(
                text,
                crate::i18n::tr(Lang::En, "autoChannel.msgQueued").replace("{n}", "1")
            );
            let after = target(&state, 1).unwrap();
            for key in ["state", "seq", "lastActivity", "activeElapsedSecs"] {
                assert_eq!(after[key], before[key]);
            }
            assert!(state.agents.with_codex_work(sid, || ()).is_err());
            let replay = dispatch(&state, &config, &ev, 1, "hello", Lang::En, dir.path()).await;
            assert!(matches!(replay, Handled::Silent));
            assert_eq!(state.interject.pending_count(sid), 1);
            let poll = |id: &str| {
                let report = crate::agents::result::Observation {
                    turn_id: Some(id.into()),
                    ..Default::default()
                };
                state.agents.with_codex_poll(sid, &report, |turn, _| {
                    state.interject.poll_for_turn(sid, turn, false)
                })
            };
            assert!(poll("previous").is_none());
            let Some(PollOutcome::Message {
                delivery,
                receipt_channels,
            }) = poll("new")
            else {
                panic!("the running turn must receive its interjection");
            };
            assert_eq!(delivery.text, "hello");
            assert_eq!(receipt_channels, ["feishu"]);
            assert_eq!(state.interject.pending_count(sid), 0);
        }
    }

    #[tokio::test]
    async fn a_turn_start_during_history_keeps_the_normal_interjection_route() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let (home, server, sid) = codex_cli::running_target_fixture(Some(barrier.clone()));
        retire(&state, sid);
        let message = event("local-start");
        let send = dispatch_in(
            &state,
            &config,
            &message,
            1,
            "hello",
            Lang::En,
            (dir.path(), |_: &str| Ok(vec![home.path().to_owned()])),
        );
        let start = async {
            barrier.wait().await;
            state.agents.apply_event(
                AgentKind::Codex,
                LifecycleEvent::TurnStart,
                sid,
                None,
                None,
                now_secs(),
            );
            barrier.wait().await;
        };
        let (result, ()) = tokio::join!(send, start);
        server.await.unwrap();
        assert!(matches!(result, Handled::Reply(_, Some(_))));
        assert_eq!(state.interject.pending_count(sid), 1);
    }

    #[tokio::test]
    async fn a_retired_cli_cannot_borrow_a_different_checks_running_turn() {
        for active_only in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path());
            let config = configured(&state);
            let (home, server, sid) = if active_only {
                codex_cli::active_target_fixture()
            } else {
                codex_cli::running_target_fixture(None)
            };
            retire(&state, sid);
            let another_check = || {
                let check = state.agents.begin_codex_check(sid).unwrap();
                assert!(state.agents.record_codex_check(
                    sid,
                    check,
                    ThreadState::Working,
                    Some("new")
                ));
            };
            if active_only {
                another_check();
            }
            let first = std::cell::Cell::new(true);
            let profiles = |_: &str| {
                if !first.replace(false) {
                    another_check();
                }
                Ok(vec![home.path().to_owned()])
            };
            let result = dispatch_in(
                &state,
                &config,
                &event("overlap"),
                1,
                "hello",
                Lang::En,
                (dir.path(), profiles),
            )
            .await;
            server.await.unwrap();
            assert!(matches!(result, Handled::Idle(_) | Handled::Reply(_, None)));
            assert_eq!(state.interject.pending_count(sid), 0);
        }
    }

    #[tokio::test]
    async fn a_retired_thread_can_receive_a_fresh_numbered_message() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let (home, server, sid, body) = codex_cli::idle_target_fixture();
        retire(&state, sid);
        let result = dispatch_in(
            &state,
            &config,
            &event("retired"),
            1,
            body,
            Lang::En,
            (dir.path(), |_: &str| Ok(vec![home.path().to_owned()])),
        )
        .await;
        server.await.unwrap();
        assert!(matches!(result, Handled::Silent));
        assert_eq!(state.interject.pending_count(sid), 0);
    }

    #[tokio::test]
    async fn a_card_unload_prevents_a_retired_thread_write() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let (home, server, sid) = codex_cli::preflight_fixture();
        retire(&state, sid);
        let first = std::cell::Cell::new(true);
        let profiles = |_: &str| {
            if !first.replace(false) {
                observed(
                    &state,
                    sid,
                    state.agents.begin_codex_check(sid),
                    ThreadState::Unloaded,
                );
            }
            Ok(vec![home.path().to_owned()])
        };
        let result = dispatch_in(
            &state,
            &config,
            &event("retired-unload"),
            1,
            "hello",
            Lang::En,
            (dir.path(), profiles),
        )
        .await;
        server.await.unwrap();
        assert_eq!(state.interject.pending_count(sid), 0);
        assert!(matches!(result, Handled::Idle(SubmitOutcome::Unloaded)));
    }

    #[tokio::test]
    async fn retired_idle_projection_cannot_outlive_new_work_or_unload() {
        for new_work in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path());
            let sid = "retired";
            retire(&state, sid);
            let view = status_with(&state, |_| async {
                let idle = observed(
                    &state,
                    sid,
                    state.agents.begin_codex_check(sid),
                    ThreadState::Idle,
                );
                assert!(idle.contains_key(sid));
                if new_work {
                    state
                        .agents
                        .upsert_working(AgentKind::Codex, sid, None, None);
                } else {
                    observed(
                        &state,
                        sid,
                        state.agents.begin_codex_check(sid),
                        ThreadState::Unloaded,
                    );
                }
                idle
            })
            .await;
            assert_ne!(view[0]["state"], "idle");
        }
    }

    async fn observe_while_waiting(status: ThreadState) {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let sid = "waiting";
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let task: TaskRequest = serde_json::from_value(json!({
            "message": {"text":"Test question","files":[]},
            "questions":[{"message":"Continue?","predefinedOptions":[]}],
            "isMarkdown":true,"source":"Codex","lang":"en","project":"/tmp/project",
            "agentKind":"codex","agentSessionId":sid
        }))
        .unwrap();
        let view = status_with(&state, |_| async {
            let check = state.agents.begin_codex_check(sid);
            let (entry, _rx) = state.registry.create(task, None);
            assert!(state.registry.waiting_for_session(sid));
            let rows = observed(&state, sid, check, status);
            assert!(state.registry.waiting_for_session(sid));
            assert!(rows.is_empty());
            state.registry.remove(&entry.request_id);
            rows
        })
        .await;
        assert_eq!(view[0]["state"], "working");
        assert!(!state.registry.waiting_for_session(sid));
        let result = dispatch(
            &state,
            &config,
            &event("after-wait"),
            1,
            "hello",
            Lang::En,
            dir.path(),
        )
        .await;
        assert_eq!(state.interject.pending_count(sid), 0);
        assert!(matches!(result, Handled::Idle(SubmitOutcome::Unavailable)));
        state.agents.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            sid,
            None,
            None,
            now_secs(),
        );
        let fresh = dispatch(
            &state,
            &config,
            &event("fresh-work"),
            1,
            "hello",
            Lang::En,
            dir.path(),
        )
        .await;
        assert!(matches!(fresh, Handled::Reply(..)));
        assert_eq!(state.interject.pending_count(sid), 1);
    }

    #[tokio::test]
    async fn a_pending_request_does_not_hide_an_unload() {
        observe_while_waiting(ThreadState::Unloaded).await;
    }

    #[tokio::test]
    async fn a_pending_request_does_not_hide_a_finished_turn() {
        observe_while_waiting(ThreadState::Idle).await;
    }

    #[tokio::test]
    async fn a_newer_unload_overrides_an_idle_send_before_the_write() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let (home, server, sid) = codex_cli::preflight_fixture();
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let first = std::cell::Cell::new(true);
        let profiles = |_: &str| {
            if !first.replace(false) {
                let check = state.agents.begin_codex_check(sid).unwrap();
                assert!(state
                    .agents
                    .record_codex_check(sid, check, ThreadState::Unloaded, None));
            }
            Ok(vec![home.path().to_owned()])
        };
        let result = dispatch_in(
            &state,
            &config,
            &event("unload"),
            1,
            "hello",
            Lang::En,
            (dir.path(), profiles),
        )
        .await;
        server.await.unwrap();
        assert_eq!(state.interject.pending_count(sid), 0);
        assert!(matches!(result, Handled::Idle(SubmitOutcome::Unloaded)));
    }

    #[tokio::test]
    async fn a_revoked_listener_cannot_commit_a_reserved_append() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let sid = "pending";
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let config = configured(&state);
        let result = QueuedReceipt::append(
            &state,
            sid,
            "command",
            (&feishu_queue_owner(&config), "revoked"),
            Lang::En,
            None,
            || {
                state.config.lock().unwrap().channels.feishu.enabled = false;
                status_binding_current(&state, "feishu", &config)
            },
        );
        assert!(result.is_err());
        assert_eq!(state.interject.pending_count(sid), 0);
        assert!(state.feishu_queued.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn explicit_feishu_interjection_rechecks_the_work_record_at_enqueue() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let sid = "stale";
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        assert!(state.agents.with_codex_work(sid, || ()).is_ok());
        let check = state.agents.begin_codex_check(sid).unwrap();
        assert!(state
            .agents
            .record_codex_check(sid, check, ThreadState::Unloaded, None));
        let config = configured(&state);
        let result = QueuedReceipt::append(
            &state,
            sid,
            "hello",
            (&feishu_queue_owner(&config), "stale-operation"),
            Lang::En,
            None,
            || true,
        );
        assert_eq!(state.interject.pending_count(sid), 0);
        assert_eq!(
            result.err(),
            Some(receipt(SubmitOutcome::Unloaded, Lang::En))
        );
    }

    #[tokio::test]
    async fn work_after_a_finished_read_keeps_the_existing_interjection_route() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let (home, server, sid) = codex_cli::preflight_fixture();
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let first = std::cell::Cell::new(true);
        let profiles = |_: &str| {
            if !first.replace(false) {
                state.agents.apply_event(
                    AgentKind::Codex,
                    LifecycleEvent::TurnStart,
                    sid,
                    None,
                    None,
                    now_secs(),
                );
            }
            Ok(vec![home.path().to_owned()])
        };
        let result = dispatch_in(
            &state,
            &config,
            &event("fresh-work"),
            1,
            "hello",
            Lang::En,
            (dir.path(), profiles),
        )
        .await;
        server.await.unwrap();
        assert!(matches!(result, Handled::Reply(..)));
        assert_eq!(state.interject.pending_count(sid), 1);
    }

    #[tokio::test]
    async fn an_early_idle_row_is_rechecked_before_displaying_the_batch() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let sid = "stale";
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let view = status_with(&state, |_| async {
            let idle = observed(
                &state,
                sid,
                state.agents.begin_codex_check(sid),
                ThreadState::Idle,
            );
            assert!(idle.contains_key(sid));
            let newer = state.agents.begin_codex_check(sid).unwrap();
            assert!(state
                .agents
                .record_codex_check(sid, newer, ThreadState::Working, None));
            idle
        })
        .await;
        assert_eq!(view[0]["state"], "working");
    }

    #[tokio::test]
    async fn a_live_active_observation_supersedes_an_older_status_read() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let (home, server, sid) = codex_cli::active_target_fixture();
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let groups = HashMap::from([(vec![home.path().to_owned()], vec![sid.to_owned()])]);
        let older = status_with(&state, |_| async {
            let check = state.agents.begin_codex_check(sid);
            let active = status_with(&state, |_| lookup(&state, groups)).await;
            assert_eq!(active[0]["state"], "working");
            observed(&state, sid, check, ThreadState::Idle)
        })
        .await;
        server.await.unwrap();
        assert_eq!(older[0]["state"], "working");
        let result = dispatch(
            &state,
            &config,
            &event("new"),
            1,
            "hello",
            Lang::En,
            dir.path(),
        )
        .await;
        assert!(matches!(result, Handled::Reply(..)));
        assert_eq!(state.interject.pending_count(sid), 1);
    }

    #[tokio::test]
    async fn a_late_working_result_cannot_undo_a_newer_refusal() {
        for status in [ThreadState::Unloaded, ThreadState::Idle] {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path());
            let config = configured(&state);
            let sid = "overlapping";
            state
                .agents
                .upsert_working(AgentKind::Codex, sid, None, None);
            status_with(&state, |_| async {
                let older = state.agents.begin_codex_check(sid);
                status_with(&state, |_| async {
                    observed(&state, sid, state.agents.begin_codex_check(sid), status)
                })
                .await;
                observed(&state, sid, older, ThreadState::Working)
            })
            .await;
            let result = dispatch(
                &state,
                &config,
                &event("later"),
                1,
                "hello",
                Lang::En,
                dir.path(),
            )
            .await;
            assert_eq!(state.interject.pending_count(sid), 0);
            assert!(matches!(result, Handled::Idle(SubmitOutcome::Unavailable)));
        }
    }

    #[tokio::test]
    async fn a_work_signal_during_status_invalidates_the_idle_observation() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let sid = "new-work";
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let view = status_with(&state, |_| async {
            let check = state.agents.begin_codex_check(sid);
            state.agents.apply_event(
                AgentKind::Codex,
                LifecycleEvent::TurnStart,
                sid,
                None,
                None,
                now_secs(),
            );
            observed(&state, sid, check, ThreadState::Idle)
        })
        .await;
        assert_eq!(view[0]["state"], "working");
        let result = dispatch(
            &state,
            &config,
            &event("fresh"),
            1,
            "hello",
            Lang::En,
            dir.path(),
        )
        .await;
        assert!(matches!(result, Handled::Reply(..)));
        assert_eq!(state.interject.pending_count(sid), 1);
    }

    #[tokio::test]
    async fn failed_enumeration_at_initial_lookup_or_before_the_write_stops_delivery() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let (home, server, sid) = codex_cli::preflight_fixture();
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let failed = || profile_roots(None, false, || Err(SubmitOutcome::Ambiguous));
        let refused = dispatch_in(
            &state,
            &config,
            &event("initial"),
            1,
            "hello",
            Lang::En,
            (dir.path(), |_: &str| failed()),
        )
        .await;
        assert!(matches!(refused, Handled::Idle(SubmitOutcome::Ambiguous)));

        let first = std::cell::Cell::new(true);
        let refused = dispatch_in(
            &state,
            &config,
            &event("changed"),
            1,
            "hello",
            Lang::En,
            (dir.path(), |_: &str| {
                if first.replace(false) {
                    Ok(vec![home.path().to_owned()])
                } else {
                    failed()
                }
            }),
        )
        .await;
        server.await.unwrap();
        assert!(matches!(refused, Handled::Idle(SubmitOutcome::Ambiguous)));
        assert_eq!(state.interject.pending_count(sid), 0);
        let offline = dispatch(
            &state,
            &config,
            &event("later"),
            1,
            "hello",
            Lang::En,
            dir.path(),
        )
        .await;
        assert_eq!(state.interject.pending_count(sid), 0);
        assert!(matches!(offline, Handled::Idle(SubmitOutcome::Unavailable)));
    }

    #[tokio::test]
    async fn an_unrelated_shared_service_does_not_disable_working_interjections() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let (home, server, sid) = codex_cli::missing_target_fixture(false);
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let result = dispatch_in(
            &state,
            &config,
            &event("independent"),
            1,
            "hello",
            Lang::En,
            (dir.path(), |_: &str| Ok(vec![home.path().to_owned()])),
        )
        .await;
        server.await.unwrap();
        assert!(matches!(result, Handled::Reply(..)));
        assert_eq!(state.interject.pending_count(sid), 1);
    }

    #[tokio::test]
    async fn a_binding_change_at_the_last_idle_check_restores_the_unread_prefix() {
        for fail_restore in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path());
            let path = dir.path().join("interject.json");
            let config = configured(&state);
            let (home, server, sid) = codex_cli::preflight_fixture();
            state
                .agents
                .upsert_working(AgentKind::Codex, sid, None, None);
            let owner = feishu_queue_owner(&config);
            state.interject.append_feishu(sid, "first", &owner);
            state.interject.persist();
            let operation = operation_id("example", "sender", "last-check");
            let changed = std::cell::Cell::new(false);
            let profiles = |_: &str| {
                // Change the binding only when the earlier request has left the
                // visible queue and the operation's dispatch record is durable.
                if state
                    .agent_controls
                    .existing(&operation)
                    .unwrap()
                    .is_some_and(|op| op.status == "dispatched")
                {
                    assert_eq!(state.interject.pending_count(sid), 0);
                    changed.set(true);
                    if fail_restore {
                        std::fs::remove_file(&path).unwrap();
                        std::fs::create_dir(&path).unwrap();
                    }
                    state.config.lock().unwrap().channels.feishu.open_id = "new-owner".into();
                }
                Ok(vec![home.path().to_owned()])
            };
            let result = dispatch_in(
                &state,
                &config,
                &event("last-check"),
                1,
                "second",
                Lang::En,
                (dir.path(), profiles),
            )
            .await;
            server.await.unwrap();
            assert!(changed.get());
            let op = state.agent_controls.existing(&operation).unwrap().unwrap();
            assert!(!op.pending());
            if fail_restore {
                assert!(
                    matches!(result, Handled::Reply(text, None) if text.contains("earlier input"))
                );
                assert_eq!(op.status, "unknown");
                std::fs::remove_dir(&path).unwrap();
                state.interject.persist();
            } else {
                assert!(matches!(result, Handled::Idle(SubmitOutcome::Rejected)));
                assert_eq!(op.status, "rejected");
            }
            assert_eq!(
                state.interject.view_numbered_feishu(sid, &owner),
                (1, "first".into())
            );
            assert_eq!(
                crate::agents::interject::InterjectStore::load_from(&path).snapshot(sid),
                state.interject.snapshot(sid)
            );
        }
    }

    #[tokio::test]
    async fn a_later_idle_command_follows_unread_working_text_in_the_same_input() {
        for ended in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path());
            let config = configured(&state);
            let (home, server, sid, text) = codex_cli::idle_target_fixture();
            let (first, second) = text.split_once("\n\n").unwrap();
            let kind = AgentKind::Codex;
            state.agents.upsert_working(kind, sid, None, None);
            let queued =
                dispatch(&state, &config, &event("a"), 1, first, Lang::En, dir.path()).await;
            assert!(matches!(queued, Handled::Reply(_, Some(_))));
            drop(queued);
            assert_eq!(state.interject.queued_text(sid), first);
            assert!(state.interject.full_text(sid).is_empty());
            if ended {
                state.agents.apply_observed(
                    kind,
                    crate::agents::LifecycleEvent::TurnEnd,
                    sid,
                    None,
                    None,
                    0,
                    None,
                );
            }
            let profiles = |_: &str| Ok(vec![home.path().to_owned()]);
            for id in ["b", "a", "b"] {
                let result = dispatch_in(
                    &state,
                    &config,
                    &event(id),
                    1,
                    second,
                    Lang::En,
                    (dir.path(), profiles),
                )
                .await;
                assert!(matches!(result, Handled::Silent));
            }
            // The fixture accepts exactly one start, with the two original paragraphs in order.
            server.await.unwrap();
            assert_eq!(state.interject.pending_count(sid), 0);
            assert!(matches!(state.interject.poll(sid), PollOutcome::None));
        }
    }

    #[tokio::test]
    async fn an_idle_command_never_absorbs_an_unrelated_queue() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let (home, server, sid) = codex_cli::preflight_fixture();
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        state
            .interject
            .append(sid, "private draft", Vec::new(), Some("slack"));
        let result = dispatch_in(
            &state,
            &config,
            &event("later"),
            1,
            "new",
            Lang::En,
            (dir.path(), |_: &str| Ok(vec![home.path().to_owned()])),
        )
        .await;
        assert!(matches!(result, Handled::Reply(text, None) if text.contains("not sent")));
        server.await.unwrap();
        assert_eq!(state.interject.full_text(sid), "private draft");
    }

    #[tokio::test]
    async fn a_stale_working_registration_reaches_the_live_idle_thread_once() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let (home, server, sid, body) = codex_cli::idle_target_fixture();
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let profiles = |_: &str| Ok(vec![home.path().to_owned()]);
        let ev = event("stale");
        for _ in 0..2 {
            let result = dispatch_in(
                &state,
                &config,
                &ev,
                1,
                body,
                Lang::En,
                (dir.path(), profiles),
            )
            .await;
            assert!(matches!(result, Handled::Silent));
        }
        assert_eq!(state.interject.pending_count(sid), 0);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn an_unassigned_number_cannot_be_reinterpreted_after_registration() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let ev = event("early");
        let request = || dispatch(&state, &config, &ev, 1, "hello", Lang::En, dir.path());
        assert!(matches!(request().await, Handled::Reply(..)));
        state
            .agents
            .upsert_working(AgentKind::Codex, "new", None, None);
        assert!(matches!(request().await, Handled::Silent));
        assert_eq!(state.interject.pending_count("new"), 0);
    }

    #[tokio::test]
    async fn a_non_cli_delivery_cannot_be_replayed_into_a_cli_after_renumbering() {
        let dir = tempfile::tempdir().unwrap();
        let first = test_state(dir.path());
        let config = configured(&first);
        first
            .agents
            .upsert_working(AgentKind::Claude, "other", None, None);
        let ev = event("other-first");
        assert!(matches!(
            dispatch(&first, &config, &ev, 1, "hello", Lang::En, dir.path()).await,
            Handled::Other
        ));
        let next_dir = tempfile::tempdir().unwrap();
        let next = test_state(next_dir.path());
        let config = configured(&next);
        next.agents
            .upsert_working(AgentKind::Codex, "new", None, None);
        assert!(matches!(
            dispatch(&next, &config, &ev, 1, "hello", Lang::En, dir.path()).await,
            Handled::Silent
        ));
        assert_eq!(next.interject.pending_count("new"), 0);
    }

    #[test]
    fn legacy_dev_without_a_binding_cannot_use_the_default_home() {
        assert!(profile_roots(None, true, || Ok(vec!["daily".into()]))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn system_includes_enabled_extra_profiles_and_removes_duplicates() {
        let daily = crate::paths::codex_dir();
        let extra = daily.join("extra");
        let homes = profile_roots(None, false, || {
            Ok(vec![extra.clone(), daily.clone(), extra.clone()])
        })
        .unwrap();
        assert_eq!(homes, vec![daily, extra]);
    }

    #[test]
    fn queue_capable_desktop_does_not_require_an_ipc_marker() {
        let row = json!({"seq":1,"sessionId":"desktop","kind":"codex","state":"idle"});
        assert!(!cli_target(&row, |sid| sid == "desktop"));
        assert!(cli_target(&row, |_| false));
    }

    #[test]
    fn verified_idle_overrides_stale_working_without_changing_pending_rows() {
        let snapshot = json!([
            {"kind":"codex","sessionId":"stale","state":"working","seq":1},
            {"kind":"codex","sessionId":"pending","state":"working","seq":2,"waitingRequestId":"ask"},
            {"kind":"codex","sessionId":"busy","state":"working","seq":3}
        ]);
        let projected = project(
            snapshot.clone(),
            vec![],
            &HashSet::from(["stale".to_owned(), "pending".to_owned()]),
        );
        assert_eq!(projected[0]["state"], "idle");
        assert_eq!(projected[1], snapshot[1]);
        assert_eq!(projected[2], snapshot[2]);
    }

    #[tokio::test]
    async fn status_cannot_lose_a_session_expiring_during_the_read() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state.agents.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnEnd,
            "crossing",
            None,
            None,
            now_secs() - 7200,
        );
        let result = status_with(&state, |_| async {
            assert!(state.agents.ttl_sweep(&mut Vec::new()));
            Observations::new()
        })
        .await;
        assert_eq!(result[0]["state"], "idle");
        assert_eq!(state.agents.snapshot()[0]["state"], "ended");
    }

    #[test]
    fn expired_cli_is_visible_only_in_the_verified_feishu_view() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        for sid in ["open", "unloaded"] {
            state.agents.apply_event(
                AgentKind::Codex,
                LifecycleEvent::TurnEnd,
                sid,
                None,
                None,
                now_secs() - 7200,
            );
        }
        assert!(state.agents.ttl_sweep(&mut Vec::new()));
        let retired = state.agents.retired_codex_cli();
        let records = state.agents.snapshot();
        let current = project(
            records.clone(),
            retired,
            &HashSet::from(["open".to_owned()]),
        );
        let options = crate::select::agent_options(&current, &HashSet::new(), now_secs(), Lang::En);
        assert_eq!(options.len(), 1);
        assert_eq!(options[0].seq, Some(1));
        assert_eq!(options[0].id, "open");
        assert!(crate::autochannel::status_text(&current, Lang::En).contains("[1]"));
        assert_eq!(find_by_seq(&records, 1).unwrap()["state"], "ended");
        assert_eq!(target(&state, 1).unwrap()["sessionId"], "open");
        assert!(target(&state, 3).is_none());
        assert_eq!(state.agents.working_count(), 0);
    }

    #[test]
    fn an_active_record_wins_over_a_stale_availability_check() {
        let active = json!([{"kind":"codex","sessionId":"a","seq":1,"state":"working"}]);
        let retired = vec![json!({"kind":"codex","sessionId":"a","seq":1,"state":"ended"})];
        assert_eq!(
            project(active.clone(), retired, &HashSet::from(["a".to_owned()])),
            active
        );
    }

    #[test]
    fn no_profile_fallback_for_a_dev_session() {
        let extra = || -> Homes { panic!("a test profile must not read any System roots") };
        assert!(profile_roots(None, true, extra).unwrap().is_empty());
        assert_eq!(
            profile_roots(Some("isolated".into()), true, extra).unwrap(),
            [PathBuf::from("isolated")]
        );
    }

    #[test]
    fn duplicate_events_have_one_winner_even_before_the_first_finishes() {
        let dir = tempfile::tempdir().unwrap();
        std::thread::scope(|scope| {
            let contenders: Vec<_> = (0..4)
                .map(|_| scope.spawn(|| claim(dir.path(), "app", "sender", "event").unwrap()))
                .collect();
            assert_eq!(
                contenders
                    .into_iter()
                    .map(|t| t.join().unwrap())
                    .filter(|won| *won)
                    .count(),
                1
            );
        });
        assert!(!claim(dir.path(), "app", "sender", "event").unwrap());
        assert!(claim(dir.path(), "app", "sender", "other").unwrap());
        assert!(claim(dir.path(), "another-app", "sender", "event").unwrap());
        assert!(claim(dir.path(), "app", "sender", "").is_err());
        let file = dir.path().join("file");
        std::fs::write(&file, b"").unwrap();
        assert!(claim(&file, "app", "sender", "id").is_err());
    }

    fn event(id: &str) -> Value {
        json!({"message":{"chat_type":"p2p","message_id":id,"message_type":"text",
            "content":r#"{"text":"/msg 1 hello"}"#},"sender":{"sender_id":{"open_id":"sender"}}})
    }

    fn configured(state: &ServerState) -> AppConfig {
        let mut config = state.config.lock().unwrap();
        let bot = &mut config.channels.feishu;
        bot.enabled = true;
        bot.base_url = "http://127.0.0.1:1".into();
        bot.app_id = "example".into();
        bot.open_id = "sender".into();
        bot.app_secret = "example".into();
        config.clone()
    }

    #[test]
    fn only_numbered_direct_text_with_a_body_reaches_the_new_route() {
        for text in ["/msg 1 one\ntwo", "!msg 1 one\ntwo", "/插话 1 one\ntwo"] {
            assert!(
                matches!(classify(text), Parsed::Command(Command::Msg(Some(1), Some(body))) if body == "one\ntwo")
            );
        }
        for text in ["/msg", "/msg 1", "/msg hello", "/msg-clear 1"] {
            assert!(!matches!(
                classify(text),
                Parsed::Command(Command::Msg(Some(_), Some(_)))
            ));
        }
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        assert!(authorized(&event("id"), &config));
        for (pointer, value) in [
            ("/message/chat_type", "group"),
            ("/message/message_type", "image"),
            ("/sender/sender_id/open_id", "another"),
        ] {
            let mut invalid = event("id");
            *invalid.pointer_mut(pointer).unwrap() = json!(value);
            assert!(!authorized(&invalid, &config));
        }
        assert!(!is_cli(&json!({"kind":"codex","terminal":"codex-app"})));
        assert!(!is_cli(&json!({"kind":"claude"})));
        assert!(eligible(&json!({"kind":"codex","state":"idle"})));
        assert!(!eligible(
            &json!({"kind":"codex","state":"idle","waitingRequestId":"approval"})
        ));
    }

    #[tokio::test]
    async fn numbered_dispatch_keeps_the_selected_kind_when_another_agent_shares_the_id() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let sid = "shared";
        state
            .agents
            .upsert_working(AgentKind::Claude, sid, None, None);
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let snapshot = state.agents.snapshot();
        let codex = snapshot
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["kind"] == "codex")
            .unwrap();
        let number = codex["seq"].as_u64().unwrap();
        let response = dispatch(
            &state,
            &config,
            &event("selected"),
            number,
            "original",
            Lang::En,
            dir.path(),
        )
        .await;
        assert!(matches!(response, Handled::Reply(_, Some(_))));
        assert!(matches!(state.interject.poll(sid), PollOutcome::None));
        assert!(matches!(state.interject.poll_codex(sid),
            PollOutcome::Message { delivery, .. } if delivery.text == "original"));
        assert_eq!(state.interject.pending_count(sid), 0);
    }

    #[tokio::test]
    async fn unreadable_queue_refuses_numbered_input_before_contacting_codex() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("interject.json");
        std::fs::write(&path, b"{").unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let sid = "test-cli";
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        for id in ["working", "idle"] {
            if id == "idle" {
                assert!(state.agents.force_idle(sid));
            }
            let reply = dispatch_in(
                &state,
                &config,
                &event(id),
                1,
                "later",
                Lang::En,
                (dir.path(), |_: &str| panic!("must refuse before discovery")),
            )
            .await;
            assert!(matches!(reply, Handled::Reply(text, None)
                if text.contains("not sent") && text.contains("queue")));
        }
        assert_eq!(state.interject.pending_count(sid), 0);
        assert_eq!(std::fs::read(path).unwrap(), b"{");
    }

    #[tokio::test]
    async fn a_failed_working_queue_save_refuses_delivery_and_preserves_the_claim() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let sid = "test-cli";
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let claims = dir.path().join("claims");
        let path = dir.path().join("interject.json");
        std::fs::create_dir(&path).unwrap();
        let send = |id: &'static str| {
            let ev = event(id);
            let (state, config, claims) = (&state, &config, &claims);
            async move { dispatch(state, config, &ev, 1, "hello", Lang::En, claims).await }
        };
        assert!(matches!(send("first").await, Handled::Reply(text, None)
            if text.contains("not sent") && !text.contains("interject.json")));
        assert_eq!(state.interject.pending_count(sid), 0);
        assert!(state.feishu_queued.lock().unwrap().is_empty());
        assert!(state.interject_receipt_trace.lock().unwrap().is_empty());

        std::fs::remove_dir(&path).unwrap();
        assert!(matches!(send("first").await, Handled::Silent));
        assert!(matches!(send("new").await, Handled::Reply(_, Some(_))));
        let restored = crate::agents::interject::InterjectStore::load_from(&path);
        assert_eq!(restored.queued_text(sid), "hello");
    }

    #[tokio::test]
    async fn working_messages_keep_receipt_order_and_replays_do_not_enqueue() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let sid = "test-cli";
        state
            .agents
            .upsert_working(AgentKind::Codex, sid, None, None);
        let claims = dir.path().join("claims");
        let send = |id: &'static str| {
            let ev = event(id);
            let (state, config, claims) = (&state, &config, &claims);
            async move { dispatch(state, config, &ev, 1, "hello", Lang::En, claims).await }
        };
        assert!(claim(&claims, "example", "sender", "idle-id").unwrap());
        assert!(matches!(send("idle-id").await, Handled::Silent));
        assert!(matches!(send("").await, Handled::Reply(..)));
        assert_eq!(state.interject.pending_count(sid), 0);
        for (id, count) in [("first", "1"), ("second", "2")] {
            let Handled::Reply(receipt, Some(_queued)) = send(id).await else {
                panic!("missing queued receipt")
            };
            assert_eq!(
                receipt,
                crate::i18n::tr(Lang::En, "autoChannel.msgQueued").replace("{n}", count)
            );
            assert!(matches!(send(id).await, Handled::Silent));
        }
        assert_eq!(state.interject.pending_count(sid), 2);
        let PollOutcome::Message {
            receipt_channels,
            delivery,
        } = state.interject.poll_codex(sid)
        else {
            panic!("missing delivery")
        };
        assert_eq!(receipt_channels, ["feishu"]);
        assert!(state.interject_receipt_trace.lock().unwrap().is_empty());
        let operations = delivery.operation_ids();
        let expected = ["first", "second"].map(|message| {
            marker(&claims, "example", "sender", message)
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned()
        });
        assert_eq!(operations, expected);
        assert_ne!(operations[0], operations[1]);
        assert_eq!(delivery.text, "hello\n\nhello");
        let consumed = delivery.read_receipts(receipt_channels);
        drop(delivery);

        state.config.lock().unwrap().channels.feishu.enabled = false;
        assert!(matches!(send("revoked").await, Handled::Silent));
        assert_eq!(state.interject.pending_count(sid), 0);
        state.config.lock().unwrap().channels.feishu.enabled = true;
        // An empty hook returns immediately. Only a later hook can take the next message.
        assert!(matches!(state.interject.poll_codex(sid), PollOutcome::None));
        let Handled::Reply(receipt, Some(queued)) = send("later").await else {
            panic!("missing queued receipt")
        };
        assert_eq!(
            receipt,
            crate::i18n::tr(Lang::En, "autoChannel.msgQueued").replace("{n}", "1")
        );
        assert_eq!(state.interject.pending_count(sid), 1);
        drop(queued);
        let PollOutcome::Message { delivery, .. } = state.interject.poll_codex(sid) else {
            panic!("the next hook must receive the new message")
        };
        assert_eq!(delivery.text, "hello");
        assert_eq!(state.interject.pending_count(sid), 0);
        assert!(state.interject_receipt_trace.lock().unwrap().is_empty());

        // Do not change credentials during the dispatch under test. Suppress even
        // a loopback connection before starting the detached read notification.
        state
            .config
            .lock()
            .unwrap()
            .channels
            .feishu
            .app_secret
            .clear();
        spawn_read_receipts(&state, sid, consumed, Vec::new());
        assert_eq!(state.interject_receipt_trace.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn replay_cannot_follow_a_reassigned_number_to_another_agent() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let claims = dir.path().join("claims");
        assert!(claim(&claims, "example", "sender", "old").unwrap());
        state
            .agents
            .upsert_working(AgentKind::Claude, "different", None, None);
        for (id, replay) in [("old", true), ("fresh", false)] {
            let result = dispatch(&state, &config, &event(id), 1, "hello", Lang::En, &claims).await;
            assert!(matches!(
                (result, replay),
                (Handled::Silent, true) | (Handled::Other, false)
            ));
        }
    }

    #[tokio::test]
    async fn a_new_shell_ask_supersedes_idle_without_auto_registering_a_session() {
        use super::super::super::{marks_session_working, record_ask_activity, AskReport};

        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        state.config.lock().unwrap().channels.auto_activation = false;
        let config = configured(&state);
        let sid = "tracked-cli";
        let kind = AgentKind::Codex;
        let report = |auto, source| {
            record_ask_activity(
                &state,
                kind,
                sid,
                None,
                None,
                marks_session_working(auto, matches!(source, AskReport::Mcp), None),
                source,
            )
        };
        assert!(!report(false, AskReport::NewShell));
        assert!(!state.agents.knows_session(kind, sid));
        assert!(report(true, AskReport::NewShell));
        let check = state.agents.begin_codex_check(sid).unwrap();
        assert!(state
            .agents
            .record_codex_check(sid, check, ThreadState::Idle, Some("prior")));
        for source in [
            AskReport::Restored,
            AskReport::ProcessResolved,
            AskReport::Mcp,
        ] {
            assert!(report(false, source));
            assert_eq!(
                state.agents.with_waiting_codex(sid, None, || ()),
                Err(ThreadState::Idle)
            );
        }
        assert!(report(false, AskReport::NewShell));
        let task: TaskRequest = serde_json::from_value(json!({
            "message": {"text":"Question","files":[]},
            "questions":[{"message":"Continue?","predefinedOptions":[]}],
            "isMarkdown":true,"source":"Codex","lang":"en","project":"/tmp/project",
            "agentKind":"codex","agentSessionId":sid
        }))
        .unwrap();
        let (_entry, _rx) = state.registry.create(task, None);
        let result = dispatch(
            &state,
            &config,
            &event("fresh-ask"),
            1,
            "queued",
            Lang::En,
            dir.path(),
        )
        .await;
        assert!(matches!(result, Handled::Reply(_, Some(_))));
        assert!(state.registry.waiting_for_session(sid));
        assert_eq!(state.interject.queued_text(sid), "queued");
    }

    #[tokio::test]
    async fn a_pending_question_allows_only_a_hook_even_if_the_record_looks_idle() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let config = configured(&state);
        let sid = "pending";
        state.agents.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnEnd,
            sid,
            None,
            None,
            now_secs(),
        );
        let task: TaskRequest = serde_json::from_value(json!({
            "message": {"text":"Test question","files":[]},
            "questions":[{"message":"Continue?","predefinedOptions":[]}],
            "isMarkdown":true,"source":"Codex","lang":"en","project":"/tmp/project",
            "agentKind":"codex","agentSessionId":sid
        }))
        .unwrap();
        let (_entry, _rx) = state.registry.create(task, None);
        assert!(state.registry.waiting_for_session(sid));
        let result = dispatch(
            &state,
            &config,
            &event("pending"),
            1,
            "hello",
            Lang::En,
            dir.path(),
        )
        .await;
        assert!(matches!(result, Handled::Reply(_, Some(_))));
        assert!(state.registry.waiting_for_session(sid));
        assert_eq!(state.interject.queued_text(sid), "hello");

        let check = state.agents.begin_codex_check(sid).unwrap();
        assert!(state
            .agents
            .record_codex_check(sid, check, ThreadState::Unloaded, None));
        let again = dispatch(
            &state,
            &config,
            &event("lost"),
            1,
            "later",
            Lang::En,
            dir.path(),
        )
        .await;
        assert!(!matches!(again, Handled::Reply(_, Some(_))));
        assert!(state.registry.waiting_for_session(sid));
        assert_eq!(state.interject.queued_text(sid), "hello");
    }

    #[test]
    fn submission_notice_is_distinct_from_every_final_receipt() {
        use SubmitOutcome::*;
        for (lang, expected) in [
            (Lang::Zh, "消息已提交，正在确认送达情况。"),
            (Lang::En, "Message submitted. Checking delivery."),
        ] {
            let (stage, notice) = IdleReceipt::Submitted.details(lang);
            assert_eq!(stage, "Submitted");
            assert_eq!(notice, expected);
            for outcome in [
                Started,
                Interjected,
                Unknown,
                Unavailable,
                Ambiguous,
                Unloaded,
                Working,
                Rejected,
            ] {
                let (label, text) = IdleReceipt::Final(outcome).details(lang);
                assert_eq!(label, format!("{outcome:?}"));
                assert_ne!(text, notice);
                assert_eq!(text, receipt(outcome, lang));
            }
        }
    }

    #[test]
    fn receipts_require_proof_and_distinguish_uncertainty() {
        use SubmitOutcome::*;
        for result in [Unavailable, Ambiguous, Unloaded, Working, Rejected] {
            assert!(receipt(result, Lang::En).contains("not sent"));
        }
        assert!(receipt(Unknown, Lang::En).contains("before sending again"));
        assert!(receipt(Interjected, Lang::En).contains("interjection"));
        assert!(receipt(Started, Lang::En).contains("new turn"));
    }
}
