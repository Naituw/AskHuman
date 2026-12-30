//! The window-side edits of a session: its mark and its title (`docs/specs/session-marks.md`).
//!
//! The daemon owns both stores. A mark is one write. A title the person typed is pinned (the
//! Agent's own naming is refused from then on), shown at once in AskHuman, and carried to the
//! Agent's terminal and to the Agent's own interface by the layers `title_sync` and
//! `native_title` already use for an Agent's title.

use super::*;
use crate::agents::native_title::{self, Level};
use crate::agents::session_edit::{LayerId, LayerReport, LayerState, Op, TitleReport};
use crate::agents::session_marks::Mark;
use crate::agents::title_history::{self, TitleSource};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use crate::agents::title_sync;
use crate::agents::{session_marks, session_titles, title};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Instant;

/// How long the editor waits for the layers of one title. A layer still at work then is reported
/// as queued and goes on in the background.
const LAYER_BOUND: Duration = Duration::from_secs(8);

/// How long a mark chosen in the new-task form waits for its task. An Agent reports within
/// seconds; a terminal held at a login prompt can take longer.
const LAUNCH_MARK_TTL: Duration = Duration::from_secs(30 * 60);

/// More tasks than a person starts at once: past this the oldest mark is dropped.
const LAUNCH_MARK_CAP: usize = 64;

pub(super) async fn handle(state: &Arc<ServerState>, op: Op) -> Result<Value, String> {
    match op {
        Op::SetMark {
            agent,
            session_id,
            mark,
        } => set_mark(agent, &session_id, mark),
        Op::SetTitle {
            agent,
            session_id,
            title,
        } => set_title(state, agent, &session_id, &title).await,
        Op::ArmLaunchMark {
            agent,
            launch_id,
            mark,
        } => arm_launch_mark(state, agent, &launch_id, &mark),
        // The Mac that owns the session applies it: the answer comes back in the same shape.
        Op::OnMac { host_id, edit } => super::ios_marks::edit_on_mac(state, &host_id, *edit).await,
        Op::DetachSession { agent, session_id } => {
            Ok(collab::gui_detach_session(state, agent, &session_id))
        }
        Op::AdoptSession {
            target_agent,
            target_session_id,
            supervisor_agent,
            supervisor_session_id,
        } => Ok(collab::gui_adopt_session(
            state,
            target_agent,
            &target_session_id,
            supervisor_agent,
            &supervisor_session_id,
        )),
        Op::PromoteSupervisedRequest { request_id } => {
            Ok(collab::gui_promote_supervised_request(state, &request_id))
        }
        Op::ReadSupervisorInbox { agent, session_id } => {
            Ok(collab::gui_read_supervisor_inbox(state, agent, &session_id))
        }
        // Only the IPC loop can authenticate a destructive or local-peer-only edit.
        Op::CloseSession { .. } | Op::PrepareRexFocus { .. } => Ok(collab::unauthenticated_close()),
        Op::Collab { request } => super::collab::handle(state, request).await,
        Op::ResolveAgentRefs { ids, host_id } => resolve_agent_refs(state, ids, host_id).await,
        Op::AgentMentionList { host_id } => agent_mention_list(state, host_id).await,
    }
}

const MAX_AGENT_REF_STATES: usize = 200;

fn normalized_remote_host(host_id: Option<&str>) -> Option<&str> {
    host_id
        .map(str::trim)
        .filter(|h| !h.is_empty() && !h.eq_ignore_ascii_case("local"))
}

async fn resolve_agent_refs(
    state: &Arc<ServerState>,
    ids: Vec<String>,
    host_id: Option<String>,
) -> Result<Value, String> {
    let mut seen = std::collections::HashSet::new();
    let deduped: Vec<String> = ids
        .into_iter()
        .filter(|id| seen.insert(id.clone()))
        .take(MAX_AGENT_REF_STATES)
        .collect();
    if deduped.is_empty() {
        return Ok(json!([]));
    }
    if let Some(remote) = normalized_remote_host(host_id.as_deref()) {
        let views = state.remote.agents_for(remote).unwrap_or_default();
        let index = crate::agent_refs::ResolutionIndex::from_remote_agents(&views);
        let resolved: Vec<_> = deduped.iter().map(|id| index.resolve_raw(id)).collect();
        return Ok(json!(resolved));
    }
    let records = state.agents.records_snapshot();
    let waiting: std::collections::HashSet<String> = state
        .registry
        .in_flight_human_agent_requests()
        .into_iter()
        .map(|(sid, _, _)| sid)
        .collect();
    let resolved = tokio::task::spawn_blocking(move || {
        let explicit = crate::agents::session_titles::entries_snapshot();
        let history = crate::history::own_session_summaries();
        let index =
            crate::agent_refs::ResolutionIndex::from_local(&records, &waiting, &explicit, &history);
        deduped
            .iter()
            .map(|id| index.resolve_raw(id))
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(json!(resolved))
}

async fn agent_mention_list(
    state: &Arc<ServerState>,
    host_id: Option<String>,
) -> Result<Value, String> {
    if let Some(remote) = normalized_remote_host(host_id.as_deref()) {
        let views = state.remote.agents_for(remote).unwrap_or_default();
        let items = crate::agent_refs::ResolutionIndex::from_remote_agents(&views).mention_items();
        return Ok(json!(items));
    }
    let records = state.agents.records_snapshot();
    let waiting: std::collections::HashSet<String> = state
        .registry
        .in_flight_human_agent_requests()
        .into_iter()
        .map(|(sid, _, _)| sid)
        .collect();
    let items = tokio::task::spawn_blocking(move || {
        let explicit = crate::agents::session_titles::entries_snapshot();
        let history = crate::history::own_session_summaries();
        crate::agent_refs::ResolutionIndex::from_local(&records, &waiting, &explicit, &history)
            .mention_items()
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(json!(items))
}

/// The marks chosen for tasks that are still starting, by launch id. They live in memory only: a
/// daemon that restarts in between forgets them, and the task simply starts without its mark.
#[derive(Default)]
pub(super) struct LaunchMarks(HashMap<String, Armed>);

struct Armed {
    kind: AgentKind,
    mark: Mark,
    at: Instant,
}

impl LaunchMarks {
    fn arm(&mut self, launch_id: &str, kind: AgentKind, mark: Mark, now: Instant) {
        self.0
            .retain(|_, armed| now.duration_since(armed.at) < LAUNCH_MARK_TTL);
        if self.0.len() >= LAUNCH_MARK_CAP && !self.0.contains_key(launch_id) {
            let oldest = self
                .0
                .iter()
                .min_by_key(|(_, armed)| armed.at)
                .map(|(id, _)| id.clone());
            if let Some(oldest) = oldest {
                self.0.remove(&oldest);
            }
        }
        self.0.insert(
            launch_id.to_string(),
            Armed {
                kind,
                mark,
                at: now,
            },
        );
    }

    /// The mark waiting for this launch, once: the first report of the Agent claims it. An id of
    /// another Agent is not this launch's and stays where it is.
    fn take(&mut self, launch_id: &str, kind: AgentKind, now: Instant) -> Option<Mark> {
        if self.0.get(launch_id)?.kind != kind {
            return None;
        }
        let armed = self.0.remove(launch_id)?;
        (now.duration_since(armed.at) < LAUNCH_MARK_TTL).then_some(armed.mark)
    }
}

pub(super) fn arm_launch_mark(
    state: &Arc<ServerState>,
    kind: AgentKind,
    launch_id: &str,
    mark: &Mark,
) -> Result<Value, String> {
    let launch_id = launch_id.trim();
    if launch_id.is_empty() {
        return Err("the launch id is empty".into());
    }
    // Checked now, while the person can still see the form, not when the Agent reports.
    let mark = session_marks::validate(mark).map_err(|error| error.to_string())?;
    state
        .launch_marks
        .lock()
        .unwrap()
        .arm(launch_id, kind, mark, Instant::now());
    Ok(json!({ "armed": true }))
}

/// Put the mark chosen for a launch on the session its Agent has just reported under that id.
pub(super) fn apply_launch_mark(
    state: &Arc<ServerState>,
    kind: AgentKind,
    session_id: &str,
    launch_id: &str,
) {
    let Some(mark) = state
        .launch_marks
        .lock()
        .unwrap()
        .take(launch_id, kind, Instant::now())
    else {
        return;
    };
    // A mark the person gave the session before its first report stands.
    if session_marks::get(kind, session_id).is_some() {
        return;
    }
    if let Err(error) = session_marks::set(kind, session_id, &mark) {
        log(&format!(
            "session edit: cannot put the mark of launch {launch_id} on {}:{}: {error}",
            kind.as_str(),
            session_id.chars().take(8).collect::<String>()
        ));
    }
}

fn set_mark(kind: AgentKind, session_id: &str, mark: Option<Mark>) -> Result<Value, String> {
    let stored = match mark {
        Some(mark) => {
            Some(session_marks::set(kind, session_id, &mark).map_err(|error| error.to_string())?)
        }
        None => {
            session_marks::clear(kind, session_id).map_err(|error| error.to_string())?;
            None
        }
    };
    Ok(json!({ "mark": stored }))
}

async fn set_title(
    state: &Arc<ServerState>,
    kind: AgentKind,
    session_id: &str,
    raw: &str,
) -> Result<Value, String> {
    let sid = session_id.trim().to_string();
    if sid.is_empty() {
        return Err("the session id is empty".into());
    }
    let config = state.config_snapshot();

    // The name the Agent shows right now is the baseline a later rename in the Agent is measured
    // against. An Agent whose files cannot be read is not a reason to refuse the person's title.
    let baseline = {
        let (owned, codex) = (sid.clone(), config.codex_desktop.clone());
        tokio::task::spawn_blocking(move || title::name_before_update(kind, &owned, &codex))
            .await
            .map_err(|error| error.to_string())?
            .unwrap_or_else(|error| {
                log(&format!(
                    "session edit: cannot read the Agent's own name for {}:{}: {error}",
                    kind.as_str(),
                    sid.chars().take(8).collect::<String>()
                ));
                None
            })
    };

    let entry = match session_titles::set_user(kind, &sid, raw, baseline.as_deref()) {
        Ok(entry) => entry,
        Err(session_titles::SetError::Empty) => return Err("the title is empty".into()),
        Err(session_titles::SetError::Manual(_)) => {
            return Err("the title could not be stored".into())
        }
    };
    let clean = entry.title.clone();
    // A person's rename holds back whatever the Agent had still queued before it.
    state.native_titles.withdraw(kind, &sid);

    {
        let project = state.agents.cwd_of(kind, &sid);
        let (sid, clean) = (sid.clone(), clean.clone());
        let _ = tokio::task::spawn_blocking(move || {
            title_history::observe(kind, &sid, &clean, TitleSource::Manual, project.as_deref())
        })
        .await;
    }
    publish_session_title(
        state,
        kind,
        &sid,
        Some(&clean),
        entry.baseline_native_title.as_deref(),
        true,
    );

    let terminal = terminal_layer(
        state,
        kind,
        &sid,
        &clean,
        config.session_title.sync_terminal,
    );
    let native = native_layer(
        state,
        kind,
        &sid,
        &clean,
        &config,
        entry.native_synced_title.as_deref() == Some(clean.as_str()),
    );
    let (terminal, native) = tokio::join!(terminal, native);
    let report = TitleReport {
        title: clean,
        layers: vec![
            LayerReport::new(LayerId::Askhuman, LayerState::Done, "saved"),
            terminal,
            native,
        ],
    };
    serde_json::to_value(&report).map_err(|error| error.to_string())
}

/// Rename the terminal, tab or multiplexer window the Agent runs in.
async fn terminal_layer(
    state: &Arc<ServerState>,
    kind: AgentKind,
    sid: &str,
    title: &str,
    enabled: bool,
) -> LayerReport {
    let layer = |outcome, detail: &str| LayerReport::new(LayerId::Terminal, outcome, detail);
    if !enabled {
        return layer(LayerState::Skipped, "terminal sync is off");
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (state, kind, sid, title);
        layer(
            LayerState::Skipped,
            "this system gives the daemon no way to find the Agent's terminal",
        )
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        // Only a process that is running now: the pid of a finished session may be someone else's.
        let Some(pid) = state.agents.live_pid_of(kind, sid) else {
            return layer(LayerState::Skipped, "the Agent is not running");
        };
        let title = title.to_string();
        let work = tokio::task::spawn_blocking(move || {
            let env = title_sync::ContainerEnv::from_agent_process(pid);
            title_sync::set_terminal_title(
                &env,
                &title,
                &|| title_sync::find_outermost_tty_from(pid),
                false,
            )
        });
        match tokio::time::timeout(LAYER_BOUND, work).await {
            Ok(Ok(done)) => layer(
                match done.status {
                    title_sync::Status::Done => LayerState::Done,
                    title_sync::Status::Skipped => LayerState::Skipped,
                    title_sync::Status::Failed => LayerState::Failed,
                },
                &done.detail,
            ),
            Ok(Err(error)) => layer(LayerState::Failed, &format!("internal error: {error}")),
            Err(_) => layer(LayerState::Queued, "still renaming"),
        }
    }
}

/// Write the title into the Agent's own interface, as far as the Agent has a channel for it.
async fn native_layer(
    state: &Arc<ServerState>,
    kind: AgentKind,
    sid: &str,
    title: &str,
    config: &AppConfig,
    already_written: bool,
) -> LayerReport {
    let channel = if native_title::daemon_writes(kind) {
        native_title::level(kind)
    } else {
        // Antigravity's language server answers only to the Agent's own process.
        Level::None
    };
    let layer = |outcome, detail: &str| LayerReport {
        level: Some(channel),
        ..LayerReport::new(LayerId::Native, outcome, detail)
    };
    if channel == Level::None {
        return layer(
            LayerState::Skipped,
            "the daemon has no channel into this Agent",
        );
    }
    if !config.session_title.sync_native {
        return layer(LayerState::Skipped, "native sync is off");
    }
    if already_written {
        return layer(LayerState::Done, "the Agent shows this title already");
    }
    // Codex Desktop keeps the name of an open thread itself: only its own tool renames it live.
    if kind == AgentKind::Codex {
        let (sid, codex) = (sid.to_string(), config.codex_desktop.clone());
        let desktop = tokio::task::spawn_blocking(move || {
            crate::codex_desktop::is_desktop_thread(&codex, &sid)
        })
        .await
        .unwrap_or(false);
        if desktop {
            return layer(
                LayerState::Skipped,
                "Codex Desktop renames an open thread only through its own tool",
            );
        }
    }
    let request = native_title::Request {
        kind,
        session_id: sid.to_string(),
        title: title.to_string(),
        codex: config.codex_desktop.clone(),
        host_pid: state.agents.pid_of(kind, sid),
    };
    let writer = Arc::clone(state);
    let task = tokio::spawn(async move {
        let outcome = writer.native_titles.write(request.clone()).await;
        finish_native_write(&writer, &request, &outcome).await;
        outcome
    });
    match tokio::time::timeout(LAYER_BOUND, task).await {
        Ok(Ok(native_title::Outcome::Written)) => layer(LayerState::Done, "written"),
        Ok(Ok(native_title::Outcome::Queued)) => {
            layer(LayerState::Queued, "the Agent takes it up by itself")
        }
        Ok(Ok(native_title::Outcome::Protected(_))) => {
            layer(LayerState::Skipped, "preserving a manual Pi title")
        }
        Ok(Ok(native_title::Outcome::Skipped(reason))) => layer(LayerState::Skipped, &reason),
        Ok(Ok(native_title::Outcome::Failed(reason))) => layer(LayerState::Failed, &reason),
        Ok(Err(error)) => layer(LayerState::Failed, &format!("internal error: {error}")),
        Err(_) => layer(LayerState::Queued, "still being written"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::native_title::{Outcome, Recording};
    use crate::agents::LifecycleEvent;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    fn recording(outcome: Outcome) -> Arc<Recording> {
        let writer = Arc::new(Recording::default());
        *writer.outcome.lock().unwrap() = outcome;
        writer
    }

    fn mark(glyph: &str, color: &str, label: &str) -> Mark {
        Mark {
            glyph: glyph.into(),
            color: color.into(),
            label: label.into(),
        }
    }

    fn layers(reply: &Value) -> Vec<(String, String, String)> {
        reply["layers"]
            .as_array()
            .expect("a title reply lists its layers")
            .iter()
            .map(|layer| {
                (
                    layer["id"].as_str().unwrap().to_string(),
                    layer["state"].as_str().unwrap().to_string(),
                    layer["detail"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    }

    #[test]
    fn a_mark_is_stored_replaced_and_taken_off() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime();
        let state = super::super::test_state(dir.path());
        session_marks::with_test_file(&dir.path().join("marks.json"), || {
            let set = |mark: Option<Mark>| {
                rt.block_on(handle(
                    &state,
                    Op::SetMark {
                        agent: AgentKind::Claude,
                        session_id: "s1".into(),
                        mark,
                    },
                ))
            };
            let reply = set(Some(mark("F", "blue", "前端"))).unwrap();
            assert_eq!(
                reply,
                json!({"mark": {"glyph": "F", "color": "blue", "label": "前端"}})
            );
            assert_eq!(
                session_marks::get(AgentKind::Claude, "s1"),
                Some(mark("F", "blue", "前端"))
            );
            // Another Agent with the same session id is another session.
            assert_eq!(session_marks::get(AgentKind::Codex, "s1"), None);

            // The person's input is cleaned, and what is no mark is refused with the store as it was.
            let reply = set(Some(mark("e", "teal", "  iOS   发版 "))).unwrap();
            assert_eq!(reply["mark"]["glyph"], "E");
            assert_eq!(reply["mark"]["label"], "iOS 发版");
            assert!(set(Some(mark("🚀", "teal", ""))).is_err());
            assert!(set(Some(mark("ab", "teal", ""))).is_err());
            assert!(set(Some(mark("A", "chartreuse", ""))).is_err());
            assert_eq!(
                session_marks::get(AgentKind::Claude, "s1").unwrap().glyph,
                "E"
            );

            assert_eq!(set(None).unwrap(), json!({"mark": null}));
            assert_eq!(session_marks::get(AgentKind::Claude, "s1"), None);
        });
    }

    #[test]
    fn a_mark_chosen_for_a_launch_goes_on_the_session_that_reports_under_its_id_once() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime();
        let state = super::super::test_state(dir.path());
        session_marks::with_test_file(&dir.path().join("marks.json"), || {
            let arm = |kind, id: &str, mark: Mark| {
                rt.block_on(handle(
                    &state,
                    Op::ArmLaunchMark {
                        agent: kind,
                        launch_id: id.into(),
                        mark,
                    },
                ))
            };
            // What is no mark, and what names no launch, is refused up front.
            assert!(arm(AgentKind::Claude, "L1", mark("🚀", "teal", "")).is_err());
            assert!(arm(AgentKind::Claude, "  ", mark("F", "blue", "")).is_err());
            assert_eq!(
                arm(AgentKind::Claude, "L1", mark("f", "blue", " 前端 ")).unwrap(),
                json!({"armed": true})
            );

            // Another launch, or another Agent under the same id, takes nothing.
            apply_launch_mark(&state, AgentKind::Claude, "s1", "L2");
            apply_launch_mark(&state, AgentKind::Codex, "s1", "L1");
            assert_eq!(session_marks::get(AgentKind::Claude, "s1"), None);
            assert_eq!(session_marks::get(AgentKind::Codex, "s1"), None);

            // The Agent that was started claims it, cleaned like any other mark.
            apply_launch_mark(&state, AgentKind::Claude, "s1", "L1");
            assert_eq!(
                session_marks::get(AgentKind::Claude, "s1"),
                Some(mark("F", "blue", "前端"))
            );

            // It is the launch's alone: a second session under the same id is not marked, and the
            // person's later change of the mark is not undone by a later report.
            apply_launch_mark(&state, AgentKind::Claude, "s2", "L1");
            assert_eq!(session_marks::get(AgentKind::Claude, "s2"), None);
            session_marks::clear(AgentKind::Claude, "s1").unwrap();
            apply_launch_mark(&state, AgentKind::Claude, "s1", "L1");
            assert_eq!(session_marks::get(AgentKind::Claude, "s1"), None);
        });
    }

    #[test]
    fn a_mark_the_person_gave_the_session_first_stands_over_the_one_chosen_for_its_launch() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime();
        let state = super::super::test_state(dir.path());
        session_marks::with_test_file(&dir.path().join("marks.json"), || {
            rt.block_on(handle(
                &state,
                Op::ArmLaunchMark {
                    agent: AgentKind::Claude,
                    launch_id: "L1".into(),
                    mark: mark("F", "blue", "form"),
                },
            ))
            .unwrap();
            session_marks::set(AgentKind::Claude, "s1", &mark("G", "red", "hand")).unwrap();
            apply_launch_mark(&state, AgentKind::Claude, "s1", "L1");
            assert_eq!(
                session_marks::get(AgentKind::Claude, "s1"),
                Some(mark("G", "red", "hand"))
            );
        });
    }

    #[test]
    fn marks_waiting_for_a_launch_expire_and_are_capped() {
        let t0 = Instant::now();
        let mut held = LaunchMarks::default();
        held.arm("old", AgentKind::Claude, mark("F", "blue", ""), t0);
        // Within the time to live it is still there; past it, it is gone.
        assert!(held
            .take(
                "old",
                AgentKind::Claude,
                t0 + LAUNCH_MARK_TTL - Duration::from_secs(1)
            )
            .is_some());
        held.arm("old", AgentKind::Claude, mark("F", "blue", ""), t0);
        assert!(held
            .take("old", AgentKind::Claude, t0 + LAUNCH_MARK_TTL)
            .is_none());
        assert!(
            held.0.is_empty(),
            "an expired mark is dropped when it is asked for"
        );

        // Arming sweeps what expired, and past the cap the oldest makes room.
        held.arm("stale", AgentKind::Claude, mark("F", "blue", ""), t0);
        let later = t0 + LAUNCH_MARK_TTL + Duration::from_secs(1);
        for i in 0..LAUNCH_MARK_CAP {
            held.arm(
                &format!("id-{i}"),
                AgentKind::Codex,
                mark("C", "teal", ""),
                later + Duration::from_millis(i as u64),
            );
        }
        assert!(!held.0.contains_key("stale"));
        assert_eq!(held.0.len(), LAUNCH_MARK_CAP);
        held.arm(
            "newest",
            AgentKind::Codex,
            mark("N", "red", ""),
            later + Duration::from_secs(5),
        );
        assert_eq!(held.0.len(), LAUNCH_MARK_CAP);
        assert!(!held.0.contains_key("id-0"), "the oldest went");
        assert!(held.0.contains_key("newest"));
        // Arming the same id again replaces its mark without costing another one its place.
        held.arm(
            "newest",
            AgentKind::Codex,
            mark("M", "red", ""),
            later + Duration::from_secs(6),
        );
        assert_eq!(held.0.len(), LAUNCH_MARK_CAP);
        assert_eq!(held.0["newest"].mark.glyph, "M");
    }

    #[test]
    fn a_title_is_pinned_shown_and_written_into_the_agent_and_the_agent_may_no_longer_name() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime();
        let writer = recording(Outcome::Written);
        let state = super::super::test_state_with_native(dir.path(), writer.clone());
        let (kind, sid) = (AgentKind::Cursor, "cursor-edit-1");
        state
            .agents
            .apply_event(kind, LifecycleEvent::TurnStart, sid, None, None, 100);
        session_titles::with_test_file(&dir.path().join("titles.json"), || {
            let reply = rt
                .block_on(handle(
                    &state,
                    Op::SetTitle {
                        agent: kind,
                        session_id: sid.into(),
                        title: "  My   plan \n".into(),
                    },
                ))
                .unwrap();
            assert_eq!(reply["title"], "My plan");
            let terminal_detail = if cfg!(any(target_os = "macos", target_os = "linux")) {
                "the Agent is not running"
            } else {
                "this system gives the daemon no way to find the Agent's terminal"
            };
            assert_eq!(
                layers(&reply),
                vec![
                    ("askhuman".into(), "done".into(), "saved".into()),
                    ("terminal".into(), "skipped".into(), terminal_detail.into()),
                    ("native".into(), "done".into(), "written".into()),
                ]
            );
            assert_eq!(reply["layers"][2]["level"], "live");

            let entry = session_titles::get_entry(kind, sid).unwrap();
            assert_eq!((entry.title.as_str(), entry.pinned), ("My plan", true));
            assert_eq!(entry.native_synced_title.as_deref(), Some("My plan"));
            assert_eq!(
                state.agents.cached_session_title(kind, sid).as_deref(),
                Some("My plan")
            );
            {
                let requests = writer.requests.lock().unwrap();
                assert_eq!(requests.len(), 1);
                assert_eq!(requests[0].title, "My plan");
            }

            // The same title again needs no second write.
            let again = rt
                .block_on(handle(
                    &state,
                    Op::SetTitle {
                        agent: kind,
                        session_id: sid.into(),
                        title: "My plan".into(),
                    },
                ))
                .unwrap();
            assert_eq!(
                layers(&again)[2],
                (
                    "native".into(),
                    "done".into(),
                    "the Agent shows this title already".into()
                )
            );
            assert_eq!(writer.requests.lock().unwrap().len(), 1);

            // The Agent's own naming is refused, and told to stop, whatever it proposes.
            let refusal = rt.block_on(super::super::handle_set_session_title(
                &state,
                "cursor",
                sid,
                None,
                None,
                Some("Agent title"),
                None,
                false,
            ));
            assert!(
                refusal.starts_with("skipped: Cursor is preserving a manually chosen title."),
                "{refusal}"
            );
            assert!(refusal.contains("Stop automatic naming"));
            let cleared = rt.block_on(super::super::handle_set_session_title(
                &state, "cursor", sid, None, None, None, None, false,
            ));
            assert_eq!(cleared, refusal, "an Agent cannot clear it either");
            assert_eq!(
                session_titles::get_entry(kind, sid).unwrap().title,
                "My plan"
            );
            assert_eq!(writer.requests.lock().unwrap().len(), 1);

            // The person can rename again at any time.
            let renamed = rt
                .block_on(handle(
                    &state,
                    Op::SetTitle {
                        agent: kind,
                        session_id: sid.into(),
                        title: "Second name".into(),
                    },
                ))
                .unwrap();
            assert_eq!(renamed["title"], "Second name");
            assert_eq!(writer.requests.lock().unwrap().len(), 2);
            assert!(session_titles::is_pinned(kind, sid));
        });
    }

    #[test]
    fn a_title_that_is_empty_is_refused_and_nothing_changes() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime();
        let writer = recording(Outcome::Written);
        let state = super::super::test_state_with_native(dir.path(), writer.clone());
        session_titles::with_test_file(&dir.path().join("titles.json"), || {
            for (sid, title) in [("s1", "  \n "), ("  ", "Name")] {
                let result = rt.block_on(handle(
                    &state,
                    Op::SetTitle {
                        agent: AgentKind::Claude,
                        session_id: sid.into(),
                        title: title.into(),
                    },
                ));
                assert!(result.is_err(), "{sid:?} {title:?}");
            }
            assert!(!session_titles::is_pinned(AgentKind::Claude, "s1"));
            assert!(writer.requests.lock().unwrap().is_empty());
        });
    }

    #[test]
    fn an_agent_without_a_channel_into_it_is_reported_as_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime();
        let writer = recording(Outcome::Written);
        let state = super::super::test_state_with_native(dir.path(), writer.clone());
        session_titles::with_test_file(&dir.path().join("titles.json"), || {
            let reply = rt
                .block_on(handle(
                    &state,
                    Op::SetTitle {
                        agent: AgentKind::Antigravity,
                        session_id: "conv-1".into(),
                        title: "Plan".into(),
                    },
                ))
                .unwrap();
            let native = &reply["layers"][2];
            assert_eq!(native["id"], "native");
            assert_eq!(native["state"], "skipped");
            assert_eq!(native["level"], "none");
            assert!(writer.requests.lock().unwrap().is_empty());
            // The title is still the person's, in AskHuman and for the Agent's naming.
            assert!(session_titles::is_pinned(AgentKind::Antigravity, "conv-1"));
        });
    }

    #[test]
    fn the_sync_switches_decide_which_layers_run() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime();
        let writer = recording(Outcome::Written);
        let state = super::super::test_state_with_native(dir.path(), writer.clone());
        state.config.lock().unwrap().session_title.sync_native = false;
        state.config.lock().unwrap().session_title.sync_terminal = false;
        session_titles::with_test_file(&dir.path().join("titles.json"), || {
            let reply = rt
                .block_on(handle(
                    &state,
                    Op::SetTitle {
                        agent: AgentKind::Cursor,
                        session_id: "c1".into(),
                        title: "Plan".into(),
                    },
                ))
                .unwrap();
            assert_eq!(
                layers(&reply)[1..],
                [
                    (
                        "terminal".into(),
                        "skipped".into(),
                        "terminal sync is off".into()
                    ),
                    (
                        "native".into(),
                        "skipped".into(),
                        "native sync is off".into()
                    ),
                ]
            );
            assert!(writer.requests.lock().unwrap().is_empty());
        });
    }

    /// Set in the environment of a stand-in Agent: the test binary started with it sleeps.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    const STAND_IN_FLAG: &str = "ASKHUMAN_TEST_STAND_IN_AGENT";

    /// The body of a stand-in Agent. In a normal run of the suite this returns at once; the copy of
    /// the test binary that [`StandInAgent`] starts sleeps here.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn stand_in_agent_body() {
        if std::env::var_os(STAND_IN_FLAG).is_some() {
            std::thread::sleep(Duration::from_secs(120));
        }
    }

    /// A stand-in Agent process with an environment of its own. A system program would not do: its
    /// environment is hidden from other processes. It is detached from this test (its parent is
    /// gone), so the environment search cannot climb into the terminal that runs the tests, and it
    /// is killed when the guard drops.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    struct StandInAgent(u32);

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    impl StandInAgent {
        fn start(vars: &[(&str, &str)]) -> Self {
            let exe = std::env::current_exe().unwrap();
            let name = format!(
                "{}::stand_in_agent_body",
                module_path!().split_once("::").unwrap().1
            );
            let assignments: String = vars
                .iter()
                .map(|(name, value)| format!("{name}='{value}' "))
                .collect();
            let output = std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg(format!(
                    "/usr/bin/env -i {assignments}{STAND_IN_FLAG}=1 '{}' --exact {name} --nocapture >/dev/null 2>&1 & echo $!",
                    exe.display()
                ))
                .output()
                .unwrap();
            let pid: u32 = String::from_utf8_lossy(&output.stdout)
                .trim()
                .parse()
                .unwrap();
            let agent = Self(pid);
            // The environment is readable once the new image has started.
            for _ in 0..200 {
                if crate::agents::detect::process_env(pid)
                    .is_some_and(|env| env.contains_key(STAND_IN_FLAG))
                {
                    return agent;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            panic!("the stand-in Agent did not start");
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    impl Drop for StandInAgent {
        fn drop(&mut self) {
            // SAFETY: plain signal delivery to the process this guard started.
            unsafe {
                libc::kill(self.0 as i32, libc::SIGKILL);
            }
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn daemon_reads_the_agents_zellij_session_without_forwarding_unrelated_variables() {
        let agent = StandInAgent::start(&[
            ("ZELLIJ", "0"),
            ("ZELLIJ_SESSION_NAME", "a=b"),
            ("OTHER", "unrelated"),
        ]);
        let env = title_sync::ContainerEnv::from_agent_process(agent.0);
        assert!(env.zellij);
        assert_eq!(
            env.child_env,
            Some(vec![
                ("ZELLIJ".into(), "0".into()),
                ("ZELLIJ_SESSION_NAME".into(), "a=b".into()),
            ])
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn the_terminal_of_a_running_agent_is_renamed_from_inside_its_own_container() {
        use crate::onboarding::testutil;
        use std::os::unix::fs::PermissionsExt;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "the_terminal_of_a_running_agent_is_renamed_from_inside_its_own_container",
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("tmux.log");
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let fake_tmux = bin.join("tmux");
        std::fs::write(
            &fake_tmux,
            format!(
                "#!/bin/sh\nprintf '%s|%s|%s' \"$TMUX\" \"$TMUX_PANE\" \"$*\" > '{}'\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake_tmux, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:/usr/bin:/bin", bin.display());
        let agent = StandInAgent::start(&[
            ("TMUX", "/agent/socket,7,0"),
            ("TMUX_PANE", "%7"),
            ("PATH", path.as_str()),
        ]);

        let rt = runtime();
        let state = super::super::test_state(dir.path());
        let (kind, sid) = (AgentKind::Claude, "claude-terminal-1");
        state.agents.apply_event(
            kind,
            LifecycleEvent::TurnStart,
            sid,
            Some(agent.0),
            None,
            100,
        );
        let layer = rt.block_on(terminal_layer(&state, kind, sid, "My plan", true));
        assert_eq!(
            (layer.state, layer.detail.as_str()),
            (LayerState::Done, "renamed tmux window (%7)")
        );
        let socket = crate::integrations::agent_launch::tmux_socket_name().unwrap();
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            format!("/agent/socket,7,0|%7|-L {socket} rename-window -t %7 -- My plan")
        );

        // Once the Agent has ended its process id may be anyone's: the terminal is left alone.
        state.agents.apply_event(
            kind,
            LifecycleEvent::SessionEnd,
            sid,
            Some(agent.0),
            None,
            200,
        );
        std::fs::remove_file(&log).unwrap();
        let layer = rt.block_on(terminal_layer(&state, kind, sid, "Another", true));
        assert_eq!(layer.state, LayerState::Skipped);
        assert!(!log.exists());
    }

    #[test]
    fn resolve_agent_refs_and_mention_list_cover_local_and_remote_hosts() {
        use crate::agent_refs::{AgentMentionItem, AgentRefState, AgentRefStateView};
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime();
        let state = super::super::test_state(dir.path());
        let codex_v7 = "0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b";
        state.agents.apply_event(
            AgentKind::Codex,
            LifecycleEvent::TurnStart,
            codex_v7,
            None,
            None,
            100,
        );
        state
            .agents
            .set_explicit_title(AgentKind::Codex, codex_v7, Some("Fix login test"), None);
        // Two colliding Claude sessions to verify fail-closed ambiguity.
        state.agents.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "aaaa1111-first",
            None,
            None,
            100,
        );
        state.agents.apply_event(
            AgentKind::Claude,
            LifecycleEvent::TurnStart,
            "aaaa2222-second",
            None,
            None,
            100,
        );
        // Seed a paired remote Mac's live AgentView snapshot and mark it online.
        let mut remote_agent =
            crate::ios::gateway::testkit::sample_agent("antigravity:remote9999-full", "waiting");
        remote_agent.title = "Remote iOS Tree Fix".into();
        state.remote.connection("mac-b", true);
        state.remote.agents("mac-b", &[remote_agent]);

        // Local resolution via daemon Op.
        let local_val = rt
            .block_on(handle(
                &state,
                Op::ResolveAgentRefs {
                    ids: vec![
                        "codex:0195a1b2-3c4d-7e8f".into(),
                        "claude:aaaa".into(),
                        "pi:9999dead".into(),
                    ],
                    host_id: None,
                },
            ))
            .unwrap();
        let local: Vec<AgentRefStateView> = serde_json::from_value(local_val).unwrap();
        assert_eq!(local.len(), 3);
        assert_eq!(
            local[0].resolved_id.as_deref(),
            Some(&*format!("codex:{codex_v7}"))
        );
        assert_eq!(local[0].title.as_deref(), Some("Fix login test"));
        assert_eq!(local[0].state, AgentRefState::Working);
        assert!(!local[0].ambiguous);

        assert!(local[1].ambiguous);
        assert_eq!(local[1].resolved_id, None);
        assert_eq!(local[1].state, AgentRefState::Gone);

        assert!(!local[2].ambiguous);
        assert_eq!(local[2].state, AgentRefState::Gone);

        // Remote paired Mac resolution via daemon Op.
        let remote_val = rt
            .block_on(handle(
                &state,
                Op::ResolveAgentRefs {
                    ids: vec!["antigravity:remote99".into()],
                    host_id: Some("mac-b".into()),
                },
            ))
            .unwrap();
        let remote: Vec<AgentRefStateView> = serde_json::from_value(remote_val).unwrap();
        assert_eq!(remote.len(), 1);
        assert_eq!(
            remote[0].resolved_id.as_deref(),
            Some("antigravity:remote9999-full")
        );
        assert_eq!(remote[0].title.as_deref(), Some("Remote iOS Tree Fix"));
        assert_eq!(remote[0].state, AgentRefState::Waiting);

        // Local & remote `@` mention list.
        let local_mentions: Vec<AgentMentionItem> = serde_json::from_value(
            rt.block_on(handle(&state, Op::AgentMentionList { host_id: None }))
                .unwrap(),
        )
        .unwrap();
        let codex_item = local_mentions
            .iter()
            .find(|m| m.session_id == codex_v7)
            .expect("codex mention item");
        assert_eq!(codex_item.short_id, "0195a1b2-3c4d-7e8f");
        assert_eq!(
            codex_item.reference,
            "[Fix login test](askhuman://agent/codex:0195a1b2-3c4d-7e8f)"
        );

        let remote_mentions: Vec<AgentMentionItem> = serde_json::from_value(
            rt.block_on(handle(
                &state,
                Op::AgentMentionList {
                    host_id: Some("mac-b".into()),
                },
            ))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(remote_mentions.len(), 1);
        assert_eq!(remote_mentions[0].session_id, "remote9999-full");
        assert_eq!(remote_mentions[0].state, AgentRefState::Waiting);

        // Once the paired remote Mac disconnects, stale cached agents must not be reported live.
        state.remote.connection("mac-b", false);
        let offline_refs: Vec<AgentRefStateView> = serde_json::from_value(
            rt.block_on(handle(
                &state,
                Op::ResolveAgentRefs {
                    ids: vec!["antigravity:remote99".into()],
                    host_id: Some("mac-b".into()),
                },
            ))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(offline_refs.len(), 1);
        assert_eq!(offline_refs[0].state, AgentRefState::Gone);
        assert_eq!(offline_refs[0].resolved_id, None);
        assert_eq!(offline_refs[0].title, None);

        let offline_mentions: Vec<AgentMentionItem> = serde_json::from_value(
            rt.block_on(handle(
                &state,
                Op::AgentMentionList {
                    host_id: Some("mac-b".into()),
                },
            ))
            .unwrap(),
        )
        .unwrap();
        assert!(offline_mentions.is_empty());
    }
}
