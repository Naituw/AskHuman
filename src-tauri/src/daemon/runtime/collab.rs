//! Agent collaboration actions share one identity check and one delivery gate.
use super::rex_dock_link::{self, TrackedWindowChild};
use super::{
    agent_control, now_ms, now_secs, AgentKind, AppConfig, Lang, RenderOutcome, RequestEntry,
    ServerState, TaskRequest,
};
use crate::agents::collab::{
    supervision::{
        format_inbox_pointer, AskProgress, ChildNotice, ClosedReason, NoticeKind, PointerItem,
        Routing, Session, SupervisorNoticesCheckpoint, INBOX_TAG,
    },
    ActivityKind, ReplyQuestionAnswer,
};
use crate::agents::messenger::{DeliveryOutcome, EffectiveState, Transport};
use crate::agents::{
    collab::close_coord::{CloseTrigger, DispatchedGuard, ProbeGuard},
    registry::{
        AgentRecord, AgentRegistry, AgentState, EndReason, LaunchProcessOwnership, OwnedRexBlock,
        SupervisionSource,
    },
    result::TurnOutcome,
};
use crate::agents::{
    collab::{
        policy::resolve_target, ActivityStatus, CollabAction, CollabCaller, CollabRequest,
        PeerAuditEntry, Quiescence, SpawnPermission,
    },
    detect,
    messenger::{DeliveryAdapter, MessageRequest, Sender},
    transcript_full::{self, TranscriptEvent},
};
use crate::config::{AgentCollaborationConfig, CollabPolicy, DefaultSpawnPermission};
use crate::integrations::terminal_placement::RexWindowKey;
#[cfg(target_os = "macos")]
use crate::integrations::terminal_placement::{self as placement, ParentRexWindow};
use crate::integrations::{
    launch_ctrl,
    terminal_close::{self, CloseOutcome, ClosePlan, CloseStage, ProbeVerdict},
    workspace_trust::{self, StandaloneTrustAction, TrustAssessment},
};
use crate::models::{AskRequest, ChannelAction, ChannelResult, OutputFormat, QuestionAnswer};
#[cfg(test)]
use crate::models::{OptionItem, Question};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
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

    fn title(&self) -> Option<&str> {
        match self {
            Self::Agent { title, .. } => title.as_deref().filter(|s| !s.trim().is_empty()),
            Self::HumanScript => None,
        }
    }

    fn supervises(&self, row: &Value) -> bool {
        matches!(self, Self::Agent { kind, session_id, .. }
            if row["supervisorKind"] == kind.as_str()
                && row["supervisorSessionId"] == *session_id)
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
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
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
            #[cfg(any(target_os = "macos", target_os = "linux"))]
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
                #[cfg(any(target_os = "macos", target_os = "linux"))]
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

#[cfg(any(windows, test))]
fn authenticated_windows_gui_host(
    pid: u32,
    peer_exe: Option<&str>,
    daemon_exe: &str,
    ancestry: Option<detect::CollabAncestry>,
    gui_host_pid: Option<u32>,
) -> bool {
    pid != 0
        && ancestry.is_none()
        && gui_host_pid == Some(pid)
        && peer_exe.is_some_and(|exe| same_executable(exe, daemon_exe))
}

pub(super) fn authenticated_gui_peer(state: &ServerState, pid: u32) -> bool {
    // Both the GUI host and a local human script must pass the same OS identity checks.
    if matches!(
        verify(
            state,
            &CollabCaller {
                pid,
                human_script_candidate: true,
                ..Default::default()
            }
        ),
        Some(VerifiedCaller::HumanScript)
    ) {
        return true;
    }
    #[cfg(windows)]
    {
        // Windows retains an exited login launcher's PID (wscript.exe) as the parent of
        // `--gui-host`, truncating the Toolhelp walk. Authenticate that peer by executable
        // identity plus kernel ownership of this instance's `gui-host` named pipe.
        let peer_exe = detect::inspect_process(pid).and_then(|p| p.executable);
        let ancestry = detect::collab_ancestry(pid);
        let gui_host_pid = ancestry
            .is_none()
            .then(|| crate::ipc::transport::role_server_pid("gui-host").ok())
            .flatten();
        authenticated_windows_gui_host(
            pid,
            peer_exe.as_deref(),
            &state.exe_path,
            ancestry,
            gui_host_pid,
        )
    }
    #[cfg(not(windows))]
    false
}

pub(super) fn authenticated_close_peer(state: &ServerState, pid: u32) -> bool {
    cfg!(any(target_os = "macos", target_os = "linux")) && authenticated_gui_peer(state, pid)
}

pub(super) fn authenticated_dock_peer(state: &ServerState, pid: u32) -> bool {
    cfg!(unix)
        && detect::inspect_process(pid)
            .and_then(|p| p.executable)
            .is_some_and(|exe| same_executable(&exe, &state.exe_path))
}

pub(super) fn unauthenticated_close() -> Value {
    json!({"ok":false,"code":"unauthenticatedCaller","reason":"CloseSession requires an authenticated local GUI or human peer"})
}

pub(super) fn record_ask(state: &ServerState, entry: &super::RequestEntry, status: ActivityStatus) {
    if entry.request().r#async {
        return;
    }
    if let (Some(kind), Some(id)) = (entry.agent_family(), entry.agent_session_id.as_deref()) {
        state
            .activity_timeline
            .ask(kind, id, &entry.request_id, status, now_ms());
        rex_dock_link::push_all_docks(state);
    }
}

fn key(r: &Value) -> (AgentKind, &str) {
    (
        AgentKind::parse(r["kind"].as_str().unwrap()).unwrap(),
        r["sessionId"].as_str().unwrap(),
    )
}

pub(super) fn quiescence(state: &ServerState, r: &Value) -> Quiescence {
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
    if kind == AgentKind::Antigravity && state.antigravity_trees.parked_on_tasks(id) {
        return Quiescence::ParkedOnBackground;
    }
    if coordinating(state, kind, id) {
        return Quiescence::WaitingChildren;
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
    let can_wake = check_send(q, false, true) == Ok(true)
        && agent_control::messenger(state, r, &agent_control::cached_chat)
            .is_some_and(|m| m.state.wakes() && m.can_send(&Sender::human("preview")).is_ok());
    json!({"kind":r["kind"],"canWake":can_wake,"sessionId":r["sessionId"],"title":r["title"],"cwd":r["cwd"],
        "silent":r["silent"].as_bool().unwrap_or(false),
        "spawnedByCollab":r["spawnedByCollab"].as_bool().unwrap_or(false),
        "parentSessionId":r["parentSessionId"],"parentKind":r["parentKind"],"spawnLabel":r["spawnLabel"],
        "spawnDepth":r["spawnDepth"].as_u64().unwrap_or(0),"supervisorSessionId":r["supervisorSessionId"],
        "supervisorKind":r["supervisorKind"],"placementLabel":r["placementLabel"],
        "terminal":r["terminal"],"state":r["state"],"quiescence":q.as_str(),"currentTool":r["currentTool"],
        "turnSteps":r["turnSteps"].as_u64().unwrap_or(0),"waitingHuman":q==Quiescence::WaitingHuman,
        "activeElapsedSecs":r["activeElapsedSecs"],"lastTurnResult":r["lastTurnResult"],"lastActivity":r["lastActivity"]})
}

fn session_ref_from_peers(
    peers: &[String],
    kind: AgentKind,
    session_id: &str,
    title: Option<&str>,
    spawn_label: Option<&str>,
) -> (String, Option<String>) {
    let short = crate::agent_refs::short_id(session_id, peers.iter().map(String::as_str));
    let label = title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| spawn_label.map(str::trim).filter(|s| !s.is_empty()));
    let reference = crate::agent_refs::is_valid_id(session_id)
        .then(|| crate::agent_refs::try_link(kind, &short, label))
        .flatten();
    (short, reference)
}

/// Cached per-kind session ID sets matching the 3-source universe (`AgentRegistry ∪
/// session-titles.json ∪ own history.jsonl`) so every generated `shortId`/`ref` resolves uniquely.
struct PeerIdCache {
    by_kind: HashMap<AgentKind, Vec<String>>,
}

impl PeerIdCache {
    fn from_live_ids(live: impl IntoIterator<Item = (AgentKind, String)>) -> Self {
        let mut seen: HashMap<AgentKind, HashSet<String>> = HashMap::new();
        let mut by_kind: HashMap<AgentKind, Vec<String>> = HashMap::new();
        let mut push = |kind: AgentKind, id: String| {
            if !id.is_empty() && seen.entry(kind).or_default().insert(id.clone()) {
                by_kind.entry(kind).or_default().push(id);
            }
        };
        for (kind, id) in live {
            push(kind, id);
        }
        for stored in crate::agents::session_titles::entries_snapshot() {
            push(stored.kind, stored.session_id);
        }
        for summary in crate::history::own_session_summaries() {
            push(summary.agent_kind, summary.session_id);
        }
        Self { by_kind }
    }

    fn from_rows(rows: &[Value]) -> Self {
        Self::from_live_ids(rows.iter().filter_map(|r| {
            Some((
                AgentKind::parse(r["kind"].as_str()?)?,
                r["sessionId"].as_str()?.to_owned(),
            ))
        }))
    }

    fn from_records(records: &[crate::agents::registry::AgentRecord]) -> Self {
        Self::from_live_ids(records.iter().map(|r| (r.kind, r.session_id.clone())))
    }

    fn peers(&self, kind: AgentKind) -> &[String] {
        self.by_kind.get(&kind).map(Vec::as_slice).unwrap_or(&[])
    }
}

/// Resolve a `--session` filter for `CollabAction::History`, accepting inline `agent-ref` links,
/// bare `askhuman://agent/...` URLs, `kind:prefix`, or bare prefixes. Fails closed on ambiguity
/// across both live sessions and evicted historical/audit sessions.
fn resolve_history_session(state: &ServerState, raw: &str) -> Result<String, Value> {
    let unwrapped = crate::agent_refs::target_of_reference(raw);
    let candidate = unwrapped.as_deref().unwrap_or_else(|| raw.trim());
    let snapshot = state.agents.snapshot();
    let rows = snapshot.as_array().map(Vec::as_slice).unwrap_or(&[]);
    match resolve_target(rows, candidate) {
        Ok(row) => return Ok(row["sessionId"].as_str().unwrap_or(candidate).to_owned()),
        Err(err) if err["code"].as_str() == Some("ambiguousTarget") => return Err(err),
        Err(_) => {}
    }

    let (kind_filter, prefix) = match candidate.split_once(':') {
        Some((k, id)) => match AgentKind::parse(k) {
            Some(kind) => (Some(kind), id),
            None => (None, candidate),
        },
        None => (None, candidate),
    };
    if prefix.is_empty() {
        return Ok(candidate.to_owned());
    }

    let mut known: Vec<(Option<AgentKind>, String)> =
        crate::agents::session_titles::entries_snapshot()
            .into_iter()
            .map(|stored| (Some(stored.kind), stored.session_id))
            .collect();
    known.extend(
        crate::history::own_session_summaries()
            .into_iter()
            .map(|summary| (Some(summary.agent_kind), summary.session_id)),
    );
    known.extend(state.collab_audit.known_sessions());

    let mut exact = None;
    let mut prefix_matches: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for (entry_kind, sid) in known {
        if let Some(want) = kind_filter {
            if entry_kind != Some(want) {
                continue;
            }
        }
        if sid == prefix {
            exact = Some(sid);
            break;
        }
        if sid.starts_with(prefix) && seen.insert(sid.clone()) {
            prefix_matches.push(sid);
        }
    }
    if let Some(sid) = exact {
        return Ok(sid);
    }
    match prefix_matches.as_slice() {
        [only] => Ok(only.clone()),
        [] => Ok(prefix.to_owned()),
        _ => {
            prefix_matches.sort();
            Err(json!({
                "ok": false,
                "code": "ambiguousTarget",
                "candidates": prefix_matches,
            }))
        }
    }
}

fn pending_approval_view(entry: &crate::daemon::request::ConfirmEntry) -> Value {
    let tool = entry
        .request
        .context
        .iter()
        .find(|field| field.id == "tool")
        .map(|field| field.value.trim())
        .filter(|value| !value.is_empty());
    let mut obj = json!({
        "reqId": entry.request_id,
        "kind": entry.kind.as_str(),
        "title": entry.request.title,
        "summary": entry.request.detail.summary,
        "createdAt": entry.request.created_at_ms,
    });
    if let Some(tool) = tool {
        obj["tool"] = json!(tool);
    }
    obj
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
    let source = rows;
    let mut rows: Vec<_> = (0..source.len())
        .filter(|&i| {
            let r = &source[i];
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
    rows.sort_by_key(|&i| std::cmp::Reverse(source[i]["lastActivity"].as_u64()));
    let mut depths = HashMap::new();
    if tree {
        // Spend the limit on complete paths so a retained child always has its ancestors.
        let parents = crate::agents::collab::tree_parents(source);
        let mut tree_rows = Vec::new();
        for row in rows {
            let mut path = Vec::new();
            let mut node = Some(row);
            while let Some(i) = node {
                if depths.contains_key(&i) || (!all && source[i]["state"] == "ended") {
                    break;
                }
                path.push(i);
                node = parents[i];
            }
            if tree_rows.len() + path.len() <= limit {
                for i in path.into_iter().rev() {
                    let depth = parents[i]
                        .and_then(|p| depths.get(&p))
                        .map_or(0, |d: &usize| d + 1);
                    depths.insert(i, depth);
                    tree_rows.push(i);
                }
            }
            if tree_rows.len() == limit {
                break;
            }
        }
        rows = tree_rows;
    }
    let counts = state.registry.pending_inbox_counts();
    let peers_cache = PeerIdCache::from_rows(source);
    let sessions: Vec<_> = rows
        .into_iter()
        .take(limit)
        .map(|i| {
            let r = &source[i];
            let mut item = status(state, r);
            item.as_object_mut().unwrap().remove("lastTurnResult");
            let (kind, id) = key(r);
            let (short, reference) = session_ref_from_peers(
                peers_cache.peers(kind),
                kind,
                id,
                r["title"].as_str(),
                r["spawnLabel"].as_str(),
            );
            item["shortId"] = json!(short);
            if let Some(reference) = reference {
                item["ref"] = json!(reference);
            }
            item["isSelf"] = json!(caller.is_self(r));
            item["pendingInboxCount"] = json!(counts.get(id).copied().unwrap_or_default());
            if let Some(entry) = state.registry.supervised_for_child(kind,id).first() {
                item["pendingRequest"] = json!({"reqId":entry.request_id,"kind":request_kind(entry),
                    "summary":crate::daemon::request::preview_of(entry.request()),"createdAt":entry.show.created_at_ms});
            }
            if matches!(caller, VerifiedCaller::HumanScript) || caller.supervises(r) {
                if let Some(confirm) = state.registry.visible_confirms_for_session(kind, id).first() {
                    item["pendingApproval"] = pending_approval_view(confirm);
                }
            }
            if let Some(depth) = depths.get(&i) {
                item["depth"] = json!(depth);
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
    rows: &[Value],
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
    let peers_cache = PeerIdCache::from_rows(rows);
    let (short, reference) = session_ref_from_peers(
        peers_cache.peers(kind),
        kind,
        id,
        r["title"].as_str(),
        r["spawnLabel"].as_str(),
    );
    let mut status_obj = status(state, r);
    status_obj["shortId"] = json!(short);
    if let Some(reference) = reference {
        status_obj["ref"] = json!(reference);
        result["ref"] = json!(reference);
    }
    result["status"] = status_obj;
    if let Some(entry) = state.registry.supervised_for_child(kind, id).first() {
        let records = state.agents.records_snapshot();
        result["pendingRequest"] =
            request_view_with_cache(state, entry, true, false, &records, &peers_cache);
    }
    if let Some(confirm) = state
        .registry
        .visible_confirms_for_session(kind, id)
        .first()
    {
        result["pendingApproval"] = pending_approval_view(confirm);
    }
    result["messages"] = json!(tail);
    result["clipped"] = json!(clipped);
    result["totalMessages"] = json!(total);
    Ok(result)
}

fn error(code: &str) -> Value {
    json!({"ok":false,"code":code})
}

fn denied_error(reason: Option<&str>) -> Value {
    match reason.map(str::trim).filter(|s| !s.is_empty()) {
        Some(reason) => json!({"ok":false,"code":"policyDenied","reason":reason}),
        None => error("policyDenied"),
    }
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
            let q = quiescence(state, r);
            if q == Quiescence::WaitingHuman {
                if let Some(sup) = caller.session().filter(|_| caller.supervises(r)) {
                    let (k, id) = key(r);
                    let confirms = state.registry.visible_confirms_for_session(k, id);
                    if let Some(unseen) = confirms.into_iter().find(|entry| {
                        !entry.coordinator.is_terminal()
                            && state
                                .collab_supervision
                                .mark_confirm_seen_if_new(&sup, &entry.request_id)
                    }) {
                        let session = read(state, rows, r, None, None, false).await?;
                        return Ok(json!({
                            "ok": true,
                            "timedOut": false,
                            "status": "waitingHuman",
                            "waitingReason": "humanApproval",
                            "pendingApproval": pending_approval_view(&unseen),
                            "session": session,
                        }));
                    }
                }
            }
            (timed_out || q.is_terminal_for_wait()).then_some(r)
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
                        let session = read(state, rows, row, None, None, false).await?;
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
            if ready.is_none() {
                if let Some(sup) = caller.session() {
                    let mut unseen_candidates: Vec<(
                        &Value,
                        Arc<crate::daemon::request::ConfirmEntry>,
                    )> = Vec::new();
                    for r in rows.iter().filter(|r| !caller.is_self(r)) {
                        let (k, id) = key(r);
                        let session = (k, id.to_owned());
                        if !tracked.contains(&session)
                            || !caller.supervises(r)
                            || quiescence(state, r) != Quiescence::WaitingHuman
                        {
                            continue;
                        }
                        for confirm in state.registry.visible_confirms_for_session(k, id) {
                            unseen_candidates.push((r, confirm));
                        }
                    }
                    unseen_candidates.sort_by_key(|(_, entry)| entry.seq);
                    if let Some((row, unseen)) = unseen_candidates.into_iter().find(|(_, entry)| {
                        !entry.coordinator.is_terminal()
                            && state
                                .collab_supervision
                                .mark_confirm_seen_if_new(&sup, &entry.request_id)
                    }) {
                        let session = read(state, rows, row, None, None, false).await?;
                        return Ok(json!({
                            "ok": true,
                            "timedOut": false,
                            "status": "waitingHuman",
                            "waitingReason": "humanApproval",
                            "pendingApproval": pending_approval_view(&unseen),
                            "session": session,
                        }));
                    }
                }
            }
            if tracked.is_empty() {
                return Ok(error("noActiveSessions"));
            }
            ready
        };
        if let Some(r) = ready {
            let session = read(state, rows, r, None, None, false).await?;
            let mut out = json!({"ok":true,"timedOut":timed_out,"session":session});
            if let Some(approval) = out["session"].get("pendingApproval").cloned() {
                if out["session"]["status"]["quiescence"] == "waitingHuman" {
                    out["status"] = json!("waitingHuman");
                    out["waitingReason"] = json!("humanApproval");
                    out["pendingApproval"] = approval;
                }
            }
            return Ok(out);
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
    AllowOnceTerminalTrust,
    Deny,
    DenyPair,
}

impl Approval {
    fn action_id(self) -> &'static str {
        match self {
            Self::AllowOnce => "allow_once",
            Self::AllowPair => "allow_pair",
            Self::AllowTarget => "allow_target",
            Self::AllowOnceTerminalTrust => "allow_once_terminal_trust",
            Self::Deny => "deny",
            Self::DenyPair => "deny_pair",
        }
    }

    fn from_action_id(id: &str) -> Option<Self> {
        match id {
            "allow_once" => Some(Self::AllowOnce),
            "allow_pair" => Some(Self::AllowPair),
            "allow_target" => Some(Self::AllowTarget),
            "allow_once_terminal_trust" => Some(Self::AllowOnceTerminalTrust),
            "deny" => Some(Self::Deny),
            "deny_pair" => Some(Self::DenyPair),
            _ => None,
        }
    }

    fn role(self) -> crate::confirm::ActionRole {
        use crate::confirm::ActionRole;
        match self {
            Self::AllowOnce => ActionRole::Primary,
            Self::AllowPair | Self::AllowTarget | Self::AllowOnceTerminalTrust => {
                ActionRole::Default
            }
            Self::Deny | Self::DenyPair => ActionRole::Destructive,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AuthDecision {
    allowed: bool,
    grant_workspace_trust: bool,
    reason: Option<String>,
}

enum ApprovalAction<'a> {
    Spawn {
        trust: &'a TrustAssessment,
        permission: SpawnPermission,
        inherited_yolo: bool,
        label: Option<&'a str>,
        title: Option<&'a str>,
        model: Option<&'a str>,
        effort: Option<&'a str>,
        detached: bool,
        task: &'a str,
    },
    Send {
        target_title: Option<&'a str>,
        target_session_id: &'a str,
        target_ended: bool,
        message: &'a str,
        attachments: &'a [String],
    },
    Adopt {
        target_title: Option<&'a str>,
        target_session_id: &'a str,
    },
}

struct ApprovalContext<'a> {
    from_kind: AgentKind,
    from_session_id: &'a str,
    from_title: Option<&'a str>,
    to_kind: AgentKind,
    cwd: &'a str,
    action: ApprovalAction<'a>,
}

impl ApprovalAction<'_> {
    fn untrusted_workspace(&self) -> bool {
        matches!(
            self,
            Self::Spawn { trust, .. } if trust.needs_approval()
        )
    }
}

const MAX_APPROVAL_BODY_CHARS: usize = 4000;

fn approval_options(
    lang: Lang,
    from: AgentKind,
    to: AgentKind,
    adopting: bool,
    untrusted_workspace: bool,
) -> Vec<(Approval, String, String)> {
    use Approval::*;
    let from_name = from.label();
    let to_name = to.label();
    let pair = format!("{from_name} → {to_name}");
    if untrusted_workspace {
        return match lang {
            Lang::Zh => vec![
                (AllowOnce, "允许并信任此目录".into(), if to == AgentKind::Pi {
                    "本次启动同时信任此目录并传 --approve".into()
                } else {
                    format!("本次启动同时把该工作目录写入 {to_name} 的信任配置")
                }),
                (AllowPair, format!("总是允许 {pair}（并信任本次目录）"), "记住的协作规则仅适用于同类协作，不会自动信任其他未信任目录".into()),
                (AllowTarget, format!("总是允许任意 Agent → {to_name}（并信任本次目录）"), "包含创建与唤醒（不含托管），不会自动信任其他未信任目录".into()),
                (AllowOnceTerminalTrust, "仅启动，稍后在终端自行信任".into(), "本次允许启动但不写入信任配置，需在打开的终端中手动确认".into()),
                (Deny, "拒绝".into(), "本次不执行且不写入信任配置，可在下方填写原因告知发起会话".into()),
                (DenyPair, format!("总是拒绝 {pair}"), "之后自动拒绝此类协作，可在下方填写原因".into()),
            ],
            Lang::En => vec![
                (AllowOnce, "Allow once & trust folder".into(), if to == AgentKind::Pi {
                    "Also trusts this folder and passes --approve for this launch".into()
                } else {
                    format!("Also adds this folder to {to_name}'s trust settings for this launch")
                }),
                (AllowPair, format!("Always allow {pair} (and trust this folder)"), "Remembered collaboration rule applies to future spawns, not future untrusted folders".into()),
                (AllowTarget, format!("Always allow any Agent → {to_name} (and trust this folder)"), "Covers spawn and wake (not supervision); does not auto-trust future untrusted folders".into()),
                (AllowOnceTerminalTrust, "Launch & handle trust in terminal".into(), "Allow this launch without writing trust settings; confirm the prompt in the terminal instead".into()),
                (Deny, "Deny".into(), "Decline without writing trust settings; add an optional reason below".into()),
                (DenyPair, format!("Always deny {pair}"), "Automatically deny future requests from this pair; add an optional reason below".into()),
            ],
        };
    }
    let mut options = match lang {
        Lang::Zh => vec![
            (AllowOnce, "仅本次允许".into(), String::new()),
            (
                AllowPair,
                format!("总是允许 {pair}"),
                "包含创建、唤醒与托管".into(),
            ),
            (
                AllowTarget,
                format!("总是允许任意 Agent → {to_name}"),
                "包含创建与唤醒（不含托管）".into(),
            ),
            (
                Deny,
                "拒绝".into(),
                "本次不执行，可在下方填写原因告知发起会话".into(),
            ),
            (
                DenyPair,
                format!("总是拒绝 {pair}"),
                "之后自动拒绝此类协作，可在下方填写原因".into(),
            ),
        ],
        Lang::En => vec![
            (AllowOnce, "Allow once".into(), String::new()),
            (
                AllowPair,
                format!("Always allow {pair}"),
                "Covers spawn, wake, and supervision".into(),
            ),
            (
                AllowTarget,
                format!("Always allow any Agent → {to_name}"),
                "Covers spawn and wake (not supervision)".into(),
            ),
            (
                Deny,
                "Deny".into(),
                "Decline this request; add an optional reason below for the requesting session"
                    .into(),
            ),
            (
                DenyPair,
                format!("Always deny {pair}"),
                "Automatically deny future requests from this pair; add an optional reason below"
                    .into(),
            ),
        ],
    };
    if adopting {
        options.retain(|(choice, _, _)| *choice != AllowTarget);
    }
    options
}

fn short_id(id: &str) -> &str {
    match id.char_indices().nth(8) {
        Some((idx, _)) => &id[..idx],
        None => id,
    }
}

fn markdown_inline_code(text: &str) -> String {
    let mut longest = 0usize;
    let mut current = 0usize;
    for ch in text.chars() {
        if ch == '`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    let fence = "`".repeat(longest + 1);
    if text.starts_with('`') || text.ends_with('`') || text.starts_with(' ') || text.ends_with(' ')
    {
        format!("{fence} {text} {fence}")
    } else {
        format!("{fence}{text}{fence}")
    }
}

fn markdown_blockquote(text: &str, lang: Lang) -> String {
    let trimmed = text.trim();
    let total = trimmed.chars().count();
    let body = if total > MAX_APPROVAL_BODY_CHARS {
        let clipped: String = trimmed.chars().take(MAX_APPROVAL_BODY_CHARS).collect();
        let omitted = total - MAX_APPROVAL_BODY_CHARS;
        match lang {
            Lang::Zh => format!("{clipped}\n…（已省略剩余 {omitted} 字）"),
            Lang::En => format!("{clipped}\n… ({omitted} more characters omitted)"),
        }
    } else {
        trimmed.to_owned()
    };
    body.lines()
        .map(|line| {
            if line.is_empty() {
                ">".to_owned()
            } else {
                format!("> {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_agent_ref(kind: AgentKind, title: Option<&str>, session_id: Option<&str>) -> String {
    let mut out = format!("**{}**", kind.label());
    if let Some(title) = title.map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str(" · ");
        out.push_str(title);
    }
    if let Some(id) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str(" (");
        out.push_str(&markdown_inline_code(short_id(id)));
        out.push(')');
    }
    out
}

fn build_approval_spec(lang: Lang, ctx: &ApprovalContext<'_>) -> crate::models::ConfirmSpec {
    use crate::models::{
        ConfirmChoice, ConfirmDetail, ConfirmField, ConfirmFieldKind, ConfirmInput,
        ConfirmPresentation, ConfirmSpec,
    };
    let zh = lang == Lang::Zh;
    let from_name = ctx.from_kind.label();
    let to_name = ctx.to_kind.label();
    let caller_summary_ref = match ctx.from_title.map(str::trim).filter(|s| !s.is_empty()) {
        Some(title) if zh => format!("{from_name}（{title}）"),
        Some(title) => format!("{from_name} ({title})"),
        None => from_name.to_owned(),
    };
    let untrusted_workspace = ctx.action.untrusted_workspace();
    let adopting = matches!(ctx.action, ApprovalAction::Adopt { .. });
    let cwd_display = if ctx.cwd.trim().is_empty() {
        "-"
    } else {
        ctx.cwd.trim()
    };
    let project_name = crate::project::display_name(cwd_display);
    let project_name = if project_name.trim().is_empty() {
        "-".to_owned()
    } else {
        project_name
    };

    let (title, summary, tool_header, permission_mode, body_md) = match &ctx.action {
        ApprovalAction::Spawn {
            permission,
            inherited_yolo,
            label,
            title: child_title,
            model,
            effort,
            detached,
            task,
            trust,
        } => {
            let (perm_short, perm_desc, perm_mode) = match permission {
                SpawnPermission::ReadOnly => (
                    if zh { "只读" } else { "Read-only" },
                    if zh {
                        "只读（不改文件、不执行有副作用命令）"
                    } else {
                        "Read-only (no file changes or commands with side effects)"
                    },
                    "read-only",
                ),
                SpawnPermission::AgentDefault => (
                    if zh { "默认权限" } else { "Default" },
                    if zh {
                        "默认（遵循 Agent 自身权限策略）"
                    } else {
                        "Default (uses the Agent's own permission policy)"
                    },
                    "default",
                ),
                SpawnPermission::Yolo => {
                    let (short, detail) = match (zh, *inherited_yolo) {
                        (true, true) => ("YOLO（继承自父会话）", "**YOLO（继承自父会话，跳过权限确认，自动执行）**"),
                        (true, false) => ("YOLO（显式请求）", "**YOLO（显式请求，跳过权限确认，自动执行）**"),
                        (false, true) => ("YOLO (inherited from parent)", "**YOLO (inherited from parent, skips permission prompts and runs automatically)**"),
                        (false, false) => ("YOLO (explicit request)", "**YOLO (explicit request, skips permission prompts and runs automatically)**"),
                    };
                    (short, detail, "yolo")
                }
            };
            let (sup_short, sup_desc) = if *detached {
                (
                    if zh { "独立运行" } else { "Detached" },
                    if zh {
                        "独立运行（子会话直接向你提问）"
                    } else {
                        "Detached (child session asks you directly)"
                    },
                )
            } else {
                (
                    if zh { "受控托管" } else { "Supervised" },
                    if zh {
                        "受控托管（子会话的 AskHuman 提问将先由父会话回答）"
                    } else {
                        "Supervised (child session AskHuman prompts go to the parent session first)"
                    },
                )
            };
            let title = if untrusted_workspace && zh {
                format!("允许 {from_name} 创建 {to_name} 子会话并信任目录？")
            } else if untrusted_workspace {
                format!("Allow {from_name} to start {to_name} and trust folder?")
            } else if zh {
                format!("允许 {from_name} 创建 {to_name} 子会话？")
            } else {
                format!("Allow {from_name} to start a {to_name} child session?")
            };
            let summary = if zh {
                format!("{caller_summary_ref} 需要创建 {to_name} 子会话协助完成以下任务")
            } else {
                format!(
                    "{caller_summary_ref} wants to start a {to_name} child session for the task below"
                )
            };
            let mut summary = match (untrusted_workspace, zh) {
                (true, true) => format!("{summary}。允许后将同时为 {to_name} 信任 {cwd_display}"),
                (true, false) => {
                    format!("{summary}. Approving also trusts {cwd_display} for {to_name}")
                }
                _ => summary,
            };
            trust.warn_about_override(lang, &mut summary);
            let summary = if *permission == SpawnPermission::Yolo {
                format!("{summary} · {perm_short}")
            } else {
                summary
            };
            let tool_header = if zh {
                format!("创建子会话 · {to_name}（{perm_short} · {sup_short}）")
            } else {
                format!("New Child Session · {to_name} ({perm_short} · {sup_short})")
            };

            let mut target_meta = format_agent_ref(ctx.to_kind, *child_title, None);
            let mut tags = vec![if zh {
                "新建子会话"
            } else {
                "New child session"
            }
            .to_owned()];
            if let Some(lbl) = label.map(str::trim).filter(|s| !s.is_empty()) {
                tags.push(if zh {
                    format!("标签 {}", markdown_inline_code(lbl))
                } else {
                    format!("label {}", markdown_inline_code(lbl))
                });
            }
            if zh {
                target_meta.push_str(&format!("（{}）", tags.join(" · ")));
            } else {
                target_meta.push_str(&format!(" ({})", tags.join(" · ")));
            }

            let mut lines = vec![
                format!(
                    "- **{}**：{}",
                    if zh { "发起方" } else { "From" },
                    format_agent_ref(ctx.from_kind, ctx.from_title, Some(ctx.from_session_id))
                ),
                format!(
                    "- **{}**：{target_meta}",
                    if zh { "目标" } else { "Target" }
                ),
                format!(
                    "- **{}**：{}",
                    if zh { "工作目录" } else { "Workspace" },
                    markdown_inline_code(cwd_display)
                ),
                format!(
                    "- **{}**：{perm_desc}",
                    if zh { "权限" } else { "Permission" }
                ),
                format!(
                    "- **{}**：{sup_desc}",
                    if zh { "监督" } else { "Supervision" }
                ),
            ];
            if untrusted_workspace {
                lines.insert(3, if zh {
                    format!("- **目录信任**：此目录尚未被 {to_name} 信任。选择「允许」将同时为 {to_name} 信任此目录；也可选择「仅启动，稍后在终端自行信任」。")
                } else {
                    format!("- **Workspace trust**: This folder is not yet trusted by {to_name}. Approving will also trust this folder for {to_name}, or choose \"Launch & handle trust in terminal\" to handle it there.")
                });
            }
            let mut model_parts = Vec::new();
            if let Some(m) = model.map(str::trim).filter(|s| !s.is_empty()) {
                model_parts.push(markdown_inline_code(m));
            }
            if let Some(e) = effort.map(str::trim).filter(|s| !s.is_empty()) {
                model_parts.push(if zh {
                    format!("推理强度 {}", markdown_inline_code(e))
                } else {
                    format!("effort {}", markdown_inline_code(e))
                });
            }
            if !model_parts.is_empty() {
                lines.push(format!(
                    "- **{}**：{}",
                    if zh { "模型" } else { "Model" },
                    model_parts.join(" · ")
                ));
            }
            let body = format!(
                "{}\n\n---\n\n**{}**\n\n{}",
                lines.join("\n"),
                if zh {
                    "任务指令"
                } else {
                    "Task instructions"
                },
                markdown_blockquote(task, lang)
            );
            (title, summary, tool_header, perm_mode, body)
        }
        ApprovalAction::Send {
            target_title,
            target_session_id,
            target_ended,
            message,
            attachments,
        } => {
            let title = match (zh, *target_ended) {
                (true, true) => format!("允许 {from_name} 唤醒已结束的 {to_name} 会话？"),
                (true, false) => format!("允许 {from_name} 唤醒空闲的 {to_name} 会话？"),
                (false, true) => format!("Allow {from_name} to wake an ended {to_name} session?"),
                (false, false) => format!("Allow {from_name} to wake an idle {to_name} session?"),
            };
            let summary = match (zh, *target_ended) {
                (true, true) => {
                    format!("{caller_summary_ref} 需要向已结束的 {to_name} 会话发送消息并唤醒")
                }
                (true, false) => {
                    format!("{caller_summary_ref} 需要向空闲中的 {to_name} 会话发送消息并唤醒")
                }
                (false, true) => {
                    format!("{caller_summary_ref} wants to wake an ended {to_name} session with a message")
                }
                (false, false) => {
                    format!("{caller_summary_ref} wants to wake an idle {to_name} session with a message")
                }
            };
            let tool_header = if zh {
                format!("唤醒会话 · {to_name}")
            } else {
                format!("Wake Session · {to_name}")
            };
            let mut lines = vec![
                format!(
                    "- **{}**：{}",
                    if zh { "发起方" } else { "From" },
                    format_agent_ref(ctx.from_kind, ctx.from_title, Some(ctx.from_session_id))
                ),
                format!(
                    "- **{}**：{}{}",
                    if zh { "目标" } else { "Target" },
                    format_agent_ref(ctx.to_kind, *target_title, Some(target_session_id)),
                    match (zh, *target_ended) {
                        (true, true) => " · 当前已结束，发送后将恢复并开始新回合",
                        (true, false) => " · 当前空闲，发送后将开始新回合",
                        (false, true) => " · currently ended; sending will resume it in a new turn",
                        (false, false) => " · currently idle; sending will start a new turn",
                    }
                ),
                format!(
                    "- **{}**：{}",
                    if zh { "工作目录" } else { "Workspace" },
                    markdown_inline_code(cwd_display)
                ),
            ];
            if !attachments.is_empty() {
                let preview: Vec<String> = attachments
                    .iter()
                    .take(5)
                    .map(|name| markdown_inline_code(name))
                    .collect();
                let extra = attachments.len().saturating_sub(preview.len());
                let list = if extra > 0 {
                    if zh {
                        format!("{} 等共 {} 个文件", preview.join("、"), attachments.len())
                    } else {
                        format!("{} (+{extra} more)", preview.join(", "))
                    }
                } else {
                    preview.join(if zh { "、" } else { ", " })
                };
                lines.push(format!(
                    "- **{}**：{list}",
                    if zh { "附件" } else { "Attachments" }
                ));
            }
            let body = format!(
                "{}\n\n---\n\n**{}**\n\n{}",
                lines.join("\n"),
                if zh { "消息内容" } else { "Message" },
                markdown_blockquote(message, lang)
            );
            (title, summary, tool_header, "wake", body)
        }
        ApprovalAction::Adopt {
            target_title,
            target_session_id,
        } => {
            let title = if zh {
                format!("允许 {from_name} 托管该 {to_name} 会话？")
            } else {
                format!("Allow {from_name} to supervise this {to_name} session?")
            };
            let summary = if zh {
                format!("{caller_summary_ref} 需要托管该 {to_name} 会话并接管其 AskHuman 提问")
            } else {
                format!(
                    "{caller_summary_ref} wants to supervise this {to_name} session and handle its AskHuman prompts"
                )
            };
            let tool_header = if zh {
                format!("托管会话 · {to_name}")
            } else {
                format!("Supervise Session · {to_name}")
            };
            let lines = [
                format!(
                    "- **{}**：{}",
                    if zh { "发起方" } else { "From" },
                    format_agent_ref(ctx.from_kind, ctx.from_title, Some(ctx.from_session_id))
                ),
                format!(
                    "- **{}**：{}",
                    if zh { "目标" } else { "Target" },
                    format_agent_ref(ctx.to_kind, *target_title, Some(target_session_id))
                ),
                format!(
                    "- **{}**：{}",
                    if zh { "工作目录" } else { "Workspace" },
                    markdown_inline_code(cwd_display)
                ),
            ];
            let warning = if zh {
                format!(
                    "> 托管后，目标会话后续的 AskHuman 提问将先交给 **{from_name}** 回答，不再直接弹窗问你。你可随时在 Agents 面板手动解除托管，或由父会话在拿不准时升级转交给你。"
                )
            } else {
                format!(
                    "> Once supervised, future AskHuman prompts from the target session will be routed to **{from_name}** first instead of popping up to you directly. You can detach supervision anytime in the Agents panel, or the parent session can escalate back to you."
                )
            };
            let body = format!("{}\n\n{warning}", lines.join("\n"));
            (title, summary, tool_header, "supervise", body)
        }
    };

    let choices = approval_options(
        lang,
        ctx.from_kind,
        ctx.to_kind,
        adopting,
        untrusted_workspace,
    )
    .into_iter()
    .map(|(choice, label, description)| ConfirmChoice {
        id: choice.action_id().into(),
        label,
        description,
        role: choice.role(),
        variant: None,
    })
    .collect();

    let created_at = chrono::Local::now().format("%H:%M:%S").to_string();
    ConfirmSpec {
        title,
        context: vec![
            ConfirmField {
                id: "agent".into(),
                label: if zh { "发起 Agent" } else { "Agent" }.into(),
                value: from_name.into(),
                kind: ConfirmFieldKind::Text,
            },
            ConfirmField {
                id: "project".into(),
                label: if zh { "项目" } else { "Project" }.into(),
                value: project_name,
                kind: ConfirmFieldKind::Text,
            },
            ConfirmField {
                id: "workspace".into(),
                label: if zh { "工作目录" } else { "Workspace" }.into(),
                value: cwd_display.into(),
                kind: ConfirmFieldKind::Path,
            },
            ConfirmField {
                id: "tool".into(),
                label: if zh { "协作动作" } else { "Action" }.into(),
                value: tool_header,
                kind: ConfirmFieldKind::Text,
            },
            ConfirmField {
                id: "permission_mode".into(),
                label: if zh { "模式" } else { "Mode" }.into(),
                value: permission_mode.into(),
                kind: ConfirmFieldKind::Text,
            },
            ConfirmField {
                id: "created_at".into(),
                label: if zh { "时间" } else { "Time" }.into(),
                value: created_at,
                kind: ConfirmFieldKind::Text,
            },
        ],
        detail: ConfirmDetail { summary, body_md },
        choices,
        presentation: ConfirmPresentation::SingleSelectSubmit {
            input: Some(ConfirmInput {
                id: "reason".into(),
                visible_when_action_id: Approval::Deny.action_id().into(),
                visible_when_action_ids: vec![Approval::DenyPair.action_id().into()],
                always_visible: false,
                required: false,
                prefix_chars_by_action_id: Default::default(),
                label: if zh {
                    "拒绝原因（可选）"
                } else {
                    "Reason for denial (optional)"
                }
                .into(),
                placeholder: if zh {
                    "告诉发起会话为什么拒绝，或应该改用什么方式…"
                } else {
                    "Tell the requesting session why this was denied or what to do instead…"
                }
                .into(),
                max_chars: 1000,
            }),
            submit_label: if zh {
                "提交决定"
            } else {
                "Submit decision"
            }
            .into(),
            default_action_id: None,
        },
        dismiss_action_id: Approval::Deny.action_id().into(),
    }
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
    state: &Arc<ServerState>,
    lang: Lang,
    ctx: &ApprovalContext<'_>,
) -> Result<AuthDecision, String> {
    let spec = build_approval_spec(lang, ctx);
    let source = match lang {
        Lang::Zh => "Agent 协作",
        Lang::En => "Agent collaboration",
    };
    let task = crate::ipc::ConfirmTask {
        development: None,
        caller_cwd: (!ctx.cwd.trim().is_empty()).then(|| ctx.cwd.to_owned()),
        spec,
        popup_edit: None,
        source: source.into(),
        lang: lang.code().into(),
        project: ctx.cwd.to_owned(),
        agent_kind: ctx.from_kind.as_str().into(),
        agent_session_id: ctx.from_session_id.to_owned(),
        caller_pid: 0,
        memory: None,
    };
    let Some(result) = super::run_internal_collab_confirm(
        state,
        task,
        ctx.from_title.map(str::to_owned),
        crate::cli::agents_collab_cmd::RESPONSE_TIMEOUT,
    )
    .await?
    else {
        return Ok(AuthDecision {
            grant_workspace_trust: false,
            allowed: false,
            reason: None,
        });
    };
    let Some(choice) = Approval::from_action_id(&result.action_id) else {
        return Ok(AuthDecision {
            grant_workspace_trust: false,
            allowed: false,
            reason: None,
        });
    };
    if matches!(
        choice,
        Approval::AllowPair | Approval::AllowTarget | Approval::DenyPair
    ) {
        remember(ctx.from_kind, ctx.to_kind, choice)?;
    }
    let allow_with_trust = matches!(
        choice,
        Approval::AllowOnce | Approval::AllowPair | Approval::AllowTarget
    );
    let allowed = allow_with_trust || choice == Approval::AllowOnceTerminalTrust;
    let reason = if allowed {
        None
    } else {
        result
            .comment
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
    };
    Ok(AuthDecision {
        allowed,
        grant_workspace_trust: allow_with_trust && ctx.action.untrusted_workspace(),
        reason,
    })
}

fn check_send(q: Quiescence, no_wake: bool, idle_only: bool) -> Result<bool, &'static str> {
    match q {
        Quiescence::WaitingHuman => Err("waitingHuman"),
        Quiescence::WaitingChildren | Quiescence::WaitingSupervisor => Err("targetWaiting"),
        Quiescence::Failed | Quiescence::Idle | Quiescence::Ended if no_wake => Err("notWorking"),
        Quiescence::Failed | Quiescence::Idle | Quiescence::Ended => Ok(true),
        _ if idle_only => Err("targetWorking"),
        _ => Ok(false),
    }
}

fn map_ended_unavailable(q: Quiescence, code: &str) -> &str {
    if q == Quiescence::Ended
        && matches!(
            code,
            "idleUnsupported" | "desktopDisconnected" | "nativeUnavailable"
        )
    {
        "sessionEnded"
    } else {
        code
    }
}

fn send_turn_id(r: &Value, wake: bool, dry_run: bool) -> Option<&str> {
    if wake {
        None
    } else if dry_run {
        agent_control::native_active_turn_id(r)
    } else {
        // The gate compares registry identities, including a turn assigned by Rex.
        r["activeTurnId"].as_str()
    }
}

struct AuthorizedSend {
    kind: AgentKind,
    target: String,
    from_kind: Option<AgentKind>,
    q: Quiescence,
    messenger_state: crate::agents::messenger::EffectiveState,
    expected_turn_id: Option<String>,
    expected_turn_gen: Option<u64>,
    request: MessageRequest,
    audit: PeerAuditEntry,
    lang: Lang,
}

enum SendStage {
    Reply(Value),
    Ready(Box<AuthorizedSend>),
}

async fn send(
    state: &Arc<ServerState>,
    cfg: &AppConfig,
    caller: &VerifiedCaller,
    r: &Value,
    action: CollabAction,
) -> Result<Value, String> {
    match send_plan_and_authorize(state, cfg, caller, r, action, &agent_control::LiveChats).await? {
        SendStage::Reply(reply) => Ok(reply),
        SendStage::Ready(ready) => {
            // Approval remains cancellable. Once authorized, finish the receipt and audit even on EOF.
            let state = Arc::clone(state);
            tokio::spawn(finish_send(state, *ready, agent_control::LiveChats))
                .await
                .map_err(|error| error.to_string())
        }
    }
}

#[cfg(test)]
async fn send_with<C: agent_control::NativeChat>(
    state: &Arc<ServerState>,
    cfg: &AppConfig,
    caller: &VerifiedCaller,
    r: &Value,
    action: CollabAction,
    chats: C,
) -> Result<Value, String> {
    match send_plan_and_authorize(state, cfg, caller, r, action, &chats).await? {
        SendStage::Reply(reply) => Ok(reply),
        SendStage::Ready(ready) => Ok(finish_send(Arc::clone(state), *ready, chats).await),
    }
}

async fn send_plan_and_authorize<C: agent_control::NativeChat>(
    state: &Arc<ServerState>,
    cfg: &AppConfig,
    caller: &VerifiedCaller,
    r: &Value,
    action: CollabAction,
    chats: &C,
) -> Result<SendStage, String> {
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
        return Ok(SendStage::Reply(error("emptyMessage")));
    }
    if caller.is_self(r) {
        return Ok(SendStage::Reply(error("selfSend")));
    }
    let (kind, id) = key(r);
    let q = quiescence(state, r);
    let wake = match check_send(q, no_wake, idle_only) {
        Ok(w) => w,
        Err(code) => return Ok(SendStage::Reply(error(code))),
    };
    let sender = caller.sender();
    let (from_kind, from_id, label) = caller.identity();
    let policy = cfg.agent_collaboration.resolve_policy(from_kind, kind);
    let Some(messenger) = agent_control::messenger_for(state, r, chats) else {
        return Ok(SendStage::Reply(error("sessionNotFound")));
    };
    if messenger.state == crate::agents::messenger::EffectiveState::WaitingHuman {
        return Ok(SendStage::Reply(error("waitingHuman")));
    }
    let target = format!("{}:{id}", kind.as_str());
    let expected_turn_id = send_turn_id(r, wake, dry_run);
    if dry_run {
        let plan =
            agent_control::plan_send_dry_run_with(&messenger, &sender, id, expected_turn_id, chats)
                .await
                .map_err(|code| map_ended_unavailable(q, code));
        let can_deliver = plan.is_ok();
        return Ok(SendStage::Reply(
            json!({"ok":true,"dryRun":true,"target":target,"sender":sender,"quiescence":q.as_str(),
            "tier":plan.ok().map(|t|t.tier()),"transport":plan.ok().map(|t|t.name()),"reason":plan.err(),
            "policy":policy.as_str(),"wouldWake":can_deliver && wake,"requiresApproval":can_deliver && wake && from_kind.is_some() && policy==CollabPolicy::Ask}),
        ));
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
        consumed_at: None,
        consumed_hook_event: None,
        consumed_thread_id: None,
        transport: None,
        reason: None,
    };
    if wake && from_kind.is_some() && policy == CollabPolicy::Deny {
        state
            .collab_audit
            .append(audit)
            .map_err(|e| e.to_string())?;
        return Ok(SendStage::Reply(denied_error(None)));
    }
    if let Err(code) = messenger.can_send(&request.sender) {
        return Ok(SendStage::Reply(error(map_ended_unavailable(q, code))));
    }
    if let Err(e) =
        state
            .collab_rate_limiter
            .lock()
            .unwrap()
            .check(&audit.from_label, &target, Instant::now())
    {
        return Ok(SendStage::Reply(e));
    }
    let lang = Lang::resolve(&cfg.general.language);
    if let Some(from) = from_kind.filter(|_| wake && policy == CollabPolicy::Ask) {
        let attachment_names: Vec<String> = request
            .attachments
            .iter()
            .map(|file| {
                let name = file.name.trim();
                if name.is_empty() {
                    std::path::Path::new(&file.path)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&file.path)
                        .to_owned()
                } else {
                    name.to_owned()
                }
            })
            .collect();
        let ctx = ApprovalContext {
            from_kind: from,
            from_session_id: audit.from_session_id.as_deref().unwrap_or_default(),
            from_title: caller.title(),
            to_kind: kind,
            cwd: r["cwd"].as_str().unwrap_or_default(),
            action: ApprovalAction::Send {
                target_title: audit.to_title.as_deref(),
                target_session_id: id,
                target_ended: q == Quiescence::Ended,
                message: &message,
                attachments: &attachment_names,
            },
        };
        let decision = authorize(state, lang, &ctx).await?;
        if !decision.allowed {
            audit.reason = decision.reason.clone();
            state
                .collab_audit
                .append(audit)
                .map_err(|e| e.to_string())?;
            return Ok(SendStage::Reply(denied_error(decision.reason.as_deref())));
        }
    }
    Ok(SendStage::Ready(Box::new(AuthorizedSend {
        kind,
        target,
        from_kind,
        q,
        messenger_state: messenger.state,
        expected_turn_id: expected_turn_id.map(str::to_owned),
        expected_turn_gen: (!wake).then(|| r["turnGen"].as_u64()).flatten(),
        request,
        audit,
        lang,
    })))
}

async fn finish_send<C: agent_control::NativeChat>(
    state: Arc<ServerState>,
    ready: AuthorizedSend,
    chats: C,
) -> Value {
    let AuthorizedSend {
        kind,
        target,
        from_kind,
        q,
        messenger_state,
        expected_turn_id,
        expected_turn_gen,
        request,
        mut audit,
        lang,
    } = ready;
    let gate = state.agent_controls.send_gate.lock().await;
    let outcome = agent_control::deliver_agent_message_with(
        &state,
        &request,
        &chats,
        messenger_state,
        agent_control::ExpectedTurn {
            id: expected_turn_id.as_deref(),
            gen: expected_turn_gen,
        },
        gate,
    )
    .await;
    let hook_queued = matches!(outcome, DeliveryOutcome::HookQueued { .. });
    let mut result = agent_control::console_receipt(outcome, lang);
    let accepted = result["status"] == "accepted";
    result["ok"] = json!(accepted);
    result["operationId"] = json!(audit.id);
    audit.at = if hook_queued {
        state
            .interject
            .take_enqueued_at(&request.operation_id)
            .unwrap_or_else(now_ms)
    } else {
        now_ms()
    };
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
        state.activity_timeline.message_received(
            kind,
            &request.session_id,
            audit.from_label.clone(),
            &audit.summary,
            audit.at,
            &request.operation_id,
        );
        state.watch.notify.notify_one();
    } else {
        let code = result["reason"]
            .as_str()
            .unwrap_or("deliveryUnknown")
            .to_owned();
        let mapped = map_ended_unavailable(q, &code).to_owned();
        if mapped != code {
            result["reason"] = json!(mapped);
        }
        result["code"] = json!(mapped);
    }
    if let Err(e) = state.collab_audit.append(audit) {
        result["auditError"] = json!(e.to_string());
        super::log(&format!("Cannot persist collaboration delivery: {e:#}"));
    }
    result
}

#[derive(Default)]
pub(super) struct PendingSpawns(
    HashMap<String, PendingSpawn>,
    HashMap<Session, std::sync::Weak<tokio::sync::Mutex<()>>>,
);

#[derive(Clone)]
struct PendingSpawn {
    agent: AgentKind,
    permission: SpawnPermission,
    cwd: String,
    task_sha256: String,
    min_session_seq: u64,
    armed: bool,
    parent_kind: Option<AgentKind>,
    parent_session_id: Option<String>,
    spawn_label: Option<String>,
    title: Option<String>,
    spawn_depth: u8,
    supervisor: Option<(AgentKind, String)>,
    placement_label: Option<String>,
    terminal: Option<String>,
    created_at: Instant,
    keep_open: bool,
    process_ownership: Option<LaunchProcessOwnership>,
    rex: Option<OwnedRexBlock>,
    waiting_trust: bool,
    resolved_session: Option<(AgentKind, String, u64)>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct SpawnObservation {
    pub launch_id: Option<String>,
    pub bound: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct TurnEndOutcome {
    pub reported: bool,
    pub notified: bool,
}

impl PendingSpawns {
    const TTL: Duration = Duration::from_secs(1800);

    #[cfg(target_os = "macos")]
    pub(super) fn rex_by_launch(&self, id: &str) -> Option<OwnedRexBlock> {
        let p = self.0.get(id)?;
        p.rex.clone().filter(|_| p.created_at.elapsed() < Self::TTL)
    }

    pub(super) fn rex_children(&self, key: &RexWindowKey) -> Vec<TrackedWindowChild> {
        let mut children: Vec<_> = self
            .0
            .values()
            .filter(|p| p.created_at.elapsed() < Self::TTL && p.block_in_window(key).is_some())
            .collect();
        children.sort_by_key(|p| p.created_at);
        children
            .into_iter()
            .filter_map(PendingSpawn::dock_child)
            .collect()
    }

    #[cfg(any(target_os = "macos", test))]
    pub(super) fn release_closed_blocks(&mut self, key: &RexWindowKey, closed: &[String]) {
        self.0.retain(|_, p| {
            p.resolved_session.is_some()
                || !p
                    .block_in_window(key)
                    .is_some_and(|id| closed.iter().any(|b| b == id))
        });
    }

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
        let mut pending = self.0.remove(key).ok_or("spawnExpired")?;
        pending.armed = true;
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
                    && p.created_at.elapsed() < Self::TTL
                    && (p.resolved_session.is_none() || p.placement_label.is_none())
            })
            .count()
    }
}

impl PendingSpawn {
    fn block_in_window(&self, key: &RexWindowKey) -> Option<&str> {
        let b = self.rex.as_ref()?;
        (!b.dedicated_window && b.server == key.0 && b.session_id == key.1 && b.window_id == key.2)
            .then_some(b.block_id.as_str())
    }

    fn dock_child(&self) -> Option<TrackedWindowChild> {
        let block = self.rex.as_ref().filter(|b| !b.dedicated_window)?;
        Some(TrackedWindowChild {
            block_id: block.block_id.clone(),
            launch_id: Some(block.launch_id.clone()),
            session_id: self.resolved_session.as_ref().map(|(_, id, _)| id.clone()),
            parent_session_id: self.parent_session_id.clone(),
            parent_block_id: block.parent_block_id.clone(),
            agent: self.agent.as_str().into(),
            label: self
                .title
                .as_ref()
                .or(self.spawn_label.as_ref())
                .cloned()
                .unwrap_or_else(|| self.agent.as_str().into()),
            detached_supervision: self.supervisor.is_none(),
            depth: self.spawn_depth.saturating_sub(1),
            status: if self.waiting_trust && self.resolved_session.is_none() {
                crate::integrations::rex_dock::DockStatus::WaitingHuman
            } else {
                crate::integrations::rex_dock::DockStatus::Idle
            },
        })
    }

    fn bind(&self, state: &ServerState, sid: &str, generation: u64) -> bool {
        // The wrapper binds before starting its child. A hook without the socket
        // means it continued in degraded mode and must never arm a deadline.
        let ownership = self.process_ownership.clone();
        #[cfg(unix)]
        let ownership = ownership.map(|mut owner| {
            use std::os::unix::fs::FileTypeExt;
            owner.ctrl_socket_path = owner.ctrl_socket_path.filter(|path| {
                std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_socket())
            });
            owner
        });
        if !state.agents.bind_collab_spawn(
            self.agent,
            sid,
            Some(generation),
            self.parent_kind.zip(self.parent_session_id.clone()),
            self.spawn_label.clone(),
            self.spawn_depth,
            self.supervisor.clone(),
            self.placement_label.clone(),
            self.terminal.clone(),
            self.keep_open,
            self.permission,
            ownership,
            self.rex.clone(),
        ) {
            return false;
        }
        arm_auto_close(state, self.agent, sid);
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

fn replay_settled_turn_end_under_routing(
    state: &Arc<ServerState>,
    routing: &mut Routing,
    kind: AgentKind,
    sid: &str,
) -> TurnEndOutcome {
    // Call only after releasing `pending_spawns` so downstream status broadcasts cannot re-enter it.
    if let Some(rec) = state
        .agents
        .active_record(kind, sid)
        .filter(|r| r.state == AgentState::Idle && r.turn_gen > 0)
    {
        let failed = rec
            .last_turn_result
            .as_ref()
            .is_some_and(|r| r.outcome.needs_attention());
        return turn_ended_under_routing(state, routing, kind, sid, failed);
    }
    TurnEndOutcome::default()
}

// The hook can arrive before open_spawn_terminal returns the actual placement.
// Whichever side arrives second binds the complete lineage exactly once.
// Shared multi-session hosts (such as `codex app-server --managed-daemon`) do not pass per-launch
// environment variables to hooks, so they match by `(kind, cwd, prompt_sha256)` for new sessions
// created after the spawn was reserved.
pub(super) fn observe_spawn(
    state: &ServerState,
    launch_id: Option<&str>,
    kind: AgentKind,
    sid: &str,
    cwd: Option<&str>,
    prompt_sha256: Option<&str>,
    allow_content_match: bool,
) -> SpawnObservation {
    let mut pending = state.pending_spawns.lock().unwrap();
    pending.prune();
    let Some(candidate) = state.agents.spawn_candidate(kind, sid) else {
        return SpawnObservation::default();
    };
    if candidate.already_bound {
        return SpawnObservation::default();
    }
    let direct_id = launch_id.and_then(|id| {
        let p = pending.0.get(id)?;
        (p.armed
            && p.agent == kind
            && p.resolved_session.is_none()
            && cwd.is_none_or(|reported| super::launch_same_cwd(reported, &p.cwd)))
        .then(|| id.to_owned())
    });
    let matched_id = direct_id.or_else(|| {
        if !allow_content_match || candidate.turn_gen > 1 {
            return None;
        }
        let (reported_cwd, prompt_hash) = (cwd?, prompt_sha256?);
        pending
            .0
            .iter()
            .filter(|(_, p)| {
                p.armed
                    && p.agent == kind
                    && p.resolved_session.is_none()
                    && !p.task_sha256.is_empty()
                    && p.task_sha256 == prompt_hash
                    && candidate.seq >= p.min_session_seq
                    && super::launch_same_cwd(reported_cwd, &p.cwd)
            })
            .min_by_key(|(_, p)| p.created_at)
            .map(|(id, _)| id.clone())
    });
    let Some(matched_id) = matched_id else {
        return SpawnObservation::default();
    };
    let p = pending
        .0
        .get_mut(&matched_id)
        .expect("matched launch exists");
    let ready = p.placement_label.is_some();
    if ready && !p.bind(state, sid, candidate.process_gen) {
        pending.0.remove(&matched_id);
        return SpawnObservation::default();
    }
    p.resolved_session = Some((kind, sid.into(), candidate.process_gen));
    #[cfg(target_os = "macos")]
    if let Some(block) = &p.rex {
        state.rex_docks.bind_session(block, sid);
    }
    SpawnObservation {
        launch_id: Some(matched_id),
        bound: ready,
    }
}

fn resolve_spawn_permission(
    rules: &AgentCollaborationConfig,
    target: AgentKind,
    requested: SpawnPermission,
    omitted: bool,
    parent_yolo: impl FnOnce() -> bool,
) -> SpawnPermission {
    if omitted
        && requested == SpawnPermission::AgentDefault
        && rules.default_spawn_permission == DefaultSpawnPermission::Inherit
        && rules.allow_yolo_spawn
        && crate::integrations::agent_launch::permission_choice(target)
        && parent_yolo()
    {
        SpawnPermission::Yolo
    } else {
        requested
    }
}

fn guardrails(
    cfg: &AgentCollaborationConfig,
    parent_depth: u8,
    children: usize,
    permission: SpawnPermission,
) -> Result<u8, &'static str> {
    let depth = parent_depth.saturating_add(1);
    if depth > cfg.max_depth || usize::from(depth) >= AgentRegistry::MAX_GRAPH_DEPTH {
        return Err("maxDepthExceeded");
    }
    if permission == SpawnPermission::Yolo && !cfg.allow_yolo_spawn {
        return Err("yoloNotAllowed");
    }
    if children >= cfg.max_children_per_parent as usize {
        return Err("maxChildrenExceeded");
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
                if let Some((_, sid, _)) = &p.resolved_session {
                    return Some(sid.clone());
                }
            }
            notified.await;
        }
    })
    .await
    .unwrap_or_default()
}

struct SpawnReservation {
    state: Arc<ServerState>,
    key: String,
    committed: bool,
}

impl Drop for SpawnReservation {
    fn drop(&mut self) {
        if !self.committed {
            self.state
                .pending_spawns
                .lock()
                .unwrap()
                .0
                .remove(&self.key);
        }
    }
}

fn pressure_candidates(state: &ServerState, parent: &Session) -> Vec<AgentRecord> {
    let cfg = state.config.lock().unwrap();
    let mut candidates: Vec<_> = state
        .agents
        .active_children_supervised_by(&parent.1)
        .into_iter()
        .filter(|r| {
            r.supervisor_kind == Some(parent.0)
                && r.parent_kind == Some(parent.0)
                && r.parent_session_id.as_ref() == Some(&parent.1)
                && auto_candidate(r, &cfg.agent_collaboration)
        })
        .collect();
    candidates.sort_by_key(|r| {
        (
            r.approved_end.as_ref().and_then(|a| a.completed_at),
            r.started_at,
            r.seq,
        )
    });
    candidates
}

fn reserve_slot(
    state: &Arc<ServerState>,
    key: &str,
    entry: &PendingSpawn,
) -> Result<SpawnReservation, &'static str> {
    let _routing = state.collab_supervision.routing.lock().unwrap();
    let mut pending = state.pending_spawns.lock().unwrap();
    pending.prune();
    let cfg = state.config.lock().unwrap();
    let rules = &cfg.agent_collaboration;
    if !rules.enabled() {
        return Err("agentCollaborationDisabled");
    }
    if close_blocked(state) {
        return Err("daemonDraining");
    }
    if pending.0.len() >= 128
        && !pending
            .0
            .values()
            .any(|p| p.resolved_session.is_some() && p.placement_label.is_some())
    {
        return Err("tooManyPendingSpawns");
    }
    let mut entry = entry.clone();
    entry.min_session_seq = state.agents.next_seq();
    if let Some((kind, id)) = entry.parent_kind.zip(entry.parent_session_id.as_deref()) {
        if !state.agents.has_active_session(kind, id) {
            return Err("supervisorNotActive");
        }
        if state.close_coord.is_dispatched(kind, id) {
            return Err("sessionClosing");
        }
        entry.spawn_depth = guardrails(
            rules,
            state.agents.spawn_depth_of(id),
            state.agents.active_children_count(id) + pending.count(id),
            entry.permission,
        )?;
        state.close_coord.invalidate_probe(kind, id);
    }
    pending.reserve(key.into(), entry)?;
    Ok(SpawnReservation {
        state: state.clone(),
        key: key.into(),
        committed: false,
    })
}

async fn reserve_with_pressure<F: std::future::Future<Output = bool>>(
    state: &Arc<ServerState>,
    key: &str,
    entry: &PendingSpawn,
    reclaim: impl Fn(AgentRecord) -> F,
) -> Result<SpawnReservation, &'static str> {
    let reserve = || reserve_slot(state, key, entry);
    let Some(parent) = entry.parent_kind.zip(entry.parent_session_id.clone()) else {
        return reserve();
    };
    // Serialize quota decisions for this parent only. A competing launch sees the reservation
    // as soon as the reclaimed slot is occupied, before the terminal opens.
    let gate = {
        let mut pending = state.pending_spawns.lock().unwrap();
        pending.1.retain(|_, gate| gate.strong_count() != 0);
        let weak = pending.1.entry(parent.clone()).or_default();
        let gate = weak.upgrade().unwrap_or_default();
        *weak = Arc::downgrade(&gate);
        gate
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        let _quota = gate.lock().await;
        match reserve() {
            Err("maxChildrenExceeded") => {}
            other => return other,
        }
        for candidate in pressure_candidates(state, &parent) {
            reclaim(candidate).await;
            match reserve() {
                Err("maxChildrenExceeded") => {}
                other => return other,
            }
        }
        Err("maxChildrenExceeded")
    })
    .await
    .unwrap_or(Err("maxChildrenExceeded"))
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn layout_candidates(
    state: &ServerState,
    parent: &Session,
    window: &crate::integrations::terminal_placement::ParentRexWindow,
    layers: &crate::integrations::terminal_placement::WindowLayerSnapshot,
) -> Vec<AgentRecord> {
    let mut candidates = pressure_candidates(state, parent);
    candidates.retain(|r| {
        r.owned_rex_block.as_ref().is_some_and(|b| {
            b.server == window.server
                && b.session_id == window.session_id
                && b.window_id == window.window_id
                && !b.dedicated_window
                && b.block_id != window.parent_block_id
                && (layers.floating_children.contains(&b.block_id)
                    || layers.detached_children.contains(&b.block_id)
                    || layers.tiled_children.contains(&b.block_id))
        })
    });
    candidates.sort_by_key(|r| {
        let id = &r.owned_rex_block.as_ref().unwrap().block_id;
        !(layers.detached_children.contains(id) || layers.floating_children.contains(id))
    });
    candidates
}

#[cfg(target_os = "macos")]
async fn root_window(
    state: &ServerState,
    parent: Option<&Session>,
    pid: u32,
) -> Result<ParentRexWindow, String> {
    // A hidden parent has no window in block.inspect. Follow birth lineage, never supervision.
    if let Some(record) = parent.and_then(|(kind, id)| state.agents.active_record(*kind, id)) {
        if let Some(window) = rex_dock_link::owned_window(state, &record) {
            return Ok(window);
        }
    }
    let block = tokio::task::spawn_blocking(move || placement::discover_parent_rex_block(pid))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    if let Some(window) = state.rex_docks.child_window(&block) {
        return Ok(window);
    }
    let window = ParentRexWindow {
        server: block.server,
        session_id: block.session_id,
        window_id: block.window_id.ok_or("missing Rex window")?,
        parent_block_id: block.block_id,
    };
    Ok(state.rex_docks.window(&window.key()).unwrap_or(window))
}

#[cfg(target_os = "macos")]
async fn prepare_window(
    state: &Arc<ServerState>,
    parent: Option<Session>,
    prepared: &super::task_launch::PreparedSpawn,
) -> Option<super::task_launch::WindowPlacement> {
    let request = &prepared.spawn.request;
    if prepared.record.is_none() || request.parent_terminal.as_deref() != Some("rex") {
        return None;
    }
    let parent = parent?;
    let window = root_window(state, Some(&parent), request.parent_pid?)
        .await
        .ok()?;
    let context = rex_dock_link::begin_window(state, window).await;
    if request.mode != crate::config::RexPlacementMode::Auto {
        return Some(context);
    }
    let inspect = || {
        let window = context.window.clone();
        let persisted = context.persisted.clone();
        tokio::task::spawn_blocking(move || placement::inspect_window_children(&window, &persisted))
    };
    let _ = tokio::time::timeout(Duration::from_secs(8), async {
        let Ok(Ok(mut layers)) = inspect().await else {
            return;
        };
        for candidate in layout_candidates(state, &parent, &context.window, &layers) {
            if !placement::needs_pressure_reclaim(&layers) {
                break;
            }
            if run_auto_close_for_session(state, candidate, CloseTrigger::PressureLayout).await {
                let Ok(Ok(updated)) = inspect().await else {
                    break;
                };
                layers = updated;
            }
        }
    })
    .await;
    Some(context)
}

async fn place_and_bind(
    mut reservation: SpawnReservation,
    prepared: super::task_launch::PreparedSpawn,
    window: Option<super::task_launch::WindowPlacement>,
) -> Result<super::task_launch::SpawnStarted, String> {
    let state = &reservation.state;
    // A dock checkpoint must include the child if its Rex placement has started.
    #[cfg(target_os = "macos")]
    let _admission =
        if window.is_some() || prepared.spawn.request.parent_terminal.as_deref() == Some("rex") {
            rex_dock_link::admit_layout(state).await?
        } else {
            None
        };
    #[cfg(target_os = "macos")]
    let window = window.map(|c| rex_dock_link::window_placement(state, c.window, c._guard));
    let started = super::task_launch::start_collab_spawn(
        state,
        prepared,
        &mut reservation.key,
        window.as_ref(),
    )
    .await?;
    #[cfg(target_os = "macos")]
    let child_entry;
    let (bound, replayed_session) = {
        let mut routing = state.collab_supervision.routing.lock().unwrap();
        let mut pending = state.pending_spawns.lock().unwrap();
        let p = pending.0.get_mut(&reservation.key).ok_or("spawnExpired")?;
        p.placement_label = Some(started.placement_label.clone());
        p.terminal.clone_from(&started.terminal);
        p.keep_open = started.keep_open;
        p.process_ownership.clone_from(&started.process_ownership);
        p.rex.clone_from(&started.rex);
        if let Some(sid) = &started.session_id {
            let generation = state
                .agents
                .process_gen_of(p.agent, sid)
                .ok_or("sessionChanged")?;
            p.resolved_session = Some((p.agent, sid.clone(), generation));
        }
        #[cfg(target_os = "macos")]
        {
            child_entry = p.dock_child();
        }
        let settled = if let Some((kind, sid, generation)) = p.resolved_session.clone() {
            if !p.bind(state, &sid, generation) {
                return Err("lineageConflict".into());
            }
            Some((kind, sid))
        } else {
            None
        };
        drop(pending);
        if let Some((kind, sid)) = settled {
            let outcome = replay_settled_turn_end_under_routing(state, &mut routing, kind, &sid);
            (true, outcome.reported.then_some((kind, sid)))
        } else {
            (false, None)
        }
    };
    if let Some((kind, sid)) = replayed_session {
        state.failure_confirmations.cancel(kind, &sid);
    }
    reservation.committed = started.launch_id.is_some();
    #[cfg(target_os = "macos")]
    {
        if let Some(child) = child_entry {
            let update = started.dock_update.as_ref();
            if let Some(root) = update
                .map(|u| &u.window)
                .or_else(|| window.as_ref().map(|w| &w.window))
            {
                rex_dock_link::record_spawn_outcome(state, root, child, update);
            }
        }
        drop(window);
    }
    if bound {
        state.agents.persist();
        notify(state);
    }
    Ok(started)
}

#[allow(clippy::too_many_arguments)]
async fn authorize_standalone_workspace_trust(
    state: &Arc<ServerState>,
    lang: Lang,
    caller_kind: Option<AgentKind>,
    caller_sid: Option<&str>,
    caller_title: Option<&str>,
    agent: AgentKind,
    cwd: &str,
    assessment: &TrustAssessment,
) -> Result<StandaloneTrustAction, String> {
    let requester_summary = caller_kind.map(|kind| {
        let requester = format_agent_ref(kind, caller_title, caller_sid);
        match lang {
            Lang::Zh => format!("发起方：{requester}"),
            Lang::En => format!("Requested by {requester}"),
        }
    });
    let task = crate::ipc::ConfirmTask {
        development: None,
        caller_cwd: Some(cwd.to_owned()),
        spec: workspace_trust::build_standalone_trust_confirm_spec(
            lang,
            agent,
            cwd,
            requester_summary.as_deref(),
            assessment,
        ),
        popup_edit: None,
        source: match lang {
            Lang::Zh => "Agent 协作",
            Lang::En => "Agent collaboration",
        }
        .into(),
        lang: lang.code().into(),
        project: cwd.to_owned(),
        agent_kind: caller_kind.unwrap_or(agent).as_str().into(),
        agent_session_id: caller_sid
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("workspace-trust:{}", uuid::Uuid::new_v4())),
        caller_pid: 0,
        memory: None,
    };
    let result = super::run_internal_collab_confirm(
        state,
        task,
        caller_title.map(str::to_owned),
        crate::cli::agents_collab_cmd::RESPONSE_TIMEOUT,
    )
    .await?;
    Ok(result
        .and_then(|result| StandaloneTrustAction::from_action_id(&result.action_id))
        .unwrap_or(StandaloneTrustAction::Cancel))
}

fn spawn_uses_desktop_route(agent: AgentKind, parent_terminal: Option<&str>) -> bool {
    use crate::codex_desktop::LaunchTarget;
    use crate::integrations::{agent_launch, terminal_placement};
    if !matches!(agent, AgentKind::Codex | AgentKind::Antigravity) {
        return false;
    }
    if terminal_placement::parent_supports_colocation(parent_terminal) {
        let item = agent_launch::readiness(agent);
        if item.launch_supported && item.ready {
            return false;
        }
    }
    let target = if agent == AgentKind::Codex {
        crate::codex_desktop::launch_status(false).target
    } else {
        crate::antigravity_desktop::launch_status(false).target
    };
    target == Some(LaunchTarget::Desktop)
}

async fn finalize_spawn_status(
    state: &ServerState,
    agent: AgentKind,
    started: &mut super::task_launch::SpawnStarted,
    lang: Lang,
    cwd: &str,
) -> (&'static str, Option<(&'static str, String)>) {
    use crate::integrations::rex_terminal::{inspect_for_trust_known, TrustScreenStatus};
    if started.session_id.is_some() {
        return ("started", None);
    }
    if let Some(rex) = &started.rex {
        let screen = inspect_for_trust_known(agent, rex).await;
        // The first hook may have arrived during either Rex call.
        {
            let mut pending = state.pending_spawns.lock().unwrap();
            if let Some(p) = pending.0.get_mut(&rex.launch_id) {
                if let Some((_, sid, _)) = &p.resolved_session {
                    started.session_id = Some(sid.clone());
                    return ("started", None);
                }
                p.waiting_trust = matches!(screen, TrustScreenStatus::WaitingTrust { .. });
            }
        }
        if let TrustScreenStatus::WaitingTrust { reason } = screen {
            rex_dock_link::push_all_docks(state);
            let notice = match lang {
                Lang::Zh => format!("{} 已在终端打开，但停在首次工作区信任提示界面（{}）。请在对应终端窗口手动确认信任后，会话将自动继续；请勿重复创建子会话。", agent.label(), cwd),
                Lang::En => format!("{} opened in the terminal and is waiting at its workspace trust prompt ({}). Confirm trust in that terminal pane to continue; do not spawn a duplicate child.", agent.label(), cwd),
            };
            return ("waitingTrust", Some((reason, notice)));
        }
    }
    ("launched", None)
}

async fn assess_spawn_trust(
    state: &Arc<ServerState>,
    cfg: &AppConfig,
    agent: AgentKind,
    cwd: &str,
    parent_terminal: Option<&str>,
    permission: SpawnPermission,
) -> Result<TrustAssessment, String> {
    if !workspace_trust::supports_terminal_trust(agent) {
        return Ok(TrustAssessment::NotApplicable);
    }
    let roots = state.workspace_trust_roots_for(agent, cfg);
    let cwd = cwd.to_owned();
    let parent_terminal = parent_terminal.map(str::to_owned);
    let inherit = cfg.agent_collaboration.inherit_worktree_trust;
    let yolo = permission == SpawnPermission::Yolo
        && crate::integrations::agent_launch::permission_choice(agent);
    tokio::task::spawn_blocking(move || {
        if spawn_uses_desktop_route(agent, parent_terminal.as_deref()) {
            TrustAssessment::NotApplicable
        } else {
            workspace_trust::assess_with_roots(
                agent,
                std::path::Path::new(&cwd),
                inherit,
                yolo,
                &roots,
            )
        }
    })
    .await
    .map_err(|e| e.to_string())
}

async fn spawn(
    state: &Arc<ServerState>,
    cfg: &AppConfig,
    caller: &VerifiedCaller,
    caller_pid: u32,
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
        permission: requested,
        permission_omitted,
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
    let Ok(cwd) = std::fs::canonicalize(&cwd) else {
        return Ok(error("missingCwd"));
    };
    let Ok(cwd) = cwd.into_os_string().into_string() else {
        return Ok(error("missingCwd"));
    };
    let choice = ModelChoice::new(model, effort);
    choice.check_for(agent)?;
    let title = title.as_deref().and_then(clean_title).map(|t| t.text);
    let label = label.as_deref().and_then(clean_title).map(|t| t.text);
    let rules = &cfg.agent_collaboration;
    let permission = resolve_spawn_permission(rules, agent, requested, permission_omitted, || {
        parent.is_some_and(|(kind, id)| state.agents.session_yolo(kind, id))
    });
    let inherited_yolo = permission != requested;
    let depth = if let Some((_, id)) = parent {
        match guardrails(rules, state.agents.spawn_depth_of(id), 0, permission) {
            Ok(depth) => depth,
            Err(code) => return Ok(error(code)),
        }
    } else {
        0
    };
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
                SpawnPermission::Yolo if inherited_yolo => "yolo (inherited from parent)",
                SpawnPermission::Yolo => "yolo (explicit request)",
                SpawnPermission::ReadOnly => "read-only",
            },
            label.as_deref().unwrap_or("-"),
            task.chars().take(240).collect::<String>()
        ),
        outcome: "denied".into(),
        consumed_at: None,
        consumed_hook_event: None,
        consumed_thread_id: None,
        transport: None,
        reason: None,
    };
    let display_task = task.clone();
    if permission == SpawnPermission::ReadOnly {
        task.insert_str(0, "Read-only task. Do not change files or system state, or run commands with side effects.\n\n");
    }
    agent_launch::validate_task_body(&task, false)?;
    let policy = rules.resolve_policy(from_kind, agent);
    if policy == CollabPolicy::Deny {
        state
            .collab_audit
            .append(audit)
            .map_err(|e| e.to_string())?;
        return Ok(denied_error(None));
    }
    let parent_pid = parent.and_then(|(k, id)| state.agents.live_pid_of(k, id));
    // Shared Agent hosts can report a session without a PID. A bound Rex owner still
    // identifies the tab, and the verified caller carries the Rex process context.
    let bound_rex = cfg!(target_os = "macos")
        && parent
            .and_then(|(k, id)| state.agents.active_record(k, id))
            .is_some_and(|r| r.owned_rex_block.is_some());
    let parent_terminal = if bound_rex {
        Some("rex".into())
    } else {
        parent_pid
            .and_then(detect::terminal_kind)
            .map(str::to_owned)
    };
    let trust_assessment = assess_spawn_trust(
        state,
        cfg,
        agent,
        &cwd,
        parent_terminal.as_deref(),
        permission,
    )
    .await?;

    let lang = Lang::resolve(&cfg.general.language);
    let untrusted_workspace = trust_assessment.needs_approval();
    let auto_grant_trust = trust_assessment.should_auto_grant();
    let should_grant_trust = if let (CollabPolicy::Ask, Some(from)) = (policy, from_kind) {
        let ctx = ApprovalContext {
            from_kind: from,
            from_session_id: parent_id.as_deref().unwrap_or_default(),
            from_title: caller.title(),
            to_kind: agent,
            cwd: &cwd,
            action: ApprovalAction::Spawn {
                trust: &trust_assessment,
                permission,
                inherited_yolo,
                label: label.as_deref(),
                title: title.as_deref(),
                model: choice.model.as_deref(),
                effort: choice.effort.as_deref(),
                detached,
                task: &display_task,
            },
        };
        let decision = authorize(state, lang, &ctx).await?;
        if !decision.allowed {
            audit.reason = decision.reason.clone();
            state
                .collab_audit
                .append(audit)
                .map_err(|e| e.to_string())?;
            return Ok(denied_error(decision.reason.as_deref()));
        }
        decision.grant_workspace_trust || auto_grant_trust
    } else if untrusted_workspace {
        match authorize_standalone_workspace_trust(
            state,
            lang,
            from_kind,
            parent_id.as_deref(),
            caller.title(),
            agent,
            &cwd,
            &trust_assessment,
        )
        .await?
        {
            StandaloneTrustAction::Cancel => {
                audit.reason = Some("workspaceTrustDeclined".into());
                state
                    .collab_audit
                    .append(audit)
                    .map_err(|e| e.to_string())?;
                return Ok(error("workspaceTrustDeclined"));
            }
            StandaloneTrustAction::TrustAndLaunch => true,
            StandaloneTrustAction::LaunchInTerminal => false,
        }
    } else {
        auto_grant_trust
    };

    let supervisor = parent.filter(|_| !detached);
    let request = SpawnPlacementRequest {
        parent_pid: parent_pid.or(bound_rex.then_some(caller_pid)),
        parent_terminal,
        mode: placement.unwrap_or(rules.rex_placement),
        keep_open,
        label: label.clone().or_else(|| title.clone()),
    };
    let task_sha256 = {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(task.trim().as_bytes()))
    };
    let entry = PendingSpawn {
        agent,
        permission,
        cwd: cwd.clone(),
        task_sha256,
        min_session_seq: 0,
        armed: false,
        parent_kind: from_kind,
        parent_session_id: parent_id.clone(),
        spawn_label: label.clone(),
        title: title.clone(),
        spawn_depth: depth,
        supervisor: supervisor.map(|(k, s)| (k, s.into())),
        placement_label: None,
        terminal: None,
        keep_open,
        process_ownership: None,
        rex: None,
        created_at: Instant::now(),
        waiting_trust: false,
        resolved_session: None,
    };
    let launch = super::task_launch::CollabSpawn {
        approve_workspace: false,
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
    let prepared = super::task_launch::prepare_collab_spawn(launch).await;
    let started = match prepared {
        Err(reason) => Err(reason),
        Ok(mut prepared) => {
            let reservation = match reserve_with_pressure(state, &audit.id, &entry, |candidate| {
                run_auto_close_for_session(state, candidate, CloseTrigger::PressureQuota)
            })
            .await
            {
                Ok(slot) => slot,
                Err(code) => return Ok(error(code)),
            };
            if let Some(record) = prepared.record.as_mut().filter(|_| should_grant_trust) {
                let cwd = entry.cwd.clone();
                let grant_state = Arc::clone(state);
                let cfg = cfg.clone();
                match tokio::task::spawn_blocking(move || {
                    grant_state.grant_workspace_trust(
                        agent,
                        std::path::Path::new(&cwd),
                        &cfg,
                        &trust_assessment,
                    )
                })
                .await
                .map_err(|e| e.to_string())?
                {
                    Ok(outcome) => record.approve_workspace = outcome.pass_pi_approve_flag,
                    Err(e) => {
                        drop(reservation);
                        let reason = format!("workspaceTrustFailed: {e}");
                        audit.outcome = "failed".into();
                        audit.reason = Some(reason.clone());
                        state
                            .collab_audit
                            .append(audit)
                            .map_err(|e| e.to_string())?;
                        return Ok(json!({"ok":false,"code":"spawnFailed","reason":reason}));
                    }
                }
            }
            #[cfg(target_os = "macos")]
            let window = prepare_window(state, caller.session(), &prepared).await;
            #[cfg(not(target_os = "macos"))]
            let window = None;
            tokio::spawn(place_and_bind(reservation, prepared, window))
                .await
                .map_err(|e| e.to_string())?
        }
    };
    let mut started = match started {
        Ok(started) => started,
        Err(reason) => {
            audit.outcome = "failed".into();
            state
                .collab_audit
                .append(audit)
                .map_err(|e| e.to_string())?;
            return Ok(
                json!({"ok":false,"code":if reason=="lineageConflict" {"lineageConflict"} else {"spawnFailed"},"reason":reason}),
            );
        }
    };
    if let Some(id) = &started.launch_id {
        started.session_id = wait_for_spawn(state, id).await;
    }
    let (status, waiting_trust) =
        finalize_spawn_status(state, agent, &mut started, lang, &entry.cwd).await;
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
    if let Some(sid) = started.session_id.as_deref() {
        let records = state.agents.records_snapshot();
        let peers_cache = PeerIdCache::from_records(&records);
        let live_title = state.agents.cached_session_title(agent, sid);
        let title_hint = live_title.as_deref().or(entry.title.as_deref());
        let (short, reference) = session_ref_from_peers(
            peers_cache.peers(agent),
            agent,
            sid,
            title_hint,
            entry.spawn_label.as_deref(),
        );
        result["shortId"] = json!(short);
        if let Some(reference) = reference {
            result["ref"] = json!(reference);
        }
    }
    if let Some((trust_reason, notice)) = waiting_trust {
        result["waitingTrust"] = json!(true);
        result["trustReason"] = json!(trust_reason);
        result["notice"] = json!(notice);
    }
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
    if !cfg.agent_collaboration.enabled() {
        let previous = std::mem::replace(
            &mut state.config.lock().unwrap().agent_collaboration,
            cfg.agent_collaboration.clone(),
        );
        reconcile_schedules(state, &previous, &cfg.agent_collaboration);
        promote_all_supervised_to_human(state);
        return Ok(error("agentCollaborationDisabled"));
    }
    let shared = state.clone();
    let CollabRequest { caller, action } = request;
    let mcp = caller.mcp_bound;
    let caller_pid = caller.pid;
    let Some(caller) = tokio::task::spawn_blocking(move || verify(&shared, &caller))
        .await
        .map_err(|e| e.to_string())?
    else {
        return Ok(error("unidentifiedCaller"));
    };
    match action {
        CollabAction::Dock => {
            #[cfg(target_os = "macos")]
            {
                let parent = caller.session();
                let pid = parent
                    .as_ref()
                    .and_then(|(kind, id)| state.agents.live_pid_of(*kind, id))
                    .unwrap_or(caller_pid);
                let window = match root_window(state, parent.as_ref(), pid).await {
                    Ok(window) => window,
                    Err(reason) => {
                        return Ok(json!({"ok":false, "code":"noRexWindow", "reason":reason}))
                    }
                };
                Ok(rex_dock_link::ensure_dock_for_window(state, window, None)
                    .await
                    .unwrap_or_else(
                        |reason| json!({"ok":false, "code":"rexDockFailed", "reason":reason}),
                    ))
            }
            #[cfg(not(target_os = "macos"))]
            Ok(error("unsupportedPlatform"))
        }
        CollabAction::Inbox { request_id, full } => {
            Ok(inbox(state, &caller, request_id.as_deref(), full, mcp))
        }
        CollabAction::Reply { .. } => Ok(reply(state, &caller, action)),
        CollabAction::History { session, limit } => {
            let resolved_session = match session.as_deref() {
                Some(raw) => match resolve_history_session(state, raw) {
                    Ok(sid) => Some(sid),
                    Err(err) => return Ok(err),
                },
                None => None,
            };
            let rows = state
                .collab_audit
                .query(resolved_session.as_deref(), limit.unwrap_or(30))
                .map_err(|e| e.to_string())?;
            Ok(json!({"ok":true,"entries":rows}))
        }
        CollabAction::Wait {
            target,
            any,
            timeout_secs,
        } => wait(state, &caller, target, any, timeout_secs.unwrap_or(60)).await,
        CollabAction::Spawn { .. } => spawn(state, &cfg, &caller, caller_pid, action).await,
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
                    limit.unwrap_or(if *all && *tree { 100 } else { 50 }),
                )),
                CollabAction::Read {
                    target,
                    limit,
                    max_chars,
                    full,
                } => match resolve_target(rows, target) {
                    Ok(r) => read(state, rows, r, *limit, *max_chars, *full).await,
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
                CollabAction::Close { target, force } => match resolve_target(rows, target) {
                    Ok(row) => {
                        let (kind, id) = key(row);
                        Ok(explicit_close(
                            state,
                            &caller,
                            kind,
                            id,
                            *force,
                            row["processGen"].as_u64(),
                        )
                        .await)
                    }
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

fn is_daemon_owned_native_id(native_request_id: Option<&str>) -> bool {
    super::notes::is_note(native_request_id)
        || crate::agents::failure::is_card_id(native_request_id)
        || super::todo_questions::is_card(native_request_id)
        || crate::onboarding::probe::parse_probe_id(native_request_id).is_some()
        || native_request_id.is_some_and(|id| {
            id.starts_with(crate::onboarding::probe::PREFIX)
                || id.starts_with("cursor-max:")
                || id.starts_with("dev-relay:")
        })
}

pub(super) fn task_supervisor(state: &ServerState, task: &TaskRequest) -> Option<Session> {
    if task.stop_confirmation
        || is_daemon_owned_native_id(task.native_request_id.as_deref())
        || (task.native_request_id.is_some() && !task.ask_user_question)
        || task.message.development.is_some()
        || !state.config.lock().unwrap().agent_collaboration.enabled()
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

pub(super) fn notify_update(state: &Arc<ServerState>) {
    notify(state);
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
    let child = task_session(&task);
    // Antigravity hooks omit tools. Read the transcript before taking the routing lock.
    let transcript = match &child {
        Some((AgentKind::Antigravity, sid))
            if !task.r#async
                && state
                    .agents
                    .supervisor_of(AgentKind::Antigravity, sid)
                    .is_some() =>
        {
            let path = state
                .agents
                .active_record(AgentKind::Antigravity, sid)
                .and_then(|r| r.transcript_path);
            crate::agents::activity::antigravity_session_progress(sid, path.as_deref())
        }
        _ => None,
    };
    let _routing = store.routing.lock().unwrap();
    let mut supervisor = if task.r#async {
        None
    } else {
        task_supervisor(state, &task)
    };
    let mut note = None;
    let mut saved_gen = None;
    if restoring {
        // A previously human-visible request stays human-visible, including after an override.
        let saved = recovery.as_ref().unwrap().load::<Value>("supervision")?;
        if let Some(saved) = saved {
            note = saved["note"].as_str().map(str::to_owned);
            saved_gen = saved["processGen"].as_u64().zip(saved["turnGen"].as_u64());
            if saved["human"] == true {
                supervisor = None;
            }
        } else {
            supervisor = None;
        }
    }
    if let Some(child) = child {
        if !task.r#async {
            revoke_approval(state, child.0, &child.1);
        }
        if let Some(sup) = &supervisor {
            let timeline = &state.activity_timeline;
            let progress = match transcript {
                Some(p) => AskProgress::Transcript {
                    earliest_step: p.earliest_step,
                    latest_step: p.latest_step,
                    latest_non_askhuman_tool_step: p.latest_non_askhuman_tool_step,
                },
                None if child.0 == AgentKind::Antigravity
                    && !timeline
                        .recent(child.0, &child.1, 20)
                        .iter()
                        .any(|e| e.kind == ActivityKind::Tool) =>
                {
                    AskProgress::Unavailable
                }
                None => AskProgress::Timeline,
            };
            if let Some(reason) = store.guard(&child, task.whats_next, timeline, progress) {
                note = Some(format!("[AskHuman · {}] {reason}", supervisor_label(sup)));
                supervisor = None;
            }
        } else if state.agents.supervisor_of(child.0, &child.1).is_some()
            && active_supervisor(state, &child).is_none()
        {
            state.agents.clear_supervisor(child.0, &child.1);
            let requests = state.registry.supervised_for_child(child.0, &child.1);
            store.forget(&child, requests.iter().map(|e| e.request_id.as_str()));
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
    let request_gen = if supervised {
        if restoring {
            saved_gen
        } else {
            let (kind, id) = child_of(&entry);
            state
                .agents
                .active_record(kind, &id)
                .map(|rec| (rec.process_gen, rec.turn_gen))
        }
    } else {
        None
    };
    if supervised || entry.escalation_note.lock().unwrap().is_some() {
        save_route(&entry, !supervised, request_gen);
    }
    if supervised {
        if let Some((process_gen, turn_gen)) = request_gen {
            store.record_request_gen(&entry.request_id, process_gen, turn_gen);
        }
        let weak = Arc::downgrade(state);
        let _ = entry.on_remove.set(Box::new(move |entry| {
            if let Some(state) = weak.upgrade() {
                finish_supervised(&state, entry);
            }
        }));
    }
    Ok((entry, rx, supervised))
}

fn save_route(entry: &RequestEntry, human: bool, request_gen: Option<(u64, u64)>) {
    if let Some(context) = &entry.request().recovery {
        let mut payload = json!({"human": human, "note": *entry.escalation_note.lock().unwrap()});
        if let Some((process_gen, turn_gen)) = request_gen {
            payload["processGen"] = json!(process_gen);
            payload["turnGen"] = json!(turn_gen);
        }
        if let Err(e) = context.save("supervision", &payload) {
            super::log(&format!("cannot checkpoint supervision route: {e}"));
        }
    }
}

pub(super) fn freeze_wakes(state: &ServerState) {
    state
        .collab_supervision
        .routing
        .lock()
        .unwrap()
        .wakes_frozen = true;
}

pub(super) fn unfreeze_wakes(state: &ServerState) {
    state
        .collab_supervision
        .routing
        .lock()
        .unwrap()
        .wakes_frozen = false;
}

pub(super) fn wakes_settled(state: &ServerState) -> bool {
    state
        .collab_supervision
        .routing
        .lock()
        .unwrap()
        .in_flight
        .is_empty()
}

pub(super) fn pending_pointers(state: &ServerState) -> HashSet<String> {
    let _routing = state.collab_supervision.routing.lock().unwrap();
    state
        .interject
        .queued_sessions()
        .into_iter()
        .filter(|sid| state.interject.has_tagged_notice(sid, INBOX_TAG))
        .collect()
}

pub(super) fn checkpoint_notices(state: &ServerState) -> Vec<SupervisorNoticesCheckpoint> {
    let store = &state.collab_supervision;
    let _routing = store.routing.lock().unwrap();
    let mut saved = store.checkpoint_notices();
    saved.retain(|entry| {
        state
            .agents
            .has_active_session(entry.kind, &entry.session_id)
    });
    saved
}

pub(super) fn restore_notices(state: &ServerState, saved: Vec<SupervisorNoticesCheckpoint>) {
    let store = &state.collab_supervision;
    let _routing = store.routing.lock().unwrap();
    store.restore_notices(saved, |kind, sid| {
        state.agents.has_active_session(kind, sid)
    });
}

pub(super) struct DeferredPointers<'a>(&'a std::sync::Mutex<Routing>, u64);

impl DeferredPointers<'_> {
    pub(super) fn start_gen(&self) -> u64 {
        self.1
    }
}

impl Drop for DeferredPointers<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap().defer_restore_pointers = false;
    }
}

pub(super) fn defer_restore_pointers(state: &ServerState) -> DeferredPointers<'_> {
    let lock = &state.collab_supervision.routing;
    let mut routing = lock.lock().unwrap();
    routing.defer_restore_pointers = true;
    let start_gen = routing.seq;
    DeferredPointers(lock, start_gen)
}

pub(super) fn finish_restore_handoff(
    state: &Arc<ServerState>,
    mut pending: HashSet<String>,
    start_gen: u64,
) {
    let mut routing = state.collab_supervision.routing.lock().unwrap();
    for sup in state.agents.listed_sessions() {
        if pending.remove(&sup.1) && !routing.consumed_since(&sup, start_gen) {
            deliver_pointer(state, &mut routing, &sup);
        }
    }
}

pub(super) fn announce_request(state: &Arc<ServerState>, entry: &RequestEntry, restore: bool) {
    let mut routing = state.collab_supervision.routing.lock().unwrap();
    let supervisor = entry.supervised_by.lock().unwrap().clone();
    let Some(sup) = supervisor else { return };
    if restore {
        if let Err(error) = entry.coordinator.restore_answer() {
            super::log(&format!("cannot resume supervised answer: {error}"));
        }
    }
    entry.coordinator.mark_surfaces_settled();
    if !entry.coordinator.is_finalizing() && !(restore && routing.defer_restore_pointers) {
        deliver_pointer(state, &mut routing, &sup);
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
    let mut routing = store.routing.lock().unwrap();
    let supervisor = entry.supervised_by.lock().unwrap().take();
    if let Some(sup) = supervisor {
        let reason = terminal_reason(entry);
        if reason == ClosedReason::CallerDisconnected && store.reason(&entry.request_id).is_none() {
            let child = child_of(entry);
            store.clear_child_notices(child.0, &child.1, None);
        }
        store.close(&entry.request_id, reason);
        reconcile_supervisor_pointer(state, &mut routing, &sup);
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
                    "whats_next (round {})",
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

fn remove_pointer(state: &ServerState, routing: &mut Routing, sup: &Session) {
    routing.consumed(sup);
    state.interject.remove_tagged_notice(&sup.1, INBOX_TAG);
}

fn reconcile_supervisor_pointer(state: &ServerState, routing: &mut Routing, sup: &Session) {
    let items = pointer_items(state, sup);
    if items.is_empty() {
        remove_pointer(state, routing, sup);
    } else {
        state
            .interject
            .update_tagged_notice(&sup.1, INBOX_TAG, &format_inbox_pointer(&items));
    }
}

fn queue_pointer(state: &ServerState, sup: &Session) -> Option<usize> {
    let items = pointer_items(state, sup);
    if items.is_empty() {
        return None;
    }
    let sender = Sender::SystemNotice {
        code: format!("tagged/{INBOX_TAG}"),
    };
    let request = MessageRequest::new(sup.0, &sup.1, sender, &format_inbox_pointer(&items), vec![]);
    matches!(
        Transport::hook(sup.0).send_hook(&request, &state.interject),
        Some(DeliveryOutcome::HookQueued { .. })
    )
    .then_some(items.len())
}

pub(super) fn restore_failed_delivery(
    state: &ServerState,
    kind: AgentKind,
    id: &str,
    mut delivery: crate::agents::interject::InterjectDelivery,
    receipts: Vec<String>,
) {
    let pointer = delivery.exclude_notice(INBOX_TAG);
    if delivery.exclude_notice(super::away_ops::RESUME_TAG) {
        state
            .away
            .restore_resume(crate::daemon::away::sid_key(id), now_ms());
    }
    state.interject.requeue_front(id, delivery, receipts);
    if pointer {
        let _routing = state.collab_supervision.routing.lock().unwrap();
        if state.agents.has_active_session(kind, id) {
            queue_pointer(state, &(kind, id.to_owned()));
        }
    }
}

pub(super) fn hook_consumed(
    state: &ServerState,
    kind: AgentKind,
    id: &str,
    mut delivery: crate::agents::interject::InterjectDelivery,
) {
    if !delivery.exclude_notice(INBOX_TAG) {
        return;
    }
    let mut routing = state.collab_supervision.routing.lock().unwrap();
    if !state.interject.has_tagged_notice(id, INBOX_TAG) {
        routing.consumed(&(kind, id.to_owned()));
    }
}

fn deliver_pointer(state: &Arc<ServerState>, routing: &mut Routing, sup: &Session) {
    let Some(items) = queue_pointer(state, sup) else {
        return;
    };
    routing.enqueued(sup);
    let eligibility = if routing.is_stop_held(sup) {
        Err("stopHeld")
    } else {
        wake_eligibility(state, sup)
    };
    match eligibility {
        Ok(_) => start_wake(state, routing, sup, "enqueue"),
        Err(reason) => super::log(&format!(
            "collab wake: trigger=enqueue sup={}:{} items={items} skipped={reason}",
            sup.0.as_str(),
            short_id(&sup.1)
        )),
    }
}

fn wake_eligibility(state: &ServerState, sup: &Session) -> Result<EffectiveState, &'static str> {
    if !state.agents.has_active_session(sup.0, &sup.1) {
        return Err("inactive");
    }
    // Only GUI snapshots add waitingRequestId. Use the same precedence as effective_state.
    if state.registry.waiting_for_session(&sup.1) {
        return Err("waitingHuman");
    }
    let blocker = if sup.0 == AgentKind::Antigravity {
        state.antigravity_trees.wake_parking_blocker(&sup.1)
    } else {
        Some("working")
    };
    match blocker {
        None => Ok(EffectiveState::Parked),
        Some(reason) if state.agents.session_working(sup.0, &sup.1) => Err(reason),
        Some(_) => Ok(EffectiveState::Idle),
    }
}

fn wake_state(state: &ServerState, sup: &Session) -> Option<EffectiveState> {
    wake_eligibility(state, sup).ok()
}

fn wake_if_idle(
    state: &Arc<ServerState>,
    routing: &mut Routing,
    sup: &Session,
    trigger: &'static str,
) {
    if !routing.is_stop_held(sup)
        && state.interject.has_tagged_notice(&sup.1, INBOX_TAG)
        && wake_state(state, sup).is_some()
    {
        start_wake(state, routing, sup, trigger);
    }
}

fn start_wake(
    state: &Arc<ServerState>,
    routing: &mut Routing,
    sup: &Session,
    trigger: &'static str,
) {
    if routing.wakes_frozen {
        return;
    }
    if let Some(retry) = routing.retries.get_mut(sup) {
        let now = Instant::now();
        if matches!(trigger, "retry" | "enqueue") && now < retry.next_at {
            return;
        }
        retry.waiting_control = false;
        retry.next_at = now;
    }
    if !routing.in_flight.insert(sup.clone()) {
        return;
    }
    let state = state.clone();
    let sup = sup.clone();
    tokio::spawn(async move {
        let result = deliver_idle_wake(&state, &sup).await;
        let mut routing = state.collab_supervision.routing.lock().unwrap();
        routing.in_flight.remove(&sup);
        let Some((wake, outcome)) = result else {
            if !state.interject.has_tagged_notice(&sup.1, INBOX_TAG) {
                routing.retries.remove(&sup);
            }
            return;
        };
        let retry =
            complete_wake_under_routing(&state, &mut routing, &sup, trigger, &wake, &outcome);
        drop(routing);
        let outcome = match outcome {
            DeliveryOutcome::Delivered { transport, .. } => format!("delivered({transport})"),
            DeliveryOutcome::NativeQueued { transport, .. } => format!("nativeQueued({transport})"),
            DeliveryOutcome::Unknown { transport, .. } => format!("unknown({transport})"),
            DeliveryOutcome::Rejected { reason } => format!("rejected({reason})"),
            DeliveryOutcome::HookQueued { .. } => "hookQueued".into(),
        };
        super::log(&format!(
            "collab wake: trigger={trigger} sup={}:{} state={:?} items={} outcome={outcome}{retry}",
            sup.0.as_str(),
            short_id(&sup.1),
            wake.expected,
            wake.items
        ));
        notify(&state);
    });
}

fn complete_wake_under_routing(
    state: &Arc<ServerState>,
    routing: &mut Routing,
    sup: &Session,
    trigger: &'static str,
    wake: &InboxWake,
    outcome: &DeliveryOutcome,
) -> String {
    let retry = finish_wake(state, routing, sup, wake.removed_gen, outcome);
    let immediate_state_retry = trigger != "stateChanged"
        && matches!(
            outcome,
            DeliveryOutcome::Rejected { reason } if reason == "stateChanged"
        )
        && !routing.is_stop_held(sup)
        && state.interject.has_tagged_notice(&sup.1, INBOX_TAG)
        && wake_state(state, sup).is_some_and(|live| live != wake.expected);
    if immediate_state_retry {
        start_wake(state, routing, sup, "stateChanged");
    }
    retry
}

fn finish_wake(
    state: &ServerState,
    routing: &mut Routing,
    sup: &Session,
    removed_gen: u64,
    outcome: &DeliveryOutcome,
) -> String {
    // Only a definite non-submission can put the tagged pointer back.
    if let DeliveryOutcome::Rejected { reason } = outcome {
        if reason != "terminalLeftover"
            && !routing.consumed_since(sup, removed_gen)
            && state.agents.has_active_session(sup.0, &sup.1)
            && queue_pointer(state, sup).is_some()
        {
            let waiting_control = reason == "controlStarting";
            let delay = routing.retry(sup, waiting_control);
            return if waiting_control {
                " retry=waitControl".into()
            } else {
                format!(" retryIn={}s", delay.as_secs())
            };
        }
    }
    routing.retries.remove(sup);
    String::new()
}

/// Wake an Antigravity supervisor that just parked on background tasks with a queued inbox notice.
pub(super) fn wake_if_parked(state: &Arc<ServerState>, id: &str, trigger: &'static str) {
    let mut routing = state.collab_supervision.routing.lock().unwrap();
    if state.interject.has_tagged_notice(id, INBOX_TAG) {
        let sup = (AgentKind::Antigravity, id.to_owned());
        if wake_state(state, &sup) == Some(EffectiveState::Parked) {
            start_wake(state, &mut routing, &sup, trigger);
        }
    }
}

pub(super) fn control_operation_finished(state: &Arc<ServerState>, kind: AgentKind, sid: &str) {
    let mut routing = state.collab_supervision.routing.lock().unwrap();
    let sup = (kind, sid.to_owned());
    if let Some(retry) = routing.retries.get_mut(&sup).filter(|r| r.waiting_control) {
        retry.waiting_control = false;
        retry.next_at = Instant::now();
        wake_if_idle(state, &mut routing, &sup, "controlFinished");
    }
}

pub(super) fn sweep_pending_wakes(state: &Arc<ServerState>) {
    let mut routing = state.collab_supervision.routing.lock().unwrap();
    for sup in state.agents.listed_sessions() {
        let trigger = if routing.retries.contains_key(&sup) {
            "retry"
        } else {
            "sweep"
        };
        wake_if_idle(state, &mut routing, &sup, trigger);
    }
}

struct InboxWake {
    expected: EffectiveState,
    items: usize,
    removed_gen: u64,
    request: MessageRequest,
}

fn take_wake(state: &ServerState, sup: &Session) -> Option<InboxWake> {
    let routing = state.collab_supervision.routing.lock().unwrap();
    if routing.wakes_frozen {
        return None;
    }
    let expected = wake_state(state, sup)?;
    if !state.interject.remove_tagged_notice(&sup.1, INBOX_TAG) {
        return None;
    }
    let items = pointer_items(state, sup);
    let first = items.first()?;
    let sender = Sender::Agent {
        from_kind: first.child.0,
        from_session_id: first.child.1.clone(),
        from_title: first.title.clone(),
    };
    let mut request =
        MessageRequest::new(sup.0, &sup.1, sender, &format_inbox_pointer(&items), vec![]);
    request.allow_hook = false;
    Some(InboxWake {
        expected,
        items: items.len(),
        removed_gen: routing.seq,
        request,
    })
}

async fn deliver_idle_wake(
    state: &Arc<ServerState>,
    sup: &Session,
) -> Option<(InboxWake, DeliveryOutcome)> {
    // Leave the pointer revocable while another send owns the gate.
    let gate = state.agent_controls.send_gate.lock().await;
    let wake = take_wake(state, sup)?;
    let outcome = agent_control::deliver_agent_message(
        state,
        &wake.request,
        wake.expected,
        agent_control::ExpectedTurn::default(),
        gate,
    )
    .await;
    Some((wake, outcome))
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

pub(super) fn child_note(state: &Arc<ServerState>, task: &TaskRequest, note_id: &str) -> bool {
    let mut routing = state.collab_supervision.routing.lock().unwrap();
    let Some(sup) = task_supervisor(state, task) else {
        return false;
    };
    let mut notice = make_notice(
        state,
        &task_session(task).unwrap(),
        NoticeKind::ChildNote,
        &task.message.text,
    );
    note_id.clone_into(&mut notice.id);
    state.collab_supervision.push_notice(&sup, notice);
    deliver_pointer(state, &mut routing, &sup);
    notify(state);
    true
}

pub(super) fn finish_answer(
    state: &Arc<ServerState>,
    entry: &RequestEntry,
    mut outcome: RenderOutcome,
) -> RenderOutcome {
    // Only a waiting agent can receive the inbox reminder through stdout.
    if outcome.exit_code != 0
        || !entry.coordinator.answered()
        || entry.request().r#async
        || entry.held
    {
        return outcome;
    }
    if let (Some(kind), Some(sid)) = (entry.agent_family(), &entry.agent_session_id) {
        let mut routing = state.collab_supervision.routing.lock().unwrap();
        let session = (kind, sid.clone());
        if entry.escalation_note.lock().unwrap().is_some()
            && entry.coordinator.winner_channel_id().as_deref() != Some("supervisor")
        {
            state.collab_supervision.reset_child(&session);
        }
        // Native question adapters do not forward `status` on normal answers, so avoid
        // attaching an unseen reminder or consuming the session's pending inbox pointer.
        if entry.ask_user_question {
            return outcome;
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
        }
        remove_pointer(state, &mut routing, &session);
    }
    outcome
}

fn has_working_children(state: &ServerState, sid: &str) -> bool {
    !state.agents.working_supervised_children_of(sid).is_empty()
}

/// An idle supervisor can still be coordinating work. Keep its real idle transport.
pub(super) fn coordinating(state: &ServerState, kind: AgentKind, sid: &str) -> bool {
    state
        .agents
        .active_children_supervised_by(sid)
        .iter()
        .any(|child| {
            child.supervisor_kind == Some(kind)
                && (child.state == AgentState::Working
                    || coordinating(state, child.kind, &child.session_id))
        })
        || (kind == AgentKind::Antigravity && state.antigravity_trees.has_running_descendants(sid))
        || !state.registry.supervised_requests_for(kind, sid).is_empty()
}

pub(super) fn defer_stop(state: &ServerState, task: &TaskRequest) -> bool {
    let Some(session) = task_session(task) else {
        return false;
    };
    let _routing = state.collab_supervision.routing.lock().unwrap();
    state.config.lock().unwrap().agent_collaboration.enabled()
        && (active_supervisor(state, &session).is_some()
            || has_working_children(state, &session.1)
            || !pointer_items(state, &session).is_empty())
}

pub(super) enum StopOutcome {
    Reply(String),
    Interject {
        kind: AgentKind,
        session_id: String,
        stdout: String,
        delivery: crate::agents::interject::InterjectDelivery,
        receipt_channels: Vec<String>,
    },
}

impl StopOutcome {
    pub(super) fn stdout(&self) -> &str {
        match self {
            Self::Reply(stdout) | Self::Interject { stdout, .. } => stdout,
        }
    }
}

pub(super) async fn stop_decision(state: &Arc<ServerState>, task: &TaskRequest) -> StopOutcome {
    stop_decision_with(state, task, &agent_control::LiveChats).await
}

struct StopHoldGuard {
    state: Arc<ServerState>,
    session: Session,
    started: Instant,
    released: bool,
    outcome: Option<&'static str>,
}

impl StopHoldGuard {
    fn release(&mut self, routing: &mut Routing, outcome: &'static str) {
        routing.end_stop_hold(&self.session);
        self.released = true;
        self.outcome = Some(outcome);
    }
}

impl Drop for StopHoldGuard {
    fn drop(&mut self) {
        if !self.released {
            self.state
                .collab_supervision
                .routing
                .lock()
                .unwrap()
                .end_stop_hold(&self.session);
        }
        super::log(&format!(
            "collab stop: released sup={}:{} outcome={} elapsed={}ms",
            self.session.0.as_str(),
            short_id(&self.session.1),
            self.outcome.unwrap_or("disconnected"),
            self.started.elapsed().as_millis()
        ));
    }
}

async fn stop_decision_with(
    state: &Arc<ServerState>,
    task: &TaskRequest,
    chats: &impl agent_control::NativeChat,
) -> StopOutcome {
    let session = task_session(task).unwrap();
    let cancel = || StopOutcome::Reply(json!({"action":"cancel"}).to_string());
    let immediate = |routing: &mut Routing| {
        if !state.config.lock().unwrap().agent_collaboration.enabled() {
            return Some(("disabled", cancel()));
        }
        let items = pointer_items(state, &session);
        if items.is_empty() {
            return None;
        }
        remove_pointer(state, routing, &session);
        Some((
            "answer",
            StopOutcome::Reply(
                json!({"action":"answer","answers":[{"user_input":format_inbox_pointer(&items)}]})
                    .to_string(),
            ),
        ))
    };
    let poll_interject = || {
        if !task.stop_interject {
            return None;
        }
        match state.interject.poll_for_stop(&session.1) {
            crate::agents::interject::PollOutcome::Message {
                delivery,
                receipt_channels,
            } => {
                let stdout = json!({
                    "action": "interject",
                    "interjections": delivery.interjections(),
                })
                .to_string();
                Some(StopOutcome::Interject {
                    kind: session.0,
                    session_id: session.1.clone(),
                    stdout,
                    delivery,
                    receipt_channels,
                })
            }
            crate::agents::interject::PollOutcome::None => None,
        }
    };
    let active = || state.agents.has_active_session(session.0, &session.1);
    let working_children = {
        let mut routing = state.collab_supervision.routing.lock().unwrap();
        if let Some((_, response)) = immediate(&mut routing) {
            return response;
        }
        let count = state
            .agents
            .working_supervised_children_of(&session.1)
            .len();
        if count == 0 || !active() {
            if active() {
                if let Some(interject) = poll_interject() {
                    return interject;
                }
            }
            return cancel();
        }
        count
    };

    // Native discovery must run outside routing. Recheck inbox and queued interjections
    // before releasing Stop so nothing queued after the initial drain is stranded at idle.
    let release = |mode: String| {
        let mut routing = state.collab_supervision.routing.lock().unwrap();
        if let Some((_, response)) = immediate(&mut routing) {
            return response;
        }
        if active() {
            if let Some(interject) = poll_interject() {
                return interject;
            }
        }
        drop(routing);
        super::log(&format!(
            "collab stop: released sup={}:{} children={working_children} mode={mode}",
            session.0.as_str(),
            short_id(&session.1),
        ));
        cancel()
    };
    let reason = match agent_control::can_wake_when_idle(state, session.0, &session.1, chats) {
        Ok(transport) => return release(format!("idleWake wake={}", transport.name())),
        // A synchronous Stop blocks both Antigravity's TUI and its LS transport.
        Err(reason) if session.0 == AgentKind::Antigravity => {
            return release(format!("nonBlocking reason={reason}"));
        }
        Err(reason) => reason,
    };

    let mut hold: Option<StopHoldGuard> = None;
    loop {
        let changed = state.collab_notify.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        {
            let mut routing = state.collab_supervision.routing.lock().unwrap();
            if let Some((outcome, response)) = immediate(&mut routing) {
                if let Some(guard) = &mut hold {
                    guard.release(&mut routing, outcome);
                }
                return response;
            }
            if active() {
                if let Some(interject) = poll_interject() {
                    if let Some(guard) = &mut hold {
                        guard.release(&mut routing, "interject");
                    }
                    return interject;
                }
            }
            if !has_working_children(state, &session.1) || !active() {
                if let Some(guard) = &mut hold {
                    guard.release(&mut routing, "cancel");
                }
                return cancel();
            }
            hold.get_or_insert_with(|| {
                routing.begin_stop_hold(&session);
                super::log(&format!(
                    "collab stop: holding sup={}:{} children={working_children} reason={reason}",
                    session.0.as_str(),
                    short_id(&session.1)
                ));
                StopHoldGuard {
                    state: state.clone(),
                    session: session.clone(),
                    started: Instant::now(),
                    released: false,
                    outcome: None,
                }
            });
        }
        changed.await;
    }
}

/// Called with the routing lock. The original submit handler keeps its waiter and result stream.
fn promote_entry_to_human(
    state: &Arc<ServerState>,
    routing: &mut Routing,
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
    save_route(entry, true, None);
    entry
        .coordinator
        .promote_supervisor(Arc::new(super::GuiHelperPopupChannel::new(
            entry.request_id.clone(),
            entry.gui.clone(),
        )));
    drop(owner);
    state.collab_supervision.close(&entry.request_id, reason);
    reconcile_supervisor_pointer(state, routing, &sup);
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
    let mut routing = store.routing.lock().unwrap();
    store.clear_notices();
    store.clear_seen_confirms();
    for entry in state.registry.in_flight_entries() {
        promote_entry_to_human(
            state,
            &mut routing,
            &entry,
            ClosedReason::Detached,
            "Agent collaboration disabled. Please answer this request.",
        );
    }
    for sid in state.interject.queued_sessions() {
        state.interject.remove_tagged_notice(&sid, INBOX_TAG);
    }
    routing.clear_pointers();
    notify(state);
}

pub(super) fn gui_promote_supervised_request(state: &Arc<ServerState>, request_id: &str) -> Value {
    let mut routing = state.collab_supervision.routing.lock().unwrap();
    if let Some(entry) = state.registry.ask(request_id) {
        if promote_entry_to_human(
            state,
            &mut routing,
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
        LifecycleEvent::Activity if kind == AgentKind::Antigravity => {
            wake_if_parked(state, id, "activity")
        }
        LifecycleEvent::TurnEnd => {
            on_turn_end_auto_close_check(state, kind, id);
            return turn_ended(state, kind, id, failed);
        }
        LifecycleEvent::SessionEnd => {
            session_ended(state, kind, id, EndReason::Exit { abnormal: failed })
        }
        _ => {}
    }
    false
}

fn turn_ended(state: &Arc<ServerState>, kind: AgentKind, id: &str, failed: bool) -> bool {
    let outcome = {
        let mut routing = state.collab_supervision.routing.lock().unwrap();
        turn_ended_under_routing(state, &mut routing, kind, id, failed)
    };
    if outcome.notified {
        notify(state);
    }
    outcome.reported
}

pub(super) fn turn_ended_under_routing(
    state: &Arc<ServerState>,
    routing: &mut Routing,
    kind: AgentKind,
    id: &str,
    failed: bool,
) -> TurnEndOutcome {
    let child = (kind, id.to_owned());
    wake_if_idle(state, routing, &child, "turnEnd");
    let Some(sup) = active_supervisor(state, &child) else {
        return TurnEndOutcome::default();
    };
    if !state.config.lock().unwrap().agent_collaboration.enabled() {
        return TurnEndOutcome::default();
    }
    let mut notified = false;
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
        deliver_pointer(state, routing, &sup);
        notified = true;
    }
    TurnEndOutcome {
        reported: true,
        notified,
    }
}

pub(super) fn revoke_approval(state: &ServerState, kind: AgentKind, id: &str) {
    state.close_coord.invalidate_probe(kind, id);
    if state.agents.clear_approved_end(kind, id) {
        state.agents.persist();
    }
}

fn arm_auto_close(state: &ServerState, kind: AgentKind, id: &str) -> bool {
    let cfg = state.config.lock().unwrap();
    let rules = &cfg.agent_collaboration;
    let Some(completed) = state
        .agents
        .active_record(kind, id)
        .and_then(|r| r.approved_end?.completed_at)
    else {
        return false;
    };
    state.agents.arm_due_at_if_eligible(
        kind,
        id,
        rules.enabled(),
        rules.auto_close_grace_secs,
        completed,
    )
}

pub(super) fn on_turn_end_auto_close_check(state: &ServerState, kind: AgentKind, id: &str) {
    if arm_auto_close(state, kind, id) {
        state.agents.persist();
    }
}

pub(super) fn reconcile_schedules(
    state: &ServerState,
    previous: &AgentCollaborationConfig,
    new: &AgentCollaborationConfig,
) {
    if (previous.enabled(), previous.auto_close_grace_secs)
        == (new.enabled(), new.auto_close_grace_secs)
    {
        return;
    }
    let changed = {
        let _routing = state.collab_supervision.routing.lock().unwrap();
        state.close_coord.invalidate_all_probes();
        state.agents.reconcile_auto_close_schedules(
            new.enabled(),
            new.auto_close_grace_secs,
            !previous.enabled() || previous.auto_close_grace_secs == 0,
            now_secs(),
        )
    };
    if changed {
        state.agents.persist();
    }
}

fn close_blocked(state: &ServerState) -> bool {
    state.draining.load(Ordering::SeqCst)
        || state.closing.load(Ordering::SeqCst)
        || state.recovery.as_ref().is_some_and(|r| r.is_restoring())
}

struct CloseEligibility {
    record: AgentRecord,
    busy: bool,
}

impl CloseEligibility {
    fn confirmation(&self) -> Option<&'static str> {
        if !self.record.spawned_by_collab || self.record.process_ownership.is_none() {
            Some("humanOwned")
        } else if self.busy {
            Some("working")
        } else {
            None
        }
    }
}

// Snapshotting the console is allowed while routing is held by the publisher.
fn close_eligibility_snapshot(
    state: &ServerState,
    pending: &PendingSpawns,
    kind: AgentKind,
    id: &str,
    expected: Option<u64>,
) -> Result<CloseEligibility, &'static str> {
    use crate::agents::antigravity_hook::{surface, Surface};
    let record = state.agents.active_record(kind, id).ok_or_else(|| {
        if state.agents.knows_session(kind, id) {
            "alreadyEnded"
        } else {
            "sessionNotFound"
        }
    })?;
    if expected.is_some_and(|generation| generation != record.process_gen) {
        return Err("sessionChanged");
    }
    let owner = state
        .agents
        .terminal_owner(kind, id, None)
        .ok_or("closeUnsupported")?;
    if owner.pid != record.pid || owner.state == AgentState::Ended {
        return Err("sessionChanged");
    }
    if kind == AgentKind::Dsh
        || owner.shares_process
        || (kind == AgentKind::Antigravity
            && owner.pid.is_some_and(|pid| {
                crate::agents::antigravity_presence::inspect(pid, id).is_conflict()
            }))
    {
        return Err("sharedHostProtected");
    }
    let wrapper = record
        .process_ownership
        .as_ref()
        .is_some_and(|o| o.has_wrapper && o.ctrl_socket_path.is_some());
    if !cfg!(unix)
        || (record.pid.is_none() && !wrapper)
        || record.terminal.as_deref() == Some("codex-app")
        || record.placement_label.as_deref() == Some("Desktop / Host")
        || (kind == AgentKind::Antigravity
            && matches!(
                surface(record.transcript_path.as_deref()),
                Surface::App | Surface::Acp | Surface::Ide
            ))
    {
        return Err("closeUnsupported");
    }
    let busy = record.state != AgentState::Idle
        || state.agent_controls.pending(kind, id)
        || state.interject.pending_count(id) > 0
        || state.registry.waiting_for_session(id)
        || pending.count(id) > 0
        || state.agents.active_children_count(id) > 0
        || !state.agents.supervised_children_of(id).is_empty()
        || (kind == AgentKind::Antigravity
            && (state.antigravity_trees.parked_on_tasks(id)
                || state.antigravity_trees.has_running_descendants(id)));
    Ok(CloseEligibility { record, busy })
}

pub(super) fn gui_close_capability(state: &ServerState, kind: AgentKind, id: &str) -> Value {
    let eligibility = {
        let pending = state.pending_spawns.lock().unwrap();
        close_eligibility_snapshot(state, &pending, kind, id, None).ok()
    };
    let reason = eligibility
        .as_ref()
        .and_then(CloseEligibility::confirmation);
    let mut result = json!({
        "supported":eligibility.is_some(),
        "closing":state.close_coord.is_closing(kind,id),
        "needsConfirmation":reason.is_some(),
        "closesPane":eligibility.as_ref().is_some_and(|e| e.record.owned_rex_block.is_some()),
        "processGen":eligibility.map(|e| e.record.process_gen).or_else(|| state.agents.process_gen_of(kind,id)),
    });
    if let Some(reason) = reason {
        result["confirmReason"] = json!(reason);
    }
    result
}

fn authorize_close(
    caller: &VerifiedCaller,
    target: &CloseEligibility,
    force: bool,
) -> Result<CloseTrigger, Value> {
    let record = &target.record;
    if let Some((kind, id)) = caller.session() {
        if record.supervisor_kind != Some(kind)
            || record.supervisor_session_id.as_ref() != Some(&id)
        {
            return Err(error("notSupervisor"));
        }
        if !record.spawned_by_collab || record.process_ownership.is_none() {
            return Err(error("notSpawnedByCollab"));
        }
        if target.busy && !force {
            return Err(error("sessionBusy"));
        }
        Ok(CloseTrigger::ExplicitAgent)
    } else {
        if let Some(reason) = target.confirmation().filter(|_| !force) {
            return Err(
                json!({"ok":false,"code":"confirmationRequired","confirmReason":reason,
                "processGen":record.process_gen}),
            );
        }
        Ok(CloseTrigger::ExplicitHuman)
    }
}

pub(super) async fn gui_close_session(
    state: &Arc<ServerState>,
    kind: AgentKind,
    id: &str,
    force: bool,
    expected: Option<u64>,
) -> Value {
    explicit_close(
        state,
        &VerifiedCaller::HumanScript,
        kind,
        id,
        force,
        expected,
    )
    .await
}

async fn explicit_close(
    state: &Arc<ServerState>,
    caller: &VerifiedCaller,
    kind: AgentKind,
    id: &str,
    force: bool,
    expected: Option<u64>,
) -> Value {
    let child = (kind, id.to_owned());
    let audit = audit_entry(
        state,
        caller,
        &child,
        "close",
        if force { "close --force" } else { "close" },
    );
    let reserve = async {
        // Bind the request before a force wait. A resumed session must be confirmed afresh.
        let expected = expected.or_else(|| state.agents.process_gen_of(kind, id));
        if force
            && !state
                .close_coord
                .wait_deliveries_drained(kind, id, Duration::from_secs(2))
                .await
        {
            return Err(error("deliveryInProgress"));
        }
        let _admission = match &state.recovery {
            Some(runtime) => Some(runtime.admit().await),
            None => None,
        };
        let _gate = state.agent_controls.send_gate.lock().await;
        let _routing = state.collab_supervision.routing.lock().unwrap();
        let pending = state.pending_spawns.lock().unwrap();
        if close_blocked(state) {
            return Err(error("daemonDraining"));
        }
        if state.close_coord.is_dispatched(kind, id) {
            return Err(error("alreadyClosing"));
        }
        let target =
            close_eligibility_snapshot(state, &pending, kind, id, expected).map_err(error)?;
        let trigger = authorize_close(caller, &target, force)?;
        let record = target.record;
        let guard = state
            .close_coord
            .reserve_direct_dispatch(child.clone(), record.process_gen, trigger)
            .map_err(error)?;
        Ok((record, trigger, guard))
    }
    .await;
    match reserve {
        Err(result) => {
            let result = audit_close(state, audit, result);
            notify(state);
            result
        }
        Ok((record, trigger, guard)) => {
            dispatch_close(state, record, trigger, force, guard, audit).await
        }
    }
}

fn launch_id(record: &AgentRecord) -> Option<String> {
    record
        .process_ownership
        .as_ref()
        .map(|o| o.launch_id.clone())
}

fn audit_close(state: &Arc<ServerState>, mut audit: PeerAuditEntry, mut result: Value) -> Value {
    let code = result["code"].as_str();
    let outcome = if result["partial"] == true {
        "partial"
    } else if result["ok"] == true {
        "closed"
    } else if matches!(
        code,
        Some(
            "notSupervisor"
                | "notSpawnedByCollab"
                | "sharedHostProtected"
                | "confirmationRequired"
                | "sessionBusy"
                | "closeUnsupported"
        )
    ) {
        "denied"
    } else {
        "error"
    };
    audit.at = now_ms();
    audit.outcome = outcome.into();
    audit.reason = result["reason"].as_str().or(code).map(str::to_owned);
    audit.transport = result["stage"].as_str().map(str::to_owned);
    let status = if outcome == "closed" {
        ActivityStatus::Ok
    } else {
        ActivityStatus::Error
    };
    let brief = audit.reason.as_deref().unwrap_or(outcome);
    if let (Some(k), Some(id)) = (audit.from_kind, &audit.from_session_id) {
        state.activity_timeline.collaboration_action(
            (k, id),
            "close",
            format!("{}:{}", audit.to_kind.as_str(), audit.to_session_id),
            brief,
            status,
            audit.at,
        );
    }
    state.activity_timeline.collaboration_action(
        (audit.to_kind, &audit.to_session_id),
        "close",
        audit.from_label.clone(),
        brief,
        status,
        audit.at,
    );
    if let Err(e) = state.collab_audit.append(audit) {
        result["auditError"] = json!(e.to_string());
    }
    result
}

fn close_result(outcome: &CloseOutcome, pane_expected: bool) -> Value {
    let stage = match outcome.stage_used {
        CloseStage::WrapperSocket => "wrapperSocket",
        CloseStage::DirectSignal => "directSignal",
        CloseStage::RexBlockClose => "rexBlockClose",
        CloseStage::AlreadyExited => "alreadyExited",
        CloseStage::Unsupported => "unsupported",
    };
    let partial = outcome.indeterminate
        || (outcome.process_closed && pane_expected && !outcome.pane_closed)
        || (!outcome.process_closed && (outcome.accepted || outcome.pane_closed));
    let mut result = json!({"ok":outcome.process_closed,"action":"close","processClosed":outcome.process_closed,
        "paneClosed":outcome.pane_closed, "stage":stage,"partial":partial});
    if !outcome.process_closed {
        result["code"] = json!(if outcome.indeterminate {
            "closeIndeterminate"
        } else {
            "closeFailed"
        });
    }
    if let Some(reason) = &outcome.detail {
        result["reason"] = json!(reason);
    }
    result
}

// The worker owns dispatch, convergence and the audit. Dropping its waiter only detaches the task.
async fn dispatch_close(
    state: &Arc<ServerState>,
    record: AgentRecord,
    trigger: CloseTrigger,
    force: bool,
    guard: DispatchedGuard,
    audit: PeerAuditEntry,
) -> Value {
    let state = state.clone();
    tokio::spawn(async move {
        let kind = record.kind;
        let id = record.session_id.clone();
        let launch = launch_id(&record);
        let pane_expected = record.owned_rex_block.is_some();
        let plan = ClosePlan {
            kind,
            pid: record.pid,
            keep_open: record.keep_open,
            force,
            human_authorized_pane_close: trigger == CloseTrigger::ExplicitHuman,
            control_token: launch.as_deref().and_then(launch_ctrl::load_token),
            process_ownership: record.process_ownership,
            owned_rex_block: record.owned_rex_block,
            grace_ms: 2000,
        };
        notify(&state);
        let coord = state.close_coord.clone();
        let target = id.clone();
        let op_id = guard.op_id();
        let mut outcome = terminal_close::execute_close(plan, move || {
            coord.mark_wrapper_accepted(kind, &target, op_id);
        })
        .await;
        // Losing the final receipt does not undo an observed exit. It also does not prove acceptance.
        if outcome.indeterminate
            && (record.pid.is_some_and(|pid| !detect::pid_alive(pid))
                || !state.agents.has_active_session(kind, &id))
        {
            outcome.process_closed = true;
        }
        if outcome.process_closed {
            if let Some(launch) = launch {
                launch_ctrl::remove_token(&launch);
            }
        }
        let current = converge_ended_session(
            &state,
            kind,
            &id,
            record.process_gen,
            trigger,
            force,
            &outcome,
        );
        let result = if current {
            close_result(&outcome, pane_expected)
        } else {
            error("sessionChanged")
        };
        let result = audit_close(&state, audit, result);
        drop(guard);
        notify(&state);
        result
    })
    .await
    .unwrap_or_else(|_| error("closeFailed"))
}

fn converge_ended_session(
    state: &Arc<ServerState>,
    kind: AgentKind,
    id: &str,
    expected_process_gen: u64,
    trigger: CloseTrigger,
    force: bool,
    outcome: &CloseOutcome,
) -> bool {
    let (cleanup, launch) = {
        let mut routing = state.collab_supervision.routing.lock().unwrap();
        let active = state.agents.active_record(kind, id);
        if active
            .as_ref()
            .is_some_and(|r| r.process_gen != expected_process_gen)
        {
            return false;
        }
        if !outcome.process_closed {
            return true;
        }
        if force {
            for entry in state.registry.in_flight_for_session(kind, id) {
                cancel_child_request(state, &entry);
            }
            for entry in state.registry.in_flight_confirm_entries() {
                if entry.agent_session_id == id && AgentKind::parse(&entry.agent_kind) == Some(kind)
                {
                    // A fallback also wakes the confirmation worker, even for an internal
                    // collaboration confirmation with no caller socket to signal EOF.
                    entry
                        .coordinator
                        .fallback(crate::models::ConfirmFallbackReason::Expired);
                    entry.cancel.notify_waiters();
                }
            }
        }
        let Some(active) = active else {
            return true;
        };
        // Dispatched workers own their token even when a hook wins the exit race.
        let launch = launch_id(&active).filter(|_| !state.close_coord.is_dispatched(kind, id));
        state.agents.apply_event(
            kind,
            crate::agents::LifecycleEvent::SessionEnd,
            id,
            None,
            None,
            now_secs(),
        );
        let end = if outcome.accepted {
            EndDisposition::Closed(trigger)
        } else {
            EndDisposition::Exited { unexpected: true }
        };
        let cleanup = end_under_routing(state, &mut routing, kind, id, end);
        (cleanup, launch)
    };
    if let Some(launch) = launch {
        launch_ctrl::remove_token(&launch);
    }
    #[cfg(target_os = "macos")]
    rex_dock_link::child_ended(state, kind, id);
    finish_cleanup(state, cleanup);
    true
}

fn approved_completion(record: &AgentRecord) -> bool {
    record.state == AgentState::Idle
        && record.approved_end.as_ref().is_some_and(|a| {
            a.turn_gen == record.turn_gen
                && a.completed_at.is_some()
                && record.last_turn_result.as_ref().is_some_and(|r| {
                    r.outcome == TurnOutcome::Completed
                        && a.completed_result_id.as_ref() == Some(&r.id)
                })
        })
}

fn auto_candidate(record: &AgentRecord, cfg: &AgentCollaborationConfig) -> bool {
    AgentRegistry::static_auto_close_eligible(record, cfg.enabled(), cfg.auto_close_grace_secs)
        && approved_completion(record)
}

fn eligible_now(
    state: &ServerState,
    pending: &PendingSpawns,
    candidate: &AgentRecord,
    trigger: CloseTrigger,
) -> Option<AgentRecord> {
    if close_blocked(state) {
        return None;
    }
    let target = close_eligibility_snapshot(
        state,
        pending,
        candidate.kind,
        &candidate.session_id,
        Some(candidate.process_gen),
    )
    .ok()?;
    let r = target.record;
    let cfg = state.config.lock().unwrap();
    if matches!(
        trigger,
        CloseTrigger::PressureQuota | CloseTrigger::PressureLayout
    ) {
        let parent = r.supervisor_session_id.as_deref()?;
        if !state.agents.has_active_session(r.supervisor_kind?, parent)
            || (trigger == CloseTrigger::PressureQuota
                && state.agents.active_children_count(parent) + pending.count(parent)
                    < cfg.agent_collaboration.max_children_per_parent as usize)
        {
            return None;
        }
    }
    if target.busy
        || !auto_candidate(&r, &cfg.agent_collaboration)
        || r.supervisor_session_id != candidate.supervisor_session_id
        || r.supervisor_kind != candidate.supervisor_kind
        || r.turn_gen != candidate.turn_gen
        || r.pid != candidate.pid
        || r.owned_rex_block != candidate.owned_rex_block
        || r.process_ownership != candidate.process_ownership
        || (trigger == CloseTrigger::AutoGrace
            && !r
                .approved_end
                .as_ref()?
                .due_at
                .is_some_and(|t| t <= now_secs()))
    {
        return None;
    }
    Some(r)
}

pub(super) fn sweep_due_auto_closes(state: &Arc<ServerState>) {
    if close_blocked(state) {
        return;
    }
    let due = {
        let cfg = state.config.lock().unwrap();
        let rules = &cfg.agent_collaboration;
        state.agents.due_auto_close_candidates(
            rules.enabled(),
            rules.auto_close_grace_secs,
            now_secs(),
        )
    };
    for candidate in due {
        let state = state.clone();
        tokio::spawn(async move {
            run_auto_close_for_session(&state, candidate, CloseTrigger::AutoGrace).await;
        });
    }
}

async fn begin_auto_probe(
    state: &ServerState,
    candidate: &AgentRecord,
    trigger: CloseTrigger,
) -> Option<ProbeGuard> {
    let _gate = state.agent_controls.send_gate.lock().await;
    let _routing = state.collab_supervision.routing.lock().unwrap();
    let pending = state.pending_spawns.lock().unwrap();
    let r = eligible_now(state, &pending, candidate, trigger)?;
    state
        .close_coord
        .begin_probe((r.kind, r.session_id), r.process_gen, trigger)
}

async fn run_auto_close_for_session(
    state: &Arc<ServerState>,
    candidate: AgentRecord,
    trigger: CloseTrigger,
) -> bool {
    let Some(probe) = begin_auto_probe(state, &candidate, trigger).await else {
        return false;
    };
    let verdict = terminal_close::inspect_rex_block_for_auto_close(
        candidate.owned_rex_block.as_ref().unwrap(),
        candidate.kind,
        candidate.pid,
    )
    .await;
    finish_auto_probe(state, candidate, trigger, probe, verdict).await
}

async fn finish_auto_probe(
    state: &Arc<ServerState>,
    candidate: AgentRecord,
    trigger: CloseTrigger,
    probe: ProbeGuard,
    verdict: ProbeVerdict,
) -> bool {
    let kind = candidate.kind;
    let id = &candidate.session_id;
    let (dispatch, changed, deferred_log) = {
        let _admission = match &state.recovery {
            Some(runtime) => Some(runtime.admit().await),
            None => None,
        };
        let _gate = state.agent_controls.send_gate.lock().await;
        let _routing = state.collab_supervision.routing.lock().unwrap();
        let pending = state.pending_spawns.lock().unwrap();
        let Some(r) = eligible_now(state, &pending, &candidate, trigger) else {
            return false;
        };
        if !probe.is_valid() {
            return false;
        }
        match verdict {
            ProbeVerdict::Ready => {
                let Ok(guard) = state
                    .close_coord
                    .promote_to_dispatched(probe, r.process_gen)
                else {
                    return false;
                };
                state
                    .agents
                    .set_auto_close_due_at(kind, id, r.process_gen, None);
                (Some((r, guard)), true, None)
            }
            ProbeVerdict::AlreadyGone | ProbeVerdict::Defer(_) => {
                let (deadline, defer_log) = match verdict {
                    ProbeVerdict::Defer(reason) => {
                        let logged = state
                            .close_coord
                            .note_probe_defer((kind, id.clone()), reason)
                            .then_some(reason);
                        (
                            Some(
                                now_secs()
                                    + state
                                        .config
                                        .lock()
                                        .unwrap()
                                        .agent_collaboration
                                        .auto_close_grace_secs
                                        .min(60),
                            ),
                            logged,
                        )
                    }
                    _ => {
                        state.close_coord.clear_probe_defer(kind, id);
                        (None, None)
                    }
                };
                let changed = state
                    .agents
                    .set_auto_close_due_at(kind, id, r.process_gen, deadline);
                (None, changed, defer_log)
            }
        }
    };
    if let Some(reason) = deferred_log {
        super::log(&format!(
            "collab auto-close: deferred {}:{} trigger={trigger:?} reason={reason}",
            kind.as_str(),
            short_id(id)
        ));
    }
    if changed {
        state.agents.persist();
    }
    if let Some((record, guard)) = dispatch {
        let mut audit = audit_entry(
            state,
            &VerifiedCaller::HumanScript,
            &(kind, id.clone()),
            "close",
            &format!("{trigger:?}"),
        );
        audit.from_label = "daemon".into();
        audit.from_kind = record.supervisor_kind;
        audit
            .from_session_id
            .clone_from(&record.supervisor_session_id);
        return dispatch_close(state, record, trigger, false, guard, audit).await["processClosed"]
            == true;
    }
    if verdict == ProbeVerdict::AlreadyGone
        && candidate.pid.is_some_and(|pid| !detect::pid_alive(pid))
    {
        let outcome = CloseOutcome {
            accepted: false,
            indeterminate: false,
            process_closed: true,
            pane_closed: true,
            stage_used: CloseStage::AlreadyExited,
            detail: None,
        };
        return converge_ended_session(
            state,
            kind,
            id,
            candidate.process_gen,
            trigger,
            false,
            &outcome,
        );
    }
    false
}

fn cancel_child_request(state: &ServerState, entry: &RequestEntry) {
    state
        .collab_supervision
        .close(&entry.request_id, ClosedReason::ChildExited);
    entry
        .coordinator
        .cancel_request("Child exited".into(), "childExited");
}

enum EndDisposition {
    Inactive { resumable: bool },
    Exited { unexpected: bool },
    Closed(CloseTrigger),
}

pub(super) fn session_ended(
    state: &Arc<ServerState>,
    kind: AgentKind,
    id: &str,
    reason: EndReason,
) {
    // Native availability can read the Desktop database. Probe outside the routing lock.
    let can_resume = reason == EndReason::InactivityTtl
        && state.agents.supervisor_of(kind, id).is_some()
        && state
            .agents
            .message_record(Some(kind), id)
            .is_some_and(|r| {
                r["state"] == "ended" && agent_control::can_continue_failure(state, &r)
            });
    let (cleanup, launch) = {
        let mut routing = state.collab_supervision.routing.lock().unwrap();
        // The registry already ended this process. An active record belongs to a revival.
        if state.agents.active_record(kind, id).is_some() {
            return;
        }
        let launch = state.agents.ended_wrapper_launch_id(kind, id);
        let probing = state.close_coord.invalidate_probe(kind, id);
        let dispatch = state.close_coord.dispatched_snapshot(kind, id);
        let intentional =
            dispatch.and_then(|(_, _, trigger, accepted)| accepted.then_some(trigger));
        let end = match (intentional, reason) {
            (Some(trigger), _) => EndDisposition::Closed(trigger),
            (None, EndReason::InactivityTtl) => EndDisposition::Inactive {
                resumable: can_resume && active_supervisor(state, &(kind, id.to_owned())).is_some(),
            },
            (None, EndReason::Exit { abnormal }) => EndDisposition::Exited {
                unexpected: probing
                    || dispatch.is_some()
                    || (abnormal && !state.agents.is_approved_end(kind, id)),
            },
        };
        (
            end_under_routing(state, &mut routing, kind, id, end),
            launch,
        )
    };
    if let Some(launch) = launch {
        launch_ctrl::remove_token(&launch);
    }
    #[cfg(target_os = "macos")]
    rex_dock_link::child_ended(state, kind, id);
    finish_cleanup(state, cleanup);
}

fn end_under_routing(
    state: &Arc<ServerState>,
    routing: &mut Routing,
    kind: AgentKind,
    id: &str,
    end: EndDisposition,
) -> Vec<AgentRecord> {
    state.agents.clear_pid_cache(id);
    if kind == AgentKind::Antigravity {
        state.antigravity_trees.retire(id);
    }
    if state.interject.remove_session(id) {
        state.interject.persist();
    }
    super::session_ended(state, id);
    super::release_todo_claims(kind, id);
    let store = &state.collab_supervision;
    let child = (kind, id.to_owned());
    let approved = state.agents.is_approved_end(kind, id);
    let supervisor = if matches!(end, EndDisposition::Inactive { resumable: true }) {
        None
    } else {
        state.agents.clear_supervisor(kind, id)
    };
    let mut entries = state.registry.in_flight_for_session(kind, id);
    store.forget(&child, entries.iter().map(|e| e.request_id.as_str()));
    if supervisor.is_none() {
        // Detached children can still have promoted questions. Leave independent sessions alone.
        entries.retain(|entry| {
            entry.supervised_by.lock().unwrap().is_some()
                || entry.escalation_note.lock().unwrap().is_some()
        });
    }
    for entry in &entries {
        cancel_child_request(state, entry);
    }
    if let Some(sup) = &supervisor {
        let result = state.agents.last_turn_result(kind, id);
        let failed = result.as_ref().is_some_and(|r| r.outcome.needs_attention());
        let crashed = matches!(end, EndDisposition::Exited { unexpected }
            if failed || unexpected || (!approved && !entries.is_empty()))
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
        if matches!(
            end,
            EndDisposition::Closed(
                CloseTrigger::AutoGrace
                    | CloseTrigger::PressureQuota
                    | CloseTrigger::PressureLayout
                    | CloseTrigger::ParentExit
            )
        ) {
            store.clear_child_notices_preserving_turn_end(kind, id);
        } else {
            store.clear_child_notices(kind, id, error);
        }
        if crashed {
            deliver_pointer(state, routing, sup);
        } else {
            reconcile_supervisor_pointer(state, routing, sup);
        }
    }
    routing.forget(&child);
    cleanup_children(state, routing, id)
}

fn promote_detached(state: &Arc<ServerState>, routing: &mut Routing, child: &Session) {
    state.close_coord.invalidate_probe(child.0, &child.1);
    let entries = state.registry.supervised_for_child(child.0, &child.1);
    for entry in &entries {
        promote_entry_to_human(
            state,
            routing,
            entry,
            ClosedReason::Detached,
            "Supervisor exited. Please answer this request.",
        );
    }
    state
        .collab_supervision
        .forget(child, entries.iter().map(|e| e.request_id.as_str()));
}

fn cleanup_children(state: &Arc<ServerState>, routing: &mut Routing, id: &str) -> Vec<AgentRecord> {
    let candidates: Vec<_> = {
        let cfg = state.config.lock().unwrap();
        state
            .agents
            .active_children_supervised_by(id)
            .into_iter()
            .filter(|r| auto_candidate(r, &cfg.agent_collaboration))
            .collect()
    };
    let keep: Vec<_> = candidates
        .iter()
        .map(|r| (r.kind, r.session_id.clone()))
        .collect();
    for child in state.agents.detach_children_except(id, &keep) {
        promote_detached(state, routing, &child);
    }
    state.collab_supervision.clear_supervisor_notices(id);
    state.collab_supervision.clear_supervisor_seen_confirms(id);
    state.interject.remove_tagged_notice(id, INBOX_TAG);
    candidates
}

fn detach_orphan(state: &Arc<ServerState>, child: &AgentRecord) {
    let Some(dead) = &child.supervisor_session_id else {
        return;
    };
    {
        let mut routing = state.collab_supervision.routing.lock().unwrap();
        if !state.agents.compare_and_detach(
            child.kind,
            &child.session_id,
            dead,
            SupervisionSource::Spawn,
            child.process_gen,
        ) {
            return;
        }
        promote_detached(state, &mut routing, &(child.kind, child.session_id.clone()));
    }
    state.agents.persist();
    notify(state);
}

fn finish_cleanup(state: &Arc<ServerState>, candidates: Vec<AgentRecord>) {
    super::prune_inbox(state);
    state.agents.persist();
    notify(state);
    for child in candidates {
        let state = state.clone();
        tokio::spawn(async move {
            if !run_auto_close_for_session(&state, child.clone(), CloseTrigger::ParentExit).await {
                detach_orphan(&state, &child);
            }
        });
    }
}

pub(super) fn reconcile_startup_orphans(state: &Arc<ServerState>) {
    let candidates = {
        let mut routing = state.collab_supervision.routing.lock().unwrap();
        let dead: HashSet<_> = state
            .agents
            .reconcile_dead_supervisors()
            .into_iter()
            .map(|(_, _, id)| id)
            .collect();
        if dead.is_empty() {
            return;
        }
        dead.into_iter()
            .flat_map(|id| cleanup_children(state, &mut routing, &id))
            .collect()
    };
    finish_cleanup(state, candidates);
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
        consumed_at: None,
        consumed_hook_event: None,
        consumed_thread_id: None,
        transport: None,
        reason: None,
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
    let mut routing = state.collab_supervision.routing.lock().unwrap();
    let Some(sup) = state.agents.supervisor_of(child.0, &child.1) else {
        return error("notSupervised");
    };
    if caller.session().is_some_and(|s| s != child && s != sup) {
        return error("notSupervisor");
    }
    if state.close_coord.is_dispatched(child.0, &child.1) {
        return error("alreadyClosing");
    }
    state.close_coord.invalidate_probe(child.0, &child.1);
    state.agents.clear_supervisor(child.0, &child.1);
    state
        .collab_supervision
        .clear_child_notices(child.0, &child.1, None);
    let entries = state.registry.supervised_for_child(child.0, &child.1);
    for entry in &entries {
        promote_entry_to_human(
            state,
            &mut routing,
            entry,
            ClosedReason::Detached,
            "Supervision detached. Please answer this request.",
        );
    }
    state
        .collab_supervision
        .forget(&child, entries.iter().map(|e| e.request_id.as_str()));
    reconcile_supervisor_pointer(state, &mut routing, &sup);
    state.agents.persist();
    let audit = audit_entry(state, caller, &child, "detach", &supervisor_label(&sup));
    drop(routing);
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
    let mut routing = state.collab_supervision.routing.lock().unwrap();
    if state.close_coord.is_dispatched(child.0, &child.1) {
        return error("alreadyClosing");
    }
    let old = state.agents.supervisor_of(child.0, &child.1);
    let changed = match state
        .agents
        .set_supervisor(child.0, &child.1, sup.0, &sup.1)
    {
        Err(code) => return audited(state, audit, error(code)),
        Ok(changed) => changed,
    };
    if changed {
        state.collab_supervision.reset_child(&child);
        state.close_coord.invalidate_probe(child.0, &child.1);
        if let Some(previous) = old {
            state
                .collab_supervision
                .clear_child_notices(child.0, &child.1, None);
            let entries = state.registry.supervised_for_child(child.0, &child.1);
            for entry in &entries {
                *entry.supervised_by.lock().unwrap() = Some(sup.clone());
            }
            reconcile_supervisor_pointer(state, &mut routing, &previous);
            if !entries.is_empty() {
                deliver_pointer(state, &mut routing, &sup);
            }
        }
        state.agents.persist();
    }
    drop(routing);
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
    if !state.config.lock().unwrap().agent_collaboration.enabled() {
        return error("agentCollaborationDisabled");
    }
    let child = (agent, id.to_owned());
    if state.agents.is_silent(child.0, &child.1) {
        return error("silentSession");
    }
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
    if state.agents.is_silent(child.0, &child.1) {
        return Ok(error("silentSession"));
    }
    let mut audit = audit_entry(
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
    let decision = match cfg.agent_collaboration.resolve_adopt_policy(sup.0, child.0) {
        CollabPolicy::Allow => AuthDecision {
            grant_workspace_trust: false,
            allowed: true,
            reason: None,
        },
        CollabPolicy::Deny => AuthDecision {
            grant_workspace_trust: false,
            allowed: false,
            reason: None,
        },
        CollabPolicy::Ask => {
            let cwd = state.agents.cwd_of(child.0, &child.1).unwrap_or_default();
            let ctx = ApprovalContext {
                from_kind: sup.0,
                from_session_id: &sup.1,
                from_title: caller.title(),
                to_kind: child.0,
                cwd: &cwd,
                action: ApprovalAction::Adopt {
                    target_title: audit.to_title.as_deref(),
                    target_session_id: &child.1,
                },
            };
            authorize(state, Lang::resolve(&cfg.general.language), &ctx).await?
        }
    };
    if !decision.allowed {
        audit.reason = decision.reason.clone();
        return Ok(audited(
            state,
            audit,
            denied_error(decision.reason.as_deref()),
        ));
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

fn request_view_with_cache(
    state: &ServerState,
    entry: &RequestEntry,
    full: bool,
    mcp: bool,
    records: &[crate::agents::registry::AgentRecord],
    peers_cache: &PeerIdCache,
) -> Value {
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
    let child_title = state.agents.cached_session_title(child.0, &child.1);
    let child_spawn_label = records
        .iter()
        .find(|r| r.kind == child.0 && r.session_id == child.1)
        .and_then(|r| r.spawn_label.as_deref());
    let (_, child_ref) = session_ref_from_peers(
        peers_cache.peers(child.0),
        child.0,
        &child.1,
        child_title.as_deref(),
        child_spawn_label,
    );
    let mut view = json!({
        "reqId":entry.request_id, "childKind":child.0, "childSessionId":child.1,
        "childTitle":child_title,
        "kind":request_kind(entry), "createdAt":entry.show.created_at_ms,
        "message":message, "clipped":clipped, "single":req.single, "selectOnly":req.select_only,
        "questions":questions, "files":req.message.files.iter().map(|f| &f.path).collect::<Vec<_>>(),
        "reworkRound":state.collab_supervision.rounds(&child),
        "replyExample":reply_example(&entry.request_id,req,mcp)
    });
    if let Some(child_ref) = child_ref {
        view["ref"] = json!(child_ref);
    }
    view
}

pub(super) fn gui_read_supervisor_inbox(
    state: &Arc<ServerState>,
    kind: AgentKind,
    id: &str,
) -> Value {
    let _routing = state.collab_supervision.routing.lock().unwrap();
    let records = state.agents.records_snapshot();
    let peers_cache = PeerIdCache::from_records(&records);
    let items: Vec<_> = state
        .registry
        .supervised_requests_for(kind, id)
        .iter()
        .map(|e| {
            let mut item = request_view_with_cache(state, e, false, false, &records, &peers_cache);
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
    let mut routing = state.collab_supervision.routing.lock().unwrap();
    let records = state.agents.records_snapshot();
    let peers_cache = PeerIdCache::from_records(&records);
    let items: Vec<_> = state
        .registry
        .supervised_requests_for(sup.0, &sup.1)
        .iter()
        .filter(|e| id.is_none_or(|id| id == e.request_id))
        .map(|e| request_view_with_cache(state, e, full, mcp, &records, &peers_cache))
        .collect();
    let notices: Vec<Value> = state
        .collab_supervision
        .drain_notices(sup.0, &sup.1)
        .into_iter()
        .map(|notice| {
            let live_title = state
                .agents
                .cached_session_title(notice.child_kind, &notice.child_session_id);
            let (_, reference) = session_ref_from_peers(
                peers_cache.peers(notice.child_kind),
                notice.child_kind,
                &notice.child_session_id,
                live_title.as_deref().or(notice.child_title.as_deref()),
                None,
            );
            let mut val = json!(notice);
            if let (Some(obj), Some(reference)) = (val.as_object_mut(), reference) {
                obj.insert("ref".into(), json!(reference));
            }
            val
        })
        .collect();
    let mut approval_rows: Vec<(u64, Value)> = Vec::new();
    for rec in records.iter().filter(|rec| {
        rec.state != AgentState::Ended
            && rec.supervisor_kind == Some(sup.0)
            && rec.supervisor_session_id.as_deref() == Some(sup.1.as_str())
    }) {
        let child_title = state.agents.cached_session_title(rec.kind, &rec.session_id);
        let (_, child_ref) = session_ref_from_peers(
            peers_cache.peers(rec.kind),
            rec.kind,
            &rec.session_id,
            child_title.as_deref(),
            rec.spawn_label.as_deref(),
        );
        for confirm in state
            .registry
            .visible_confirms_for_session(rec.kind, &rec.session_id)
        {
            if id.is_some_and(|want| want != confirm.request_id) {
                continue;
            }
            let mut view = pending_approval_view(&confirm);
            view["childKind"] = json!(rec.kind);
            view["childSessionId"] = json!(rec.session_id);
            view["childTitle"] = json!(child_title);
            if let Some(child_ref) = &child_ref {
                view["childRef"] = json!(child_ref);
            }
            approval_rows.push((confirm.seq, view));
        }
    }
    approval_rows.sort_by_key(|(seq, _)| *seq);
    let pending_human_approvals: Vec<Value> =
        approval_rows.into_iter().map(|(_, view)| view).collect();
    // Reading consumes only the notifications. The questions still belong to the coordinator.
    if id.is_none() {
        remove_pointer(state, &mut routing, &sup);
    } else {
        reconcile_supervisor_pointer(state, &mut routing, &sup);
    }
    drop(routing);
    super::broadcast_agents_state(state);
    json!({
        "ok": true,
        "items": items,
        "notices": notices,
        "pendingHumanApprovals": pending_human_approvals,
    })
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

fn bare_option_label(text: &str) -> Option<&str> {
    [" · ", " — "]
        .into_iter()
        .filter_map(|sep| text.find(sep).map(|idx| &text[..idx]))
        .min_by_key(|prefix| prefix.len())
        .filter(|prefix| !prefix.trim().is_empty())
}

fn match_option<'a>(
    choices: &'a [crate::models::OptionItem],
    token: &str,
) -> Option<&'a crate::models::OptionItem> {
    if let Some(option) = token
        .parse::<usize>()
        .ok()
        .and_then(|i| i.checked_sub(1))
        .and_then(|i| choices.get(i))
    {
        return Some(option);
    }
    if let Some(option) = choices.iter().find(|o| o.text == token) {
        return Some(option);
    }
    let mut matches = choices
        .iter()
        .filter(|o| bare_option_label(&o.text) == Some(token));
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn validated_answers(
    request: &AskRequest,
    ask_user_question: bool,
    options: Vec<String>,
    mut answers: Vec<ReplyQuestionAnswer>,
    message: Option<String>,
    files: Vec<String>,
) -> Result<Vec<QuestionAnswer>, Value> {
    let n = request.questions.len();
    if ask_user_question && n > 1 && answers.is_empty() {
        return Err(json!({
            "ok": false,
            "code": "invalidAnswerShape",
            "questionCount": n,
            "message": "Multi-question native prompts require structured answers covering every question.",
        }));
    }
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
            let Some(option) = match_option(choices, &token) else {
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
    let mut routing = store.routing.lock().unwrap();
    let Some(sup) = caller.session() else {
        return error("notSupervisor");
    };
    if let Some(confirm) = state.registry.confirm(&request_id) {
        if confirm.is_visible_human_approval() {
            return json!({
                "ok": false,
                "code": "permissionApprovalHumanOnly",
                "requestId": request_id,
                "message": "Tool permission, collaboration, and workspace-trust confirmations are human-only and cannot be answered by a supervisor.",
            });
        }
    }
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
        if !promote_entry_to_human(
            state,
            &mut routing,
            &entry,
            ClosedReason::Escalated,
            &reason,
        ) {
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
            match validated_answers(
                request,
                entry.ask_user_question,
                options,
                answers,
                message.clone(),
                files,
            ) {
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
            let approved = store
                .request_gen(&request_id)
                .and_then(|expected| {
                    state
                        .agents
                        .approve_end(child.0, &child.1, now_secs(), Some(expected))
                })
                .is_some();
            if approved {
                store.reset_child(&child);
                state.agents.resolve_idle_approval(child.0, &child.1);
                arm_auto_close(state, child.0, &child.1);
                state.agents.persist();
                json!("approvedEnd")
            } else {
                result["reason"] = json!("sessionChanged");
                json!("replied")
            }
        } else if request.whats_next {
            revoke_approval(state, child.0, &child.1);
            result["reworkRound"] = json!(store.rework(&child, message.as_deref().unwrap()));
            json!("rework")
        } else {
            json!("replied")
        };
        store.close(&request_id, ClosedReason::Replied);
        reconcile_supervisor_pointer(state, &mut routing, &sup);
    }
    drop(routing);
    audited(state, audit, result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::LifecycleEvent;

    #[test]
    fn only_omitted_permissions_inherit_when_allowed_and_supported() {
        use SpawnPermission::*;
        let mut rules = AgentCollaborationConfig {
            allow_yolo_spawn: true,
            ..Default::default()
        };
        for target in AgentKind::ALL {
            let resolve = |rules, requested, omitted, parent| {
                resolve_spawn_permission(rules, target, requested, omitted, || parent)
            };
            assert_eq!(
                resolve(&rules, AgentDefault, true, true),
                if target == AgentKind::Pi {
                    AgentDefault
                } else {
                    Yolo
                }
            );
            assert_eq!(resolve(&rules, AgentDefault, true, false), AgentDefault);
            for preset in [AgentDefault, ReadOnly, Yolo] {
                assert_eq!(resolve(&rules, preset, false, true), preset);
                assert_eq!(resolve(&rules, preset, false, false), preset);
            }
        }
        let omitted = |rules: &AgentCollaborationConfig| {
            resolve_spawn_permission(rules, AgentKind::Codex, AgentDefault, true, || true)
        };
        rules.default_spawn_permission = DefaultSpawnPermission::AgentDefault;
        assert_eq!(omitted(&rules), AgentDefault);
        rules.default_spawn_permission = DefaultSpawnPermission::Inherit;
        rules.allow_yolo_spawn = false;
        assert_eq!(omitted(&rules), AgentDefault);
    }

    #[test]
    fn spawn_limits_include_hard_depth_and_explicit_yolo_opt_in() {
        use SpawnPermission::*;
        let mut cfg = AgentCollaborationConfig::default();
        assert_eq!(guardrails(&cfg, 3, 23, ReadOnly), Ok(4));
        assert_eq!(
            guardrails(&cfg, 4, 0, AgentDefault),
            Err("maxDepthExceeded")
        );
        assert_eq!(
            guardrails(&cfg, 0, 24, AgentDefault),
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
            permission: SpawnPermission::AgentDefault,
            cwd: "/tmp".into(),
            task_sha256: String::new(),
            min_session_seq: 0,
            armed: true,
            parent_kind: Some(AgentKind::Codex),
            parent_session_id: Some("parent".into()),
            spawn_label: Some("review".into()),
            title: None,
            spawn_depth: 1,
            supervisor: Some((AgentKind::Codex, "parent".into())),
            placement_label: Some("tab".into()),
            terminal: None,
            keep_open: false,
            process_ownership: None,
            rex: None,
            created_at: Instant::now(),
            waiting_trust: false,
            resolved_session: None,
        }
    }

    #[test]
    fn dock_tracks_pending_children_in_their_own_shared_tab() {
        let mut pending = PendingSpawns::default();
        for (block, window, dedicated) in [
            ("child", "tab", false),
            ("other", "other-tab", false),
            ("dedicated", "tab", true),
        ] {
            let mut entry = pending_child();
            entry.supervisor = None;
            entry.rex = Some(OwnedRexBlock {
                server: None,
                session_id: "rex".into(),
                window_id: window.into(),
                block_id: block.into(),
                parent_window_id: Some("tab".into()),
                parent_block_id: Some("master".into()),
                dedicated_window: dedicated,
                launch_id: block.into(),
            });
            pending.reserve(block.into(), entry).unwrap();
        }
        let items = pending.rex_children(&(None, "rex".into(), "tab".into()));
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].block_id, "child");
        assert_eq!(items[0].session_id, None);
        assert_eq!(items[0].label, "review");
        assert!(items[0].detached_supervision);
        let key = (None, "rex".into(), "tab".into());
        pending.0.get_mut("child").unwrap().waiting_trust = true;
        assert_eq!(pending.count("parent"), 3);
        pending.release_closed_blocks(&key, &["child".into(), "other".into(), "dedicated".into()]);
        assert_eq!(pending.count("parent"), 2);
        assert!(pending.rex_children(&key).is_empty());
        assert!(pending.0.contains_key("other") && pending.0.contains_key("dedicated"));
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
    async fn spawn_mode_follows_the_live_process_and_main_hooks_in_either_order() {
        use crate::agents::result::Observation;
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let agents = &state.agents;
        agents.upsert_working(AgentKind::Codex, "parent", None, None);
        let kind = AgentKind::Claude;
        let child = PendingSpawn {
            agent: kind,
            permission: SpawnPermission::Yolo,
            ..pending_child()
        };
        let report = |id, pid, yolo, subagent| {
            agents.apply_observed(
                kind,
                LifecycleEvent::Activity,
                id,
                Some(pid),
                None,
                1,
                Some(&Observation {
                    session_yolo: yolo,
                    subagent,
                    ..Default::default()
                }),
            );
        };
        report("first", 100, None, false);
        assert!(child.bind(&state, "first", 0));
        assert!(agents.session_yolo(kind, "first"));
        report("first", 100, Some(false), true);
        assert!(agents.session_yolo(kind, "first"));
        report("first", 100, Some(false), false);
        assert!(!agents.session_yolo(kind, "first"));
        report("second", 101, Some(false), false);
        assert!(child.bind(&state, "second", 0));
        assert!(!agents.session_yolo(kind, "second"));
        report("second", 101, Some(true), false);
        assert!(agents.session_yolo(kind, "second"));
        report("second", 102, None, false);
        assert!(!agents.session_yolo(kind, "second"));
        assert!(!child.bind(&state, "second", 0));
        report("second", 102, Some(true), false);
        agents.apply_event(
            kind,
            LifecycleEvent::SessionEnd,
            "second",
            Some(102),
            None,
            2,
        );
        assert!(!agents.session_yolo(kind, "second"));
        agents.apply_event(kind, LifecycleEvent::SessionStart, "second", None, None, 3);
        assert!(!agents.session_yolo(kind, "second"));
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
        assert!(
            !observe_spawn(
                &state,
                Some("launch"),
                AgentKind::Dsh,
                "wrong",
                None,
                None,
                false
            )
            .bound
        );
        assert!(
            observe_spawn(
                &state,
                Some("launch"),
                AgentKind::Pi,
                "child",
                None,
                None,
                false
            )
            .bound
        );
        assert!(
            !observe_spawn(
                &state,
                Some("launch"),
                AgentKind::Pi,
                "other",
                None,
                None,
                false
            )
            .bound
        );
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
    fn default_working_codex_send_and_dry_run_pin_the_same_native_turn() {
        let mut row = json!({"kind":"codex","state":"working","activeTurnId":"turn-A"});
        let wake = check_send(Quiescence::Working, false, false).unwrap();
        assert_eq!(send_turn_id(&row, wake, true), Some("turn-A"));
        assert_eq!(send_turn_id(&row, wake, false), Some("turn-A"));
        row["syntheticTurnId"] = json!(true);
        assert_eq!(send_turn_id(&row, wake, true), None);
        assert_eq!(send_turn_id(&row, wake, false), Some("turn-A"));
    }

    #[tokio::test]
    async fn a_working_send_cannot_steer_a_turn_replaced_while_waiting_for_the_gate() {
        check_turn_replaced_at_gate(Some("turn-A"), Some("turn-B")).await;
        check_turn_replaced_at_gate(None, None).await;
    }

    async fn check_turn_replaced_at_gate(first: Option<&str>, second: Option<&str>) {
        use crate::agents::result::Observation;
        use crate::integrations::rex_terminal::fake;

        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let start = |id: Option<&str>| {
            state.agents.apply_observed(
                AgentKind::Codex,
                LifecycleEvent::TurnStart,
                "s",
                Some(4242),
                None,
                0,
                Some(&Observation {
                    turn_id: id.map(str::to_owned),
                    ..Observation::default()
                }),
            );
        };
        start(first);
        state.agents.set_terminal_for_test("s", "rex");
        let rex = fake::install(None);
        let cfg = AppConfig::default();
        let snapshot = state.agents.snapshot();
        assert_eq!(snapshot[0]["activeTurnId"].as_str(), first);
        assert_eq!(snapshot[0]["turnGen"], 1);
        let action = CollabAction::Send {
            target: "s".into(),
            message: "hello".into(),
            attachments: vec![],
            no_wake: false,
            idle_only: false,
            dry_run: false,
        };
        let gate = state.agent_controls.send_gate.lock().await;
        let mut sending = Box::pin(send(
            &state,
            &cfg,
            &VerifiedCaller::HumanScript,
            &snapshot[0],
            action,
        ));
        assert!(futures_util::poll!(&mut sending).is_pending());
        start(second);
        let live = state.agents.snapshot();
        assert_eq!(live[0]["activeTurnId"].as_str(), second);
        assert_eq!(live[0]["turnGen"], 2);
        drop(gate);

        let result = sending.await.unwrap();
        assert_eq!(result["code"], "notWorking");
        let id = result["operationId"].as_str().unwrap();
        assert!(state.agent_controls.existing(id).unwrap().is_none());
        assert!(rex.typed().is_empty());
        assert_eq!(state.interject.pending_count("s"), 0);
    }

    #[test]
    fn send_modes_protect_paused_and_terminal_sessions() {
        use Quiescence::*;
        for q in [Idle, Failed, Ended] {
            assert_eq!(check_send(q, false, false), Ok(true));
            assert_eq!(check_send(q, false, true), Ok(true));
            assert_eq!(check_send(q, true, false), Err("notWorking"));
        }
        for q in [Working, ParkedOnBackground] {
            assert_eq!(check_send(q, false, true), Err("targetWorking"));
            assert_eq!(check_send(q, true, false), Ok(false));
        }
        for q in [WaitingHuman, WaitingChildren, WaitingSupervisor] {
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
    async fn spawn_gate_and_audit_use_effective_permissions_for_agents_and_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let mut cfg = AppConfig::default();
        cfg.agent_collaboration.default_policy = CollabPolicy::Deny;
        let caller = VerifiedCaller::Agent {
            kind: AgentKind::Antigravity,
            session_id: "lead".into(),
            title: None,
        };
        state
            .agents
            .upsert_working(AgentKind::Codex, "parent", None, None);
        state
            .agents
            .upsert_working(AgentKind::Antigravity, "lead", None, None);
        let parent = PendingSpawn {
            agent: AgentKind::Antigravity,
            permission: SpawnPermission::Yolo,
            ..pending_child()
        };
        assert!(parent.bind(&state, "lead", 0));
        let request = |permission, omitted| {
            serde_json::from_value(json!({
                "action":"spawn", "agent":"codex", "task":"review", "cwd":dir.path(),
                "permission":permission, "permissionOmitted":omitted
            }))
            .unwrap()
        };
        assert_eq!(
            spawn(
                &state,
                &cfg,
                &caller,
                std::process::id(),
                request("yolo", false)
            )
            .await
            .unwrap()["code"],
            "yoloNotAllowed"
        );
        for (allow, source, requested, omitted, summary) in [
            (false, &caller, "agent-default", true, "default"),
            (
                false,
                &VerifiedCaller::HumanScript,
                "yolo",
                false,
                "yolo (explicit request)",
            ),
            (
                true,
                &VerifiedCaller::HumanScript,
                "agent-default",
                true,
                "default",
            ),
            (
                true,
                &caller,
                "agent-default",
                true,
                "yolo (inherited from parent)",
            ),
            (true, &caller, "agent-default", false, "default"),
            (true, &caller, "read-only", false, "read-only"),
            (true, &caller, "yolo", false, "yolo (explicit request)"),
        ] {
            cfg.agent_collaboration.allow_yolo_spawn = allow;
            let result = spawn(
                &state,
                &cfg,
                source,
                std::process::id(),
                request(requested, omitted),
            )
            .await
            .unwrap();
            assert_eq!(result["code"], "policyDenied");
            let entries = state.collab_audit.query(None, 1).unwrap();
            assert!(
                entries[0]
                    .summary
                    .starts_with(&format!("permission={summary}  ")),
                "{entries:?}"
            );
        }
    }

    #[test]
    fn merged_spawn_approval_spec_discloses_untrusted_workspace_in_single_card() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let cwd = dir.path().to_str().unwrap();
        let ctx = ApprovalContext {
            from_kind: AgentKind::Claude,
            from_session_id: "parent",
            from_title: None,
            to_kind: AgentKind::Pi,
            cwd,
            action: ApprovalAction::Spawn {
                trust: &TrustAssessment::Distrusted,
                permission: SpawnPermission::Yolo,
                inherited_yolo: false,
                label: None,
                title: None,
                model: None,
                effort: None,
                detached: false,
                task: "review",
            },
        };
        for (lang, title, summary, body) in [
            (Lang::Zh, "并信任目录", "信任", "**目录信任**"),
            (
                Lang::En,
                "and trust folder",
                "also trusts",
                "**Workspace trust**",
            ),
        ] {
            let spec = build_approval_spec(lang, &ctx);
            assert!(spec.validate().is_ok(), "{:?}", spec.validate());
            assert!(!serde_json::to_string(&spec)
                .unwrap()
                .chars()
                .any(|c| matches!(c, '\u{2600}'..='\u{27bf}' | '\u{1f300}'..='\u{1faff}')));
            assert!(spec.title.contains(title));
            assert!(spec.detail.summary.contains(summary));
            assert!(spec.detail.summary.contains(if lang == Lang::Zh {
                "明确"
            } else {
                "explicitly distrusted"
            }));
            assert!(spec.detail.summary.contains(cwd));
            assert!(spec.detail.summary.contains("YOLO"));
            assert!(spec.detail.body_md.contains(body));
            assert!(spec.detail.body_md.contains(cwd));
            assert!(spec.choices[0].description.contains("--approve"));
            assert_eq!(
                spec.choices
                    .iter()
                    .map(|c| c.id.as_str())
                    .collect::<Vec<_>>(),
                [
                    "allow_once",
                    "allow_pair",
                    "allow_target",
                    "allow_once_terminal_trust",
                    "deny",
                    "deny_pair"
                ]
            );
            assert_eq!(spec.choices[3].role, crate::confirm::ActionRole::Default);
        }
        assert!(!state.workspace_trust_roots().pi_trust_json.exists());
    }

    #[tokio::test]
    async fn finalize_spawn_status_surfaces_waiting_trust_when_rex_detects_trust_dialog() {
        use crate::integrations::rex_terminal::{fake, TrustScreenStatus};
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let cwd = dir.path().to_str().unwrap();
        let agent = AgentKind::Claude;
        let mut started = super::super::task_launch::SpawnStarted {
            route: "terminal",
            session_id: None,
            launch_id: Some("launch".into()),
            placement_label: String::new(),
            terminal: Some("rex".into()),
            keep_open: false,
            process_ownership: None,
            #[cfg(target_os = "macos")]
            dock_update: None,
            rex: Some(OwnedRexBlock {
                server: None,
                session_id: "rex".into(),
                window_id: "window".into(),
                block_id: "block-1".into(),
                parent_window_id: None,
                parent_block_id: None,
                dedicated_window: false,
                launch_id: "launch".into(),
            }),
        };
        let pending = PendingSpawn {
            agent,
            rex: started.rex.clone(),
            ..pending_child()
        };
        state
            .pending_spawns
            .lock()
            .unwrap()
            .reserve("launch".into(), pending)
            .unwrap();
        let dock_status = || {
            state.pending_spawns.lock().unwrap().rex_children(&(
                None,
                "rex".into(),
                "window".into(),
            ))[0]
                .status
        };
        let waiting = TrustScreenStatus::WaitingTrust {
            reason: "claude_trust_dialog",
        };
        fake::set_trust_inspection(agent, "block-1", waiting);
        started.session_id = Some("registered".into());
        assert_eq!(
            finalize_spawn_status(&state, agent, &mut started, Lang::En, cwd).await,
            ("started", None)
        );
        // The one-shot inspection must still be available after registration.
        started.session_id = None;
        let (status, detail) =
            finalize_spawn_status(&state, agent, &mut started, Lang::En, cwd).await;
        assert_eq!(status, "waitingTrust");
        assert_eq!(
            dock_status(),
            crate::integrations::rex_dock::DockStatus::WaitingHuman
        );
        let (reason, notice) = detail.unwrap();
        assert_eq!(reason, "claude_trust_dialog");
        assert!(notice.contains(cwd));
        assert!(notice.contains("Confirm trust in that terminal pane"));
        assert!(notice.contains("do not spawn a duplicate child"));
        for screen in [
            TrustScreenStatus::NotWaitingTrust,
            TrustScreenStatus::Unavailable,
        ] {
            fake::set_trust_inspection(agent, "block-1", screen);
            assert_eq!(
                finalize_spawn_status(&state, agent, &mut started, Lang::En, cwd).await,
                ("launched", None)
            );
        }
        // The registration wins even when the snapshot still contains the prompt.
        state
            .pending_spawns
            .lock()
            .unwrap()
            .0
            .get_mut("launch")
            .unwrap()
            .resolved_session = Some((agent, "late".into(), 1));
        fake::set_trust_inspection(agent, "block-1", waiting);
        assert_eq!(
            finalize_spawn_status(&state, agent, &mut started, Lang::En, cwd).await,
            ("started", None)
        );
        assert_eq!(started.session_id.as_deref(), Some("late"));
        assert_eq!(
            dock_status(),
            crate::integrations::rex_dock::DockStatus::Idle
        );
        started.session_id = None;
        started.rex = None;
        assert_eq!(
            finalize_spawn_status(&state, agent, &mut started, Lang::En, cwd).await,
            ("launched", None)
        );
    }

    #[tokio::test]
    async fn standalone_trust_declined_blocks_spawn_without_writing_config() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let config = state.workspace_trust_roots().claude_json;
        assert!(config.starts_with(dir.path()));
        assert!(!config.exists());
        let mut cfg = AppConfig::default();
        cfg.agent_collaboration.default_policy = CollabPolicy::Allow;
        let caller = VerifiedCaller::Agent {
            kind: AgentKind::Pi,
            session_id: "parent".into(),
            title: None,
        };
        let action = CollabAction::Spawn {
            agent: AgentKind::Claude,
            task: "review".into(),
            cwd: Some(dir.path().to_string_lossy().into_owned()),
            title: None,
            label: None,
            model: None,
            effort: None,
            permission: SpawnPermission::AgentDefault,
            permission_omitted: false,
            placement: None,
            keep_open: false,
            detached: false,
        };
        let result = spawn(&state, &cfg, &caller, std::process::id(), action)
            .await
            .unwrap();
        assert_eq!(result["ok"], false);
        assert_eq!(result["code"], "workspaceTrustDeclined");
        assert!(!config.exists());
        let entries = state.collab_audit.query(Some("parent"), 1).unwrap();
        assert_eq!(entries[0].outcome, "denied");
        assert_eq!(entries[0].reason.as_deref(), Some("workspaceTrustDeclined"));
    }

    #[tokio::test]
    async fn collab_spawn_trust_uses_resolved_yolo_permission_and_never_trusts_when_yolo_denied() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let clean = home.join("work/container");
        let dirty = home.join("work/dirty");
        std::fs::create_dir_all(clean.join("sub")).unwrap();
        std::fs::write(clean.join("BRIEF.md"), "# Task\n").unwrap();
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::create_dir_all(dirty.join(".claude")).unwrap();
        let mut state = super::super::test_state(dir.path());
        Arc::get_mut(&mut state).unwrap().trust_roots = Some(
            workspace_trust::TrustRoots::under(&dir.path().join("trust-home")).with_home(home),
        );
        let clean_canon = clean.canonicalize().unwrap();
        let dirty_canon = dirty.canonicalize().unwrap();

        // Register a confirmed YOLO parent session.
        state.agents.apply_observed(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "parent",
            Some(std::process::id()),
            Some(clean_canon.to_string_lossy().into_owned()),
            0,
            Some(&crate::agents::result::Observation {
                session_yolo: Some(true),
                ..Default::default()
            }),
        );
        let caller = VerifiedCaller::Agent {
            kind: AgentKind::Claude,
            session_id: "parent".into(),
            title: None,
        };
        let mut cfg = AppConfig::default();
        cfg.agent_collaboration.default_policy = CollabPolicy::Allow;
        cfg.agent_collaboration.default_spawn_permission = DefaultSpawnPermission::Inherit;

        // 1. Explicit YOLO denied when allow_yolo_spawn is false -> yoloNotAllowed, zero trust write.
        cfg.agent_collaboration.allow_yolo_spawn = false;
        let explicit_denied = spawn(
            &state,
            &cfg,
            &caller,
            std::process::id(),
            CollabAction::Spawn {
                agent: AgentKind::Claude,
                task: "review".into(),
                cwd: Some(clean_canon.to_string_lossy().into_owned()),
                title: None,
                label: None,
                model: None,
                effort: None,
                permission: SpawnPermission::Yolo,
                permission_omitted: false,
                placement: None,
                keep_open: false,
                detached: false,
            },
        )
        .await
        .unwrap();
        assert_eq!(explicit_denied["code"], "yoloNotAllowed");
        assert!(!state.workspace_trust_roots().claude_json.exists());

        // 2. Omitted permission from YOLO parent falls back to default when allow_yolo_spawn is false ->
        //    must prompt (declined in draining test_state) and never auto-trust.
        let omitted_denied = spawn(
            &state,
            &cfg,
            &caller,
            std::process::id(),
            CollabAction::Spawn {
                agent: AgentKind::Claude,
                task: "review".into(),
                cwd: Some(clean_canon.to_string_lossy().into_owned()),
                title: None,
                label: None,
                model: None,
                effort: None,
                permission: SpawnPermission::AgentDefault,
                permission_omitted: true,
                placement: None,
                keep_open: false,
                detached: false,
            },
        )
        .await
        .unwrap();
        assert_eq!(omitted_denied["code"], "workspaceTrustDeclined");
        assert!(!state.workspace_trust_roots().claude_json.exists());

        // 3. When allow_yolo_spawn is true, dirty dir still declines even with inherited YOLO.
        cfg.agent_collaboration.allow_yolo_spawn = true;
        let dirty_yolo = spawn(
            &state,
            &cfg,
            &caller,
            std::process::id(),
            CollabAction::Spawn {
                agent: AgentKind::Claude,
                task: "review".into(),
                cwd: Some(dirty_canon.to_string_lossy().into_owned()),
                title: None,
                label: None,
                model: None,
                effort: None,
                permission: SpawnPermission::AgentDefault,
                permission_omitted: true,
                placement: None,
                keep_open: false,
                detached: false,
            },
        )
        .await
        .unwrap();
        assert_eq!(dirty_yolo["code"], "workspaceTrustDeclined");
        assert!(!state.workspace_trust_roots().claude_json.exists());

        // 4. Resolved inherited YOLO on a clean directory produces YoloCleanDirectory, skips the
        //    untrusted-folder disclosure in Ask cards, and auto-grants through grant_workspace_trust.
        let resolved = resolve_spawn_permission(
            &cfg.agent_collaboration,
            AgentKind::Claude,
            SpawnPermission::AgentDefault,
            true,
            || state.agents.session_yolo(AgentKind::Claude, "parent"),
        );
        assert_eq!(resolved, SpawnPermission::Yolo);
        let assessment = assess_spawn_trust(
            &state,
            &cfg,
            AgentKind::Claude,
            clean_canon.to_str().unwrap(),
            None,
            resolved,
        )
        .await
        .unwrap();
        assert_eq!(assessment, TrustAssessment::YoloCleanDirectory);
        assert!(assessment.should_auto_grant());
        assert!(!assessment.needs_approval());

        let ask_spec = build_approval_spec(
            Lang::En,
            &ApprovalContext {
                from_kind: AgentKind::Claude,
                from_session_id: "parent",
                from_title: None,
                to_kind: AgentKind::Claude,
                cwd: clean_canon.to_str().unwrap(),
                action: ApprovalAction::Spawn {
                    trust: &assessment,
                    permission: resolved,
                    inherited_yolo: true,
                    label: None,
                    title: None,
                    model: None,
                    effort: None,
                    detached: false,
                    task: "review",
                },
            },
        );
        assert!(!ask_spec.title.contains("trust folder"));
        assert!(!ask_spec.detail.body_md.contains("**Workspace trust**"));

        let outcome = state
            .grant_workspace_trust(AgentKind::Claude, &clean_canon, &cfg, &assessment)
            .unwrap();
        assert!(outcome.wrote_config);
        assert!(workspace_trust::is_trusted_with_roots(
            AgentKind::Claude,
            &clean_canon,
            &state.workspace_trust_roots(),
        ));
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
                permission_omitted: false,
                placement: None,
                keep_open: false,
                detached: false,
            };
            assert_eq!(
                spawn(&state, &cfg, &caller, std::process::id(), action)
                    .await
                    .unwrap()["code"],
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
    async fn disconnect_during_pi_steer_still_settles_and_audits_delivery() {
        use crate::pi_host::{self, Down, Outcome};
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let manager = pi_host::manager();
        let mut info = pi_host::fixtures::check_in("host");
        info.session_id = uuid::Uuid::new_v4().to_string();
        info.idle = false;
        let sid = &info.session_id;
        let mut outbound = manager.register(&info).unwrap();
        let kind = AgentKind::Pi;
        state.agents.upsert_working(kind, sid, None, None);
        let snapshot = state.agents.snapshot();
        let cfg = AppConfig::default();
        let action = CollabAction::Send {
            target: sid.clone(),
            message: "hello".into(),
            attachments: vec![],
            no_wake: false,
            idle_only: false,
            dry_run: false,
        };
        // Receiving the command drops the losing send future, just like CLI EOF.
        let command = tokio::select! {
            result = send(&state, &cfg, &VerifiedCaller::HumanScript, &snapshot[0], action) => panic!("early send result: {result:?}"),
            command = outbound.recv() => command.unwrap(),
        };
        let Down::Run {
            command_id,
            command: pi_host::Command::Send { operation_id, .. },
        } = command.frame
        else {
            panic!("expected a Pi send");
        };
        assert!(state.agent_controls.pending(kind, sid));
        command.written.send(true).unwrap();
        assert!(manager.complete(
            sid,
            &info.id,
            &command_id,
            Outcome::Ok {
                data: json!({"accepted": true})
            }
        ));
        tokio::time::timeout(Duration::from_secs(2), state.watch.notify.notified())
            .await
            .expect("detached delivery should settle and notify watch");
        manager.unregister(sid, &info.id);
        assert!(!state.agent_controls.pending(kind, sid));
        let audit = state.collab_audit.query(Some(sid), 2).unwrap();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].id, operation_id);
        assert_eq!(audit[0].outcome, "accepted");
        assert_eq!(
            state.activity_timeline.recent(kind, sid, 1)[0].name,
            "received"
        );
    }

    #[tokio::test]
    async fn disconnect_during_rejected_pi_wake_clears_pending_and_writes_audit() {
        use crate::pi_host::{self, Down, Outcome};
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let manager = pi_host::manager();
        let mut info = pi_host::fixtures::check_in("host");
        info.session_id = uuid::Uuid::new_v4().to_string();
        info.idle = true;
        let sid = &info.session_id;
        let mut outbound = manager.register(&info).unwrap();
        let kind = AgentKind::Pi;
        state.agents.upsert_working(kind, sid, None, None);
        state.agents.force_idle(sid);
        let snapshot = state.agents.snapshot();
        let mut cfg = AppConfig::default();
        cfg.agent_collaboration
            .pairs
            .insert("claude->pi".into(), CollabPolicy::Allow);
        let caller = VerifiedCaller::Agent {
            kind: AgentKind::Claude,
            session_id: "sender".into(),
            title: None,
        };
        let action = CollabAction::Send {
            target: sid.clone(),
            message: "wake up".into(),
            attachments: vec![],
            no_wake: false,
            idle_only: false,
            dry_run: false,
        };
        let command = tokio::select! {
            result = send(&state, &cfg, &caller, &snapshot[0], action) => panic!("early send result: {result:?}"),
            command = outbound.recv() => command.unwrap(),
        };
        let Down::Run {
            command_id,
            command: pi_host::Command::Send { operation_id, .. },
        } = command.frame
        else {
            panic!("expected a Pi wake");
        };
        assert!(state.agent_controls.pending(kind, sid));
        command.written.send(true).unwrap();
        assert!(manager.complete(
            sid,
            &info.id,
            &command_id,
            Outcome::Err {
                code: "sessionNotFound".into(),
                message: "gone".into(),
            }
        ));
        let deadline = Instant::now() + Duration::from_secs(2);
        while state.agent_controls.pending(kind, sid)
            || state.collab_audit.query(Some(sid), 2).unwrap().is_empty()
        {
            assert!(Instant::now() < deadline, "detached rejection timed out");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        manager.unregister(sid, &info.id);
        assert!(!state.agent_controls.pending(kind, sid));
        let audit = state.collab_audit.query(Some(sid), 2).unwrap();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].id, operation_id);
        assert_eq!(audit[0].outcome, "rejected");
    }

    #[tokio::test]
    async fn dry_run_does_not_consume_budget_or_audit_and_wake_denial_is_audited() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let kind = AgentKind::Dsh;
        state.agents.upsert_working(kind, "receiver", None, None);
        state.agents.force_idle("receiver");
        let mut cfg = AppConfig::default();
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
        cfg.agent_collaboration
            .pairs
            .insert("pi->dsh".into(), CollabPolicy::Ask);
        let plan = send(&state, &cfg, &caller, &snapshot[0], action(true))
            .await
            .unwrap();
        assert_eq!(plan["policy"], "ask");
        assert_eq!(plan["reason"], "idleUnsupported");
        assert_eq!(plan["wouldWake"], false);
        assert_eq!(plan["requiresApproval"], false);
        let result = send(&state, &cfg, &caller, &snapshot[0], action(false))
            .await
            .unwrap();
        assert_eq!(result["code"], "idleUnsupported");
        assert_eq!(state.registry.active_count(), 0);
        cfg.agent_collaboration
            .pairs
            .insert("pi->dsh".into(), CollabPolicy::Deny);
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
        let mut limiter = state.collab_rate_limiter.lock().unwrap();
        for _ in 0..6 {
            limiter
                .check("pi:sender", "dsh:receiver", Instant::now())
                .unwrap();
        }
    }

    type SentLog = Arc<std::sync::Mutex<Vec<(&'static str, String, String)>>>;

    #[derive(Clone, Default)]
    struct FakeEndedChats {
        state: Option<Arc<ServerState>>,
        cursor_ready: bool,
        cursor_reject: Option<&'static str>,
        ag_ls_ready: bool,
        dsh_ready: bool,
        pi_ready: bool,
        sent: SentLog,
    }

    impl agent_control::NativeChat for FakeEndedChats {
        fn available(&self, kind: AgentKind, _session_id: &str) -> bool {
            (kind == AgentKind::Cursor && self.cursor_ready)
                || (kind == AgentKind::Dsh && self.dsh_ready)
        }

        fn pi_host_available(&self, _sid: &str) -> bool {
            self.pi_ready
        }

        async fn send_pi_host(&self, command: crate::pi_host::Command) -> crate::pi_host::Delivery {
            if let crate::pi_host::Command::Send {
                session_id, text, ..
            } = command
            {
                self.sent.lock().unwrap().push(("piHost", session_id, text));
                crate::agents::messenger::NativeDelivery::Delivered
            } else {
                crate::agents::messenger::NativeDelivery::NotSent("nativeUnavailable")
            }
        }

        fn antigravity_ls_available(
            &self,
            _surface: crate::antigravity_desktop::SurfaceHint,
            _sid: &str,
            _owner_pid: Option<u32>,
        ) -> bool {
            self.ag_ls_ready
        }

        async fn send_antigravity_ls(
            &self,
            request: crate::antigravity_desktop::LsSendRequest<'_>,
        ) -> crate::agents::messenger::NativeDelivery {
            self.sent.lock().unwrap().push((
                "antigravityLs",
                request.session_id.to_owned(),
                request.text.to_owned(),
            ));
            crate::agents::messenger::NativeDelivery::Delivered
        }

        async fn send_cursor(
            &self,
            session_id: &str,
            _id: &str,
            text: &str,
        ) -> crate::cursor_desktop::MessageResult {
            self.sent.lock().unwrap().push((
                "cursorDesktop",
                session_id.to_owned(),
                text.to_owned(),
            ));
            if let Some(code) = self.cursor_reject {
                crate::cursor_desktop::MessageResult::Rejected(code.into())
            } else {
                crate::cursor_desktop::MessageResult::Started("turn-cursor-1".into())
            }
        }

        async fn send_antigravity(
            &self,
            _session_id: &str,
            _text: &str,
            _directory: Option<&str>,
        ) -> agent_control::AntigravitySend {
            agent_control::AntigravitySend::NotSent
        }

        async fn send_dsh(
            &self,
            session_id: &str,
            operation_id: &str,
            text: &str,
            _owner_pid: Option<u32>,
        ) -> crate::dsh_host::Delivery {
            self.sent
                .lock()
                .unwrap()
                .push(("dshHost", session_id.to_owned(), text.to_owned()));
            if let Some(state) = &self.state {
                // DSH proves wake delivery via its own TurnStart carrying control_operation_id.
                agent_control::apply(
                    state,
                    AgentKind::Dsh,
                    session_id,
                    LifecycleEvent::TurnStart,
                    crate::agents::result::Observation {
                        control_operation_id: Some(operation_id.to_owned()),
                        ..Default::default()
                    },
                    None,
                );
            }
            crate::agents::messenger::NativeDelivery::Delivered
        }
    }

    fn end_session(state: &ServerState, kind: AgentKind, sid: &str, pid: Option<u32>) {
        state.agents.upsert_working(kind, sid, pid, None);
        state
            .agents
            .apply_event(kind, LifecycleEvent::SessionEnd, sid, pid, None, 100);
    }

    #[tokio::test]
    async fn issue45_read_list_wait_project_native_wake_independently_of_policy() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        state
            .config
            .lock()
            .unwrap()
            .agent_collaboration
            .default_policy = CollabPolicy::Deny;
        let caller = VerifiedCaller::Agent {
            kind: AgentKind::Claude,
            session_id: "lead".into(),
            title: None,
        };
        let desktop = "desktop-wake-123";
        let bridge = crate::codex_desktop::shared();
        bridge.sessions.lock().unwrap().insert(
            desktop.into(),
            crate::codex_desktop::Session {
                connected: true,
                ..Default::default()
            },
        );
        let cases = [
            (AgentKind::Codex, desktop, true),
            (AgentKind::Claude, "ended-claude-123", false),
            (AgentKind::Codex, "unloaded-cli-123", false),
        ];
        for (kind, sid, _) in cases {
            end_session(&state, kind, sid, None);
        }
        state.agents.set_terminal_for_test(desktop, "codex-app");
        let snapshot = state.agents.snapshot();
        let rows = snapshot.as_array().unwrap();
        let all = list(&state, &caller, rows, true, false, None, 50);
        let mut actual = Vec::new();
        for (_, sid, _) in cases {
            let row = resolve_target(rows, sid).unwrap();
            assert_eq!(row["state"], "ended");
            let read = read(&state, rows, row, None, None, false).await.unwrap();
            let wait = wait(&state, &caller, Some(sid.into()), false, 1)
                .await
                .unwrap();
            let item = all["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["sessionId"] == sid)
                .unwrap();
            actual.push(json!([
                read["status"]["canWake"],
                item["canWake"],
                wait["session"]["status"]["canWake"]
            ]));
            assert!(
                item["ref"]
                    .as_str()
                    .is_some_and(|r| r.contains("askhuman://agent/")),
                "list item missing ref: {item}"
            );
            assert_eq!(read["ref"], item["ref"]);
            assert_eq!(read["status"]["ref"], item["ref"]);
            assert_eq!(
                resolve_target(rows, item["ref"].as_str().unwrap()).unwrap()["sessionId"],
                sid
            );
        }
        bridge.sessions.lock().unwrap().remove(desktop);
        assert_eq!(
            actual,
            cases.map(|(_, _, wake)| json!([wake, wake, wake])),
            "read, list --all, wait"
        );
    }

    #[test]
    fn list_omits_ref_for_invalid_session_ids_and_history_session_fails_closed_on_ambiguity() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        // Session ID containing ':' cannot form a valid `askhuman://agent/<kind>:<id>` link.
        state.agents.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            "dev-relay:12345678",
            None,
            None,
            100,
        );
        // Two live sessions sharing prefix "ambig" trigger fail-closed ambiguity.
        state.agents.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "ambig-1111-first",
            None,
            None,
            100,
        );
        state.agents.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "ambig-2222-second",
            None,
            None,
            100,
        );
        let caller = VerifiedCaller::HumanScript;
        let snapshot = state.agents.snapshot();
        let rows = snapshot.as_array().unwrap();
        let listed = list(&state, &caller, rows, true, false, None, 50);
        let invalid_row = listed["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["sessionId"] == "dev-relay:12345678")
            .expect("dev-relay session row");
        assert!(
            invalid_row.get("ref").is_none(),
            "invalid sessionId must not emit a broken ref: {invalid_row}"
        );

        // Live ambiguous prefix fails closed in history resolution.
        let ambig_err = resolve_history_session(&state, "claude:ambig").unwrap_err();
        assert_eq!(ambig_err["ok"], false);
        assert_eq!(ambig_err["code"], "ambiguousTarget");

        // Evicted session only present in collab_audit resolves via ref link prefix.
        let evicted_id = "0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b";
        let audit_row: crate::agents::collab::PeerAuditEntry = serde_json::from_value(json!({
            "id": "aud-1",
            "at": 100,
            "fromLabel": "parent",
            "fromKind": "codex",
            "fromSessionId": "parent-0001",
            "toKind": "codex",
            "toSessionId": evicted_id,
            "action": "send",
            "summary": "run tests",
            "outcome": "delivered"
        }))
        .unwrap();
        state.collab_audit.append(audit_row).unwrap();
        let ref_link = "[Worker](askhuman://agent/codex:0195a1b2-3c4d-7e8f)";
        assert_eq!(
            resolve_history_session(&state, ref_link).unwrap(),
            evicted_id
        );

        // Second evicted audit session with colliding prefix causes fail-closed ambiguity.
        let audit_row2: crate::agents::collab::PeerAuditEntry = serde_json::from_value(json!({
            "id": "aud-2",
            "at": 101,
            "fromLabel": "parent",
            "fromKind": "codex",
            "fromSessionId": "parent-0001",
            "toKind": "codex",
            "toSessionId": "0195a1b2-3c4d-7e8f-9999-ffffffffffff",
            "action": "send",
            "summary": "run tests 2",
            "outcome": "delivered"
        }))
        .unwrap();
        state.collab_audit.append(audit_row2).unwrap();
        let evicted_ambig = resolve_history_session(&state, ref_link).unwrap_err();
        assert_eq!(evicted_ambig["ok"], false);
        assert_eq!(evicted_ambig["code"], "ambiguousTarget");
    }

    #[tokio::test]
    async fn ended_send_resolves_ended_records_and_wakes_native_channels() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        end_session(&state, AgentKind::Cursor, "ended-cursor-001", None);
        end_session(&state, AgentKind::Antigravity, "ended-ag-app-001", None);
        end_session(&state, AgentKind::Dsh, "ended-dsh-001", None);
        end_session(&state, AgentKind::Pi, "ended-pi-001", None);
        for (kind, sid) in [
            (AgentKind::Cursor, "ended-cursor-001"),
            (AgentKind::Antigravity, "ended-ag-app-001"),
            (AgentKind::Dsh, "ended-dsh-001"),
            (AgentKind::Pi, "ended-pi-001"),
        ] {
            assert!(!state.agents.has_active_session(kind, sid));
            assert!(state.agents.ended_session_ids().iter().any(|id| id == sid));
        }

        let snapshot = state.agents.snapshot();
        let rows = snapshot.as_array().unwrap();
        let by_kind_id = resolve_target(rows, "cursor:ended-cursor-001").unwrap();
        let by_prefix = resolve_target(rows, "ended-cur").unwrap();
        assert_eq!(by_kind_id["sessionId"], "ended-cursor-001");
        assert_eq!(by_kind_id["state"], "ended");
        assert_eq!(by_prefix["sessionId"], "ended-cursor-001");

        let mut cfg = AppConfig::default();
        cfg.agent_collaboration.default_policy = CollabPolicy::Allow;
        let caller = VerifiedCaller::Agent {
            kind: AgentKind::Claude,
            session_id: "lead-1".into(),
            title: Some("Lead".into()),
        };
        let chats = FakeEndedChats {
            state: Some(state.clone()),
            cursor_ready: true,
            ag_ls_ready: true,
            dsh_ready: true,
            pi_ready: true,
            ..Default::default()
        };

        // --no-wake still rejects resumable ended sessions with notWorking.
        let no_wake = send_with(
            &state,
            &cfg,
            &caller,
            by_prefix,
            CollabAction::Send {
                target: "ended-cur".into(),
                message: "do not wake".into(),
                attachments: vec![],
                no_wake: true,
                idle_only: false,
                dry_run: false,
            },
            chats.clone(),
        )
        .await
        .unwrap();
        assert_eq!(no_wake["ok"], false);
        assert_eq!(no_wake["code"], "notWorking");
        assert!(chats.sent.lock().unwrap().is_empty());

        for (target, expected_transport, idle_only) in [
            ("ended-cur", "cursorDesktop", true),
            ("antigravity:ended-ag-app-001", "antigravityLs", false),
            ("dsh:ended-dsh-001", "dshHost", false),
            ("pi:ended-pi-001", "piControl", false),
        ] {
            let row = resolve_target(rows, target).unwrap();
            let plan = send_with(
                &state,
                &cfg,
                &caller,
                row,
                CollabAction::Send {
                    target: target.into(),
                    message: format!("wake {target}"),
                    attachments: vec![],
                    no_wake: false,
                    idle_only,
                    dry_run: true,
                },
                chats.clone(),
            )
            .await
            .unwrap();
            assert_eq!(plan["ok"], true, "{target}");
            assert_eq!(plan["quiescence"], "ended", "{target}");
            assert_eq!(plan["reason"], Value::Null, "{target}");
            assert_eq!(plan["transport"], expected_transport, "{target}");
            assert_eq!(plan["wouldWake"], true, "{target}");
            assert_eq!(plan["requiresApproval"], false, "{target}");

            let sent = send_with(
                &state,
                &cfg,
                &caller,
                row,
                CollabAction::Send {
                    target: target.into(),
                    message: format!("wake {target}"),
                    attachments: vec![],
                    no_wake: false,
                    idle_only,
                    dry_run: false,
                },
                chats.clone(),
            )
            .await
            .unwrap();
            assert_eq!(sent["ok"], true, "{target}: {sent}");
            assert_eq!(sent["status"], "accepted", "{target}: {sent}");
            assert_eq!(
                sent["delivery"]["transport"], expected_transport,
                "{target}"
            );
        }
        assert_eq!(chats.sent.lock().unwrap().len(), 4);
        // Both Cursor (via Started) and DSH (via TurnStart) revived cleanly back into active sessions.
        assert!(state
            .agents
            .has_active_session(AgentKind::Cursor, "ended-cursor-001"));
        assert!(state
            .agents
            .has_active_session(AgentKind::Dsh, "ended-dsh-001"));
    }

    #[tokio::test]
    async fn ended_send_rejects_unresumable_sessions_as_session_ended_without_approval_or_budget() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        end_session(&state, AgentKind::Claude, "claude-dead", Some(1111));
        // Antigravity CLI (owner pid present, no App transcript) is never resumable after end.
        end_session(&state, AgentKind::Antigravity, "ag-cli-dead", Some(2222));
        state
            .agents
            .upsert_working(AgentKind::Codex, "codex-desk-dead", None, None);
        state
            .agents
            .set_terminal_for_test("codex-desk-dead", "codex-app");
        state.agents.apply_event(
            AgentKind::Codex,
            LifecycleEvent::SessionEnd,
            "codex-desk-dead",
            None,
            None,
            100,
        );
        end_session(&state, AgentKind::Cursor, "cursor-dead", None);
        end_session(&state, AgentKind::Dsh, "dsh-dead", None);

        let snapshot = state.agents.snapshot();
        let rows = snapshot.as_array().unwrap();
        let caller = VerifiedCaller::Agent {
            kind: AgentKind::Pi,
            session_id: "sender-1".into(),
            title: None,
        };
        let chats = FakeEndedChats {
            cursor_ready: false,
            ag_ls_ready: true, // Still blocked for CLI ended sessions.
            dsh_ready: false,
            pi_ready: false,
            ..Default::default()
        };

        for policy in [CollabPolicy::Ask, CollabPolicy::Allow] {
            let mut cfg = AppConfig::default();
            cfg.agent_collaboration.default_policy = policy;
            for (target, idle_only) in [
                ("claude:claude-dead", false),
                ("antigravity:ag-cli-dead", false),
                ("codex:codex-desk-dead", true),
                ("cursor:cursor-dead", false),
                ("dsh:dsh-dead", false),
            ] {
                let row = resolve_target(rows, target).unwrap();
                let plan = send_with(
                    &state,
                    &cfg,
                    &caller,
                    row,
                    CollabAction::Send {
                        target: target.into(),
                        message: "ping".into(),
                        attachments: vec![],
                        no_wake: false,
                        idle_only,
                        dry_run: true,
                    },
                    chats.clone(),
                )
                .await
                .unwrap();
                assert_eq!(plan["ok"], true, "{policy:?} {target}");
                assert_eq!(plan["quiescence"], "ended", "{policy:?} {target}");
                assert_eq!(plan["reason"], "sessionEnded", "{policy:?} {target}");
                assert_eq!(plan["wouldWake"], false, "{policy:?} {target}");
                assert_eq!(plan["requiresApproval"], false, "{policy:?} {target}");

                let result = send_with(
                    &state,
                    &cfg,
                    &caller,
                    row,
                    CollabAction::Send {
                        target: target.into(),
                        message: "ping".into(),
                        attachments: vec![],
                        no_wake: false,
                        idle_only,
                        dry_run: false,
                    },
                    chats.clone(),
                )
                .await
                .unwrap();
                assert_eq!(result["ok"], false, "{policy:?} {target}");
                assert_eq!(result["code"], "sessionEnded", "{policy:?} {target}");
                assert_eq!(state.registry.active_count(), 0);
            }
        }
        assert!(chats.sent.lock().unwrap().is_empty());
        // None of the unavailable sends consumed rate-limit quota.
        {
            let mut limiter = state.collab_rate_limiter.lock().unwrap();
            for _ in 0..6 {
                limiter
                    .check("pi:sender-1", "claude:claude-dead", Instant::now())
                    .unwrap();
            }
        }

        // If the native channel disappears between pre-flight and delivery, normalize code & reason.
        let mut cfg = AppConfig::default();
        cfg.agent_collaboration.default_policy = CollabPolicy::Allow;
        let race_chats = FakeEndedChats {
            cursor_ready: true,
            cursor_reject: Some("desktopDisconnected"),
            ..Default::default()
        };
        let cursor_row = resolve_target(rows, "cursor:cursor-dead").unwrap();
        let race = send_with(
            &state,
            &cfg,
            &caller,
            cursor_row,
            CollabAction::Send {
                target: "cursor:cursor-dead".into(),
                message: "late disconnect".into(),
                attachments: vec![],
                no_wake: false,
                idle_only: false,
                dry_run: false,
            },
            race_chats,
        )
        .await
        .unwrap();
        assert_eq!(race["ok"], false);
        assert_eq!(race["code"], "sessionEnded");
        assert_eq!(race["reason"], "sessionEnded");
    }

    #[tokio::test]
    async fn ended_send_respects_policy_and_preserves_control_starting() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        end_session(&state, AgentKind::Cursor, "ended-policy-1", None);
        let snapshot = state.agents.snapshot();
        let row = resolve_target(snapshot.as_array().unwrap(), "cursor:ended-policy-1").unwrap();
        let caller = VerifiedCaller::Agent {
            kind: AgentKind::Claude,
            session_id: "caller-policy".into(),
            title: Some("Lead".into()),
        };
        let chats = FakeEndedChats {
            cursor_ready: true,
            ..Default::default()
        };

        // 1. Deny blocks wake and writes a denied audit entry without sending.
        let mut cfg = AppConfig::default();
        cfg.agent_collaboration.default_policy = CollabPolicy::Deny;
        let denied = send_with(
            &state,
            &cfg,
            &caller,
            row,
            CollabAction::Send {
                target: "cursor:ended-policy-1".into(),
                message: "blocked".into(),
                attachments: vec![],
                no_wake: false,
                idle_only: false,
                dry_run: false,
            },
            chats.clone(),
        )
        .await
        .unwrap();
        assert_eq!(denied["ok"], false);
        assert_eq!(denied["code"], "policyDenied");
        assert!(chats.sent.lock().unwrap().is_empty());
        assert_eq!(
            state.collab_audit.query(Some("caller-policy"), 10).unwrap()[0].outcome,
            "denied"
        );

        // 2. Ask reports requiresApproval=true on dry-run, and runs interactive approval when a host is connected.
        cfg.agent_collaboration.default_policy = CollabPolicy::Ask;
        let plan = send_with(
            &state,
            &cfg,
            &caller,
            row,
            CollabAction::Send {
                target: "cursor:ended-policy-1".into(),
                message: "ask first".into(),
                attachments: vec![],
                no_wake: false,
                idle_only: false,
                dry_run: true,
            },
            chats.clone(),
        )
        .await
        .unwrap();
        assert_eq!(plan["policy"], "ask");
        assert_eq!(plan["reason"], Value::Null);
        assert_eq!(plan["wouldWake"], true);
        assert_eq!(plan["requiresApproval"], true);

        if super::super::has_display() {
            state.draining.store(false, Ordering::SeqCst);
            state.config.lock().unwrap().channels.popup.enabled = true;
            let lease = state.popup_inbox.lock().unwrap().start().unwrap();
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            state
                .popup_inbox
                .lock()
                .unwrap()
                .connect(&lease.token, tx)
                .unwrap();

            for (approve, comment) in [(false, Some("not now")), (true, None)] {
                let send_fut = send_with(
                    &state,
                    &cfg,
                    &caller,
                    row,
                    CollabAction::Send {
                        target: "cursor:ended-policy-1".into(),
                        message: "please resume".into(),
                        attachments: vec![],
                        no_wake: false,
                        idle_only: false,
                        dry_run: false,
                    },
                    chats.clone(),
                );
                let answer_fut = async {
                    let mut found = None;
                    for _ in 0..400 {
                        if let Some(entry) = state
                            .registry
                            .in_flight_confirm_entries()
                            .into_iter()
                            .next()
                        {
                            found = Some(entry);
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    let entry = found.expect("expected in-flight collab confirm entry");
                    assert!(
                        entry.request.title.contains("ended")
                            || entry.request.title.contains("已结束"),
                        "unexpected confirm title: {}",
                        entry.request.title
                    );
                    let idx = entry
                        .request
                        .choices
                        .iter()
                        .position(|c| {
                            c.id == if approve {
                                Approval::AllowOnce.action_id()
                            } else {
                                Approval::Deny.action_id()
                            }
                        })
                        .unwrap();
                    assert!(entry
                        .coordinator
                        .submit_wire(idx, comment.map(str::to_owned), "popup")
                        .unwrap());
                };
                let (res, ()) = tokio::join!(send_fut, answer_fut);
                let res = res.unwrap();
                if approve {
                    assert_eq!(res["ok"], true, "{res}");
                    assert_eq!(res["delivery"]["transport"], "cursorDesktop");
                } else {
                    assert_eq!(res["ok"], false, "{res}");
                    assert_eq!(res["code"], "policyDenied");
                    assert_eq!(res["reason"], "not now");
                }
            }
            assert_eq!(chats.sent.lock().unwrap().len(), 1);
        }

        // 3. An in-flight wake on an ended session preserves controlStarting instead of sessionEnded.
        end_session(&state, AgentKind::Cursor, "ended-policy-busy", None);
        let busy_snap = state.agents.snapshot();
        let busy_row =
            resolve_target(busy_snap.as_array().unwrap(), "cursor:ended-policy-busy").unwrap();
        state
            .agent_controls
            .begin(crate::agents::control::Operation {
                id: "00000000-0000-0000-0000-000000000001".into(),
                kind: AgentKind::Cursor,
                session_id: "ended-policy-busy".into(),
                phone_id: "console".into(),
                generation: None,
                text: "in flight".into(),
                files: vec![],
                expected_result_id: None,
                status: "queued".into(),
                reason: None,
                turn_id: None,
                transport: Some(crate::agents::messenger::Transport::CursorDesktop),
                wakes: true,
            })
            .unwrap();
        cfg.agent_collaboration.default_policy = CollabPolicy::Allow;
        let busy_plan = send_with(
            &state,
            &cfg,
            &caller,
            busy_row,
            CollabAction::Send {
                target: "cursor:ended-policy-busy".into(),
                message: "second wake".into(),
                attachments: vec![],
                no_wake: false,
                idle_only: false,
                dry_run: true,
            },
            chats.clone(),
        )
        .await
        .unwrap();
        assert_eq!(busy_plan["reason"], "controlStarting");
        assert_eq!(busy_plan["wouldWake"], false);

        let busy_send = send_with(
            &state,
            &cfg,
            &caller,
            busy_row,
            CollabAction::Send {
                target: "cursor:ended-policy-busy".into(),
                message: "second wake".into(),
                attachments: vec![],
                no_wake: false,
                idle_only: false,
                dry_run: false,
            },
            chats,
        )
        .await
        .unwrap();
        assert_eq!(busy_send["ok"], false);
        assert_eq!(busy_send["code"], "controlStarting");
    }
}

#[cfg(test)]
mod supervision_tests {
    use super::super::live_update::Runtime;
    use super::*;
    use crate::agents::interject::PollOutcome;
    use crate::ipc;
    #[cfg(unix)]
    use crate::ipc::ServerMsg;
    const PARENT: AgentKind = AgentKind::Claude;
    const CHILD: AgentKind = AgentKind::Pi;
    const SID: &str = "supervisor-123";

    fn fixture(dir: &std::path::Path) -> Arc<ServerState> {
        supervised_fixture(dir, PARENT)
    }

    fn supervised_fixture(dir: &std::path::Path, parent: AgentKind) -> Arc<ServerState> {
        let state = super::super::test_state(dir);
        {
            let mut cfg = state.config.lock().unwrap();
            cfg.channels.popup.enabled = false;
            cfg.agent_collaboration.enabled = Some(true);
        }
        state.draining.store(false, Ordering::SeqCst);
        state.agents.upsert_working(parent, SID, None, None);
        for id in ["first", "second"] {
            state.agents.upsert_working(CHILD, id, None, None);
            state.agents.set_supervisor(CHILD, id, parent, SID).unwrap();
        }
        state
    }

    #[tokio::test]
    async fn silent_sessions_are_visible_but_cannot_be_adopted() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let child = (CHILD, "silent".to_owned());
        state.agents.upsert_working(CHILD, &child.1, None, None);
        state.agents.set_silent(CHILD, &child.1, true);
        let snapshot = state.agents.snapshot();
        let row = snapshot
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["sessionId"] == "silent")
            .unwrap();
        assert_eq!(status(&state, row)["silent"], true);
        assert_eq!(
            gui_adopt_session(&state, CHILD, &child.1, PARENT, SID)["code"],
            "silentSession"
        );
        let cfg = state.config.lock().unwrap().clone();
        assert_eq!(
            adopt(&state, &cfg, &caller(), child).await.unwrap()["code"],
            "silentSession"
        );
        assert_eq!(state.agents.supervisor_of(CHILD, "silent"), None);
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

    #[cfg(unix)]
    fn end_session(state: &Arc<ServerState>, kind: AgentKind, id: &str, abnormal: bool) {
        assert!(state.agents.apply_event(
            kind,
            crate::agents::LifecycleEvent::SessionEnd,
            id,
            None,
            None,
            0,
        ));
        session_ended(state, kind, id, EndReason::Exit { abnormal });
    }

    #[tokio::test]
    async fn dock_status_tracks_request_routing_before_working_state() {
        use crate::integrations::rex_dock::DockStatus;
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let status =
            || rex_dock_link::status(&state, &state.agents.active_record(CHILD, "first").unwrap());
        assert_eq!(status(), DockStatus::Working);
        let (entry, _rx, supervised) = submit(&state, task("first", false));
        assert!(supervised);
        assert_eq!(status(), DockStatus::WaitingSupervisor);
        *entry.supervised_by.lock().unwrap() = None;
        assert_eq!(status(), DockStatus::WaitingHuman);
        state.registry.remove(&entry.request_id);
        assert_eq!(status(), DockStatus::Working);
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
    async fn handoff_escalates_after_five_stalled_rounds_and_approval_uses_end_option() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        for i in 1..=5 {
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
        assert!(entry.request().message.text.contains("5. fix 5"));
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
    async fn antigravity_asks_use_transcript_progress_and_fail_open_without_it() {
        use crate::agents::collab::supervision::STALL_LIMIT;
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let kind = AgentKind::Antigravity;
        let sid = uuid::Uuid::new_v4().to_string();
        state.agents.upsert_working(kind, &sid, None, None);
        state
            .agents
            .set_supervisor(kind, &sid, PARENT, SID)
            .unwrap();
        let ask = |next| {
            let mut req = task(&sid, next);
            req.agent_kind = Some(kind.as_str().into());
            submit(&state, req)
        };
        for _ in 0..7 {
            assert!(ask(false).2);
            assert!(ask(true).2);
        }

        state.activity_timeline.record(
            kind,
            &sid,
            crate::agents::LifecycleEvent::Activity,
            Some(&crate::ipc::ToolReport {
                phase: crate::ipc::ToolPhase::Pre,
                name: "Read".into(),
                object: Some("main.rs".into()),
            }),
            false,
            1,
        );
        for _ in 0..5 {
            assert!(ask(false).2);
            assert!(ask(true).2);
        }
        assert!(!ask(false).2);
        assert!(!ask(true).2);

        let path = dir
            .path()
            .join("antigravity-acp/brain")
            .join(&sid)
            .join(".system_generated/logs/transcript_full.jsonl");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = std::fs::File::create(&path).unwrap();
        state
            .agents
            .set_transcript_path(kind, &sid, path.to_string_lossy().into_owned());
        for i in 1..=11 {
            let call = if i == 6 {
                json!({"name":"view_file"})
            } else if i % 2 == 0 {
                json!({"name":"run_command","args":{"CommandLine":"env FOO=1 AskHuman ask"}})
            } else {
                json!({"name":"call_mcp_tool","args":{"ServerName":"AskHuman"}})
            };
            let step = json!({"step_index":i,"type":"PLANNER_RESPONSE","tool_calls":[call]});
            writeln!(file, "{step}").unwrap();
            assert_eq!(ask(true).2, i < 11, "handoff step {i}");
            let (entry, _, supervised) = ask(false);
            assert_eq!(supervised, i < 11, "step {i}");
            if !supervised {
                assert!(entry
                    .escalation_note
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .ends_with(STALL_LIMIT));
            }
        }
    }

    #[tokio::test]
    async fn adoption_resets_both_guards_and_preserves_pending_request_generation() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let child = (CHILD, "first".to_owned());
        let store = &state.collab_supervision;
        for _ in 0..4 {
            assert!(submit(&state, task("first", false)).2);
        }
        let (entry, _rx, supervised) = submit(&state, task("first", false));
        assert!(supervised);
        let generation = store.request_gen(&entry.request_id).unwrap();
        store.rework(&child, "fix");
        assert_eq!(
            gui_adopt_session(&state, CHILD, "first", CHILD, "second")["changed"],
            true
        );
        assert_eq!(store.rounds(&child), 0);
        assert_eq!(store.request_gen(&entry.request_id), Some(generation));
        assert_eq!(
            *entry.supervised_by.lock().unwrap(),
            Some((CHILD, "second".into()))
        );
        for _ in 0..5 {
            assert!(submit(&state, task("first", false)).2);
        }
        assert!(!submit(&state, task("first", false)).2);
    }

    #[tokio::test]
    async fn human_resolution_resets_stalled_asks_only_after_an_answer() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        for _ in 0..5 {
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
    async fn parked_antigravity_supervisor_wakes_without_creating_untagged_hook_entries() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        state.config.lock().unwrap().agent_collaboration.enabled = Some(true);
        let root = "ag-sup";
        let sup = (AgentKind::Antigravity, root.to_string());
        state
            .agents
            .upsert_working(AgentKind::Antigravity, root, None, Some("/repo".into()));
        state
            .agents
            .upsert_working(CHILD, "child-1", None, Some("/repo".into()));
        state
            .agents
            .set_supervisor(CHILD, "child-1", AgentKind::Antigravity, root)
            .unwrap();

        assert_eq!(wake_state(&state, &sup), None);

        // Parking on a background task makes the Antigravity supervisor wakeable as Parked.
        state.antigravity_trees.park_for_test(root);
        assert_eq!(wake_state(&state, &sup), Some(EffectiveState::Parked));

        // A running folded sub-agent clears parked_on_tasks (preserving WaitingChildren
        // quiescence) while keeping the paused supervisor wakeable as Parked.
        state.antigravity_trees.link(root, "sub-1");
        assert!(!state.antigravity_trees.parked_on_tasks(root));
        assert_eq!(wake_state(&state, &sup), Some(EffectiveState::Parked));
        state
            .antigravity_trees
            .record("sub-1", super::super::antigravity_tree::Seen::Final);
        assert!(state.antigravity_trees.parked_on_tasks(root));
        assert_eq!(wake_state(&state, &sup), Some(EffectiveState::Parked));

        // Queue while working. Only the later activity can start this wake.
        state
            .antigravity_trees
            .record(root, super::super::antigravity_tree::Seen::Running);
        let (_entry, _, supervised) = submit(&state, task("child-1", false));
        assert!(supervised);
        let routing = &state.collab_supervision.routing;
        assert!(state.interject.has_tagged_notice(root, INBOX_TAG));
        assert!(routing.lock().unwrap().in_flight.is_empty());
        state.antigravity_trees.park_for_test(root);
        observe_lifecycle(
            &state,
            AgentKind::Antigravity,
            root,
            crate::agents::LifecycleEvent::Activity,
            false,
        );
        assert!(routing.lock().unwrap().in_flight.contains(&sup));
        state.collab_notify.notified().await;
        assert_eq!(routing.lock().unwrap().retries[&sup].attempts, 1);
        assert_eq!(state.interject.pending_count(root), 0);
        assert!(state.interject.has_tagged_notice(root, INBOX_TAG));

        assert!(state.agents.force_idle(root));
        assert_eq!(wake_state(&state, &sup), Some(EffectiveState::Parked));
        state
            .antigravity_trees
            .record(root, super::super::antigravity_tree::Seen::Final);
        assert_eq!(wake_state(&state, &sup), Some(EffectiveState::Idle));
    }

    #[tokio::test]
    async fn antigravity_supervisor_paused_on_running_subagent_wakes_as_parked_while_quiescence_waits_children(
    ) {
        use crate::agents::result::{TurnOutcome, TurnResult};
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        state.config.lock().unwrap().agent_collaboration.enabled = Some(true);
        let root = "ag-sub-sup";
        let sup = (AgentKind::Antigravity, root.to_string());
        state
            .agents
            .upsert_working(AgentKind::Antigravity, root, None, Some("/repo".into()));
        state
            .agents
            .upsert_working(CHILD, "ext-child-1", None, Some("/repo".into()));
        state
            .agents
            .set_supervisor(CHILD, "ext-child-1", AgentKind::Antigravity, root)
            .unwrap();

        // Pause root while waiting on a built-in sub-agent with no background tasks.
        state.antigravity_trees.link(root, "builtin-sub-1");
        state.antigravity_trees.record(
            root,
            super::super::antigravity_tree::Seen::Waiting(TurnResult {
                notify: None,
                id: String::new(),
                outcome: TurnOutcome::Completed,
                source: Some("hook".into()),
                turn_id: None,
                reason: None,
                summary: None,
                at: 0,
            }),
        );
        assert!(state.antigravity_trees.has_running_descendants(root));
        assert!(!state.antigravity_trees.parked_on_tasks(root));
        assert_eq!(wake_state(&state, &sup), Some(EffectiveState::Parked));

        let row = json!({"kind": "antigravity", "sessionId": root, "state": "working"});
        assert_eq!(quiescence(&state, &row), Quiescence::WaitingChildren);

        let (_entry, _, supervised) = submit(&state, task("ext-child-1", false));
        assert!(supervised);
        let routing = &state.collab_supervision.routing;
        assert!(routing.lock().unwrap().in_flight.contains(&sup));
        state.collab_notify.notified().await;
        assert_eq!(routing.lock().unwrap().retries[&sup].attempts, 1);
    }

    #[test]
    fn long_background_task_exempts_only_the_parked_supervisor_from_the_backstop() {
        use crate::agents::{registry::WORKING_BACKSTOP_SECS, LifecycleEvent};
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let kind = AgentKind::Antigravity;
        for id in ["parked", "working"] {
            state.agents.apply_event(
                kind,
                LifecycleEvent::TurnStart,
                id,
                None,
                None,
                super::super::now_secs() - 45 * 60,
            );
        }
        state.antigravity_trees.park_for_test("parked");
        assert!(state
            .agents
            .refresh_by_session_ids(&state.antigravity_trees.parked_session_ids()));
        assert!(state.agents.working_backstop_sweep(WORKING_BACKSTOP_SECS));
        assert!(state.agents.session_working(kind, "parked"));
        assert!(!state.agents.session_working(kind, "working"));
    }

    #[tokio::test]
    async fn turn_end_wakes_immediately_after_a_rejected_parked_wake() {
        use crate::agents::LifecycleEvent;
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let sup = (AgentKind::Antigravity, "parked".to_owned());
        state.agents.upsert_working(sup.0, &sup.1, None, None);
        state
            .agents
            .set_supervisor(CHILD, "first", sup.0, &sup.1)
            .unwrap();
        let (_entry, _, _) = submit(&state, task("first", false));
        state.antigravity_trees.park_for_test(&sup.1);
        let wake = take_wake(&state, &sup).unwrap();
        assert_eq!(wake.expected, EffectiveState::Parked);
        let routing = &state.collab_supervision.routing;
        {
            let mut routing = routing.lock().unwrap();
            finish_wake(
                &state,
                &mut routing,
                &sup,
                wake.removed_gen,
                &DeliveryOutcome::rejected("nativeUnavailable"),
            );
            assert!(routing.retries[&sup].next_at > Instant::now());
        }
        state
            .antigravity_trees
            .record(&sup.1, super::super::antigravity_tree::Seen::Final);
        state
            .agents
            .apply_event(sup.0, LifecycleEvent::TurnEnd, &sup.1, None, None, 0);
        assert_eq!(wake_state(&state, &sup), Some(EffectiveState::Idle));
        observe_lifecycle(&state, sup.0, &sup.1, LifecycleEvent::TurnEnd, false);
        assert!(routing.lock().unwrap().in_flight.contains(&sup));
        state.collab_notify.notified().await;
        assert_eq!(routing.lock().unwrap().retries[&sup].attempts, 2);
    }

    #[tokio::test]
    async fn state_changed_rejection_retries_immediately_when_supervisor_becomes_idle() {
        use crate::agents::LifecycleEvent;
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let sup = (AgentKind::Antigravity, "parked-race".to_owned());
        state.agents.upsert_working(sup.0, &sup.1, None, None);
        state
            .agents
            .set_supervisor(CHILD, "first", sup.0, &sup.1)
            .unwrap();
        let (_entry, _, _) = submit(&state, task("first", false));
        state.antigravity_trees.park_for_test(&sup.1);

        // Seed an earlier unrelated transport failure (attempts == 1) to verify immediate
        // state-transition retries are independent of historical transport backoffs.
        let routing = &state.collab_supervision.routing;
        {
            let mut r = routing.lock().unwrap();
            r.retry(&sup, false);
            assert_eq!(r.retries[&sup].attempts, 1);
        }

        let gate = state.agent_controls.send_gate.lock().await;
        let wake = take_wake(&state, &sup).unwrap();
        assert_eq!(wake.expected, EffectiveState::Parked);
        assert!(!state.interject.has_tagged_notice(&sup.1, INBOX_TAG));

        // Supervisor transitions to Idle while the Parked wake is in flight; TurnEnd sees no pointer.
        state
            .antigravity_trees
            .record(&sup.1, super::super::antigravity_tree::Seen::Final);
        state
            .agents
            .apply_event(sup.0, LifecycleEvent::TurnEnd, &sup.1, None, None, 0);
        observe_lifecycle(&state, sup.0, &sup.1, LifecycleEvent::TurnEnd, false);
        assert_eq!(wake_state(&state, &sup), Some(EffectiveState::Idle));

        // Delivering the stale Parked wake fails with stateChanged.
        let outcome = agent_control::deliver_agent_message(
            &state,
            &wake.request,
            wake.expected,
            agent_control::ExpectedTurn::default(),
            gate,
        )
        .await;
        assert_eq!(outcome, DeliveryOutcome::rejected("stateChanged"));

        // Production completion path retries immediately despite historical attempts == 1.
        {
            let mut r = routing.lock().unwrap();
            complete_wake_under_routing(&state, &mut r, &sup, "retry", &wake, &outcome);
            assert!(state.interject.has_tagged_notice(&sup.1, INBOX_TAG));
            assert_eq!(r.retries[&sup].attempts, 2);
            assert!(r.in_flight.contains(&sup));
        }
        state.collab_notify.notified().await;
        assert_eq!(routing.lock().unwrap().retries[&sup].attempts, 3);

        // A second stateChanged rejection under trigger="stateChanged" must NOT spin immediately.
        {
            let mut r = routing.lock().unwrap();
            complete_wake_under_routing(&state, &mut r, &sup, "stateChanged", &wake, &outcome);
            assert!(!r.in_flight.contains(&sup));
        }
    }

    #[tokio::test]
    async fn explicit_force_close_retires_antigravity_tree_and_prevents_sweep_revival() {
        use crate::agents::collab::close_coord::CloseTrigger;
        use crate::agents::result::{TurnOutcome, TurnResult};
        use crate::integrations::terminal_close::CloseOutcome;

        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let root = "force-closed-agy";
        state
            .agents
            .upsert_working(AgentKind::Antigravity, root, Some(4242), None);
        let process_gen = state
            .agents
            .active_record(AgentKind::Antigravity, root)
            .unwrap()
            .process_gen;
        state.antigravity_trees.link(root, "builtin-sub-1");
        state.antigravity_trees.record(
            root,
            super::super::antigravity_tree::Seen::Waiting(TurnResult {
                notify: None,
                id: String::new(),
                outcome: TurnOutcome::Completed,
                source: Some("hook".into()),
                turn_id: None,
                reason: None,
                summary: None,
                at: 0,
            }),
        );
        assert!(state.antigravity_trees.parked_for_wakeup(root));

        let closed = CloseOutcome {
            accepted: true,
            indeterminate: false,
            process_closed: true,
            pane_closed: false,
            stage_used: crate::integrations::terminal_close::CloseStage::WrapperSocket,
            detail: None,
        };
        assert!(converge_ended_session(
            &state,
            AgentKind::Antigravity,
            root,
            process_gen,
            CloseTrigger::ExplicitHuman,
            true,
            &closed,
        ));
        assert!(!state
            .agents
            .has_active_session(AgentKind::Antigravity, root));
        assert!(!state.antigravity_trees.is_paused(root));
        assert!(!state.antigravity_trees.has_running_descendants(root));
        assert!(state.antigravity_trees.is_child("builtin-sub-1"));

        // Sweeping or an already-dispatched deferred completion racing force-close must never
        // revive the force-closed session (validated atomically under the routing lock).
        state
            .antigravity_trees
            .record("builtin-sub-1", super::super::antigravity_tree::Seen::Final);
        super::super::antigravity_tree::sweep(&state);
        let late_obs = crate::agents::result::Observation {
            result: Some(TurnResult {
                notify: None,
                id: String::new(),
                outcome: TurnOutcome::Completed,
                source: Some("hook".into()),
                turn_id: None,
                reason: None,
                summary: None,
                at: 0,
            }),
            ..Default::default()
        };
        agent_control::apply_if_active(
            &state,
            AgentKind::Antigravity,
            root,
            crate::agents::LifecycleEvent::TurnEnd,
            late_obs,
            None,
        );
        assert!(!state
            .agents
            .has_active_session(AgentKind::Antigravity, root));
    }

    #[tokio::test]
    async fn manual_turn_start_does_not_consume_an_in_flight_inbox_wake() {
        use crate::agents::LifecycleEvent;
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let sup = caller().session().unwrap();
        let (_entry, _, _) = submit(&state, task("first", false));
        assert!(state.agents.force_idle(SID));
        let wake = take_wake(&state, &sup).unwrap();
        assert_eq!(wake.expected, EffectiveState::Idle);
        assert!(!state.interject.has_tagged_notice(SID, INBOX_TAG));

        state
            .agents
            .apply_event(PARENT, LifecycleEvent::TurnStart, SID, None, None, 0);
        observe_lifecycle(&state, PARENT, SID, LifecycleEvent::TurnStart, false);
        finish_wake(
            &state,
            &mut state.collab_supervision.routing.lock().unwrap(),
            &sup,
            wake.removed_gen,
            &DeliveryOutcome::rejected("stateChanged"),
        );
        assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
    }

    #[tokio::test]
    async fn handoff_freezes_wakes_waiting_for_the_gate_and_resumes_on_abort() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let (_entry, _, _) = submit(&state, task("first", false));
        assert!(state.agents.force_idle(SID));
        let gate = state.agent_controls.send_gate.lock().await;
        sweep_pending_wakes(&state);
        freeze_wakes(&state);
        assert!(!wakes_settled(&state));
        drop(gate);
        while !wakes_settled(&state) {
            tokio::task::yield_now().await;
        }
        assert!(state
            .collab_supervision
            .routing
            .lock()
            .unwrap()
            .retries
            .is_empty());
        assert_eq!(pending_pointers(&state), HashSet::from([SID.to_owned()]));
        sweep_pending_wakes(&state);
        assert!(wakes_settled(&state));

        unfreeze_wakes(&state);
        sweep_pending_wakes(&state);
        assert!(!wakes_settled(&state));
        state.collab_notify.notified().await;
        assert!(wakes_settled(&state));
        assert!(state
            .collab_supervision
            .routing
            .lock()
            .unwrap()
            .retries
            .contains_key(&caller().session().unwrap()));
    }

    #[tokio::test]
    async fn rejected_in_flight_wake_only_restores_items_arriving_after_an_inbox_read() {
        for new_ask in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            let sup = caller().session().unwrap();
            let (first, _, _) = submit(&state, task("first", false));
            state.agents.force_idle(SID);
            let routing = &state.collab_supervision.routing;
            routing.lock().unwrap().in_flight.insert(sup.clone());
            let wake = take_wake(&state, &sup).unwrap();
            assert!(!state.interject.has_tagged_notice(SID, INBOX_TAG));
            assert_eq!(
                inbox(&state, &caller(), None, false, false)["items"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
            assert!(!first.coordinator.is_finalizing());
            let _second = new_ask.then(|| submit(&state, task("second", false)));
            let mut routing = routing.lock().unwrap();
            routing.in_flight.remove(&sup);
            finish_wake(
                &state,
                &mut routing,
                &sup,
                wake.removed_gen,
                &DeliveryOutcome::rejected("nativeUnavailable"),
            );
            assert_eq!(state.interject.has_tagged_notice(SID, INBOX_TAG), new_ask);
            assert_eq!(routing.retries.contains_key(&sup), new_ask);
        }
    }

    fn handoff_fixture(dir: &std::path::Path) -> Arc<ServerState> {
        let state = fixture(dir);
        for (child, sup) in [("first", "pending"), ("second", "read")] {
            state
                .agents
                .upsert_working(AgentKind::Antigravity, sup, None, None);
            state
                .agents
                .set_supervisor(CHILD, child, AgentKind::Antigravity, sup)
                .unwrap();
        }
        state
    }

    #[tokio::test]
    async fn handoff_restores_notices_and_wakes_only_the_undelivered_inbox() {
        let dir = tempfile::tempdir().unwrap();
        let previous = handoff_fixture(dir.path());
        freeze_wakes(&previous);
        for id in ["pending", "read"] {
            previous.antigravity_trees.park_for_test(id);
        }
        assert!(child_note(&previous, &task("first", false), "note-1"));
        assert!(turn_ended(&previous, CHILD, "second", false));
        let PollOutcome::Message { delivery, .. } = previous.interject.poll("read") else {
            panic!("missing turn-end pointer");
        };
        hook_consumed(&previous, AgentKind::Antigravity, "read", delivery);
        assert!(wakes_settled(&previous));
        let pending = HashSet::from(["pending".to_owned()]);
        assert_eq!(pending_pointers(&previous), pending);

        let state = handoff_fixture(dir.path());
        let runtime =
            Runtime::open_at(&dir.path().join("requests.sqlite3"), &state.registry).unwrap();
        runtime.checkpoint_handoff_state(&previous).unwrap();
        let _gate = state.agent_controls.send_gate.lock().await;
        runtime.restore(&state).await.unwrap();

        assert!(state.registry.in_flight_entries().is_empty());
        let sup = (AgentKind::Antigravity, "pending".into());
        assert_eq!(wake_state(&state, &sup), Some(EffectiveState::Parked));
        let notices = state.collab_supervision.notices(&sup);
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].id, "note-1");
        assert_eq!(notices[0].kind, NoticeKind::ChildNote);
        assert_eq!(
            state.collab_supervision.notices(&(sup.0, "read".into()))[0].kind,
            NoticeKind::TurnEnd
        );
        assert_eq!(pending_pointers(&state), pending);
        assert_eq!(
            state.collab_supervision.routing.lock().unwrap().in_flight,
            HashSet::from([sup])
        );
        assert_eq!(
            runtime
                .store
                .metadata::<Value>("collab_notices_checkpoint")
                .unwrap(),
            Some(Value::Null)
        );
    }

    #[tokio::test]
    async fn background_restore_skips_notices_drained_after_startup() {
        let dir = tempfile::tempdir().unwrap();
        let previous = fixture(dir.path());
        assert!(turn_ended(&previous, CHILD, "first", false));
        let state = fixture(dir.path());
        assert!(state.agents.force_idle(SID));
        let runtime =
            Runtime::open_at(&dir.path().join("requests.sqlite3"), &state.registry).unwrap();
        runtime.checkpoint_handoff_state(&previous).unwrap();
        runtime.restore_handoff_state(&state).unwrap();
        assert_eq!(
            inbox(&state, &caller(), None, false, false)["notices"][0]["kind"],
            "turnEnd"
        );

        runtime.restore(&state).await.unwrap();
        assert!(checkpoint_notices(&state).is_empty());
        assert!(pending_pointers(&state).is_empty());
        assert!(wakes_settled(&state));
    }

    #[test]
    fn discarded_handoff_clears_the_notice_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        assert!(child_note(&state, &task("first", false), "note-1"));
        let runtime =
            Runtime::open_at(&dir.path().join("requests.sqlite3"), &state.registry).unwrap();
        runtime.checkpoint_handoff_state(&state).unwrap();
        runtime.discard_handoff_checkpoints();
        assert_eq!(
            runtime
                .store
                .metadata::<Value>("collab_notices_checkpoint")
                .unwrap(),
            Some(Value::Null)
        );
    }

    #[tokio::test]
    async fn handoff_only_reannounces_supervisors_with_an_undelivered_pointer() {
        use crate::daemon::recovery::{Call, Request, RequestContext, Task};
        let dir = tempfile::tempdir().unwrap();
        let previous = handoff_fixture(dir.path());
        let state = handoff_fixture(dir.path());
        let runtime =
            Runtime::open_at(&dir.path().join("requests.sqlite3"), &state.registry).unwrap();
        for child in ["first", "second"] {
            let call = Call::new();
            let task = task(child, false);
            let request = Request {
                id: call.id.clone(),
                task: Task::Ask(Box::new(task.clone())),
                show: None,
                created_at_ms: now_ms(),
            };
            runtime.store.accept(&request, &call, child).unwrap();
            let context = RequestContext::new(runtime.store.clone(), call.id, false);
            let (entry, _, supervised) =
                register_ask(&previous, task, None, None, Some(context), false).unwrap();
            assert!(supervised);
            announce_request(&previous, &entry, false);
        }
        let reader = VerifiedCaller::Agent {
            kind: AgentKind::Antigravity,
            session_id: "read".into(),
            title: None,
        };
        inbox(&previous, &reader, None, false, false);
        for id in ["pending", "read"] {
            previous.antigravity_trees.park_for_test(id);
        }
        let pending = pending_pointers(&previous);
        assert_eq!(pending, HashSet::from(["pending".to_owned()]));
        runtime.checkpoint_handoff_state(&previous).unwrap();

        let gate = state.agent_controls.send_gate.lock().await;
        runtime.restore(&state).await.unwrap();
        for id in ["pending", "read"] {
            assert!(state.antigravity_trees.parked_on_tasks(id));
            assert_eq!(
                state
                    .registry
                    .supervised_requests_for(AgentKind::Antigravity, id)
                    .len(),
                1
            );
        }
        assert_eq!(pending_pointers(&state), pending);
        {
            let routing = state.collab_supervision.routing.lock().unwrap();
            assert!(!routing.defer_restore_pointers);
            assert_eq!(
                routing.in_flight,
                HashSet::from([(AgentKind::Antigravity, "pending".into())])
            );
        }
        assert_eq!(
            runtime
                .store
                .metadata::<Value>("collab_pending_pointers")
                .unwrap(),
            Some(Value::Null)
        );
        drop(gate);
        runtime.release_workers();
    }

    #[tokio::test]
    async fn handoff_coalesces_asks_after_restoring_the_supervisors_own_human_wait() {
        use crate::daemon::recovery::{Call, Request, RequestContext, Store, Task};
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let store = Arc::new(Store::open(&dir.path().join("requests.sqlite3")).unwrap());
        state.agents.upsert_working(PARENT, "waiting", None, None);
        state.agents.upsert_working(CHILD, "third", None, None);
        state
            .agents
            .set_supervisor(CHILD, "third", PARENT, "waiting")
            .unwrap();
        state.agents.upsert_working(PARENT, "read", None, None);
        state.agents.upsert_working(CHILD, "fourth", None, None);
        state
            .agents
            .set_supervisor(CHILD, "fourth", PARENT, "read")
            .unwrap();
        assert!(state.agents.force_idle(SID));
        assert!(state.agents.force_idle("waiting"));
        assert!(state.agents.force_idle("read"));

        let deferred = defer_restore_pointers(&state);
        for id in ["first", "second", "third", "fourth", "waiting"] {
            let call = Call::new();
            let mut ask = task(id, false);
            let human = id == "waiting";
            if human {
                ask.agent_kind = Some(PARENT.as_str().into());
            }
            let request = Request {
                id: call.id.clone(),
                task: Task::Ask(Box::new(ask.clone())),
                show: None,
                created_at_ms: now_ms(),
            };
            store.accept(&request, &call, id).unwrap();
            store
                .checkpoint(&call.id, "supervision", &json!({"human": human}))
                .unwrap();
            let context = RequestContext::new(store.clone(), call.id, true);
            let (entry, _, supervised) =
                register_ask(&state, ask, None, None, Some(context), true).unwrap();
            assert_eq!(supervised, !human);
            if supervised {
                announce_request(&state, &entry, true);
            }
        }
        assert_eq!(
            inbox(
                &state,
                &VerifiedCaller::Agent {
                    kind: PARENT,
                    session_id: "read".into(),
                    title: None,
                },
                None,
                false,
                false,
            )["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(wakes_settled(&state));
        assert!(pending_pointers(&state).is_empty());
        assert!(state.registry.waiting_for_session("waiting"));
        let start_gen = deferred.start_gen();
        drop(deferred);
        finish_restore_handoff(
            &state,
            HashSet::from([SID.into(), "waiting".into(), "read".into()]),
            start_gen,
        );
        let routing = state.collab_supervision.routing.lock().unwrap();
        assert_eq!(
            routing.in_flight,
            HashSet::from([caller().session().unwrap()])
        );
        assert!(state.interject.has_tagged_notice("waiting", INBOX_TAG));
        assert!(!state.interject.has_tagged_notice("read", INBOX_TAG));
        let PollOutcome::Message { delivery, .. } = state.interject.poll(SID) else {
            panic!("missing restored pointer");
        };
        assert_eq!(delivery.interjections().len(), 1);
        assert!(delivery.text.contains("2 pending"));
        assert!(delivery.text.contains("pi:first") && delivery.text.contains("pi:second"));
    }

    #[tokio::test]
    async fn definite_rejections_back_off_and_only_due_tagged_wakes_are_retried() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let sup = caller().session().unwrap();
        let (_entry, _, _) = submit(&state, task("first", false));
        assert!(state.agents.force_idle(SID));
        let routing = &state.collab_supervision.routing;
        let rejected = DeliveryOutcome::rejected("nativeUnavailable");
        {
            let mut routing = routing.lock().unwrap();
            for seconds in [15, 30, 60, 60] {
                assert!(state.interject.remove_tagged_notice(SID, INBOX_TAG));
                let before = Instant::now();
                let removed_gen = routing.seq;
                finish_wake(&state, &mut routing, &sup, removed_gen, &rejected);
                let retry = &routing.retries[&sup];
                let delay = Duration::from_secs(seconds);
                assert!(!retry.waiting_control);
                assert!(retry.next_at >= before + delay);
                assert!(retry.next_at <= Instant::now() + delay);
                assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
            }
        }
        sweep_pending_wakes(&state);
        assert!(routing.lock().unwrap().in_flight.is_empty());
        routing
            .lock()
            .unwrap()
            .retries
            .get_mut(&sup)
            .unwrap()
            .next_at = Instant::now();
        sweep_pending_wakes(&state);
        sweep_pending_wakes(&state);
        assert!(routing.lock().unwrap().in_flight.contains(&sup));
        state.collab_notify.notified().await;
        assert!(routing.lock().unwrap().in_flight.is_empty());
        assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
        let PollOutcome::Message { delivery, .. } = state.interject.poll(SID) else {
            panic!()
        };
        hook_consumed(&state, PARENT, SID, delivery);
        assert!(routing.lock().unwrap().retries.is_empty());
        sweep_pending_wakes(&state);
        assert!(routing.lock().unwrap().in_flight.is_empty());
    }

    #[tokio::test]
    async fn submitted_or_uncertain_wakes_never_recreate_a_pointer_for_a_pending_ask() {
        use crate::agents::messenger::DeliveryTier::NativeProtocol;
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let sup = caller().session().unwrap();
        let (_entry, _, _) = submit(&state, task("first", false));
        assert!(state.agents.force_idle(SID));
        let routing = &state.collab_supervision.routing;
        let transport = "antigravityLs";
        for outcome in [
            DeliveryOutcome::Delivered {
                woke: false,
                tier: NativeProtocol,
                transport,
                started_control: None,
            },
            DeliveryOutcome::NativeQueued {
                woke: false,
                tier: NativeProtocol,
                transport,
            },
            DeliveryOutcome::Unknown {
                tier: NativeProtocol,
                transport,
            },
            DeliveryOutcome::rejected("terminalLeftover"),
        ] {
            {
                let mut routing = routing.lock().unwrap();
                routing.retry(&sup, true);
                assert_eq!(queue_pointer(&state, &sup), Some(1));
                assert!(state.interject.remove_tagged_notice(SID, INBOX_TAG));
                let removed_gen = routing.seq;
                finish_wake(&state, &mut routing, &sup, removed_gen, &outcome);
                assert!(routing.retries.is_empty());
            }
            assert!(!state.interject.has_tagged_notice(SID, INBOX_TAG));
            control_operation_finished(&state, sup.0, SID);
            sweep_pending_wakes(&state);
            assert!(routing.lock().unwrap().in_flight.is_empty());
        }
    }

    #[tokio::test]
    async fn sweep_wakes_a_pointer_that_became_eligible_without_another_hook() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let sup = caller().session().unwrap();
        let (_entry, _, _) = submit(&state, task("first", false));
        let routing = &state.collab_supervision.routing;
        sweep_pending_wakes(&state);
        assert!(routing.lock().unwrap().in_flight.is_empty());
        assert!(state.agents.force_idle(SID));
        sweep_pending_wakes(&state);
        assert!(routing.lock().unwrap().in_flight.contains(&sup));
        state.collab_notify.notified().await;
        assert_eq!(routing.lock().unwrap().retries[&sup].attempts, 1);
        observe_lifecycle(
            &state,
            PARENT,
            SID,
            crate::agents::LifecycleEvent::TurnStart,
            false,
        );
        assert!(routing.lock().unwrap().retries.is_empty());
    }

    fn supervisor_stop(kind: AgentKind) -> TaskRequest {
        let mut stop = task(SID, false);
        stop.agent_kind = Some(kind.as_str().into());
        stop.stop_confirmation = true;
        stop.stop_interject = true;
        stop
    }

    #[tokio::test]
    async fn wakeable_stop_releases_or_answers_immediately_while_children_work() {
        use futures_util::FutureExt;
        let chats = agent_control::tests::wake_chats();
        for kind in [AgentKind::Antigravity, AgentKind::Codex] {
            let dir = tempfile::tempdir().unwrap();
            let state = supervised_fixture(dir.path(), kind);
            let sup = (kind, SID.to_owned());
            let stop = supervisor_stop(kind);
            assert!(defer_stop(&state, &stop));
            let decide = || {
                stop_decision_with(&state, &stop, &chats)
                    .now_or_never()
                    .unwrap()
                    .stdout()
                    .to_owned()
            };
            assert_eq!(decide(), json!({"action":"cancel"}).to_string());
            assert!(!state
                .collab_supervision
                .routing
                .lock()
                .unwrap()
                .is_stop_held(&sup));
            let row = json!({"kind":kind,"sessionId":SID,"state":"working"});
            assert_eq!(quiescence(&state, &row), Quiescence::WaitingChildren);

            assert!(child_note(&state, &task("first", false), "note"));
            assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
            let pointer = format_inbox_pointer(&pointer_items(&state, &sup));
            assert_eq!(
                serde_json::from_str::<Value>(&decide()).unwrap(),
                json!({"action":"answer","answers":[{"user_input":pointer}]})
            );
            assert!(!state.interject.has_tagged_notice(SID, INBOX_TAG));
        }
    }

    #[tokio::test]
    async fn antigravity_stop_never_enters_fallback_hold_even_without_wake_transport() {
        use futures_util::FutureExt;
        let dir = tempfile::tempdir().unwrap();
        let kind = AgentKind::Antigravity;
        let state = supervised_fixture(dir.path(), kind);
        let sup = (kind, SID.to_owned());
        let stop = supervisor_stop(kind);
        let chats = agent_control::tests::unavailable_chats();
        assert_eq!(
            agent_control::can_wake_when_idle(&state, kind, SID, &chats),
            Err("idleUnsupported")
        );
        let decide = || {
            let response = stop_decision_with(&state, &stop, &chats)
                .now_or_never()
                .unwrap();
            serde_json::from_str::<Value>(response.stdout()).unwrap()
        };
        assert_eq!(decide(), json!({"action":"cancel"}));
        let routing = &state.collab_supervision.routing;
        assert!(!routing.lock().unwrap().is_stop_held(&sup));

        // Older Stop hooks (without stop_interject) must leave queued interjections untouched.
        let mut legacy_stop = stop.clone();
        legacy_stop.stop_interject = false;
        state.interject.submit(SID, "queued before release", vec![]);
        assert_eq!(
            stop_decision_with(&state, &legacy_stop, &chats)
                .now_or_never()
                .unwrap()
                .stdout(),
            json!({"action":"cancel"}).to_string()
        );
        assert_eq!(state.interject.pending_count(SID), 1);

        // A current Stop hook drains the queued interjection instead of stranding it at idle.
        let interject = decide();
        assert_eq!(interject["action"], "interject");
        assert_eq!(
            interject["interjections"][0]["message"],
            "queued before release"
        );
        assert_eq!(state.interject.pending_count(SID), 0);

        assert!(child_note(&state, &task("first", false), "note"));
        let pointer = format_inbox_pointer(&pointer_items(&state, &sup));
        assert_eq!(
            decide(),
            json!({"action":"answer","answers":[{"user_input":pointer}]})
        );
        assert!(!routing.lock().unwrap().is_stop_held(&sup));
    }

    #[tokio::test]
    async fn turn_end_wakes_a_pointer_queued_after_stop_while_children_work() {
        use futures_util::FutureExt;
        let dir = tempfile::tempdir().unwrap();
        let kind = AgentKind::Antigravity;
        let state = supervised_fixture(dir.path(), kind);
        let sup = (kind, SID.to_owned());
        let stop = supervisor_stop(kind);
        let chats = agent_control::tests::wake_chats();
        assert_eq!(
            stop_decision_with(&state, &stop, &chats)
                .now_or_never()
                .unwrap()
                .stdout(),
            json!({"action":"cancel"}).to_string()
        );
        let _gate = state.agent_controls.send_gate.lock().await;
        let in_flight = || {
            state
                .collab_supervision
                .routing
                .lock()
                .unwrap()
                .in_flight
                .contains(&sup)
        };
        assert!(child_note(&state, &task("first", false), "late"));
        assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
        assert!(!in_flight());
        state.agents.force_idle(SID);
        observe_lifecycle(
            &state,
            kind,
            SID,
            crate::agents::LifecycleEvent::TurnEnd,
            false,
        );
        let row = json!({"kind":kind,"sessionId":SID,"state":"idle"});
        assert_eq!(quiescence(&state, &row), Quiescence::WaitingChildren);
        assert!(in_flight());
    }

    #[tokio::test]
    async fn fallback_stop_hold_delivers_human_interjection_instead_of_blocking() {
        use futures_util::FutureExt;
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let sup = caller().session().unwrap();
        let stop = supervisor_stop(PARENT);
        let chats = agent_control::tests::unavailable_chats();
        let routing = &state.collab_supervision.routing;
        let mut waiting = Box::pin(stop_decision_with(&state, &stop, &chats));
        assert!(waiting.as_mut().now_or_never().is_none());
        assert!(routing.lock().unwrap().is_stop_held(&sup));

        state
            .interject
            .submit(SID, "Please check the results", vec![]);
        state.collab_notify.notify_waiters();
        let outcome = waiting.now_or_never().unwrap();
        let answer: Value = serde_json::from_str(outcome.stdout()).unwrap();
        assert_eq!(answer["action"], "interject");
        assert_eq!(
            answer["interjections"][0]["message"],
            "Please check the results"
        );
        assert!(!routing.lock().unwrap().is_stop_held(&sup));
        assert_eq!(state.interject.pending_count(SID), 0);
        // Simulate a failed socket write and verify the batch is restored cleanly.
        let StopOutcome::Interject {
            kind,
            session_id,
            delivery,
            receipt_channels,
            ..
        } = outcome
        else {
            panic!("expected StopOutcome::Interject");
        };
        restore_failed_delivery(&state, kind, &session_id, delivery, receipt_channels);
        assert_eq!(state.interject.pending_count(SID), 1);
    }

    #[tokio::test]
    async fn fallback_stop_holds_are_counted_and_released_on_disconnect_and_answer() {
        use futures_util::FutureExt;
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let sup = caller().session().unwrap();
        let stop = supervisor_stop(PARENT);
        let chats = agent_control::tests::wake_chats();
        let held = || {
            state
                .collab_supervision
                .routing
                .lock()
                .unwrap()
                .is_stop_held(&sup)
        };
        let hold = || Box::pin(stop_decision_with(&state, &stop, &chats));
        let mut disconnected = hold();
        assert!(disconnected.as_mut().now_or_never().is_none());
        assert!(held());
        drop(disconnected);
        assert!(!held());

        let mut waiting = hold();
        let mut other = hold();
        assert!(waiting.as_mut().now_or_never().is_none());
        assert!(other.as_mut().now_or_never().is_none());
        drop(other);
        assert!(held());
        state.agents.force_idle(SID);
        assert!(child_note(&state, &task("first", false), "held-note"));
        assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
        observe_lifecycle(
            &state,
            PARENT,
            SID,
            crate::agents::LifecycleEvent::TurnEnd,
            false,
        );
        assert!(!state
            .collab_supervision
            .routing
            .lock()
            .unwrap()
            .in_flight
            .contains(&sup));
        let answer: Value = serde_json::from_str(waiting.now_or_never().unwrap().stdout()).unwrap();
        assert_eq!(answer["action"], "answer");
        assert!(answer["answers"][0]["user_input"]
            .as_str()
            .unwrap()
            .contains("held-note"));
        assert!(!held());
        assert!(!state.interject.has_tagged_notice(SID, INBOX_TAG));
        assert_eq!(
            inbox(&state, &caller(), None, false, false)["notices"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        let mut drained = hold();
        assert!(drained.as_mut().now_or_never().is_none());
        assert!(held());
        let mut input = Vec::new();
        for child in ["first", "second"] {
            ipc::write_msg(
                &mut input,
                &json!({"type": "agentForceIdle", "session_id": child}),
            )
            .await
            .unwrap();
        }
        let mut reader: super::super::Reader = Box::new(std::io::Cursor::new(input));
        let mut writer: super::super::Writer = Box::new(tokio::io::sink());
        super::super::control_loop(&mut reader, &mut writer, &state).await;
        assert_eq!(
            drained.now_or_never().unwrap().stdout(),
            json!({"action":"cancel"}).to_string()
        );
        assert!(!held());
    }

    #[tokio::test]
    async fn last_child_turn_end_publishes_notice_before_releasing_fallback_stop() {
        use futures_util::FutureExt;
        let chats = agent_control::tests::wake_chats();
        for via_control_loop in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            state.agents.force_idle("second");
            let stop = supervisor_stop(PARENT);
            let mut waiting = Box::pin(stop_decision_with(&state, &stop, &chats));
            assert!(waiting.as_mut().now_or_never().is_none());
            if via_control_loop {
                let mut input = Vec::new();
                ipc::write_msg(
                    &mut input,
                    &json!({
                        "type": "agentEvent",
                        "agent": CHILD.as_str(),
                        "event": "turn-end",
                        "session_id": "first"
                    }),
                )
                .await
                .unwrap();
                let mut reader: super::super::Reader = Box::new(std::io::Cursor::new(input));
                let mut writer: super::super::Writer = Box::new(tokio::io::sink());
                super::super::control_loop(&mut reader, &mut writer, &state).await;
            } else {
                agent_control::apply(
                    &state,
                    CHILD,
                    "first",
                    crate::agents::LifecycleEvent::TurnEnd,
                    crate::agents::result::Observation::default(),
                    None,
                );
            }
            let answer: Value =
                serde_json::from_str(waiting.now_or_never().unwrap().stdout()).unwrap();
            assert_eq!(
                answer["action"], "answer",
                "via_control_loop={via_control_loop}"
            );
            assert!(answer["answers"][0]["user_input"]
                .as_str()
                .unwrap()
                .contains("turnEnd"));
        }
    }

    #[tokio::test]
    async fn idle_children_satisfy_wait_any_without_blocking_stop_or_quiescence() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let stop = supervisor_stop(PARENT);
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
        assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
        assert_eq!(state.interject.pending_count(SID), 0);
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
    async fn acknowledging_owned_note_preserves_supervisor_inbox_pointer_and_retry() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let sup = caller().session().unwrap();
        let (child, _, supervised) = submit(&state, task("first", false));
        assert!(supervised);
        let routing = &state.collab_supervision.routing;
        routing.lock().unwrap().retry(&sup, true);
        assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));

        let mut note = task(SID, false);
        note.agent_kind = Some(PARENT.as_str().into());
        note.r#async = true;
        note.native_request_id = Some("note/test-note-1".into());
        let (entry, mut rx, _) = submit(&state, note);
        assert!(entry.coordinator.try_submit(human_answer()));
        let outcome = finish_answer(&state, &entry, rx.recv().await.unwrap());
        assert_eq!(outcome.exit_code, 0);
        assert!(!outcome.stdout.contains("[AskHuman Inbox:"));
        assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
        assert!(routing.lock().unwrap().retries.contains_key(&sup));
        assert!(!child.coordinator.is_finalizing());
    }

    #[tokio::test]
    async fn human_answer_to_supervisor_includes_one_reminder_and_leaves_question_pending() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let mut parent = task(SID, false);
        parent.agent_kind = Some(PARENT.as_str().into());
        let (ask, mut rx, supervised) = submit(&state, parent);
        assert!(!supervised);
        let sup = caller().session().unwrap();
        assert!(state.agents.force_idle(SID));
        assert_eq!(wake_eligibility(&state, &sup), Err("waitingHuman"));
        let (child, _, _) = submit(&state, task("first", false));
        let routing = &state.collab_supervision.routing;
        assert!(routing.lock().unwrap().in_flight.is_empty());
        routing.lock().unwrap().retry(&sup, true);
        assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));
        assert_eq!(state.interject.pending_count(SID), 0);
        assert!(ask.coordinator.try_submit(human_answer()));
        let outcome = finish_answer(&state, &ask, rx.recv().await.unwrap());
        assert!(outcome
            .stdout
            .ends_with("\n[AskHuman Inbox: 1 pending — run AskHuman agents inbox]"));
        assert_eq!(state.interject.pending_count(SID), 0);
        assert_eq!(state.registry.pending_inbox_counts()[SID], 1);
        assert!(!state.interject.has_tagged_notice(SID, INBOX_TAG));
        assert!(routing.lock().unwrap().retries.is_empty());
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
        let receipt = super::super::notes::intercept(&state, &t, None)
            .unwrap()
            .unwrap();
        let note_id = receipt.note_id.as_deref().unwrap();
        assert_eq!(
            note_id,
            crate::models::note_id_from_submission(&receipt.request_id)
        );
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
        assert_eq!(view["notices"][0]["id"], note_id);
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
            disk.agent_collaboration.enabled = Some(false);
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
            assert!(!state.interject.has_tagged_notice(SID, INBOX_TAG));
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
        end_session(&state, CHILD, "first", false);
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
            let options = approval_options(lang, PARENT, CHILD, true, false);
            assert_eq!(
                options.iter().map(|o| o.0).collect::<Vec<_>>(),
                [
                    Approval::AllowOnce,
                    Approval::AllowPair,
                    Approval::Deny,
                    Approval::DenyPair,
                ]
            );
            assert!(
                options[1].1.contains("Claude Code → Pi")
                    && options[3].1.contains("Claude Code → Pi")
            );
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
        end_session(&state, CHILD, "second", true);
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
        state.agents.upsert_working(CHILD, "second", None, None);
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
        end_session(&state, CHILD, "second", true);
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
        end_session(&state, PARENT, SID, false);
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
        let stop = supervisor_stop(PARENT);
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
        assert!(hold.await.stdout().contains(&request_id));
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
        state.config.lock().unwrap().agent_collaboration.enabled = Some(false);
        assert!(!state.config.lock().unwrap().agent_collaboration.enabled());
        let rejected = gui_adopt_session(&state, CHILD, "first", PARENT, SID);
        assert_eq!(rejected["ok"], false);
        assert_eq!(rejected["code"], "agentCollaborationDisabled");
        assert!(state.agents.supervisor_of(CHILD, "first").is_none());
    }

    #[test]
    fn approval_identifies_inherited_and_explicit_yolo_without_changing_mode() {
        for (lang, inherited_yolo, source) in [
            (Lang::En, true, "inherited from parent"),
            (Lang::En, false, "explicit request"),
            (Lang::Zh, true, "继承自父会话"),
            (Lang::Zh, false, "显式请求"),
        ] {
            let ctx = ApprovalContext {
                from_kind: AgentKind::Antigravity,
                from_session_id: "lead",
                from_title: None,
                to_kind: AgentKind::Codex,
                cwd: "/tmp",
                action: ApprovalAction::Spawn {
                    trust: &TrustAssessment::AlreadyTrusted,
                    permission: SpawnPermission::Yolo,
                    inherited_yolo,
                    label: None,
                    title: None,
                    model: None,
                    effort: None,
                    detached: false,
                    task: "review",
                },
            };
            let spec = build_approval_spec(lang, &ctx);
            assert!(spec.validate().is_ok());
            assert!(!serde_json::to_string(&spec).unwrap().contains('\u{26a0}'));
            assert!(spec.detail.summary.contains(source));
            assert!(spec.detail.body_md.contains(source));
            assert!(spec
                .context
                .iter()
                .any(|f| f.id == "tool" && f.value.contains(source)));
            assert!(spec
                .context
                .iter()
                .any(|f| f.id == "permission_mode" && f.value == "yolo"));
        }
    }

    #[test]
    fn approval_spec_renders_structured_confirm_with_dual_deny_reason_input() {
        let long_task = "Step 1: inspect the diff carefully.\n".repeat(15);
        let from_uuid = "1907f0b2-6d6a-4b02-8ffc-49f2efd2c727";
        let spawn_ctx = ApprovalContext {
            from_kind: AgentKind::Antigravity,
            from_session_id: from_uuid,
            from_title: Some("Design collaboration card"),
            to_kind: AgentKind::Codex,
            cwd: "/Users/me/SampleApp",
            action: ApprovalAction::Spawn {
                trust: &TrustAssessment::AlreadyTrusted,
                permission: SpawnPermission::ReadOnly,
                inherited_yolo: false,
                label: Some("review-1"),
                title: Some("Review worker"),
                model: Some("gpt-5.4"),
                effort: Some("high"),
                detached: false,
                task: &long_task,
            },
        };
        let spec = build_approval_spec(Lang::Zh, &spawn_ctx);
        assert!(spec.validate().is_ok(), "{:?}", spec.validate());
        assert_eq!(spec.title, "允许 Antigravity 创建 Codex 子会话？");
        assert!(spec
            .detail
            .summary
            .contains("Antigravity（Design collaboration card）"));
        assert!(spec.detail.body_md.contains("1907f0b2"));
        assert!(
            !spec.detail.body_md.contains(from_uuid),
            "approval body should show short id rather than raw 36-char UUID"
        );
        assert!(
            spec.detail
                .body_md
                .contains(&markdown_blockquote(&long_task, Lang::Zh))
                && !spec.detail.body_md.contains("已省略"),
            "full task should not be truncated at 240 chars"
        );
        assert_eq!(spec.choices.len(), 5);
        assert_eq!(spec.choices[0].id, "allow_once");
        assert_eq!(spec.choices[3].id, "deny");
        assert_eq!(spec.choices[4].id, "deny_pair");
        assert_eq!(
            spec.choices[3].role,
            crate::confirm::ActionRole::Destructive
        );
        assert_eq!(
            spec.choices[4].role,
            crate::confirm::ActionRole::Destructive
        );
        let input = spec.presentation.input().unwrap();
        assert_eq!(input.visible_when_action_id, "deny");
        assert_eq!(input.visible_when_action_ids, vec!["deny_pair"]);
        assert!(!input.required);

        // Adopt omits allow_target (4 choices) and warns that AskHuman prompts route to parent.
        let adopt_ctx = ApprovalContext {
            from_kind: AgentKind::Antigravity,
            from_session_id: from_uuid,
            from_title: Some("Lead session"),
            to_kind: AgentKind::Codex,
            cwd: "/Users/me/SampleApp",
            action: ApprovalAction::Adopt {
                target_title: Some("Worker session"),
                target_session_id: "01a29bb3-0e36-7162-b051-a5baeabdcceb",
            },
        };
        let adopt_spec = build_approval_spec(Lang::En, &adopt_ctx);
        assert!(adopt_spec.validate().is_ok());
        assert!(!adopt_spec.detail.body_md.contains('\u{26a0}'));
        assert_eq!(adopt_spec.choices.len(), 4);
        assert!(adopt_spec.detail.body_md.contains("01a29bb3"));
        assert!(adopt_spec
            .detail
            .body_md
            .contains("routed to **Antigravity**"));

        // Send renders attachments, full message body, and accurate idle vs ended copy (En & Zh).
        let files = vec!["diff.patch".to_owned()];
        let send_ctx = ApprovalContext {
            from_kind: AgentKind::Claude,
            from_session_id: from_uuid,
            from_title: None,
            to_kind: AgentKind::Codex,
            cwd: "/Users/me/SampleApp",
            action: ApprovalAction::Send {
                target_title: Some("Idle helper"),
                target_session_id: "01a29bb3-0e36-7162-b051-a5baeabdcceb",
                target_ended: false,
                message: "Please verify the patch.",
                attachments: &files,
            },
        };
        let send_spec = build_approval_spec(Lang::En, &send_ctx);
        assert!(send_spec.validate().is_ok());
        assert!(send_spec.title.contains("wake an idle Codex session"));
        assert!(send_spec.detail.body_md.contains("currently idle"));
        assert!(send_spec.detail.body_md.contains("diff.patch"));
        assert!(send_spec
            .detail
            .body_md
            .contains("Please verify the patch."));
        let send_zh = build_approval_spec(Lang::Zh, &send_ctx);
        assert!(send_zh.title.contains("唤醒空闲的 Codex 会话"));
        assert!(send_zh.detail.body_md.contains("当前空闲"));

        let ended_send_ctx = ApprovalContext {
            from_kind: AgentKind::Claude,
            from_session_id: from_uuid,
            from_title: None,
            to_kind: AgentKind::Codex,
            cwd: "/Users/me/SampleApp",
            action: ApprovalAction::Send {
                target_title: Some("Ended helper"),
                target_session_id: "01a29bb3-0e36-7162-b051-a5baeabdcceb",
                target_ended: true,
                message: "Please resume and check.",
                attachments: &files,
            },
        };
        let ended_en = build_approval_spec(Lang::En, &ended_send_ctx);
        assert!(ended_en.validate().is_ok());
        assert!(ended_en.title.contains("wake an ended Codex session"));
        assert!(ended_en
            .detail
            .summary
            .contains("wake an ended Codex session with a message"));
        assert!(ended_en
            .detail
            .body_md
            .contains("currently ended; sending will resume it in a new turn"));
        let ended_zh = build_approval_spec(Lang::Zh, &ended_send_ctx);
        assert!(ended_zh.validate().is_ok());
        assert!(ended_zh.title.contains("唤醒已结束的 Codex 会话"));
        assert!(ended_zh
            .detail
            .summary
            .contains("向已结束的 Codex 会话发送消息并唤醒"));
        assert!(ended_zh
            .detail
            .body_md
            .contains("当前已结束，发送后将恢复并开始新回合"));
    }

    #[tokio::test]
    async fn dropping_in_flight_collab_confirm_cancels_and_removes_card() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        let ctx = ApprovalContext {
            from_kind: AgentKind::Antigravity,
            from_session_id: "1907f0b2-6d6a-4b02-8ffc-49f2efd2c727",
            from_title: Some("Lead"),
            to_kind: AgentKind::Codex,
            cwd: "/Users/me/SampleApp",
            action: ApprovalAction::Adopt {
                target_title: Some("Child"),
                target_session_id: "01a29bb3-0e36-7162-b051-a5baeabdcceb",
            },
        };
        let spec = build_approval_spec(Lang::En, &ctx);
        let task = crate::ipc::ConfirmTask {
            development: None,
            caller_cwd: Some("/Users/me/SampleApp".into()),
            spec,
            popup_edit: None,
            source: "Agent collaboration".into(),
            lang: "en".into(),
            project: "/Users/me/SampleApp".into(),
            agent_kind: "antigravity".into(),
            agent_session_id: "1907f0b2-6d6a-4b02-8ffc-49f2efd2c727".into(),
            caller_pid: 0,
            memory: None,
        };
        let (entry, _rx) = state
            .registry
            .create_collab_confirm(task, Some("Lead".into()), None, Duration::from_secs(60))
            .unwrap();
        assert_eq!(entry.show.agent_kind.as_deref(), Some("antigravity"));
        assert_eq!(entry.show.agent_session_title.as_deref(), Some("Lead"));
        assert_eq!(state.registry.active_count(), 1);
        {
            let _guard = super::super::CollabConfirmGuard {
                state: state.clone(),
                entry: entry.clone(),
                finished: false,
            };
        }
        assert_eq!(state.registry.active_count(), 0);
        assert!(matches!(
            entry.coordinator.terminal_kind(),
            Some(crate::app::confirm_coordinator::ConfirmTerminalKind::Cancelled)
        ));
        // A late click after caller disconnect must never succeed.
        assert!(!entry.coordinator.submit_wire(0, None, "popup").unwrap());
    }

    #[test]
    fn denied_error_includes_trimmed_reason_only_when_present() {
        assert_eq!(
            denied_error(None),
            json!({"ok": false, "code": "policyDenied"})
        );
        assert_eq!(
            denied_error(Some("   ")),
            json!({"ok": false, "code": "policyDenied"})
        );
        assert_eq!(
            denied_error(Some("  handle directly  ")),
            json!({"ok": false, "code": "policyDenied", "reason": "handle directly"})
        );
    }
    #[cfg(unix)]
    mod close_tests {
        use super::super::super::{
            control_loop, idle_exit_due, inbound, replacement_drain_ready, session_edit, subs,
            Reader, Writer,
        };
        use super::*;
        use crate::agents::{result::Observation, session_edit::Op, LifecycleEvent};
        use crate::integrations::terminal_placement::{ParentRexWindow, WindowLayerSnapshot};
        use crate::onboarding::testutil;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::sync::Barrier;

        macro_rules! isolated {
            ($name:ident) => {
                if !testutil::in_child() {
                    return testutil::run_in_child(module_path!(), stringify!($name));
                }
            };
        }

        fn observed(outcome: TurnOutcome) -> Observation {
            serde_json::from_value(
                json!({"turnId":"round", "result":{"turnId":"round","outcome":outcome,"at":0}}),
            )
            .unwrap()
        }

        fn add_child(state: &ServerState, kind: AgentKind, id: &str, parent: &str) {
            state.agents.apply_observed(
                kind,
                LifecycleEvent::TurnStart,
                id,
                None,
                None,
                100,
                Some(&Observation {
                    turn_id: Some("round".into()),
                    ..Default::default()
                }),
            );
            let sup = (PARENT, parent.to_owned());
            assert!(state.agents.bind_collab_spawn(
                kind,
                id,
                Some(0),
                Some(sup.clone()),
                None,
                1,
                Some(sup),
                Some("split".into()),
                Some("rex".into()),
                false,
                SpawnPermission::AgentDefault,
                Some(LaunchProcessOwnership {
                    launch_id: id.into(),
                    has_wrapper: true,
                    ctrl_socket_path: Some("wrapper.sock".into())
                }),
                Some(OwnedRexBlock {
                    server: None,
                    session_id: "rex".into(),
                    window_id: "window".into(),
                    block_id: id.into(),
                    parent_window_id: Some("window".into()),
                    parent_block_id: Some(parent.into()),
                    dedicated_window: false,
                    launch_id: id.into()
                })
            ));
        }

        fn completed(state: &ServerState, id: &str, parent: &str) -> AgentRecord {
            add_child(state, CHILD, id, parent);
            state.agents.approve_end(CHILD, id, 101, None).unwrap();
            let result = observed(TurnOutcome::Completed);
            assert!(
                state
                    .agents
                    .apply_observed(
                        CHILD,
                        LifecycleEvent::TurnEnd,
                        id,
                        None,
                        None,
                        102,
                        Some(&result)
                    )
                    .accepted
            );
            assert!(arm_auto_close(state, CHILD, id));
            state.agents.active_record(CHILD, id).unwrap()
        }

        async fn ipc_event(state: &Arc<ServerState>, event: ipc::ClientMsg) -> Option<ServerMsg> {
            let (mut client, daemon) = tokio::io::duplex(8192);
            let (read, write) = tokio::io::split(daemon);
            let mut reader: Reader = Box::new(BufReader::new(read));
            let mut writer: Writer = Box::new(write);
            ipc::write_msg(&mut client, &event).await.unwrap();
            client.shutdown().await.unwrap();
            control_loop(&mut reader, &mut writer, state).await;
            drop((reader, writer));
            ipc::read_msg(&mut BufReader::new(client)).await.unwrap()
        }

        const DESKTOP: &str = "10000000-0000-4000-8000-000000000045";

        fn desktop_awaiting_ttl_cleanup(
            dir: &std::path::Path,
            source: SupervisionSource,
        ) -> Arc<ServerState> {
            let state = fixture(dir);
            let kind = AgentKind::Codex;
            state
                .agents
                .apply_event(kind, LifecycleEvent::TurnStart, DESKTOP, None, None, 100);
            state.agents.set_terminal_for_test(DESKTOP, "codex-app");
            crate::codex_desktop::shared()
                .sessions
                .lock()
                .unwrap()
                .insert(
                    DESKTOP.into(),
                    crate::codex_desktop::Session {
                        connected: true,
                        ..Default::default()
                    },
                );
            match source {
                SupervisionSource::Spawn => {
                    let sup = caller().session().unwrap();
                    assert!(state.agents.bind_collab_spawn(
                        kind,
                        DESKTOP,
                        Some(0),
                        Some(sup.clone()),
                        None,
                        1,
                        Some(sup),
                        None,
                        Some("codex-app".into()),
                        false,
                        SpawnPermission::AgentDefault,
                        None,
                        None
                    ));
                }
                SupervisionSource::Adopt => assert!(state
                    .agents
                    .set_supervisor(kind, DESKTOP, PARENT, SID)
                    .unwrap()),
            }
            let mut observation = observed(TurnOutcome::Failed);
            observation.result.as_mut().unwrap().reason = Some("usage limit reached".into());
            assert!(
                state
                    .agents
                    .apply_observed(
                        kind,
                        LifecycleEvent::TurnEnd,
                        DESKTOP,
                        None,
                        None,
                        101,
                        Some(&observation)
                    )
                    .accepted
            );
            assert!(turn_ended(&state, kind, DESKTOP, true));
            let notices = state.collab_supervision.drain_notices(PARENT, SID);
            assert_eq!(notices[0].kind, NoticeKind::Failed);
            let mut expired = Vec::new();
            state.agents.ttl_sweep_at(3702, vec![], &mut expired);
            assert_eq!(
                expired,
                [(kind, DESKTOP.to_owned(), EndReason::InactivityTtl)]
            );
            state
        }

        fn expired_desktop(dir: &std::path::Path, source: SupervisionSource) -> Arc<ServerState> {
            let state = desktop_awaiting_ttl_cleanup(dir, source);
            session_ended(&state, AgentKind::Codex, DESKTOP, EndReason::InactivityTtl);
            state
        }

        #[tokio::test]
        async fn issue45_review_ttl_does_not_keep_an_inactive_supervisor() {
            isolated!(issue45_review_ttl_does_not_keep_an_inactive_supervisor);
            let dir = tempfile::tempdir().unwrap();
            let state = desktop_awaiting_ttl_cleanup(dir.path(), SupervisionSource::Adopt);
            // The parent left the registry before its own cleanup could detach the child.
            assert!(state.agents.apply_event(
                PARENT,
                LifecycleEvent::SessionEnd,
                SID,
                None,
                None,
                3703
            ));
            session_ended(&state, AgentKind::Codex, DESKTOP, EndReason::InactivityTtl);
            assert_eq!(state.agents.supervisor_of(AgentKind::Codex, DESKTOP), None);
        }

        async fn wake_desktop(
            dir: &std::path::Path,
            source: SupervisionSource,
        ) -> Arc<ServerState> {
            let state = expired_desktop(dir, source);
            let sup = caller().session().unwrap();
            let kind = AgentKind::Codex;
            let notices = state.collab_supervision.notices(&sup);
            assert!(notices.is_empty(), "TTL emitted {:?}", notices[0].kind);
            for i in 0..12 {
                let id = format!("unrelated-{i}");
                state.agents.apply_event(
                    CHILD,
                    LifecycleEvent::SessionStart,
                    &id,
                    None,
                    None,
                    3800 + i,
                );
                state.agents.apply_event(
                    CHILD,
                    LifecycleEvent::SessionEnd,
                    &id,
                    None,
                    None,
                    3900 + i,
                );
            }
            state.agents.ttl_sweep_at(14501, vec![], &mut Vec::new());
            let snapshot = state.agents.snapshot();
            let row = resolve_target(snapshot.as_array().unwrap(), "codex:10000000").unwrap();
            assert_eq!(row["state"], "ended");
            assert_eq!(row["supervisorSessionId"], SID);
            assert_eq!(row["spawnedByCollab"], source == SupervisionSource::Spawn);
            assert_eq!(
                row["parentSessionId"].as_str(),
                (source == SupervisionSource::Spawn).then_some(SID)
            );
            let mut cfg = AppConfig::default();
            cfg.agent_collaboration.default_policy = CollabPolicy::Allow;
            let action = CollabAction::Send {
                target: DESKTOP.into(),
                message: "continue".into(),
                attachments: vec![],
                no_wake: false,
                idle_only: true,
                dry_run: false,
            };
            let caller = caller();
            let sent = crate::codex_desktop::with_test_queue(
                DESKTOP,
                send_with(&state, &cfg, &caller, row, action, agent_control::LiveChats),
            )
            .await
            .unwrap();
            assert_eq!(sent["delivery"]["status"], "nativeQueued", "{sent}");
            agent_control::apply(
                &state,
                kind,
                DESKTOP,
                LifecycleEvent::TurnStart,
                Observation {
                    turn_id: Some("resumed".into()),
                    ..Default::default()
                },
                None,
            );
            assert_eq!(
                state
                    .agents
                    .active_record(kind, DESKTOP)
                    .unwrap()
                    .supervision_source,
                Some(source)
            );
            state
        }

        #[tokio::test]
        async fn issue45_review_revived_child_crash_notifies_original_supervisor() {
            isolated!(issue45_review_revived_child_crash_notifies_original_supervisor);
            let dir = tempfile::tempdir().unwrap();
            let state = wake_desktop(dir.path(), SupervisionSource::Adopt).await;
            end_session(&state, AgentKind::Codex, DESKTOP, true);
            let notices = state
                .collab_supervision
                .notices(&caller().session().unwrap());
            assert_eq!(notices.len(), 1);
            assert_eq!(notices[0].kind, NoticeKind::ChildExitedError);
            assert_eq!(state.agents.supervisor_of(AgentKind::Codex, DESKTOP), None);
        }

        async fn resume_desktop(source: SupervisionSource) {
            let dir = tempfile::tempdir().unwrap();
            let state = wake_desktop(dir.path(), source).await;
            let kind = AgentKind::Codex;
            let sup = caller().session().unwrap();
            for next in [false, true] {
                let mut request = task(DESKTOP, next);
                request.agent_kind = Some("codex".into());
                let (entry, mut rx, supervised) = submit(&state, request);
                assert!(supervised);
                assert_eq!(
                    state.registry.supervised_requests_for(PARENT, SID)[0].request_id,
                    entry.request_id
                );
                assert_eq!(
                    answer(&state, &entry.request_id, json!({"message":"continue"}))["ok"],
                    true
                );
                let result = rx.recv().await.unwrap();
                assert!(result
                    .stdout
                    .contains("answered_by: supervisor claude:supervis"));
                finish_answer(&state, &entry, result);
            }
            let done = serde_json::from_value(
                json!({"turnId":"resumed","result":{"turnId":"resumed","outcome":"completed"}}),
            )
            .unwrap();
            agent_control::apply(&state, kind, DESKTOP, LifecycleEvent::TurnEnd, done, None);
            let notices = state.collab_supervision.notices(&sup);
            assert_eq!(notices.len(), 1);
            assert_eq!(notices[0].kind, NoticeKind::TurnEnd);
        }

        #[tokio::test]
        async fn issue45_spawned_desktop_keeps_supervision_on_four_hour_resume() {
            isolated!(issue45_spawned_desktop_keeps_supervision_on_four_hour_resume);
            resume_desktop(SupervisionSource::Spawn).await;
        }

        #[tokio::test]
        async fn issue45_adopted_desktop_keeps_supervision_on_four_hour_resume() {
            isolated!(issue45_adopted_desktop_keeps_supervision_on_four_hour_resume);
            resume_desktop(SupervisionSource::Adopt).await;
        }

        #[tokio::test]
        async fn issue45_unavailable_ttl_drops_supervision_without_inventing_a_crash() {
            isolated!(issue45_unavailable_ttl_drops_supervision_without_inventing_a_crash);
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            let kind = AgentKind::Codex;
            let id = "unloaded";
            state.agents.apply_observed(
                kind,
                LifecycleEvent::TurnEnd,
                id,
                None,
                None,
                100,
                Some(&observed(TurnOutcome::Failed)),
            );
            state.agents.set_supervisor(kind, id, PARENT, SID).unwrap();
            let mut expired = Vec::new();
            state.agents.ttl_sweep_at(3701, vec![], &mut expired);
            assert_eq!(expired, [(kind, id.to_owned(), EndReason::InactivityTtl)]);
            for (kind, id, reason) in expired {
                session_ended(&state, kind, &id, reason);
            }
            let snapshot = state.agents.snapshot();
            let row = resolve_target(snapshot.as_array().unwrap(), id).unwrap();
            assert_eq!(row["state"], "ended");
            assert!(row["supervisorSessionId"].is_null());
            assert!(state
                .collab_supervision
                .notices(&caller().session().unwrap())
                .is_empty());
        }

        #[tokio::test]
        async fn issue45_dormant_adoption_ends_on_detach_or_supervisor_exit() {
            isolated!(issue45_dormant_adoption_ends_on_detach_or_supervisor_exit);
            let dir = tempfile::tempdir().unwrap();
            for detach_child in [true, false] {
                let state = expired_desktop(dir.path(), SupervisionSource::Adopt);
                if detach_child {
                    assert_eq!(
                        detach(&state, &caller(), (AgentKind::Codex, DESKTOP.into()))["ok"],
                        true
                    );
                } else {
                    end_session(&state, PARENT, SID, false);
                }
                state
                    .agents
                    .upsert_working(AgentKind::Codex, DESKTOP, None, None);
                assert!(state
                    .agents
                    .supervisor_of(AgentKind::Codex, DESKTOP)
                    .is_none());
            }
        }

        #[tokio::test]
        async fn issue45_confirmed_exit_and_approved_rex_close_clear_supervision() {
            isolated!(issue45_confirmed_exit_and_approved_rex_close_clear_supervision);
            let dir = tempfile::tempdir().unwrap();
            for (id, working) in [("normal", false), ("crash", true)] {
                let state = fixture(dir.path());
                let dead = std::process::Command::new("/usr/bin/true").spawn().unwrap();
                let pid = dead.id();
                dead.wait_with_output().unwrap();
                state.agents.apply_event(
                    AgentKind::Codex,
                    if working {
                        LifecycleEvent::TurnStart
                    } else {
                        LifecycleEvent::SessionStart
                    },
                    id,
                    Some(pid),
                    None,
                    100,
                );
                state
                    .agents
                    .set_supervisor(AgentKind::Codex, id, PARENT, SID)
                    .unwrap();
                let mut ended = Vec::new();
                state.agents.poll_liveness(&mut ended);
                assert_eq!(
                    ended,
                    [(
                        AgentKind::Codex,
                        id.into(),
                        EndReason::Exit { abnormal: working }
                    )]
                );
                for (kind, id, reason) in ended {
                    session_ended(&state, kind, &id, reason);
                }
                let notices = state
                    .collab_supervision
                    .notices(&caller().session().unwrap());
                assert_eq!(
                    notices.iter().map(|n| n.kind).collect::<Vec<_>>(),
                    if working {
                        vec![NoticeKind::ChildExitedError]
                    } else {
                        vec![]
                    }
                );
                state
                    .agents
                    .upsert_working(AgentKind::Codex, id, None, None);
                assert!(state.agents.supervisor_of(AgentKind::Codex, id).is_none());
            }
            let state = fixture(dir.path());
            let child = completed(&state, "approved", SID);
            turn_ended(&state, CHILD, "approved", false);
            assert!(converge_ended_session(
                &state,
                CHILD,
                "approved",
                child.process_gen,
                CloseTrigger::AutoGrace,
                false,
                &success()
            ));
            assert_eq!(
                state
                    .collab_supervision
                    .notices(&caller().session().unwrap())[0]
                    .kind,
                NoticeKind::TurnEnd
            );
            state.agents.upsert_working(CHILD, "approved", None, None);
            assert!(state.agents.supervisor_of(CHILD, "approved").is_none());
        }

        #[tokio::test]
        async fn unauthenticated_ipc_cannot_adopt_a_session() {
            isolated!(unauthenticated_ipc_cannot_adopt_a_session);
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            state.agents.upsert_working(CHILD, "target", None, None);
            let op = Op::AdoptSession {
                target_agent: CHILD,
                target_session_id: "target".into(),
                supervisor_agent: PARENT,
                supervisor_session_id: SID.into(),
            };
            let Some(ServerMsg::SessionEdit { result: Ok(result) }) =
                ipc_event(&state, ipc::ClientMsg::SessionEdit { op: op.clone() }).await
            else {
                panic!("missing session edit response");
            };
            assert_eq!(result["code"], "unauthenticatedCaller");
            assert_eq!(state.agents.supervisor_of(CHILD, "target"), None);
            assert_eq!(session_edit::handle(&state, op).await.unwrap()["ok"], true);
        }

        #[tokio::test]
        async fn late_end_reply_cannot_approve_a_new_turn_or_process() {
            isolated!(late_end_reply_cannot_approve_a_new_turn_or_process);
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            for (id, event, pid) in [
                ("first", LifecycleEvent::TurnStart, 42),
                ("second", LifecycleEvent::SessionStart, 43),
            ] {
                if event == LifecycleEvent::SessionStart {
                    state.agents.touch_activity(CHILD, id, Some(41));
                }
                let (entry, mut rx, supervised) = submit(&state, task(id, true));
                assert!(supervised);
                let request = &entry.request_id;
                let before = state.agents.active_record(CHILD, id).unwrap();
                assert_eq!(
                    state.collab_supervision.request_gen(request),
                    Some((before.process_gen, before.turn_gen))
                );
                assert!(state
                    .agents
                    .apply_event(CHILD, event, id, Some(pid), None, 0));
                let result = answer(&state, request, json!({"approveEnd":true}));
                assert_eq!(result["action"], "replied");
                assert_eq!(result["reason"], "sessionChanged");
                assert!(rx
                    .recv()
                    .await
                    .unwrap()
                    .stdout
                    .ends_with("[selected_options]\nEnd"));
                assert!(!state.agents.is_approved_end(CHILD, id));
                assert_eq!(state.collab_supervision.request_gen(request), None);
            }
        }

        #[tokio::test]
        async fn stale_session_end_preserves_revived_supervision_and_requests() {
            isolated!(stale_session_end_preserves_revived_supervision_and_requests);
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            let id = "first";
            let old = state.agents.process_gen_of(CHILD, id).unwrap();
            state
                .agents
                .apply_event(CHILD, LifecycleEvent::SessionEnd, id, None, None, 0);
            state.agents.upsert_working(CHILD, id, None, None);
            assert!(state.agents.process_gen_of(CHILD, id).unwrap() > old);
            state
                .agents
                .upsert_working(PARENT, "new-parent", None, None);
            state
                .agents
                .set_supervisor(CHILD, id, PARENT, "new-parent")
                .unwrap();
            let (entry, _rx, supervised) = submit(&state, task(id, true));
            assert!(supervised);

            session_ended(&state, CHILD, id, EndReason::Exit { abnormal: true });

            assert_eq!(
                state.agents.supervisor_of(CHILD, id),
                Some((PARENT, "new-parent".into()))
            );
            assert!(!entry.coordinator.is_finalizing());
            assert!(state
                .collab_supervision
                .request_gen(&entry.request_id)
                .is_some());
            assert_eq!(state.registry.pending_inbox_counts()["new-parent"], 1);
            assert!(state.interject.has_tagged_notice("new-parent", INBOX_TAG));
        }

        #[tokio::test]
        async fn natural_exit_removes_the_ended_wrappers_token() {
            isolated!(natural_exit_removes_the_ended_wrappers_token);
            testutil::throwaway_home();
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            add_child(&state, CHILD, "wrapped", SID);
            launch_ctrl::save_token("wrapped", &launch_ctrl::generate_token()).unwrap();
            end_session(&state, CHILD, "wrapped", false);
            assert!(launch_ctrl::load_token("wrapped").is_none());
        }

        #[tokio::test]
        async fn approval_survives_stop_drain_and_arms_only_on_same_turn_completion() {
            isolated!(approval_survives_stop_drain_and_arms_only_on_same_turn_completion);
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            add_child(&state, CHILD, "child", SID);
            let (entry, _rx, _) = submit(&state, task("child", true));
            assert_eq!(
                answer(&state, &entry.request_id, json!({"approveEnd":true}))["action"],
                "approvedEnd"
            );
            let record = || state.agents.active_record(CHILD, "child").unwrap();
            let before = record().approved_end.unwrap();
            assert_eq!(before.due_at, None);
            let stop =
                serde_json::from_value(json!({"type":"agentEvent","agent":"pi","event":"activity",
                "session_id":"child","interject_poll":true,"stop_drain":true}))
                .unwrap();
            assert!(matches!(
                ipc_event(&state, stop).await,
                Some(ServerMsg::InterjectDecision { .. })
            ));
            assert_eq!(record().approved_end, Some(before));
            let end =
                serde_json::from_value(json!({"type":"agentEvent","agent":"pi","event":"turn-end",
                "session_id":"child","observation":observed(TurnOutcome::Completed)}))
                .unwrap();
            ipc_event(&state, end).await;
            let approval = record().approved_end.unwrap();
            assert_eq!(approval.due_at, Some(approval.completed_at.unwrap() + 600));
            assert_eq!(
                approval.completed_result_id,
                Some(record().last_turn_result.unwrap().id)
            );
            agent_control::apply(
                &state,
                CHILD,
                "child",
                LifecycleEvent::TurnStart,
                Observation::default(),
                None,
            );
            assert!(record().approved_end.is_none());

            for (kind, id) in [(AgentKind::Grok, "grok"), (AgentKind::Antigravity, "agy")] {
                add_child(&state, kind, id, SID);
                state.agents.approve_end(kind, id, 101, None).unwrap();
                let mut end = observed(TurnOutcome::Completed);
                agent_control::apply(&state, kind, id, LifecycleEvent::TurnEnd, end.clone(), None);
                let approval = || state.agents.active_record(kind, id).unwrap().approved_end;
                let first = approval().unwrap();
                assert!(first.due_at.is_some());
                if kind == AgentKind::Grok {
                    end.result.as_mut().unwrap().notify = Some(true);
                    agent_control::apply(&state, kind, id, LifecycleEvent::TurnEnd, end, None);
                    assert_eq!(approval(), Some(first));
                } else {
                    agent_control::apply(
                        &state,
                        kind,
                        id,
                        LifecycleEvent::Activity,
                        Observation::default(),
                        None,
                    );
                    assert_eq!(approval(), None);
                }
            }
            for (id, outcome) in [
                ("failed", TurnOutcome::Failed),
                ("interrupted", TurnOutcome::Interrupted),
            ] {
                add_child(&state, CHILD, id, SID);
                state.agents.approve_end(CHILD, id, 101, None).unwrap();
                assert!(state.agents.working_backstop_sweep(60));
                assert!(!arm_auto_close(&state, CHILD, id));
                agent_control::apply(
                    &state,
                    CHILD,
                    id,
                    LifecycleEvent::TurnEnd,
                    observed(outcome),
                    None,
                );
                assert!(!state.agents.is_approved_end(CHILD, id));
            }
        }

        #[tokio::test]
        async fn approval_after_completion_uses_completion_time_and_valid_deferral_is_bounded() {
            isolated!(approval_after_completion_uses_completion_time_and_valid_deferral_is_bounded);
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            completed(&state, "late", SID);
            let (entry, _rx, _) = submit(&state, task("late", true));
            assert!(!state.agents.is_approved_end(CHILD, "late"));
            assert_eq!(
                answer(&state, &entry.request_id, json!({"approveEnd":true}))["action"],
                "approvedEnd"
            );
            let record = || state.agents.active_record(CHILD, "late").unwrap();
            assert_eq!(record().approved_end.unwrap().due_at, Some(702));
            for grace in [600, 30] {
                configure(&state, true, grace);
                let before = now_secs();
                let (barrier, worker) =
                    suspend(&state, record(), ProbeVerdict::Defer("draft")).await;
                barrier.wait().await;
                assert!(!worker.await.unwrap());
                let due = record().approved_end.unwrap().due_at.unwrap();
                let delta = grace.min(60);
                assert!((before + delta..=now_secs() + delta).contains(&due));
            }
            configure(&state, true, 600);
            let (barrier, worker) = suspend(&state, record(), ProbeVerdict::AlreadyGone).await;
            barrier.wait().await;
            assert!(!worker.await.unwrap());
            assert_eq!(record().approved_end.unwrap().due_at, None);
        }

        #[tokio::test]
        async fn pressure_probe_rechecks_the_live_cap_before_committing() {
            isolated!(pressure_probe_rechecks_the_live_cap_before_committing);
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            let child = completed(&state, "child", SID);
            let set_limit = |cap| {
                state
                    .config
                    .lock()
                    .unwrap()
                    .agent_collaboration
                    .max_children_per_parent = cap
            };
            set_limit(1);
            let probe = begin_auto_probe(&state, &child, CloseTrigger::PressureQuota)
                .await
                .unwrap();
            set_limit(2);
            assert!(
                !finish_auto_probe(
                    &state,
                    child.clone(),
                    CloseTrigger::PressureQuota,
                    probe,
                    ProbeVerdict::Ready
                )
                .await
            );
            assert!(state
                .collab_audit
                .query(Some("child"), 10)
                .unwrap()
                .is_empty());
        }

        #[tokio::test]
        async fn unavailable_wrapper_consumes_the_deadline_before_the_next_sweep() {
            isolated!(unavailable_wrapper_consumes_the_deadline_before_the_next_sweep);
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            let child = completed(&state, "child", SID);
            let due = || {
                state
                    .agents
                    .due_auto_close_candidates(true, 600, now_secs())
            };
            assert_eq!(due().len(), 1);
            // No token exists for this synthetic wrapper. Dispatch must fail without signalling a PID.
            let (barrier, worker) = suspend(&state, child.clone(), ProbeVerdict::Ready).await;
            barrier.wait().await;
            assert!(!worker.await.unwrap());
            assert!(!state.close_coord.has_dispatched());
            let current = state.agents.active_record(CHILD, "child").unwrap();
            assert_eq!(current.approved_end.unwrap().due_at, None);
            assert!(due().is_empty());
            let restored = AgentRegistry::load(&[])
                .active_record(CHILD, "child")
                .unwrap();
            assert_eq!(restored.approved_end.unwrap().due_at, None);
            assert!(begin_auto_probe(&state, &child, CloseTrigger::AutoGrace)
                .await
                .is_none());
            let history = state.collab_audit.query(Some("child"), 10).unwrap();
            assert_eq!(history.len(), 1);
            assert_eq!(history[0].outcome, "error");
            assert_eq!(history[0].reason.as_deref(), Some("wrapperUnavailable"));
        }

        async fn suspend(
            state: &Arc<ServerState>,
            candidate: AgentRecord,
            verdict: ProbeVerdict,
        ) -> (Arc<Barrier>, tokio::task::JoinHandle<bool>) {
            let probe = begin_auto_probe(state, &candidate, CloseTrigger::AutoGrace)
                .await
                .unwrap();
            let pause = Arc::new(Barrier::new(2));
            let gate = pause.clone();
            let shared = state.clone();
            let task = tokio::spawn(async move {
                gate.wait().await;
                gate.wait().await;
                finish_auto_probe(&shared, candidate, CloseTrigger::AutoGrace, probe, verdict).await
            });
            pause.wait().await;
            (pause, task)
        }

        #[tokio::test]
        async fn delivery_excludes_dispatch_and_cancels_a_suspended_probe() {
            isolated!(delivery_excludes_dispatch_and_cancels_a_suspended_probe);
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            let child = completed(&state, "child", SID);
            let (pause, close) = suspend(&state, child.clone(), ProbeVerdict::Defer("draft")).await;
            let delivery = state
                .close_coord
                .begin_delivery((CHILD, "child".into()))
                .unwrap();
            drop(delivery);
            pause.wait().await;
            assert!(!close.await.unwrap());
            assert_eq!(
                state
                    .agents
                    .active_record(CHILD, "child")
                    .unwrap()
                    .approved_end,
                child.approved_end
            );
            let (pause, close) = suspend(&state, child, ProbeVerdict::Ready).await;
            let request =
                MessageRequest::new(CHILD, "child", Sender::human("test"), "continue", vec![]);
            agent_control::deliver(&state, &request, &agent_control::LiveChats).await;
            pause.wait().await;
            assert!(!close.await.unwrap());
            assert!(!state.agents.is_approved_end(CHILD, "child"));
            state.agents.approve_end(PARENT, SID, 100, None).unwrap();
            let probe = state
                .close_coord
                .begin_probe((PARENT, SID.into()), 0, CloseTrigger::AutoGrace)
                .unwrap();
            inbound::deliver_msg(&state, "feishu", SID, "new work", Lang::En).unwrap();
            assert!(!probe.is_valid());
            assert!(!state.agents.is_approved_end(PARENT, SID));
            drop(probe);
            let guard = state
                .close_coord
                .reserve_direct_dispatch((PARENT, SID.into()), 0, CloseTrigger::ExplicitHuman)
                .unwrap();
            let before = state.interject.pending_count(SID);
            assert!(inbound::deliver_msg(&state, "feishu", SID, "too late", Lang::En).is_err());
            assert_eq!(state.interject.pending_count(SID), before);
            let request =
                MessageRequest::new(PARENT, SID, Sender::human("test"), "too late", vec![]);
            assert!(
                matches!(agent_control::deliver(&state,&request,&agent_control::LiveChats).await,
                DeliveryOutcome::Rejected{reason} if reason=="sessionClosing")
            );
            drop(guard);
        }

        fn configure(state: &ServerState, enabled: bool, grace: u64) {
            let (old, new) = {
                let mut cfg = state.config.lock().unwrap();
                let old = cfg.agent_collaboration.clone();
                cfg.agent_collaboration.enabled = Some(enabled);
                cfg.agent_collaboration.auto_close_grace_secs = grace;
                (old, cfg.agent_collaboration.clone())
            };
            reconcile_schedules(state, &old, &new);
        }

        #[tokio::test]
        async fn suspended_probe_cannot_restore_a_cancelled_deadline() {
            isolated!(suspended_probe_cannot_restore_a_cancelled_deadline);
            let dir = tempfile::tempdir().unwrap();
            for mutation in ["turn", "ask", "detach", "adopt", "disable", "zero"] {
                let state = fixture(dir.path());
                let child = completed(&state, "child", SID);
                let (pause, close) = suspend(&state, child, ProbeVerdict::Defer("focused")).await;
                match mutation {
                    "turn" => agent_control::apply(
                        &state,
                        CHILD,
                        "child",
                        LifecycleEvent::TurnStart,
                        Observation::default(),
                        None,
                    ),
                    "ask" => {
                        let _request = submit(&state, task("child", false));
                    }
                    "detach" => assert_eq!(gui_detach_session(&state, CHILD, "child")["ok"], true),
                    "adopt" => assert_eq!(
                        gui_adopt_session(&state, CHILD, "child", CHILD, "first")["ok"],
                        true
                    ),
                    "disable" => configure(&state, false, 600),
                    _ => configure(&state, true, 0),
                }
                pause.wait().await;
                assert!(!close.await.unwrap());
                assert_eq!(
                    state
                        .agents
                        .active_record(CHILD, "child")
                        .unwrap()
                        .approved_end
                        .and_then(|a| a.due_at),
                    None,
                    "{mutation}"
                );
                assert!(!state.close_coord.has_dispatched());
            }
        }

        fn success() -> CloseOutcome {
            CloseOutcome {
                accepted: true,
                indeterminate: false,
                process_closed: true,
                pane_closed: true,
                stage_used: CloseStage::WrapperSocket,
                detail: None,
            }
        }

        #[tokio::test]
        async fn probing_crashes_remain_visible_and_accepted_closes_preserve_completion() {
            isolated!(probing_crashes_remain_visible_and_accepted_closes_preserve_completion);
            let dir = tempfile::tempdir().unwrap();
            for accepted in [false, true] {
                let state = fixture(dir.path());
                let child = completed(&state, "child", SID);
                turn_ended(&state, CHILD, "child", false);
                let sup = caller().session().unwrap();
                let (pause, task) = suspend(&state, child.clone(), ProbeVerdict::Ready).await;
                if accepted {
                    task.abort();
                    assert!(task.await.unwrap_err().is_cancelled());
                    let guard = state
                        .close_coord
                        .reserve_direct_dispatch(
                            (CHILD, "child".into()),
                            0,
                            CloseTrigger::PressureLayout,
                        )
                        .unwrap();
                    state
                        .close_coord
                        .mark_wrapper_accepted(CHILD, "child", guard.op_id());
                    agent_control::apply(
                        &state,
                        CHILD,
                        "child",
                        LifecycleEvent::SessionEnd,
                        Observation::default(),
                        None,
                    );
                    assert!(converge_ended_session(
                        &state,
                        CHILD,
                        "child",
                        0,
                        CloseTrigger::PressureLayout,
                        false,
                        &success()
                    ));
                    assert_eq!(
                        state.collab_supervision.notices(&sup)[0].kind,
                        NoticeKind::TurnEnd
                    );
                    drop(guard);
                } else {
                    agent_control::apply(
                        &state,
                        CHILD,
                        "child",
                        LifecycleEvent::SessionEnd,
                        Observation::default(),
                        None,
                    );
                    pause.wait().await;
                    assert!(!task.await.unwrap());
                    assert_eq!(
                        state.collab_supervision.notices(&sup)[0].kind,
                        NoticeKind::ChildExitedError
                    );
                }
                assert_eq!(
                    state
                        .agents
                        .ended_session_ids()
                        .iter()
                        .filter(|id| *id == "child")
                        .count(),
                    1
                );
            }
        }

        #[tokio::test]
        async fn committed_wrapper_close_survives_eof_and_lost_ack_is_partial() {
            isolated!(committed_wrapper_close_survives_eof_and_lost_ack_is_partial);
            for lose_ack in [false, true] {
                let dir = tempfile::tempdir_in("/tmp").unwrap();
                let state = fixture(dir.path());
                let path = dir.path().join("control.sock");
                let listener = tokio::net::UnixListener::bind(&path).unwrap();
                let token = launch_ctrl::generate_token();
                launch_ctrl::save_token("launch", &token).unwrap();
                let sup = caller().session().unwrap();
                state.agents.upsert_working(CHILD, "wrap", None, None);
                assert!(state.agents.bind_collab_spawn(
                    CHILD,
                    "wrap",
                    Some(0),
                    Some(sup.clone()),
                    None,
                    1,
                    Some(sup.clone()),
                    None,
                    None,
                    false,
                    SpawnPermission::AgentDefault,
                    Some(LaunchProcessOwnership {
                        launch_id: "launch".into(),
                        has_wrapper: true,
                        ctrl_socket_path: Some(path.to_string_lossy().into_owned())
                    }),
                    None
                ));
                let barrier = Arc::new(Barrier::new(2));
                let gate = barrier.clone();
                let wrapper = tokio::spawn(async move {
                    let (socket, _) = listener.accept().await.unwrap();
                    let mut stream = BufReader::new(socket);
                    let mut line = String::new();
                    stream.read_line(&mut line).await.unwrap();
                    let request: Value = serde_json::from_str(&line).unwrap();
                    assert_eq!(request["launchId"], "launch");
                    assert_eq!(request["token"], token);
                    gate.wait().await;
                    gate.wait().await;
                    if !lose_ack {
                        stream.get_mut().write_all(b"{\"accepted\":true}\n{\"exited\":true,\"forced\":false,\"targetExited\":true}\n").await.unwrap();
                    }
                });
                let shared = state.clone();
                let waiter = tokio::spawn(async move {
                    gui_close_session(&shared, CHILD, "wrap", true, Some(0)).await
                });
                barrier.wait().await;
                assert!(state.close_coord.is_dispatched(CHILD, "wrap"));
                assert!(!replacement_drain_ready(&state));
                assert_eq!(gui_close_capability(&state, CHILD, "wrap")["closing"], true);
                assert_eq!(
                    gui_close_session(&state, CHILD, "wrap", true, Some(0)).await["code"],
                    "alreadyClosing"
                );
                waiter.abort();
                assert!(waiter.await.unwrap_err().is_cancelled());
                if lose_ack {
                    agent_control::apply(
                        &state,
                        CHILD,
                        "wrap",
                        LifecycleEvent::SessionEnd,
                        Observation::default(),
                        None,
                    );
                }
                let done = state.close_coord.dispatch_notify.notified();
                barrier.wait().await;
                done.await;
                wrapper.await.unwrap();
                assert!(!state.agents.has_active_session(CHILD, "wrap"));
                assert!(launch_ctrl::load_token("launch").is_none());
                let history = state.collab_audit.query(Some("wrap"), 10).unwrap();
                assert_eq!(
                    history[0].outcome,
                    if lose_ack { "partial" } else { "closed" }
                );
                if lose_ack {
                    assert_eq!(
                        state.collab_supervision.notices(&sup)[0].kind,
                        NoticeKind::ChildExitedError
                    );
                } else {
                    assert!(state.collab_supervision.notices(&sup).is_empty());
                }
            }
        }

        #[tokio::test]
        async fn parent_exit_deferral_does_not_detach_a_new_supervisor() {
            isolated!(parent_exit_deferral_does_not_detach_a_new_supervisor);
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            completed(&state, "child", SID);
            let (request, _rx, _) = submit(&state, task("first", false));
            state
                .agents
                .apply_event(PARENT, LifecycleEvent::SessionEnd, SID, None, None, 0);
            let mut children = {
                let mut routing = state.collab_supervision.routing.lock().unwrap();
                cleanup_children(&state, &mut routing, SID)
            };
            assert_eq!(children.len(), 1);
            assert!(request.human_dispatched.load(Ordering::SeqCst));
            assert!(state.agents.supervisor_of(CHILD, "first").is_none());
            let child = children.pop().unwrap();
            let probe = begin_auto_probe(&state, &child, CloseTrigger::ParentExit)
                .await
                .unwrap();
            let gate = Arc::new(Barrier::new(2));
            let shared = state.clone();
            let release = gate.clone();
            let worker = tokio::spawn(async move {
                release.wait().await;
                assert!(
                    !finish_auto_probe(
                        &shared,
                        child.clone(),
                        CloseTrigger::ParentExit,
                        probe,
                        ProbeVerdict::Defer("focused")
                    )
                    .await
                );
                detach_orphan(&shared, &child);
            });
            assert_eq!(
                gui_adopt_session(&state, CHILD, "child", CHILD, "second")["ok"],
                true
            );
            gate.wait().await;
            worker.await.unwrap();
            assert_eq!(
                state.agents.supervisor_of(CHILD, "child"),
                Some((CHILD, "second".into()))
            );
            state
                .agents
                .apply_event(CHILD, LifecycleEvent::SessionEnd, "second", None, None, 0);
            let recovery = super::super::super::live_update::Runtime::open_at(
                &dir.path().join("requests.sqlite3"),
                &state.registry,
            )
            .unwrap();
            assert!(recovery.is_restoring());
            recovery.restore(&state).await.unwrap();
            assert!(!recovery.is_restoring());
            assert!(state.agents.supervisor_of(CHILD, "child").is_none());
        }

        #[tokio::test]
        async fn idle_exit_waits_for_eligible_deadlines_but_replacement_does_not() {
            isolated!(idle_exit_waits_for_eligible_deadlines_but_replacement_does_not);
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            let child = completed(&state, "child", SID);
            for id in [SID, "first", "second"] {
                state.agents.force_idle(id);
            }
            state.active.store(0, Ordering::SeqCst);
            *state.last_active.lock().unwrap() = Instant::now() - Duration::from_secs(301);
            let idle = || idle_exit_due(&state, Duration::from_secs(300));
            assert!(replacement_drain_ready(&state));
            assert!(!idle());
            configure(&state, false, 600);
            assert!(idle());
            let now = now_secs();
            configure(&state, true, 600);
            let due = || {
                state
                    .agents
                    .active_record(CHILD, "child")
                    .unwrap()
                    .approved_end
                    .unwrap()
                    .due_at
            };
            assert!(due().unwrap() >= now + 60);
            assert!(!idle());
            configure(&state, true, 90);
            assert_eq!(due(), Some(192));
            let mut owner = child.process_ownership.unwrap();
            owner.ctrl_socket_path = None;
            let sup = caller().session().unwrap();
            assert!(state.agents.bind_collab_spawn(
                CHILD,
                "child",
                Some(0),
                Some(sup.clone()),
                None,
                1,
                Some(sup),
                None,
                Some("rex".into()),
                false,
                SpawnPermission::AgentDefault,
                Some(owner),
                child.owned_rex_block
            ));
            assert!(idle());
            let guard = state
                .close_coord
                .reserve_direct_dispatch((CHILD, "child".into()), 0, CloseTrigger::ExplicitHuman)
                .unwrap();
            assert!(!idle());
            assert!(!replacement_drain_ready(&state));
            drop(guard);
            assert!(idle());
        }

        fn pending() -> PendingSpawn {
            PendingSpawn {
                agent: CHILD,
                permission: SpawnPermission::AgentDefault,
                cwd: "/tmp".into(),
                task_sha256: String::new(),
                min_session_seq: 0,
                armed: true,
                parent_kind: Some(PARENT),
                parent_session_id: Some(SID.into()),
                spawn_label: None,
                title: None,
                spawn_depth: 1,
                supervisor: caller().session(),
                placement_label: None,
                terminal: None,
                keep_open: false,
                process_ownership: None,
                rex: None,
                created_at: Instant::now(),
                waiting_trust: false,
                resolved_session: None,
            }
        }

        #[tokio::test]
        async fn quota_reclaims_only_after_authorization_and_reserves_concurrently() {
            isolated!(quota_reclaims_only_after_authorization_and_reserves_concurrently);
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            for n in 0..24 {
                completed(&state, &format!("child-{n}"), SID);
            }
            assert_eq!(state.agents.active_children_count(SID), 24);
            let mut cfg = state.config_snapshot();
            cfg.agent_collaboration.default_policy = CollabPolicy::Deny;
            let action: CollabAction = serde_json::from_value(
                json!({"action":"spawn","agent":"pi","task":"review","cwd":dir.path()}),
            )
            .unwrap();
            assert_eq!(
                spawn(&state, &cfg, &caller(), std::process::id(), action)
                    .await
                    .unwrap()["code"],
                "policyDenied"
            );
            assert_eq!(state.agents.active_children_count(SID), 24);
            let barrier = Arc::new(Barrier::new(2));
            let reserve = |key: &'static str| {
                let shared = state.clone();
                let gate = barrier.clone();
                tokio::spawn(async move {
                    gate.wait().await;
                    reserve_with_pressure(&shared, key, &pending(), |child| {
                        std::future::ready(converge_ended_session(
                            &shared,
                            child.kind,
                            &child.session_id,
                            child.process_gen,
                            CloseTrigger::PressureQuota,
                            false,
                            &success(),
                        ))
                    })
                    .await
                    .unwrap()
                })
            };
            let a = reserve("one");
            let b = reserve("two");
            let slots = (a.await.unwrap(), b.await.unwrap());
            assert_eq!(state.agents.active_children_count(SID), 22);
            assert_eq!(state.pending_spawns.lock().unwrap().count(SID), 2);
            drop(slots);
            assert_eq!(state.pending_spawns.lock().unwrap().count(SID), 0);
            state
                .config
                .lock()
                .unwrap()
                .agent_collaboration
                .max_children_per_parent = 20;
            let slot = reserve_with_pressure(&state, "third", &pending(), |child| {
                std::future::ready(converge_ended_session(
                    &state,
                    child.kind,
                    &child.session_id,
                    child.process_gen,
                    CloseTrigger::PressureQuota,
                    false,
                    &success(),
                ))
            })
            .await
            .unwrap();
            assert_eq!(state.agents.active_children_count(SID), 19);
            assert!(!state.agents.has_active_session(CHILD, "child-4"));
            drop(slot);
        }

        #[tokio::test]
        async fn shared_window_pressure_only_selects_own_floating_then_oldest_tiled() {
            isolated!(shared_window_pressure_only_selects_own_floating_then_oldest_tiled);
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            state.agents.upsert_working(PARENT, "other", None, None);
            for (id, parent) in [
                ("a", SID),
                ("b", "other"),
                ("c", SID),
                ("d", SID),
                ("e", SID),
            ] {
                completed(&state, id, parent);
            }
            let window = ParentRexWindow {
                server: None,
                session_id: "rex".into(),
                window_id: "window".into(),
                parent_block_id: "main".into(),
            };
            let layers = WindowLayerSnapshot {
                tiled_children: vec!["a".into(), "c".into()],
                floating_children: vec!["d".into(), "b".into()],
                detached_children: vec!["e".into()],
            };
            let barrier = Arc::new(Barrier::new(2));
            let select = |parent: &'static str| {
                let state = state.clone();
                let window = window.clone();
                let layers = layers.clone();
                let barrier = barrier.clone();
                tokio::spawn(async move {
                    barrier.wait().await;
                    let _guard =
                        crate::integrations::terminal_placement::rex_window_lock(&window.key())
                            .lock_owned()
                            .await;
                    layout_candidates(&state, &(PARENT, parent.into()), &window, &layers)
                        .into_iter()
                        .map(|r| r.session_id)
                        .collect::<Vec<_>>()
                })
            };
            let a = select(SID);
            let b = select("other");
            assert_eq!(a.await.unwrap(), ["d", "e", "a", "c"]);
            assert_eq!(b.await.unwrap(), ["b"]);
        }

        #[tokio::test(start_paused = true)]
        async fn explicit_permissions_confirmation_generation_and_remote_boundary() {
            isolated!(explicit_permissions_confirmation_generation_and_remote_boundary);
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            let child = completed(&state, "child", SID);
            let stranger = VerifiedCaller::Agent {
                kind: CHILD,
                session_id: "first".into(),
                title: None,
            };
            for force in [false, true] {
                assert_eq!(
                    explicit_close(&state, &stranger, CHILD, "child", force, None).await["code"],
                    "notSupervisor"
                );
            }
            assert_eq!(
                gui_close_session(&state, CHILD, "child", true, Some(1)).await["code"],
                "sessionChanged"
            );
            let eligibility = CloseEligibility {
                record: child,
                busy: false,
            };
            assert_eq!(
                authorize_close(&caller(), &eligibility, false),
                Ok(CloseTrigger::ExplicitAgent)
            );
            assert_eq!(
                authorize_close(&VerifiedCaller::HumanScript, &eligibility, false),
                Ok(CloseTrigger::ExplicitHuman)
            );
            let _delivery = state
                .close_coord
                .begin_delivery((CHILD, "child".into()))
                .unwrap();
            for force in [false, true] {
                assert_eq!(
                    gui_close_session(&state, CHILD, "child", force, Some(0)).await["code"],
                    "deliveryInProgress"
                );
            }
            drop(_delivery);
            add_child(&state, CHILD, "busy", SID);
            assert_eq!(
                explicit_close(&state, &caller(), CHILD, "busy", false, None).await["code"],
                "sessionBusy"
            );
            let ask = gui_close_session(&state, CHILD, "busy", false, Some(0)).await;
            assert_eq!(ask["code"], "confirmationRequired");
            assert_eq!(ask["confirmReason"], "working");
            let busy = CloseEligibility {
                record: state.agents.active_record(CHILD, "busy").unwrap(),
                busy: true,
            };
            assert_eq!(
                authorize_close(&caller(), &busy, true),
                Ok(CloseTrigger::ExplicitAgent)
            );
            assert_eq!(
                authorize_close(&VerifiedCaller::HumanScript, &busy, true),
                Ok(CloseTrigger::ExplicitHuman)
            );
            state
                .agents
                .upsert_working(CHILD, "human", Some(std::process::id()), None);
            state.agents.force_idle("human");
            state
                .agents
                .set_supervisor(CHILD, "human", PARENT, SID)
                .unwrap();
            assert_eq!(
                explicit_close(&state, &caller(), CHILD, "human", true, None).await["code"],
                "notSpawnedByCollab"
            );
            assert_eq!(
                gui_close_session(&state, CHILD, "human", false, None).await["confirmReason"],
                "humanOwned"
            );
            {
                let _routing = state.collab_supervision.routing.lock().unwrap();
                let snapshot = subs::agents_snapshot_for_console(&state);
                let rows = snapshot.as_array().unwrap();
                let cap = |id: &str| {
                    rows.iter().find(|row| row["sessionId"] == id).unwrap()["closeCapability"]
                        .clone()
                };
                assert_eq!(cap("human")["closesPane"], false);
                assert_eq!(cap("human")["confirmReason"], "humanOwned");
                assert_eq!(cap("busy")["confirmReason"], "working");
                assert_eq!(
                    cap("child"),
                    json!({"supported":true,"closing":false,"needsConfirmation":false,
                    "closesPane":true,"processGen":0})
                );
                assert_eq!(cap("first")["supported"], false);
            }
            state
                .agents
                .upsert_working(AgentKind::Dsh, "shared", Some(std::process::id()), None);
            for (kind, id, code) in [
                (AgentKind::Dsh, "shared", "sharedHostProtected"),
                (CHILD, "human", "sharedHostProtected"),
                (CHILD, "first", "closeUnsupported"),
            ] {
                assert_eq!(
                    gui_close_session(&state, kind, id, true, None).await["code"],
                    code
                );
            }
            state
                .agents
                .apply_event(CHILD, LifecycleEvent::SessionEnd, "busy", None, None, 0);
            assert_eq!(
                gui_close_session(&state, CHILD, "busy", false, None).await["code"],
                "alreadyEnded"
            );
            let op = Op::CloseSession {
                agent: CHILD,
                session_id: "child".into(),
                force: false,
                expected_process_gen: Some(0),
            };
            let remote = Op::OnMac {
                host_id: "remote".into(),
                edit: Box::new(op.clone()),
            };
            assert_eq!(
                session_edit::handle(&state, remote).await.unwrap_err(),
                "remoteCloseUnsupported"
            );
            let Some(ServerMsg::SessionEdit { result: Ok(result) }) =
                ipc_event(&state, ipc::ClientMsg::SessionEdit { op }).await
            else {
                panic!()
            };
            assert_eq!(result, unauthenticated_close());
            assert!(!authenticated_close_peer(&state, std::process::id()));
            assert!(state
                .collab_audit
                .query(Some("child"), 20)
                .unwrap()
                .iter()
                .any(|e| e.reason.as_deref() == Some("notSupervisor")));
            assert!(state
                .activity_timeline
                .recent(CHILD, "child", 20)
                .iter()
                .any(|e| e.name == "close" && e.status == ActivityStatus::Error));
        }

        #[tokio::test]
        async fn force_settles_waiting_asks_and_confirmations_once() {
            isolated!(force_settles_waiting_asks_and_confirmations_once);
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            let (entry, mut answer_rx, _) = submit(&state, task("first", false));
            let ctx = ApprovalContext {
                from_kind: CHILD,
                from_session_id: "first",
                from_title: None,
                to_kind: PARENT,
                cwd: "/tmp",
                action: ApprovalAction::Adopt {
                    target_title: None,
                    target_session_id: SID,
                },
            };
            let request = ipc::ConfirmTask {
                development: None,
                caller_cwd: None,
                spec: build_approval_spec(Lang::En, &ctx),
                popup_edit: None,
                source: "test".into(),
                lang: "en".into(),
                project: "/tmp".into(),
                agent_kind: "pi".into(),
                agent_session_id: "first".into(),
                caller_pid: 0,
                memory: None,
            };
            let (confirmation, mut rx) = state
                .registry
                .create_collab_confirm(request, None, None, Duration::from_secs(60))
                .unwrap();
            assert!(!converge_ended_session(
                &state,
                CHILD,
                "first",
                1,
                CloseTrigger::ExplicitHuman,
                true,
                &success()
            ));
            assert!(state.registry.waiting_for_session("first"));
            for _ in 0..2 {
                assert!(converge_ended_session(
                    &state,
                    CHILD,
                    "first",
                    0,
                    CloseTrigger::ExplicitHuman,
                    true,
                    &success()
                ));
            }
            assert!(!state.registry.waiting_for_session("first"));
            assert!(confirmation.coordinator.is_terminal());
            assert!(rx.try_recv().is_ok());
            assert!(rx.try_recv().is_err());
            assert_eq!(answer_rx.try_recv().unwrap().exit_code, 3);
            assert_closed(&state, &entry.request_id, "childExited");
        }

        #[tokio::test]
        async fn tree_reserves_connecting_ancestors_and_hook_first_checks_generation() {
            isolated!(tree_reserves_connecting_ancestors_and_hook_first_checks_generation);
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            let rows = vec![
                json!({"kind":"claude","sessionId":SID,"lastActivity":1,"state":"working"}),
                json!({"kind":"pi","sessionId":"middle","parentKind":"claude","parentSessionId":SID,
                    "state":"ended","lastActivity":2,"spawnedByCollab":true}),
                json!({"kind":"pi","sessionId":"other","state":"idle","lastActivity":3}),
                json!({"kind":"pi","sessionId":"leaf","parentKind":"pi","parentSessionId":"middle",
                    "state":"ended","lastActivity":4,"spawnedByCollab":true}),
            ];
            let tree = list(&state, &caller(), &rows, true, true, None, 3);
            let sessions = tree["sessions"].as_array().unwrap();
            assert_eq!(sessions.len(), 3);
            assert_eq!(sessions[0]["spawnedByCollab"], false);
            assert_eq!(sessions[1]["sessionId"], "middle");
            assert_eq!(sessions[2]["sessionId"], "leaf");
            assert_eq!(sessions[2]["spawnedByCollab"], true);

            let adopted = vec![
                json!({"kind":"claude","sessionId":SID,"lastActivity":1,"state":"working"}),
                json!({"kind":"pi","sessionId":"lead","state":"idle","lastActivity":2}),
                json!({"kind":"pi","sessionId":"adopted","state":"working","lastActivity":3,
                    "parentKind":"claude","parentSessionId":SID,"supervisorKind":"pi","supervisorSessionId":"lead"}),
                json!({"kind":"pi","sessionId":"leaf","state":"working","lastActivity":4,
                    "silent":true,"parentKind":"pi","parentSessionId":"adopted"}),
            ];
            for all in [false, true] {
                let tree = list(&state, &caller(), &adopted, all, true, None, 3);
                let sessions = tree["sessions"].as_array().unwrap();
                assert_eq!(sessions[0]["sessionId"], "lead");
                assert_eq!(sessions[1]["sessionId"], "adopted");
                assert_eq!(sessions[2]["sessionId"], "leaf");
                for (depth, item) in sessions.iter().enumerate() {
                    assert_eq!(item["depth"], depth);
                }
            }
            let mut mixed = adopted;
            mixed[1]["state"] = json!("ended");
            mixed[0]["lastActivity"] = json!(3);
            let tree = list(&state, &caller(), &mixed, false, true, None, 2);
            let sessions = tree["sessions"].as_array().unwrap();
            assert_eq!(sessions[0]["sessionId"], "adopted");
            assert_eq!(sessions[0]["depth"], 0);
            assert_eq!(sessions[1]["sessionId"], "leaf");
            assert_eq!(sessions[1]["depth"], 1);
            state.agents.upsert_working(CHILD, "hook", Some(101), None);
            state
                .pending_spawns
                .lock()
                .unwrap()
                .reserve("launch".into(), pending())
                .unwrap();
            assert!(!observe_spawn(&state, Some("launch"), CHILD, "hook", None, None, false).bound);
            state.agents.apply_event(
                CHILD,
                LifecycleEvent::SessionStart,
                "hook",
                Some(102),
                None,
                0,
            );
            let pending = state.pending_spawns.lock().unwrap();
            let entry = &pending.0["launch"];
            let (_, id, generation) = entry.resolved_session.as_ref().unwrap();
            assert!(!entry.bind(&state, id, *generation));
            assert!(
                !state
                    .agents
                    .active_record(CHILD, id)
                    .unwrap()
                    .spawned_by_collab
            );
        }

        #[tokio::test]
        async fn restored_supervision_checkpoint_preserves_original_turn_generation() {
            isolated!(restored_supervision_checkpoint_preserves_original_turn_generation);
            use crate::daemon::recovery::{Call, Request, RequestContext, Store, Task};
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(Store::open(&dir.path().join("recovery.sqlite3")).unwrap());
            let state = fixture(dir.path());
            add_child(&state, CHILD, "child", SID);
            let req = task("child", true);
            let req_id = "req-gen-1".to_string();
            store
                .accept(
                    &Request {
                        id: req_id.clone(),
                        task: Task::Ask(Box::new(req.clone())),
                        show: None,
                        created_at_ms: 1,
                    },
                    &Call::new(),
                    "task",
                )
                .unwrap();
            let ctx = RequestContext::new(store.clone(), req_id.clone(), false);
            let (entry, _rx, supervised) =
                register_ask(&state, req.clone(), None, None, Some(ctx.clone()), false).unwrap();
            assert!(supervised);
            let saved: Value = ctx.load("supervision").unwrap().unwrap();
            assert_eq!(saved["processGen"], json!(0));
            assert_eq!(saved["turnGen"], json!(1));
            drop(entry);

            // Simulate a newer turn opening before daemon restoration finishes.
            let state2 = fixture(dir.path());
            add_child(&state2, CHILD, "child", SID);
            state2.agents.apply_observed(
                CHILD,
                LifecycleEvent::TurnStart,
                "child",
                None,
                None,
                200,
                Some(&Observation {
                    turn_id: Some("turn-b".into()),
                    ..Default::default()
                }),
            );
            let restore_ctx = RequestContext::new(store.clone(), req_id, true);
            let (restored, _rx2, supervised2) =
                register_ask(&state2, req, None, None, Some(restore_ctx), true).unwrap();
            assert!(supervised2);
            let reply = answer(&state2, &restored.request_id, json!({"approveEnd": true}));
            assert_eq!(reply["action"], "replied");
            assert_eq!(reply["reason"], "sessionChanged");
            assert!(!state2.agents.is_approved_end(CHILD, "child"));

            // Pre-upgrade checkpoints lacking processGen/turnGen also refuse automatic approval.
            let legacy_req = task("child", true);
            let legacy_id = "req-gen-legacy".to_string();
            store
                .accept(
                    &Request {
                        id: legacy_id.clone(),
                        task: Task::Ask(Box::new(legacy_req.clone())),
                        show: None,
                        created_at_ms: 2,
                    },
                    &Call::new(),
                    "task",
                )
                .unwrap();
            let legacy_ctx = RequestContext::new(store, legacy_id, true);
            legacy_ctx
                .save("supervision", &json!({"human": false, "note": Value::Null}))
                .unwrap();
            let (legacy_entry, _rx3, legacy_sup) =
                register_ask(&state2, legacy_req, None, None, Some(legacy_ctx), true).unwrap();
            assert!(legacy_sup);
            let legacy_reply = answer(
                &state2,
                &legacy_entry.request_id,
                json!({"approveEnd": true}),
            );
            assert_eq!(legacy_reply["action"], "replied");
            assert_eq!(legacy_reply["reason"], "sessionChanged");
            assert!(!state2.agents.is_approved_end(CHILD, "child"));
        }

        #[test]
        fn windows_gui_host_authenticates_after_launcher_exits_without_weakening_scripts_or_agents()
        {
            let exe = "/opt/askhuman/AskHuman.exe";
            // Login launcher (wscript.exe) exited, so Toolhelp ancestry stops before root (None),
            // while kernel GetNamedPipeServerProcessId confirms this PID owns `gui-host`.
            assert!(authenticated_windows_gui_host(
                4242,
                Some(exe),
                exe,
                None,
                Some(4242)
            ));
            // An orphaned CLI script whose parent exited does not own the `gui-host` pipe.
            assert!(!authenticated_windows_gui_host(
                4242,
                Some(exe),
                exe,
                None,
                Some(9999)
            ));
            assert!(!authenticated_windows_gui_host(
                4242,
                Some(exe),
                exe,
                None,
                None
            ));
            // Any detected Agent or shared-host ancestor stays rejected even if pipe PID matches.
            assert!(!authenticated_windows_gui_host(
                4242,
                Some(exe),
                exe,
                Some(detect::CollabAncestry::Session(AgentKind::Codex, 77)),
                Some(4242)
            ));
            assert!(!authenticated_windows_gui_host(
                4242,
                Some(exe),
                exe,
                Some(detect::CollabAncestry::Shared(Some(AgentKind::Codex))),
                Some(4242)
            ));
            // Mismatched executable or zero PID stays rejected.
            assert!(!authenticated_windows_gui_host(
                4242,
                Some("/tmp/other.exe"),
                exe,
                None,
                Some(4242)
            ));
            assert!(!authenticated_windows_gui_host(
                0,
                Some(exe),
                exe,
                None,
                Some(0)
            ));
        }

        #[tokio::test]
        async fn antigravity_parked_background_wakeup_preserves_approved_end_while_user_input_revokes_it(
        ) {
            isolated!(
                antigravity_parked_background_wakeup_preserves_approved_end_while_user_input_revokes_it
            );
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            let home = dirs::home_dir().unwrap();
            let agy_id = "11111111-1111-4111-8111-111111111111";
            let transcript = home
                .join(".gemini/antigravity-cli/brain")
                .join(agy_id)
                .join(".system_generated/logs/transcript_full.jsonl");
            std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
            std::fs::write(
                &transcript,
                format!(
                    "{}\n{}\n",
                    json!({"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE"}),
                    json!({"step_index":4,"source":"SYSTEM","type":"SYSTEM_MESSAGE","status":"DONE"}),
                ),
            )
            .unwrap();
            let transcript_str = transcript.display().to_string();

            // 1. Spawn Antigravity child and open turn 1 with prompt hash H1.
            add_child(&state, AgentKind::Antigravity, agy_id, SID);
            let turn_start_h1 = serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "antigravity",
                "event": "turn-start",
                "session_id": agy_id,
                "prompt_sha256": "hash-1",
                "transcript_path": transcript_str,
            }))
            .unwrap();
            ipc_event(&state, turn_start_h1).await;
            let gen_after_start = state
                .agents
                .active_record(AgentKind::Antigravity, agy_id)
                .unwrap()
                .turn_gen;

            // 2. Child pauses on backgrounded `AskHuman --whats-next` (`Stop(fullyIdle=false)`).
            let pause = serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "antigravity",
                "event": "activity",
                "session_id": agy_id,
                "transcript_path": transcript_str,
                "observation": {
                    "deferredEnd": observed(TurnOutcome::Completed).result
                },
            }))
            .unwrap();
            ipc_event(&state, pause).await;
            assert!(state.antigravity_trees.is_paused(agy_id));

            // 3. Supervisor approves end while child is parked on the backgrounded whats-next.
            let approved = state
                .agents
                .approve_end(AgentKind::Antigravity, agy_id, 101, None)
                .unwrap();
            assert_eq!(approved.turn_gen, gen_after_start);

            // 4. Child wakes up on `<SYSTEM_MESSAGE>`: Antigravity sends PreInvocation(0) ->
            //    `turn-start` with the unchanged `prompt_sha256` and SYSTEM_MESSAGE at tail.
            let wakeup = serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "antigravity",
                "event": "turn-start",
                "session_id": agy_id,
                "prompt_sha256": "hash-1",
                "transcript_path": transcript_str,
            }))
            .unwrap();
            ipc_event(&state, wakeup).await;
            let mid = state
                .agents
                .active_record(AgentKind::Antigravity, agy_id)
                .unwrap();
            assert_eq!(mid.turn_gen, gen_after_start);
            assert!(mid.approved_end.is_some());

            // 5. Child finishes with `Stop(fullyIdle=true)` -> `due_at` is armed.
            let end = serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "antigravity",
                "event": "turn-end",
                "session_id": agy_id,
                "transcript_path": transcript_str,
                "observation": {
                    "result": {"outcome": "completed", "at": 0}
                },
            }))
            .unwrap();
            ipc_event(&state, end).await;
            let settled = state
                .agents
                .active_record(AgentKind::Antigravity, agy_id)
                .unwrap();
            assert_eq!(settled.state, AgentState::Idle);
            let armed = settled
                .approved_end
                .expect("approved_end should survive background wakeup and arm due_at");
            assert_eq!(armed.turn_gen, gen_after_start);
            assert_eq!(armed.due_at, Some(armed.completed_at.unwrap() + 600));

            // 6. A fresh USER_INPUT while paused (even repeating the exact same prompt hash)
            //    must still start a new turn and revoke approved_end.
            let agy_id2 = "22222222-2222-4222-8222-222222222222";
            let transcript2 = home
                .join(".gemini/antigravity-cli/brain")
                .join(agy_id2)
                .join(".system_generated/logs/transcript_full.jsonl");
            std::fs::create_dir_all(transcript2.parent().unwrap()).unwrap();
            std::fs::write(
                &transcript2,
                format!(
                    "{}\n",
                    json!({"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE"}),
                ),
            )
            .unwrap();
            let transcript2_str = transcript2.display().to_string();
            add_child(&state, AgentKind::Antigravity, agy_id2, SID);
            let start2 = serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "antigravity",
                "event": "turn-start",
                "session_id": agy_id2,
                "prompt_sha256": "hash-same",
                "transcript_path": transcript2_str,
            }))
            .unwrap();
            ipc_event(&state, start2).await;
            let pause2 = serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "antigravity",
                "event": "activity",
                "session_id": agy_id2,
                "transcript_path": transcript2_str,
                "observation": {
                    "deferredEnd": observed(TurnOutcome::Completed).result
                },
            }))
            .unwrap();
            ipc_event(&state, pause2).await;
            state
                .agents
                .approve_end(AgentKind::Antigravity, agy_id2, 201, None)
                .unwrap();
            // Same prompt hash, but transcript tail is a real USER_INPUT step.
            let human_turn = serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "antigravity",
                "event": "turn-start",
                "session_id": agy_id2,
                "prompt_sha256": "hash-same",
                "transcript_path": transcript2_str,
            }))
            .unwrap();
            ipc_event(&state, human_turn).await;
            assert!(state
                .agents
                .active_record(AgentKind::Antigravity, agy_id2)
                .unwrap()
                .approved_end
                .is_none());
        }

        #[tokio::test]
        async fn antigravity_in_flight_askhuman_survives_task_stale_and_arms_auto_close() {
            isolated!(antigravity_in_flight_askhuman_survives_task_stale_and_arms_auto_close);
            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            let home = dirs::home_dir().unwrap();
            let agy_id = "33333333-3333-4333-8333-333333333333";
            let orphan_id = "44444444-4444-4444-8444-444444444444";
            let transcript = home
                .join(".gemini/antigravity-cli/brain")
                .join(agy_id)
                .join(".system_generated/logs/transcript_full.jsonl");
            std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
            std::fs::write(
                &transcript,
                format!(
                    "{}\n{}\n",
                    json!({"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE"}),
                    json!({"step_index":4,"source":"SYSTEM","type":"SYSTEM_MESSAGE","status":"DONE"}),
                ),
            )
            .unwrap();
            let transcript_str = transcript.display().to_string();

            // 1. Spawn Antigravity child and open turn 1 with prompt hash H1.
            add_child(&state, AgentKind::Antigravity, agy_id, SID);
            let turn_start = serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "antigravity",
                "event": "turn-start",
                "session_id": agy_id,
                "prompt_sha256": "hash-overnight",
                "transcript_path": transcript_str,
            }))
            .unwrap();
            ipc_event(&state, turn_start).await;
            let gen_after_start = state
                .agents
                .active_record(AgentKind::Antigravity, agy_id)
                .unwrap()
                .turn_gen;

            // 2. Child submits a supervised `AskHuman --whats-next` and parks on `Stop(fullyIdle=false)`.
            let mut whats_next = task(agy_id, true);
            whats_next.agent_kind = Some("antigravity".into());
            let (entry, _rx, supervised) = submit(&state, whats_next);
            assert!(supervised);
            let pause = serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "antigravity",
                "event": "activity",
                "session_id": agy_id,
                "transcript_path": transcript_str,
                "observation": {
                    "deferredEnd": observed(TurnOutcome::Completed).result
                },
            }))
            .unwrap();
            ipc_event(&state, pause).await;
            state.antigravity_trees.park_for_test(agy_id);
            state.antigravity_trees.park_for_test(orphan_id);
            assert!(state.antigravity_trees.is_paused(agy_id));
            assert!(state.antigravity_trees.is_paused(orphan_id));

            // 3. Simulate > TASK_STALE (2h) waiting overnight while daemon keepalive ticks run.
            //    Also verify an ended independent session whose request stays registered does NOT
            //    keep refreshing its paused tree state.
            let ended_id = "55555555-5555-4555-8555-555555555555";
            state
                .agents
                .upsert_working(AgentKind::Antigravity, ended_id, None, None);
            let mut ended_task = task(ended_id, false);
            ended_task.agent_kind = Some("antigravity".into());
            let (ended_entry, _ended_rx, ended_sup) = submit(&state, ended_task);
            assert!(!ended_sup);
            state.antigravity_trees.park_for_test(ended_id);
            let ended_evt = serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "antigravity",
                "event": "session-end",
                "session_id": ended_id,
            }))
            .unwrap();
            ipc_event(&state, ended_evt).await;
            assert!(!state
                .agents
                .has_active_session(AgentKind::Antigravity, ended_id));

            let stale = crate::daemon::server_impl::antigravity_tree::TASK_STALE_FOR_TEST;
            state
                .antigravity_trees
                .age_for_test(stale - Duration::from_secs(10));
            crate::daemon::server_impl::refresh_in_flight_keepalive(&state);
            state
                .antigravity_trees
                .age_for_test(Duration::from_secs(20));
            crate::daemon::server_impl::antigravity_tree::sweep(&state);

            // In-flight AskHuman keeps active paused + parked tasks alive; orphan and ended expire.
            assert!(
                state.antigravity_trees.is_paused(agy_id),
                "in-flight AskHuman must keep Antigravity paused state alive past TASK_STALE"
            );
            assert!(state.antigravity_trees.parked_on_tasks(agy_id));
            assert!(
                !state.antigravity_trees.is_paused(orphan_id),
                "orphaned paused state without an in-flight request must expire after TASK_STALE"
            );
            assert!(!state.antigravity_trees.parked_on_tasks(orphan_id));
            assert!(
                !state.antigravity_trees.is_paused(ended_id),
                "ended session paused state must expire even if an independent request remains"
            );
            state.registry.remove(&ended_entry.request_id);

            // 4. Supervisor approves end via reply, and request bookkeeping removes the entry.
            let replied = answer(&state, &entry.request_id, json!({"approveEnd": true}));
            assert_eq!(replied["ok"], true, "{replied}");
            assert!(entry.coordinator.is_finalizing());
            state.registry.remove(&entry.request_id);
            assert!(!state
                .registry
                .in_flight_agent_session_ids()
                .contains(&agy_id.to_string()));

            // 5. Child wakes on `<SYSTEM_MESSAGE>`: PreInvocation(0) must keep turn_gen and approved_end.
            let wakeup = serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "antigravity",
                "event": "turn-start",
                "session_id": agy_id,
                "prompt_sha256": "hash-overnight",
                "transcript_path": transcript_str,
            }))
            .unwrap();
            ipc_event(&state, wakeup).await;
            let mid = state
                .agents
                .active_record(AgentKind::Antigravity, agy_id)
                .unwrap();
            assert_eq!(mid.turn_gen, gen_after_start);
            assert!(mid.approved_end.is_some());

            // 6. Final `Stop(fullyIdle=true)` arms `due_at`.
            let end = serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "antigravity",
                "event": "turn-end",
                "session_id": agy_id,
                "transcript_path": transcript_str,
                "observation": {
                    "result": {"outcome": "completed", "at": 0}
                },
            }))
            .unwrap();
            ipc_event(&state, end).await;
            let settled = state
                .agents
                .active_record(AgentKind::Antigravity, agy_id)
                .unwrap();
            assert_eq!(settled.state, AgentState::Idle);
            let armed = settled
                .approved_end
                .expect("approved_end must survive >TASK_STALE wait and arm due_at");
            assert_eq!(armed.turn_gen, gen_after_start);
            assert_eq!(armed.due_at, Some(armed.completed_at.unwrap() + 600));
        }

        #[tokio::test]
        async fn codex_shared_app_server_stale_launch_id_binds_new_spawn_without_poisoning_others()
        {
            isolated!(
                codex_shared_app_server_stale_launch_id_binds_new_spawn_without_poisoning_others
            );
            use crate::agents::detect::PidResolution;
            use sha2::{Digest, Sha256};

            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            let shared_pid = 99_001;
            let stale_launch = "11111111-1111-4111-8111-111111111111";
            let fresh_launch = "22222222-2222-4222-8222-222222222222";
            let wt_a = dir.path().join("wt-codex-a");
            std::fs::create_dir_all(&wt_a).unwrap();
            let wt_a_canon = std::fs::canonicalize(&wt_a)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let task = "Fix shared Codex app-server launch binding";
            let task_sha = format!("{:x}", Sha256::digest(task.as_bytes()));

            // Earlier Codex launch already claimed `stale_launch`.
            state.agents.upsert_working(
                AgentKind::Codex,
                "old-child",
                None,
                Some(wt_a_canon.clone()),
            );
            assert!(state.agents.set_launch_id("old-child", stale_launch));

            // Reserve then arm a fresh Codex collab spawn in `wt_a`.
            let rex_block = OwnedRexBlock {
                server: None,
                session_id: "rex".into(),
                window_id: "win-1".into(),
                block_id: "block-fresh".into(),
                parent_window_id: Some("win-1".into()),
                parent_block_id: Some("master".into()),
                dedicated_window: false,
                launch_id: fresh_launch.into(),
            };
            let entry = PendingSpawn {
                agent: AgentKind::Codex,
                permission: SpawnPermission::AgentDefault,
                cwd: wt_a_canon.clone(),
                task_sha256: task_sha.clone(),
                min_session_seq: state.agents.next_seq(),
                armed: false,
                parent_kind: Some(PARENT),
                parent_session_id: Some(SID.into()),
                spawn_label: Some("codex-track".into()),
                title: None,
                spawn_depth: 1,
                supervisor: Some((PARENT, SID.into())),
                placement_label: Some("Rex · split".into()),
                terminal: Some("rex".into()),
                keep_open: false,
                process_ownership: Some(LaunchProcessOwnership {
                    launch_id: fresh_launch.into(),
                    has_wrapper: true,
                    ctrl_socket_path: None,
                }),
                rex: Some(rex_block),
                created_at: Instant::now(),
                waiting_trust: false,
                resolved_session: None,
            };
            state
                .pending_spawns
                .lock()
                .unwrap()
                .reserve("audit-key".into(), entry)
                .unwrap();

            // Before `arm()`, an un-armed reservation must not be matched by content hash.
            state.agents.cache_pid_resolution_for_test(
                "premature-child",
                shared_pid,
                PidResolution::SharedHost,
            );
            ipc_event(
                &state,
                serde_json::from_value(json!({
                    "type": "agentEvent",
                    "agent": "codex",
                    "event": "turn-start",
                    "session_id": "premature-child",
                    "hint_pid": shared_pid,
                    "cwd": wt_a_canon,
                    "launch_id": stale_launch,
                    "prompt_sha256": task_sha,
                }))
                .unwrap(),
            )
            .await;
            assert!(
                !state
                    .agents
                    .active_record(AgentKind::Codex, "premature-child")
                    .unwrap()
                    .spawned_by_collab
            );

            state
                .pending_spawns
                .lock()
                .unwrap()
                .arm("audit-key", fresh_launch)
                .unwrap();

            // A dedicated (non-SharedHost) session without LAUNCH_ID_ENV must not hijack the
            // armed spawn by prompt hash alone.
            ipc_event(
                &state,
                serde_json::from_value(json!({
                    "type": "agentEvent",
                    "agent": "codex",
                    "event": "turn-start",
                    "session_id": "dedicated-unrelated",
                    "pid": 4242,
                    "cwd": wt_a_canon,
                    "prompt_sha256": task_sha,
                }))
                .unwrap(),
            )
            .await;
            assert!(
                !state
                    .agents
                    .active_record(AgentKind::Codex, "dedicated-unrelated")
                    .unwrap()
                    .spawned_by_collab
            );

            // Shared app-server fires SessionStart and UserPromptSubmit carrying stale_launch.
            state.agents.cache_pid_resolution_for_test(
                "fresh-codex-child",
                shared_pid,
                PidResolution::SharedHost,
            );
            let session_start = serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "codex",
                "event": "session-start",
                "session_id": "fresh-codex-child",
                "hint_pid": shared_pid,
                "cwd": wt_a_canon,
                "launch_id": stale_launch,
            }))
            .unwrap();
            ipc_event(&state, session_start).await;

            let turn_start = serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "codex",
                "event": "turn-start",
                "session_id": "fresh-codex-child",
                "hint_pid": shared_pid,
                "cwd": wt_a_canon,
                "launch_id": stale_launch,
                "prompt_sha256": task_sha,
            }))
            .unwrap();
            ipc_event(&state, turn_start).await;

            let child = state
                .agents
                .active_record(AgentKind::Codex, "fresh-codex-child")
                .expect("fresh codex child registered");
            assert!(child.spawned_by_collab);
            assert_eq!(child.parent_session_id.as_deref(), Some(SID));
            assert_eq!(child.supervisor_session_id.as_deref(), Some(SID));
            assert_eq!(child.spawn_label.as_deref(), Some("codex-track"));
            assert_eq!(child.spawn_depth, Some(1));
            assert_eq!(child.placement_label.as_deref(), Some("Rex · split"));
            assert_eq!(child.launch_id.as_deref(), Some(fresh_launch));
            assert_eq!(child.terminal.as_deref(), Some("rex"));

            // A later ordinary user session on the same shared app-server inherits stale_launch
            // and must stay completely unbound and unpoisoned.
            state.agents.cache_pid_resolution_for_test(
                "ordinary-user-codex",
                shared_pid,
                PidResolution::SharedHost,
            );
            let user_turn = serde_json::from_value(json!({
                "type": "agentEvent",
                "agent": "codex",
                "event": "turn-start",
                "session_id": "ordinary-user-codex",
                "hint_pid": shared_pid,
                "cwd": wt_a_canon,
                "launch_id": stale_launch,
                "prompt_sha256": format!("{:x}", Sha256::digest(b"unrelated user question")),
            }))
            .unwrap();
            ipc_event(&state, user_turn).await;

            let user = state
                .agents
                .active_record(AgentKind::Codex, "ordinary-user-codex")
                .expect("ordinary user codex registered");
            assert!(!user.spawned_by_collab);
            assert_eq!(user.parent_session_id, None);
            assert_eq!(user.supervisor_session_id, None);
            assert_eq!(user.launch_id, None);
        }

        #[tokio::test]
        async fn codex_shared_app_server_isolates_concurrent_spawns_and_ordinary_sessions() {
            isolated!(codex_shared_app_server_isolates_concurrent_spawns_and_ordinary_sessions);
            use crate::agents::detect::PidResolution;
            use sha2::{Digest, Sha256};

            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            let shared_pid = 99_100;
            let stale_launch = "aaaaaaaa-1111-4111-8111-111111111111";
            let launch_a = "bbbbbbbb-2222-4222-8222-222222222222";
            let launch_b = "cccccccc-3333-4333-8333-333333333333";
            let launch_x = "dddddddd-4444-4444-8444-444444444444";
            let launch_y = "eeeeeeee-5555-4555-8555-555555555555";
            let launch_trust = "ffffffff-6666-4666-8666-666666666666";

            let wt_a = dir.path().join("wt-a");
            let wt_b = dir.path().join("wt-b");
            let wt_same = dir.path().join("wt-same");
            for path in [&wt_a, &wt_b, &wt_same] {
                std::fs::create_dir_all(path).unwrap();
            }
            let canon = |p: &std::path::Path| {
                std::fs::canonicalize(p)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            };
            let wt_a = canon(&wt_a);
            let wt_b = canon(&wt_b);
            let wt_same = canon(&wt_same);
            let hash = |s: &str| format!("{:x}", Sha256::digest(s.as_bytes()));

            // Pre-existing ordinary session in wt_a started BEFORE any pending spawn.
            state.agents.cache_pid_resolution_for_test(
                "preexisting-user",
                shared_pid,
                PidResolution::SharedHost,
            );
            ipc_event(
                &state,
                serde_json::from_value(json!({
                    "type": "agentEvent",
                    "agent": "codex",
                    "event": "session-start",
                    "session_id": "preexisting-user",
                    "hint_pid": shared_pid,
                    "cwd": wt_a,
                    "launch_id": stale_launch,
                }))
                .unwrap(),
            )
            .await;

            // Arm two concurrent spawns in different worktrees with the EXACT SAME prompt,
            // plus two concurrent spawns in the SAME worktree with different prompts,
            // plus one pending spawn waiting at a trust prompt.
            let arm_codex = |id: &str, cwd: &str, label: &str, task: &str, terminal: &str| {
                let rex = (terminal == "rex").then(|| OwnedRexBlock {
                    server: None,
                    session_id: "rex".into(),
                    window_id: "win".into(),
                    block_id: format!("blk-{label}"),
                    parent_window_id: Some("win".into()),
                    parent_block_id: Some("master".into()),
                    dedicated_window: false,
                    launch_id: id.into(),
                });
                let entry = PendingSpawn {
                    agent: AgentKind::Codex,
                    permission: SpawnPermission::AgentDefault,
                    cwd: cwd.into(),
                    task_sha256: hash(task),
                    min_session_seq: state.agents.next_seq(),
                    armed: true,
                    parent_kind: Some(PARENT),
                    parent_session_id: Some(SID.into()),
                    spawn_label: Some(label.into()),
                    title: None,
                    spawn_depth: 1,
                    supervisor: Some((PARENT, SID.into())),
                    placement_label: Some(format!("{terminal} · split")),
                    terminal: Some(terminal.into()),
                    keep_open: false,
                    process_ownership: None,
                    rex,
                    created_at: Instant::now(),
                    waiting_trust: false,
                    resolved_session: None,
                };
                state
                    .pending_spawns
                    .lock()
                    .unwrap()
                    .reserve(id.into(), entry)
                    .unwrap();
            };

            arm_codex(launch_a, &wt_a, "worker-a", "shared task text", "rex");
            arm_codex(launch_b, &wt_b, "worker-b", "shared task text", "rex");
            arm_codex(launch_x, &wt_same, "worker-x", "task X", "apple-terminal");
            arm_codex(launch_y, &wt_same, "worker-y", "task Y", "rex");
            arm_codex(launch_trust, &wt_a, "trust-child", "gated task", "rex");

            // 1. Pre-existing user session submitting the exact same prompt in wt_a must NOT
            //    hijack launch_a (seq < min_session_seq) and must not be poisoned by stale_launch.
            ipc_event(
                &state,
                serde_json::from_value(json!({
                    "type": "agentEvent",
                    "agent": "codex",
                    "event": "turn-start",
                    "session_id": "preexisting-user",
                    "hint_pid": shared_pid,
                    "cwd": wt_a,
                    "launch_id": stale_launch,
                    "prompt_sha256": hash("shared task text"),
                }))
                .unwrap(),
            )
            .await;
            let pre = state
                .agents
                .active_record(AgentKind::Codex, "preexisting-user")
                .unwrap();
            assert!(!pre.spawned_by_collab);
            assert_eq!(pre.launch_id, None);

            // 2. Brand-new ordinary user session in wt_a even carrying `launch_trust` via the
            //    shared app-server env must NOT hijack `launch_trust` on SessionStart or with an
            //    unrelated prompt on TurnStart.
            state.agents.cache_pid_resolution_for_test(
                "new-ordinary-user",
                shared_pid,
                PidResolution::SharedHost,
            );
            for (event, prompt) in [
                ("session-start", None),
                ("turn-start", Some(hash("ordinary user prompt"))),
            ] {
                ipc_event(
                    &state,
                    serde_json::from_value(json!({
                        "type": "agentEvent",
                        "agent": "codex",
                        "event": event,
                        "session_id": "new-ordinary-user",
                        "hint_pid": shared_pid,
                        "cwd": wt_a,
                        "launch_id": launch_trust,
                        "prompt_sha256": prompt,
                    }))
                    .unwrap(),
                )
                .await;
            }
            let ordinary = state
                .agents
                .active_record(AgentKind::Codex, "new-ordinary-user")
                .unwrap();
            assert!(!ordinary.spawned_by_collab);
            assert_eq!(ordinary.parent_session_id, None);
            assert_eq!(ordinary.launch_id, None);

            // 3. Concurrent spawns arrive out of order: worker-b (stale env), worker-a (no env),
            //    worker-y (stale env), worker-x (no env), and trust-child (after user confirmed).
            let fire = |sid: &str, cwd: &str, env_launch: Option<&str>, task: &str| {
                state.agents.cache_pid_resolution_for_test(
                    sid,
                    shared_pid,
                    PidResolution::SharedHost,
                );
                let s_start = serde_json::from_value(json!({
                    "type": "agentEvent",
                    "agent": "codex",
                    "event": "session-start",
                    "session_id": sid,
                    "hint_pid": shared_pid,
                    "cwd": cwd,
                    "launch_id": env_launch,
                }))
                .unwrap();
                let t_start = serde_json::from_value(json!({
                    "type": "agentEvent",
                    "agent": "codex",
                    "event": "turn-start",
                    "session_id": sid,
                    "hint_pid": shared_pid,
                    "cwd": cwd,
                    "launch_id": env_launch,
                    "prompt_sha256": hash(task),
                }))
                .unwrap();
                (s_start, t_start)
            };

            for (sid, cwd, env_launch, task) in [
                (
                    "child-b",
                    wt_b.as_str(),
                    Some(stale_launch),
                    "shared task text",
                ),
                ("child-a", wt_a.as_str(), None, "shared task text"),
                ("child-y", wt_same.as_str(), Some(stale_launch), "task Y"),
                ("child-x", wt_same.as_str(), None, "task X"),
                (
                    "child-trust",
                    wt_a.as_str(),
                    Some(stale_launch),
                    "gated task",
                ),
            ] {
                let (s_start, t_start) = fire(sid, cwd, env_launch, task);
                ipc_event(&state, s_start).await;
                // Must not bind or inherit stale launch_id on SessionStart under SharedHost.
                let mid = state.agents.active_record(AgentKind::Codex, sid).unwrap();
                assert!(!mid.spawned_by_collab, "{sid} bound prematurely");
                assert_eq!(mid.launch_id, None, "{sid} poisoned on SessionStart");
                ipc_event(&state, t_start).await;
            }

            for (sid, expected_launch, expected_label, expected_terminal) in [
                ("child-a", launch_a, "worker-a", "rex"),
                ("child-b", launch_b, "worker-b", "rex"),
                ("child-x", launch_x, "worker-x", "apple-terminal"),
                ("child-y", launch_y, "worker-y", "rex"),
                ("child-trust", launch_trust, "trust-child", "rex"),
            ] {
                let rec = state.agents.active_record(AgentKind::Codex, sid).unwrap();
                assert!(rec.spawned_by_collab, "{sid}");
                assert_eq!(rec.parent_session_id.as_deref(), Some(SID), "{sid}");
                assert_eq!(rec.supervisor_session_id.as_deref(), Some(SID), "{sid}");
                assert_eq!(rec.spawn_label.as_deref(), Some(expected_label), "{sid}");
                assert_eq!(rec.launch_id.as_deref(), Some(expected_launch), "{sid}");
                assert_eq!(rec.terminal.as_deref(), Some(expected_terminal), "{sid}");
            }
            assert_eq!(
                wait_for_spawn(&state, launch_a).await.as_deref(),
                Some("child-a")
            );
            assert_eq!(
                wait_for_spawn(&state, launch_b).await.as_deref(),
                Some("child-b")
            );
        }

        #[tokio::test]
        async fn codex_shared_app_server_handles_fast_hook_before_placement_and_pending_launch() {
            isolated!(
                codex_shared_app_server_handles_fast_hook_before_placement_and_pending_launch
            );
            use crate::agents::detect::PidResolution;
            use sha2::{Digest, Sha256};

            let dir = tempfile::tempdir().unwrap();
            let state = fixture(dir.path());
            let shared_pid = 99_200;
            let stale_launch = "11111111-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
            let fast_launch = "22222222-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
            let task_launch = "33333333-cccc-4ccc-8ccc-cccccccccccc";
            let wt = std::fs::canonicalize(dir.path())
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let fast_task = "fast child before placement returns";
            let fast_sha = format!("{:x}", Sha256::digest(fast_task.as_bytes()));

            // Order B: PendingSpawn armed before placement_label/terminal/rex arrive.
            let pending = PendingSpawn {
                agent: AgentKind::Codex,
                permission: SpawnPermission::AgentDefault,
                cwd: wt.clone(),
                task_sha256: fast_sha.clone(),
                min_session_seq: state.agents.next_seq(),
                armed: true,
                parent_kind: Some(PARENT),
                parent_session_id: Some(SID.into()),
                spawn_label: Some("fast".into()),
                title: None,
                spawn_depth: 1,
                supervisor: Some((PARENT, SID.into())),
                placement_label: None,
                terminal: None,
                keep_open: false,
                process_ownership: None,
                rex: None,
                created_at: Instant::now(),
                waiting_trust: false,
                resolved_session: None,
            };
            state
                .pending_spawns
                .lock()
                .unwrap()
                .reserve(fast_launch.into(), pending)
                .unwrap();

            state.agents.cache_pid_resolution_for_test(
                "fast-child",
                shared_pid,
                PidResolution::SharedHost,
            );
            ipc_event(
                &state,
                serde_json::from_value(json!({
                    "type": "agentEvent",
                    "agent": "codex",
                    "event": "turn-start",
                    "session_id": "fast-child",
                    "hint_pid": shared_pid,
                    "cwd": wt,
                    "launch_id": stale_launch,
                    "prompt_sha256": fast_sha,
                }))
                .unwrap(),
            )
            .await;

            // Even before placement returns, launch_id is bound to fast_launch (never stale_launch).
            let mid = state
                .agents
                .active_record(AgentKind::Codex, "fast-child")
                .unwrap();
            assert_eq!(mid.launch_id.as_deref(), Some(fast_launch));
            assert!(!mid.spawned_by_collab);

            // Fast child finishes its turn before terminal placement completes.
            ipc_event(
                &state,
                serde_json::from_value(json!({
                    "type": "agentEvent",
                    "agent": "codex",
                    "event": "turn-end",
                    "session_id": "fast-child",
                    "hint_pid": shared_pid,
                    "cwd": wt,
                    "launch_id": stale_launch,
                }))
                .unwrap(),
            )
            .await;

            // Now terminal placement finishes and binds the resolved session, publishing the
            // completion notice that arrived before supervision was attached.
            {
                let mut routing = state.collab_supervision.routing.lock().unwrap();
                let mut pending = state.pending_spawns.lock().unwrap();
                let p = pending.0.get_mut(fast_launch).unwrap();
                p.placement_label = Some("Rex · dock".into());
                p.terminal = Some("rex".into());
                p.rex = Some(OwnedRexBlock {
                    server: None,
                    session_id: "rex".into(),
                    window_id: "win".into(),
                    block_id: "blk-fast".into(),
                    parent_window_id: Some("win".into()),
                    parent_block_id: Some("master".into()),
                    dedicated_window: false,
                    launch_id: fast_launch.into(),
                });
                let (kind, sid, generation) = p.resolved_session.clone().unwrap();
                assert!(p.bind(&state, &sid, generation));
                drop(pending);
                replay_settled_turn_end_under_routing(&state, &mut routing, kind, &sid);
            }
            let bound = state
                .agents
                .active_record(AgentKind::Codex, "fast-child")
                .unwrap();
            assert!(bound.spawned_by_collab);
            assert_eq!(bound.parent_session_id.as_deref(), Some(SID));
            assert_eq!(bound.placement_label.as_deref(), Some("Rex · dock"));
            assert_eq!(bound.terminal.as_deref(), Some("rex"));
            assert_eq!(bound.launch_id.as_deref(), Some(fast_launch));
            let notices = state.collab_supervision.notices(&(PARENT, SID.into()));
            assert!(
                notices.iter().any(|n| n.child_session_id == "fast-child"),
                "expected missed TurnEnd notice after Order B placement"
            );

            // Non-collab PendingLaunchWatch under SharedHost also recovers the true launch_id
            // via (Codex, cwd, prompt_sha256) without adopting stale_launch.
            let standalone_task = "standalone task from new task window";
            let standalone_sha = format!("{:x}", Sha256::digest(standalone_task.as_bytes()));
            let pre_watch_sid = "preexisting-before-watch";
            state.agents.cache_pid_resolution_for_test(
                pre_watch_sid,
                shared_pid,
                PidResolution::SharedHost,
            );
            ipc_event(
                &state,
                serde_json::from_value(json!({
                    "type": "agentEvent",
                    "agent": "codex",
                    "event": "session-start",
                    "session_id": pre_watch_sid,
                    "hint_pid": shared_pid,
                    "cwd": wt,
                }))
                .unwrap(),
            )
            .await;

            let min_watch_seq = state.agents.next_seq();
            state.pending_launches.lock().unwrap().push(
                crate::daemon::server_impl::PendingLaunchWatch {
                    id: task_launch.into(),
                    channel: None,
                    ios: None,
                    kind: AgentKind::Codex,
                    cwd: wt.clone(),
                    task_sha256: standalone_sha.clone(),
                    source_session_id: None,
                    min_session_seq: min_watch_seq,
                    created_at: now_secs(),
                },
            );

            // A pre-existing session submitting the same prompt must not steal the new watch.
            ipc_event(
                &state,
                serde_json::from_value(json!({
                    "type": "agentEvent",
                    "agent": "codex",
                    "event": "turn-start",
                    "session_id": pre_watch_sid,
                    "hint_pid": shared_pid,
                    "cwd": wt,
                    "launch_id": stale_launch,
                    "prompt_sha256": standalone_sha,
                }))
                .unwrap(),
            )
            .await;
            assert_eq!(
                state
                    .agents
                    .active_record(AgentKind::Codex, pre_watch_sid)
                    .unwrap()
                    .launch_id,
                None
            );

            state.agents.cache_pid_resolution_for_test(
                "standalone-codex",
                shared_pid,
                PidResolution::SharedHost,
            );
            ipc_event(
                &state,
                serde_json::from_value(json!({
                    "type": "agentEvent",
                    "agent": "codex",
                    "event": "turn-start",
                    "session_id": "standalone-codex",
                    "hint_pid": shared_pid,
                    "cwd": wt,
                    "launch_id": stale_launch,
                    "prompt_sha256": standalone_sha,
                }))
                .unwrap(),
            )
            .await;
            let standalone = state
                .agents
                .active_record(AgentKind::Codex, "standalone-codex")
                .unwrap();
            assert_eq!(standalone.launch_id.as_deref(), Some(task_launch));
            assert!(!standalone.spawned_by_collab);
        }
    }

    fn permission_confirm_task(
        agent_kind: &str,
        session_id: &str,
        tool: &str,
        summary: &str,
        permission_mode: &str,
    ) -> crate::ipc::ConfirmTask {
        use crate::confirm::ActionRole;
        use crate::models::{
            ConfirmChoice, ConfirmDetail, ConfirmField, ConfirmFieldKind, ConfirmPresentation,
            ConfirmSpec,
        };
        let field = |id: &str, value: &str| ConfirmField {
            id: id.into(),
            label: id.into(),
            value: value.into(),
            kind: ConfirmFieldKind::Text,
        };
        crate::ipc::ConfirmTask {
            development: None,
            caller_cwd: Some("/tmp/proj".into()),
            spec: ConfirmSpec {
                title: format!("Allow {tool}?"),
                context: vec![
                    field("agent", agent_kind),
                    field("project", "SampleApp"),
                    field("workspace", "/tmp/proj"),
                    field("tool", tool),
                    field("permission_mode", permission_mode),
                    field("created_at", "12:00:00"),
                ],
                detail: ConfirmDetail {
                    summary: summary.into(),
                    body_md: String::new(),
                },
                choices: vec![
                    ConfirmChoice {
                        id: "allow".into(),
                        label: "Allow".into(),
                        description: String::new(),
                        role: ActionRole::Primary,
                        variant: None,
                    },
                    ConfirmChoice {
                        id: "deny".into(),
                        label: "Deny".into(),
                        description: String::new(),
                        role: ActionRole::Destructive,
                        variant: None,
                    },
                ],
                presentation: ConfirmPresentation::SingleSelectSubmit {
                    input: None,
                    submit_label: "Submit".into(),
                    default_action_id: None,
                },
                dismiss_action_id: "deny".into(),
            },
            popup_edit: None,
            source: "Permission".into(),
            lang: "en".into(),
            project: "/tmp/proj".into(),
            agent_kind: agent_kind.into(),
            agent_session_id: session_id.into(),
            caller_pid: 0,
            memory: None,
        }
    }

    #[tokio::test]
    async fn pending_human_approvals_surface_live_without_waking_or_mixing_gui() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        // Register a Claude child supervised by SID and an unrelated Claude session.
        state
            .agents
            .upsert_working(AgentKind::Claude, "child-a", None, None);
        state
            .agents
            .set_supervisor(AgentKind::Claude, "child-a", PARENT, SID)
            .unwrap();
        state
            .agents
            .upsert_working(AgentKind::Claude, "unrelated", None, None);

        let (perm, _rx1) = state
            .registry
            .create_confirm(
                permission_confirm_task("claude", "child-a", "Bash", "Run cargo test", "default"),
                Some("child-a".into()),
            )
            .unwrap();
        let (collab_confirm, _rx2) = state
            .registry
            .create_collab_confirm(
                permission_confirm_task("pi", "first", "Spawn child", "Spawn codex", "default"),
                None,
                Some("first".into()),
                Duration::from_secs(60),
            )
            .unwrap();
        let (trust_confirm, _rx3) = state
            .registry
            .create_collab_confirm(
                permission_confirm_task(
                    "pi",
                    "second",
                    "Workspace trust",
                    "Trust /tmp/proj",
                    crate::integrations::workspace_trust::WORKSPACE_TRUST_PERMISSION_MODE,
                ),
                None,
                Some("second".into()),
                Duration::from_secs(60),
            )
            .unwrap();
        let (_other_perm, _rx4) = state
            .registry
            .create_confirm(
                permission_confirm_task("claude", "unrelated", "Bash", "Private cmd", "default"),
                Some("unrelated".into()),
            )
            .unwrap();

        // Confirm entries must never wake an idle supervisor or enqueue inbox notices/pointers.
        assert!(state
            .collab_supervision
            .notices(&(PARENT, SID.into()))
            .is_empty());
        assert!(!state.interject.has_tagged_notice(SID, INBOX_TAG));
        assert!(
            gui_read_supervisor_inbox(&state, PARENT, SID)["items"]
                .as_array()
                .unwrap()
                .is_empty(),
            "ConfirmEntry must never be mixed into Desktop gui_read_supervisor_inbox"
        );

        let snapshot = state.agents.snapshot();
        let rows = snapshot.as_array().unwrap();
        let listed = list(&state, &caller(), rows, false, false, None, 50);
        let sessions = listed["sessions"].as_array().unwrap();
        let child_a_row = sessions
            .iter()
            .find(|s| s["sessionId"] == "child-a")
            .unwrap();
        assert_eq!(child_a_row["quiescence"], "waitingHuman");
        assert_eq!(child_a_row["pendingApproval"]["reqId"], perm.request_id);
        assert_eq!(child_a_row["pendingApproval"]["kind"], "permission");
        assert_eq!(child_a_row["pendingApproval"]["tool"], "Bash");
        assert_eq!(child_a_row["pendingApproval"]["summary"], "Run cargo test");
        let first_row = sessions.iter().find(|s| s["sessionId"] == "first").unwrap();
        assert_eq!(first_row["pendingApproval"]["kind"], "collab");
        let second_row = sessions
            .iter()
            .find(|s| s["sessionId"] == "second")
            .unwrap();
        assert_eq!(second_row["pendingApproval"]["kind"], "workspaceTrust");
        let unrelated_row = sessions
            .iter()
            .find(|s| s["sessionId"] == "unrelated")
            .unwrap();
        assert!(
            unrelated_row.get("pendingApproval").is_none(),
            "Agent list should not expose pendingApproval for unsupervised sessions"
        );

        // HumanScript sees pendingApproval for all visible confirms in list.
        let human_listed = list(
            &state,
            &VerifiedCaller::HumanScript,
            rows,
            false,
            false,
            None,
            50,
        );
        let human_unrelated = human_listed["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["sessionId"] == "unrelated")
            .unwrap();
        assert!(human_unrelated["pendingApproval"].is_object());

        // `agents read` surfaces pendingApproval live.
        let raw_child_a = rows.iter().find(|r| r["sessionId"] == "child-a").unwrap();
        let read_view = read(&state, rows, raw_child_a, None, None, false)
            .await
            .unwrap();
        assert_eq!(read_view["status"]["quiescence"], "waitingHuman");
        assert_eq!(read_view["pendingApproval"]["reqId"], perm.request_id);
        assert_eq!(read_view["pendingApproval"]["kind"], "permission");
        assert_eq!(read_view["pendingApproval"]["tool"], "Bash");

        // `agents inbox` surfaces read-only pendingHumanApprovals separately from items & notices.
        let view = inbox(&state, &caller(), None, false, false);
        assert_eq!(view["items"], json!([]));
        assert_eq!(view["notices"], json!([]));
        let approvals = view["pendingHumanApprovals"].as_array().unwrap();
        assert_eq!(approvals.len(), 3);
        assert_eq!(approvals[0]["reqId"], perm.request_id);
        assert_eq!(approvals[0]["kind"], "permission");
        assert_eq!(approvals[0]["tool"], "Bash");
        assert_eq!(approvals[0]["childKind"], "claude");
        assert_eq!(approvals[0]["childSessionId"], "child-a");
        assert!(approvals[0]["childRef"].is_string());
        assert_eq!(approvals[1]["reqId"], collab_confirm.request_id);
        assert_eq!(approvals[1]["kind"], "collab");
        assert_eq!(approvals[2]["reqId"], trust_confirm.request_id);
        assert_eq!(approvals[2]["kind"], "workspaceTrust");

        // Calling `agents reply` on any live visible ConfirmEntry fails explicitly.
        for confirm_id in [
            &perm.request_id,
            &collab_confirm.request_id,
            &trust_confirm.request_id,
        ] {
            let refused = answer(&state, confirm_id, json!({"message": "approve"}));
            assert_eq!(refused["ok"], false);
            assert_eq!(refused["code"], "permissionApprovalHumanOnly");
            assert_eq!(refused["requestId"], *confirm_id);
        }
        assert!(!perm.coordinator.is_terminal());

        // Removing the confirms clears visibility immediately with zero stale notices.
        state.registry.remove_confirm(&perm.request_id);
        state.registry.remove_confirm(&collab_confirm.request_id);
        state.registry.remove_confirm(&trust_confirm.request_id);
        let after_inbox = inbox(&state, &caller(), None, false, false);
        assert_eq!(after_inbox["pendingHumanApprovals"], json!([]));
        assert_eq!(after_inbox["notices"], json!([]));
        let after_read = read(&state, rows, raw_child_a, None, None, false)
            .await
            .unwrap();
        assert!(after_read.get("pendingApproval").is_none());
        assert_eq!(after_read["status"]["quiescence"], "working");
    }

    #[tokio::test]
    async fn pairing_and_dev_relay_confirms_are_excluded_from_supervisor_visibility() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        state
            .agents
            .upsert_working(AgentKind::Claude, "child-dev", None, None);
        state
            .agents
            .set_supervisor(AgentKind::Claude, "child-dev", PARENT, SID)
            .unwrap();

        let mut dev_task =
            permission_confirm_task("claude", "child-dev", "Bash", "Dev relay", "default");
        dev_task.development = Some(Box::new(
            crate::development::verification::VerificationInfo {
                id: "dev-1".into(),
                worktree: std::path::PathBuf::from("/tmp/wt"),
                build: crate::development::build::BuildInfo {
                    version: 1,
                    worktree: std::path::PathBuf::from("/tmp/wt"),
                    binary: std::path::PathBuf::from("/tmp/wt/AskHuman"),
                    source_fingerprint: "src".into(),
                    binary_fingerprint: "bin".into(),
                    git_commit: None,
                    created_at_ms: 0,
                },
                delivery: crate::development::verification::Delivery::Local,
                relay: true,
                local_popup: false,
                test_profile: None,
                diagnostics: None,
            },
        ));
        let (dev_entry, _rx1) = state.registry.create_confirm(dev_task, None).unwrap();

        let claim = crate::ios::gateway::MacPairingRequest {
            ticket_id: "pair-1".into(),
            claim_id: "claim-1".into(),
            mac_id: "mac-1".into(),
            mac_name: "PeerMac".into(),
            sas: "654321".into(),
            expires_at_ms: (crate::perf::now_ms() as i64) + 60_000,
        };
        let (pair_entry, _rx2) = state
            .registry
            .pairing_approval(&claim, "en")
            .unwrap()
            .unwrap();

        let snapshot = state.agents.snapshot();
        let rows = snapshot.as_array().unwrap();
        let listed = list(&state, &caller(), rows, false, false, None, 50);
        let row = listed["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["sessionId"] == "child-dev")
            .unwrap();
        assert!(row.get("pendingApproval").is_none());
        let read_view = read(
            &state,
            rows,
            rows.iter().find(|r| r["sessionId"] == "child-dev").unwrap(),
            None,
            None,
            false,
        )
        .await
        .unwrap();
        assert!(read_view.get("pendingApproval").is_none());
        let inbox_view = inbox(&state, &caller(), None, false, false);
        assert_eq!(inbox_view["pendingHumanApprovals"], json!([]));

        // Pairing and dev relay confirms must not leak via permissionApprovalHumanOnly.
        assert_eq!(
            answer(&state, &dev_entry.request_id, json!({"message": "ok"}))["code"],
            "notSupervisor"
        );
        assert_eq!(
            answer(&state, &pair_entry.request_id, json!({"message": "ok"}))["code"],
            "notSupervisor"
        );
    }

    #[tokio::test]
    async fn wait_target_edge_triggers_on_unseen_confirm_and_blocks_without_busy_spin() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        state
            .agents
            .upsert_working(AgentKind::Claude, "child-w", None, None);
        state
            .agents
            .set_supervisor(AgentKind::Claude, "child-w", PARENT, SID)
            .unwrap();

        let (c1, _rx1) = state
            .registry
            .create_confirm(
                permission_confirm_task("claude", "child-w", "Bash", "Run step 1", "default"),
                Some("child-w".into()),
            )
            .unwrap();

        // 1. First wait on unseen confirm wakes immediately with structured waitingHuman payload.
        let first_wait = wait(&state, &caller(), Some("claude:child-w".into()), false, 5)
            .await
            .unwrap();
        assert_eq!(first_wait["ok"], true);
        assert_eq!(first_wait["timedOut"], false);
        assert_eq!(first_wait["status"], "waitingHuman");
        assert_eq!(first_wait["waitingReason"], "humanApproval");
        assert_eq!(first_wait["pendingApproval"]["reqId"], c1.request_id);
        assert_eq!(
            first_wait["session"]["pendingApproval"]["reqId"],
            c1.request_id
        );

        // 2. Second wait on the same already-seen confirm must NOT return immediately; it wakes
        //    only when a new confirm arrives.
        let state2 = state.clone();
        let second_task = tokio::spawn(async move {
            wait(&state2, &caller(), Some("claude:child-w".into()), false, 5)
                .await
                .unwrap()
        });
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(
            !second_task.is_finished(),
            "second wait must not busy-spin on an already-seen confirm"
        );

        state.registry.remove_confirm(&c1.request_id);
        let (c2, _rx2) = state
            .registry
            .create_confirm(
                permission_confirm_task("claude", "child-w", "Write", "Write file", "default"),
                Some("child-w".into()),
            )
            .unwrap();
        state.collab_notify.notify_waiters();

        let second_wait = tokio::time::timeout(Duration::from_secs(2), second_task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(second_wait["timedOut"], false);
        assert_eq!(second_wait["status"], "waitingHuman");
        assert_eq!(second_wait["waitingReason"], "humanApproval");
        assert_eq!(second_wait["pendingApproval"]["reqId"], c2.request_id);

        // 3. Third wait on already-seen c2 blocks until c2 resolves and child settles to Idle.
        let state3 = state.clone();
        let third_task = tokio::spawn(async move {
            wait(&state3, &caller(), Some("claude:child-w".into()), false, 5)
                .await
                .unwrap()
        });
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(!third_task.is_finished());

        state.registry.remove_confirm(&c2.request_id);
        state.collab_notify.notify_waiters();
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(
            !third_task.is_finished(),
            "resolving confirm while child is still Working must keep waiting"
        );

        assert!(state.agents.force_idle("child-w"));
        state.collab_notify.notify_waiters();
        let third_wait = tokio::time::timeout(Duration::from_secs(2), third_task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(third_wait["timedOut"], false);
        assert_eq!(third_wait["session"]["status"]["quiescence"], "idle");
        assert!(third_wait.get("pendingApproval").is_none());

        // 4. Timeout while blocked on an already-seen confirm returns current snapshot + approval.
        state
            .agents
            .upsert_working(AgentKind::Claude, "child-w", None, None);
        let (c3, _rx3) = state
            .registry
            .create_confirm(
                permission_confirm_task("claude", "child-w", "Bash", "Slow approval", "default"),
                Some("child-w".into()),
            )
            .unwrap();
        let initial_c3 = wait(&state, &caller(), Some("claude:child-w".into()), false, 5)
            .await
            .unwrap();
        assert_eq!(initial_c3["timedOut"], false);
        let timed = wait(&state, &caller(), Some("claude:child-w".into()), false, 1)
            .await
            .unwrap();
        assert_eq!(timed["timedOut"], true);
        assert_eq!(timed["status"], "waitingHuman");
        assert_eq!(timed["waitingReason"], "humanApproval");
        assert_eq!(timed["pendingApproval"]["reqId"], c3.request_id);
        assert_eq!(timed["session"]["pendingApproval"]["reqId"], c3.request_id);
    }

    #[tokio::test]
    async fn wait_any_tracks_waiting_human_prioritizes_supervised_requests_and_avoids_busy_spin() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        // Both children ("first" and "second") are blocked on confirms; "first" also gets an
        // actionable supervised request so we verify priority ordering.
        let (c1, _rx1) = state
            .registry
            .create_collab_confirm(
                permission_confirm_task("pi", "first", "Spawn", "Spawn sub", "default"),
                None,
                Some("first".into()),
                Duration::from_secs(60),
            )
            .unwrap();
        let (c2, _rx2) = state
            .registry
            .create_collab_confirm(
                permission_confirm_task("pi", "second", "Spawn", "Spawn sub 2", "default"),
                None,
                Some("second".into()),
                Duration::from_secs(60),
            )
            .unwrap();
        let (sup_req, _ask_rx, supervised) = submit(&state, task("first", false));
        assert!(supervised);

        // 1. Actionable supervised request wins over unseen confirms without marking confirms seen.
        let w1 = wait(&state, &caller(), None, true, 5).await.unwrap();
        assert_eq!(w1["session"]["status"]["quiescence"], "waitingSupervisor");
        assert_eq!(w1["session"]["pendingRequest"]["reqId"], sup_req.request_id);

        assert_eq!(
            answer(&state, &sup_req.request_id, json!({"options": ["1"]}))["ok"],
            true
        );
        state.registry.remove(&sup_req.request_id);

        // 2. Next two wait --any calls surface unseen confirms c1 then c2 in seq order.
        let w2 = wait(&state, &caller(), None, true, 5).await.unwrap();
        assert_eq!(w2["timedOut"], false);
        assert_eq!(w2["status"], "waitingHuman");
        assert_eq!(w2["waitingReason"], "humanApproval");
        assert_eq!(w2["pendingApproval"]["reqId"], c1.request_id);

        let w3 = wait(&state, &caller(), None, true, 5).await.unwrap();
        assert_eq!(w3["timedOut"], false);
        assert_eq!(w3["status"], "waitingHuman");
        assert_eq!(w3["waitingReason"], "humanApproval");
        assert_eq!(w3["pendingApproval"]["reqId"], c2.request_id);

        // 3. When ALL children are WaitingHuman on already-seen confirms, wait --any must NOT
        //    falsely return noActiveSessions and must NOT busy-spin.
        let state_all_waiting = state.clone();
        let waiting_all = tokio::spawn(async move {
            wait(&state_all_waiting, &caller(), None, true, 5)
                .await
                .unwrap()
        });
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(
            !waiting_all.is_finished(),
            "wait --any must block instead of returning noActiveSessions or busy-spinning"
        );

        // Resolve c2 so "second" goes back to Working, then settle "second" to Idle while "first"
        // stays blocked on already-seen c1.
        state.registry.remove_confirm(&c2.request_id);
        state.collab_notify.notify_waiters();
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(
            !waiting_all.is_finished(),
            "wait --any must keep waiting while second is Working and first is on already-seen c1"
        );

        assert!(state.agents.force_idle("second"));
        state.collab_notify.notify_waiters();
        let settled = tokio::time::timeout(Duration::from_secs(2), waiting_all)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(settled["ok"], true);
        assert_eq!(settled["timedOut"], false);
        assert_eq!(settled["session"]["status"]["sessionId"], "second");
        assert_eq!(settled["session"]["status"]["quiescence"], "idle");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn confirm_caller_eof_and_early_write_failure_notify_collab_waiters() {
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "confirm_caller_eof_and_early_write_failure_notify_collab_waiters",
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());

        // 1. Early write failure (client closes read half before ConfirmAccepted can be written).
        {
            let (_client_write, server_read) = tokio::io::duplex(256);
            let (server_write, client_read) = tokio::io::duplex(256);
            drop(client_read);
            let notified = state.collab_notify.notified();
            tokio::pin!(notified);
            let confirm =
                permission_confirm_task("claude", "child-eof", "Bash", "Write fail", "default");
            super::super::handle_submit_confirm(
                confirm,
                Box::new(tokio::io::BufReader::new(server_read)),
                Box::new(server_write),
                &state,
            )
            .await;
            tokio::time::timeout(Duration::from_secs(1), notified)
                .await
                .expect("early ConfirmAccepted write failure must notify collab_notify");
            assert!(state.registry.in_flight_confirm_entries().is_empty());
        }

        // 2. Caller EOF after ConfirmAccepted was written and confirm is live.
        if super::super::has_display() {
            state.config.lock().unwrap().channels.popup.enabled = true;
            let lease = state.popup_inbox.lock().unwrap().start().unwrap();
            let (tx, _popup_rx) = tokio::sync::mpsc::unbounded_channel();
            state
                .popup_inbox
                .lock()
                .unwrap()
                .connect(&lease.token, tx)
                .unwrap();

            let (client_write, server_read) = tokio::io::duplex(256);
            let (server_write, mut client_read) = tokio::io::duplex(4096);
            let state_bg = state.clone();
            let confirm =
                permission_confirm_task("claude", "child-eof", "Bash", "EOF confirm", "default");
            let handler = tokio::spawn(async move {
                super::super::handle_submit_confirm(
                    confirm,
                    Box::new(tokio::io::BufReader::new(server_read)),
                    Box::new(server_write),
                    &state_bg,
                )
                .await;
            });
            // Wait until ConfirmAccepted arrives on the client reader so the confirm is live.
            let mut client_buf = tokio::io::BufReader::new(&mut client_read);
            let msg: crate::ipc::ServerMsg = ipc::read_msg(&mut client_buf).await.unwrap().unwrap();
            assert!(matches!(msg, crate::ipc::ServerMsg::ConfirmAccepted { .. }));
            assert_eq!(state.registry.in_flight_confirm_entries().len(), 1);

            let notified = state.collab_notify.notified();
            tokio::pin!(notified);
            // Dropping the client write half triggers caller EOF on the daemon handler.
            drop(client_write);
            tokio::time::timeout(Duration::from_secs(1), notified)
                .await
                .expect("caller EOF on ConfirmEntry must notify collab_notify");
            tokio::time::timeout(Duration::from_secs(1), handler)
                .await
                .unwrap()
                .unwrap();
            assert!(state.registry.in_flight_confirm_entries().is_empty());
        }
    }

    #[tokio::test]
    async fn wait_skips_terminal_confirms_and_supervisors_never_evict_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        // Add a second independent supervisor (sup_b) with its own child.
        state
            .agents
            .upsert_working(AgentKind::Codex, "sup-b", None, None);
        state
            .agents
            .upsert_working(AgentKind::Claude, "child-b", None, None);
        state
            .agents
            .set_supervisor(AgentKind::Claude, "child-b", AgentKind::Codex, "sup-b")
            .unwrap();
        let caller_b = VerifiedCaller::Agent {
            kind: AgentKind::Codex,
            session_id: "sup-b".into(),
            title: None,
        };

        let (cb, _rx_b) = state
            .registry
            .create_confirm(
                permission_confirm_task("claude", "child-b", "Bash", "Run B", "default"),
                Some("child-b".into()),
            )
            .unwrap();
        let w_b = wait(&state, &caller_b, Some("claude:child-b".into()), false, 5)
            .await
            .unwrap();
        assert_eq!(w_b["pendingApproval"]["reqId"], cb.request_id);

        // Concurrent activity on supervisor A (creating/observing/removing confirms) must never
        // evict supervisor B's seen confirmation.
        let (ca1, _rx_a1) = state
            .registry
            .create_collab_confirm(
                permission_confirm_task("pi", "first", "Spawn", "Spawn 1", "default"),
                None,
                Some("first".into()),
                Duration::from_secs(60),
            )
            .unwrap();
        let w_a1 = wait(&state, &caller(), Some("pi:first".into()), false, 5)
            .await
            .unwrap();
        assert_eq!(w_a1["pendingApproval"]["reqId"], ca1.request_id);

        // A second concurrent confirm ca2 while ca1 is STILL open wakes wait with top-level
        // pendingApproval pointing to the newly triggering ca2.
        let (ca2, _rx_a2) = state
            .registry
            .create_collab_confirm(
                permission_confirm_task("pi", "first", "Spawn", "Spawn 2", "default"),
                None,
                Some("first".into()),
                Duration::from_secs(60),
            )
            .unwrap();
        let w_a2 = wait(&state, &caller(), Some("pi:first".into()), false, 5)
            .await
            .unwrap();
        assert_eq!(w_a2["timedOut"], false);
        assert_eq!(w_a2["pendingApproval"]["reqId"], ca2.request_id);
        assert_eq!(w_a2["session"]["pendingApproval"]["reqId"], ca1.request_id);

        // Supervisor B waiting again on child-b must NOT false-wake after supervisor A's waits.
        let state_b = state.clone();
        let caller_b2 = VerifiedCaller::Agent {
            kind: AgentKind::Codex,
            session_id: "sup-b".into(),
            title: None,
        };
        let wait_b_again = tokio::spawn(async move {
            wait(
                &state_b,
                &caller_b2,
                Some("claude:child-b".into()),
                false,
                5,
            )
            .await
            .unwrap()
        });
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(
            !wait_b_again.is_finished(),
            "supervisor A must not evict supervisor B's seen confirms"
        );
        wait_b_again.abort();

        // A confirm that becomes terminal before being removed from confirm_by_id must NOT wake
        // wait as an unseen humanApproval.
        let (ct, _rx_t) = state
            .registry
            .create_collab_confirm(
                permission_confirm_task("pi", "second", "Spawn", "Already cancelled", "default"),
                None,
                Some("second".into()),
                Duration::from_secs(60),
            )
            .unwrap();
        ct.coordinator.cancel();
        assert!(ct.coordinator.is_terminal());
        let state_t = state.clone();
        let wait_terminal = tokio::spawn(async move {
            wait(&state_t, &caller(), Some("pi:second".into()), false, 5)
                .await
                .unwrap()
        });
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(
            !wait_terminal.is_finished(),
            "terminal confirm must not spuriously wake wait"
        );
        assert!(state.agents.force_idle("second"));
        state.collab_notify.notify_waiters();
        let settled = tokio::time::timeout(Duration::from_secs(2), wait_terminal)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(settled["session"]["status"]["quiescence"], "idle");
        assert!(settled.get("pendingApproval").is_none());
    }

    #[tokio::test]
    async fn all_seven_daemon_owned_native_request_ids_bypass_supervision() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        for native_id in [
            "note/test-note-1",
            "cursor-away-report/report-1",
            "failure:pi:first:r1",
            "failure-control:r1",
            "todo-question/todo-1/item-1",
            "cursor-max:check-1",
            "setup-probe:popup:nonce-1",
            "dev-relay:dev-1",
        ] {
            for ask_user_question in [false, true] {
                let mut t = task("first", false);
                t.native_request_id = Some(native_id.into());
                t.ask_user_question = ask_user_question;
                assert!(
                    task_supervisor(&state, &t).is_none(),
                    "daemon-owned native_request_id {native_id} (ask_user_question={ask_user_question}) must bypass supervision"
                );
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn native_question_adapters_route_to_supervisor_with_pure_payloads_and_clean_escalation()
    {
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "native_question_adapters_route_to_supervisor_with_pure_payloads_and_clean_escalation",
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        for (kind, sid) in [
            (AgentKind::Claude, "claude-child"),
            (AgentKind::Dsh, "dsh-child"),
            (AgentKind::Codex, "codex-child"),
        ] {
            state.agents.upsert_working(kind, sid, None, None);
            state.agents.set_supervisor(kind, sid, PARENT, SID).unwrap();
        }

        // 1. Claude AskUserQuestion (bare label match with " · ").
        let mut claude_q = task("claude-child", false);
        claude_q.agent_kind = Some("claude".into());
        claude_q.record_history = true;
        claude_q.message.text.clear();
        claude_q.output_format = OutputFormat::Json;
        claude_q.ask_user_question = true;
        claude_q.native_request_id = None;
        claude_q.questions = vec![Question::new(
            "Framework · Which framework?".into(),
            vec![
                OptionItem::new("React · Widest ecosystem", false),
                OptionItem::new("Vue · Progressive", false),
            ],
        )];
        let (entry, mut rx, supervised) = submit(&state, claude_q);
        assert!(supervised);
        assert_eq!(
            answer(&state, &entry.request_id, json!({"options": ["React"]}))["ok"],
            true
        );
        let out = rx.recv().await.unwrap();
        let parsed: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(
            parsed["answers"][0]["selected_options"],
            json!(["React · Widest ecosystem"])
        );
        assert_eq!(parsed["answered_by"], "supervisor claude:supervis");

        // 2. DSH ask_user_question (bare label match).
        let mut dsh_q = task("dsh-child", false);
        dsh_q.agent_kind = Some("dsh".into());
        dsh_q.record_history = true;
        dsh_q.message.text.clear();
        dsh_q.output_format = OutputFormat::Json;
        dsh_q.ask_user_question = true;
        dsh_q.native_request_id = None;
        dsh_q.questions = vec![Question::new(
            "Mode?".into(),
            vec![
                OptionItem::new("Fast · Quick checks", false),
                OptionItem::new("Full · Exhaustive", false),
            ],
        )];
        let (dsh_entry, mut dsh_rx, dsh_sup) = submit(&state, dsh_q);
        assert!(dsh_sup);
        assert_eq!(
            answer(&state, &dsh_entry.request_id, json!({"options": ["Full"]}))["ok"],
            true
        );
        let dsh_out: Value = serde_json::from_str(&dsh_rx.recv().await.unwrap().stdout).unwrap();
        assert_eq!(
            dsh_out["answers"][0]["selected_options"],
            json!(["Full · Exhaustive"])
        );

        // 3. Codex Desktop requestUserInput (carries native_request_id + ask_user_question=true,
        //    multi-question with " — " delimiter, verified against bare label matching & escalation).
        let mut codex_q = task("codex-child", false);
        codex_q.agent_kind = Some("codex".into());
        codex_q.record_history = true;
        codex_q.message.text.clear();
        codex_q.output_format = OutputFormat::Json;
        codex_q.single = true;
        codex_q.ask_user_question = true;
        codex_q.native_request_id = Some("Desktop:42".into());
        codex_q.questions = vec![
            Question::new(
                "Target?".into(),
                vec![
                    OptionItem::new("Local — Run on this Mac", false),
                    OptionItem::new("Remote — Run on CI · linux", false),
                ],
            ),
            Question::new(
                "Mode?".into(),
                vec![
                    OptionItem::new("DryRun — Preview only", false),
                    OptionItem::new("Apply — Execute changes", false),
                ],
            ),
        ];
        let (codex_entry, mut codex_rx, codex_sup) = submit(&state, codex_q.clone());
        assert!(codex_sup);

        // Unstructured plain text on multi-question native prompt must fail closed.
        let rejected = answer(
            &state,
            &codex_entry.request_id,
            json!({"message": "Run Remote and Apply"}),
        );
        assert_eq!(rejected["ok"], false);
        assert_eq!(rejected["code"], "invalidAnswerShape");
        assert!(!codex_entry.coordinator.is_finalizing());

        // Partial structured reply covering only Q1 must fail closed.
        let partial = answer(
            &state,
            &codex_entry.request_id,
            json!({"answers": [{"question": 1, "options": ["Remote"]}]}),
        );
        assert_eq!(partial["ok"], false);
        assert_eq!(partial["code"], "emptyAnswer");
        assert_eq!(partial["question"], 2);
        assert!(!codex_entry.coordinator.is_finalizing());

        // Complete structured reply using bare labels (including a description with " · ") succeeds.
        let ok = answer(
            &state,
            &codex_entry.request_id,
            json!({
                "answers": [
                    {"question": 1, "options": ["Remote"]},
                    {"question": 2, "options": ["Apply"]}
                ]
            }),
        );
        assert_eq!(ok["ok"], true, "{ok}");
        let codex_out: Value =
            serde_json::from_str(&codex_rx.recv().await.unwrap().stdout).unwrap();
        assert_eq!(
            codex_out["answers"][0]["selected_options"],
            json!(["Remote — Run on CI · linux"])
        );
        assert_eq!(
            codex_out["answers"][1]["selected_options"],
            json!(["Apply — Execute changes"])
        );

        // Escalation on an empty-body native question must have no trailing blank lines.
        let (esc_entry, _esc_rx, esc_sup) = submit(&state, codex_q.clone());
        assert!(esc_sup);
        let esc = answer(
            &state,
            &esc_entry.request_id,
            json!({"escalate": "Need human sign-off"}),
        );
        assert_eq!(esc["ok"], true);
        assert_eq!(esc["action"], "escalated");
        assert!(
            !esc_entry.request().message.text.ends_with("\n\n"),
            "empty-body escalation must not leave trailing blank lines: {:?}",
            esc_entry.request().message.text
        );
        assert!(esc_entry
            .request()
            .message
            .text
            .ends_with("Need human sign-off"));

        // Simulating a direct human answer in Codex Desktop (caller EOF) cancels and cleans inbox.
        let (client_write, server_read) = tokio::io::duplex(256);
        let (server_write, mut client_read) = tokio::io::duplex(4096);
        let state_bg = state.clone();
        let codex_eof_task = codex_q.clone();
        let handler = tokio::spawn(async move {
            super::super::handle_submit(
                codex_eof_task,
                Box::new(tokio::io::BufReader::new(server_read)),
                Box::new(server_write),
                &state_bg,
            )
            .await;
        });
        let mut client_buf = tokio::io::BufReader::new(&mut client_read);
        let accepted: crate::ipc::ServerMsg =
            ipc::read_msg(&mut client_buf).await.unwrap().unwrap();
        let req_id = match accepted {
            crate::ipc::ServerMsg::Accepted { request_id } => request_id,
            other => panic!("expected Accepted, got {other:?}"),
        };
        assert_eq!(state.registry.supervised_requests_for(PARENT, SID).len(), 1);
        drop(client_write);
        tokio::time::timeout(Duration::from_secs(2), handler)
            .await
            .unwrap()
            .unwrap();
        assert!(state
            .registry
            .supervised_requests_for(PARENT, SID)
            .is_empty());
        assert_closed(&state, &req_id, "callerDisconnected");
    }

    #[tokio::test]
    async fn ambiguous_bare_option_label_fails_closed_while_single_question_allows_text() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        state
            .agents
            .upsert_working(AgentKind::Claude, "claude-ambig", None, None);
        state
            .agents
            .set_supervisor(AgentKind::Claude, "claude-ambig", PARENT, SID)
            .unwrap();

        // Empty/whitespace prefixes before " · " or " — " must not match empty tokens.
        assert_eq!(bare_option_label(" · desc"), None);
        assert_eq!(bare_option_label("   — desc"), None);
        assert_eq!(bare_option_label("Alpha · desc"), Some("Alpha"));

        let mut q = task("claude-ambig", false);
        q.agent_kind = Some("claude".into());
        q.message.text.clear();
        q.output_format = OutputFormat::Json;
        q.ask_user_question = true;
        q.questions = vec![Question::new(
            "Choose?".into(),
            vec![
                OptionItem::new("Same · First variant", false),
                OptionItem::new("Same · Second variant", false),
                OptionItem::new(" · Leading dot", false),
                OptionItem::new("   — Leading dash", false),
                OptionItem::new("Unique · Only one", false),
            ],
        )];
        let (entry, mut rx, supervised) = submit(&state, q);
        assert!(supervised);

        // Two options share the bare label "Same" -> must fail closed with invalidOption.
        let ambig = answer(&state, &entry.request_id, json!({"options": ["Same"]}));
        assert_eq!(ambig["ok"], false);
        assert_eq!(ambig["code"], "invalidOption");
        assert!(!entry.coordinator.is_finalizing());

        // Blank option tokens must never match leading-delimiter options.
        for blank in ["", "   "] {
            let empty_opt = answer(&state, &entry.request_id, json!({"options": [blank]}));
            assert_eq!(empty_opt["ok"], false);
            assert_eq!(empty_opt["code"], "invalidOption");
            assert!(!entry.coordinator.is_finalizing());
        }

        // Single-question native prompt still permits free-text reply.
        let ok = answer(
            &state,
            &entry.request_id,
            json!({"message": "Custom choice"}),
        );
        assert_eq!(ok["ok"], true);
        let out: Value = serde_json::from_str(&rx.recv().await.unwrap().stdout).unwrap();
        assert_eq!(out["answers"][0]["user_input"], "Custom choice");

        // Non-native multi-question AskHuman ask still allows plain text as before.
        let mut normal_multi = task("first", false);
        normal_multi.ask_user_question = false;
        normal_multi.questions = vec![
            Question::new("Q1?".into(), vec![]),
            Question::new("Q2?".into(), vec![]),
        ];
        let (normal_entry, _normal_rx, normal_sup) = submit(&state, normal_multi);
        assert!(normal_sup);
        assert_eq!(
            answer(
                &state,
                &normal_entry.request_id,
                json!({"message": "Do both"})
            )["ok"],
            true
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn global_pause_mute_all_routes_supervised_native_question_and_passes_through_unsupervised(
    ) {
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "global_pause_mute_all_routes_supervised_native_question_and_passes_through_unsupervised",
            );
        }
        use crate::daemon::away::{AwayOp, GlobalMode};
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        state
            .agents
            .upsert_working(AgentKind::Claude, "sup-claude", None, None);
        state
            .agents
            .set_supervisor(AgentKind::Claude, "sup-claude", PARENT, SID)
            .unwrap();
        state
            .agents
            .upsert_working(AgentKind::Claude, "free-claude", None, None);

        // Enable computer-wide Pause (mute_all).
        state.away.apply(
            &AwayOp::SetGlobal {
                mode: GlobalMode::Mute,
                note: None,
            },
            now_ms(),
        );
        assert!(state
            .away
            .snapshot()
            .global
            .as_ref()
            .is_some_and(|g| g.mute_all));

        let make_native = |sid: &str| {
            let mut t = task(sid, false);
            t.agent_kind = Some("claude".into());
            t.record_history = true;
            t.message.text.clear();
            t.output_format = OutputFormat::Json;
            t.ask_user_question = true;
            t.native_request_id = None;
            t.questions = vec![Question::new(
                "Pick?".into(),
                vec![OptionItem::new("Yes · Proceed", false)],
            )];
            t
        };

        // 1. Unsupervised session under mute_all returns clean passthrough without denying or
        //    incrementing away reply counters.
        let (_cw, sr) = tokio::io::duplex(256);
        let (sw, mut cr) = tokio::io::duplex(4096);
        super::super::handle_submit(
            make_native("free-claude"),
            Box::new(tokio::io::BufReader::new(sr)),
            Box::new(sw),
            &state,
        )
        .await;
        let mut buf = tokio::io::BufReader::new(&mut cr);
        let msg1: crate::ipc::ServerMsg = ipc::read_msg(&mut buf).await.unwrap().unwrap();
        assert!(matches!(msg1, crate::ipc::ServerMsg::Accepted { .. }));
        let msg2: crate::ipc::ServerMsg = ipc::read_msg(&mut buf).await.unwrap().unwrap();
        let crate::ipc::ServerMsg::Final { stdout, exit_code } = msg2 else {
            panic!("expected Final, got {msg2:?}");
        };
        assert_eq!(exit_code, 0);
        let parsed: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(parsed["action"], "passthrough");
        assert_eq!(parsed["channel"], "mute");
        assert_eq!(state.away.snapshot().global.as_ref().unwrap().replies, 0);

        // 2. Supervised child under mute_all STILL routes directly to its active supervisor!
        let (cw2, sr2) = tokio::io::duplex(256);
        let (sw2, mut cr2) = tokio::io::duplex(4096);
        let state_bg = state.clone();
        let handle_sup = tokio::spawn(async move {
            super::super::handle_submit(
                make_native("sup-claude"),
                Box::new(tokio::io::BufReader::new(sr2)),
                Box::new(sw2),
                &state_bg,
            )
            .await;
        });
        let mut buf2 = tokio::io::BufReader::new(&mut cr2);
        let accepted: crate::ipc::ServerMsg = ipc::read_msg(&mut buf2).await.unwrap().unwrap();
        let req_id = match accepted {
            crate::ipc::ServerMsg::Accepted { request_id } => request_id,
            other => panic!("expected Accepted, got {other:?}"),
        };
        assert_eq!(state.registry.supervised_requests_for(PARENT, SID).len(), 1);
        assert_eq!(
            answer(&state, &req_id, json!({"options": ["Yes"]}))["ok"],
            true
        );
        let final_msg: crate::ipc::ServerMsg = ipc::read_msg(&mut buf2).await.unwrap().unwrap();
        let crate::ipc::ServerMsg::Final { stdout, exit_code } = final_msg else {
            panic!("expected Final, got {final_msg:?}");
        };
        assert_eq!(exit_code, 0);
        let sup_reply: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(sup_reply["action"], "answer");
        assert_eq!(
            sup_reply["answers"][0]["selected_options"],
            json!(["Yes · Proceed"])
        );
        drop(cw2);
        handle_sup.await.unwrap();

        // 3. Unsupervised session under Away Mode (not muted) still gets away auto_reply.
        state.away.apply(
            &AwayOp::SetGlobal {
                mode: GlobalMode::Away,
                note: Some("Back soon".into()),
            },
            now_ms(),
        );
        let (_cw3, sr3) = tokio::io::duplex(256);
        let (sw3, mut cr3) = tokio::io::duplex(4096);
        super::super::handle_submit(
            make_native("free-claude"),
            Box::new(tokio::io::BufReader::new(sr3)),
            Box::new(sw3),
            &state,
        )
        .await;
        let mut buf3 = tokio::io::BufReader::new(&mut cr3);
        let _ = ipc::read_msg::<_, crate::ipc::ServerMsg>(&mut buf3)
            .await
            .unwrap();
        let away_msg: crate::ipc::ServerMsg = ipc::read_msg(&mut buf3).await.unwrap().unwrap();
        let crate::ipc::ServerMsg::Final { stdout, exit_code } = away_msg else {
            panic!("expected Final, got {away_msg:?}");
        };
        assert_eq!(exit_code, 0);
        let away_reply: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(away_reply["action"], "auto_reply");
        assert_eq!(away_reply["channel"], "away");
    }

    #[tokio::test]
    async fn nested_supervisor_native_question_answer_preserves_pending_inbox_pointer() {
        let dir = tempfile::tempdir().unwrap();
        let state = fixture(dir.path());
        // Child "first" has a pending supervised request for SID -> SID has an INBOX_TAG pointer.
        let (_child_req, _child_rx, supervised) = submit(&state, task("first", false));
        assert!(supervised);
        assert!(state.interject.has_tagged_notice(SID, INBOX_TAG));

        // SID itself answers a native AskUserQuestion: finish_answer must NOT swallow its pointer.
        let mut sup_native = task(SID, false);
        sup_native.agent_kind = Some(PARENT.as_str().into());
        sup_native.output_format = OutputFormat::Json;
        sup_native.ask_user_question = true;
        let (entry, mut rx, _) = submit(&state, sup_native);
        assert!(entry.coordinator.try_submit(human_answer()));
        let outcome = finish_answer(&state, &entry, rx.recv().await.unwrap());
        assert_eq!(outcome.exit_code, 0);
        assert!(
            !outcome.stdout.contains("[AskHuman Inbox:"),
            "native question JSON must not carry inbox reminder text"
        );
        assert!(
            state.interject.has_tagged_notice(SID, INBOX_TAG),
            "answering a native question must not consume the session's pending inbox pointer"
        );
    }
}
