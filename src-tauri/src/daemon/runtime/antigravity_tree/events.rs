//! Antigravity hook messages as the daemon handles them: what a conversation's events do to the
//! registry, how the `Stop` gate answers, and when a queued message reaches the agent.
//!
//! The messages are the ones the real hook builds (`antigravity_hook::wire`), played over an
//! in-memory connection into the daemon's own control loop.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};
use tokio::io::{AsyncWriteExt, BufReader, DuplexStream};

use super::super::{control_loop, test_state, Control, Reader, ServerState, Writer};
use crate::agents::antigravity_hook::{wire, Ask, HookEvent};
use crate::agents::AgentKind;
use crate::ipc::{self, ClientMsg, InterjectAction, ServerMsg};

const ROOT: &str = "11111111-1111-4111-8111-111111111111";
const CHILD: &str = "22222222-2222-4222-8222-222222222222";
const OTHER: &str = "44444444-4444-4444-8444-444444444444";
const PARENT_TRANSCRIPT: &str = include_str!("fixtures/parent-transcript.jsonl");

/// A daemon, and the home directory it finds the transcripts under.
struct World {
    state: Arc<ServerState>,
    home: tempfile::TempDir,
    _directory: tempfile::TempDir,
}

fn world() -> World {
    let directory = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let state = test_state(directory.path());
    state.antigravity_trees.look_in(home.path());
    World {
        state,
        home,
        _directory: directory,
    }
}

fn transcript(home: &Path, id: &str) -> PathBuf {
    home.join(".gemini/antigravity/brain")
        .join(id)
        .join(".system_generated/logs/transcript_full.jsonl")
}

fn payload(home: &Path, id: &str, hook: &str, extra: Value) -> Value {
    let mut payload = json!({
        "hookEventName": hook,
        "conversationId": id,
        "transcriptPath": transcript(home, id),
        "workspacePaths": ["/work/project"],
    });
    for (key, value) in extra.as_object().unwrap() {
        payload[key] = value.clone();
    }
    payload
}

impl World {
    fn start(&self, id: &str) -> ClientMsg {
        let input = payload(self.home.path(), id, "SessionStart", json!({}));
        wire(HookEvent::SessionStart, &input, Ask::Nothing)
    }

    fn invocation(&self, id: &str, number: u64, ask: Ask) -> ClientMsg {
        let extra = json!({"invocationNum": number, "lastUserInput": "go"});
        let input = payload(self.home.path(), id, "PreInvocation", extra);
        wire(HookEvent::PreInvocation, &input, ask)
    }

    fn stop(&self, id: &str, idle: bool, ask: Ask) -> ClientMsg {
        let extra = json!({"fullyIdle": idle, "terminationReason": "NO_TOOL_CALL"});
        let input = payload(self.home.path(), id, "Stop", extra);
        wire(HookEvent::Stop, &input, ask)
    }

    /// The sessions the registry shows, with their states.
    fn sessions(&self) -> Vec<(String, String)> {
        let mut rows: Vec<_> = self
            .state
            .agents
            .snapshot()
            .as_array()
            .unwrap()
            .iter()
            .map(|record| {
                (
                    record["sessionId"].as_str().unwrap().to_string(),
                    record["state"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        rows.sort();
        rows
    }

    fn session(&self, id: &str, state: &str) -> (String, String) {
        (id.to_string(), state.to_string())
    }
}

/// The hook's end of a connection to the daemon.
struct Hook {
    reader: ipc::MessageReader<BufReader<DuplexStream>>,
    writer: DuplexStream,
}

fn connection() -> (Reader, Writer, Hook) {
    let (hook_out, daemon_in) = tokio::io::duplex(1 << 20);
    let (daemon_out, hook_in) = tokio::io::duplex(1 << 20);
    (
        Box::new(BufReader::new(daemon_in)),
        Box::new(daemon_out),
        Hook {
            reader: ipc::MessageReader::new(BufReader::new(hook_in)),
            writer: hook_out,
        },
    )
}

/// Plays one hook invocation the daemon answers at once, or not at all: the decision frames it
/// sent.
async fn call(state: &Arc<ServerState>, msg: ClientMsg) -> Vec<(InterjectAction, String)> {
    let (mut reader, mut writer, mut hook) = connection();
    ipc::write_msg(&mut hook.writer, &msg).await.unwrap();
    hook.writer.shutdown().await.unwrap();
    let control = control_loop(&mut reader, &mut writer, state).await;
    assert!(
        matches!(control, Control::Closed),
        "the daemon kept the connection"
    );
    drop(writer);
    let mut frames = Vec::new();
    while let Ok(Some(msg)) = hook.reader.read::<ServerMsg>().await {
        if let ServerMsg::InterjectDecision { action, text, .. } = msg {
            frames.push((action, text));
        }
    }
    frames
}

#[tokio::test]
async fn a_sub_agent_found_in_the_log_is_folded_into_its_root() {
    let world = world();
    let log = transcript(world.home.path(), ROOT);
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    std::fs::write(&log, PARENT_TRANSCRIPT).unwrap();

    // The sub-agent's own first hook can come before anything says whose it is.
    call(&world.state, world.start(CHILD)).await;
    assert_eq!(world.sessions(), [world.session(CHILD, "idle")]);
    // The root's next hook finds the creation in its log: the child stops being a session.
    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    assert_eq!(world.sessions(), [world.session(ROOT, "working")]);
    // And what it does from now on is not a session either.
    call(&world.state, world.invocation(CHILD, 0, Ask::Nothing)).await;
    call(&world.state, world.invocation(CHILD, 1, Ask::Nothing)).await;
    assert_eq!(world.sessions(), [world.session(ROOT, "working")]);
}

#[tokio::test]
async fn the_root_ends_its_turn_with_its_last_sub_agent() {
    let world = world();
    world.state.antigravity_trees.link(ROOT, CHILD);
    call(&world.state, world.start(ROOT)).await;
    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    call(&world.state, world.start(CHILD)).await;
    call(&world.state, world.invocation(CHILD, 0, Ask::Nothing)).await;
    // The root stopped with the sub-agent still working: that ends nothing.
    call(&world.state, world.stop(ROOT, false, Ask::Nothing)).await;
    assert_eq!(world.sessions(), [world.session(ROOT, "working")]);
    // The sub-agent's own end is the root's.
    call(&world.state, world.stop(CHILD, true, Ask::Nothing)).await;
    assert_eq!(world.sessions(), [world.session(ROOT, "idle")]);
    let result = world
        .state
        .agents
        .last_turn_result(AgentKind::Antigravity, ROOT)
        .expect("the root has a result");
    assert_eq!(
        result.outcome,
        crate::agents::result::TurnOutcome::Completed
    );
}

#[tokio::test]
async fn a_root_that_wakes_up_again_is_not_ended_by_its_sub_agent() {
    let world = world();
    world.state.antigravity_trees.link(ROOT, CHILD);
    call(&world.state, world.start(ROOT)).await;
    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    call(&world.state, world.stop(ROOT, false, Ask::Nothing)).await;
    // The root runs again (a message from the sub-agent woke it) before the sub-agent ends.
    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    call(&world.state, world.stop(CHILD, true, Ask::Nothing)).await;
    assert_eq!(world.sessions(), [world.session(ROOT, "working")]);
}

#[tokio::test]
async fn a_nonfinal_stop_with_running_sub_agent_skips_the_gate_and_settles_on_child_end() {
    let world = world();
    world.state.antigravity_trees.link(ROOT, CHILD);
    call(&world.state, world.start(ROOT)).await;
    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    call(&world.state, world.invocation(CHILD, 0, Ask::Nothing)).await;

    // The root stops while the sub-agent is still working: the gate skips immediately without holding.
    let gate = call(&world.state, world.stop(ROOT, false, Ask::StopGate)).await;
    assert_eq!(gate, [(InterjectAction::Skip, String::new())]);
    call(&world.state, world.stop(ROOT, false, Ask::Nothing)).await;
    assert_eq!(world.sessions(), [world.session(ROOT, "working")]);
    assert!(world.state.antigravity_trees.parked_for_wakeup(ROOT));
    assert!(!world.state.antigravity_trees.parked_on_tasks(ROOT));

    // When the child finishes without waking the root again, settle transitions the root to idle.
    call(&world.state, world.stop(CHILD, true, Ask::Nothing)).await;
    assert_eq!(world.sessions(), [world.session(ROOT, "idle")]);
    assert!(!world.state.antigravity_trees.is_paused(ROOT));
    assert!(!world.state.antigravity_trees.parked_for_wakeup(ROOT));
}

#[tokio::test]
async fn steered_root_while_subagent_runs_runs_new_turn_and_confirms_final_stop() {
    let world = world();
    world.state.antigravity_trees.link(ROOT, CHILD);
    call(&world.state, world.start(ROOT)).await;
    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    call(&world.state, world.invocation(CHILD, 0, Ask::Nothing)).await;

    // Root pauses while the sub-agent runs: gate skips and root becomes wakeable.
    assert_eq!(
        call(&world.state, world.stop(ROOT, false, Ask::StopGate)).await,
        [(InterjectAction::Skip, String::new())]
    );
    call(&world.state, world.stop(ROOT, false, Ask::Nothing)).await;
    assert!(world.state.antigravity_trees.parked_for_wakeup(ROOT));

    // A live steer wakes the root while the sub-agent is still running.
    let steer_input = payload(
        world.home.path(),
        ROOT,
        "PreInvocation",
        json!({"invocationNum": 0, "lastUserInput": "steer now"}),
    );
    call(
        &world.state,
        wire(HookEvent::PreInvocation, &steer_input, Ask::Nothing),
    )
    .await;
    assert!(!world.state.antigravity_trees.is_paused(ROOT));
    assert!(!world.state.antigravity_trees.parked_for_wakeup(ROOT));

    // Root replies to the steer and pauses again while the sub-agent still runs.
    assert_eq!(
        call(&world.state, world.stop(ROOT, false, Ask::StopGate)).await,
        [(InterjectAction::Skip, String::new())]
    );
    call(&world.state, world.stop(ROOT, false, Ask::Nothing)).await;
    assert_eq!(world.sessions(), [world.session(ROOT, "working")]);
    assert!(world.state.antigravity_trees.parked_for_wakeup(ROOT));

    // Sub-agent finishes and wakes root, which then reaches its genuine final Stop.
    call(&world.state, world.stop(CHILD, true, Ask::Nothing)).await;
    let wake_input = payload(
        world.home.path(),
        ROOT,
        "PreInvocation",
        json!({"invocationNum": 0, "lastUserInput": "steer now"}),
    );
    call(
        &world.state,
        wire(HookEvent::PreInvocation, &wake_input, Ask::Nothing),
    )
    .await;
    assert_eq!(
        call(&world.state, world.stop(ROOT, true, Ask::StopGate)).await,
        [(InterjectAction::None, String::new())]
    );
    call(&world.state, world.stop(ROOT, true, Ask::Nothing)).await;
    assert_eq!(world.sessions(), [world.session(ROOT, "idle")]);
}

#[tokio::test]
async fn subagent_system_wakeup_keeps_turn_gen_while_user_steer_advances_it() {
    let world = world();
    let log = transcript(world.home.path(), ROOT);
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    world.state.antigravity_trees.link(ROOT, CHILD);

    call(&world.state, world.start(ROOT)).await;
    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    call(&world.state, world.invocation(CHILD, 0, Ask::Nothing)).await;
    let turn_gen_initial = world
        .state
        .agents
        .active_record(AgentKind::Antigravity, ROOT)
        .unwrap()
        .turn_gen;

    // Root pauses while the sub-agent runs, then wakes on a SYSTEM_MESSAGE from the sub-agent.
    call(&world.state, world.stop(ROOT, false, Ask::Nothing)).await;
    std::fs::write(
        &log,
        format!(
            "{}\n",
            json!({
                "type": "SYSTEM_MESSAGE",
                "status": "DONE",
                "content": format!("<SYSTEM_MESSAGE>\n[Message] timestamp=t sender={CHILD} priority=P content=done\n</SYSTEM_MESSAGE>")
            })
        ),
    )
    .unwrap();
    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    assert_eq!(
        world
            .state
            .agents
            .active_record(AgentKind::Antigravity, ROOT)
            .unwrap()
            .turn_gen,
        turn_gen_initial,
        "sub-agent SYSTEM_MESSAGE wakeup must stay within the same logical turn"
    );

    // Pausing again and waking on a real USER_INPUT steer must start a fresh turn.
    call(&world.state, world.stop(ROOT, false, Ask::Nothing)).await;
    std::fs::write(
        &log,
        format!(
            "{}\n",
            json!({"type": "USER_INPUT", "status": "DONE", "content": "steer now"})
        ),
    )
    .unwrap();
    let steer_input = payload(
        world.home.path(),
        ROOT,
        "PreInvocation",
        json!({"invocationNum": 0, "lastUserInput": "steer now"}),
    );
    call(
        &world.state,
        wire(HookEvent::PreInvocation, &steer_input, Ask::Nothing),
    )
    .await;
    assert!(
        world
            .state
            .agents
            .active_record(AgentKind::Antigravity, ROOT)
            .unwrap()
            .turn_gen
            > turn_gen_initial,
        "a real USER_INPUT steer while paused on a sub-agent must advance turn_gen"
    );
}

#[tokio::test]
async fn silent_child_case_b_preserves_approved_end_and_notifies_supervisor_once() {
    let world = world();
    world
        .state
        .config
        .lock()
        .unwrap()
        .agent_collaboration
        .enabled = Some(true);
    let root_log = transcript(world.home.path(), ROOT);
    let child_log = transcript(world.home.path(), CHILD);
    std::fs::create_dir_all(root_log.parent().unwrap()).unwrap();
    std::fs::create_dir_all(child_log.parent().unwrap()).unwrap();
    std::fs::write(
        &root_log,
        format!(
            "{}\n",
            json!({
                "type": "GENERIC",
                "status": "DONE",
                "content": format!("Created the following subagent:\n{}", json!({"conversationId": CHILD}))
            })
        ),
    )
    .unwrap();
    std::fs::write(
        &child_log,
        format!(
            "{}\n{}\n",
            json!({
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "content": "",
                "tool_calls": [{"name": "run_command", "args": {"CommandLine": "sleep 3"}}]
            }),
            json!({
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "content": "SILENT_END"
            })
        ),
    )
    .unwrap();

    // Register a supervisor supervising ROOT so completion notices and approved_end are exercised.
    world
        .state
        .agents
        .upsert_working(AgentKind::Claude, OTHER, None, Some("/work/project".into()));
    call(&world.state, world.start(ROOT)).await;
    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    world
        .state
        .agents
        .set_supervisor(AgentKind::Antigravity, ROOT, AgentKind::Claude, OTHER)
        .unwrap();
    let initial_turn_gen = world
        .state
        .agents
        .active_record(AgentKind::Antigravity, ROOT)
        .unwrap()
        .turn_gen;
    assert!(world
        .state
        .agents
        .approve_end(AgentKind::Antigravity, ROOT, super::super::now_secs(), None)
        .is_some());

    // Child starts, root pauses waiting on child, then child finishes silently (Case B).
    call(&world.state, world.start(CHILD)).await;
    call(&world.state, world.invocation(CHILD, 0, Ask::Nothing)).await;
    call(&world.state, world.stop(ROOT, false, Ask::Nothing)).await;
    call(&world.state, world.stop(CHILD, true, Ask::Nothing)).await;

    // During the ~300ms window before agy injects `Subagent has gone idle`, ROOT must stay
    // working and paused with zero premature completion notices.
    assert_eq!(
        world.sessions(),
        [
            world.session(ROOT, "working"),
            world.session(OTHER, "working"),
        ]
    );
    assert!(world.state.antigravity_trees.is_paused(ROOT));
    assert!(world
        .state
        .collab_supervision
        .notices(&(AgentKind::Claude, OTHER.into()))
        .is_empty());

    // agy 1.6.5 injects `sender=system Subagent <CHILD> has gone idle` and wakes ROOT.
    std::fs::OpenOptions::new()
        .append(true)
        .open(&root_log)
        .and_then(|mut f| {
            use std::io::Write;
            writeln!(
                f,
                "{}",
                json!({
                    "type": "SYSTEM_MESSAGE",
                    "status": "DONE",
                    "content": format!(
                        "<SYSTEM_MESSAGE>\n[Message] timestamp=t sender=system priority=P content=Subagent {CHILD} has gone idle. This was the subagent's most recent response: SILENT_END\n</SYSTEM_MESSAGE>"
                    )
                })
            )
        })
        .unwrap();
    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    let rec_after_wake = world
        .state
        .agents
        .active_record(AgentKind::Antigravity, ROOT)
        .unwrap();
    assert_eq!(rec_after_wake.turn_gen, initial_turn_gen);
    assert!(
        rec_after_wake.approved_end.is_some(),
        "approved_end must survive silent sub-agent system wakeup"
    );

    // Genuine final Stop completes once, notifies supervisor once, and accepts approved_end.
    assert_eq!(
        call(&world.state, world.stop(ROOT, true, Ask::StopGate)).await,
        [(InterjectAction::None, String::new())]
    );
    call(&world.state, world.stop(ROOT, true, Ask::Nothing)).await;
    assert_eq!(
        world.sessions(),
        [world.session(ROOT, "idle"), world.session(OTHER, "working"),]
    );
    assert_eq!(
        world
            .state
            .collab_supervision
            .notices(&(AgentKind::Claude, OTHER.into()))
            .len(),
        1
    );
    let rec_final = world
        .state
        .agents
        .active_record(AgentKind::Antigravity, ROOT)
        .unwrap();
    assert_eq!(rec_final.turn_gen, initial_turn_gen);
    assert!(
        rec_final
            .approved_end
            .as_ref()
            .is_some_and(|a| a.completed_at.is_some()),
        "approved_end must be accepted on the genuine final Stop"
    );
}

#[tokio::test]
async fn fast_unlinked_child_final_stop_gate_folds_and_skips_instead_of_raising_card() {
    let world = world();
    let root_log = transcript(world.home.path(), ROOT);
    std::fs::create_dir_all(root_log.parent().unwrap()).unwrap();

    // Root is active, and has already written `invoke_subagent` to its transcript,
    // but the daemon has NOT scanned ROOT's transcript yet (CHILD is unlinked).
    call(&world.state, world.start(ROOT)).await;
    std::fs::write(
        &root_log,
        format!(
            "{}\n",
            json!({
                "type": "GENERIC",
                "status": "DONE",
                "content": format!("Created the following subagent:\n{}", json!({"conversationId": CHILD}))
            })
        ),
    )
    .unwrap();
    assert!(!world.state.antigravity_trees.is_child(CHILD));

    // Fast child reaches its final Stop gate before parent's follow_up runs.
    let gate = call(&world.state, world.stop(CHILD, true, Ask::StopGate)).await;
    assert_eq!(gate, [(InterjectAction::Skip, String::new())]);
    assert!(world.state.antigravity_trees.is_child(CHILD));
    assert_eq!(world.sessions(), [world.session(ROOT, "idle")]);
}

#[tokio::test]
async fn silent_child_case_b_transcript_before_pre_invocation_does_not_settle_early() {
    let world = world();
    world
        .state
        .config
        .lock()
        .unwrap()
        .agent_collaboration
        .enabled = Some(true);
    let root_log = transcript(world.home.path(), ROOT);
    let child_log = transcript(world.home.path(), CHILD);
    std::fs::create_dir_all(root_log.parent().unwrap()).unwrap();
    std::fs::create_dir_all(child_log.parent().unwrap()).unwrap();
    std::fs::write(
        &root_log,
        format!(
            "{}\n",
            json!({
                "type": "GENERIC",
                "status": "DONE",
                "content": format!("Created the following subagent:\n{}", json!({"conversationId": CHILD}))
            })
        ),
    )
    .unwrap();
    std::fs::write(
        &child_log,
        format!(
            "{}\n{}\n",
            json!({
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "content": "",
                "tool_calls": [{"name": "run_command", "args": {"CommandLine": "sleep 3"}}]
            }),
            json!({
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "content": "SILENT_END"
            })
        ),
    )
    .unwrap();

    world
        .state
        .agents
        .upsert_working(AgentKind::Claude, OTHER, None, Some("/work/project".into()));
    call(&world.state, world.start(ROOT)).await;
    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    world
        .state
        .agents
        .set_supervisor(AgentKind::Antigravity, ROOT, AgentKind::Claude, OTHER)
        .unwrap();
    let initial_turn_gen = world
        .state
        .agents
        .active_record(AgentKind::Antigravity, ROOT)
        .unwrap()
        .turn_gen;
    assert!(world
        .state
        .agents
        .approve_end(AgentKind::Antigravity, ROOT, super::super::now_secs(), None)
        .is_some());

    call(&world.state, world.start(CHILD)).await;
    call(&world.state, world.invocation(CHILD, 0, Ask::Nothing)).await;
    call(&world.state, world.stop(ROOT, false, Ask::Nothing)).await;

    // Host appends `Subagent <CHILD> has gone idle` to ROOT's transcript BEFORE CHILD's Stop
    // follow_up scans ROOT and BEFORE ROOT's PreInvocation(0) reaches the daemon.
    std::fs::OpenOptions::new()
        .append(true)
        .open(&root_log)
        .and_then(|mut f| {
            use std::io::Write;
            writeln!(
                f,
                "{}",
                json!({
                    "type": "SYSTEM_MESSAGE",
                    "status": "DONE",
                    "content": format!(
                        "<SYSTEM_MESSAGE>\n[Message] timestamp=t sender=system priority=P content=Subagent {CHILD} has gone idle. This was the subagent's most recent response: SILENT_END\n</SYSTEM_MESSAGE>"
                    )
                })
            )
        })
        .unwrap();

    call(&world.state, world.stop(CHILD, true, Ask::Nothing)).await;

    // Even though CHILD's follow_up scanned ROOT's transcript containing the idle notice, ROOT
    // is still paused awaiting PreInvocation(0) and MUST NOT settle prematurely.
    assert_eq!(
        world.sessions(),
        [
            world.session(ROOT, "working"),
            world.session(OTHER, "working"),
        ]
    );
    assert!(world.state.antigravity_trees.is_paused(ROOT));
    assert!(world
        .state
        .collab_supervision
        .notices(&(AgentKind::Claude, OTHER.into()))
        .is_empty());

    // Now ROOT's PreInvocation(0) arrives: same turn, approved_end preserved.
    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    let rec_after_wake = world
        .state
        .agents
        .active_record(AgentKind::Antigravity, ROOT)
        .unwrap();
    assert_eq!(rec_after_wake.turn_gen, initial_turn_gen);
    assert!(rec_after_wake.approved_end.is_some());

    // Genuine final Stop raises Gate::Card, notifies supervisor once, and accepts approved_end.
    assert_eq!(
        call(&world.state, world.stop(ROOT, true, Ask::StopGate)).await,
        [(InterjectAction::None, String::new())]
    );
    call(&world.state, world.stop(ROOT, true, Ask::Nothing)).await;
    assert_eq!(
        world
            .state
            .collab_supervision
            .notices(&(AgentKind::Claude, OTHER.into()))
            .len(),
        1
    );
    let rec_final = world
        .state
        .agents
        .active_record(AgentKind::Antigravity, ROOT)
        .unwrap();
    assert_eq!(rec_final.turn_gen, initial_turn_gen);
    assert!(rec_final
        .approved_end
        .as_ref()
        .is_some_and(|a| a.completed_at.is_some()));
}

#[tokio::test]
async fn fast_nested_grandchild_final_stop_gate_folds_and_skips_instead_of_raising_card() {
    const GRANDCHILD: &str = "33333333-3333-4333-8333-333333333333";
    let world = world();
    let root_log = transcript(world.home.path(), ROOT);
    let child_log = transcript(world.home.path(), CHILD);
    std::fs::create_dir_all(root_log.parent().unwrap()).unwrap();
    std::fs::create_dir_all(child_log.parent().unwrap()).unwrap();

    // ROOT is active and CHILD is already folded (so CHILD is not in the active registry).
    call(&world.state, world.start(ROOT)).await;
    world.state.antigravity_trees.link(ROOT, CHILD);
    assert_eq!(world.sessions(), [world.session(ROOT, "idle")]);

    // CHILD created GRANDCHILD in its transcript, but GRANDCHILD's final Stop gate arrives first.
    std::fs::write(
        &child_log,
        format!(
            "{}\n",
            json!({
                "type": "GENERIC",
                "status": "DONE",
                "content": format!("Created the following subagent:\n{}", json!({"conversationId": GRANDCHILD}))
            })
        ),
    )
    .unwrap();
    assert!(!world.state.antigravity_trees.is_child(GRANDCHILD));

    let gate = call(&world.state, world.stop(GRANDCHILD, true, Ask::StopGate)).await;
    assert_eq!(gate, [(InterjectAction::Skip, String::new())]);
    assert!(world.state.antigravity_trees.is_child(GRANDCHILD));
    assert_eq!(world.sessions(), [world.session(ROOT, "idle")]);
}

#[tokio::test]
async fn fast_root_settlement_retains_ordinary_queued_human_message_visible() {
    let world = world();
    let root_log = transcript(world.home.path(), ROOT);
    let child_log = transcript(world.home.path(), CHILD);
    std::fs::create_dir_all(root_log.parent().unwrap()).unwrap();
    std::fs::create_dir_all(child_log.parent().unwrap()).unwrap();
    world.state.antigravity_trees.link(ROOT, CHILD);

    call(&world.state, world.start(ROOT)).await;
    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    call(&world.state, world.invocation(CHILD, 0, Ask::Nothing)).await;

    // Child sent message as its final tool, root read it AND replied (`A_fast_root`).
    std::fs::write(
        &child_log,
        format!(
            "{}\n",
            json!({
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "content": "",
                "tool_calls": [{"name": "send_message", "args": {"Recipient": ROOT, "Message": "PING"}}]
            })
        ),
    )
    .unwrap();
    std::fs::write(
        &root_log,
        format!(
            "{}\n{}\n",
            json!({
                "type": "SYSTEM_MESSAGE",
                "status": "DONE",
                "content": format!("<SYSTEM_MESSAGE>\n[Message] timestamp=t sender={CHILD} priority=P content=PING\n</SYSTEM_MESSAGE>")
            }),
            json!({
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "content": "OK"
            })
        ),
    )
    .unwrap();

    // Ordinary human message fell back to LosslessHook right before nonfinal Stop.
    world
        .state
        .interject
        .append(ROOT, "check edge case", vec![], None);
    call(&world.state, world.stop(ROOT, false, Ask::Nothing)).await;
    call(&world.state, world.stop(CHILD, true, Ask::Nothing)).await;

    // Root settles cleanly to idle, and the unconsumed human message remains visible/editable
    // rather than being silently dropped.
    assert_eq!(world.sessions(), [world.session(ROOT, "idle")]);
    assert_eq!(world.state.interject.pending_count(ROOT), 1);
}

#[tokio::test]
async fn ordinary_child_send_message_transcript_before_pre_invocation_does_not_settle_early() {
    let world = world();
    world
        .state
        .config
        .lock()
        .unwrap()
        .agent_collaboration
        .enabled = Some(true);
    let root_log = transcript(world.home.path(), ROOT);
    let child_log = transcript(world.home.path(), CHILD);
    std::fs::create_dir_all(root_log.parent().unwrap()).unwrap();
    std::fs::create_dir_all(child_log.parent().unwrap()).unwrap();
    std::fs::write(
        &root_log,
        format!(
            "{}\n",
            json!({
                "type": "GENERIC",
                "status": "DONE",
                "content": format!("Created the following subagent:\n{}", json!({"conversationId": CHILD}))
            })
        ),
    )
    .unwrap();

    world
        .state
        .agents
        .upsert_working(AgentKind::Claude, OTHER, None, Some("/work/project".into()));
    call(&world.state, world.start(ROOT)).await;
    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    world
        .state
        .agents
        .set_supervisor(AgentKind::Antigravity, ROOT, AgentKind::Claude, OTHER)
        .unwrap();
    let initial_turn_gen = world
        .state
        .agents
        .active_record(AgentKind::Antigravity, ROOT)
        .unwrap()
        .turn_gen;
    assert!(world
        .state
        .agents
        .approve_end(AgentKind::Antigravity, ROOT, super::super::now_secs(), None)
        .is_some());

    call(&world.state, world.start(CHILD)).await;
    call(&world.state, world.invocation(CHILD, 0, Ask::Nothing)).await;
    // ROOT pauses BEFORE CHILD sends its final message.
    call(&world.state, world.stop(ROOT, false, Ask::Nothing)).await;

    // CHILD calls send_message(ROOT) as its final tool; host appends `sender=CHILD` to ROOT's
    // transcript BEFORE ROOT's wakeup PreInvocation(0) reaches the daemon (no PLANNER_RESPONSE yet).
    std::fs::write(
        &child_log,
        format!(
            "{}\n{}\n",
            json!({
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "content": "",
                "tool_calls": [{"name": "send_message", "args": {"Recipient": ROOT, "Message": "DONE_A"}}]
            }),
            json!({
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "content": "Done."
            })
        ),
    )
    .unwrap();
    std::fs::OpenOptions::new()
        .append(true)
        .open(&root_log)
        .and_then(|mut f| {
            use std::io::Write;
            writeln!(
                f,
                "{}",
                json!({
                    "type": "SYSTEM_MESSAGE",
                    "status": "DONE",
                    "content": format!("<SYSTEM_MESSAGE>\n[Message] timestamp=t sender={CHILD} priority=P content=DONE_A\n</SYSTEM_MESSAGE>")
                })
            )
        })
        .unwrap();

    // CHILD's final Stop scans both transcripts; ROOT has not yet received PreInvocation(0) so it
    // must stay working, paused, and approved with zero premature completion notices.
    call(&world.state, world.stop(CHILD, true, Ask::Nothing)).await;
    assert_eq!(
        world.sessions(),
        [
            world.session(ROOT, "working"),
            world.session(OTHER, "working"),
        ]
    );
    assert!(world.state.antigravity_trees.is_paused(ROOT));
    assert!(world
        .state
        .collab_supervision
        .notices(&(AgentKind::Claude, OTHER.into()))
        .is_empty());

    // ROOT's wakeup PreInvocation(0) arrives: same turn, approved_end preserved.
    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    let rec_after_wake = world
        .state
        .agents
        .active_record(AgentKind::Antigravity, ROOT)
        .unwrap();
    assert_eq!(rec_after_wake.turn_gen, initial_turn_gen);
    assert!(rec_after_wake.approved_end.is_some());

    // ROOT replies and emits its genuine final Stop -> single notice, approved_end accepted.
    assert_eq!(
        call(&world.state, world.stop(ROOT, true, Ask::StopGate)).await,
        [(InterjectAction::None, String::new())]
    );
    call(&world.state, world.stop(ROOT, true, Ask::Nothing)).await;
    assert_eq!(
        world
            .state
            .collab_supervision
            .notices(&(AgentKind::Claude, OTHER.into()))
            .len(),
        1
    );
    let rec_final = world
        .state
        .agents
        .active_record(AgentKind::Antigravity, ROOT)
        .unwrap();
    assert_eq!(rec_final.turn_gen, initial_turn_gen);
    assert!(rec_final
        .approved_end
        .as_ref()
        .is_some_and(|a| a.completed_at.is_some()));
}

#[tokio::test]
async fn historical_descendants_on_one_root_do_not_exhaust_gate_budget_for_another_root() {
    let world = world();
    let other_log = transcript(world.home.path(), OTHER);
    std::fs::create_dir_all(other_log.parent().unwrap()).unwrap();

    // ROOT has 65 historical finished folded descendants.
    call(&world.state, world.start(ROOT)).await;
    for i in 0..65u32 {
        let hist = format!("99999999-9999-4999-8999-{i:012}");
        world.state.antigravity_trees.link(ROOT, &hist);
        world
            .state
            .antigravity_trees
            .record(&hist, super::Seen::Final);
    }

    // Active OTHER root creates fast CHILD in its transcript, and CHILD's final Stop gate arrives
    // before OTHER's follow_up runs. Active roots must be scanned ahead of ROOT's 65 historical
    // descendants so CHILD is folded and skipped.
    call(&world.state, world.start(OTHER)).await;
    std::fs::write(
        &other_log,
        format!(
            "{}\n",
            json!({
                "type": "GENERIC",
                "status": "DONE",
                "content": format!("Created the following subagent:\n{}", json!({"conversationId": CHILD}))
            })
        ),
    )
    .unwrap();
    assert!(!world.state.antigravity_trees.is_child(CHILD));

    let gate = call(&world.state, world.stop(CHILD, true, Ask::StopGate)).await;
    assert_eq!(gate, [(InterjectAction::Skip, String::new())]);
    assert!(world.state.antigravity_trees.is_child(CHILD));
}

#[tokio::test]
async fn the_gate_skips_a_sub_agent_and_lets_a_conversation_without_any_ask() {
    let world = world();
    world.state.antigravity_trees.link(ROOT, CHILD);
    let skipped = call(&world.state, world.stop(CHILD, true, Ask::StopGate)).await;
    assert_eq!(skipped, [(InterjectAction::Skip, String::new())]);
    let asked = call(&world.state, world.stop(OTHER, true, Ask::StopGate)).await;
    assert_eq!(asked, [(InterjectAction::None, String::new())]);
    // The gate answers; it never applies what it was asked about.
    assert!(world.sessions().is_empty());
}

#[tokio::test]
async fn a_queued_message_is_handed_to_the_invocation_that_starts_the_turn() {
    let world = world();
    world
        .state
        .interject
        .submit(ROOT, "also check the logs", Vec::new());
    call(&world.state, world.start(ROOT)).await;
    let frames = call(&world.state, world.invocation(ROOT, 0, Ask::Interjection)).await;
    assert_eq!(
        frames,
        [(InterjectAction::Message, "also check the logs".to_string())]
    );
    // The invocation started the turn as well, and nothing is left to deliver.
    assert_eq!(world.sessions(), [world.session(ROOT, "working")]);
    assert_eq!(world.state.interject.pending_count(ROOT), 0);
    let again = call(&world.state, world.invocation(ROOT, 1, Ask::Interjection)).await;
    assert_eq!(again, [(InterjectAction::None, String::new())]);
}

#[tokio::test]
async fn an_open_legacy_composer_never_blocks_an_invocation() {
    let world = world();
    call(&world.state, world.start(ROOT)).await;
    let (mut reader, mut writer, mut composer) = connection();
    ipc::write_msg(
        &mut composer.writer,
        &ClientMsg::InterjectComposer {
            session_id: ROOT.into(),
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        control_loop(&mut reader, &mut writer, &world.state).await,
        Control::LegacyComposer
    ));
    let state = world.state.clone();
    state
        .active
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let task = tokio::spawn(async move {
        super::super::subs::handle_interject_composer(reader, writer, &state).await
    });
    ipc::write_msg(
        &mut composer.writer,
        &ClientMsg::InterjectQuery {
            session_id: ROOT.into(),
            editable: false,
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        composer.reader.read::<ServerMsg>().await.unwrap(),
        Some(ServerMsg::InterjectState { entries: 0, .. })
    ));
    let frames = call(&world.state, world.invocation(ROOT, 0, Ask::Interjection)).await;
    assert_eq!(frames, [(InterjectAction::None, String::new())]);
    assert_eq!(world.sessions(), [world.session(ROOT, "working")]);
    drop(composer);
    task.await.unwrap();
}

#[tokio::test]
async fn the_turn_a_woken_conversation_announces_answers_the_message_waiting_for_it() {
    use crate::agents::control::Operation;
    let world = world();
    // The conversation was seen once and is idle: a conversation of the App at rest.
    call(&world.state, world.start(ROOT)).await;
    let id = super::super::agent_control::operation_id("phone", "m1");
    let begin = |status: &str| Operation {
        wakes: true,
        transport: None,
        id: id.clone(),
        kind: AgentKind::Antigravity,
        session_id: ROOT.into(),
        phone_id: "phone".into(),
        generation: None,
        text: "please continue".into(),
        files: Vec::new(),
        expected_result_id: None,
        status: status.into(),
        reason: None,
        turn_id: None,
    };
    world.state.agent_controls.begin(begin("queued")).unwrap();
    // The sidecar delivered it; the daemon named the turn it expects.
    world
        .state
        .agent_controls
        .finish(&id, "dispatched", Some("named-by-the-daemon".into()))
        .unwrap();
    // The conversation wakes, and its first invocation is the announcement.
    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    let operation = world.state.agent_controls.existing(&id).unwrap().unwrap();
    assert_eq!(operation.status, "started");
    assert_eq!(operation.turn_id.as_deref(), Some("named-by-the-daemon"));
    let record = world
        .state
        .agents
        .snapshot()
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["sessionId"] == ROOT)
        .cloned()
        .unwrap();
    assert_eq!(record["state"], "working");
    assert_eq!(record["activeTurnId"], "named-by-the-daemon");
    // Nothing is waiting any more: a later turn is nobody's answer.
    assert!(world
        .state
        .agent_controls
        .awaiting_start(AgentKind::Antigravity, ROOT)
        .is_none());
}

#[tokio::test]
async fn a_sub_agents_first_invocation_does_not_answer_the_message_waiting_for_its_root() {
    use crate::agents::control::Operation;
    let world = world();
    let log = transcript(world.home.path(), ROOT);
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    std::fs::write(&log, PARENT_TRANSCRIPT).unwrap();
    call(&world.state, world.start(ROOT)).await;
    let id = super::super::agent_control::operation_id("phone", "m1");
    world
        .state
        .agent_controls
        .begin(Operation {
            wakes: true,
            transport: None,
            id: id.clone(),
            kind: AgentKind::Antigravity,
            session_id: ROOT.into(),
            phone_id: "phone".into(),
            generation: None,
            text: "please continue".into(),
            files: Vec::new(),
            expected_result_id: None,
            status: "queued".into(),
            reason: None,
            turn_id: None,
        })
        .unwrap();
    world
        .state
        .agent_controls
        .finish(&id, "dispatched", Some("named-by-the-daemon".into()))
        .unwrap();
    // The sub-agent the message may have made is a conversation of its own; its start is not
    // the root's turn.
    world.state.antigravity_trees.link(ROOT, CHILD);
    call(&world.state, world.invocation(CHILD, 0, Ask::Nothing)).await;
    let operation = world.state.agent_controls.existing(&id).unwrap().unwrap();
    assert_eq!(operation.status, "dispatched");
    // The root's own start still is.
    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    let operation = world.state.agent_controls.existing(&id).unwrap().unwrap();
    assert_eq!(operation.status, "started");
}

#[tokio::test]
async fn a_session_that_once_had_a_subagent_stays_working_while_waiting_for_a_background_task() {
    let world = world();
    let log = transcript(world.home.path(), ROOT);
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    world.state.antigravity_trees.link(ROOT, CHILD);
    call(&world.state, world.start(ROOT)).await;
    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    call(&world.state, world.start(CHILD)).await;
    call(&world.state, world.invocation(CHILD, 0, Ask::Nothing)).await;
    call(&world.state, world.stop(ROOT, false, Ask::Nothing)).await;
    call(&world.state, world.stop(CHILD, true, Ask::Nothing)).await;
    assert_eq!(world.sessions(), [world.session(ROOT, "idle")]);

    // Later turn: no sub-agent is running, only a background command (`run_command`).
    let task_id = format!("{ROOT}/task-1011");
    let bg_started = json!({
        "type": "GENERIC",
        "status": "RUNNING",
        "content": format!(
            "Created At: 2026-12-06T21:54:16+08:00\nTool is running as a background task with task id: {task_id}\nTask Description: xcodebuild test"
        ),
    });
    std::fs::write(&log, format!("{bg_started}\n")).unwrap();

    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    // Stop confirmation must skip, and the session must remain working while the task runs.
    let gate = call(&world.state, world.stop(ROOT, false, Ask::StopGate)).await;
    assert_eq!(gate, [(InterjectAction::Skip, String::new())]);
    call(&world.state, world.stop(ROOT, false, Ask::Nothing)).await;
    assert_eq!(world.sessions(), [world.session(ROOT, "working")]);

    // Once the background task finishes and the root reaches its final Stop, it goes idle.
    let bg_finished = json!({
        "type": "SYSTEM_MESSAGE",
        "status": "DONE",
        "content": format!(
            "<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-06T14:16:32Z sender={task_id} priority=MESSAGE_PRIORITY_HIGH content=Task id \"{task_id}\" finished with result:\n</SYSTEM_MESSAGE>"
        ),
    });
    std::fs::write(&log, format!("{bg_started}\n{bg_finished}\n")).unwrap();
    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    let gate = call(&world.state, world.stop(ROOT, true, Ask::StopGate)).await;
    assert_eq!(gate, [(InterjectAction::None, String::new())]);
    call(&world.state, world.stop(ROOT, true, Ask::Nothing)).await;
    assert_eq!(world.sessions(), [world.session(ROOT, "idle")]);
}

#[tokio::test]
async fn a_post_restart_rescan_does_not_treat_historical_subagents_as_running() {
    let world = world();
    let log = transcript(world.home.path(), ROOT);
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    // PARENT_TRANSCRIPT's sub-agent creation timestamp is well older than `STALE`.
    std::fs::write(&log, PARENT_TRANSCRIPT).unwrap();

    call(&world.state, world.invocation(ROOT, 0, Ask::Nothing)).await;
    assert_eq!(world.sessions(), [world.session(ROOT, "working")]);
    // Pausing for a background task (even before its line is scanned) must keep the root working
    // and skip the Stop confirmation gate.
    let gate = call(&world.state, world.stop(ROOT, false, Ask::StopGate)).await;
    assert_eq!(gate, [(InterjectAction::Skip, String::new())]);
    call(&world.state, world.stop(ROOT, false, Ask::Nothing)).await;
    assert_eq!(world.sessions(), [world.session(ROOT, "working")]);
    // A real final Stop still asks and transitions to idle immediately.
    let gate = call(&world.state, world.stop(ROOT, true, Ask::StopGate)).await;
    assert_eq!(gate, [(InterjectAction::None, String::new())]);
    call(&world.state, world.stop(ROOT, true, Ask::Nothing)).await;
    assert_eq!(world.sessions(), [world.session(ROOT, "idle")]);
}
