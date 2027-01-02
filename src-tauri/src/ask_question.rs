//! Hidden adapter for the built-in question tools of Claude Code (`AskUserQuestion`, spec
//! `docs/specs/claude-ask-user-question.md`) and DeepSeek Harness (`ask_user_question`).
//!
//! The agent's own multiple-choice questions are handed to AskHuman so they can be answered from
//! the popup or any IM. Claude gets the answers through the officially supported `allow` +
//! `updatedInput` path of a `PreToolUse` hook; the DeepSeek Harness plugin passes the questions of
//! its `user-questions/request` waterfall and reads back `{answers}` or `{declined}`.
//! Every failure that leaves the human without a way to answer writes nothing, so the agent falls
//! back to its native picker; only an explicit cancel is reported to the model, which is told to
//! ask again.

use std::io::Read;
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::agents::AgentKind;
use crate::i18n::Lang;
use crate::models::{MessagePrompt, OptionItem, OutputFormat, Question};

/// The agents that have a question tool to take over.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Host {
    Claude,
    Dsh,
}

impl Host {
    fn parse(agent: Option<&str>) -> Option<Self> {
        match agent? {
            "claude" => Some(Self::Claude),
            "dsh" => Some(Self::Dsh),
            _ => None,
        }
    }

    fn kind(self) -> AgentKind {
        match self {
            Self::Claude => AgentKind::Claude,
            Self::Dsh => AgentKind::Dsh,
        }
    }

    /// The name of the tool the questions come from.
    fn tool_name(self) -> &'static str {
        match self {
            Self::Claude => "AskUserQuestion",
            Self::Dsh => "ask_user_question",
        }
    }
}

/// Same ceilings as the permission adapter: hooks are short-lived and must not be a memory sink.
const MAX_STDIN_BYTES: u64 = 1024 * 1024;
const MAX_QUESTIONS: usize = 8;
const MAX_OPTIONS: usize = 24;
/// The human may be away; the hook waits as long as an ordinary ask does.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);

/// One question as the agent sent it, kept alongside the text we rendered.
struct Prepared {
    /// Original question text — the key Claude expects in `answers`.
    original: String,
    /// Stable id the question carries; DeepSeek Harness keys its answers with it.
    id: Option<String>,
    single: bool,
    /// Rendered option text → original label. Options carry a description that is worth showing,
    /// but only the bare label may travel back to Claude.
    labels: Vec<(String, String)>,
}

/// Entry point for `AskHuman __ask-question-hook <agent>`. Prints at most one JSON object.
pub fn run(agent: Option<&str>) {
    if let Some(output) = run_inner(agent) {
        println!("{output}");
    }
}

fn run_inner(agent: Option<&str>) -> Option<String> {
    let host = Host::parse(agent)?;
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(MAX_STDIN_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_STDIN_BYTES {
        return None;
    }
    let input: Value = serde_json::from_slice(&bytes).ok()?;
    let object = input.as_object()?;
    if object.get("hook_event_name").and_then(Value::as_str) != Some("PreToolUse")
        || object.get("tool_name").and_then(Value::as_str) != Some(host.tool_name())
    {
        return None;
    }
    if !crate::integrations::agent_ask_question::enabled(host.kind()) {
        return None;
    }
    // Claude nests the questions in the tool input and needs the whole input back; the plugin of
    // DeepSeek Harness hands the questions over directly.
    let tool_input = match host {
        Host::Claude => object.get("tool_input")?,
        Host::Dsh => &input,
    };
    let raw_questions = tool_input.get("questions").and_then(Value::as_array)?;
    let lang = Lang::current();
    let (questions, prepared) = build_questions(raw_questions, lang)?;
    // DeepSeek Harness matches an answer to its question by id, so a question without one cannot
    // be answered from here.
    if host == Host::Dsh && prepared.iter().any(|question| question.id.is_none()) {
        return None;
    }

    let cwd = object
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_default();
    let session_id = object
        .get("session_id")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string);
    if let Some(reason) = crate::agents::external_host::classify_and_record_hook(
        host.kind(),
        session_id.as_deref().unwrap_or(""),
    ) {
        crate::agents::external_host::log_suppressed(
            "ask_question_hook",
            Some(host.kind().as_str()),
            session_id.as_deref(),
            Some(host.tool_name()),
            reason,
        );
        return None;
    }
    if let Some(reason) =
        crate::agents::silent::classify_hook(host.kind(), session_id.as_deref().unwrap_or(""))
    {
        crate::agents::silent::log_suppressed(
            "ask_question_hook",
            Some(host.kind().as_str()),
            session_id.as_deref(),
            Some(host.tool_name()),
            reason,
        );
        return None;
    }
    // When agent collaboration is off, no session can have a supervisor, so honour a local mute
    // check without touching the daemon (`docs/specs/special-replies.md` D6). When collaboration
    // is enabled, defer mute/pause handling to the daemon AFTER it checks active supervision so
    // computer-wide Pause (`mute_all`) never sidelines a supervised child's native question.
    if !crate::config::AppConfig::load_without_secrets()
        .agent_collaboration
        .enabled()
        && session_id
            .as_deref()
            .is_some_and(crate::daemon::away::session_muted)
    {
        return None;
    }
    let task = crate::ipc::TaskRequest {
        caller_cwd: Some(cwd.clone()),
        native_request_id: None,
        message: MessagePrompt::default(),
        questions,
        is_markdown: true,
        source: crate::models::source_name_for_agent(Some(host.kind())),
        lang: lang.code().to_string(),
        project: cwd,
        select_only: false,
        // `multiSelect` is per question while our cards are single/multi as a whole (spec D5).
        single: false,
        output_format: OutputFormat::Json,
        record_history: true,
        stop_confirmation: false,
        stop_interject: false,
        agent_kind: Some(host.kind().as_str().to_string()),
        agent_session_id: session_id,
        agent_session_candidate: None,
        mcp_instance_id: None,
        agent_pid: None,
        caller_pid: std::process::id(),
        from_mcp: false,
        perf_id: String::new(),
        // Honour the perf harness switch like every other ask path, so automated runs can
        // exercise the cancel branch without a human clicking.
        perf_autodismiss: crate::perf::autodismiss(),
        whats_next: false,
        whats_next_handoff: None,
        rex_block: None,
        rex_server: None,
        r#async: false,
        note_id: None,
        ask_user_question: true,
        escalate: false,
        escalation_reason: None,
    };

    let stdout = crate::client::run_ask_capture(task, ANSWER_TIMEOUT)?;
    let reply: Value = serde_json::from_str(stdout.trim()).ok()?;
    let outcome = outcome(&reply, &prepared, lang);
    render_for_host(host, outcome, &prepared, tool_input)
}

fn render_for_host(
    host: Host,
    outcome: Outcome,
    prepared: &[Prepared],
    tool_input: &Value,
) -> Option<String> {
    if matches!(outcome, Outcome::Passthrough) {
        return None;
    }
    Some(match host {
        Host::Claude => render_claude(outcome, prepared, tool_input),
        Host::Dsh => render_dsh(outcome, prepared),
    })
}

/// Map the agent's questions onto an AskHuman multi-question card (spec D4/D5).
fn build_questions(raw: &[Value], lang: Lang) -> Option<(Vec<Question>, Vec<Prepared>)> {
    if raw.is_empty() || raw.len() > MAX_QUESTIONS {
        return None;
    }
    let mut questions = Vec::new();
    let mut prepared = Vec::new();
    for item in raw {
        let text = item
            .get("question")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())?;
        let header = item
            .get("header")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        let single = !item
            .get("multiSelect")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut labels: Vec<(String, String)> = Vec::new();
        let options: Vec<OptionItem> = item
            .get("options")
            .and_then(Value::as_array)
            .map(|options| {
                options
                    .iter()
                    .filter_map(|option| {
                        let label = option
                            .get("label")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|label| !label.is_empty())?;
                        let description = option
                            .get("description")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .unwrap_or_default();
                        let rendered = if description.is_empty() {
                            label.to_string()
                        } else {
                            format!("{label} · {description}")
                        };
                        labels.push((rendered.clone(), label.to_string()));
                        Some(OptionItem::new(rendered, false))
                    })
                    .take(MAX_OPTIONS)
                    .collect()
            })
            .unwrap_or_default();
        labels.truncate(options.len());
        let mut message = if header.is_empty() {
            text.to_string()
        } else {
            format!("{header} · {text}")
        };
        // Only whole-card multi-select exists, so single-select questions say so in their text.
        if single && options.len() > 1 {
            message.push(' ');
            message.push_str(crate::i18n::tr(lang, "askQuestion.pickOne"));
        }
        questions.push(Question::new(message, options));
        prepared.push(Prepared {
            original: text.to_string(),
            id: item
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_string),
            single,
            labels,
        });
    }
    Some((questions, prepared))
}

/// What the human's reply means for the agent, whatever the wire format of its host.
enum Outcome {
    /// Muted unsupervised session: write nothing so the host keeps its native picker.
    Passthrough,
    /// Nothing usable came back (cancel, empty submit, notes only, a directive): the model is told
    /// why and never sees a picker.
    Refuse(String),
    /// At least one question was answered.
    Answered(Vec<Answer>),
}

/// One answered question.
struct Answer {
    /// Position of the question in the card.
    index: usize,
    /// Bare option labels that were picked; a single-select question keeps one.
    labels: Vec<String>,
    /// What the human typed.
    text: Option<String>,
    /// Attached files, handed over as paths the agent can read.
    files: Vec<String>,
    /// The `[user_annotations]` block that travels with this answer.
    notes: Option<String>,
}

/// Turn the JSON reply into the decision (spec D6–D10). Pure so the mapping is unit-testable.
fn outcome(reply: &Value, prepared: &[Prepared], lang: Lang) -> Outcome {
    let action = reply.get("action").and_then(Value::as_str);
    let channel = reply.get("channel").and_then(Value::as_str);
    if action == Some("passthrough") || (action == Some("auto_reply") && channel == Some("mute")) {
        return Outcome::Passthrough;
    }
    let status = reply
        .get("status")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty());
    // Away mode answered instead of the user: no picker, and the status tells the model what to do.
    if action == Some("auto_reply") {
        return Outcome::Refuse(
            status
                .unwrap_or_else(|| crate::i18n::tr(lang, "status.cancel"))
                .to_string(),
        );
    }
    let cancelled = action == Some("cancel");
    let mut answers = if cancelled {
        Vec::new()
    } else {
        answers_from(reply, prepared)
    };
    // The user's notes on the question text (spec message-annotations N10); a cancellation
    // never carries them.
    let notes = if cancelled {
        String::new()
    } else {
        notes_block(reply)
    };
    // The answer came with a one-shot directive ("away", "stop using AskHuman"): the host only
    // reads answers through its normal path, so the answers travel in the refusal together with
    // the guidance, and the model is told not to ask again. The notes follow the answers, before
    // the guidance.
    if let (Some(status), true, true) = (
        status,
        reply.get("directive").is_some(),
        !answers.is_empty() || !notes.is_empty(),
    ) {
        let mut reason = if answers.is_empty() {
            crate::i18n::tr(lang, "askQuestion.notesOnly").to_string()
        } else {
            let answered: Vec<String> = answers
                .iter()
                .map(|answer| {
                    format!(
                        "- {}: {}",
                        prepared[answer.index].original,
                        claude_value(answer)
                    )
                })
                .collect();
            format!(
                "{}\n{}",
                crate::i18n::tr(lang, "askQuestion.answered"),
                answered.join("\n")
            )
        };
        if !notes.is_empty() {
            reason.push_str("\n\n");
            reason.push_str(&notes);
        }
        return Outcome::Refuse(format!("{reason}\n\n{status}"));
    }
    if answers.is_empty() && !notes.is_empty() {
        // Notes alone: the model reads them in the refusal and asks again (N10).
        return Outcome::Refuse(format!(
            "{}\n\n{notes}",
            crate::i18n::tr(lang, "askQuestion.notesOnly")
        ));
    }
    if !notes.is_empty() {
        // The notes ride with the last answered question (the only one, since notes are offered
        // on a lone question), after the answer itself.
        if let Some(last) = answers.last_mut() {
            last.notes = Some(notes);
        }
    }
    if answers.is_empty() {
        // Explicit cancel, or a submit with nothing in it: ask the model to ask again (spec D9).
        return Outcome::Refuse(crate::i18n::tr(lang, "status.cancel").to_string());
    }
    Outcome::Answered(answers)
}

/// The answer text Claude expects: labels and typed text joined, then file paths, then the notes.
fn claude_value(answer: &Answer) -> String {
    let mut parts = answer.labels.clone();
    if let Some(text) = &answer.text {
        parts.push(text.clone());
    }
    let mut value = parts.join(", ");
    // Attachments cannot ride in `answers`; hand Claude the paths so it can read them (D7).
    for file in &answer.files {
        if !value.is_empty() {
            value.push('\n');
        }
        value.push_str(file);
    }
    if let Some(notes) = &answer.notes {
        value.push_str("\n\n");
        value.push_str(notes);
    }
    value
}

/// Claude's hook decision: `allow` with the answers added to the tool input, or a `deny` whose
/// reason Claude reads.
fn render_claude(outcome: Outcome, prepared: &[Prepared], tool_input: &Value) -> String {
    let answers = match outcome {
        Outcome::Passthrough => unreachable!("passthrough returns None before host rendering"),
        Outcome::Refuse(reason) => return deny(&reason),
        Outcome::Answered(answers) => answers,
    };
    // `{question text: answer text}`; a question left unanswered gets no key (spec D8).
    let mut map = Map::new();
    for answer in &answers {
        map.insert(
            prepared[answer.index].original.clone(),
            Value::String(claude_value(answer)),
        );
    }
    // `updatedInput` replaces the whole input object, so the original questions ride along.
    let mut updated = tool_input.clone();
    if let Some(object) = updated.as_object_mut() {
        object.insert("answers".into(), Value::Object(map));
    }
    json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "allow",
            "updatedInput": updated,
        }
    })
    .to_string()
}

/// The reply the DeepSeek Harness plugin turns into the result of its question request: one item
/// per question (an unanswered one has no labels and no text, which the tool reads as "skipped"),
/// or a refusal the model reads as the tool's error.
fn render_dsh(outcome: Outcome, prepared: &[Prepared]) -> String {
    let answers = match outcome {
        Outcome::Passthrough => unreachable!("passthrough returns None before host rendering"),
        Outcome::Refuse(reason) => return json!({ "declined": reason }).to_string(),
        Outcome::Answered(answers) => answers,
    };
    let items: Vec<Value> = prepared
        .iter()
        .enumerate()
        .map(|(index, question)| {
            let id = question.id.clone().unwrap_or_default();
            let Some(answer) = answers.iter().find(|answer| answer.index == index) else {
                return json!({ "id": id, "selected": [] });
            };
            let mut item = json!({ "id": id, "selected": answer.labels });
            let mut custom = answer
                .text
                .iter()
                .chain(&answer.files)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n");
            if let Some(notes) = &answer.notes {
                if !custom.is_empty() {
                    custom.push_str("\n\n");
                }
                custom.push_str(notes);
            }
            if !custom.is_empty() {
                item["custom"] = Value::String(custom);
            }
            item
        })
        .collect();
    json!({ "answers": items }).to_string()
}

/// Claude's decision for a reply; the pure mapping the unit tests exercise.
#[cfg(test)]
fn decide(reply: &Value, prepared: &[Prepared], tool_input: &Value, lang: Lang) -> String {
    render_claude(outcome(reply, prepared, lang), prepared, tool_input)
}

/// The `[user_annotations]` block of the JSON reply's `user_annotations` array, empty when the
/// user wrote no notes.
fn notes_block(reply: &Value) -> String {
    let notes: Vec<crate::annotations::UserAnnotation> = reply
        .get("user_annotations")
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default();
    crate::annotations::render_block(&notes)
}

/// A `deny` whose reason Claude reads.
fn deny(reason: &str) -> String {
    json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": reason,
        }
    })
    .to_string()
}

/// The answered questions of a reply, in card order; a question left unanswered is simply absent
/// (spec D8), and a later answer to the same question replaces an earlier one.
fn answers_from(reply: &Value, prepared: &[Prepared]) -> Vec<Answer> {
    let mut by_index: std::collections::BTreeMap<usize, Answer> = Default::default();
    for answer in reply
        .get("answers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let index = answer
            .get("question_index")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let Some(question) = prepared.get(index) else {
            continue;
        };
        // Selected text comes back as rendered ("label · description"); the agent only knows labels.
        let mut labels: Vec<String> = answer
            .get("selected_options")
            .and_then(Value::as_array)
            .map(|options| {
                options
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|selected| {
                        question
                            .labels
                            .iter()
                            .find(|(rendered, _)| rendered == selected)
                            .map(|(_, label)| label.clone())
                            .unwrap_or_else(|| selected.to_string())
                    })
                    .collect()
            })
            .unwrap_or_default();
        // A single-select question can only carry one label back (spec D5).
        if question.single {
            labels.truncate(1);
        }
        let text = answer
            .get("user_input")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string);
        let files: Vec<String> = answer
            .get("files")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        if labels.is_empty() && text.is_none() && files.is_empty() {
            continue;
        }
        by_index.insert(
            index,
            Answer {
                index,
                labels,
                text,
                files,
                notes: None,
            },
        );
    }
    by_index.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool_input() -> Value {
        json!({
            "questions": [
                { "question": "Which framework?", "header": "Framework",
                  "options": [
                      { "label": "React", "description": "Widest ecosystem" },
                      { "label": "Vue" }
                  ], "multiSelect": false },
                { "question": "Which extras?", "header": "",
                  "options": [{ "label": "Router" }, { "label": "Store" }], "multiSelect": true }
            ]
        })
    }

    fn prepared() -> Vec<Prepared> {
        build_questions(tool_input()["questions"].as_array().unwrap(), Lang::En)
            .unwrap()
            .1
    }

    fn answer(index: u64, options: &[&str], input: Option<&str>, files: &[&str]) -> Value {
        let mut value = json!({ "question_index": index });
        let object = value.as_object_mut().unwrap();
        if !options.is_empty() {
            object.insert("selected_options".into(), json!(options));
        }
        if let Some(input) = input {
            object.insert("user_input".into(), json!(input));
        }
        if !files.is_empty() {
            object.insert("files".into(), json!(files));
        }
        value
    }

    fn decided(reply: Value) -> Value {
        serde_json::from_str(&decide(&reply, &prepared(), &tool_input(), Lang::En)).unwrap()
    }

    #[test]
    fn questions_carry_header_prefix_and_single_select_note() {
        let (questions, prepared) =
            build_questions(tool_input()["questions"].as_array().unwrap(), Lang::En).unwrap();
        assert!(questions[0]
            .message
            .starts_with("Framework · Which framework?"));
        assert!(questions[0].message.len() > "Framework · Which framework?".len());
        // No header → no separator; multi-select → no note.
        assert_eq!(questions[1].message, "Which extras?");
        assert_eq!(questions[0].predefined_options.len(), 2);
        // Descriptions are worth reading, so they ride along in the option text.
        assert_eq!(
            questions[0].predefined_options[0].text,
            "React · Widest ecosystem"
        );
        assert_eq!(questions[0].predefined_options[1].text, "Vue");
        assert!(prepared[0].single);
        assert!(!prepared[1].single);
    }

    #[test]
    fn only_the_bare_label_travels_back_to_claude() {
        let value = decided(json!({
            "answers": [answer(0, &["React · Widest ecosystem"], None, &[])]
        }));
        assert_eq!(
            value["hookSpecificOutput"]["updatedInput"]["answers"]["Which framework?"],
            "React"
        );
    }

    #[test]
    fn a_question_without_text_rejects_the_whole_takeover() {
        let raw = json!([{ "question": "  ", "options": [] }]);
        assert!(build_questions(raw.as_array().unwrap(), Lang::En).is_none());
        assert!(build_questions(&[], Lang::En).is_none());
    }

    #[test]
    fn answers_are_keyed_by_the_original_question_text() {
        let value = decided(json!({
            "answers": [
                answer(0, &["React"], None, &[]),
                answer(1, &["Router", "Store"], None, &[]),
            ]
        }));
        let decision = &value["hookSpecificOutput"];
        assert_eq!(decision["permissionDecision"], "allow");
        let updated = &decision["updatedInput"];
        // The original questions must ride along: updatedInput replaces the whole input.
        assert_eq!(updated["questions"], tool_input()["questions"]);
        assert_eq!(updated["answers"]["Which framework?"], "React");
        assert_eq!(updated["answers"]["Which extras?"], "Router, Store");
    }

    #[test]
    fn single_select_keeps_only_the_first_label() {
        let value = decided(json!({ "answers": [answer(0, &["React", "Vue"], None, &[])] }));
        assert_eq!(
            value["hookSpecificOutput"]["updatedInput"]["answers"]["Which framework?"],
            "React"
        );
    }

    #[test]
    fn free_text_and_options_are_joined() {
        let only_text = decided(json!({ "answers": [answer(0, &[], Some("Svelte"), &[])] }));
        assert_eq!(
            only_text["hookSpecificOutput"]["updatedInput"]["answers"]["Which framework?"],
            "Svelte"
        );

        let both = decided(json!({ "answers": [answer(0, &["React"], Some("with RSC"), &[])] }));
        assert_eq!(
            both["hookSpecificOutput"]["updatedInput"]["answers"]["Which framework?"],
            "React, with RSC"
        );
    }

    #[test]
    fn attachments_are_appended_as_paths() {
        let value = decided(json!({
            "answers": [answer(0, &["React"], None, &["/tmp/a.png", "/tmp/b.pdf"])]
        }));
        assert_eq!(
            value["hookSpecificOutput"]["updatedInput"]["answers"]["Which framework?"],
            "React\n/tmp/a.png\n/tmp/b.pdf"
        );
    }

    #[test]
    fn unanswered_questions_are_simply_absent() {
        let value = decided(json!({ "answers": [answer(1, &["Router"], None, &[])] }));
        let answers = &value["hookSpecificOutput"]["updatedInput"]["answers"];
        assert_eq!(answers["Which extras?"], "Router");
        assert!(answers.get("Which framework?").is_none());
    }

    #[test]
    fn cancel_and_empty_submit_both_ask_claude_to_ask_again() {
        for reply in [
            json!({ "action": "cancel", "status": "The user canceled." }),
            json!({ "answers": [] }),
            json!({ "answers": [answer(0, &[], Some("   "), &[])] }),
        ] {
            let decision = decided(reply)["hookSpecificOutput"].clone();
            assert_eq!(decision["permissionDecision"], "deny");
            assert!(decision["permissionDecisionReason"]
                .as_str()
                .unwrap()
                .contains("ask again"));
            assert!(decision.get("updatedInput").is_none());
        }
    }

    fn one_note() -> Value {
        json!([{ "quote": "Which framework?", "note": "Why only these two?" }])
    }

    const ONE_NOTE_BLOCK: &str = "[user_annotations]\n> Which framework?\nWhy only these two?";

    #[test]
    fn notes_ride_in_the_answer_text_after_the_answer() {
        let value = decided(json!({
            "answers": [answer(0, &["React"], Some("with RSC"), &["/tmp/a.png"])],
            "user_annotations": one_note(),
        }));
        let decision = &value["hookSpecificOutput"];
        assert_eq!(decision["permissionDecision"], "allow");
        assert_eq!(
            decision["updatedInput"]["answers"]["Which framework?"],
            format!("React, with RSC\n/tmp/a.png\n\n{ONE_NOTE_BLOCK}")
        );
    }

    #[test]
    fn notes_alone_are_handed_to_claude_in_a_deny_reason() {
        let value = decided(json!({ "action": "answer", "user_annotations": one_note() }));
        let decision = &value["hookSpecificOutput"];
        assert_eq!(decision["permissionDecision"], "deny");
        assert!(decision.get("updatedInput").is_none());
        let reason = decision["permissionDecisionReason"].as_str().unwrap();
        assert!(reason.contains("left notes on your question"));
        assert!(reason.ends_with(ONE_NOTE_BLOCK));
        // An empty answer next to the notes is the same thing.
        let value = decided(json!({
            "answers": [answer(0, &[], Some("  "), &[])],
            "user_annotations": one_note(),
        }));
        assert_eq!(value["hookSpecificOutput"]["permissionDecision"], "deny");
        assert!(value["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap()
            .ends_with(ONE_NOTE_BLOCK));
    }

    #[test]
    fn a_cancellation_never_carries_notes() {
        let value = decided(json!({
            "action": "cancel",
            "status": "The user canceled.",
            "user_annotations": one_note(),
        }));
        let reason = value["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap();
        assert!(reason.contains("ask again"));
        assert!(!reason.contains("[user_annotations]"));
    }

    #[test]
    fn with_a_directive_the_notes_follow_the_answers_and_precede_the_status() {
        let reply = json!({
            "action": "answer",
            "answers": [answer(0, &["React"], None, &[])],
            "user_annotations": one_note(),
            "status": "Stop asking.",
            "directive": "mute",
        });
        let value = decided(reply);
        let reason = value["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap();
        assert_eq!(value["hookSpecificOutput"]["permissionDecision"], "deny");
        let answers = reason.find("- Which framework?: React").unwrap();
        let notes = reason.find("[user_annotations]").unwrap();
        let status = reason.find("Stop asking.").unwrap();
        assert!(answers < notes && notes < status, "{reason}");
        // Notes alone with a directive: the notes-only line, the block, then the status.
        let value = decided(json!({
            "action": "answer",
            "user_annotations": one_note(),
            "status": "Stop asking.",
            "directive": "mute",
        }));
        let reason = value["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap();
        assert!(reason.contains("left notes on your question"));
        assert!(reason.ends_with(&format!("{ONE_NOTE_BLOCK}\n\nStop asking.")));
    }

    // MARK: DeepSeek Harness

    fn dsh_questions() -> Value {
        json!([
            { "id": "q1", "question": "Which one?",
              "options": [{ "label": "A" }, { "label": "B", "description": "second" }] },
            { "id": "q2", "question": "Which extras?", "multiSelect": true,
              "options": [{ "label": "X" }, { "label": "Y" }] }
        ])
    }

    fn dsh_prepared() -> Vec<Prepared> {
        build_questions(dsh_questions().as_array().unwrap(), Lang::En)
            .unwrap()
            .1
    }

    fn dsh_rendered(reply: Value) -> Value {
        let prepared = dsh_prepared();
        serde_json::from_str(&render_dsh(outcome(&reply, &prepared, Lang::En), &prepared)).unwrap()
    }

    #[test]
    fn hosts_are_claude_and_dsh_only() {
        assert_eq!(Host::parse(Some("claude")), Some(Host::Claude));
        assert_eq!(Host::parse(Some("dsh")), Some(Host::Dsh));
        assert_eq!(Host::parse(Some("codex")), None);
        assert_eq!(Host::parse(None), None);
        assert_eq!(Host::Dsh.tool_name(), "ask_user_question");
        assert_eq!(Host::Dsh.kind(), AgentKind::Dsh);
    }

    #[test]
    fn dsh_questions_keep_their_ids() {
        let dsh = dsh_prepared();
        assert_eq!(dsh[0].id.as_deref(), Some("q1"));
        assert_eq!(dsh[1].id.as_deref(), Some("q2"));
        // Claude's questions have no id; `run_inner` refuses such a request for DeepSeek Harness.
        assert!(prepared().iter().all(|question| question.id.is_none()));
    }

    #[test]
    fn dsh_answers_carry_one_item_per_question_keyed_by_id() {
        let value = dsh_rendered(json!({
            "answers": [
                answer(0, &["B · second"], None, &[]),
                answer(1, &["X", "Y"], Some("and more"), &["/tmp/a.png"]),
            ]
        }));
        let items = value["answers"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["id"], "q1");
        // Only the bare label travels back, as the harness knows it.
        assert_eq!(items[0]["selected"], json!(["B"]));
        assert!(items[0].get("custom").is_none());
        assert_eq!(items[1]["id"], "q2");
        assert_eq!(items[1]["selected"], json!(["X", "Y"]));
        assert_eq!(items[1]["custom"], "and more\n/tmp/a.png");
        assert!(value.get("declined").is_none());
    }

    #[test]
    fn dsh_single_select_keeps_only_the_first_label() {
        let value =
            dsh_rendered(json!({ "answers": [answer(0, &["A", "B · second"], None, &[])] }));
        assert_eq!(value["answers"][0]["selected"], json!(["A"]));
    }

    #[test]
    fn dsh_unanswered_question_is_reported_as_skipped() {
        let value = dsh_rendered(json!({ "answers": [answer(1, &["X"], None, &[])] }));
        let items = value["answers"].as_array().unwrap();
        assert_eq!(items[0], json!({ "id": "q1", "selected": [] }));
        assert_eq!(items[1]["selected"], json!(["X"]));
    }

    #[test]
    fn dsh_cancel_and_empty_submit_are_declined_with_the_ask_again_text() {
        for reply in [
            json!({ "action": "cancel", "status": "The user canceled." }),
            json!({ "answers": [] }),
            json!({ "answers": [answer(0, &[], Some("   "), &[])] }),
        ] {
            let value = dsh_rendered(reply);
            assert!(value["declined"].as_str().unwrap().contains("ask again"));
            assert!(value.get("answers").is_none());
        }
    }

    #[test]
    fn dsh_away_reply_declines_with_its_status() {
        let value =
            dsh_rendered(json!({ "action": "auto_reply", "status": "Away: decide alone." }));
        assert_eq!(value["declined"], "Away: decide alone.");
    }

    #[test]
    fn dsh_notes_ride_in_the_custom_text_of_the_last_answered_question() {
        let value = dsh_rendered(json!({
            "answers": [answer(0, &["A"], Some("typed"), &[])],
            "user_annotations": one_note(),
        }));
        assert_eq!(
            value["answers"][0]["custom"],
            format!("typed\n\n{ONE_NOTE_BLOCK}")
        );
        // Notes next to a bare label still need a custom text to ride in.
        let value = dsh_rendered(json!({
            "answers": [answer(0, &["A"], None, &[])],
            "user_annotations": one_note(),
        }));
        assert_eq!(value["answers"][0]["custom"], ONE_NOTE_BLOCK);
    }

    #[test]
    fn dsh_directive_travels_in_the_refusal_after_the_answers() {
        let value = dsh_rendered(json!({
            "action": "answer",
            "answers": [answer(0, &["A"], None, &[])],
            "status": "Stop asking.",
            "directive": "mute",
        }));
        let reason = value["declined"].as_str().unwrap();
        assert!(reason.contains("- Which one?: A"), "{reason}");
        assert!(reason.ends_with("Stop asking."), "{reason}");
    }

    #[test]
    fn muted_passthrough_returns_none_without_denying_for_claude_and_dsh() {
        let claude_prep = prepared();
        let dsh_prep = dsh_prepared();
        for reply in [
            json!({ "action": "passthrough", "channel": "mute" }),
            json!({ "action": "auto_reply", "channel": "mute", "status": "AskHuman is paused." }),
        ] {
            assert!(render_for_host(
                Host::Claude,
                outcome(&reply, &claude_prep, Lang::En),
                &claude_prep,
                &tool_input(),
            )
            .is_none());
            assert!(render_for_host(
                Host::Dsh,
                outcome(&reply, &dsh_prep, Lang::En),
                &dsh_prep,
                &dsh_questions(),
            )
            .is_none());
        }
        // Away mode (not muted) still declines so the model receives away-mode guidance.
        let away = json!({ "action": "auto_reply", "channel": "away", "status": "Away mode." });
        let claude_away: Value = serde_json::from_str(
            &render_for_host(
                Host::Claude,
                outcome(&away, &claude_prep, Lang::En),
                &claude_prep,
                &tool_input(),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            claude_away["hookSpecificOutput"]["permissionDecision"],
            "deny"
        );
        assert_eq!(
            claude_away["hookSpecificOutput"]["permissionDecisionReason"],
            "Away mode."
        );
    }

    #[test]
    fn supervisor_attributed_reply_keeps_native_answers_pure() {
        let reply = json!({
            "action": "answer",
            "answered_by": "supervisor claude:parent12",
            "answers": [
                answer(0, &["React · Widest ecosystem"], None, &[]),
                answer(1, &["Router"], Some("with lazy routes"), &[]),
            ]
        });
        let claude = decided(reply.clone());
        let answers = &claude["hookSpecificOutput"]["updatedInput"]["answers"];
        assert_eq!(answers["Which framework?"], "React");
        assert_eq!(answers["Which extras?"], "Router, with lazy routes");
        assert!(!claude.to_string().contains("answered_by"));

        let dsh_reply = json!({
            "action": "answer",
            "answered_by": "supervisor claude:parent12",
            "answers": [
                answer(0, &["B · second"], None, &[]),
                answer(1, &["X"], Some("extra"), &[]),
            ]
        });
        let dsh = dsh_rendered(dsh_reply);
        assert_eq!(dsh["answers"][0]["selected"], json!(["B"]));
        assert_eq!(dsh["answers"][1]["selected"], json!(["X"]));
        assert_eq!(dsh["answers"][1]["custom"], "extra");
        assert!(!dsh.to_string().contains("answered_by"));
    }
}
