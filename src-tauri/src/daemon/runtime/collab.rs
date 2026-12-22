//! Agent collaboration actions share one identity check and one delivery gate.
use super::{
    agent_control, now_ms, AgentKind, AppConfig, Lang, RenderOutcome, RequestEntry, ServerState,
    TaskRequest,
};
use crate::agents::collab::{
    supervision::{
        format_inbox_pointer, ChildNotice, ClosedReason, NoticeKind, PointerItem, Session,
        INBOX_TAG, MAX_REWORK_ROUNDS, REWORK_LIMIT,
    },
    ReplyQuestionAnswer,
};
use crate::agents::messenger::{DeliveryOutcome, EffectiveState, Transport};
use crate::agents::{
    collab::{
        policy::resolve_target, ActivityStatus, CollabAction, CollabCaller, CollabRequest,
        PeerAuditEntry, Quiescence, SpawnPermission,
    },
    detect,
    messenger::{DeliveryAdapter, MessageRequest, Sender},
    transcript_full::{self, TranscriptEvent},
};
use crate::config::{AgentCollaborationConfig, CollabPolicy};
use crate::models::{AskRequest, ChannelAction, ChannelResult, QuestionAnswer};
use crate::models::{MessagePrompt, OptionItem, OutputFormat, Question};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::{
    collections::{HashMap, HashSet},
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
    fn identity(&self) -> (Option<AgentKind>, Option<String>, String) {
        match self {
            Self::Agent {
                kind, session_id, ..
            } => (
                Some(*kind),
                Some(session_id.clone()),
                format!("{}:{session_id}", kind.as_str()),
            ),
            Self::HumanScript => (None, None, "cli-script".into()),
        }
    }

    fn session(&self) -> Option<Session> {
        match self {
            Self::Agent {
                kind, session_id, ..
            } => Some((*kind, session_id.clone())),
            Self::HumanScript => None,
        }
    }

    fn owns_child(&self, row: &Value) -> bool {
        matches!(self,Self::Agent{kind,session_id,..} if
            (row["supervisorKind"]==kind.as_str() && row["supervisorSessionId"]==*session_id) ||
            (row["parentKind"]==kind.as_str() && row["parentSessionId"]==*session_id))
    }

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

#[cfg(any(target_os = "macos", windows, test))]
fn same_executable(peer_exe: &str, daemon_exe: &str) -> bool {
    if crate::path_identity::equivalent(peer_exe, daemon_exe) {
        return true;
    }
    match (
        std::fs::canonicalize(peer_exe),
        std::fs::canonicalize(daemon_exe),
    ) {
        (Ok(left), Ok(right)) => {
            crate::path_identity::equivalent(&left.to_string_lossy(), &right.to_string_lossy())
        }
        _ => false,
    }
}

fn verify(state: &ServerState, c: &CollabCaller) -> Option<VerifiedCaller> {
    if c.pid == 0 {
        return None;
    }
    let process = detect::inspect_process(c.pid)?;
    // The CLI and the MCP server are roles of the same executable as this daemon.
    #[cfg(any(target_os = "macos", windows))]
    if !same_executable(process.executable.as_deref()?, &state.exe_path) {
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
    if !state.registry.supervised_for_child(kind, id).is_empty() {
        return Quiescence::WaitingSupervisor;
    }
    if state.registry.waiting_for_session(id) {
        return Quiescence::WaitingHuman;
    }
    if has_working_children(state, id) {
        return Quiescence::WaitingChildren;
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
        "parentSessionId":r["parentSessionId"],"parentKind":r["parentKind"],"spawnLabel":r["spawnLabel"],
        "spawnDepth":r["spawnDepth"].as_u64().unwrap_or(0),"supervisorSessionId":r["supervisorSessionId"],
        "supervisorKind":r["supervisorKind"],"placementLabel":r["placementLabel"],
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
    let counts = state.registry.pending_inbox_counts();
    let sessions: Vec<_> = rows
        .into_iter()
        .take(limit)
        .map(|r| {
            let mut item = status(state, r);
            item.as_object_mut().unwrap().remove("lastTurnResult");
            item["shortId"] = json!(key(r).1.chars().take(8).collect::<String>());
            item["isSelf"] = json!(caller.is_self(r));
            let (kind,id) = key(r);
            item["pendingInboxCount"] = json!(counts.get(id).copied().unwrap_or_default());
            if let Some(entry) = state.registry.supervised_for_child(kind,id).first() {
                item["pendingRequest"] = json!({"reqId":entry.request_id,"kind":request_kind(entry),
                    "summary":crate::daemon::request::preview_of(entry.request()),"createdAt":entry.show.created_at_ms});
            }
            if tree {
                item["depth"] = json!(r["spawnDepth"].as_u64().unwrap_or(0));
            }
            item
        })
        .collect();
    let count = caller
        .session()
        .and_then(|(_, sid)| counts.get(&sid).copied())
        .unwrap_or_default();
    json!({"ok":true,"pendingInboxCount":count,"sessions":sessions})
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
    let mut result =
        json!({"ok":true,"activity":state.activity_timeline.recent(kind,id,if full{20}else{10})});
    let transcript = tokio::task::spawn_blocking(move || {
        transcript_full::load_events(kind, &session).map(|doc| messages(doc, limit, max))
    })
    .await
    .map_err(|e| e.to_string())?;
    let (tail, total, clipped) = transcript.unwrap_or_else(|error| {
        result["transcriptError"] = json!(error);
        (vec![], 0, false)
    });
    result["status"] = status(state, r);
    if let Some(entry) = state.registry.supervised_for_child(kind, id).first() {
        result["pendingRequest"] = request_view(state, entry, true, false);
    }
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
    // An already idle supervised child is ready immediately. Unrelated idle sessions are not.
    let mut tracked: HashSet<_> = caller
        .session()
        .filter(|_| any)
        .map(|(_, sid)| state.agents.supervised_children_of(&sid))
        .unwrap_or_default()
        .into_iter()
        .collect();
    let mut children_only = !tracked.is_empty();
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
            if let Some(sup) = caller.session() {
                if let Some(entry) = state
                    .registry
                    .supervised_requests_for(sup.0, &sup.1)
                    .first()
                {
                    let child = child_of(entry);
                    if let Some(row) = rows.iter().find(|r| key(r) == (child.0, child.1.as_str())) {
                        let session = read(state, row, None, None, false).await?;
                        return Ok(json!({"ok":true,"timedOut":false,"session":session}));
                    }
                }
            }
            if !children_only
                && rows
                    .iter()
                    .any(|r| caller.owns_child(r) && !quiescence(state, r).is_terminal_for_wait())
            {
                children_only = true;
                tracked.clear();
            }
            for r in rows.iter().filter(|r| !caller.is_self(r)) {
                let (k, id) = key(r);
                let session = (k, id.to_owned());
                // An adopted child loses its supervisor link when the session ends.
                if children_only && !caller.owns_child(r) && !tracked.contains(&session) {
                    continue;
                }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Approval {
    AllowOnce,
    AllowPair,
    AllowTarget,
    Deny,
    DenyPair,
}

fn approval_options(
    lang: Lang,
    from: AgentKind,
    to: AgentKind,
    adopting: bool,
) -> Vec<(Approval, String)> {
    use Approval::*;
    let to = to.as_str();
    let pair = format!("{} → {to}", from.as_str());
    let mut options = match lang {
        Lang::Zh => vec![
            (AllowOnce, "仅本次允许".into()),
            (AllowPair, format!("总是允许 {pair}（创建、唤醒和托管）")),
            (AllowTarget, format!("总是允许所有 → {to}（创建和唤醒）")),
            (Deny, "拒绝".into()),
            (DenyPair, format!("总是拒绝 {pair}（创建、唤醒和托管）")),
        ],
        Lang::En => vec![
            (AllowOnce, "Allow once".into()),
            (
                AllowPair,
                format!("Always allow {pair} (spawn, wake, adopt)"),
            ),
            (
                AllowTarget,
                format!("Always allow all → {to} (spawn, wake)"),
            ),
            (Deny, "Deny".into()),
            (DenyPair, format!("Always deny {pair} (spawn, wake, adopt)")),
        ],
    };
    if adopting {
        options.retain(|(choice, _)| *choice != AllowTarget);
    }
    options
}

fn remember(from: AgentKind, to: AgentKind, choice: Approval) -> Result<(), String> {
    let key = format!("{}->{}", from.as_str(), to.as_str());
    AppConfig::update_agent_collaboration(|rules| match choice {
        Approval::AllowPair | Approval::DenyPair => {
            rules.pairs.insert(
                key,
                if choice == Approval::AllowPair {
                    CollabPolicy::Allow
                } else {
                    CollabPolicy::Deny
                },
            );
        }
        Approval::AllowTarget => {
            rules
                .targets
                .insert(to.as_str().into(), CollabPolicy::Allow);
            rules.pairs.remove(&key);
        }
        _ => unreachable!(),
    })
    .map_err(|e| format!("Cannot save collaboration policy: {e}"))?;
    Ok(())
}

async fn authorize(
    lang: Lang,
    from: AgentKind,
    entry: &PeerAuditEntry,
    cwd: &str,
) -> Result<bool, String> {
    let to = entry.to_kind.as_str();
    let spawning = entry.action == "spawn";
    let adopting = entry.action == "adopt";
    let options = approval_options(lang, from, entry.to_kind, adopting);
    let (source, question) = match lang {
        Lang::Zh => (
            "Agent 协作",
            if adopting {
                "允许该 Agent 托管目标会话并回答其 AskHuman 请求吗？"
            } else if spawning {
                "允许创建该子 Agent 吗？"
            } else {
                "允许发送消息并唤醒此会话吗？"
            },
        ),
        Lang::En => (
            "Agent collaboration",
            if adopting {
                "Allow this Agent to supervise the target session and answer its AskHuman questions?"
            } else if spawning {
                "Allow spawning this Agent?"
            } else {
                "Allow this message to wake the session?"
            },
        ),
    };
    let prompt = format!(
        "{} → {to}{} {}\n{cwd}\n\n{}",
        entry.from_label,
        if spawning {
            String::new()
        } else {
            format!(":{}", entry.to_session_id)
        },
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
                .map(|(_, label)| OptionItem::new(label.clone(), false))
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
    let Some((choice, _)) = options
        .into_iter()
        .find(|(_, label)| selected == &json!([label]))
    else {
        return Ok(false);
    };
    if matches!(
        choice,
        Approval::AllowPair | Approval::AllowTarget | Approval::DenyPair
    ) {
        remember(from, entry.to_kind, choice)?;
    }
    Ok(matches!(
        choice,
        Approval::AllowOnce | Approval::AllowPair | Approval::AllowTarget
    ))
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
    let (from_kind, from_id, label) = caller.identity();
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
                authorize(lang, from, &audit, r["cwd"].as_str().unwrap_or_default()).await?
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
    let gate = state.agent_controls.send_gate.lock().await;
    let outcome =
        agent_control::deliver_agent_message(state, &request, messenger.state, gate).await;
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

#[derive(Default)]
pub(super) struct PendingSpawns(HashMap<String, PendingSpawn>);

struct PendingSpawn {
    agent: AgentKind,
    cwd: String,
    parent_kind: Option<AgentKind>,
    parent_session_id: Option<String>,
    spawn_label: Option<String>,
    title: Option<String>,
    spawn_depth: u8,
    supervisor: Option<(AgentKind, String)>,
    placement_label: Option<String>,
    created_at: Instant,
    resolved_session: Option<(AgentKind, String)>,
}

impl PendingSpawns {
    const TTL: Duration = Duration::from_secs(1800);

    fn prune(&mut self) {
        self.0.retain(|_, p| p.created_at.elapsed() < Self::TTL);
    }

    fn reserve(&mut self, key: String, pending: PendingSpawn) -> Result<(), &'static str> {
        self.prune();
        if self.0.len() >= 128 {
            let oldest = self
                .0
                .iter()
                .filter(|(_, p)| p.resolved_session.is_some() && p.placement_label.is_some())
                .min_by_key(|(_, p)| p.created_at)
                .map(|(id, _)| id.clone())
                .ok_or("tooManyPendingSpawns")?;
            self.0.remove(&oldest);
        }
        self.0.insert(key, pending);
        Ok(())
    }

    pub(super) fn arm(&mut self, key: &str, launch_id: &str) -> Result<(), String> {
        let pending = self.0.remove(key).ok_or("spawnExpired")?;
        self.0.insert(launch_id.to_owned(), pending);
        Ok(())
    }

    pub(super) fn cwd(&self, id: &str, kind: AgentKind) -> Option<String> {
        self.0
            .get(id)
            .filter(|p| p.agent == kind && p.created_at.elapsed() < Self::TTL)
            .map(|p| p.cwd.clone())
    }

    fn count(&self, parent: &str) -> usize {
        self.0
            .values()
            .filter(|p| {
                p.parent_session_id.as_deref() == Some(parent)
                    && (p.resolved_session.is_none() || p.placement_label.is_none())
            })
            .count()
    }
}

impl PendingSpawn {
    fn bind(&self, state: &ServerState, sid: &str) -> bool {
        if let (Some(kind), Some(id)) = (self.parent_kind, self.parent_session_id.as_deref()) {
            if !state.agents.set_spawn_lineage(
                self.agent,
                sid,
                kind,
                id,
                self.spawn_label.as_deref(),
                self.spawn_depth,
                self.supervisor.as_ref().map(|(k, s)| (*k, s.as_str())),
                self.placement_label.as_deref(),
            ) {
                return false;
            }
        }
        if let Some(title) = self.title.as_deref() {
            let baseline = state.agents.cached_session_title(self.agent, sid);
            if crate::agents::session_titles::set_with_baseline(
                self.agent,
                sid,
                title,
                baseline.as_deref(),
            )
            .is_ok()
            {
                state
                    .agents
                    .set_explicit_title(self.agent, sid, Some(title), baseline.as_deref());
            }
        }
        true
    }
}

// The hook can arrive before open_spawn_terminal returns the actual placement.
// Whichever side arrives second binds the complete lineage exactly once.
pub(super) fn observe_spawn(state: &ServerState, id: &str, kind: AgentKind, sid: &str) -> bool {
    let mut pending = state.pending_spawns.lock().unwrap();
    pending.prune();
    let Some(p) = pending.0.get_mut(id) else {
        return false;
    };
    if p.agent != kind || p.resolved_session.is_some() {
        return false;
    }
    let ready = p.placement_label.is_some();
    if ready && !p.bind(state, sid) {
        return false;
    }
    p.resolved_session = Some((kind, sid.into()));
    ready
}

fn guardrails(
    cfg: &AgentCollaborationConfig,
    parent_depth: u8,
    children: usize,
    permission: SpawnPermission,
) -> Result<u8, &'static str> {
    let depth = parent_depth.saturating_add(1);
    if depth > cfg.max_depth || depth >= 16 {
        return Err("maxDepthExceeded");
    }
    if children >= cfg.max_children_per_parent as usize {
        return Err("maxChildrenExceeded");
    }
    if permission == SpawnPermission::Yolo && !cfg.allow_yolo_spawn {
        return Err("yoloNotAllowed");
    }
    Ok(depth)
}

async fn wait_for_spawn(state: &ServerState, id: &str) -> Option<String> {
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let notified = state.collab_notify.notified();
            {
                let pending = state.pending_spawns.lock().unwrap();
                let p = pending.0.get(id)?;
                if let Some((_, sid)) = &p.resolved_session {
                    return Some(sid.clone());
                }
            }
            notified.await;
        }
    })
    .await
    .unwrap_or_default()
}

async fn spawn(
    state: &Arc<ServerState>,
    cfg: &AppConfig,
    caller: &VerifiedCaller,
    action: CollabAction,
) -> Result<Value, String> {
    use crate::agents::{model_catalog::ModelChoice, title_sync::clean_title};
    use crate::integrations::{agent_launch, terminal_placement::SpawnPlacementRequest};
    let CollabAction::Spawn {
        agent,
        mut task,
        cwd,
        title,
        label,
        model,
        effort,
        permission,
        placement,
        keep_open,
        detached,
    } = action
    else {
        unreachable!()
    };
    if task.trim().is_empty() {
        return Ok(error("emptyTask"));
    }
    let (from_kind, parent_id, from_label) = caller.identity();
    let parent = from_kind.zip(parent_id.as_deref());
    let inherited = parent.and_then(|(k, id)| state.agents.cwd_of(k, id));
    let cwd = match cwd {
        Some(path) if path.trim().is_empty() => return Ok(error("missingCwd")),
        Some(path) => std::path::Path::new(inherited.as_deref().unwrap_or_default()).join(path),
        None => std::path::PathBuf::from(inherited.unwrap_or_default()),
    };
    if !cwd.is_absolute() || !cwd.is_dir() {
        return Ok(error("missingCwd"));
    }
    let cwd = cwd.to_string_lossy().into_owned();
    let choice = ModelChoice::new(model, effort);
    choice.check_for(agent)?;
    let title = title.as_deref().and_then(clean_title).map(|t| t.text);
    let label = label.as_deref().and_then(clean_title).map(|t| t.text);
    let rules = &cfg.agent_collaboration;
    let check = |pending: &mut PendingSpawns| {
        pending.prune();
        match parent {
            Some((_, id)) => guardrails(
                rules,
                state.agents.spawn_depth_of(id),
                state.agents.active_children_count(id) + pending.count(id),
                permission,
            ),
            None => Ok(0),
        }
    };
    if let Err(code) = check(&mut state.pending_spawns.lock().unwrap()) {
        return Ok(error(code));
    }
    let mut audit = PeerAuditEntry {
        id: uuid::Uuid::new_v4().to_string(),
        at: now_ms(),
        from_kind,
        from_session_id: parent_id.clone(),
        from_label,
        to_kind: agent,
        to_session_id: String::new(),
        to_title: title.clone(),
        action: "spawn".into(),
        summary: format!(
            "permission={}  label={}\n{}",
            match permission {
                SpawnPermission::AgentDefault => "default",
                SpawnPermission::Yolo => "yolo",
                SpawnPermission::ReadOnly => "read-only",
            },
            label.as_deref().unwrap_or("-"),
            task.chars().take(240).collect::<String>()
        ),
        outcome: "denied".into(),
        transport: None,
    };
    if permission == SpawnPermission::ReadOnly {
        task.insert_str(0, "Read-only task. Do not change files or system state, or run commands with side effects.\n\n");
    }
    agent_launch::validate_task_body(&task, false)?;
    let lang = Lang::resolve(&cfg.general.language);
    let allowed = match (rules.resolve_policy(from_kind, agent), from_kind) {
        (CollabPolicy::Deny, _) => false,
        (CollabPolicy::Ask, Some(from)) => authorize(lang, from, &audit, &cwd).await?,
        _ => true,
    };
    if !allowed {
        state
            .collab_audit
            .append(audit)
            .map_err(|e| e.to_string())?;
        return Ok(error("policyDenied"));
    }
    let supervisor = parent.filter(|_| !detached);
    let parent_pid = parent.and_then(|(k, id)| state.agents.pid_of(k, id));
    let request = SpawnPlacementRequest {
        parent_pid,
        parent_terminal: parent_pid
            .and_then(detect::terminal_kind)
            .map(str::to_owned),
        mode: placement.unwrap_or(rules.rex_placement),
        keep_open,
        label: label.clone().or_else(|| title.clone()),
    };
    // Recheck and reserve together after the potentially long authorization.
    let depth = {
        let mut pending = state.pending_spawns.lock().unwrap();
        let depth = match check(&mut pending) {
            Ok(d) => d,
            Err(code) => return Ok(error(code)),
        };
        let entry = PendingSpawn {
            agent,
            cwd: cwd.clone(),
            parent_kind: from_kind,
            parent_session_id: parent_id.clone(),
            spawn_label: label.clone(),
            title: title.clone(),
            spawn_depth: depth,
            supervisor: supervisor.map(|(k, s)| (k, s.into())),
            placement_label: None,
            created_at: Instant::now(),
            resolved_session: None,
        };
        if let Err(code) = pending.reserve(audit.id.clone(), entry) {
            return Ok(error(code));
        }
        depth
    };
    let mut key = audit.id.clone();
    let launch = super::task_launch::CollabSpawn {
        agent,
        task,
        cwd,
        title,
        choice,
        permission,
        parent_id: parent_id.clone(),
        label,
        request,
        lang,
    };
    let mut started = match super::task_launch::start_collab_spawn(state, launch, &mut key).await {
        Ok(started) => started,
        Err(reason) => {
            state.pending_spawns.lock().unwrap().0.remove(&key);
            audit.outcome = "failed".into();
            state
                .collab_audit
                .append(audit)
                .map_err(|e| e.to_string())?;
            return Ok(json!({"ok":false,"code":"spawnFailed","reason":reason}));
        }
    };
    let bound = {
        let mut pending = state.pending_spawns.lock().unwrap();
        let p = pending.0.get_mut(&key).ok_or("spawnExpired")?;
        p.placement_label = Some(started.placement_label.clone());
        if let Some(sid) = &started.session_id {
            p.resolved_session = Some((agent, sid.clone()));
        }
        let bound = if let Some((_, sid)) = &p.resolved_session {
            if !p.bind(state, sid) {
                pending.0.remove(&key);
                return Ok(error("lineageConflict"));
            }
            true
        } else {
            false
        };
        if started.launch_id.is_none() {
            pending.0.remove(&key);
        }
        bound
    };
    if bound {
        state.agents.persist();
        super::broadcast_agents_state(state);
        state.collab_notify.notify_waiters();
    }
    if let Some(id) = &started.launch_id {
        started.session_id = wait_for_spawn(state, id).await;
    }
    let status = if started.session_id.is_some() {
        "started"
    } else {
        "launched"
    };
    audit.at = now_ms();
    audit.outcome = status.into();
    audit.transport = Some(started.route.into());
    audit.to_session_id = started.session_id.clone().unwrap_or_default();
    if let Some((k, sid)) = parent {
        state.activity_timeline.message(
            k,
            sid,
            "spawn",
            agent.as_str().into(),
            &audit.summary,
            audit.at,
        );
    }
    if let Some(sid) = &started.session_id {
        state.activity_timeline.message(
            agent,
            sid,
            "spawned",
            audit.from_label.clone(),
            &audit.summary,
            audit.at,
        );
    }
    let mut result = json!({"ok":true,"status":status,"agent":agent.as_str(),"route":started.route,
        "sessionId":started.session_id,"launchId":started.launch_id,"placementLabel":started.placement_label,
        "parentSessionId":parent_id,"supervisorSessionId":supervisor.map(|(_,id)|id),"spawnDepth":depth});
    if let Err(e) = state.collab_audit.append(audit) {
        result["auditError"] = json!(e.to_string());
    }
    Ok(result)
}

pub(super) async fn handle(
    state: &Arc<ServerState>,
    request: CollabRequest,
) -> Result<Value, String> {
    let cfg = AppConfig::load_without_secrets();
    if !cfg.agent_collaboration.enabled {
        state.config.lock().unwrap().agent_collaboration.enabled = false;
        promote_all_supervised_to_human(state);
        return Ok(error("agentCollaborationDisabled"));
    }
    let shared = state.clone();
    let CollabRequest { caller, action } = request;
    let mcp = caller.mcp_bound;
    let Some(caller) = tokio::task::spawn_blocking(move || verify(&shared, &caller))
        .await
        .map_err(|e| e.to_string())?
    else {
        return Ok(error("unidentifiedCaller"));
    };
    match action {
        CollabAction::Inbox { request_id, full } => {
            Ok(inbox(state, &caller, request_id.as_deref(), full, mcp))
        }
        CollabAction::Reply { .. } => Ok(reply(state, &caller, action)),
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
        CollabAction::Spawn { .. } => spawn(state, &cfg, &caller, action).await,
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
                CollabAction::Adopt { target } | CollabAction::Detach { target } => {
                    let row = match resolve_target(rows, target) {
                        Ok(r) => r,
                        Err(e) => return Ok(e),
                    };
                    let (kind, id) = key(row);
                    let child = (kind, id.to_owned());
                    if matches!(action, CollabAction::Adopt { .. }) {
                        adopt(state, &cfg, &caller, child).await
                    } else {
                        Ok(detach(state, &caller, child))
                    }
                }
                CollabAction::Send { target, .. } => match resolve_target(rows, target) {
                    Ok(r) => send(state, &cfg, &caller, r, action).await,
                    Err(e) => Ok(e),
                },
                _ => unreachable!(),
            }
        }
    }
}

fn task_session(task: &TaskRequest) -> Option<Session> {
    Some((
        AgentKind::parse(task.agent_kind.as_deref()?)?,
        task.agent_session_id.clone()?,
    ))
}

fn active_supervisor(state: &ServerState, child: &Session) -> Option<Session> {
    let sup = state.agents.supervisor_of(child.0, &child.1)?;
    if state.agents.has_active_session(sup.0, &sup.1) {
        Some(sup)
    } else {
        None
    }
}

pub(super) fn task_supervisor(state: &ServerState, task: &TaskRequest) -> Option<Session> {
    if task.stop_confirmation
        || task.native_request_id.is_some()
        || task.ask_user_question
        || task.message.development.is_some()
        || !state.config.lock().unwrap().agent_collaboration.enabled
    {
        return None;
    }
    active_supervisor(state, &task_session(task)?)
}

fn child_of(entry: &RequestEntry) -> Session {
    (
        entry.agent_family().unwrap(),
        entry.agent_session_id.clone().unwrap(),
    )
}

fn notify(state: &Arc<ServerState>) {
    state.collab_notify.notify_waiters();
    super::broadcast_agents_state(state);
}

fn supervisor_label(sup: &Session) -> String {
    format!(
        "supervisor {}:{}",
        sup.0.as_str(),
        sup.1
            .chars()
            .take(8)
            .filter(|c| !c.is_control())
            .collect::<String>()
    )
}

type RegisteredAsk = (
    Arc<RequestEntry>,
    tokio::sync::mpsc::UnboundedReceiver<RenderOutcome>,
    bool,
);

/// Choose the route and publish the entry under the same lock as detach and session cleanup.
pub(super) fn register_ask(
    state: &Arc<ServerState>,
    task: TaskRequest,
    console_id: Option<String>,
    escalated: Option<crate::models::EscalationReason>,
    recovery: Option<Arc<crate::daemon::recovery::RequestContext>>,
    restoring: bool,
) -> anyhow::Result<RegisteredAsk> {
    let store = &state.collab_supervision;
    let _routing = store.routing.lock().unwrap();
    let mut supervisor = if task.r#async {
        None
    } else {
        task_supervisor(state, &task)
    };
    let mut note = None;
    if restoring {
        // A previously human-visible request stays human-visible, including after an override.
        let saved = recovery.as_ref().unwrap().load::<Value>("supervision")?;
        if let Some(saved) = saved {
            note = saved["note"].as_str().map(str::to_owned);
            if saved["human"] == true {
                supervisor = None;
            }
        } else {
            supervisor = None;
        }
    }
    if let Some(child) = task_session(&task) {
        if let Some(sup) = &supervisor {
            if let Some(reason) = store.guard(&child, task.whats_next, &state.activity_timeline) {
                note = Some(format!("[AskHuman · {}] {reason}", supervisor_label(sup)));
                supervisor = None;
            }
        } else if state.agents.supervisor_of(child.0, &child.1).is_some()
            && active_supervisor(state, &child).is_none()
        {
            state.agents.clear_supervisor(child.0, &child.1);
            store.forget(&child);
            state.agents.persist();
        }
    }
    let supervised = supervisor.is_some();
    let source = recovery
        .as_ref()
        .and_then(|_| super::SessionInterjections::for_task(state, &task));
    let (entry, rx) = state
        .registry
        .create_routed(task, console_id, escalated, recovery, source, supervisor)?;
    if let Some(note) = note {
        entry.present_escalation(note);
    }
    if supervised || entry.escalation_note.lock().unwrap().is_some() {
        save_route(&entry, !supervised);
    }
    if supervised {
        let weak = Arc::downgrade(state);
        let _ = entry.on_remove.set(Box::new(move |entry| {
            if let Some(state) = weak.upgrade() {
                finish_supervised(&state, entry);
            }
        }));
    }
    Ok((entry, rx, supervised))
}

fn save_route(entry: &RequestEntry, human: bool) {
    if let Some(context) = &entry.request().recovery {
        if let Err(e) = context.save(
            "supervision",
            &json!({"human": human, "note": *entry.escalation_note.lock().unwrap()}),
        ) {
            super::log(&format!("cannot checkpoint supervision route: {e}"));
        }
    }
}

pub(super) fn announce_request(state: &Arc<ServerState>, entry: &RequestEntry, restore: bool) {
    let _routing = state.collab_supervision.routing.lock().unwrap();
    let supervisor = entry.supervised_by.lock().unwrap().clone();
    let Some(sup) = supervisor else { return };
    if restore {
        if let Err(error) = entry.coordinator.restore_answer() {
            super::log(&format!("cannot resume supervised answer: {error}"));
        }
    }
    entry.coordinator.mark_surfaces_settled();
    if !entry.coordinator.is_finalizing() {
        deliver_pointer(state, &sup);
    }
    notify(state);
}

fn terminal_reason(entry: &RequestEntry) -> ClosedReason {
    match entry.coordinator.winner_channel_id().as_deref() {
        Some("supervisor") => ClosedReason::Replied,
        Some(_) => ClosedReason::AnsweredByHuman,
        None => ClosedReason::CallerDisconnected,
    }
}

fn finish_supervised(state: &Arc<ServerState>, entry: &RequestEntry) {
    let store = &state.collab_supervision;
    let _routing = store.routing.lock().unwrap();
    let supervisor = entry.supervised_by.lock().unwrap().take();
    if let Some(sup) = supervisor {
        let reason = terminal_reason(entry);
        if reason == ClosedReason::CallerDisconnected && store.reason(&entry.request_id).is_none() {
            let child = child_of(entry);
            store.clear_child_notices(child.0, &child.1, None);
        }
        store.close(&entry.request_id, reason);
        reconcile_supervisor_pointer(state, &sup);
    }
    notify(state);
}

fn request_kind(entry: &RequestEntry) -> &'static str {
    if entry.request().whats_next {
        "whats_next"
    } else {
        "ask"
    }
}

fn pointer_items(state: &ServerState, sup: &Session) -> Vec<PointerItem> {
    let mut items: Vec<_> = state
        .registry
        .supervised_requests_for(sup.0, &sup.1)
        .iter()
        .map(|entry| {
            let child = child_of(entry);
            let title = state.agents.cached_session_title(child.0, &child.1);
            let kind = if entry.request().whats_next {
                format!(
                    "whats_next (round {}/{MAX_REWORK_ROUNDS})",
                    state.collab_supervision.rounds(&child)
                )
            } else {
                "ask".into()
            };
            PointerItem {
                id: entry.request_id.clone(),
                child,
                title,
                kind,
                summary: crate::daemon::request::preview_of(entry.request()),
            }
        })
        .collect();
    items.extend(
        state
            .collab_supervision
            .notices(sup)
            .into_iter()
            .map(|n| PointerItem {
                id: n.id,
                child: (n.child_kind, n.child_session_id),
                title: n.child_title,
                kind: json!(n.kind).as_str().unwrap().into(),
                summary: n.summary,
            }),
    );
    items
}

fn reconcile_supervisor_pointer(state: &ServerState, sup: &Session) {
    let items = pointer_items(state, sup);
    if items.is_empty() {
        state.interject.remove_tagged_notice(&sup.1, INBOX_TAG);
    } else {
        state
            .interject
            .update_tagged_notice(&sup.1, INBOX_TAG, &format_inbox_pointer(&items));
    }
}

fn queue_pointer(state: &ServerState, sup: &Session) -> bool {
    let items = pointer_items(state, sup);
    if items.is_empty() {
        return false;
    }
    let sender = Sender::SystemNotice {
        code: format!("tagged/{INBOX_TAG}"),
    };
    let request = MessageRequest::new(sup.0, &sup.1, sender, &format_inbox_pointer(&items), vec![]);
    matches!(
        Transport::hook(sup.0).send_hook(&request, &state.interject),
        Some(DeliveryOutcome::HookQueued { .. })
    )
}

pub(super) fn restore_failed_delivery(
    state: &ServerState,
    kind: AgentKind,
    id: &str,
    mut delivery: crate::agents::interject::InterjectDelivery,
    receipts: Vec<String>,
) {
    let pointer = delivery.exclude_notice(INBOX_TAG);
    state.interject.requeue_front(id, delivery, receipts);
    if pointer {
        let _routing = state.collab_supervision.routing.lock().unwrap();
        if state.agents.has_active_session(kind, id) {
            queue_pointer(state, &(kind, id.to_owned()));
        }
    }
}

fn deliver_pointer(state: &Arc<ServerState>, sup: &Session) {
    if queue_pointer(state, sup) {
        wake_if_idle(state, sup);
    }
}

fn wake_if_idle(state: &Arc<ServerState>, sup: &Session) {
    if state.registry.waiting_for_session(&sup.1) || state.agents.session_working(sup.0, &sup.1) {
        return;
    }
    // Working sessions use the coalescible hook tier. Idle wakes must carry a real Agent
    // identity, as ordinary system notices are never permitted to start a turn.
    let state = state.clone();
    let sup = sup.clone();
    tokio::spawn(async move {
        let Some(result) = deliver_idle_wake(&state, &sup).await else {
            return;
        };
        if let DeliveryOutcome::Rejected { reason } = result {
            if reason != "terminalLeftover" {
                let _routing = state.collab_supervision.routing.lock().unwrap();
                if state.agents.has_active_session(sup.0, &sup.1) {
                    queue_pointer(&state, &sup);
                }
            }
        }
        notify(&state);
    });
}

async fn deliver_idle_wake(state: &Arc<ServerState>, sup: &Session) -> Option<DeliveryOutcome> {
    // Leave the pointer revocable while another send owns the gate.
    let gate = state.agent_controls.send_gate.lock().await;
    let request = {
        let _routing = state.collab_supervision.routing.lock().unwrap();
        if !state.agents.has_active_session(sup.0, &sup.1)
            || state.agents.session_working(sup.0, &sup.1)
            || state.registry.waiting_for_session(&sup.1)
            || !state.interject.remove_tagged_notice(&sup.1, INBOX_TAG)
        {
            return None;
        }
        let items = pointer_items(state, sup);
        let first = items.first()?;
        let sender = Sender::Agent {
            from_kind: first.child.0,
            from_session_id: first.child.1.clone(),
            from_title: first.title.clone(),
        };
        MessageRequest::new(sup.0, &sup.1, sender, &format_inbox_pointer(&items), vec![])
    };
    Some(agent_control::deliver_agent_message(state, &request, EffectiveState::Idle, gate).await)
}

fn make_notice(
    state: &ServerState,
    child: &Session,
    kind: NoticeKind,
    summary: &str,
) -> ChildNotice {
    ChildNotice {
        id: uuid::Uuid::new_v4().to_string(),
        at: now_ms(),
        child_kind: child.0,
        child_session_id: child.1.clone(),
        child_title: state.agents.cached_session_title(child.0, &child.1),
        kind,
        summary: crate::preview_line::preview_line(summary, 240),
    }
}

pub(super) fn child_note(state: &Arc<ServerState>, task: &TaskRequest, id: &str) -> bool {
    let _routing = state.collab_supervision.routing.lock().unwrap();
    let Some(sup) = task_supervisor(state, task) else {
        return false;
    };
    let mut notice = make_notice(
        state,
        &task_session(task).unwrap(),
        NoticeKind::ChildNote,
        &task.message.text,
    );
    id.clone_into(&mut notice.id);
    state.collab_supervision.push_notice(&sup, notice);
    deliver_pointer(state, &sup);
    notify(state);
    true
}

pub(super) fn finish_answer(
    state: &Arc<ServerState>,
    entry: &RequestEntry,
    mut outcome: RenderOutcome,
) -> RenderOutcome {
    if outcome.exit_code != 0 || !entry.coordinator.answered() {
        return outcome;
    }
    if let (Some(kind), Some(sid)) = (entry.agent_family(), &entry.agent_session_id) {
        let _routing = state.collab_supervision.routing.lock().unwrap();
        let session = (kind, sid.clone());
        if entry.escalation_note.lock().unwrap().is_some()
            && entry.coordinator.winner_channel_id().as_deref() != Some("supervisor")
        {
            state.collab_supervision.human_resolved(&session);
        }
        let n = pointer_items(state, &session).len();
        if n > 0 {
            let line = format!("[AskHuman Inbox: {n} pending — run AskHuman agents inbox]");
            if entry.request().output_format == OutputFormat::Json
                && (!entry.request().whats_next
                    || entry.coordinator.winner_channel_id().as_deref() == Some("supervisor"))
            {
                outcome.stdout =
                    crate::cli::output::append_status(&outcome.stdout, &line, true, None);
            } else {
                outcome.stdout.push('\n');
                outcome.stdout.push_str(&line);
            }
            state.interject.remove_tagged_notice(sid, INBOX_TAG);
        }
    }
    outcome
}

fn has_working_children(state: &ServerState, sid: &str) -> bool {
    !state.agents.working_supervised_children_of(sid).is_empty()
}

pub(super) fn defer_stop(state: &ServerState, task: &TaskRequest) -> bool {
    let Some(session) = task_session(task) else {
        return false;
    };
    state.config.lock().unwrap().agent_collaboration.enabled
        && (active_supervisor(state, &session).is_some()
            || has_working_children(state, &session.1)
            || !pointer_items(state, &session).is_empty())
}

pub(super) async fn stop_decision(state: &Arc<ServerState>, task: &TaskRequest) -> String {
    let session = task_session(task).unwrap();
    loop {
        let changed = state.collab_notify.notified();
        {
            let _routing = state.collab_supervision.routing.lock().unwrap();
            if !state.config.lock().unwrap().agent_collaboration.enabled {
                return json!({"action":"cancel"}).to_string();
            }
            let items = pointer_items(state, &session);
            if !items.is_empty() {
                state.interject.remove_tagged_notice(&session.1, INBOX_TAG);
                return json!({"action":"answer","answers":[{"user_input":format_inbox_pointer(&items)}]}).to_string();
            }
            if !has_working_children(state, &session.1)
                || !state.agents.has_active_session(session.0, &session.1)
            {
                return json!({"action":"cancel"}).to_string();
            }
        }
        changed.await;
    }
}

/// Called with the routing lock. The original submit handler keeps its waiter and result stream.
fn promote_entry_to_human(
    state: &Arc<ServerState>,
    entry: &Arc<RequestEntry>,
    reason: ClosedReason,
    explanation: &str,
) -> bool {
    let mut owner = entry.supervised_by.lock().unwrap();
    if owner.is_none()
        || entry.coordinator.is_finalizing()
        || entry.human_dispatched.swap(true, Ordering::SeqCst)
    {
        return false;
    }
    let sup = owner.take().unwrap();
    let explanation = state
        .collab_supervision
        .handoff_note(&child_of(entry), explanation);
    let note = format!("[AskHuman · {}] {explanation}", supervisor_label(&sup));
    entry.present_escalation(note);
    save_route(entry, true);
    entry
        .coordinator
        .promote_supervisor(Arc::new(super::GuiHelperPopupChannel::new(
            entry.request_id.clone(),
            entry.gui.clone(),
        )));
    drop(owner);
    state.collab_supervision.close(&entry.request_id, reason);
    reconcile_supervisor_pointer(state, &sup);
    let state = state.clone();
    let entry = entry.clone();
    tokio::spawn(async move {
        if !entry.coordinator.is_finalizing() {
            let mut warnings: super::Writer = Box::new(tokio::io::sink());
            super::dispatch_entry_to_human(
                &state,
                &entry,
                &mut warnings,
                false,
                None,
                false,
                reason == ClosedReason::AnsweredByHuman,
            )
            .await;
        }
    });
    true
}

pub(super) fn promote_all_supervised_to_human(state: &Arc<ServerState>) {
    let store = &state.collab_supervision;
    let _routing = store.routing.lock().unwrap();
    store.clear_notices();
    for entry in state.registry.in_flight_entries() {
        promote_entry_to_human(
            state,
            &entry,
            ClosedReason::Detached,
            "Agent collaboration disabled. Please answer this request.",
        );
    }
    for sid in state.interject.pending_sessions() {
        state.interject.remove_tagged_notice(&sid, INBOX_TAG);
    }
    notify(state);
}

pub(super) fn gui_promote_supervised_request(state: &Arc<ServerState>, request_id: &str) -> Value {
    let _routing = state.collab_supervision.routing.lock().unwrap();
    if let Some(entry) = state.registry.ask(request_id) {
        if promote_entry_to_human(
            state,
            &entry,
            ClosedReason::AnsweredByHuman,
            "Human takeover requested.",
        ) {
            notify(state);
            return json!({"ok":true,"requestId":request_id,"action":"promoted"});
        }
    }
    closed_or_denied(state, request_id)
}

/// Hooks and native observers report accepted transitions through the same supervision path.
pub(super) fn observe_lifecycle(
    state: &Arc<ServerState>,
    kind: AgentKind,
    id: &str,
    event: crate::agents::LifecycleEvent,
    failed: bool,
) -> bool {
    use crate::agents::LifecycleEvent;
    match event {
        LifecycleEvent::TurnStart => state.collab_supervision.turn_started(&(kind, id.into())),
        LifecycleEvent::TurnEnd => return turn_ended(state, kind, id, failed),
        LifecycleEvent::SessionEnd => session_ended(state, kind, id, failed),
        _ => {}
    }
    false
}

fn turn_ended(state: &Arc<ServerState>, kind: AgentKind, id: &str, failed: bool) -> bool {
    let _routing = state.collab_supervision.routing.lock().unwrap();
    let child = (kind, id.to_owned());
    if state.interject.has_tagged_notice(id, INBOX_TAG) {
        wake_if_idle(state, &child);
    }
    let Some(sup) = active_supervisor(state, &child) else {
        return false;
    };
    if !state.config.lock().unwrap().agent_collaboration.enabled {
        return false;
    }
    if state.registry.supervised_for_child(kind, id).is_empty() {
        let result = state.agents.last_turn_result(kind, id);
        let failed = failed || result.as_ref().is_some_and(|r| r.outcome.needs_attention());
        let summary = result
            .and_then(|r| r.summary.or(r.reason))
            .unwrap_or_else(|| {
                if failed {
                    "Turn failed".into()
                } else {
                    "Turn finished".into()
                }
            });
        let notice = make_notice(
            state,
            &child,
            if failed {
                NoticeKind::Failed
            } else {
                NoticeKind::TurnEnd
            },
            &summary,
        );
        state.collab_supervision.push_notice(&sup, notice);
        deliver_pointer(state, &sup);
        notify(state);
    }
    true
}

pub(super) fn session_ended(state: &Arc<ServerState>, kind: AgentKind, id: &str, abnormal: bool) {
    let store = &state.collab_supervision;
    let _routing = store.routing.lock().unwrap();
    let child = (kind, id.to_owned());
    let approved = store.forget(&child);
    // The caller pipe can outlive its session, even after a request moved to Human.
    let supervisor = state.agents.clear_supervisor(kind, id);
    let mut entries = state.registry.in_flight_for_session(kind, id);
    if supervisor.is_none() {
        // Detached children can still have promoted questions. Leave independent sessions alone.
        entries.retain(|entry| {
            entry.supervised_by.lock().unwrap().is_some()
                || entry.escalation_note.lock().unwrap().is_some()
        });
    }
    for entry in &entries {
        store.close(&entry.request_id, ClosedReason::ChildExited);
        entry
            .coordinator
            .cancel_request("Child exited".into(), "childExited");
    }
    if let Some(sup) = &supervisor {
        let result = state.agents.last_turn_result(kind, id);
        let failed = result.as_ref().is_some_and(|r| r.outcome.needs_attention());
        let crashed = (failed || (!approved && (abnormal || !entries.is_empty())))
            && state.agents.has_active_session(sup.0, &sup.1);
        let error = crashed.then(|| {
            let summary = result
                .filter(|_| failed)
                .and_then(|r| r.reason.or(r.summary))
                .unwrap_or_else(|| "Child exited unexpectedly".into());
            (
                sup,
                make_notice(state, &child, NoticeKind::ChildExitedError, &summary),
            )
        });
        store.clear_child_notices(kind, id, error);
        if crashed {
            deliver_pointer(state, sup);
        } else {
            reconcile_supervisor_pointer(state, sup);
        }
    }
    let detached = state.agents.detach_children_of_supervisor(id);
    store.clear_supervisor_notices(id);
    state.interject.remove_tagged_notice(id, INBOX_TAG);
    let waiting = state.registry.supervised_requests_for(kind, id);
    for entry in &waiting {
        let child = child_of(entry);
        // If the same sweep ended both sessions, the child's exit owns cancellation.
        if !state.agents.has_active_session(child.0, &child.1) {
            continue;
        }
        promote_entry_to_human(
            state,
            entry,
            ClosedReason::Detached,
            "Supervisor exited. Please answer this request.",
        );
    }
    for session in &detached {
        store.forget(session);
    }
    if supervisor.is_some() || !detached.is_empty() || !waiting.is_empty() || !entries.is_empty() {
        super::prune_inbox(state);
        state.agents.persist();
        notify(state);
    }
}

fn audit_entry(
    state: &ServerState,
    caller: &VerifiedCaller,
    child: &Session,
    action: &str,
    summary: &str,
) -> PeerAuditEntry {
    let (from_kind, from_session_id, from_label) = caller.identity();
    PeerAuditEntry {
        id: uuid::Uuid::new_v4().to_string(),
        at: now_ms(),
        from_kind,
        from_session_id,
        from_label,
        to_kind: child.0,
        to_session_id: child.1.clone(),
        to_title: state.agents.cached_session_title(child.0, &child.1),
        action: action.into(),
        summary: summary.chars().take(240).collect(),
        outcome: "denied".into(),
        transport: None,
    }
}

fn audited(state: &Arc<ServerState>, mut audit: PeerAuditEntry, mut result: Value) -> Value {
    if result["ok"] == true {
        audit.outcome = result["action"].as_str().unwrap().to_owned();
        let peer = format!("{}:{}", audit.to_kind.as_str(), audit.to_session_id);
        if let (Some(k), Some(id)) = (audit.from_kind, &audit.from_session_id) {
            state
                .activity_timeline
                .message(k, id, &audit.action, peer, &audit.summary, audit.at);
        }
        state.activity_timeline.message(
            audit.to_kind,
            &audit.to_session_id,
            &audit.outcome,
            audit.from_label.clone(),
            &audit.summary,
            audit.at,
        );
        notify(state);
    }
    if let Err(e) = state.collab_audit.append(audit) {
        result["auditError"] = json!(e.to_string());
    }
    result
}

fn detach(state: &Arc<ServerState>, caller: &VerifiedCaller, child: Session) -> Value {
    let _routing = state.collab_supervision.routing.lock().unwrap();
    let Some(sup) = state.agents.supervisor_of(child.0, &child.1) else {
        return error("notSupervised");
    };
    if caller.session().is_some_and(|s| s != child && s != sup) {
        return error("notSupervisor");
    }
    state.agents.clear_supervisor(child.0, &child.1);
    state
        .collab_supervision
        .clear_child_notices(child.0, &child.1, None);
    for entry in state.registry.supervised_for_child(child.0, &child.1) {
        promote_entry_to_human(
            state,
            &entry,
            ClosedReason::Detached,
            "Supervision detached. Please answer this request.",
        );
    }
    state.collab_supervision.forget(&child);
    reconcile_supervisor_pointer(state, &sup);
    state.agents.persist();
    let audit = audit_entry(state, caller, &child, "detach", &supervisor_label(&sup));
    drop(_routing);
    audited(
        state,
        audit,
        json!({"ok":true,"action":"detached","childSessionId":child.1,"supervisorSessionId":sup.1}),
    )
}

pub(super) fn gui_detach_session(state: &Arc<ServerState>, agent: AgentKind, id: &str) -> Value {
    detach(state, &VerifiedCaller::HumanScript, (agent, id.into()))
}

fn assign_supervisor(
    state: &Arc<ServerState>,
    child: Session,
    sup: Session,
    audit: PeerAuditEntry,
) -> Value {
    let _routing = state.collab_supervision.routing.lock().unwrap();
    let old = state.agents.supervisor_of(child.0, &child.1);
    let changed = match state
        .agents
        .set_supervisor(child.0, &child.1, sup.0, &sup.1)
    {
        Err(code) => return audited(state, audit, error(code)),
        Ok(changed) => changed,
    };
    if changed {
        if let Some(previous) = old {
            state
                .collab_supervision
                .clear_child_notices(child.0, &child.1, None);
            let entries = state.registry.supervised_for_child(child.0, &child.1);
            for entry in &entries {
                *entry.supervised_by.lock().unwrap() = Some(sup.clone());
            }
            reconcile_supervisor_pointer(state, &previous);
            if !entries.is_empty() {
                deliver_pointer(state, &sup);
            }
        }
        state.agents.persist();
    }
    drop(_routing);
    audited(
        state,
        audit,
        json!({"ok":true,"action":"adopted","childSessionId":child.1,"supervisorSessionId":sup.1,"changed":changed}),
    )
}

pub(super) fn gui_adopt_session(
    state: &Arc<ServerState>,
    agent: AgentKind,
    id: &str,
    supervisor: AgentKind,
    sid: &str,
) -> Value {
    if !state.config.lock().unwrap().agent_collaboration.enabled {
        return error("agentCollaborationDisabled");
    }
    let child = (agent, id.into());
    let sup = (supervisor, sid.into());
    let audit = audit_entry(
        state,
        &VerifiedCaller::HumanScript,
        &child,
        "adopt",
        &supervisor_label(&sup),
    );
    assign_supervisor(state, child, sup, audit)
}

async fn adopt(
    state: &Arc<ServerState>,
    cfg: &AppConfig,
    caller: &VerifiedCaller,
    child: Session,
) -> Result<Value, String> {
    let Some(sup) = caller.session() else {
        return Ok(error("agentRequired"));
    };
    let audit = audit_entry(
        state,
        caller,
        &child,
        "adopt",
        "Supervise this session and answer its AskHuman questions.",
    );
    if child == sup {
        return Ok(error("supervisionCycle"));
    }
    if !state.agents.has_active_session(child.0, &child.1) {
        return Ok(error("sessionNotFound"));
    }
    let allowed = match cfg.agent_collaboration.resolve_adopt_policy(sup.0, child.0) {
        CollabPolicy::Allow => true,
        CollabPolicy::Deny => false,
        CollabPolicy::Ask => {
            authorize(
                Lang::resolve(&cfg.general.language),
                sup.0,
                &audit,
                &state.agents.cwd_of(child.0, &child.1).unwrap_or_default(),
            )
            .await?
        }
    };
    if !allowed {
        return Ok(audited(state, audit, error("policyDenied")));
    }
    Ok(assign_supervisor(state, child, sup, audit))
}

fn reply_example(id: &str, request: &AskRequest, mcp: bool) -> String {
    let (cli, args) = if request.whats_next {
        ("--approve-end".to_owned(), "approveEnd=true".to_owned())
    } else if request.questions.len() > 1 {
        let examples: Vec<_> = request
            .questions
            .iter()
            .enumerate()
            .map(|(i, q)| {
                if q.predefined_options.is_empty() {
                    json!({"question":i+1,"text":"..."})
                } else {
                    json!({"question":i+1,"options":["1"]})
                }
            })
            .collect();
        let answers = json!(examples);
        (
            format!("--answers-json '{answers}'"),
            format!("answers={answers}"),
        )
    } else if request
        .questions
        .first()
        .is_some_and(|q| !q.predefined_options.is_empty())
    {
        ("-o 1".into(), "options=[\"1\"]".into())
    } else {
        ("-- \"...\"".into(), "message=\"...\"".into())
    };
    if mcp {
        format!("agents(action=\"reply\", requestId=\"{id}\", {args})")
    } else {
        format!("AskHuman agents reply {id} {cli}")
    }
}

fn request_view(state: &ServerState, entry: &RequestEntry, full: bool, mcp: bool) -> Value {
    let req = entry.request();
    let child = child_of(entry);
    let mut clipped = false;
    let mut clip = |s: &str| {
        if !full {
            if let Some((index, _)) = s.char_indices().nth(6000) {
                clipped = true;
                return s[..index].to_owned();
            }
        }
        s.to_owned()
    };
    let message = clip(&req.message.text);
    let questions: Vec<_> = req
        .questions
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let options: Vec<_> = q
                .predefined_options
                .iter()
                .enumerate()
                .map(|(j, o)| json!({"index":j+1,"label":o.text,"recommended":o.recommended}))
                .collect();
            json!({"index":i+1,"question":clip(&q.message),"options":options})
        })
        .collect();
    json!({
        "reqId":entry.request_id, "childKind":child.0, "childSessionId":child.1,
        "childTitle":state.agents.cached_session_title(child.0,&child.1),
        "kind":request_kind(entry), "createdAt":entry.show.created_at_ms,
        "message":message, "clipped":clipped, "single":req.single, "selectOnly":req.select_only,
        "questions":questions, "files":req.message.files.iter().map(|f| &f.path).collect::<Vec<_>>(),
        "reworkRound":state.collab_supervision.rounds(&child),"maxReworkRounds":MAX_REWORK_ROUNDS,
        "replyExample":reply_example(&entry.request_id,req,mcp)
    })
}

pub(super) fn gui_read_supervisor_inbox(
    state: &Arc<ServerState>,
    kind: AgentKind,
    id: &str,
) -> Value {
    let _routing = state.collab_supervision.routing.lock().unwrap();
    let items: Vec<_> = state
        .registry
        .supervised_requests_for(kind, id)
        .iter()
        .map(|e| {
            let mut item = request_view(state, e, false, false);
            let fields = item.as_object_mut().unwrap();
            let request_id = fields.remove("reqId").unwrap();
            fields.insert("requestId".into(), request_id);
            if e.request().whats_next {
                item["kind"] = json!("whatsNext");
            }
            item
        })
        .collect();
    json!({"ok":true,"items":items})
}

fn inbox(
    state: &Arc<ServerState>,
    caller: &VerifiedCaller,
    id: Option<&str>,
    full: bool,
    mcp: bool,
) -> Value {
    let Some(sup) = caller.session() else {
        return error("agentRequired");
    };
    let _routing = state.collab_supervision.routing.lock().unwrap();
    let items: Vec<_> = state
        .registry
        .supervised_requests_for(sup.0, &sup.1)
        .iter()
        .filter(|e| id.is_none_or(|id| id == e.request_id))
        .map(|e| request_view(state, e, full, mcp))
        .collect();
    let notices = state.collab_supervision.drain_notices(sup.0, &sup.1);
    // Reading consumes only the notifications. The questions still belong to the coordinator.
    if id.is_none() {
        state.interject.remove_tagged_notice(&sup.1, INBOX_TAG);
    } else {
        reconcile_supervisor_pointer(state, &sup);
    }
    super::broadcast_agents_state(state);
    json!({"ok":true,"items":items,"notices":notices})
}

fn closed_or_denied(state: &ServerState, id: &str) -> Value {
    let reason = state.collab_supervision.reason(id).or_else(|| {
        state
            .registry
            .ask(id)
            .filter(|entry| {
                entry.coordinator.is_finalizing() && entry.supervised_by.lock().unwrap().is_some()
            })
            .map(|entry| terminal_reason(&entry))
    });
    if let Some(reason) = reason {
        json!({"ok":false,"code":"requestClosed","reason":reason,"requestId":id})
    } else {
        error("notSupervisor")
    }
}

fn validated_answers(
    request: &AskRequest,
    options: Vec<String>,
    mut answers: Vec<ReplyQuestionAnswer>,
    message: Option<String>,
    files: Vec<String>,
) -> Result<Vec<QuestionAnswer>, Value> {
    let n = request.questions.len();
    if n == 0
        || (!options.is_empty() && n != 1)
        || (!answers.is_empty() && (!options.is_empty() || message.is_some()))
    {
        return Err(error("invalidAnswerShape"));
    }
    let structured = !answers.is_empty();
    if !structured {
        answers.push(ReplyQuestionAnswer {
            question: 1,
            options,
            text: message,
        });
    }
    let mut result = vec![QuestionAnswer::default(); n];
    let mut seen = HashSet::new();
    for answer in answers {
        let number = answer.question;
        if number == 0 || number > n || !seen.insert(number) {
            return Err(
                json!({"ok":false,"code":"invalidQuestion","question":number,"questionCount":n}),
            );
        }
        let target = &mut result[number - 1];
        let choices = &request.questions[number - 1].predefined_options;
        let invalid = |code: &str| {
            json!({"ok":false,"code":code,"question":number,
            "validOptions":choices.iter().map(|o| &o.text).collect::<Vec<_>>()})
        };
        if request.single && answer.options.len() > 1 {
            return Err(invalid("singleChoiceRequired"));
        }
        for token in answer.options {
            let option = token
                .parse::<usize>()
                .ok()
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| choices.get(i))
                .or_else(|| choices.iter().find(|o| o.text == token));
            let Some(option) = option else {
                let mut err = invalid("invalidOption");
                err["option"] = token.into();
                return Err(err);
            };
            if !target.selected_options.contains(&option.text) {
                target.selected_options.push(option.text.clone());
            }
        }
        target.user_input = answer.text.filter(|s| !s.trim().is_empty());
    }
    result[0].files = files;
    if request.select_only {
        if let Some(i) = result.iter().position(|a| a.selected_options.is_empty()) {
            return Err(json!({"ok":false,"code":"selectionRequired","question":i+1,
                "validOptions":request.questions[i].predefined_options.iter().map(|o| &o.text).collect::<Vec<_>>()}));
        }
    }
    if structured && n > 1 {
        if let Some(i) = result
            .iter()
            .position(|a| a.selected_options.is_empty() && a.user_input.is_none())
        {
            return Err(json!({"ok":false,"code":"emptyAnswer","question":i+1}));
        }
    }
    if result
        .iter()
        .all(|a| a.selected_options.is_empty() && a.user_input.is_none() && a.files.is_empty())
    {
        return Err(error("emptyAnswer"));
    }
    Ok(result)
}

fn reply(state: &Arc<ServerState>, caller: &VerifiedCaller, action: CollabAction) -> Value {
    let CollabAction::Reply {
        request_id,
        options,
        answers,
        message,
        attachments,
        approve_end,
        escalate,
    } = action
    else {
        unreachable!()
    };
    let store = &state.collab_supervision;
    let _routing = store.routing.lock().unwrap();
    let Some(sup) = caller.session() else {
        return error("notSupervisor");
    };
    let Some(entry) = state.registry.ask(&request_id) else {
        return closed_or_denied(state, &request_id);
    };
    if entry.coordinator.is_finalizing()
        || entry.supervised_by.lock().unwrap().as_ref() != Some(&sup)
    {
        return closed_or_denied(state, &request_id);
    }
    let child = child_of(&entry);
    if active_supervisor(state, &child).as_ref() != Some(&sup) {
        return error("notSupervisor");
    }
    let request = entry.request();
    let mut result = json!({"ok":true,"requestId":request_id,"childSessionId":child.1});
    let message = message.filter(|s| !s.trim().is_empty());
    let mut audit = audit_entry(
        state,
        caller,
        &child,
        "reply",
        escalate
            .as_deref()
            .or(message.as_deref())
            .unwrap_or(&request_id),
    );
    audit.transport = Some("supervisor".into());
    if let Some(reason) = escalate {
        if reason.trim().is_empty()
            || approve_end
            || !options.is_empty()
            || !answers.is_empty()
            || message.is_some()
            || !attachments.is_empty()
        {
            return error("invalidEscalation");
        }
        if !promote_entry_to_human(state, &entry, ClosedReason::Escalated, &reason) {
            return closed_or_denied(state, &request_id);
        }
        result["action"] = json!("escalated");
    } else {
        let files = attachments.into_iter().map(|f| f.path).collect::<Vec<_>>();
        let answers = if request.whats_next {
            if !options.is_empty() || !answers.is_empty() {
                return error("invalidHandoff");
            }
            if approve_end {
                if !files.is_empty() {
                    return error("invalidHandoff");
                }
                let Some(end) = request
                    .questions
                    .first()
                    .and_then(|q| q.predefined_options.last())
                else {
                    return error("missingEndOption");
                };
                vec![QuestionAnswer {
                    selected_options: vec![end.text.clone()],
                    ..Default::default()
                }]
            } else {
                let Some(text) = &message else {
                    return error("reworkTextRequired");
                };
                if store.rounds(&child) >= MAX_REWORK_ROUNDS {
                    if !promote_entry_to_human(state, &entry, ClosedReason::Escalated, REWORK_LIMIT)
                    {
                        return closed_or_denied(state, &request_id);
                    }
                    result["action"] = json!("escalated");
                    result["reason"] = json!("reworkLimitReached");
                    drop(_routing);
                    return audited(state, audit, result);
                }
                vec![QuestionAnswer {
                    user_input: Some(text.clone()),
                    files,
                    ..Default::default()
                }]
            }
        } else {
            if approve_end {
                return error("notWhatsNext");
            }
            match validated_answers(request, options, answers, message.clone(), files) {
                Ok(answers) => answers,
                Err(error) => return error,
            }
        };
        let answer = ChannelResult {
            action: ChannelAction::Send,
            answers,
            ..ChannelResult::cancel("supervisor")
        };
        if !entry
            .coordinator
            .submit_attributed_answer(answer, supervisor_label(&sup))
        {
            if !entry.coordinator.is_finalizing() {
                return error("submissionFailed");
            }
            return closed_or_denied(state, &request_id);
        }
        result["action"] = if approve_end {
            store.approve(&child);
            json!("approvedEnd")
        } else if request.whats_next {
            result["reworkRound"] = json!(store.rework(&child, message.as_deref().unwrap()));
            json!("rework")
        } else {
            json!("replied")
        };
        store.close(&request_id, ClosedReason::Replied);
        reconcile_supervisor_pointer(state, &sup);
    }
    drop(_routing);
    audited(state, audit, result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::LifecycleEvent;

    #[test]
    fn spawn_limits_include_hard_depth_and_explicit_yolo_opt_in() {
        use SpawnPermission::*;
        let mut cfg = AgentCollaborationConfig::default();
        assert_eq!(guardrails(&cfg, 3, 15, ReadOnly), Ok(4));
        assert_eq!(
            guardrails(&cfg, 4, 0, AgentDefault),
            Err("maxDepthExceeded")
        );
        assert_eq!(
            guardrails(&cfg, 0, 16, AgentDefault),
            Err("maxChildrenExceeded")
        );
        assert_eq!(guardrails(&cfg, 0, 0, Yolo), Err("yoloNotAllowed"));
        cfg.allow_yolo_spawn = true;
        cfg.max_depth = 16;
        assert_eq!(guardrails(&cfg, 14, 0, Yolo), Ok(15));
        assert_eq!(guardrails(&cfg, 15, 0, Yolo), Err("maxDepthExceeded"));
    }

    fn pending_child() -> PendingSpawn {
        PendingSpawn {
            agent: AgentKind::Pi,
            cwd: "/tmp".into(),
            parent_kind: Some(AgentKind::Codex),
            parent_session_id: Some("parent".into()),
            spawn_label: Some("review".into()),
            title: None,
            spawn_depth: 1,
            supervisor: Some((AgentKind::Codex, "parent".into())),
            placement_label: Some("tab".into()),
            created_at: Instant::now(),
            resolved_session: None,
        }
    }

    #[test]
    fn pending_capacity_preserves_unresolved_children_until_expiry() {
        let mut pending = PendingSpawns::default();
        for i in 0..128 {
            pending.reserve(i.to_string(), pending_child()).unwrap();
        }
        assert_eq!(
            pending.reserve("extra".into(), pending_child()),
            Err("tooManyPendingSpawns")
        );
        pending.0.get_mut("0").unwrap().created_at -= Duration::from_secs(1801);
        pending.reserve("extra".into(), pending_child()).unwrap();
        assert!(!pending.0.contains_key("0"));
        assert_eq!(pending.count("parent"), 128);
    }

    #[tokio::test]
    async fn pending_spawn_binds_once_to_the_expected_family() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        state
            .agents
            .upsert_working(AgentKind::Codex, "parent", None, None);
        state
            .agents
            .upsert_working(AgentKind::Pi, "child", None, None);
        {
            let mut pending = state.pending_spawns.lock().unwrap();
            pending.reserve("op".into(), pending_child()).unwrap();
            pending.arm("op", "launch").unwrap();
            assert_eq!(
                pending.cwd("launch", AgentKind::Pi).as_deref(),
                Some("/tmp")
            );
            assert_eq!(pending.cwd("launch", AgentKind::Dsh), None);
        }
        assert!(!observe_spawn(&state, "launch", AgentKind::Dsh, "wrong"));
        assert!(observe_spawn(&state, "launch", AgentKind::Pi, "child"));
        assert!(!observe_spawn(&state, "launch", AgentKind::Pi, "other"));
        assert_eq!(
            wait_for_spawn(&state, "launch").await.as_deref(),
            Some("child")
        );
        assert_eq!(state.pending_spawns.lock().unwrap().count("parent"), 0);
        assert_eq!(state.agents.active_children_count("parent"), 1);
        let snapshot = state.agents.snapshot();
        let child = status(
            &state,
            snapshot
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["sessionId"] == "child")
                .unwrap(),
        );
        assert_eq!(child["spawnDepth"], 1);
        assert_eq!(child["parentSessionId"], "parent");
        assert_eq!(child["supervisorSessionId"], "parent");
        assert_eq!(child["spawnLabel"], "review");
        assert_eq!(child["placementLabel"], "tab");
    }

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
    async fn wait_any_tracks_children_before_unrelated_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let kind = AgentKind::Dsh;
        let caller = VerifiedCaller::Agent {
            kind,
            session_id: "parent".into(),
            title: None,
        };
        for id in ["parent", "child", "peer"] {
            state.agents.upsert_working(kind, id, None, None);
        }
        assert!(state
            .agents
            .set_spawn_lineage(kind, "child", kind, "parent", None, 1, None, None));
        let waiting = wait(&state, &caller, None, true, 60);
        tokio::pin!(waiting);
        tokio::select! {biased; r=&mut waiting=>panic!("unexpected {r:?}"),_=tokio::task::yield_now()=>{}}
        state.agents.force_idle("peer");
        state.collab_notify.notify_waiters();
        tokio::select! {biased; r=&mut waiting=>panic!("unexpected {r:?}"),_=tokio::task::yield_now()=>{}}
        state.agents.force_idle("child");
        state.collab_notify.notify_waiters();
        assert_eq!(
            waiting.await.unwrap()["session"]["status"]["sessionId"],
            "child"
        );
    }

    #[tokio::test]
    async fn spawn_denial_is_audited_for_every_target() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let mut cfg = AppConfig::default();
        cfg.agent_collaboration.default_policy = CollabPolicy::Deny;
        let caller = VerifiedCaller::Agent {
            kind: AgentKind::Pi,
            session_id: "parent".into(),
            title: None,
        };
        for &agent in AgentKind::ALL.iter() {
            let action = CollabAction::Spawn {
                agent,
                task: "review".into(),
                cwd: Some(dir.path().to_string_lossy().into_owned()),
                title: None,
                label: None,
                model: None,
                effort: None,
                permission: SpawnPermission::AgentDefault,
                placement: None,
                keep_open: false,
                detached: false,
            };
            assert_eq!(
                spawn(&state, &cfg, &caller, action).await.unwrap()["code"],
                "policyDenied"
            );
        }
        let entries = state.collab_audit.query(Some("parent"), 20).unwrap();
        assert_eq!(entries.len(), AgentKind::ALL.len());
        assert!(entries
            .iter()
            .all(|e| e.action == "spawn" && e.outcome == "denied"));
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

#[cfg(test)]
mod supervision_tests {
    use super::*;
    use crate::agents::interject::PollOutcome;
    use crate::ipc::{self, ServerMsg};
    const PARENT: AgentKind = AgentKind::Claude;
    const CHILD: AgentKind = AgentKind::Pi;
    const SID: &str = "supervisor-123";

    fn fixture(dir: &std::path::Path) -> Arc<ServerState> {
        let state = super::super::test_state(dir);
        {
            let mut cfg = state.config.lock().unwrap();
            cfg.channels.popup.enabled = false;
            cfg.agent_collaboration.enabled = true;
        }
        state.draining.store(false, Ordering::SeqCst);
        state.agents.upsert_working(PARENT, SID, None, None);
        for id in ["first", "second"] {
            state.agents.upsert_working(CHILD, id, None, None);
            state.agents.set_supervisor(CHILD, id, PARENT, SID).unwrap();
        }
        state
    }

    fn caller() -> VerifiedCaller {
        VerifiedCaller::Agent {
            kind: PARENT,
            session_id: SID.into(),
            title: None,
        }
    }

    fn task(id: &str, next: bool) -> TaskRequest {
        serde_json::from_value(json!({
            "agentKind":"pi", "agentSessionId":id, "source":"test", "lang":"en",
            "fromMcp":true, "recordHistory":false, "isMarkdown":false, "whatsNext":next,
            "message":{"text":"Details"}, "questions":[{"message":"Choose", "predefinedOptions":["Red","Blue","End"]}]
        })).unwrap()
    }

    fn submit(state: &Arc<ServerState>, task: TaskRequest) -> RegisteredAsk {
        let (entry, rx, supervised) = register_ask(state, task, None, None, None, false).unwrap();
        if supervised {
            announce_request(state, &entry, false);
            assert!(entry.coordinator.has_channel("supervisor"));
            assert!(!entry.coordinator.has_channel("popup"));
            assert!(!entry.human_dispatched.load(Ordering::SeqCst));
        }
        (entry, rx, supervised)
    }

    fn answer(state: &Arc<ServerState>, id: &str, mut data: Value) -> Value {
        data["action"] = json!("reply");
        data["requestId"] = json!(id);
        reply(state, &caller(), serde_json::from_value(data).unwrap())
    }

    fn assert_closed(state: &Arc<ServerState>, id: &str, reason: &str) {
        let result = answer(state, id, json!({"message":"late"}));
        assert_eq!(result["ok"], false);
        assert_eq!(result["code"], "requestClosed", "{result}");
        assert_eq!(result["reason"], reason);
    }

    #[tokio::test]
    async fn structured_answers_require_every_question_even_when_text_is_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let mut request = task("first", false);
        request.questions.push(Question::new("Why?".into(), vec![]));
        let (entry, mut rx, _) = submit(&state, request);
        let id = &entry.request_id;
        for answers in [
            json!([{"question":1,"options":["Red"]}]),
            json!([{"question":1,"options":["Red"]},{"question":2,"text":"  "}]),
        ] {
            let rejected = answer(&state, id, json!({"answers":answers}));
            assert_eq!(rejected["code"], "emptyAnswer");
            assert_eq!(rejected["question"], 2);
            assert!(!entry.coordinator.is_finalizing());
            assert_eq!(state.registry.pending_inbox_counts()[SID], 1);
        }
        let accepted = answer(
            &state,
            id,
            json!({"answers":[
                {"question":2,"text":"Because"},{"question":1,"options":["Red"]}
            ]}),
        );
        assert_eq!(accepted["ok"], true);
        assert!(rx.recv().await.unwrap().stdout.contains("Because"));
    }

    #[tokio::test]
    async fn supervised_multi_question_validation_is_fail_closed_and_json_is_attributed() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let mut t = task("first", false);
        t.single = true;
        t.select_only = true;
        t.output_format = OutputFormat::Json;
        t.questions.push(Question::new(
            "Second?".into(),
            vec![OptionItem::new("Yes", true)],
        ));
        t.message.text = "界".repeat(6100);
        let (entry, mut rx, supervised) = submit(&state, t);
        assert!(supervised);
        let id = &entry.request_id;
        for data in [
            json!({"options":["1"]}),
            json!({"message":"nothing selected"}),
            json!({"answers":[{"question":0,"options":["1"]}]}),
            json!({"answers":[{"question":2,"options":["Yes"]},{"question":2,"options":["Yes"]}]}),
            json!({"answers":[{"question":1,"options":["1","2"]},{"question":2,"options":["1"]}]}),
            json!({"answers":[{"question":1,"options":["0"]},{"question":2,"options":["1"]}]}),
            json!({"answers":[{"question":1,"options":["Red"]}]}),
        ] {
            assert_eq!(answer(&state, id, data)["ok"], false);
            assert!(!entry.coordinator.is_finalizing());
        }
        let invalid = answer(
            &state,
            id,
            json!({"answers":[{"question":1,"options":["red"]}]}),
        );
        assert_eq!(invalid["validOptions"], json!(["Red", "Blue", "End"]));
        let view = inbox(&state, &caller(), None, false, true);
        assert_eq!(view["items"][0]["clipped"], true);
        assert_eq!(
            view["items"][0]["message"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            6000
        );
        assert!(view["items"][0]["replyExample"]
            .as_str()
            .unwrap()
            .contains("agents(action="));
        assert_eq!(
            inbox(&state, &caller(), Some(id), true, false)["items"][0]["clipped"],
            false
        );
        assert_eq!(state.registry.pending_inbox_counts()[SID], 1);
        let result = answer(
            &state,
            id,
            json!({"answers":[{"question":2,"options":["Yes"]},{"question":1,"options":["2"],"text":"details"}]}),
        );
        assert_eq!(result["action"], "replied", "{result}");
        let rendered: Value = serde_json::from_str(&rx.recv().await.unwrap().stdout).unwrap();
        assert_eq!(rendered["answered_by"], "supervisor claude:supervis");
        assert_eq!(rendered["answers"][0]["selected_options"], json!(["Blue"]));
        assert_eq!(rendered["answers"][0]["user_input"], "details");
        assert_eq!(rendered["answers"][1]["selected_options"], json!(["Yes"]));
        assert!(state.registry.pending_inbox_counts().is_empty());
        assert_closed(&state, id, "replied");
    }

    #[tokio::test]
    async fn handoff_reworks_three_times_then_reaches_human_and_approval_uses_end_option() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        for i in 1..=3 {
            let (entry, mut rx, supervised) = submit(&state, task("first", true));
            assert!(supervised);
            let result = answer(
                &state,
                &entry.request_id,
                json!({"message":format!("fix {i}")}),
            );
            assert_eq!(result["reworkRound"], i);
            let text = rx.recv().await.unwrap().stdout;
            assert_eq!(
                text,
                format!("[answered_by: supervisor claude:supervis]\n[user_input]\nfix {i}")
            );
        }
        let (entry, mut rx, supervised) = submit(&state, task("first", true));
        assert!(!supervised);
        assert!(entry.coordinator.has_channel("popup"));
        assert!(entry.request().message.text.contains("3. fix 3"));
        assert!(entry.coordinator.try_submit(human_answer()));
        finish_answer(&state, &entry, rx.recv().await.unwrap());
        let child = (CHILD, "first".into());
        assert_eq!(state.collab_supervision.rounds(&child), 0);
        assert_eq!(
            state.collab_supervision.handoff_note(&child, "review"),
            "review"
        );
        assert!(submit(&state, task("first", true)).2);
        let (entry, mut rx, _) = submit(&state, task("second", true));
        assert_eq!(
            answer(&state, &entry.request_id, json!({"approveEnd":true}))["action"],
            "approvedEnd"
        );
        assert_eq!(
            rx.recv().await.unwrap().stdout,
            "[answered_by: supervisor claude:supervis]\n[selected_options]\nEnd"
        );
        assert_eq!(
            state.collab_supervision.rounds(&(CHILD, "second".into())),
            0
        );
    }

    #[tokio::test]
    async fn human_resolution_resets_stalled_asks_only_after_an_answer() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        for _ in 0..2 {
            let (entry, _, supervised) = submit(&state, task("first", false));
            assert!(supervised);
            assert_eq!(
                answer(&state, &entry.request_id, json!({"message":"continue"}))["ok"],
                true
            );
        }
        for action in [ChannelResult::cancel("popup"), human_answer()] {
            let (entry, mut rx, supervised) = submit(&state, task("first", false));
            assert!(!supervised);
            assert!(entry.coordinator.try_submit(action));
            finish_answer(&state, &entry, rx.recv().await.unwrap());
        }
        assert!(submit(&state, task("first", false)).2);
    }

    #[tokio::test]
    async fn idle_wake_rechecks_requests_and_notices_after_the_send_gate() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let sup = caller().session().unwrap();
        let (entry, _, _) = submit(&state, task("first", false));
        turn_ended(&state, CHILD, "second", false);
        state.agents.force_idle(SID);
        let gate = state.agent_controls.send_gate.lock().await;
        let wake = deliver_idle_wake(&state, &sup);
        tokio::pin!(wake);
        tokio::select! {
            biased;
            _ = &mut wake => panic!("wake bypassed the send gate"),
            _ = std::future::ready(()) => {}
        }
        assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
        assert_eq!(
            answer(&state, &entry.request_id, json!({"message":"done"}))["ok"],
            true
        );
        assert_eq!(
            inbox(&state, &caller(), None, false, false)["notices"][0]["kind"],
            "turnEnd"
        );
        drop(gate);
        assert!(wake.await.is_none());
        assert_eq!(state.interject.pending_count(SID), 0);
    }

    #[tokio::test]
    async fn idle_children_satisfy_wait_any_without_blocking_stop_or_quiescence() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let mut stop = task(SID, false);
        stop.agent_kind = Some(PARENT.as_str().into());
        stop.stop_confirmation = true;
        state.agents.force_idle(SID);
        state.agents.force_idle("first");
        let parent = json!({"kind":PARENT,"sessionId":SID,"state":"idle"});
        assert_eq!(quiescence(&state, &parent), Quiescence::WaitingChildren);
        assert!(defer_stop(&state, &stop));
        assert_eq!(
            state.agents.working_supervised_children_of(SID),
            [(CHILD, "second".into())]
        );
        let ready = wait(&state, &caller(), None, true, 1).await.unwrap();
        assert_eq!(ready["session"]["status"]["sessionId"], "first");
        state.agents.force_idle("second");
        assert_eq!(quiescence(&state, &parent), Quiescence::Idle);
        assert!(!defer_stop(&state, &stop));
    }

    #[tokio::test]
    async fn pointers_coalesce_and_recompute_on_disconnect_and_override() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let (a, _, _) = submit(&state, task("first", false));
        let (b, _, _) = submit(&state, task("second", true));
        assert_eq!(state.interject.pending_count(SID), 1);
        assert!(state.registry.in_flight_human_agent_requests().is_empty());
        assert_eq!(state.registry.in_flight_agent_session_ids().len(), 2);
        let rows = super::super::agents_snapshot_for_gui(&state);
        let row = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["sessionId"] == "first")
            .unwrap();
        assert_eq!(row["waitingSupervisorRequestId"], a.request_id);
        assert!(row["waitingRequestId"].is_null());
        assert_eq!(
            list(
                &state,
                &caller(),
                rows.as_array().unwrap(),
                false,
                false,
                None,
                5
            )["pendingInboxCount"],
            2
        );
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = state.interject.poll(SID)
        else {
            panic!()
        };
        assert!(delivery.text.contains("2 pending"));
        assert!(delivery.text.contains(&a.request_id) && delivery.text.contains(&b.request_id));
        state
            .interject
            .requeue_front(SID, delivery, receipt_channels);
        a.coordinator
            .cancel_request("Disconnected".into(), "caller");
        assert_closed(&state, &a.request_id, "callerDisconnected");
        state.registry.remove(&a.request_id);
        assert_closed(&state, &a.request_id, "callerDisconnected");
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = state.interject.poll(SID)
        else {
            panic!()
        };
        assert!(delivery.text.contains("1 pending"));
        assert!(!delivery.text.contains(&a.request_id) && delivery.text.contains(&b.request_id));
        state
            .interject
            .requeue_front(SID, delivery, receipt_channels);
        assert_eq!(
            gui_promote_supervised_request(&state, &b.request_id)["ok"],
            true
        );
        assert_eq!(
            gui_promote_supervised_request(&state, &b.request_id)["ok"],
            false
        );
        assert_eq!(state.interject.pending_count(SID), 0);
        assert!(b.human_dispatched.load(Ordering::SeqCst));
        assert!(!b.coordinator.has_channel("supervisor"));
        assert_closed(&state, &b.request_id, "answeredByHuman");
    }

    fn human_answer() -> ChannelResult {
        ChannelResult {
            action: ChannelAction::Send,
            answers: vec![QuestionAnswer {
                user_input: Some("human answer".into()),
                ..Default::default()
            }],
            ..ChannelResult::cancel("popup")
        }
    }

    #[tokio::test]
    async fn failed_hook_does_not_resurrect_an_overridden_question_or_lose_human_text() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let (entry, mut rx, _) = submit(&state, task("first", false));
        state.interject.submit(SID, "keep this", vec![]);
        let PollOutcome::Message {
            delivery,
            receipt_channels,
        } = state.interject.poll(SID)
        else {
            panic!()
        };
        assert!(delivery.text.contains(&entry.request_id));
        assert_eq!(
            gui_promote_supervised_request(&state, &entry.request_id)["ok"],
            true
        );
        restore_failed_delivery(&state, PARENT, SID, delivery, receipt_channels);
        let PollOutcome::Message { delivery, .. } = state.interject.poll(SID) else {
            panic!()
        };
        assert_eq!(delivery.text, "keep this");
        assert!(entry.coordinator.try_submit(human_answer()));
        assert_closed(&state, &entry.request_id, "answeredByHuman");
        let outcome = rx.recv().await.unwrap();
        assert!(outcome.stdout.contains("human answer"));
        assert!(!outcome.stdout.contains("answered_by"));
    }

    #[tokio::test]
    async fn human_answer_to_supervisor_includes_one_reminder_and_leaves_question_pending() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let mut parent = task(SID, false);
        parent.agent_kind = Some(PARENT.as_str().into());
        let (ask, mut rx, supervised) = submit(&state, parent);
        assert!(!supervised);
        let (child, _, _) = submit(&state, task("first", false));
        assert_eq!(state.interject.pending_count(SID), 1);
        assert!(ask.coordinator.try_submit(human_answer()));
        let outcome = finish_answer(&state, &ask, rx.recv().await.unwrap());
        assert!(outcome
            .stdout
            .ends_with("\n[AskHuman Inbox: 1 pending — run AskHuman agents inbox]"));
        assert_eq!(state.interject.pending_count(SID), 0);
        assert_eq!(state.registry.pending_inbox_counts()[SID], 1);
        assert!(!child.coordinator.is_finalizing());
    }

    #[tokio::test]
    async fn native_and_stop_requests_bypass_supervision_and_nonowners_cannot_detach_or_reply() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let mut native = task("first", false);
        native.native_request_id = Some("native-1".into());
        assert!(!submit(&state, native).2);
        let mut stop = task("first", false);
        stop.stop_confirmation = true;
        assert!(!submit(&state, stop).2);
        let other = VerifiedCaller::Agent {
            kind: CHILD,
            session_id: "second".into(),
            title: None,
        };
        let (entry, _, supervised) = submit(&state, task("first", false));
        assert!(supervised);
        let action = serde_json::from_value(
            json!({"action":"reply","requestId": entry.request_id,"message":"late"}),
        )
        .unwrap();
        assert_eq!(reply(&state, &other, action)["code"], "notSupervisor");
        let child = (CHILD, "first".to_owned());
        assert_eq!(
            detach(&state, &other, child.clone())["code"],
            "notSupervisor"
        );
        let mut cfg = state.config_snapshot();
        cfg.agent_collaboration.adopt_policy = CollabPolicy::Deny;
        assert_eq!(
            adopt(&state, &cfg, &other, child).await.unwrap()["code"],
            "policyDenied"
        );
        assert_eq!(
            entry.supervised_by.lock().unwrap().as_ref(),
            caller().session().as_ref()
        );
        assert!(!entry.coordinator.is_finalizing());
    }

    #[tokio::test]
    async fn notices_are_read_once_and_wait_any_returns_an_already_pending_child() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let mut t = task("second", false);
        t.r#async = true;
        assert!(super::super::notes::intercept(&state, &t, None)
            .unwrap()
            .is_some());
        turn_ended(&state, CHILD, "second", true);
        let (entry, _, _) = submit(&state, task("first", false));
        let gui = gui_read_supervisor_inbox(&state, PARENT, SID);
        assert_eq!(gui["items"][0]["requestId"], entry.request_id);
        let result = wait(&state, &caller(), None, true, 60).await.unwrap();
        assert_eq!(
            result["session"]["status"]["quiescence"],
            "waitingSupervisor"
        );
        assert_eq!(
            result["session"]["pendingRequest"]["reqId"],
            entry.request_id
        );
        let view = inbox(&state, &caller(), None, false, false);
        assert_eq!(view["notices"][0]["kind"], "childNote");
        assert_eq!(view["notices"][1]["kind"], "failed");
        let view = inbox(&state, &caller(), None, false, false);
        assert_eq!(view["notices"], json!([]));
        assert_eq!(view["items"].as_array().unwrap().len(), 1);
        assert_eq!(
            answer(&state, &entry.request_id, json!({"escalate":"review"}))["action"],
            "escalated"
        );
        assert!(entry.request().message.text.contains("review"));
        assert_closed(&state, &entry.request_id, "escalated");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pid_rotation_promotes_requests_before_the_replacement_session_runs() {
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "pid_rotation_promotes_requests_before_the_replacement_session_runs",
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        state.agents.apply_event(
            PARENT,
            crate::agents::LifecycleEvent::Activity,
            SID,
            Some(42),
            None,
            0,
        );
        let (entry, _, _) = submit(&state, task("first", false));
        let mut input = Vec::new();
        ipc::write_msg(
            &mut input,
            &json!({
                "type":"agentEvent","agent":"claude","event":"session-start",
                "session_id":"replacement","pid":42
            }),
        )
        .await
        .unwrap();
        let mut reader: super::super::Reader = Box::new(std::io::Cursor::new(input));
        let mut writer: super::super::Writer = Box::new(tokio::io::sink());
        super::super::control_loop(&mut reader, &mut writer, &state).await;
        assert!(state.agents.has_active_session(PARENT, "replacement"));
        assert!(state.agents.supervised_children_of(SID).is_empty());
        assert_eq!(state.interject.pending_count(SID), 0);
        assert!(entry.human_dispatched.load(Ordering::SeqCst));
        assert_closed(&state, &entry.request_id, "detached");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn disabling_collaboration_promotes_all_requests_and_withdraws_only_inbox_notices() {
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "disabling_collaboration_promotes_all_requests_and_withdraws_only_inbox_notices",
            );
        }
        let dir = tempfile::tempdir().unwrap();
        for path in ["watcher", "settings", "handle"] {
            let state = fixture(dir.path());
            let (first, _, _) = submit(&state, task("first", false));
            let (second, _, _) = submit(&state, task("second", false));
            state.agents.upsert_working(PARENT, "other", None, None);
            state.agents.upsert_working(CHILD, "third", None, None);
            state
                .agents
                .set_supervisor(CHILD, "third", PARENT, "other")
                .unwrap();
            turn_ended(&state, CHILD, "third", false);
            state.interject.submit("other", "keep me", vec![]);
            let mut disk = state.config_snapshot();
            disk.agent_collaboration.enabled = false;
            disk.save_to(&crate::paths::config_file()).unwrap();
            match path {
                "watcher" => super::super::on_config_changed(&state).await,
                "settings" => super::super::refresh_inbox_config_if_disk_changed(&state),
                _ => {
                    let request = CollabRequest {
                        caller: CollabCaller::default(),
                        action: CollabAction::Inbox {
                            request_id: None,
                            full: false,
                        },
                    };
                    assert_eq!(
                        handle(&state, request).await.unwrap()["code"],
                        "agentCollaborationDisabled"
                    );
                }
            }
            for entry in [first, second] {
                assert!(entry.human_dispatched.load(Ordering::SeqCst), "{path}");
                assert!(entry.coordinator.has_channel("popup"));
                assert_closed(&state, &entry.request_id, "detached");
            }
            assert!(state.registry.pending_inbox_counts().is_empty());
            assert_eq!(state.interject.pending_count(SID), 0);
            assert_eq!(state.interject.pending_count("other"), 1);
            assert!(pointer_items(&state, &(PARENT, "other".into())).is_empty());
            assert!(task_supervisor(&state, &task("first", false)).is_none());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn child_exit_cancels_escalated_and_overridden_requests_with_open_callers() {
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "child_exit_cancels_escalated_and_overridden_requests_with_open_callers",
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let (a, mut first, _) = submit(&state, task("first", false));
        let (b, mut second, _) = submit(&state, task("first", true));
        let (other, _, _) = submit(&state, task("second", false));
        let mut note = task("first", false);
        note.native_request_id = Some("note/saved".into());
        note.r#async = true;
        let (held, _, _) = submit(&state, note);
        assert_eq!(
            answer(&state, &a.request_id, json!({"escalate":"review"}))["ok"],
            true
        );
        assert_eq!(
            gui_promote_supervised_request(&state, &b.request_id)["ok"],
            true
        );
        session_ended(&state, CHILD, "first", false);
        assert_eq!(first.try_recv().unwrap().exit_code, 3);
        assert_eq!(second.try_recv().unwrap().exit_code, 3);
        assert!(!state.registry.waiting_for_session("first"));
        assert!(!other.coordinator.is_finalizing());
        assert!(!held.coordinator.is_finalizing());
        assert_closed(&state, &a.request_id, "escalated");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn adoption_uses_remembered_pairs_and_never_inherits_a_target_rule() {
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "adoption_uses_remembered_pairs_and_never_inherits_a_target_rule",
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let child = (CHILD, "independent".to_owned());
        state.agents.upsert_working(CHILD, &child.1, None, None);
        for lang in [Lang::En, Lang::Zh] {
            let options = approval_options(lang, PARENT, CHILD, true);
            assert_eq!(
                options.iter().map(|o| o.0).collect::<Vec<_>>(),
                [
                    Approval::AllowOnce,
                    Approval::AllowPair,
                    Approval::Deny,
                    Approval::DenyPair,
                ]
            );
            assert!(options[1].1.contains("claude → pi") && options[3].1.contains("claude → pi"));
        }
        remember(PARENT, CHILD, Approval::AllowTarget).unwrap();
        let mut cfg = AppConfig::load_without_secrets();
        let rules = &mut cfg.agent_collaboration;
        assert_eq!(
            rules.resolve_policy(Some(PARENT), CHILD),
            CollabPolicy::Allow
        );
        assert_eq!(rules.resolve_adopt_policy(PARENT, CHILD), CollabPolicy::Ask);
        rules.adopt_policy = CollabPolicy::Deny;
        cfg.save_to(&crate::paths::config_file()).unwrap();
        assert_eq!(
            adopt(&state, &cfg, &caller(), child.clone()).await.unwrap()["code"],
            "policyDenied"
        );
        remember(PARENT, CHILD, Approval::AllowPair).unwrap();
        let cfg = AppConfig::load_without_secrets();
        assert_eq!(cfg.agent_collaboration.adopt_policy, CollabPolicy::Deny);
        assert_eq!(
            adopt(&state, &cfg, &caller(), child.clone()).await.unwrap()["ok"],
            true
        );
        assert_eq!(
            state.agents.supervisor_of(CHILD, &child.1),
            caller().session()
        );
        remember(PARENT, CHILD, Approval::DenyPair).unwrap();
        let mut rules = AppConfig::load_without_secrets().agent_collaboration;
        rules.adopt_policy = CollabPolicy::Allow;
        assert_eq!(
            rules.resolve_adopt_policy(PARENT, CHILD),
            CollabPolicy::Deny
        );
        assert_eq!(
            rules.resolve_adopt_policy(CHILD, PARENT),
            CollabPolicy::Allow
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn session_exit_adoption_cycle_and_detach_failover() {
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "session_exit_adoption_cycle_and_detach_failover",
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let (entry, _, _) = submit(&state, task("first", false));
        assert_eq!(
            gui_adopt_session(&state, PARENT, SID, CHILD, "first")["code"],
            "supervisionCycle"
        );
        assert_eq!(gui_detach_session(&state, CHILD, "first")["ok"], true);
        assert_eq!(state.interject.pending_count(SID), 0);
        assert_closed(&state, &entry.request_id, "detached");
        assert!(entry.human_dispatched.load(Ordering::SeqCst));
        assert_eq!(
            gui_adopt_session(&state, CHILD, "first", PARENT, SID)["ok"],
            true
        );
        let (crash, mut rx, _) = submit(&state, task("second", false));
        session_ended(&state, CHILD, "second", true);
        assert_closed(&state, &crash.request_id, "childExited");
        assert_eq!(rx.try_recv().unwrap().exit_code, 3);
        assert_eq!(
            inbox(&state, &caller(), None, false, false)["notices"][0]["kind"],
            "childExitedError"
        );
        assert_eq!(
            inbox(&state, &caller(), None, false, false)["notices"],
            json!([])
        );
        let (handoff, _, _) = submit(&state, task("second", true));
        assert!(!handoff.coordinator.has_channel("supervisor"));
        assert_eq!(
            gui_adopt_session(&state, CHILD, "second", PARENT, SID)["ok"],
            true
        );
        let (clean, _, _) = submit(&state, task("second", true));
        assert_eq!(
            answer(&state, &clean.request_id, json!({"approveEnd":true}))["action"],
            "approvedEnd"
        );
        turn_ended(&state, CHILD, "second", false);
        session_ended(&state, CHILD, "second", true);
        assert!(state
            .collab_supervision
            .notices(&(PARENT, SID.into()))
            .is_empty());
        assert_eq!(state.interject.pending_count(SID), 0);
        state
            .collab_supervision
            .rework(&(CHILD, "first".into()), "check the output");
        let (a, _, _) = submit(&state, task("first", false));
        let (b, _, _) = submit(&state, task("first", true));
        session_ended(&state, PARENT, SID, false);
        assert!(state.agents.supervisor_of(CHILD, "first").is_none());
        for e in [a, b] {
            assert!(e.human_dispatched.load(Ordering::SeqCst));
            assert!(e.coordinator.has_channel("popup"));
            assert!(e.request().message.text.contains("1. check the output"));
            assert_closed(&state, &e.request_id, "detached");
        }
        assert_eq!(state.interject.pending_count(SID), 0);
        assert!(state.registry.pending_inbox_counts().is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn submit_socket_routes_to_supervisor_and_stop_waits_for_an_inbox_event() {
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "submit_socket_routes_to_supervisor_and_stop_waits_for_an_inbox_event",
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let mut stop = task(SID, false);
        stop.agent_kind = Some(PARENT.as_str().into());
        stop.stop_confirmation = true;
        assert!(defer_stop(&state, &stop));
        let hold = stop_decision(&state, &stop);
        tokio::pin!(hold);
        tokio::select! {biased; _=&mut hold=>panic!("early stop"),_=tokio::task::yield_now()=>{}}
        let (client, daemon) = tokio::io::duplex(4096);
        let (r, w) = tokio::io::split(daemon);
        let shared = state.clone();
        let handle = tokio::spawn(async move {
            super::super::handle_submit(
                task("first", false),
                Box::new(tokio::io::BufReader::new(r)),
                Box::new(w),
                &shared,
            )
            .await;
        });
        let mut reader = tokio::io::BufReader::new(client);
        let Some(ServerMsg::Accepted { request_id }) = ipc::read_msg(&mut reader).await.unwrap()
        else {
            panic!()
        };
        assert!(hold.await.contains(&request_id));
        let result = answer(
            &state,
            &request_id,
            json!({"options":["1"],"message":"proceed"}),
        );
        assert_eq!(result["ok"], true, "{result}");
        let Some(ServerMsg::Final { stdout, exit_code }) =
            ipc::read_msg(&mut reader).await.unwrap()
        else {
            panic!()
        };
        assert_eq!(exit_code, 0);
        assert!(
            stdout.starts_with("[answered_by: supervisor claude:supervis]\n[selected_options]"),
            "{stdout}"
        );
        assert!(stdout.contains("[user_input]\nproceed"));
        handle.await.unwrap();
        assert_closed(&state, &request_id, "replied");
        assert_eq!(state.interject.pending_count(SID), 0);
    }

    #[cfg(unix)]
    #[test]
    fn same_executable_matches_symlink_aliases_and_rejects_other_binaries() {
        let dir = tempfile::tempdir().unwrap();
        let real_bin = dir.path().join("AskHuman");
        let other_bin = dir.path().join("other");
        let link_bin = dir.path().join("AskHuman-link");
        std::fs::write(&real_bin, b"real").unwrap();
        std::fs::write(&other_bin, b"other").unwrap();
        std::os::unix::fs::symlink(&real_bin, &link_bin).unwrap();

        let real_str = real_bin.to_string_lossy().into_owned();
        let link_str = link_bin.to_string_lossy().into_owned();
        let other_str = other_bin.to_string_lossy().into_owned();
        assert!(same_executable(&real_str, &link_str));
        assert!(same_executable(&link_str, &real_str));
        assert!(!same_executable(&other_str, &real_str));
        assert!(!same_executable(&other_str, &link_str));
    }

    #[test]
    fn gui_adopt_is_rejected_while_collaboration_is_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        state.agents.upsert_working(PARENT, SID, None, None);
        state.agents.upsert_working(CHILD, "first", None, None);
        assert!(!state.config.lock().unwrap().agent_collaboration.enabled);
        let rejected = gui_adopt_session(&state, CHILD, "first", PARENT, SID);
        assert_eq!(rejected["ok"], false);
        assert_eq!(rejected["code"], "agentCollaborationDisabled");
        assert!(state.agents.supervisor_of(CHILD, "first").is_none());
    }
}
