//! Questions Agents leave on todos reach the person like any other question
//! (docs/specs/todo-collaboration.md D16, §5.3).
//!
//! A question lives on its todo's thread in `todos.json` and stays open until somebody answers it. The
//! daemon holds one card for each open question of a queued todo and, when the person decides on the
//! card, writes the answer onto the thread (`todos::apply_card_answer`, called where every surface's
//! decision is accepted); no caller waits for it. The cards are *owned* requests, the retained-card
//! mechanism `notes` and `cursor_reports` use: kept before they are shown, shown again after a restart.
//! So every surface presents them as it does a question: the popup in front, the bubble, the phone,
//! an IM card with the options.
//!
//! What to do is read off the file, never off who wrote it: a CLI or MCP process, the todos window and
//! the iCloud sync all change `todos.json`, and the daemon looks again whenever the file changed
//! ([`Changes`], set from `config_watch`). Looking again is idempotent:
//! - an open question that has no card gets one;
//! - a card whose question is no longer open (answered in the todos window, taken off the thread, its
//!   todo finished or removed) is withdrawn from every surface;
//! - a question the person put aside (they cancelled its card) stays open on the todo and is not
//!   announced again.

use super::*;
use crate::daemon::recovery::{OwnedEffect, Store, Task};
use crate::models::{MessagePrompt, OptionItem, OutputFormat, Question, TodoQuestionRef};
use crate::todos::{Actor, OpenQuestion};
use anyhow::Result;
use std::collections::HashSet;
use std::path::Path;

/// Identity prefix of the cards: `todo-question/<todo id>/<thread item id>`.
const PREFIX: &str = "todo-question/";

/// How much of the todo's text the card shows as the context of the question.
const CONTEXT_CHARS: usize = 300;

/// Whether the todo file may have changed since its questions were last looked at. A new daemon looks
/// once (the file may have changed while none was running).
pub(super) struct Changes(AtomicBool);

impl Default for Changes {
    fn default() -> Self {
        Self(AtomicBool::new(true))
    }
}

impl Changes {
    pub(super) fn mark(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    fn take(&self) -> bool {
        self.0.swap(false, Ordering::SeqCst)
    }
}

pub(super) fn key(todo_id: &str, item_id: &str) -> String {
    format!("{PREFIX}{todo_id}/{item_id}")
}

/// The thread question a card's identity names.
pub(in crate::daemon) fn parse(id: Option<&str>) -> Option<TodoQuestionRef> {
    let (todo_id, item_id) = id?.strip_prefix(PREFIX)?.split_once('/')?;
    (!todo_id.is_empty() && !item_id.is_empty() && !item_id.contains('/')).then(|| {
        TodoQuestionRef {
            todo_id: todo_id.to_string(),
            item_id: item_id.to_string(),
        }
    })
}

/// Whether a request's identity is a thread question's card.
pub(in crate::daemon) fn is_card(id: Option<&str>) -> bool {
    parse(id).is_some()
}

/// What `reconcile` did.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Pass {
    /// The cards created, by identity.
    pub announced: Vec<String>,
    /// The cards withdrawn because their question is no longer open.
    pub withdrawn: Vec<String>,
}

/// Brings the cards in line with the questions open on `todos`.
pub(super) fn reconcile(
    store: &Store,
    registry: &RequestRegistry,
    todos: &Path,
    lang: Lang,
) -> Result<Pass> {
    let open = crate::todos::open_questions_at(todos);
    let mut pass = Pass::default();
    let mut open_keys = HashSet::new();
    for question in &open {
        let key = key(&question.todo_id, &question.item_id);
        open_keys.insert(key.clone());
        // A card that exists is looked after by `maintain_owned_asks`; one that was put aside or
        // answered is not shown again. Only a withdrawn card whose question opened again (its todo came
        // back from the history) gets a new one.
        let known = store.owned_call(&key)?;
        if known.is_some_and(|record| record.effect != OwnedEffect::Cancelled) {
            continue;
        }
        let task = card_task(question, lang);
        store.owned(
            &key,
            &Task::Ask(Box::new(task)),
            Some(registry.reserve_sequence()),
        )?;
        pass.announced.push(key);
    }
    for (key, record) in store.owned_records(PREFIX)? {
        if record.effect == OwnedEffect::Waiting && !open_keys.contains(&key) {
            // A card the person decided on already has its answer; `cancel_owned` leaves it complete.
            store.cancel_owned(&key)?;
            pass.withdrawn.push(key);
        }
    }
    Ok(pass)
}

/// Keeps the cards up to date and shown; the daemon's maintenance loop calls it.
pub(super) async fn maintain(state: &Arc<ServerState>) -> Result<()> {
    maintain_at(state, &crate::todos::todos_file()).await
}

async fn maintain_at(state: &Arc<ServerState>, todos: &Path) -> Result<()> {
    let Some(runtime) = &state.recovery else {
        return Ok(());
    };
    let ready = !(runtime.is_restoring()
        || runtime.suspending.load(Ordering::SeqCst)
        || state.closing.load(Ordering::SeqCst));
    if ready && state.todo_questions.take() {
        let lang = Lang::resolve(&state.config_snapshot().general.language);
        match reconcile(&runtime.store, &state.registry, todos, lang) {
            Ok(pass) => {
                for key in &pass.announced {
                    log(&format!("todo question card kept: {key}"));
                }
                for key in &pass.withdrawn {
                    log(&format!("todo question card withdrawn: {key}"));
                }
            }
            Err(error) => {
                // Look again on the next round.
                state.todo_questions.mark();
                return Err(error);
            }
        }
    }
    super::live_update::maintain_owned_asks(state, PREFIX).await
}

/// The card of one open question: the question and its options, the todo as its context, and the
/// Agent that asked as its kind. It is nobody's call: no session, no process, no caller to answer.
fn card_task(question: &OpenQuestion, lang: Lang) -> TaskRequest {
    let kind = match &question.asked_by {
        Actor::Agent { agent_kind, .. } => crate::agents::AgentKind::parse(agent_kind),
        Actor::Human => None,
    };
    // The card's title names the Agent by itself (from `agent_kind`), so the source says only what
    // the card is.
    let (source, context) = match lang {
        Lang::Zh => ("待办提问", "待办"),
        Lang::En => ("Todo question", "Todo"),
    };
    TaskRequest {
        caller_cwd: None,
        native_request_id: Some(key(&question.todo_id, &question.item_id)),
        message: MessagePrompt::new(
            format!(
                "{context}: {}",
                one_line(&question.todo_text, CONTEXT_CHARS)
            ),
            Vec::new(),
        ),
        questions: vec![Question::new(
            question.question.clone(),
            question
                .options
                .iter()
                .map(|option| OptionItem::new(option.text.clone(), option.recommended))
                .collect(),
        )],
        // An Agent's words are shown as written; the thread shows them the same way.
        is_markdown: false,
        source: source.to_string(),
        lang: lang.code().to_string(),
        project: question.project.clone(),
        select_only: false,
        single: true,
        output_format: OutputFormat::Text,
        record_history: true,
        stop_confirmation: false,
        stop_interject: false,
        agent_kind: kind.map(|kind| kind.as_str().to_string()),
        agent_session_id: None,
        agent_session_candidate: None,
        mcp_instance_id: None,
        agent_pid: None,
        caller_pid: 0,
        from_mcp: false,
        perf_id: String::new(),
        perf_autodismiss: false,
        whats_next: false,
        whats_next_handoff: None,
        rex_block: None,
        rex_server: None,
        r#async: false,
        note_id: None,
        ask_user_question: false,
        escalate: false,
        escalation_reason: None,
    }
}

/// `text` on one line, cut to `limit` characters.
fn one_line(text: &str, limit: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= limit {
        return flat;
    }
    let mut cut: String = flat.chars().take(limit).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::recovery::Outcome;
    use crate::models::{ChannelAction, ChannelResult, QuestionAnswer};
    use crate::todos::{
        add_at, answer_at, ask_at, list_at, restore_at, take_at, AskedOption, Reply, ThreadBody,
    };
    use std::path::PathBuf;

    const PROJECT: &str = "/repo";

    fn agent() -> Actor {
        Actor::Agent {
            agent_kind: "cursor".into(),
            session_id: Some("s1".into()),
        }
    }

    fn yes_no() -> Vec<AskedOption> {
        vec![AskedOption::new("Yes", true), AskedOption::new("No", false)]
    }

    fn open(todo_text: &str, question: &str, options: Vec<AskedOption>) -> OpenQuestion {
        OpenQuestion {
            project: PROJECT.into(),
            todo_id: "todo-1".into(),
            todo_text: todo_text.into(),
            item_id: "item-1".into(),
            asked_at_ms: 1,
            asked_by: agent(),
            question: question.into(),
            options,
        }
    }

    /// A daemon state with durable requests and no surface to show them on.
    fn state(directory: &Path) -> Arc<ServerState> {
        let mut state = test_state(directory);
        let server = Arc::get_mut(&mut state).unwrap();
        server.recovery = Some(
            live_update::Runtime::open_at(&directory.join("requests.sqlite3"), &server.registry)
                .unwrap(),
        );
        let config = server.config.get_mut().unwrap();
        config.channels.popup.enabled = false;
        config.general.language = "en".into();
        server.draining.store(false, Ordering::SeqCst);
        state
    }

    /// Runs `body` in a throwaway account: the todo store, the reply history and every other file
    /// the daemon keeps under the account's home live in a sandbox for as long as it runs. The guard
    /// of the pin is held out here, not across the body's awaits.
    fn in_sandbox<F: std::future::Future<Output = ()>>(body: impl FnOnce(PathBuf) -> F) {
        let _env = crate::development::testkit::process_env_lock();
        let home = tempfile::tempdir().unwrap();
        let _pinned = crate::development::testkit::pin_isolated_target(home.path());
        std::fs::create_dir_all(crate::paths::state_dir()).unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(body(home.path().to_path_buf()));
    }

    /// Like [`in_sandbox`], in the Dev instance of a project: the instance that takes a question
    /// from an Agent only when it comes by `dev ask`.
    fn in_project_dev_sandbox<F: std::future::Future<Output = ()>>(body: impl FnOnce() -> F) {
        let _env = crate::development::testkit::process_env_lock();
        let worktree = tempfile::tempdir().unwrap();
        let _pinned = crate::development::testkit::pin_project_dev_target(worktree.path());
        std::fs::create_dir_all(crate::paths::state_dir()).unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(body());
    }

    fn sent(selected: &[&str], text: Option<&str>) -> ChannelResult {
        ChannelResult {
            action: ChannelAction::Send,
            answers: vec![QuestionAnswer {
                selected_options: selected.iter().map(|option| option.to_string()).collect(),
                user_input: text.map(str::to_string),
                ..QuestionAnswer::default()
            }],
            source_channel_id: "popup".into(),
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            interjections: Vec::new(),
        }
    }

    /// Who answered the question, what they picked and what they wrote; `None` while it is open.
    fn answer_on_thread(
        path: &Path,
        todo: &str,
        item: &str,
    ) -> Option<(Actor, Vec<String>, Option<String>)> {
        let entry = list_at(path, PROJECT)
            .into_iter()
            .find(|entry| entry.id == todo)?;
        entry
            .thread
            .iter()
            .find(|candidate| candidate.id == item)
            .and_then(|candidate| match &candidate.body {
                ThreadBody::Question(asked) => asked.answer.as_ref().map(|answer| {
                    (
                        answer.by.clone(),
                        answer.selected.clone(),
                        answer.text.clone(),
                    )
                }),
                _ => None,
            })
    }

    #[test]
    fn a_card_names_the_question_it_is_for_and_nothing_else_does() {
        let id = key("todo-1", "item-1");
        assert_eq!(id, "todo-question/todo-1/item-1");
        let question = parse(Some(&id)).unwrap();
        assert_eq!(
            (question.todo_id.as_str(), question.item_id.as_str()),
            ("todo-1", "item-1")
        );
        assert!(is_card(Some(&id)));

        for other in [
            None,
            Some("note/abc"),
            Some("cursor-away-report/abc"),
            Some("native:abc"),
            Some("todo-question/"),
            Some("todo-question/todo-1"),
            Some("todo-question/todo-1/"),
            Some("todo-question//item-1"),
            Some("todo-question/todo-1/item-1/extra"),
        ] {
            assert!(parse(other).is_none(), "{other:?}");
            assert!(!is_card(other), "{other:?}");
        }
    }

    #[test]
    fn a_card_is_not_a_sign_of_life_of_any_agent_session() {
        let id = key("todo-1", "item-1");
        assert!(!marks_session_working(true, false, Some(&id)));
        assert!(marks_session_working(true, false, Some("native:abc")));
    }

    #[test]
    fn a_new_daemon_looks_once_and_later_only_when_the_file_changed() {
        let changes = Changes::default();
        assert!(changes.take());
        assert!(!changes.take());
        changes.mark();
        changes.mark();
        assert!(changes.take());
        assert!(!changes.take());
    }

    #[test]
    fn a_card_shows_the_question_its_options_and_the_todo_it_is_about() {
        let question = open(
            "Ship   the\nrelease",
            "Release now?",
            vec![AskedOption::new("Yes", true), AskedOption::new("No", false)],
        );
        let card = card_task(&question, Lang::En);

        assert_eq!(
            card.native_request_id.as_deref(),
            Some("todo-question/todo-1/item-1")
        );
        assert_eq!(card.message.text, "Todo: Ship the release");
        assert_eq!(card.questions.len(), 1);
        assert_eq!(card.questions[0].message, "Release now?");
        let options: Vec<_> = card.questions[0]
            .predefined_options
            .iter()
            .map(|option| (option.text.as_str(), option.recommended))
            .collect();
        assert_eq!(options, [("Yes", true), ("No", false)]);
        assert_eq!(card.source, "Todo question");
        assert_eq!(card.lang, "en");
        assert_eq!(card.project, PROJECT);
        assert_eq!(card.agent_kind.as_deref(), Some("cursor"));
        // Nobody waits for it: no session to mark working, no process to watch, no caller to answer.
        assert!(card.agent_session_id.is_none());
        assert!(card.agent_pid.is_none());
        assert_eq!(card.caller_pid, 0);
        assert!(!card.r#async && !card.from_mcp && !card.whats_next);
        // The person may type an answer next to the options, one choice at most.
        assert!(card.single && !card.select_only);
        assert!(card.record_history && !card.stop_confirmation);
        assert!(!card.is_markdown);

        let card = card_task(&question, Lang::Zh);
        assert_eq!(card.message.text, "待办: Ship the release");
        assert_eq!(card.source, "待办提问");
        assert_eq!(card.lang, "zh");
    }

    #[test]
    fn a_card_cuts_a_long_todo_and_names_no_agent_for_a_person_or_a_stranger() {
        let mut question = open(&"word ".repeat(200), "Which?", Vec::new());
        question.asked_by = Actor::Human;
        let card = card_task(&question, Lang::En);
        assert!(card.message.text.starts_with("Todo: word word"));
        assert_eq!(card.message.text.chars().count(), "Todo: ".len() + 300 + 1);
        assert!(card.message.text.ends_with('…'));
        assert_eq!(card.source, "Todo question");
        assert!(card.agent_kind.is_none());
        assert!(card.questions[0].predefined_options.is_empty());

        question.asked_by = Actor::Agent {
            agent_kind: "unknown".into(),
            session_id: None,
        };
        let card = card_task(&question, Lang::En);
        assert_eq!(card.source, "Todo question");
        assert!(card.agent_kind.is_none());
    }

    #[test]
    fn every_open_question_gets_one_card_and_a_card_whose_question_closed_is_withdrawn() {
        in_sandbox(|_| async {
            let dir = tempfile::tempdir().unwrap();
            let state = state(dir.path());
            let runtime = state.recovery.as_ref().unwrap();
            let (path, lock) = (dir.path().join("todos.json"), dir.path().join("todos.lock"));
            let first = add_at(&path, &lock, PROJECT, "first").unwrap().id;
            let second = add_at(&path, &lock, PROJECT, "second").unwrap().id;
            let q1 = ask_at(
                &path,
                &lock,
                PROJECT,
                &first,
                &agent(),
                "Ship it?",
                &yes_no(),
                1_000,
            )
            .unwrap()
            .item
            .id;
            let q2 = ask_at(
                &path,
                &lock,
                PROJECT,
                &second,
                &agent(),
                "Which one?",
                &[],
                2_000,
            )
            .unwrap()
            .item
            .id;
            let (key1, key2) = (key(&first, &q1), key(&second, &q2));
            let reconcile = || reconcile(&runtime.store, &state.registry, &path, Lang::En).unwrap();
            let effect = |key: &str| runtime.store.owned_call(key).unwrap().unwrap().effect;

            let pass = reconcile();
            assert_eq!(pass.announced, [key1.clone(), key2.clone()]);
            assert!(pass.withdrawn.is_empty());
            assert!(effect(&key1) == OwnedEffect::Waiting);
            let record = runtime.store.owned_call(&key1).unwrap().unwrap();
            let Some(Task::Ask(card)) = &record.task else {
                panic!("the card is kept before it is shown");
            };
            assert_eq!(card.native_request_id.as_deref(), Some(key1.as_str()));
            assert_eq!(card.questions[0].message, "Ship it?");
            assert_eq!(
                reconcile(),
                Pass::default(),
                "looking again changes nothing"
            );

            // Answered where the todo is edited: its card has nothing left to ask.
            let reply = Reply {
                selected: vec!["Yes".into()],
                text: None,
            };
            answer_at(
                &path,
                &lock,
                PROJECT,
                &first,
                &q1,
                &Actor::Human,
                &reply,
                3_000,
            )
            .unwrap();
            assert_eq!(reconcile().withdrawn, std::slice::from_ref(&key1));
            assert!(effect(&key1) == OwnedEffect::Cancelled);
            assert!(effect(&key2) == OwnedEffect::Waiting);
            assert_eq!(reconcile(), Pass::default());

            // The todo is finished: nobody waits for what it asked.
            take_at(&path, &lock, PROJECT, std::slice::from_ref(&second), 10);
            assert_eq!(reconcile().withdrawn, std::slice::from_ref(&key2));
            assert!(effect(&key2) == OwnedEffect::Cancelled);

            // Restoring the todo opens the question again, and it is asked again.
            assert!(restore_at(&path, &lock, PROJECT, &second));
            assert_eq!(reconcile().announced, std::slice::from_ref(&key2));
            assert!(effect(&key2) == OwnedEffect::Waiting);
            assert_eq!(reconcile(), Pass::default());
        });
    }

    #[test]
    fn nothing_is_announced_before_the_daemon_has_restored_what_it_kept() {
        in_sandbox(|_| async {
            let dir = tempfile::tempdir().unwrap();
            let state = state(dir.path());
            let runtime = state.recovery.as_ref().unwrap();
            let (path, lock) = (dir.path().join("todos.json"), dir.path().join("todos.lock"));
            let todo = add_at(&path, &lock, PROJECT, "ship it").unwrap().id;
            ask_at(
                &path,
                &lock,
                PROJECT,
                &todo,
                &agent(),
                "Release?",
                &yes_no(),
                1_000,
            )
            .unwrap();

            maintain_at(&state, &path).await.unwrap();
            assert!(runtime.store.owned_records(PREFIX).unwrap().is_empty());

            runtime.restore(&state).await.unwrap();
            maintain_at(&state, &path).await.unwrap();
            assert_eq!(runtime.store.owned_records(PREFIX).unwrap().len(), 1);
        });
    }

    #[test]
    fn the_card_that_is_kept_is_shown_as_a_question_with_its_options() {
        in_sandbox(|_| async {
            let dir = tempfile::tempdir().unwrap();
            let state = state(dir.path());
            let runtime = state.recovery.as_ref().unwrap();
            runtime.restore(&state).await.unwrap();
            let (path, lock) = (dir.path().join("todos.json"), dir.path().join("todos.lock"));
            let todo = add_at(&path, &lock, PROJECT, "ship it").unwrap().id;
            let question = ask_at(
                &path,
                &lock,
                PROJECT,
                &todo,
                &agent(),
                "Release?",
                &yes_no(),
                1_000,
            )
            .unwrap()
            .item
            .id;
            let key = key(&todo, &question);

            // This test has no popup and no IM to keep the card up (it is dropped, and kept again, as soon
            // as it is shown), so what is checked is what the surfaces would be given: the interaction the
            // daemon saved for the call the card was first kept under.
            reconcile(&runtime.store, &state.registry, &path, Lang::En).unwrap();
            let call = runtime.store.owned_call(&key).unwrap().unwrap().call.id;
            live_update::maintain_owned_asks(&state, PREFIX)
                .await
                .unwrap();
            let saved = runtime.store.request(&call).unwrap().unwrap();
            let show = saved.request.show.unwrap();
            let ask = show.interaction.ask().unwrap();
            assert_eq!(
                ask.todo_question,
                Some(TodoQuestionRef {
                    todo_id: todo,
                    item_id: question
                })
            );
            assert_eq!(ask.questions[0].message, "Release?");
            let options: Vec<_> = ask.questions[0]
                .predefined_options
                .iter()
                .map(|option| (option.text.as_str(), option.recommended))
                .collect();
            assert_eq!(options, [("Yes", true), ("No", false)]);
            assert!(!ask.r#async, "a card is a question, not a note");
        });
    }

    #[test]
    fn a_project_dev_instance_shows_the_card_it_keeps_without_a_dev_ask() {
        in_project_dev_sandbox(|| async {
            let dir = tempfile::tempdir().unwrap();
            let state = state(dir.path());
            let runtime = state.recovery.as_ref().unwrap();
            runtime.restore(&state).await.unwrap();
            let (path, lock) = (dir.path().join("todos.json"), dir.path().join("todos.lock"));
            let todo = add_at(&path, &lock, PROJECT, "ship it").unwrap().id;
            let question = ask_at(
                &path,
                &lock,
                PROJECT,
                &todo,
                &agent(),
                "Release?",
                &yes_no(),
                1_000,
            )
            .unwrap()
            .item
            .id;
            let key = key(&todo, &question);

            reconcile(&runtime.store, &state.registry, &path, Lang::En).unwrap();
            let call = runtime.store.owned_call(&key).unwrap().unwrap().call.id;
            live_update::maintain_owned_asks(&state, PREFIX)
                .await
                .unwrap();

            // The daemon raised the question and nobody sent it through `dev ask`: it is let in all the
            // same. This test has no surface to show it on, so the card ends for that reason, and not for
            // the rule that keeps Agents' bare questions out.
            let saved = runtime.store.request(&call).unwrap().unwrap();
            let reason = match saved.outcome {
                Some(Outcome::Ask(outcome)) => outcome.stderr.unwrap_or_default(),
                _ => String::new(),
            };
            assert!(!reason.contains("dev ask"), "{reason}");
        });
    }

    #[test]
    fn a_project_dev_instance_turns_away_an_agents_bare_question_whatever_its_call_says() {
        in_project_dev_sandbox(|| async {
            let dir = tempfile::tempdir().unwrap();
            let state = state(dir.path());
            let runtime = state.recovery.as_ref().unwrap();
            runtime.restore(&state).await.unwrap();
            let task = Task::Ask(Box::new(
                serde_json::from_value(serde_json::json!({
                    "message": {"text": "Release?"}, "questions": [], "isMarkdown": true,
                    "source": "Codex App", "lang": "en", "project": PROJECT
                }))
                .unwrap(),
            ));
            // The flag is only what the caller wrote: the daemon never made this call for a card.
            let mut call = crate::daemon::recovery::Call::new();
            call.daemon_owned = true;

            let events = runtime.submit(&call, task, &state).await.unwrap();
            let event = events.borrow().clone();
            let Some(crate::daemon::recovery::Event::Final {
                outcome: Outcome::Ask(outcome),
            }) = event
            else {
                panic!("the question was let in");
            };
            assert_eq!(
                outcome.stderr.as_deref(),
                Some("Dev questions require dev ask or an isolated test profile")
            );
            assert_eq!(outcome.exit_code, 1);
        });
    }

    #[test]
    fn a_card_is_answered_onto_the_thread_or_put_aside() {
        in_sandbox(|home| async move {
            let state = state(&home);
            let (path, lock) = (crate::todos::todos_file(), crate::todos::todos_lock());
            let todo = add_at(&path, &lock, PROJECT, "ship it").unwrap().id;
            let answered = ask_at(
                &path,
                &lock,
                PROJECT,
                &todo,
                &agent(),
                "Release?",
                &yes_no(),
                1_000,
            )
            .unwrap()
            .item
            .id;
            let aside = ask_at(
                &path,
                &lock,
                PROJECT,
                &todo,
                &agent(),
                "Which channel?",
                &[],
                2_000,
            )
            .unwrap()
            .item
            .id;

            // The registry holds a card while it is shown.
            let mut cards = crate::todos::open_questions_at(&path)
                .iter()
                .map(|question| state.registry.create(card_task(question, Lang::En), None))
                .collect::<Vec<_>>();
            let (second, mut second_outcome) = cards.pop().unwrap();
            let (first, mut first_outcome) = cards.pop().unwrap();
            assert!(first.held, "no caller waits for a card");
            assert_eq!(state.registry.active_count(), 0);
            assert_eq!(
                first.request().todo_question,
                Some(TodoQuestionRef {
                    todo_id: todo.clone(),
                    item_id: answered.clone()
                })
            );
            assert_eq!(first.request().questions[0].message, "Release?");

            // Whoever answers the card, the answer is the person's and lands on the thread.
            assert!(first
                .coordinator
                .try_submit(sent(&["Yes"], Some("after lunch"))));
            tokio::time::timeout(Duration::from_secs(10), first_outcome.recv())
                .await
                .expect("the card is finished")
                .unwrap();
            let (by, selected, text) = answer_on_thread(&path, &todo, &answered).unwrap();
            assert_eq!(by, Actor::Human);
            assert_eq!(selected, vec!["Yes".to_string()]);
            assert_eq!(text.as_deref(), Some("after lunch"));
            // The first answer stands, whichever surface gave a second one.
            assert!(!first.coordinator.try_submit(sent(&["No"], None)));

            // Putting the other card aside answers nothing: the question stays open on the todo.
            assert!(second
                .coordinator
                .try_submit(ChannelResult::cancel("popup")));
            tokio::time::timeout(Duration::from_secs(10), second_outcome.recv())
                .await
                .expect("the card is finished")
                .unwrap();
            let open: Vec<_> = crate::todos::open_questions_at(&path)
                .into_iter()
                .map(|question| question.item_id)
                .collect();
            assert_eq!(open, std::slice::from_ref(&aside));
            assert!(answer_on_thread(&path, &todo, &aside).is_none());

            // The answered card is a reply like any other; the card put aside is not.
            let history = std::fs::read_to_string(crate::paths::history_file()).unwrap();
            assert_eq!(history.lines().count(), 1, "{history}");
            assert!(history.contains("Release?") && !history.contains("Which channel?"));
        });
    }
}
