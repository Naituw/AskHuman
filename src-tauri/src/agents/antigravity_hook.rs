//! Antigravity lifecycle reporter.
//!
//! The managed AskHuman plugin registers three Antigravity hooks (spec
//! `antigravity-deep-integration` §6.2): `SessionStart` and `PreInvocation` run
//! `AskHuman __agent-hook antigravity <event>`, and `Stop` runs the shared
//! `AskHuman __stop-hook antigravity track`. Both entry points end up in [`report_for`], which is a
//! pure mapping from the hook payload to one normalized lifecycle event (spec §8):
//!
//! | hook | lifecycle event |
//! | --- | --- |
//! | `SessionStart` | `session-start` |
//! | `PreInvocation`, `invocationNum == 0` | `turn-start` |
//! | `PreInvocation`, `invocationNum > 0` | `activity` |
//! | `Stop`, `fullyIdle == true` | `turn-end` |
//! | `Stop`, `fullyIdle == false` | `activity`, carrying the end it would be (`deferred_end`) |
//!
//! Every conversation, including a sub-agent's, is reported on its own: this module does not decide
//! whether a conversation is a root or a child. The daemon does, from the parent's transcript, and
//! folds a sub-agent's reports into its root (spec D17).
//!
//! Two of the hooks can also answer the host. `PreInvocation` asks the daemon for a message the
//! user queued while the agent was working and injects it as a user message. `Stop` (when the
//! confirmation switch is on, see `agents::stop`) first asks whether a card may be raised now.
//!
//! The hook contract is silent: exit code 0 and an empty stdout, whatever happens. A failure to
//! reach the daemon is dropped, because tracking must never slow down or break the agent.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{detect, AgentKind, LifecycleEvent};
use crate::ipc::ClientMsg;

/// The Antigravity hooks AskHuman registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookEvent {
    SessionStart,
    PreInvocation,
    Stop,
}

impl HookEvent {
    /// The argument written into the plugin's `hooks.json` command line.
    pub fn as_str(self) -> &'static str {
        match self {
            HookEvent::SessionStart => "session-start",
            HookEvent::PreInvocation => "pre-invocation",
            HookEvent::Stop => "stop",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "session-start" => Some(HookEvent::SessionStart),
            "pre-invocation" => Some(HookEvent::PreInvocation),
            "stop" => Some(HookEvent::Stop),
            _ => None,
        }
    }
}

/// Which Antigravity product a conversation belongs to, from the directory of its transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// The desktop App (`~/.gemini/antigravity/…`).
    App,
    /// The `agy` command line (`~/.gemini/antigravity-cli/…`).
    Cli,
    /// An ACP server (`<gemini_root>/antigravity-acp/…`), as an external host runs it.
    Acp,
    /// The IDE and its extension (`~/.gemini/antigravity-ide/…`); not supported.
    Ide,
    Unknown,
}

pub fn surface(transcript_path: Option<&str>) -> Surface {
    let Some(path) = transcript_path else {
        return Surface::Unknown;
    };
    let components: Vec<&str> = path.split(['/', '\\']).filter(|c| !c.is_empty()).collect();
    // Prefer the component directly before `brain`, because an outer provider path (such as
    // `<host data>/providers/antigravity/<hash>/antigravity-acp/brain/...`) can also contain
    // `"antigravity"` as a parent folder name.
    if let Some(brain_idx) = components
        .iter()
        .rposition(|component| *component == "brain")
    {
        if brain_idx > 0 {
            match components[brain_idx - 1] {
                "antigravity-acp" => return Surface::Acp,
                "antigravity-cli" => return Surface::Cli,
                "antigravity-ide" => return Surface::Ide,
                "antigravity" => return Surface::App,
                _ => {}
            }
        }
    }
    let mut found = Surface::Unknown;
    for component in components {
        match component {
            "antigravity-ide" => return Surface::Ide,
            "antigravity-acp" => return Surface::Acp,
            "antigravity-cli" => return Surface::Cli,
            "antigravity" => found = Surface::App,
            _ => {}
        }
    }
    found
}

/// What one hook invocation tells the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub event: LifecycleEvent,
    pub session_id: String,
    pub cwd: Option<String>,
    pub transcript_path: Option<String>,
    /// Only on `turn-start`: pairs the turn with a task AskHuman launched (spec §12.8).
    pub prompt_sha256: Option<String>,
    pub failed: bool,
    /// A `Stop` that leaves work running: it ends nothing yet, but says how the turn will end.
    pub waiting: bool,
}

fn text<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// The project of a conversation: the first workspace root, else the hook's `cwd`. The hook
/// process itself runs in the plugin directory, so its own working directory means nothing.
pub(super) fn project(input: &Value) -> Option<String> {
    input
        .get("workspacePaths")
        .and_then(Value::as_array)
        .and_then(|paths| paths.iter().find_map(Value::as_str))
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .or_else(|| text(input, "cwd"))
        .map(str::to_string)
}

/// Whether the payload's `Stop` ends the whole conversation tree's current work. A `Stop` with
/// `fullyIdle == false` leaves background work or a sub-agent running, and the agent wakes itself
/// again when that finishes (spec §4.1).
pub fn stop_is_final(input: &Value) -> bool {
    input.get("fullyIdle").and_then(Value::as_bool) == Some(true)
}

/// A `Stop` where the model itself chose to say nothing more. The only Stop worth confirming with
/// the human: a limit, an error or a user cancel is not the agent's choice to end. Whether the
/// whole conversation is idle by now is a separate question ([`stop_is_final`]): non-final stops
/// (`fullyIdle == false`) skip confirmation immediately without holding.
pub fn stop_is_natural(input: &Value) -> bool {
    text(input, "terminationReason") == Some("NO_TOOL_CALL")
}

/// A `Stop` that ended in an error; the only turn outcome that raises a failure card.
pub fn stop_failed(input: &Value) -> bool {
    stop_is_final(input) && text(input, "terminationReason") == Some("ERROR")
}

/// Maps one hook payload to the event to report; `None` when it must not be reported at all
/// (no conversation id, or a surface AskHuman does not support).
pub fn report_for(event: HookEvent, input: &Value) -> Option<Report> {
    let session_id = text(input, "conversationId")?.to_string();
    let transcript_path = text(input, "transcriptPath").map(str::to_string);
    if surface(transcript_path.as_deref()) == Surface::Ide {
        return None;
    }
    let lifecycle = match event {
        HookEvent::SessionStart => LifecycleEvent::SessionStart,
        HookEvent::PreInvocation => {
            if input.get("invocationNum").and_then(Value::as_u64) == Some(0) {
                LifecycleEvent::TurnStart
            } else {
                LifecycleEvent::Activity
            }
        }
        HookEvent::Stop => {
            if stop_is_final(input) {
                LifecycleEvent::TurnEnd
            } else {
                LifecycleEvent::Activity
            }
        }
    };
    // `lastUserInput` is the latest message the user typed. A turn the agent started by itself
    // (a finished background task) repeats the previous one, which can only ever pair with a
    // launch that is already consumed.
    let prompt_sha256 = (lifecycle == LifecycleEvent::TurnStart)
        .then(|| text(input, "lastUserInput"))
        .flatten()
        .map(|prompt| format!("{:x}", Sha256::digest(prompt.as_bytes())));
    Some(Report {
        event: lifecycle,
        session_id,
        cwd: project(input),
        transcript_path,
        prompt_sha256,
        failed: lifecycle == LifecycleEvent::TurnEnd && stop_failed(input),
        waiting: event == HookEvent::Stop && !stop_is_final(input),
    })
}

/// What a hook asks the daemon besides reporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ask {
    Nothing,
    /// A message the user queued for this conversation (`PreInvocation`).
    Interjection,
    /// Whether the confirmation card may be raised now (`Stop`).
    StopGate,
}

fn transcript_error(report: &Report) -> Option<String> {
    let path = report
        .transcript_path
        .as_deref()
        .and_then(|raw| {
            super::session_paths::validate_path(
                AgentKind::Antigravity,
                &report.session_id,
                raw,
                None,
            )
        })
        .or_else(|| super::title::transcript_path(AgentKind::Antigravity, &report.session_id))?;
    for line in super::activity::read_tail(&path, 64 * 1024).iter().rev() {
        let Ok(step) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match step["type"].as_str() {
            // Never borrow an error from an earlier turn or planner response.
            Some("USER_INPUT" | "PLANNER_RESPONSE") => return None,
            Some("ERROR_MESSAGE") => {
                if let Some(summary) = super::result::bounded_summary(
                    text(&step, "error").or_else(|| text(&step, "content")),
                ) {
                    return Some(summary);
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether the latest recorded step in an Antigravity transcript is a fresh `USER_INPUT`.
///
/// Returns `true` conservatively when an existing non-empty transcript cannot be parsed at the
/// tail (for example an oversized single line), so a real user interruption is never mistaken for
/// a same-turn background-task wakeup.
pub(crate) fn last_step_is_user_input(session_id: &str, transcript_path: Option<&str>) -> bool {
    let Some(path) = transcript_path
        .and_then(|raw| {
            super::session_paths::validate_path(AgentKind::Antigravity, session_id, raw, None)
        })
        .or_else(|| super::title::transcript_path(AgentKind::Antigravity, session_id))
    else {
        return false;
    };
    let Ok(meta) = std::fs::metadata(&path) else {
        return false;
    };
    if meta.len() == 0 {
        return false;
    }
    let lines = super::activity::read_tail(&path, 256 * 1024);
    for line in lines.iter().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        return match serde_json::from_str::<Value>(trimmed) {
            Ok(step) => step["type"].as_str() == Some("USER_INPUT"),
            Err(_) => true,
        };
    }
    true
}

/// The wire message for a report.
fn message(
    report: Report,
    input: &Value,
    ask: Ask,
    silent: bool,
    env: &std::collections::HashMap<String, String>,
) -> ClientMsg {
    let (parent_session_id, sub_label) = super::silent::lineage(silent, env);
    let mut observation =
        super::result::observation(AgentKind::Antigravity, report.event, Some(input));
    if report.waiting {
        // The end the turn will have once the sub-agent or background task is done.
        observation.deferred_end = super::result::observation(
            AgentKind::Antigravity,
            LifecycleEvent::TurnEnd,
            Some(input),
        )
        .result;
    }
    if let Some(result) = observation
        .result
        .as_mut()
        .or(observation.deferred_end.as_mut())
    {
        if result.outcome == super::result::TurnOutcome::Failed && result.summary.is_none() {
            result.summary = transcript_error(&report);
        }
    }
    ClientMsg::AgentEvent {
        agent: AgentKind::Antigravity.as_str().to_string(),
        event: report.event.as_str().to_string(),
        session_id: report.session_id,
        pid: None,
        // The daemon walks up from here: an `agy` session finds its own process, the App's shared
        // `language_server` never matches an agent and leaves the session without a pid.
        hint_pid: detect::parent_pid(std::process::id()),
        cwd: report.cwd,
        transcript_path: report.transcript_path,
        launch_id: std::env::var(crate::integrations::agent_launch::LAUNCH_ID_ENV).ok(),
        prompt_sha256: report.prompt_sha256,
        ts: 0,
        tool: None,
        interject_poll: ask == Ask::Interjection,
        failed: report.failed,
        observation: Some(Box::new(observation)),
        stop_drain: false,
        stop_gate: ask == Ask::StopGate,
        title: None,
        clear_title: false,
        session_candidate: None,
        mcp_codex_result: false,
        silent,
        parent_session_id,
        sub_label,
    }
}

/// The message a hook invocation sends, for tests of the daemon that answers it.
#[cfg(test)]
pub(crate) fn wire(event: HookEvent, input: &Value, ask: Ask) -> ClientMsg {
    let report = report_for(event, input).expect("a payload that is reported");
    message(report, input, ask, false, &Default::default())
}

/// Reports one hook payload to the daemon. Best effort; returns whether a message was sent.
pub fn report(event: HookEvent, input: &Value) -> bool {
    let Some(report) = report_for(event, input) else {
        return false;
    };
    let env = detect::env_snapshot();
    super::session_info::capture_hook(AgentKind::Antigravity, input, &env);
    let kind = AgentKind::Antigravity;
    let silent = if event == HookEvent::SessionStart {
        super::silent::sync_session_start(kind, &report.session_id, false)
    } else {
        super::silent::classify_hook(kind, &report.session_id)
    }
    .is_some();
    crate::client::report_agent_event(message(report, input, Ask::Nothing, silent, &env));
    true
}

/// What the daemon says about raising the confirmation card for a `Stop`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// Ask the human now. `held` when the daemon first made the hook wait for a sub-agent to
    /// finish: the whole conversation is idle by now, whatever the payload said.
    Card { held: bool },
    /// Do not ask: a sub-agent's own end, or a pause for work that is still running. The hook
    /// reports the `Stop` as it would without the switch.
    Skip,
}

/// Asks the daemon whether the `Stop` may raise a card. Non-final stops (`fullyIdle == false`)
/// always skip immediately without contacting the daemon so the synchronous `Stop` hook never
/// blocks terminal typing, LS RPC steers, or supervised inbox wakes. Without a daemon answer, a
/// final `Stop` asks as usual.
pub fn gate(input: &Value) -> Gate {
    let Some(report) = report_for(HookEvent::Stop, input) else {
        return Gate::Skip;
    };
    if report.waiting {
        return Gate::Skip;
    }
    let env = detect::env_snapshot();
    super::session_info::capture_hook(AgentKind::Antigravity, input, &env);
    gate_from(
        crate::client::report_stop_gate(message(report, input, Ask::StopGate, false, &env)),
        input,
    )
}

fn gate_from(answer: crate::client::StopGate, input: &Value) -> Gate {
    match answer {
        crate::client::StopGate::Card { held } => Gate::Card { held },
        crate::client::StopGate::Skip => Gate::Skip,
        crate::client::StopGate::Unanswered if stop_is_final(input) => Gate::Card { held: false },
        crate::client::StopGate::Unanswered => Gate::Skip,
    }
}

/// The payload of a `Stop` after the daemon held it until the whole conversation went idle.
pub fn mark_idle(input: &mut Value) {
    if let Some(fields) = input.as_object_mut() {
        fields.insert("fullyIdle".into(), Value::Bool(true));
    }
}

/// What the host does with an invocation it is about to start: one injected user message that
/// carries what the human sent while the agent was working.
pub fn injection_output(entries: &[crate::models::Interjection]) -> Value {
    json!({
        "injectSteps": [{
            "userMessage": crate::prompts::interject_injection(entries),
        }]
    })
}

/// Reports an invocation about to start and returns what the host should do with it. The daemon
/// answers with the messages queued for this conversation, or nothing; any failure to ask means
/// nothing, so the agent is never held up.
pub fn pre_invocation(input: &Value) -> Option<Value> {
    let report = report_for(HookEvent::PreInvocation, input)?;
    let env = detect::env_snapshot();
    super::session_info::capture_hook(AgentKind::Antigravity, input, &env);
    if super::silent::classify_hook(AgentKind::Antigravity, &report.session_id).is_some() {
        crate::client::report_agent_event(message(report, input, Ask::Nothing, true, &env));
        return None;
    }
    match crate::client::report_agent_event_with_poll(message(
        report,
        input,
        Ask::Interjection,
        false,
        &env,
    )) {
        crate::client::InterjectPollOutcome::Message(entries) => Some(injection_output(&entries)),
        crate::client::InterjectPollOutcome::Allow => None,
    }
}

/// `AskHuman __agent-hook antigravity <event>`; `args` starts at the event name.
pub fn run(args: &[String]) {
    let Some(event) = args.first().and_then(|value| HookEvent::parse(value)) else {
        return;
    };
    let Some(input) = super::report::read_stdin_json() else {
        return;
    };
    if let Some(session_id) = text(&input, "conversationId") {
        if let Some(reason) =
            super::external_host::classify_and_record_hook(AgentKind::Antigravity, session_id)
        {
            if event == HookEvent::SessionStart {
                super::external_host::log_suppressed(
                    "lifecycle_hook",
                    Some(AgentKind::Antigravity.as_str()),
                    Some(session_id),
                    None,
                    reason,
                );
            }
            return;
        }
    }
    if event == HookEvent::PreInvocation {
        if let Some(output) = pre_invocation(&input) {
            println!("{output}");
        }
    } else {
        report(event, &input);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Real payloads recorded from the App and `agy` on 2026-11-16, sanitized (see each file's
    /// first line for its source).
    const APP_SINGLE_TURN: &str = include_str!("antigravity_hook/fixtures/app-single-turn.jsonl");
    const APP_SUBAGENT: &str = include_str!("antigravity_hook/fixtures/app-subagent-session.jsonl");
    const AGY_SINGLE_TURN: &str = include_str!("antigravity_hook/fixtures/agy-single-turn.jsonl");

    struct Recorded {
        at_ms: u64,
        env_conversation_id: String,
        payload: Value,
    }

    fn recorded(fixture: &str) -> Vec<Recorded> {
        fixture
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|value| value.get("fixture").is_none())
            .map(|value| Recorded {
                at_ms: value["atMs"].as_u64().unwrap(),
                env_conversation_id: value["envConversationId"].as_str().unwrap().to_string(),
                payload: value["payload"].clone(),
            })
            .collect()
    }

    fn hook_event(payload: &Value) -> HookEvent {
        match payload["hookEventName"].as_str().unwrap() {
            "SessionStart" => HookEvent::SessionStart,
            "PreInvocation" => HookEvent::PreInvocation,
            "Stop" => HookEvent::Stop,
            other => panic!("unexpected hook {other}"),
        }
    }

    fn events(fixture: &str) -> Vec<(String, LifecycleEvent)> {
        recorded(fixture)
            .iter()
            .map(|entry| {
                let report = report_for(hook_event(&entry.payload), &entry.payload).unwrap();
                (report.session_id, report.event)
            })
            .collect()
    }

    #[test]
    fn a_turn_with_a_long_tool_call_is_one_working_stretch() {
        // SessionStart, PreInvocation 0, PreInvocation 1 (92 s later), Stop(fullyIdle).
        let sequence: Vec<_> = events(APP_SINGLE_TURN)
            .into_iter()
            .map(|(_, event)| event)
            .collect();
        assert_eq!(
            sequence,
            [
                LifecycleEvent::SessionStart,
                LifecycleEvent::TurnStart,
                LifecycleEvent::Activity,
                LifecycleEvent::TurnEnd,
            ]
        );
    }

    #[test]
    fn the_cli_reports_the_same_events_as_the_app() {
        let sequence: Vec<_> = events(AGY_SINGLE_TURN)
            .into_iter()
            .map(|(_, event)| event)
            .collect();
        assert_eq!(
            sequence,
            [
                LifecycleEvent::SessionStart,
                LifecycleEvent::TurnStart,
                LifecycleEvent::Activity,
                LifecycleEvent::Activity,
                LifecycleEvent::TurnEnd,
            ]
        );
        for entry in recorded(AGY_SINGLE_TURN) {
            assert_eq!(
                surface(entry.payload["transcriptPath"].as_str()),
                Surface::Cli
            );
        }
        for entry in recorded(APP_SINGLE_TURN) {
            assert_eq!(
                surface(entry.payload["transcriptPath"].as_str()),
                Surface::App
            );
        }
    }

    #[test]
    fn host_antigravity_acp_path_is_classified_as_acp_and_reported() {
        let path = "/Users/u/host-data/providers/antigravity/ac0a3dfd/antigravity-acp/brain/4e200329-9002-48ef-9a74-faf0704f25d4/.system_generated/logs/transcript_full.jsonl";
        assert_eq!(surface(Some(path)), Surface::Acp);
        let payload = json!({
            "conversationId": "4e200329-9002-48ef-9a74-faf0704f25d4",
            "transcriptPath": path,
            "cwd": "/tmp/repo",
            "hookEventName": "SessionStart",
        });
        let report = report_for(HookEvent::SessionStart, &payload).unwrap();
        assert_eq!(report.event, LifecycleEvent::SessionStart);
        assert_eq!(report.transcript_path.as_deref(), Some(path));
        assert_eq!(
            surface(Some(
                "/Users/u/.gemini/antigravity-ide/brain/1/logs/transcript_full.jsonl"
            )),
            Surface::Ide
        );
    }

    #[test]
    fn each_conversation_of_a_subagent_session_is_reported_on_its_own() {
        const ROOT: &str = "11111111-1111-4111-8111-111111111111";
        const CHILD: &str = "22222222-2222-4222-8222-222222222222";
        let all = events(APP_SUBAGENT);
        let of = |id: &str| -> Vec<LifecycleEvent> {
            all.iter()
                .filter(|(session, _)| session == id)
                .map(|(_, event)| *event)
                .collect()
        };
        // A `Stop(fullyIdle=false)` never ends a turn: the root only refreshes its activity, even
        // though no later root `Stop` ever reports `fullyIdle=true` (spec §8 L4).
        assert!(!of(ROOT).contains(&LifecycleEvent::TurnEnd));
        // The woken root starts a new execution (`invocationNum` 0 again).
        assert_eq!(
            of(ROOT)
                .iter()
                .filter(|event| **event == LifecycleEvent::TurnStart)
                .count(),
            2
        );
        // The child ends its own turn with its own `Stop(fullyIdle=true)`.
        assert_eq!(of(CHILD).last(), Some(&LifecycleEvent::TurnEnd));
        assert_eq!(of(CHILD).first(), Some(&LifecycleEvent::SessionStart));
    }

    #[test]
    fn the_environment_conversation_matches_the_payload_in_every_recording() {
        for fixture in [APP_SINGLE_TURN, APP_SUBAGENT, AGY_SINGLE_TURN] {
            for entry in recorded(fixture) {
                assert_eq!(
                    entry.env_conversation_id,
                    entry.payload["conversationId"].as_str().unwrap()
                );
            }
        }
    }

    #[test]
    fn the_project_is_the_workspace_not_the_plugin_directory() {
        let entry = &recorded(APP_SINGLE_TURN)[1];
        let report = report_for(HookEvent::PreInvocation, &entry.payload).unwrap();
        assert_eq!(report.cwd.as_deref(), Some("/Users/tester/project"));
        assert_eq!(
            report.transcript_path.as_deref(),
            entry.payload["transcriptPath"].as_str()
        );
        // The first workspace root wins over `cwd`, and `cwd` is the fallback.
        let multi = json!({
            "conversationId": "c", "invocationNum": 0, "cwd": "/b",
            "workspacePaths": ["/a", "/b"],
        });
        assert_eq!(
            report_for(HookEvent::PreInvocation, &multi)
                .unwrap()
                .cwd
                .as_deref(),
            Some("/a")
        );
        let bare = json!({"conversationId": "c", "invocationNum": 0, "cwd": "/b"});
        assert_eq!(
            report_for(HookEvent::PreInvocation, &bare)
                .unwrap()
                .cwd
                .as_deref(),
            Some("/b")
        );
    }

    #[test]
    fn only_the_first_invocation_starts_a_turn_and_only_it_carries_the_prompt() {
        let events = recorded(APP_SINGLE_TURN);
        let first = report_for(HookEvent::PreInvocation, &events[1].payload).unwrap();
        let later = report_for(HookEvent::PreInvocation, &events[2].payload).unwrap();
        assert_eq!(first.event, LifecycleEvent::TurnStart);
        assert_eq!(later.event, LifecycleEvent::Activity);
        let expected = format!(
            "{:x}",
            Sha256::digest(
                events[1].payload["lastUserInput"]
                    .as_str()
                    .unwrap()
                    .as_bytes()
            )
        );
        assert_eq!(first.prompt_sha256.as_deref(), Some(expected.as_str()));
        assert_eq!(later.prompt_sha256, None);
        // A missing invocation number cannot claim a new turn.
        let unnumbered = json!({"conversationId": "c", "lastUserInput": "hi"});
        let report = report_for(HookEvent::PreInvocation, &unnumbered).unwrap();
        assert_eq!(report.event, LifecycleEvent::Activity);
        // A conversation nobody typed into (a sub-agent) has no prompt to pair.
        let child = json!({"conversationId": "c", "invocationNum": 0, "lastUserInput": ""});
        let report = report_for(HookEvent::PreInvocation, &child).unwrap();
        assert_eq!(
            (report.event, report.prompt_sha256),
            (LifecycleEvent::TurnStart, None)
        );
    }

    #[test]
    fn a_stop_is_final_only_when_the_whole_conversation_is_idle() {
        let base = |idle: Value, reason: &str| json!({"conversationId": "c", "fullyIdle": idle, "terminationReason": reason});
        let ended = report_for(HookEvent::Stop, &base(json!(true), "NO_TOOL_CALL")).unwrap();
        assert_eq!(
            (ended.event, ended.failed),
            (LifecycleEvent::TurnEnd, false)
        );
        assert!(!ended.waiting);
        let waiting = report_for(HookEvent::Stop, &base(json!(false), "NO_TOOL_CALL")).unwrap();
        assert_eq!(waiting.event, LifecycleEvent::Activity);
        assert!(waiting.waiting, "a Stop that left work running says so");
        // An unreadable flag is not idle: the 30-minute backstop settles it instead.
        let unknown = report_for(HookEvent::Stop, &json!({"conversationId": "c"})).unwrap();
        assert_eq!(unknown.event, LifecycleEvent::Activity);
    }

    fn transcript_file(root: &std::path::Path, sid: &str, transcript: &str) -> std::path::PathBuf {
        let path = root
            .join("antigravity/brain")
            .join(sid)
            .join(".system_generated/logs/transcript_full.jsonl");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, transcript).unwrap();
        path
    }

    #[test]
    fn wrong_conversation_and_missing_hints_fall_back_to_the_registered_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let sid = uuid::Uuid::new_v4().to_string();
        let other = uuid::Uuid::new_v4().to_string();
        let own = transcript_file(
            dir.path(),
            &sid,
            r#"{"type":"ERROR_MESSAGE","error":"current"}"#,
        );
        let wrong = transcript_file(
            dir.path(),
            &other,
            r#"{"type":"ERROR_MESSAGE","error":"unrelated"}"#,
        );
        super::super::session_paths::register(
            AgentKind::Antigravity,
            &sid,
            &own.to_string_lossy(),
            None,
        )
        .unwrap();
        for hint in [wrong, dir.path().join("missing.jsonl")] {
            let input = json!({"conversationId":sid,"terminationReason":"ERROR","fullyIdle":true,"transcriptPath":hint});
            let report = report_for(HookEvent::Stop, &input).unwrap();
            assert_eq!(transcript_error(&report).as_deref(), Some("current"));
        }
    }

    fn error_summary(transcript: &str, error: &str, idle: bool) -> Option<String> {
        let dir = tempfile::tempdir().unwrap();
        let sid = uuid::Uuid::new_v4().to_string();
        let path = transcript_file(dir.path(), &sid, transcript);
        let input = json!({"conversationId":sid, "terminationReason":"ERROR",
            "fullyIdle":idle, "error":error, "transcriptPath":path});
        let ClientMsg::AgentEvent {
            observation: Some(obs),
            ..
        } = wire(HookEvent::Stop, &input, Ask::Nothing)
        else {
            panic!("missing observation")
        };
        let result = if idle { obs.result } else { obs.deferred_end }.unwrap();
        assert_eq!(result.outcome, super::super::result::TurnOutcome::Failed);
        result.summary
    }

    #[test]
    fn final_and_deferred_errors_use_the_trailing_transcript_error() {
        let transcript = r#"{"type":"USER_INPUT"}
{"type":"ERROR_MESSAGE","error":"API error: request failed"}
{"type":"SYSTEM_MESSAGE"}

"#;
        for idle in [true, false] {
            assert_eq!(
                error_summary(transcript, "", idle).as_deref(),
                Some("API error: request failed")
            );
            assert_eq!(
                error_summary(transcript, "hook error", idle).as_deref(),
                Some("hook error")
            );
        }
    }

    #[test]
    fn transcript_errors_cannot_cross_a_turn_or_response_boundary() {
        for boundary in ["PLANNER_RESPONSE", "USER_INPUT"] {
            let transcript = format!(
                "{}\n{}\n",
                json!({"type":"ERROR_MESSAGE","error":"old"}),
                json!({"type":boundary})
            );
            assert_eq!(error_summary(&transcript, "", true), None);
        }
    }

    #[test]
    fn transcript_error_content_is_sanitized_and_bounded() {
        let content = format!("a\x01{}", "x".repeat(400));
        let step = json!({"type":"ERROR_MESSAGE","error":" ", "content":content});
        assert_eq!(
            error_summary(&step.to_string(), "", true).unwrap(),
            format!("a{}", "x".repeat(319))
        );
    }

    #[test]
    fn an_error_stop_is_a_failed_turn_only_when_final() {
        // Synthetic: no real run produced `ERROR`; the value comes from the host's documentation.
        let input = |idle: bool| json!({"conversationId": "c", "fullyIdle": idle, "terminationReason": "ERROR", "error": "boom"});
        let failed = report_for(HookEvent::Stop, &input(true)).unwrap();
        assert_eq!(
            (failed.event, failed.failed),
            (LifecycleEvent::TurnEnd, true)
        );
        let not_final = report_for(HookEvent::Stop, &input(false)).unwrap();
        assert_eq!(
            (not_final.event, not_final.failed),
            (LifecycleEvent::Activity, false)
        );
    }

    #[test]
    fn nothing_is_reported_without_a_conversation_or_for_the_ide() {
        for event in [
            HookEvent::SessionStart,
            HookEvent::PreInvocation,
            HookEvent::Stop,
        ] {
            assert!(report_for(event, &json!({})).is_none());
            assert!(report_for(event, &json!({"conversationId": "  "})).is_none());
        }
        let ide = json!({
            "conversationId": "c",
            "transcriptPath": "/Users/tester/.gemini/antigravity-ide/brain/c/.system_generated/logs/transcript_full.jsonl",
        });
        assert!(report_for(HookEvent::SessionStart, &ide).is_none());
    }

    #[test]
    fn hook_names_round_trip_and_unknown_names_are_ignored() {
        for event in [
            HookEvent::SessionStart,
            HookEvent::PreInvocation,
            HookEvent::Stop,
        ] {
            assert_eq!(HookEvent::parse(event.as_str()), Some(event));
        }
        assert_eq!(HookEvent::parse("PreInvocation"), None);
        assert_eq!(HookEvent::parse(""), None);
    }

    #[test]
    fn the_surface_comes_from_the_brain_directory() {
        let path = |dir: &str| format!("/Users/tester/.gemini/{dir}/brain/c/x.jsonl");
        assert_eq!(surface(Some(&path("antigravity"))), Surface::App);
        assert_eq!(surface(Some(&path("antigravity-cli"))), Surface::Cli);
        assert_eq!(surface(Some(&path("antigravity-ide"))), Surface::Ide);
        assert_eq!(surface(Some(&path("elsewhere"))), Surface::Unknown);
        assert_eq!(surface(None), Surface::Unknown);
    }

    /// Feeds a recording through the mapping and the registry exactly as the daemon would, with
    /// the pid left out (the App's hook parent is the shared language server).
    fn replay_into(registry: &super::super::registry::AgentRegistry, fixture: &str, take: usize) {
        for entry in recorded(fixture).iter().take(take) {
            let report = report_for(hook_event(&entry.payload), &entry.payload).unwrap();
            let observation = super::super::result::observation(
                AgentKind::Antigravity,
                report.event,
                Some(&entry.payload),
            );
            registry.apply_observed(
                AgentKind::Antigravity,
                report.event,
                &report.session_id,
                None,
                report.cwd,
                0,
                Some(&observation),
            );
        }
    }

    fn state_of(registry: &super::super::registry::AgentRegistry, session: &str) -> Option<String> {
        registry
            .snapshot()
            .as_array()
            .unwrap()
            .iter()
            .find(|record| record["sessionId"] == session)
            .map(|record| record["state"].as_str().unwrap().to_string())
    }

    #[test]
    fn a_recorded_turn_is_working_until_its_final_stop_and_then_idle() {
        const SESSION: &str = "33333333-3333-4333-8333-333333333333";
        let registry = super::super::registry::AgentRegistry::new();
        // The 92 s wait inside the tool call sits between the second and third event.
        replay_into(&registry, APP_SINGLE_TURN, 3);
        assert_eq!(state_of(&registry, SESSION).as_deref(), Some("working"));
        replay_into(&registry, APP_SINGLE_TURN, 4);
        assert_eq!(state_of(&registry, SESSION).as_deref(), Some("idle"));
        let result = registry
            .last_turn_result(AgentKind::Antigravity, SESSION)
            .unwrap();
        assert_eq!(result.outcome, super::super::result::TurnOutcome::Completed);
    }

    #[test]
    fn a_session_is_registered_by_its_first_hook_without_a_pid() {
        let registry = super::super::registry::AgentRegistry::new();
        replay_into(&registry, AGY_SINGLE_TURN, 1);
        let snapshot = registry.snapshot();
        let record = &snapshot.as_array().unwrap()[0];
        assert_eq!(record["kind"], "antigravity");
        assert_eq!(record["cwd"], "/Users/tester/project");
        // Nobody resolved a pid here; the real resolution is the daemon's walk from `hint_pid`.
        assert!(record["pid"].is_null());
    }

    #[test]
    fn the_registry_alone_would_leave_the_root_of_a_subagent_session_working() {
        // Spec §8 L4 / D17. Every conversation is reported on its own, and the registry takes the
        // reports as they come: the child finishes, while the root's last `Stop` said
        // `fullyIdle=false` and no later root `Stop` exists, so the root would stay working until
        // the 30-minute backstop. What ends it is the daemon's tree, which folds the child into
        // the root and settles the root's turn (`daemon::runtime::antigravity_tree`).
        const ROOT: &str = "11111111-1111-4111-8111-111111111111";
        const CHILD: &str = "22222222-2222-4222-8222-222222222222";
        let registry = super::super::registry::AgentRegistry::new();
        replay_into(&registry, APP_SUBAGENT, usize::MAX);
        assert_eq!(state_of(&registry, CHILD).as_deref(), Some("idle"));
        assert_eq!(state_of(&registry, ROOT).as_deref(), Some("working"));
    }

    #[test]
    fn silent_invocation_reports_a_turn_without_polling() {
        let input = json!({"conversationId":"child","invocationNum":0,"lastUserInput":"work"});
        let report = report_for(HookEvent::PreInvocation, &input).unwrap();
        let env = std::collections::HashMap::from([
            (
                super::super::silent::PARENT_SESSION_ID_ENV.into(),
                "parent".into(),
            ),
            (super::super::silent::SUB_LABEL_ENV.into(), "review".into()),
        ]);
        let ClientMsg::AgentEvent {
            event,
            silent,
            parent_session_id,
            sub_label,
            interject_poll,
            stop_gate,
            ..
        } = message(report, &input, Ask::Nothing, true, &env)
        else {
            panic!()
        };
        assert_eq!(event, LifecycleEvent::TurnStart.as_str());
        assert!(silent && !interject_poll && !stop_gate);
        assert_eq!(parent_session_id.as_deref(), Some("parent"));
        assert_eq!(sub_label.as_deref(), Some("review"));
    }

    /// The hook's message with only the parts the daemon branches on.
    fn sent(event: HookEvent, input: &Value, ask: Ask) -> (String, bool, bool, Option<bool>) {
        let report = report_for(event, input).unwrap();
        match message(report, input, ask, false, &Default::default()) {
            ClientMsg::AgentEvent {
                event,
                interject_poll,
                stop_gate,
                observation,
                ..
            } => (
                event,
                interject_poll,
                stop_gate,
                observation.map(|observation| observation.deferred_end.is_some()),
            ),
            other => panic!("unexpected message {other:?}"),
        }
    }

    #[test]
    fn a_report_asks_only_what_its_hook_may_ask() {
        let pre = json!({"conversationId": "c", "invocationNum": 1});
        let stop =
            json!({"conversationId": "c", "fullyIdle": true, "terminationReason": "NO_TOOL_CALL"});
        let (_, poll, gate, _) = sent(HookEvent::PreInvocation, &pre, Ask::Interjection);
        assert_eq!((poll, gate), (true, false));
        let (_, poll, gate, _) = sent(HookEvent::Stop, &stop, Ask::StopGate);
        assert_eq!((poll, gate), (false, true));
        let (_, poll, gate, _) = sent(HookEvent::Stop, &stop, Ask::Nothing);
        assert_eq!((poll, gate), (false, false));
        let (_, poll, gate, _) = sent(HookEvent::SessionStart, &pre, Ask::Nothing);
        assert_eq!((poll, gate), (false, false));
    }

    #[test]
    fn only_a_stop_that_leaves_work_running_carries_the_end_it_will_have() {
        let stop = |idle: bool| json!({"conversationId": "c", "fullyIdle": idle, "terminationReason": "NO_TOOL_CALL"});
        let (event, _, _, deferred) = sent(HookEvent::Stop, &stop(false), Ask::StopGate);
        assert_eq!((event.as_str(), deferred), ("activity", Some(true)));
        let (event, _, _, deferred) = sent(HookEvent::Stop, &stop(true), Ask::StopGate);
        assert_eq!((event.as_str(), deferred), ("turn-end", Some(false)));
        let pre = json!({"conversationId": "c", "invocationNum": 0});
        let (_, _, _, deferred) = sent(HookEvent::PreInvocation, &pre, Ask::Interjection);
        assert_eq!(deferred, Some(false));
    }

    #[test]
    fn a_stop_held_until_the_conversation_is_idle_is_reported_as_final() {
        let mut stop =
            json!({"conversationId": "c", "fullyIdle": false, "terminationReason": "NO_TOOL_CALL"});
        assert!(!stop_is_final(&stop));
        mark_idle(&mut stop);
        assert!(stop_is_final(&stop));
        let report = report_for(HookEvent::Stop, &stop).unwrap();
        assert_eq!(
            (report.event, report.waiting),
            (LifecycleEvent::TurnEnd, false)
        );
        // A payload that is not an object is left alone.
        let mut odd = json!("not an object");
        mark_idle(&mut odd);
        assert_eq!(odd, json!("not an object"));
    }

    #[test]
    fn without_an_answer_only_a_stop_that_ended_everything_asks() {
        use crate::client::StopGate;
        let stop = |idle: bool| json!({"conversationId": "c", "fullyIdle": idle});
        assert_eq!(
            gate_from(StopGate::Unanswered, &stop(true)),
            Gate::Card { held: false }
        );
        assert_eq!(gate_from(StopGate::Unanswered, &stop(false)), Gate::Skip);
        // An answer is taken as it is, whatever the payload says.
        assert_eq!(
            gate_from(StopGate::Card { held: true }, &stop(false)),
            Gate::Card { held: true }
        );
        assert_eq!(gate_from(StopGate::Skip, &stop(true)), Gate::Skip);
        // Non-final stops skip locally without waiting on a daemon roundtrip.
        assert_eq!(gate(&stop(false)), Gate::Skip);
    }

    #[test]
    fn a_queued_message_is_injected_as_one_user_step_that_blocks_nothing() {
        let entries = [crate::models::Interjection {
            message: "use the staging database".into(),
            ..Default::default()
        }];
        let output = injection_output(&entries);
        let steps = output["injectSteps"].as_array().unwrap();
        assert_eq!(steps.len(), 1);
        let message = steps[0]["userMessage"].as_str().unwrap();
        assert!(message.contains("use the staging database"));
        // The host did not deny anything; the text must not say so.
        assert_eq!(message, crate::prompts::interject_injection(&entries));
        assert_eq!(output.as_object().unwrap().len(), 1);
    }

    #[test]
    fn recorded_gaps_match_the_timeline_the_fixtures_claim() {
        // The sub-agent fixture is ordered by time and the child outlives the root's last Stop.
        let events = recorded(APP_SUBAGENT);
        assert!(events.windows(2).all(|pair| pair[0].at_ms <= pair[1].at_ms));
        let last = events.last().unwrap();
        assert_eq!(last.payload["fullyIdle"], json!(true));
        assert_eq!(
            last.payload["conversationId"],
            json!("22222222-2222-4222-8222-222222222222")
        );
    }
}
