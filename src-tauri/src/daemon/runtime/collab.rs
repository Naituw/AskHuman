//! Phase 1 collaboration actions share one identity check and one delivery gate.
use super::{agent_control, now_ms, AgentKind, AppConfig, Lang, ServerState};
use crate::agents::{
    collab::{
        policy::resolve_target, ActivityStatus, CollabAction, CollabCaller, CollabRequest,
        PeerAuditEntry, Quiescence,
    },
    detect,
    messenger::{DeliveryAdapter, MessageRequest, Sender},
    transcript_full::{self, TranscriptEvent},
};
use crate::config::CollabPolicy;
use crate::models::{MessagePrompt, OptionItem, OutputFormat, Question};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

enum VerifiedCaller {
    Agent {
        kind: AgentKind,
        session_id: String,
        title: Option<String>,
    },
    HumanScript,
}

impl VerifiedCaller {
    fn sender(&self) -> Sender {
        match self {
            Self::Agent {
                kind,
                session_id,
                title,
            } => Sender::Agent {
                from_kind: *kind,
                from_session_id: session_id.clone(),
                from_title: title.clone(),
            },
            Self::HumanScript => Sender::human("cli-script"),
        }
    }
    fn is_self(&self, r: &Value) -> bool {
        matches!(self,Self::Agent{kind,session_id,..} if r["kind"]==kind.as_str() && r["sessionId"]==*session_id)
    }
}

fn verify(state: &ServerState, c: &CollabCaller) -> Option<VerifiedCaller> {
    if c.pid == 0 {
        return None;
    }
    let process = detect::inspect_process(c.pid)?;
    // The CLI and the MCP server are roles of the same executable as this daemon.
    #[cfg(any(target_os = "macos", windows))]
    if !crate::path_identity::equivalent(process.executable.as_deref()?, &state.exe_path) {
        return None;
    }
    use detect::CollabAncestry;
    let ancestry = detect::collab_ancestry(c.pid)?;
    let (kind, session_id) = match ancestry {
        CollabAncestry::Session(kind, pid) => {
            state.agents.active_session_by_pid(Some(kind), pid)?
        }
        CollabAncestry::Outside
            if c.human_script_candidate
                && !c.mcp_bound
                && c.kind.is_none()
                && c.session_id.is_none()
                && c.antigravity_candidates.is_empty() =>
        {
            #[cfg(target_os = "macos")]
            {
                let env = detect::process_env(c.pid)?;
                if detect::detect_running_agent_from(&env).is_some()
                    || AgentKind::ALL
                        .iter()
                        .any(|k| env.contains_key(detect::session_id_env_var(*k)))
                {
                    return None;
                }
            }
            return Some(VerifiedCaller::HumanScript);
        }
        CollabAncestry::Shared(_) | CollabAncestry::Outside => {
            let kind = c.kind?;
            if matches!(ancestry,CollabAncestry::Shared(Some(host)) if host!=kind) {
                return None;
            }
            let sid = if c.mcp_bound
                && process
                    .command_line
                    .as_deref()?
                    .split_whitespace()
                    .any(|a| a == "mcp")
            {
                c.session_id.clone()?
            } else if ancestry == CollabAncestry::Shared(Some(AgentKind::Antigravity)) {
                let mut active = c
                    .antigravity_candidates
                    .iter()
                    .filter(|id| state.agents.has_active_session(kind, id));
                let id = active.next()?;
                if active.next().is_some() {
                    return None;
                }
                #[cfg(target_os = "macos")]
                if detect::antigravity_session_candidate(&detect::process_env(c.pid)?).as_ref()
                    != Some(id)
                {
                    return None;
                }
                id.clone()
            } else {
                return None;
            };
            if !state.agents.has_active_session(kind, &sid)
                || state.agents.pid_of(kind, &sid).is_some()
            {
                return None;
            }
            (kind, sid)
        }
    };
    if c.kind.is_some_and(|hint| hint != kind)
        || c.session_id.as_ref().is_some_and(|id| *id != session_id)
        || !crate::development::session::native_binding_allowed(kind, &session_id)
    {
        return None;
    }
    let title = state.agents.cached_session_title(kind, &session_id);
    Some(VerifiedCaller::Agent {
        kind,
        session_id,
        title,
    })
}

pub(super) fn record_ask(state: &ServerState, entry: &super::RequestEntry, status: ActivityStatus) {
    if entry.request().r#async {
        return;
    }
    if let (Some(kind), Some(id)) = (entry.agent_family(), entry.agent_session_id.as_deref()) {
        state
            .activity_timeline
            .ask(kind, id, &entry.request_id, status, now_ms());
    }
}

fn key(r: &Value) -> (AgentKind, &str) {
    (
        AgentKind::parse(r["kind"].as_str().unwrap()).unwrap(),
        r["sessionId"].as_str().unwrap(),
    )
}

fn quiescence(state: &ServerState, r: &Value) -> Quiescence {
    let (kind, id) = key(r);
    if r["state"] == "ended" {
        return Quiescence::Ended;
    }
    if state.registry.waiting_for_session(id) {
        return Quiescence::WaitingHuman;
    }
    if kind == AgentKind::Antigravity {
        if state.antigravity_trees.parked_on_tasks(id) {
            return Quiescence::ParkedOnBackground;
        }
        if state.antigravity_trees.has_running_descendants(id) {
            return Quiescence::WaitingChildren;
        }
    }
    if r["state"] == "working" {
        Quiescence::Working
    } else if matches!(
        r["lastTurnResult"]["outcome"].as_str(),
        Some("failed" | "incomplete")
    ) {
        Quiescence::Failed
    } else {
        Quiescence::Idle
    }
}

fn status(state: &ServerState, r: &Value) -> Value {
    let q = quiescence(state, r);
    json!({"kind":r["kind"],"sessionId":r["sessionId"],"title":r["title"],"cwd":r["cwd"],
        "terminal":r["terminal"],"state":r["state"],"quiescence":q.as_str(),"currentTool":r["currentTool"],
        "turnSteps":r["turnSteps"].as_u64().unwrap_or(0),"waitingHuman":q==Quiescence::WaitingHuman,
        "activeElapsedSecs":r["activeElapsedSecs"],"lastTurnResult":r["lastTurnResult"],"lastActivity":r["lastActivity"]})
}

fn list(
    state: &ServerState,
    caller: &VerifiedCaller,
    rows: &[Value],
    all: bool,
    tree: bool,
    title: Option<String>,
    limit: usize,
) -> Value {
    let title = title.map(|s| s.to_lowercase());
    let mut rows: Vec<_> = rows
        .iter()
        .filter(|r| {
            (all || r["state"] != "ended")
                && title.as_ref().is_none_or(|t| {
                    r["title"]
                        .as_str()
                        .unwrap_or_default()
                        .to_lowercase()
                        .contains(t)
                })
        })
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r["lastActivity"].as_u64()));
    let sessions: Vec<_> = rows
        .into_iter()
        .take(limit)
        .map(|r| {
            let mut item = status(state, r);
            item.as_object_mut().unwrap().remove("lastTurnResult");
            item["shortId"] = json!(key(r).1.chars().take(8).collect::<String>());
            item["isSelf"] = json!(caller.is_self(r));
            if tree {
                item["parentSessionId"] = r["parentSessionId"].clone();
                item["depth"] = json!(r["spawnDepth"].as_u64().unwrap_or(0));
            }
            item
        })
        .collect();
    json!({"ok":true,"pendingInboxCount":0,"sessions":sessions})
}

fn messages(
    doc: transcript_full::TranscriptDoc,
    limit: usize,
    max: usize,
) -> (Vec<Value>, usize, bool) {
    let mut clipped = doc.truncated_head || doc.partial;
    let mut texts: Vec<_> = doc
        .events
        .into_iter()
        .filter_map(|e| match e {
            TranscriptEvent::UserText { text, at, .. } => Some(("user", text, at)),
            TranscriptEvent::AssistantText { text, at, .. } => Some(("assistant", text, at)),
            _ => None,
        })
        .collect();
    let total = texts.len();
    clipped |= total > limit;
    let tail = texts
        .drain(total.saturating_sub(limit)..)
        .map(|(role, text, at)| {
            let count = text.chars().count();
            // transcript_full::trunc appends an ellipsis beyond its own 8,000-character bound.
            let cut = count > max || (count == 8001 && text.ends_with('…'));
            clipped |= cut;
            let text: String = text.chars().take(max).collect();
            json!({"role":role,"text":text,"at":at,"clipped":cut})
        })
        .collect();
    (tail, total, clipped)
}

async fn read(
    state: &ServerState,
    r: &Value,
    limit: Option<usize>,
    max: Option<usize>,
    full: bool,
) -> Result<Value, String> {
    let (kind, id) = key(r);
    let session = id.to_owned();
    let limit = limit.unwrap_or(if full { 20 } else { 6 }).min(20);
    let max = max.unwrap_or(if full { 20000 } else { 1200 }).min(20000);
    let mut result = json!({"ok":true,"status":status(state,r),"activity":state.activity_timeline.recent(kind,id,if full{20}else{10})});
    let transcript = tokio::task::spawn_blocking(move || {
        transcript_full::load_events(kind, &session).map(|doc| messages(doc, limit, max))
    })
    .await
    .map_err(|e| e.to_string())?;
    let (tail, total, clipped) = transcript.unwrap_or_else(|error| {
        result["transcriptError"] = json!(error);
        (vec![], 0, false)
    });
    result["messages"] = json!(tail);
    result["clipped"] = json!(clipped);
    result["totalMessages"] = json!(total);
    Ok(result)
}

fn error(code: &str) -> Value {
    json!({"ok":false,"code":code})
}

async fn wait(
    state: &ServerState,
    caller: &VerifiedCaller,
    target: Option<String>,
    any: bool,
    secs: u64,
) -> Result<Value, String> {
    if target.is_some() == any {
        return Ok(error("invalidTarget"));
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs.clamp(1, 300));
    let mut tracked = HashSet::new();
    let mut timed_out = false;
    let mut selected = None;
    loop {
        // Register before sampling so a concurrent transition always wakes this iteration.
        let notified = state.collab_notify.notified();
        let snapshot = state.agents.snapshot();
        let rows = snapshot.as_array().unwrap();
        let ready = if let Some(target) = &target {
            if selected.is_none() {
                let row = match resolve_target(rows, target) {
                    Ok(r) => r,
                    Err(e) => return Ok(e),
                };
                let (k, id) = key(row);
                selected = Some((k, id.to_owned()));
            }
            let Some(r) = rows.iter().find(|r| {
                let (k, id) = key(r);
                selected
                    .as_ref()
                    .is_some_and(|(kind, sid)| *kind == k && sid == id)
            }) else {
                return Ok(error("sessionNotFound"));
            };
            (timed_out || quiescence(state, r).is_terminal_for_wait()).then_some(r)
        } else {
            let mut ready = None;
            for r in rows.iter().filter(|r| !caller.is_self(r)) {
                let (k, id) = key(r);
                let session = (k, id.to_owned());
                if !quiescence(state, r).is_terminal_for_wait() {
                    tracked.insert(session);
                } else if tracked.contains(&session) {
                    ready = Some(r);
                    break;
                }
            }
            if tracked.is_empty() {
                return Ok(error("noActiveSessions"));
            }
            ready
        };
        if let Some(r) = ready {
            let session = read(state, r, None, None, false).await?;
            return Ok(json!({"ok":true,"timedOut":timed_out,"session":session}));
        }
        if timed_out {
            return Ok(json!({"ok":true,"timedOut":true,"session":null}));
        }
        timed_out = tokio::time::Instant::now() >= deadline
            || tokio::time::timeout_at(deadline, notified).await.is_err();
    }
}

fn remember(
    state: &ServerState,
    from: AgentKind,
    to: AgentKind,
    choice: usize,
) -> Result<(), String> {
    let mut live = state.config.lock().unwrap();
    let mut cfg = AppConfig::try_load_without_secrets().map_err(|e| e.to_string())?;
    let key = format!("{}->{}", from.as_str(), to.as_str());
    let rules = &mut cfg.agent_collaboration;
    match choice {
        1 | 4 => {
            rules.pairs.insert(
                key,
                if choice == 1 {
                    CollabPolicy::Allow
                } else {
                    CollabPolicy::Deny
                },
            );
        }
        2 => {
            rules
                .targets
                .insert(to.as_str().into(), CollabPolicy::Allow);
            rules.pairs.remove(&key);
        }
        _ => unreachable!(),
    }
    cfg.save_to(&crate::paths::config_file())
        .map_err(|e| format!("Cannot save collaboration policy: {e}"))?;
    live.agent_collaboration = cfg.agent_collaboration;
    Ok(())
}

async fn authorize(
    state: &ServerState,
    lang: Lang,
    from: AgentKind,
    entry: &PeerAuditEntry,
    cwd: &str,
) -> Result<bool, String> {
    let to = entry.to_kind.as_str();
    let pair = format!("{} → {to}", from.as_str());
    let (source, question, options) = match lang {
        Lang::Zh => (
            "Agent 协作",
            "允许发送消息并唤醒此会话吗？",
            [
                "仅本次允许".into(),
                format!("总是允许 {pair}"),
                format!("总是允许所有 → {to}"),
                "拒绝".into(),
                format!("总是拒绝 {pair}"),
            ],
        ),
        Lang::En => (
            "Agent collaboration",
            "Allow this message to wake the session?",
            [
                "Allow once".into(),
                format!("Always allow {pair}"),
                format!("Always allow all → {to}"),
                "Deny".into(),
                format!("Always deny {pair}"),
            ],
        ),
    };
    let prompt = format!(
        "{} → {to}:{} {}\n{cwd}\n\n{}",
        entry.from_label,
        entry.to_session_id,
        entry.to_title.as_deref().unwrap_or_default(),
        entry.summary
    );
    let task = crate::ipc::TaskRequest {
        caller_cwd: None,
        native_request_id: Some(format!("collab/{}", entry.id)),
        message: MessagePrompt::new(prompt, vec![]),
        questions: vec![Question::new(
            question.into(),
            options
                .iter()
                .map(|o| OptionItem::new(o.clone(), false))
                .collect(),
        )],
        is_markdown: false,
        source: source.into(),
        lang: lang.code().into(),
        project: cwd.into(),
        select_only: true,
        single: true,
        output_format: OutputFormat::Json,
        record_history: true,
        stop_confirmation: false,
        agent_kind: Some(from.as_str().into()),
        agent_session_id: entry.from_session_id.clone(),
        agent_session_candidate: None,
        mcp_instance_id: None,
        agent_pid: None,
        caller_pid: 0,
        from_mcp: false,
        perf_id: String::new(),
        perf_autodismiss: false,
        whats_next: false,
        r#async: false,
        ask_user_question: false,
        escalate: false,
        escalation_reason: None,
    };
    let (stdout, code) = crate::client::internal_ask(task, &Mutex::new(None)).await;
    if code != 0 {
        return Ok(false);
    }
    let reply: Value =
        serde_json::from_str(&stdout).map_err(|e| format!("Invalid authorization reply: {e}"))?;
    if reply["action"] != "answer" {
        return Ok(false);
    }
    let selected = &reply["answers"][0]["selected_options"];
    let choice = options.iter().position(|o| selected == &json!([o]));
    if let Some(i @ (1 | 2 | 4)) = choice {
        remember(state, from, entry.to_kind, i)?;
    }
    Ok(matches!(choice, Some(0..=2)))
}

fn check_send(q: Quiescence, no_wake: bool, idle_only: bool) -> Result<bool, &'static str> {
    match q {
        Quiescence::Ended if no_wake => Err("notWorking"),
        Quiescence::Ended => Err("sessionEnded"),
        Quiescence::WaitingHuman => Err("waitingHuman"),
        Quiescence::WaitingChildren | Quiescence::WaitingSupervisor => Err("targetWaiting"),
        Quiescence::Failed | Quiescence::Idle if no_wake => Err("notWorking"),
        Quiescence::Failed | Quiescence::Idle => Ok(true),
        _ if idle_only => Err("targetWorking"),
        _ => Ok(false),
    }
}

async fn send(
    state: &Arc<ServerState>,
    cfg: &AppConfig,
    caller: &VerifiedCaller,
    r: &Value,
    action: CollabAction,
) -> Result<Value, String> {
    let CollabAction::Send {
        message,
        attachments,
        no_wake,
        idle_only,
        dry_run,
        ..
    } = action
    else {
        unreachable!()
    };
    if message.trim().is_empty() && attachments.is_empty() {
        return Ok(error("emptyMessage"));
    }
    if caller.is_self(r) {
        return Ok(error("selfSend"));
    }
    let (kind, id) = key(r);
    let q = quiescence(state, r);
    let wake = match check_send(q, no_wake, idle_only) {
        Ok(w) => w,
        Err(code) => return Ok(error(code)),
    };
    let sender = caller.sender();
    let (from_kind, from_id, label) = match caller {
        VerifiedCaller::Agent {
            kind, session_id, ..
        } => (
            Some(*kind),
            Some(session_id.clone()),
            format!("{}:{session_id}", kind.as_str()),
        ),
        VerifiedCaller::HumanScript => (None, None, "cli-script".into()),
    };
    let policy = cfg.agent_collaboration.resolve_policy(from_kind, kind);
    let Some(messenger) = agent_control::messenger_for(state, r, &agent_control::LiveChats) else {
        return Ok(error("sessionNotFound"));
    };
    if messenger.state == crate::agents::messenger::EffectiveState::WaitingHuman {
        return Ok(error("waitingHuman"));
    }
    let target = format!("{}:{id}", kind.as_str());
    if dry_run {
        let plan = messenger.can_send(&sender);
        return Ok(
            json!({"ok":true,"dryRun":true,"target":target,"sender":sender,"quiescence":q.as_str(),
            "tier":plan.ok().map(|t|t.tier()),"transport":plan.ok().map(|t|t.name()),"reason":plan.err(),
            "policy":policy.as_str(),"wouldWake":wake,"requiresApproval":wake && from_kind.is_some() && policy==CollabPolicy::Ask}),
        );
    }
    if let Err(e) = state
        .collab_rate_limiter
        .lock()
        .unwrap()
        .check(&label, &target, Instant::now())
    {
        return Ok(e);
    }
    let mut summary = message.chars().take(240).collect::<String>();
    if !attachments.is_empty() {
        summary.push_str(&format!(" [{} files]", attachments.len()));
    }
    let mut request = MessageRequest::new(kind, id, sender, &message, attachments);
    request.allow_wake = wake;
    let mut audit = PeerAuditEntry {
        id: request.operation_id.clone(),
        at: now_ms(),
        from_kind,
        from_session_id: from_id,
        from_label: label,
        to_kind: kind,
        to_session_id: id.into(),
        to_title: r["title"].as_str().map(str::to_owned),
        action: "send".into(),
        summary,
        outcome: "denied".into(),
        transport: None,
    };
    let lang = Lang::resolve(&cfg.general.language);
    if let Some(from) = from_kind.filter(|_| wake) {
        let allowed = match policy {
            CollabPolicy::Allow => true,
            CollabPolicy::Deny => false,
            CollabPolicy::Ask => {
                authorize(
                    state,
                    lang,
                    from,
                    &audit,
                    r["cwd"].as_str().unwrap_or_default(),
                )
                .await?
            }
        };
        if !allowed {
            state
                .collab_audit
                .append(audit)
                .map_err(|e| e.to_string())?;
            return Ok(error("policyDenied"));
        }
    }
    let outcome = agent_control::deliver_agent_message(state, &request, messenger.state).await;
    let mut result = agent_control::console_receipt(outcome, lang);
    let accepted = result["status"] == "accepted";
    result["ok"] = json!(accepted);
    result["operationId"] = json!(audit.id);
    audit.at = now_ms();
    audit.outcome = result["status"].as_str().unwrap().into();
    audit.transport = result["delivery"]["transport"]
        .as_str()
        .or_else(|| result["delivery"]["tier"].as_str())
        .map(str::to_owned);
    if accepted {
        if let (Some(k), Some(sid)) = (from_kind, &audit.from_session_id) {
            state
                .activity_timeline
                .message(k, sid, "sent", target, &audit.summary, audit.at);
        }
        state.activity_timeline.message(
            kind,
            id,
            "received",
            audit.from_label.clone(),
            &audit.summary,
            audit.at,
        );
        state.watch.notify.notify_one();
    } else {
        result["code"] = result["reason"]
            .as_str()
            .unwrap_or("deliveryUnknown")
            .into();
    }
    if let Err(e) = state.collab_audit.append(audit) {
        result["auditError"] = json!(e.to_string());
        super::log(&format!("Cannot persist collaboration delivery: {e:#}"));
    }
    Ok(result)
}

pub(super) async fn handle(
    state: &Arc<ServerState>,
    request: CollabRequest,
) -> Result<Value, String> {
    let cfg = AppConfig::load_without_secrets();
    if !cfg.agent_collaboration.enabled {
        return Ok(error("agentCollaborationDisabled"));
    }
    let shared = state.clone();
    let CollabRequest { caller, action } = request;
    let Some(caller) = tokio::task::spawn_blocking(move || verify(&shared, &caller))
        .await
        .map_err(|e| e.to_string())?
    else {
        return Ok(error("unidentifiedCaller"));
    };
    match action {
        CollabAction::History { session, limit } => {
            let rows = state
                .collab_audit
                .query(session.as_deref(), limit.unwrap_or(30))
                .map_err(|e| e.to_string())?;
            Ok(json!({"ok":true,"entries":rows}))
        }
        CollabAction::Wait {
            target,
            any,
            timeout_secs,
        } => wait(state, &caller, target, any, timeout_secs.unwrap_or(60)).await,
        _ => {
            let snapshot = state.agents.snapshot();
            let rows = snapshot.as_array().unwrap();
            match &action {
                CollabAction::List {
                    all,
                    tree,
                    title,
                    limit,
                } => Ok(list(
                    state,
                    &caller,
                    rows,
                    *all,
                    *tree,
                    title.clone(),
                    limit.unwrap_or(50),
                )),
                CollabAction::Read {
                    target,
                    limit,
                    max_chars,
                    full,
                } => match resolve_target(rows, target) {
                    Ok(r) => read(state, r, *limit, *max_chars, *full).await,
                    Err(e) => Ok(e),
                },
                CollabAction::Send { target, .. } => match resolve_target(rows, target) {
                    Ok(r) => send(state, &cfg, &caller, r, action).await,
                    Err(e) => Ok(e),
                },
                _ => unreachable!(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::LifecycleEvent;

    #[test]
    fn folded_children_block_idle_only_while_running() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let row = json!({"kind":"antigravity","sessionId":"root","state":"idle"});
        state.antigravity_trees.link("root", "child");
        assert_eq!(quiescence(&state, &row), Quiescence::WaitingChildren);
        state
            .antigravity_trees
            .record("child", super::super::antigravity_tree::Seen::Final);
        assert_eq!(quiescence(&state, &row), Quiescence::Idle);
        state.antigravity_trees.park_for_test("root");
        assert_eq!(quiescence(&state, &row), Quiescence::ParkedOnBackground);
    }

    #[test]
    fn a_claim_without_a_process_is_never_an_identity() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        state
            .agents
            .upsert_working(AgentKind::Pi, "sender", None, None);
        let mut claim = CollabCaller {
            human_script_candidate: true,
            ..Default::default()
        };
        assert!(verify(&state, &claim).is_none());
        claim.mcp_bound = true;
        claim.kind = Some(AgentKind::Pi);
        claim.session_id = Some("sender".into());
        assert!(verify(&state, &claim).is_none());
    }

    #[tokio::test]
    async fn working_delivery_uses_attributed_hook_and_records_both_sides() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        state
            .agents
            .upsert_working(AgentKind::Claude, "receiver", None, None);
        let mut cfg = AppConfig::default();
        cfg.agent_collaboration.default_policy = CollabPolicy::Deny;
        let caller = VerifiedCaller::Agent {
            kind: AgentKind::Pi,
            session_id: "sender".into(),
            title: None,
        };
        let action = CollabAction::Send {
            target: "receiver".into(),
            message: "hello".into(),
            attachments: vec![],
            no_wake: false,
            idle_only: false,
            dry_run: false,
        };
        let snapshot = state.agents.snapshot();
        let result = send(&state, &cfg, &caller, &snapshot[0], action)
            .await
            .unwrap();
        assert_eq!(result["ok"], true, "{result}");
        assert_eq!(state.interject.pending_count("receiver"), 1);
        assert_eq!(
            state.collab_audit.query(Some("receiver"), 1).unwrap()[0].from_kind,
            Some(AgentKind::Pi)
        );
        assert_eq!(
            state.activity_timeline.recent(AgentKind::Pi, "sender", 1)[0].name,
            "sent"
        );
        assert_eq!(
            state
                .activity_timeline
                .recent(AgentKind::Claude, "receiver", 1)[0]
                .name,
            "received"
        );
    }

    #[test]
    fn only_user_and_assistant_messages_are_counted_and_clipped_by_scalar() {
        let doc = transcript_full::TranscriptDoc {
            truncated_head: false,
            partial: false,
            events: vec![
                TranscriptEvent::UserText {
                    text: "question".into(),
                    at: None,
                    at_label: None,
                },
                TranscriptEvent::Meta("meta".into()),
                TranscriptEvent::AssistantText {
                    text: "完成了".into(),
                    at: Some(5),
                    at_label: None,
                },
            ],
        };
        let (tail, count, clipped) = messages(doc, 1, 2);
        assert_eq!(count, 2);
        assert!(clipped);
        assert_eq!(
            tail,
            vec![json!({"role":"assistant","text":"完成","at":5,"clipped":true})]
        );
    }

    #[test]
    fn send_modes_protect_paused_and_terminal_sessions() {
        use Quiescence::*;
        for q in [Idle, Failed] {
            assert_eq!(check_send(q, false, true), Ok(true));
            assert_eq!(check_send(q, true, false), Err("notWorking"));
        }
        for q in [Working, ParkedOnBackground] {
            assert_eq!(check_send(q, false, true), Err("targetWorking"));
            assert_eq!(check_send(q, true, false), Ok(false));
        }
        for q in [Ended, WaitingHuman, WaitingChildren, WaitingSupervisor] {
            assert!(check_send(q, false, false).is_err());
        }
    }

    #[tokio::test]
    async fn wait_any_ignores_self_and_already_idle_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let kind = AgentKind::Dsh;
        let caller = VerifiedCaller::Agent {
            kind,
            session_id: "self".into(),
            title: None,
        };
        for id in ["self", "idle", "other"] {
            state.agents.upsert_working(kind, id, None, None);
        }
        state.agents.force_idle("idle");
        let waiting = wait(&state, &caller, None, true, 60);
        tokio::pin!(waiting);
        tokio::select! {biased; r=&mut waiting=>panic!("unexpected {r:?}"),_=tokio::task::yield_now()=>{}}
        state.agents.force_idle("other");
        state
            .activity_timeline
            .record(kind, "other", LifecycleEvent::TurnEnd, None, false, 20);
        let result = waiting.await.unwrap();
        assert_eq!(result["timedOut"], false);
        assert_eq!(result["session"]["status"]["sessionId"], "other");
        assert_eq!(result["session"]["activity"][0]["name"], "TurnEnd");
        let immediate = wait(&state, &caller, Some("dsh:oth".into()), false, 60)
            .await
            .unwrap();
        assert_eq!(immediate["session"]["status"]["quiescence"], "idle");
    }

    #[tokio::test]
    async fn dry_run_does_not_consume_budget_or_audit_and_wake_denial_is_audited() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let kind = AgentKind::Dsh;
        state.agents.upsert_working(kind, "receiver", None, None);
        state.agents.force_idle("receiver");
        let mut cfg = AppConfig::default();
        cfg.agent_collaboration
            .pairs
            .insert("pi->dsh".into(), CollabPolicy::Deny);
        let caller = VerifiedCaller::Agent {
            kind: AgentKind::Pi,
            session_id: "sender".into(),
            title: None,
        };
        let action = |dry_run| CollabAction::Send {
            target: "receiver".into(),
            message: "hello".into(),
            attachments: vec![],
            no_wake: false,
            idle_only: false,
            dry_run,
        };
        let snapshot = state.agents.snapshot();
        for _ in 0..7 {
            let plan = send(&state, &cfg, &caller, &snapshot[0], action(true))
                .await
                .unwrap();
            assert_eq!(plan["policy"], "deny");
        }
        assert!(state.collab_audit.query(None, 30).unwrap().is_empty());
        let result = send(&state, &cfg, &caller, &snapshot[0], action(false))
            .await
            .unwrap();
        assert_eq!(result["code"], "policyDenied");
        assert_eq!(
            state.collab_audit.query(Some("sender"), 30).unwrap()[0].outcome,
            "denied"
        );
    }
}
