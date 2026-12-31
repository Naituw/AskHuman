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
mod tests;

#[cfg(test)]
mod supervision_tests;
