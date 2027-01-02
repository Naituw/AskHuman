//! Cursor's opt-in away receipt releases the caller while a durable note remains.

use super::*;
use crate::daemon::away::{AutoKind, AutoReply};
use crate::daemon::recovery::{RequestContext, Task};
use crate::models::{EscalationReason, OptionItem, Question};
use anyhow::{Context, Result};

pub(super) const PREFIX: &str = "cursor-away-report/";
pub(crate) const RECEIPT: &str = "[cursor_away_report_saved]";

fn eligible(task: &TaskRequest, enabled: bool, escalated: Option<EscalationReason>) -> bool {
    enabled
        && task.agent_kind.as_deref().and_then(AgentKind::parse) == Some(AgentKind::Cursor)
        && escalated == Some(EscalationReason::Asked)
        && crate::daemon::away::is_agent_ask(task)
        && task
            .escalation_reason
            .as_deref()
            .is_some_and(|reason| !reason.trim().is_empty())
}

pub(super) fn saved_receipt(
    task: &TaskRequest,
    context: Option<&RequestContext>,
) -> Result<Option<AutoReply>> {
    let Some(context) = context else {
        return Ok(None);
    };
    let Some(record) = context
        .store
        .owned_call(&format!("{PREFIX}{}", context.id))?
    else {
        return Ok(None);
    };
    let note_id = match record.task {
        Some(Task::Ask(card)) => card.note_id,
        Some(Task::Confirm(_)) => None,
        None => crate::config::AppConfig::agent_notes_enabled()
            .then(|| crate::models::note_id_from_submission(&context.id)),
    };
    Ok(Some(AutoReply {
        kind: AutoKind::Away,
        text: receipt(
            Lang::resolve(&task.lang),
            &context.id,
            note_id.as_deref(),
            offer_for(task),
        ),
    }))
}

pub(super) async fn intercept(
    state: &Arc<ServerState>,
    task: &TaskRequest,
    escalated: Option<EscalationReason>,
    context: Option<&RequestContext>,
) -> Result<Option<AutoReply>> {
    let config = state.config_snapshot();
    if !eligible(
        task,
        config.cursor_desktop.end_escalations_while_away,
        escalated,
    ) {
        return Ok(None);
    }
    let lang = Lang::resolve(&task.lang);
    let runtime = state
        .recovery
        .as_ref()
        .context("recovery storage is unavailable")?;
    let id = context
        .map(|context| context.id.clone())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let key = format!("{PREFIX}{id}");
    // Commit the unread source before acknowledging the original caller. The maintenance loop
    // submits it independently, including after a crash between this commit and presentation.
    // A note only while the Agent-notes switch is on (docs/specs/agent-notes.md D24); off keeps
    // the "Unread report" card this feature always had.
    let note_id = config
        .experimental
        .agent_notes
        .then(|| crate::models::note_id_from_submission(&id));
    let report = saved_report(note_id.as_deref(), task, &key);
    let sequence = state.registry.reserve_sequence();
    runtime
        .store
        .owned(&key, &Task::Ask(Box::new(report)), Some(sequence))?;
    Ok(Some(AutoReply {
        kind: AutoKind::Away,
        text: receipt(lang, &id, note_id.as_deref(), offer_for(task)),
    }))
}

/// What the project's queue offers the Agent that is being released. The receipt is the one place
/// an Agent that cannot wait for the user learns there is work it may take instead
/// (docs/specs/todo-collaboration.md D26).
fn offer_for(task: &TaskRequest) -> Option<crate::todos::Offer> {
    Some(crate::todos::offer(&task.project, now_ms()))
}

/// The receipt of a saved report. With nothing to claim it tells the Agent to end the turn now.
/// When the project has todos an Agent may claim it prefers taking one and ends the turn only when
/// none is left, because the user is away and an Agent that is done tends to stop rather than
/// look for more work. Either way the user's authorization to end stands.
fn receipt(
    lang: Lang,
    id: &str,
    note_id: Option<&str>,
    offer: Option<crate::todos::Offer>,
) -> String {
    let text = match crate::daemon::away::todo_hint(offer, Lang::En) {
        // Only the Agent reads the receipt, so the variant that offers todos is written once, in
        // English, whatever the user's language is.
        Some(todos) => format!(
            "The user enabled ending Cursor turns after away reports. Your report is durably saved for the user to read and acknowledge later; do not wait for acknowledgement.\n{todos} When you finish it, hand off through AskHuman as usual.\nIf none is left that you can do on your own, end this turn now: do not call AskHuman again, wait for acknowledgement, retry automatically, or send follow-up messages. This receipt carries the user's prior authorization to end in this case, including from ask, without another whats_next call. Append this marker on the final line of your final output"
        ),
        None => match lang {
            Lang::Zh => "用户已开启 Cursor 离开汇报后结束。汇报已持久保存为待阅汇报，用户回来后会阅读并点已阅。现在请结束本轮，不再调用 AskHuman 或等待已阅，也不要自动重试或发送后续消息。此回执代表用户对此情形的预先授权，可直接结束，无需再次调用 whats_next。最终输出末行附上",
            Lang::En => "The user enabled ending Cursor turns after away reports. Your report is durably saved for the user to read and acknowledge later. End this turn now. Do not call AskHuman again, wait for acknowledgement, retry automatically, or send follow-up messages. This receipt carries the user's prior authorization to end in this case, including from ask, without another whats_next call. Append this marker on the final line of your final output",
        }
        .to_string(),
    };
    let header = match note_id {
        Some(note_id) => format!("{RECEIPT}\nnote_id: {note_id}"),
        None => format!("{RECEIPT}\n{id}"),
    };
    format!(
        "{header}\n\n{text}\n{}",
        crate::prompts::USER_CONFIRMED_END_TURN_MARKER
    )
}

/// The task a saved report is stored and presented as: a note while the Agent-notes switch is on,
/// the card it was before notes existed while it is off (docs/specs/agent-notes.md D24).
fn saved_report(note_id: Option<&str>, original: &TaskRequest, key: &str) -> TaskRequest {
    if let Some(note_id) = note_id {
        report_task(original, key, note_id)
    } else {
        legacy_report_task(original, key)
    }
}

fn report_task(original: &TaskRequest, key: &str, note_id: &str) -> TaskRequest {
    let mut task = original.clone();
    task.note_id = Some(note_id.into());
    let mut blocks = vec![std::mem::take(&mut task.message.text)];
    for question in &original.questions {
        blocks.push(question.message.clone());
        blocks.push(
            question
                .predefined_options
                .iter()
                .map(|option| format!("- {}", option.text))
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    blocks.retain(|block| !block.is_empty());
    task.message.text = blocks.join("\n\n");
    task.questions = vec![Question::note_acknowledgement(Lang::resolve(&task.lang))];
    task.r#async = true;
    held(task, key)
}

/// The report as it was before notes existed: a read-only card titled "Unread report" that carries
/// the escalation reason and offers one "Read" choice. Used while the Agent-notes switch is off.
fn legacy_report_task(original: &TaskRequest, key: &str) -> TaskRequest {
    let mut task = original.clone();
    task.note_id = None;
    let (title, hint, reason, question, read) = match Lang::resolve(&task.lang) {
        Lang::Zh => (
            "待阅汇报",
            "汇报已保留，可在方便时阅读并标记已阅。",
            "升级理由",
            "原提问",
            "已阅",
        ),
        Lang::En => (
            "Unread report",
            "This report is saved for you to read and acknowledge when convenient.",
            "Escalation reason",
            "Original question",
            "Read",
        ),
    };
    let reason_text = original.escalation_reason.as_deref().unwrap_or("").trim();
    let reason_text = if original.is_markdown {
        crate::msg_card::escape_markdown(reason_text)
    } else {
        reason_text.to_string()
    };
    let mut text = format!(
        "{title}\n\n{hint}\n\n{reason}\n{}\n\n{}",
        reason_text, original.message.text
    );
    for item in &original.questions {
        text.push_str(&format!("\n\n{question}\n{}", item.message));
        if !item.predefined_options.is_empty() {
            text.push('\n');
        }
        for option in &item.predefined_options {
            text.push_str(&format!("\n- {}", option.text));
        }
    }
    task.message.text = text;
    task.questions = vec![Question::new(
        title.into(),
        vec![OptionItem::new(read, false)],
    )];
    task.source = format!("{} · {title}", original.source);
    held(task, key)
}

/// What every saved report shares: held under its key, one choice to make, and cut loose from the
/// call that produced it.
fn held(mut task: TaskRequest, key: &str) -> TaskRequest {
    task.native_request_id = Some(key.into());
    task.ask_user_question = false;
    task.select_only = true;
    task.single = true;
    task.whats_next = false;
    task.stop_confirmation = false;
    task.escalate = false;
    task.escalation_reason = None;
    task.caller_pid = 0;
    task.agent_pid = None;
    task.perf_id.clear();
    task.perf_autodismiss = false;
    task
}

pub(super) async fn maintain(state: &Arc<ServerState>) -> Result<()> {
    super::live_update::maintain_owned_asks(state, PREFIX).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn task() -> TaskRequest {
        serde_json::from_value(json!({
            "message":{"text":"Done", "files":[{"path":"/report.md","name":"report.md","size":4,"isImage":false}]},
            "questions":[{"message":"Deploy?", "predefinedOptions":["Deploy"]}],
            "isMarkdown":true,"source":"Cursor","lang":"en","project":"/project",
            "agentKind":"cursor","agentSessionId":"session","callerPid":123,
            "escalationReason":"The objective is complete"
        })).unwrap()
    }

    // Captured from report_task before the note conversion.
    const LEGACY_REPORT: &str = r#"
    {
      "nativeRequestId": "cursor-away-report/one",
      "message": {
        "text": "Unread report\n\nThis report is saved for you to read and acknowledge when convenient.\n\nEscalation reason\nThe objective is complete\n\nDone\n\nOriginal question\nDeploy?\n\n- Deploy",
        "files": [
          {
            "path": "/report.md",
            "name": "report.md",
            "size": 4,
            "isImage": false
          }
        ]
      },
      "questions": [
        {
          "message": "Unread report",
          "predefinedOptions": [
            {
              "text": "Read",
              "recommended": false
            }
          ]
        }
      ],
      "isMarkdown": true,
      "source": "Cursor · Unread report",
      "lang": "en",
      "project": "/project",
      "selectOnly": true,
      "single": true,
      "outputFormat": "text",
      "agentKind": "cursor",
      "agentSessionId": "session",
      "callerPid": 0
    }
    "#;

    #[test]
    fn an_old_stored_report_still_presents_its_original_read_choice() {
        use crate::daemon::recovery::{Request, Store};

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("requests.sqlite3");
        let legacy: TaskRequest = serde_json::from_str(LEGACY_REPORT).unwrap();
        let key = legacy.native_request_id.as_deref().unwrap();
        assert!(notes::is_note(Some(key)));
        assert!(!legacy.r#async);
        assert_eq!(legacy.questions[0].message, "Unread report");
        assert_eq!(legacy.questions[0].predefined_options[0].text, "Read");
        assert!(legacy.select_only && legacy.single);

        let legacy_task = Task::Ask(Box::new(legacy.clone()));
        {
            let store = Store::open(&path).unwrap();
            store.owned(key, &legacy_task, None).unwrap();
            let old_record: serde_json::Value =
                store.metadata(&format!("owned/{key}")).unwrap().unwrap();
            assert!(old_record.get("sequence").is_none());
        }
        let store = Arc::new(Store::open(&path).unwrap());
        let mut records = store.owned_records(PREFIX).unwrap();
        assert_eq!(records.len(), 1);
        let (_, saved) = records.pop().unwrap();
        let Task::Ask(task) = saved.task.unwrap() else {
            panic!("expected a stored report");
        };
        assert_eq!(
            serde_json::to_value(&task).unwrap(),
            serde_json::from_str::<serde_json::Value>(LEGACY_REPORT).unwrap(),
        );
        let request = Request {
            id: saved.call.id.clone(),
            task: Task::Ask(task.clone()),
            show: None,
            created_at_ms: 1,
        };
        store.accept(&request, &saved.call, "legacy").unwrap();
        let context = RequestContext::new(store, request.id, true);
        let registry = crate::daemon::request::RequestRegistry::new();
        assert_eq!(saved.sequence, None);
        registry.reserve_sequence();
        let (entry, _) = registry
            .create_recoverable(*task, None, None, context, None)
            .unwrap();
        assert_eq!(entry.seq, 1);
        let ask = entry.show.interaction.ask().unwrap();
        assert!(!ask.r#async);
        // The card of an old report is not a note, so there is nothing to mark.
        assert!(!ask.away_report);
        assert!(!ask.annotatable);
        assert_eq!(ask.reply_mode, None);
        assert_eq!(ask.message.text, legacy.message.text);
        assert_eq!(ask.questions.len(), 1);
        assert_eq!(ask.questions[0].message, "Unread report");
        assert_eq!(
            ask.questions[0].predefined_options,
            [crate::models::OptionItem::new("Read", false)]
        );
        assert!(ask.select_only && ask.single);
        assert_eq!(entry.show.source, "Cursor · Unread report");
    }

    /// Runs `body` in a throwaway account. A receipt reads the project's todo queue, which lives
    /// under the account's state directory, so no test here may reach the real one. The pin's guard
    /// is held here, not across an await.
    fn sandboxed<T>(body: impl FnOnce() -> T) -> T {
        let _env = crate::development::testkit::process_env_lock();
        let home = tempfile::tempdir().unwrap();
        let _pinned = crate::development::testkit::pin_isolated_target(home.path());
        std::fs::create_dir_all(crate::paths::state_dir()).unwrap();
        body()
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    /// A daemon state that can store away reports and saves them as notes.
    fn reporting_state(directory: &std::path::Path) -> Arc<ServerState> {
        let mut state = test_state(directory);
        let server = Arc::get_mut(&mut state).unwrap();
        server.recovery = Some(
            live_update::Runtime::open_at(&directory.join("requests.sqlite3"), &server.registry)
                .unwrap(),
        );
        let config = server.config.get_mut().unwrap();
        config.cursor_desktop.end_escalations_while_away = true;
        config.experimental.agent_notes = true;
        state
    }

    #[test]
    fn saved_report_replays_the_stored_note_or_legacy_header() {
        sandboxed(|| {
            block_on(async {
                for enabled in [true, false] {
                    let directory = tempfile::tempdir().unwrap();
                    let state = reporting_state(directory.path());
                    state.config.lock().unwrap().experimental.agent_notes = enabled;
                    let store = state.recovery.as_ref().unwrap().store.clone();
                    let id = "8632f77c-0000-4000-8000-000000000000";
                    let context = RequestContext::new(store.clone(), id.into(), false);
                    let original = task();
                    let reply = intercept(
                        &state,
                        &original,
                        Some(EscalationReason::Asked),
                        Some(&context),
                    )
                    .await
                    .unwrap()
                    .unwrap();
                    let record = store.owned_call(&format!("{PREFIX}{id}")).unwrap().unwrap();
                    let Some(Task::Ask(card)) = record.task else {
                        panic!("expected a saved report")
                    };
                    let expected = enabled.then_some("note-8632f77c");
                    assert_eq!(card.note_id.as_deref(), expected);
                    assert_eq!(reply.text, receipt(Lang::En, id, expected, None));
                    if enabled {
                        assert!(reply
                            .text
                            .starts_with("[cursor_away_report_saved]\nnote_id: note-8632f77c\n\n"));
                    } else {
                        assert!(reply.text.starts_with(&format!("{RECEIPT}\n{id}\n\n")));
                    }
                    assert_eq!(
                        saved_receipt(&original, Some(&context))
                            .unwrap()
                            .unwrap()
                            .text,
                        reply.text
                    );
                }
            })
        });
    }

    #[test]
    fn an_away_report_reserves_its_sequence_before_returning_the_receipt() {
        sandboxed(|| {
            block_on(async {
                let directory = tempfile::tempdir().unwrap();
                let state = reporting_state(directory.path());
                let mut report = task();
                report.project = directory.path().display().to_string();
                report.whats_next = true;

                let reply = intercept(&state, &report, Some(EscalationReason::Asked), None)
                    .await
                    .unwrap()
                    .unwrap();
                assert!(reply.text.contains(RECEIPT));
                let runtime = state.recovery.as_ref().unwrap();
                let records = runtime.store.owned_records(PREFIX).unwrap();
                assert_eq!(records.len(), 1);
                assert_eq!(records[0].1.sequence, Some(0));
                assert_eq!(state.registry.reserve_sequence(), 1);
            })
        });
    }

    /// The receipt the Cursor Agent gets when its project has todos to claim, for the id `one`.
    const OFFERING_RECEIPT: &str = concat!(
        "[cursor_away_report_saved]\n",
        "one\n",
        "\n",
        "The user enabled ending Cursor turns after away reports. Your report is durably saved for the user to read and acknowledge later; do not wait for acknowledgement.\n",
        "This project has todos you can claim. The user asked for them to be done later and is away now, so prefer taking one you can do on your own: list them with `todo list` and take one with `todo claim` (MCP: the `todo` tool, actions `list` and `claim`). When you finish it, hand off through AskHuman as usual.\n",
        "If none is left that you can do on your own, end this turn now: do not call AskHuman again, wait for acknowledgement, retry automatically, or send follow-up messages. This receipt carries the user's prior authorization to end in this case, including from ask, without another whats_next call. Append this marker on the final line of your final output\n",
        "[user_confirmed_end_turn]"
    );

    #[test]
    fn a_receipt_that_offers_todos_prefers_one_and_ends_only_when_none_is_left() {
        let offer = Some(crate::todos::Offer { claimable: 7 });
        // Only the Agent reads it, so the user's language does not change a word of it, and the
        // number of todos is for `todo list` to say.
        for lang in [Lang::En, Lang::Zh] {
            assert_eq!(receipt(lang, "one", None, offer), OFFERING_RECEIPT);
        }
        assert!(OFFERING_RECEIPT.ends_with(crate::prompts::USER_CONFIRMED_END_TURN_MARKER));
        // Nothing to claim is the receipt that has always ended the turn.
        for lang in [Lang::En, Lang::Zh] {
            assert_eq!(
                receipt(
                    lang,
                    "one",
                    None,
                    Some(crate::todos::Offer { claimable: 0 })
                ),
                receipt(lang, "one", None, None)
            );
        }
    }

    #[test]
    fn a_receipt_follows_what_the_projects_queue_offers() {
        sandboxed(|| {
            block_on(async {
                let directory = tempfile::tempdir().unwrap();
                let state = reporting_state(directory.path());
                let escalate = |project: &str, whats_next: bool, lang: &str| {
                    let mut report = task();
                    report.project = project.into();
                    report.whats_next = whats_next;
                    report.lang = lang.into();
                    let state = state.clone();
                    async move {
                        intercept(&state, &report, Some(EscalationReason::Asked), None)
                            .await
                            .unwrap()
                            .unwrap()
                            .text
                    }
                };
                let offers = |text: &str| text.contains("This project has todos you can claim.");

                // An empty queue ends the turn, in the user's language.
                assert!(!offers(&escalate("/work/app", true, "en").await));
                let empty = escalate("/work/app", true, "zh").await;
                assert!(
                    !offers(&empty) && empty.contains("现在请结束本轮"),
                    "{empty}"
                );

                let todo = crate::todos::add("/work/app", "zebra migration").unwrap();
                crate::todos::add("/work/other", "otter errand").unwrap();
                // A completion report and a report that the Agent is blocked are treated alike, and
                // the todo's own words stay out of both.
                for whats_next in [true, false] {
                    let text = escalate("/work/app", whats_next, "en").await;
                    assert!(offers(&text), "{text}");
                    assert!(!text.contains("zebra") && !text.contains("otter"), "{text}");
                    assert!(text.ends_with(crate::prompts::USER_CONFIRMED_END_TURN_MARKER));
                }
                // The variant that offers todos is English whatever the user's language is.
                let zh = escalate("/work/app", true, "zh").await;
                assert!(offers(&zh) && !zh.contains("现在请结束本轮"), "{zh}");
                // Another project's queue is none of this one's business.
                assert!(!offers(&escalate("/work/empty", true, "en").await));

                // Once another Agent holds the only todo there is nothing left to offer.
                crate::todos::claim_at(
                    &crate::todos::todos_file(),
                    &crate::todos::todos_lock(),
                    "/work/app",
                    &todo.id,
                    &crate::todos::Actor::Agent {
                        agent_kind: "codex".into(),
                        session_id: Some("other".into()),
                    },
                    crate::todos::now_ms(),
                    3_600_000,
                )
                .unwrap();
                let held = escalate("/work/app", true, "en").await;
                assert!(
                    !offers(&held) && held.contains("End this turn now."),
                    "{held}"
                );
            })
        });
    }

    #[test]
    fn a_replayed_receipt_offers_what_the_queue_has_when_it_is_replayed() {
        use crate::daemon::recovery::Store;
        sandboxed(|| {
            let directory = tempfile::tempdir().unwrap();
            let store = Arc::new(Store::open(&directory.path().join("requests.sqlite3")).unwrap());
            let original = task();
            let key = format!("{PREFIX}replay");
            store
                .owned(
                    &key,
                    &Task::Ask(Box::new(report_task(&original, &key, "note-01020304"))),
                    Some(1),
                )
                .unwrap();
            let context = RequestContext::new(store, "replay".into(), true);

            let before = saved_receipt(&original, Some(&context)).unwrap().unwrap();
            assert_eq!(
                before.text,
                receipt(Lang::En, "replay", Some("note-01020304"), None)
            );
            crate::todos::add(&original.project, "zebra migration").unwrap();
            let after = saved_receipt(&original, Some(&context)).unwrap().unwrap();
            assert_eq!(
                after.text,
                receipt(
                    Lang::En,
                    "replay",
                    Some("note-01020304"),
                    Some(crate::todos::Offer { claimable: 1 })
                )
            );
        });
    }

    #[test]
    fn with_notes_off_the_report_is_the_card_it_was_before_notes() {
        // docs/specs/agent-notes.md D24: the same task the old builder produced, which is also the
        // stored form an old report has, so presenting it is the path the test above proves.
        let off = saved_report(None, &task(), "cursor-away-report/one");
        assert_eq!(
            serde_json::to_value(&off).unwrap(),
            serde_json::from_str::<serde_json::Value>(LEGACY_REPORT).unwrap(),
        );
        assert!(!off.r#async);
        assert_eq!(off.note_id, None);

        let mut zh = task();
        zh.lang = "zh".into();
        let off = saved_report(None, &zh, "cursor-away-report/one");
        assert_eq!(off.questions[0].message, "待阅汇报");
        assert_eq!(off.questions[0].predefined_options[0].text, "已阅");
        assert_eq!(off.source, "Cursor · 待阅汇报");
        assert!(off.message.text.starts_with("待阅汇报\n\n汇报已保留"));
        assert!(off
            .message
            .text
            .contains("升级理由\nThe objective is complete"));

        // With the switch on it is the note, and the two differ in exactly what the switch owns.
        let on = saved_report(Some("note-01020304"), &task(), "cursor-away-report/one");
        assert!(on.r#async);
        assert_eq!(on.note_id.as_deref(), Some("note-01020304"));
        assert_eq!(on.message.text, "Done\n\nDeploy?\n\n- Deploy");
        assert_eq!(on.questions[0].predefined_options[0].text, "Received");
    }

    #[test]
    fn only_opted_in_cursor_agent_escalations_qualify() {
        let mut task = task();
        assert!(eligible(&task, true, Some(EscalationReason::Asked)));
        task.whats_next = true;
        assert!(eligible(&task, true, Some(EscalationReason::Asked)));
        assert!(!eligible(&task, false, Some(EscalationReason::Asked)));
        for reason in [
            None,
            Some(EscalationReason::Repeated),
            Some(EscalationReason::Requested),
        ] {
            assert!(!eligible(&task, true, reason));
        }
        task.agent_kind = Some("codex".into());
        assert!(!eligible(&task, true, Some(EscalationReason::Asked)));
        task.agent_kind = Some("cursor".into());
        for reason in [None, Some(" ".into())] {
            task.escalation_reason = reason;
            assert!(!eligible(&task, true, Some(EscalationReason::Asked)));
        }
    }

    #[test]
    fn the_new_report_is_a_localized_note_with_the_original_content_and_session() {
        for (lang, label) in [("en", "Received"), ("zh", "已收到")] {
            let mut original = task();
            original.lang = lang.into();
            original.whats_next = true;
            original.agent_pid = Some(42);
            original.perf_id = "profile".into();
            original.perf_autodismiss = true;
            let report = report_task(&original, "cursor-away-report/one", "note-01020304");

            assert_eq!(report.message.text, "Done\n\nDeploy?\n\n- Deploy");
            assert_eq!(report.message.files, original.message.files);
            assert_eq!(report.is_markdown, original.is_markdown);
            assert_eq!(report.source, original.source);
            assert_eq!(report.project, original.project);
            assert_eq!(report.agent_kind, original.agent_kind);
            assert_eq!(report.agent_session_id, original.agent_session_id);
            assert_eq!(report.record_history, original.record_history);
            assert_eq!(
                report.native_request_id.as_deref(),
                Some("cursor-away-report/one")
            );
            assert!(report.r#async && report.select_only && report.single);
            assert_eq!(report.questions.len(), 1);
            assert_eq!(report.questions[0].message, "");
            assert_eq!(
                report.questions[0].predefined_options,
                [crate::models::OptionItem::new(label, false)]
            );
            assert_eq!(report.popup_kind(), ipc::PopupRequestKind::Ask);
            assert!(!report.whats_next && !report.stop_confirmation && !report.escalate);
            assert!(report.escalation_reason.is_none());
            assert_eq!(report.caller_pid, 0);
            assert_eq!(report.agent_pid, None);
            assert!(report.perf_id.is_empty() && !report.perf_autodismiss);
        }
    }

    #[test]
    fn its_questions_and_options_append_in_order_without_empty_blocks() {
        let mut original = task();
        original.message.text.clear();
        original.questions[0].message.clear();
        original.questions[0]
            .predefined_options
            .push(crate::models::OptionItem::new("Roll back", false));
        original
            .questions
            .push(Question::new("Any concerns?".into(), Vec::new()));
        let report = report_task(&original, "cursor-away-report/one", "note-01020304");

        assert_eq!(
            report.message.text,
            "- Deploy\n- Roll back\n\nAny concerns?"
        );
        assert_eq!(report.message.files, original.message.files);
    }

    #[test]
    fn a_report_note_is_held_and_can_reply_to_its_original_session() {
        let directory = tempfile::tempdir().unwrap();
        let state = test_state(directory.path());
        state.agents.apply_event(
            AgentKind::Cursor,
            LifecycleEvent::TurnStart,
            "session",
            None,
            None,
            0,
        );
        let report = report_task(&task(), "cursor-away-report/one", "note-01020304");
        assert!(!crate::daemon::away::is_agent_ask(&report));
        assert!(crate::daemon::ask_dedup::session_key(&report).is_none());
        let (entry, _) = state.registry.create(report, None);
        assert!(entry.held);
        // A note is never marked annotatable, so a client from before notes cannot annotate its fallback form.
        assert!(entry.request().r#async && !entry.request().annotatable);
        // The popup and the phone mark the report so it is not taken for a progress note.
        assert!(entry.request().away_report);
        assert!(entry.coordinator.records_history());
        assert_eq!(state.registry.active_count(), 0);
        assert!(!state.registry.waiting_for_session("session"));
        assert_eq!(
            notes::reply_mode(&state, &entry),
            crate::models::ReplyMode::Interject
        );
    }

    #[test]
    fn end_receipt_authorizes_both_tool_entries() {
        for lang in [Lang::Zh, Lang::En] {
            let text = receipt(lang, "one", None, None);
            assert!(text.contains(RECEIPT));
            assert!(text.ends_with(crate::prompts::USER_CONFIRMED_END_TURN_MARKER));
            assert!(text.contains("whats_next"));
        }
        let old: crate::cursor_desktop::Config = serde_json::from_value(json!({})).unwrap();
        assert!(!old.end_escalations_while_away);
        assert!(crate::prompts::cli_reference().contains(RECEIPT));
        assert!(crate::prompts::mcp_reference().contains(RECEIPT));
    }

    #[test]
    fn receipts_match_the_bytes_before_report_notes() {
        use sha2::{Digest, Sha256};

        for (lang, expected) in [
            (
                Lang::En,
                "84acf022107c189c7ff451c62b825c13f48ad8c952c28609621f128f77963f0e",
            ),
            (
                Lang::Zh,
                "dea951dd06ff36ee01ac2d5b997d743a02ac9b852bebe3f8759842e507b2f9f1",
            ),
        ] {
            assert_eq!(
                format!("{:x}", Sha256::digest(receipt(lang, "one", None, None))),
                expected
            );
        }
    }

    #[test]
    fn a_saved_report_survives_stop_and_keeps_the_original_receipt_until_acknowledged() {
        use crate::daemon::recovery::{Outcome, OwnedEffect, Request, Store};
        // The receipt reads the project's todo queue: keep that to a sandbox.
        let _env = crate::development::testkit::process_env_lock();
        let sandbox = tempfile::tempdir().unwrap();
        let _pinned = crate::development::testkit::pin_isolated_target(sandbox.path());
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("requests.sqlite3");
        let original = task();
        let key = format!("{PREFIX}original");
        let report = Task::Ask(Box::new(report_task(&original, &key, "note-01020304")));
        let first = {
            let store = Store::open(&path).unwrap();
            let first = store.owned(&key, &report, Some(17)).unwrap();
            let request = Request {
                id: first.call.id.clone(),
                task: report.clone(),
                show: None,
                created_at_ms: 1,
            };
            store.accept(&request, &first.call, "hash").unwrap();
            store.finish(&request.id, &Outcome::Cancelled).unwrap();
            first
        };
        let store = Arc::new(Store::open(&path).unwrap());
        let context = RequestContext::new(store.clone(), "original".into(), true);
        let reply = saved_receipt(&original, Some(&context)).unwrap().unwrap();
        assert_eq!(
            reply.text,
            receipt(Lang::En, "original", Some("note-01020304"), None)
        );
        let restored = store.owned(&key, &report, first.sequence).unwrap();
        assert_ne!(restored.call.id, first.call.id);
        assert_eq!(
            serde_json::to_value(&restored.task).unwrap(),
            serde_json::to_value(&first.task).unwrap()
        );
        let Some(Task::Ask(restored_task)) = &restored.task else {
            panic!("expected a restored report note");
        };
        assert!(restored_task.r#async);
        let choice = &restored_task.questions[0].predefined_options[0].text;
        assert_eq!(choice, "Received");
        assert!(restored_task.questions[0].message.is_empty());
        let request = Request {
            id: restored.call.id.clone(),
            task: report.clone(),
            show: None,
            created_at_ms: 2,
        };
        store.accept(&request, &restored.call, "hash").unwrap();
        store
            .finish(
                &request.id,
                &Outcome::Ask(RenderOutcome {
                    stdout: String::new(),
                    stderr: Some("delivery failed".into()),
                    exit_code: 1,
                    whats_next_handoff_approved: false,
                }),
            )
            .unwrap();
        store.retry_owned(&key, &restored.call.id).unwrap();
        // A second presenter can still be handling the same failure after the renewal.
        store.retry_owned(&key, &restored.call.id).unwrap();
        let store = Store::open(&path).unwrap();
        let retry = store.owned(&key, &report, None).unwrap();
        assert_ne!(retry.call.id, restored.call.id);
        assert_eq!(retry.sequence, Some(17));
        assert_eq!(store.max_pending_sequence().unwrap(), Some(17));
        assert!(retry.effect == OwnedEffect::Waiting);
        assert!(retry.task.is_some());
        let request = Request {
            id: retry.call.id.clone(),
            task: report.clone(),
            show: None,
            created_at_ms: 3,
        };
        store.accept(&request, &retry.call, "hash").unwrap();
        let answer = ChannelResult {
            action: ChannelAction::Send,
            answers: vec![crate::models::QuestionAnswer {
                selected_options: vec![choice.clone()],
                ..Default::default()
            }],
            ..ChannelResult::cancel("popup")
        };
        store
            .decide(&request.id, &json!({"answer": answer}))
            .unwrap();
        store
            .finish(
                &request.id,
                &Outcome::Ask(RenderOutcome {
                    stdout: choice.clone(),
                    stderr: None,
                    exit_code: 0,
                    whats_next_handoff_approved: false,
                }),
            )
            .unwrap();
        store.complete_owned(&key, true).unwrap();
        store.retry_owned(&key, &retry.call.id).unwrap();
        let read = store.owned(&key, &report, None).unwrap();
        assert!(read.effect == OwnedEffect::Complete);
        assert!(read.task.is_none());
        assert!(saved_receipt(&original, Some(&context)).unwrap().is_some());
    }
}
