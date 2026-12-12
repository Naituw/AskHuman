//! Durable operation receipts. Only a caller's explicit resubmission can resume creation.
use super::{build_input_items, runtime, save, Bridge, CreateTransport, Operation};
use crate::agents::model_catalog::ModelChoice;
use serde_json::{json, Value};
use std::{path::PathBuf, sync::Arc, time::Duration};

pub(super) type Navigation = (String, String, Option<PathBuf>);

pub(crate) use runtime::ThreadRename;

/// Why a Codex thread could not be named.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RenameFailure {
    /// There is no Codex Desktop app (or its runtime or data) to name the thread with.
    Unavailable(String),
    /// The runtime was there and the call did not go through.
    Failed(String),
}

/// Name an existing Codex thread with the Desktop app's own runtime. Blocking: it starts an
/// app-server process and waits for it.
pub(crate) fn rename_thread(
    config: &super::Config,
    thread_id: &str,
    name: &str,
) -> Result<ThreadRename, RenameFailure> {
    let installation = runtime::detect(config).map_err(RenameFailure::Unavailable)?;
    runtime::rename_thread(&installation, thread_id, name).map_err(RenameFailure::Failed)
}

/// A phone must retain its message identity whenever native submission may have happened.
/// A missing receipt is safe only because submission always persists `unknown` first.
pub(crate) fn outcome_unknown(id: &str) -> bool {
    receipt_outcome_unknown(
        &crate::paths::state_dir()
            .join("codex-desktop-actions")
            .join(format!("{id}.json")),
    )
}

fn receipt_outcome_unknown(path: &std::path::Path) -> bool {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
            .ok()
            .is_none_or(|value| !matches!(value["status"].as_str(), Some("prepared" | "rejected"))),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

pub(super) struct Action {
    path: PathBuf,
    pub value: Value,
}

impl Action {
    pub fn load(path: PathBuf, input: Value) -> Result<Self, String> {
        let value = if path.exists() {
            serde_json::from_slice::<Value>(&std::fs::read(&path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?
        } else {
            json!({"input":input,"status":"prepared"})
        };
        if value["input"] != input {
            return Err("An operation ID cannot be reused for different content".into());
        }
        Ok(Self { path, value })
    }

    pub fn receipt(&self) -> Result<Option<Value>, String> {
        match self.value["status"].as_str() {
            Some("accepted") if self.transport() == Some(CreateTransport::Queue) => {
                Ok(Some(self.queue_receipt()))
            }
            Some("accepted") => Ok(Some(self.value.clone())),
            Some("prepared" | "rejected")
                if self.session_id().is_none()
                    || self.transport() == Some(CreateTransport::Queue) =>
            {
                Ok(None)
            }
            Some("created") if self.session_id().is_some() => Ok(None),
            Some("queued") if self.transport() == Some(CreateTransport::Queue) => Ok(None),
            Some("unknown")
                if self.value["stage"] == "enqueueing"
                    && self.transport() == Some(CreateTransport::Queue) =>
            {
                Ok(None)
            }
            // Old unknown records remain unknown even when an ID is available.
            _ => Err(self.describe("Operation outcome is unknown")),
        }
    }

    pub fn session_id(&self) -> Option<&str> {
        self.value["sessionId"].as_str()
    }

    pub fn transport(&self) -> Option<CreateTransport> {
        match self.value["transport"].as_str() {
            Some("queue") => Some(CreateTransport::Queue),
            Some("legacy-ipc") => Some(CreateTransport::LegacyIpc),
            // Old created receipts can only be resumed on the legacy transport.
            None if self.session_id().is_some() => Some(CreateTransport::LegacyIpc),
            _ => None,
        }
    }

    pub fn enqueuing_or_later(&self) -> bool {
        matches!(
            self.value["stage"].as_str(),
            Some("enqueueing" | "queued" | "opened")
        )
    }

    pub fn model_settings(&self) -> Result<Option<runtime::ModelSettings>, String> {
        self.value
            .get("modelSettings")
            .map(|value| {
                serde_json::from_value(value.clone())
                    .map_err(|e| format!("Invalid saved Codex model settings: {e}"))
            })
            .transpose()
    }

    pub fn persist(&self) -> Result<(), String> {
        save(&self.path, &self.value)
    }

    pub fn describe(&self, error: &str) -> String {
        let guidance = match self.value["status"].as_str() {
            Some("rejected" | "prepared") => "No task was submitted. You can retry this operation.",
            Some("created") => "The chat was created, but no task was submitted. Retry this operation to continue in the same chat.",
            Some("queued") => "The message is queued in the original chat. Open that chat to continue.",
            _ => "Inspect the original chat before sending another request; the outcome is unknown.",
        };
        let session = self
            .session_id()
            .or_else(|| self.value["failure"]["sessionId"].as_str());
        format!(
            "{error}\nOperation: {}{}\n{guidance}",
            self.value["input"]["id"].as_str().unwrap_or_default(),
            session
                .map(|id| format!("\nSession: {id}"))
                .unwrap_or_default()
        )
    }

    pub fn fail_before_submit(&mut self, stage: &str, error: &str) -> String {
        self.value["status"] = json!(if self.session_id().is_some()
            && self.transport() != Some(CreateTransport::Queue)
        {
            "created"
        } else {
            "rejected"
        });
        if self.transport() == Some(CreateTransport::Queue) {
            self.value["stage"] = json!(stage);
        }
        self.value["failure"] = json!({"stage":stage,"message":error});
        match self.persist() {
            Ok(()) => self.describe(error),
            Err(save_error) => self.describe(&format!(
                "{error}\nCould not save operation state: {save_error}"
            )),
        }
    }

    /// `choice` is part of the operation's input, so a retry of the same operation ID always
    /// brings the same one.
    pub fn ensure_thread(
        &mut self,
        installation: &runtime::Installation,
        cwd: &str,
        yolo: bool,
        choice: &ModelChoice,
    ) -> Result<String, String> {
        self.ensure_thread_with(|existing, settings, on_created| match existing {
            Some(id) => {
                runtime::finish_creation(installation, cwd, id, choice, settings, on_created)
            }
            None => runtime::create(installation, cwd, yolo, choice, on_created),
        })
    }

    fn ensure_thread_with(
        &mut self,
        run: impl FnOnce(
            Option<&str>,
            Option<&runtime::ModelSettings>,
            &mut dyn FnMut(&str, &runtime::ModelSettings) -> Result<(), String>,
        ) -> Result<String, runtime::CreationError>,
    ) -> Result<String, String> {
        self.prepare_thread_with(|existing, settings, on_created| {
            run(existing, settings, &mut |id, settings| {
                on_created(id, settings, None)
            })
            .map(|id| (id, None))
        })
    }

    fn materialize_thread(
        &mut self,
        installation: &runtime::Installation,
        cwd: &str,
        yolo: bool,
        choice: &ModelChoice,
        title: &str,
    ) -> Result<String, String> {
        self.prepare_thread_with(|existing, settings, on_created| match existing {
            Some(id) => runtime::finish_materialize(
                installation,
                cwd,
                id,
                yolo,
                choice,
                settings,
                on_created,
            ),
            None => {
                runtime::create_and_materialize(installation, cwd, yolo, choice, title, on_created)
            }
        })
    }

    fn prepare_thread_with(
        &mut self,
        run: impl FnOnce(
            Option<&str>,
            Option<&runtime::ModelSettings>,
            &mut runtime::OnThreadCreated<'_>,
        ) -> Result<(String, Option<String>), runtime::CreationError>,
    ) -> Result<String, String> {
        let existing = self.session_id().map(str::to_owned);
        let settings = self.model_settings()?;
        if self.value["runtimeReady"] == true && settings.is_some() {
            if let Some(id) = existing {
                return Ok(id);
            }
        }
        if existing.is_none() {
            self.value["status"] = json!("unknown");
            self.value["stage"] = json!("creating");
            self.persist()?;
        }
        let result = run(
            existing.as_deref(),
            settings.as_ref(),
            &mut |id, settings, path| {
                self.value["sessionId"] = json!(id);
                self.value["modelSettings"] = json!(settings);
                if let Some(path) = path {
                    self.value["rolloutPath"] = json!(path);
                }
                self.value["status"] = json!("created");
                self.value["stage"] = json!("prepare-thread");
                self.persist()
            },
        );
        match result {
            Ok((id, path)) => {
                self.value["sessionId"] = json!(id);
                if let Some(path) = path {
                    self.value["rolloutPath"] = json!(path);
                }
                self.value["status"] = json!("created");
                self.value["runtimeReady"] = json!(true);
                self.value["stage"] = json!(if self.transport() == Some(CreateTransport::Queue) {
                    "materialized"
                } else {
                    "activate"
                });
                self.value.as_object_mut().unwrap().remove("failure");
                self.persist()?;
                Ok(id)
            }
            Err(error) => {
                self.value["status"] = json!(error.outcome);
                self.value["failure"] = json!(error);
                // A failed ID write may leave the previous unknown record on disk. Keep
                // its diagnostic ID, but never treat that write failure as resumable.
                if error.outcome == runtime::CreationOutcome::Unknown {
                    self.value.as_object_mut().unwrap().remove("sessionId");
                }
                match self.persist() {
                    Ok(()) => Err(self.describe(&error.message)),
                    Err(save_error) => Err(self.describe(&format!(
                        "{}\nCould not save operation state: {save_error}",
                        error.message
                    ))),
                }
            }
        }
    }

    pub fn submitting(&mut self, session_id: &str, method: &str) -> Result<(), String> {
        self.value["sessionId"] = json!(session_id);
        self.value["status"] = json!("unknown");
        self.value["stage"] = json!(method);
        self.value.as_object_mut().unwrap().remove("failure");
        self.persist()
    }

    pub fn accepted(&mut self) -> Result<Value, String> {
        self.value["status"] = json!("accepted");
        self.value["stage"] = json!("accepted");
        self.persist().map_err(|e| format!("The App accepted the operation, but its receipt could not be saved: {e}. Check the original chat before retrying."))?;
        Ok(self.value.clone())
    }

    pub async fn submit<F: std::future::Future<Output = Result<Value, String>>>(
        &mut self,
        session_id: &str,
        method: &str,
        send: impl FnOnce() -> F,
    ) -> Result<Value, String> {
        if let Some(receipt) = self.receipt()? {
            return Ok(receipt);
        }
        self.submitting(session_id, method)?;
        if let Err(error) = send().await {
            self.value["failure"] = json!({"stage":"submit","method":method,"message":error});
            let _ = self.persist();
            return Err(self.describe(&error));
        }
        self.accepted()
    }

    fn queued(&mut self, submission_id: String) -> Result<(), String> {
        self.value["queuedSubmissionId"] = json!(submission_id);
        self.value["status"] = json!("queued");
        self.value["stage"] = json!("queued");
        self.persist()
    }

    fn queue_accepted(&mut self) -> Result<Value, String> {
        self.value["status"] = json!("accepted");
        self.value["stage"] = json!("done");
        if self.value["opened"].is_null() {
            self.value["opened"] = json!(false);
        }
        self.persist()?;
        Ok(self.queue_receipt())
    }

    fn queue_receipt(&self) -> Value {
        let mut receipt = json!({
            "status": self.value["status"],
            "sessionId": self.value["sessionId"],
            "transport": self.value["transport"],
            "opened": self.value["opened"],
        });
        if let Some(id) = self.value["queuedSubmissionId"].as_str() {
            receipt["queuedSubmissionId"] = json!(id);
        }
        receipt
    }

    async fn ensure_enqueued(
        &mut self,
        installation: &runtime::Installation,
        nav: &Navigation,
        input: Vec<Value>,
    ) -> Result<Option<Value>, String> {
        if self.value["queuedSubmissionId"].is_string() {
            return Ok(None);
        }
        let enqueue_error = if self.value["stage"] == "enqueueing" {
            "Codex queue submission could not be confirmed".into()
        } else {
            self.submitting(&nav.0, "enqueueing")?;
            let (installation, thread_id, client_id) =
                (installation.clone(), nav.0.clone(), nav.1.clone());
            match tokio::task::spawn_blocking(move || {
                runtime::enqueue_message(&installation, &thread_id, &client_id, &input)
            })
            .await
            {
                Ok(Ok(submission)) => {
                    self.queued(submission)?;
                    return Ok(None);
                }
                Ok(Err(error)) => error,
                Err(error) => format!("Codex queue helper failed: {error}"),
            }
        };

        let (home, nav) = (installation.home.clone(), nav.clone());
        let (queued, accepted) = tokio::task::spawn_blocking(move || {
            let queued = runtime::find_queued_submission(&home, &nav.0, &nav.1);
            (queued, rollout_matches(&nav))
        })
        .await
        .map_err(|e| self.describe(&e.to_string()))?;
        if let Ok(Some(submission)) = &queued {
            self.queued(submission.clone())?;
        }
        if accepted {
            return self.queue_accepted().map(Some);
        }
        match queued {
            Ok(Some(_)) => Ok(None),
            Ok(None) if runtime::enqueue_rejected(&enqueue_error) => {
                Err(self.fail_before_submit("queue-rejected", &enqueue_error))
            }
            Ok(None) => Err(self.describe(&enqueue_error)),
            Err(error) => Err(self.describe(&format!(
                "{enqueue_error}\nCould not read the Codex queue: {error}"
            ))),
        }
    }
}

impl Bridge {
    pub(super) async fn execute_queue_create(
        &self,
        mut action: Action,
        installation: runtime::Installation,
        op: Operation,
    ) -> Result<Value, String> {
        let Operation::Create {
            cwd,
            text,
            files,
            permission,
            id,
            model,
            effort,
            speed,
            skills,
        } = op
        else {
            unreachable!();
        };
        let (thread_id, input) = if action.enqueuing_or_later() {
            let thread_id = action.session_id().ok_or("Missing queued thread ID")?;
            (thread_id.to_owned(), Vec::new())
        } else {
            let input = build_input_items(&text, &files, &skills)
                .map_err(|e| action.fail_before_submit("prepare-submit", &e))?;
            let title = runtime::initial_title(&text, &files);
            let creator = installation.clone();
            let choice = ModelChoice {
                speed,
                ..ModelChoice::new(model, effort)
            };
            let (updated, thread_id) = tokio::task::spawn_blocking(move || {
                let thread_id = action.materialize_thread(
                    &creator,
                    &cwd,
                    permission == "yolo",
                    &choice,
                    &title,
                )?;
                Ok::<_, String>((action, thread_id))
            })
            .await
            .map_err(|e| {
                format!("Creation helper failed: {e}. Check the operation receipt before retrying.")
            })??;
            action = updated;
            (thread_id, input)
        };
        self.handoff_queue(
            action,
            installation,
            thread_id,
            id,
            input,
            false,
            runtime::open,
        )
        .await
    }

    pub(super) async fn execute_queue_send(
        &self,
        mut action: Action,
        installation: runtime::Installation,
        op: Operation,
    ) -> Result<Value, String> {
        let Operation::Send {
            session_id,
            text,
            files,
            id,
        } = op
        else {
            unreachable!();
        };
        let input = if action.enqueuing_or_later() {
            Vec::new()
        } else {
            if uuid::Uuid::parse_str(&session_id).is_err()
                || !runtime::is_desktop_thread(&installation.home, &session_id)
            {
                return Err(action.fail_before_submit(
                    "prepare-submit",
                    "This chat is not an available Codex Desktop thread",
                ));
            }
            build_input_items(&text, &files, &[])
                .map_err(|e| action.fail_before_submit("prepare-submit", &e))?
        };
        self.handoff_queue(
            action,
            installation,
            session_id,
            id,
            input,
            true,
            runtime::open,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn handoff_queue(
        &self,
        mut action: Action,
        installation: runtime::Installation,
        thread_id: String,
        client_id: String,
        input: Vec<Value>,
        idle_send: bool,
        open: impl FnOnce(&runtime::Installation, Option<&str>) -> Result<(), String> + Send + 'static,
    ) -> Result<Value, String> {
        let rollout_path = action.value["rolloutPath"]
            .as_str()
            .map(PathBuf::from)
            .or_else(|| runtime::thread_rollout_path(&installation.home, &thread_id));
        let nav = (thread_id, client_id, rollout_path);
        if let Some(receipt) = action.ensure_enqueued(&installation, &nav, input).await? {
            return Ok(receipt);
        }
        let already_accepted = {
            let nav = nav.clone();
            tokio::task::spawn_blocking(move || rollout_matches(&nav))
                .await
                .map_err(|e| action.describe(&e.to_string()))?
        };
        if already_accepted {
            return action.queue_accepted();
        }
        {
            let _gate = self.nav_gate.lock().await;
            if idle_send && runtime::thread_writer_locked(&installation.home, &nav.0) {
                action.value["opened"] = json!(false);
                action.persist()?;
                return Ok(action.queue_receipt());
            }
            let previous = self.last_nav_thread.lock().unwrap().clone();
            if let Some(previous) = previous.filter(|prev| prev.0 != nav.0) {
                let home = installation.home.clone();
                let previous_settled = wait_for_handoff(Duration::from_secs(5), move || {
                    runtime::thread_writer_locked(&home, &previous.0) || rollout_matches(&previous)
                })
                .await
                .map_err(|e| action.describe(&e))?;
                if !previous_settled {
                    // Do not overwrite Desktop's single pending deep link while a previous cold
                    // start is still loading; the message is already durably queued on disk.
                    action.value["opened"] = json!(false);
                    action.persist()?;
                    return Ok(action.queue_receipt());
                }
            }
            if runtime::thread_writer_locked(&installation.home, &nav.0) {
                if idle_send {
                    action.value["opened"] = json!(false);
                    action.persist()?;
                    return Ok(action.queue_receipt());
                }
            } else {
                let thread_id = nav.0.clone();
                tokio::task::spawn_blocking(move || open(&installation, Some(&thread_id)))
                    .await
                    .map_err(|e| action.describe(&e.to_string()))?
                    .map_err(|e| action.describe(&e))?;
                *self.last_nav_thread.lock().unwrap() = Some(nav.clone());
                action.value["opened"] = json!(true);
                action.value["stage"] = json!("opened");
                action.persist()?;
            }
        }
        if wait_for_handoff(Duration::from_secs(3), move || rollout_matches(&nav))
            .await
            .map_err(|e| action.describe(&e))?
        {
            return action.queue_accepted();
        }
        Ok(action.queue_receipt())
    }
}

fn rollout_matches((_, client_id, path): &Navigation) -> bool {
    path.as_deref()
        .is_some_and(|path| runtime::rollout_has_client_message(path, client_id))
}

async fn wait_for_handoff(
    timeout: Duration,
    check: impl Fn() -> bool + Send + Sync + 'static,
) -> Result<bool, String> {
    let check = Arc::new(check);
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let check = check.clone();
        if tokio::task::spawn_blocking(move || check())
            .await
            .map_err(|e| e.to_string())?
        {
            return Ok(true);
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(false);
        }
        tokio::time::sleep_until(
            (tokio::time::Instant::now() + Duration::from_millis(250)).min(deadline),
        )
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime::{CreationError, CreationOutcome};
    #[cfg(unix)]
    use std::path::Path;

    #[cfg(unix)]
    fn append_rollout(path: &Path, client: &str) {
        use std::io::Write;
        let mut rollout = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        writeln!(
            rollout,
            "{}",
            json!({
                "type":"event_msg",
                "payload":{"type":"item_completed","item":{"type":"UserMessage","client_id":client}}
            })
        )
        .unwrap();
    }

    #[cfg(unix)]
    #[tokio::test(start_paused = true)]
    async fn queue_create_reconciles_a_lost_add_reply_without_enqueuing_twice() {
        use runtime::tests::{fake_runtime, trace};

        for recovered_from in ["queue", "rollout", "neither"] {
            let fault = if recovered_from == "queue" {
                "queue-write-drop"
            } else {
                "queue-drop"
            };
            let (dir, installation) = fake_runtime(fault);
            let receipt_path = dir.path().join("action.json");
            let mut action = Action::load(receipt_path.clone(), input()).unwrap();
            action.value["transport"] = json!("queue");
            let thread_id = action
                .materialize_thread(
                    &installation,
                    dir.path().to_str().unwrap(),
                    false,
                    &ModelChoice::default(),
                    "Task",
                )
                .unwrap();
            assert_eq!(action.value["stage"], "materialized");
            let nav = (
                thread_id.clone(),
                "operation".into(),
                Some(dir.path().join("rollout.jsonl")),
            );
            let items = build_input_items("task", &[], &[]).unwrap();
            let first = action
                .ensure_enqueued(&installation, &nav, items.clone())
                .await;
            assert_eq!(first.is_ok(), recovered_from == "queue");
            if recovered_from == "queue" {
                // The next process may see only the pre-RPC record if the receipt write was lost.
                action.value["status"] = json!("unknown");
                action.value["stage"] = json!("enqueueing");
                action
                    .value
                    .as_object_mut()
                    .unwrap()
                    .remove("queuedSubmissionId");
                action.persist().unwrap();
            } else if recovered_from == "rollout" {
                append_rollout(nav.2.as_ref().unwrap(), &nav.1);
            }

            let mut retry = Action::load(receipt_path.clone(), input()).unwrap();
            assert!(retry.receipt().unwrap().is_none());
            let result = retry.ensure_enqueued(&installation, &nav, items).await;
            match recovered_from {
                "queue" => {
                    assert!(result.unwrap().is_none());
                    assert_eq!(retry.value["status"], "queued");
                    assert_eq!(retry.value["queuedSubmissionId"], "queued-item");
                    let duplicate = Action::load(receipt_path, input()).unwrap();
                    let opened_path = nav.2.clone().unwrap();
                    let receipt = super::super::tests::bridge()
                        .handoff_queue(
                            duplicate,
                            installation,
                            thread_id,
                            nav.1.clone(),
                            Vec::new(),
                            false,
                            move |_, _| {
                                append_rollout(&opened_path, "operation");
                                Ok(())
                            },
                        )
                        .await
                        .unwrap();
                    assert_eq!(receipt["status"], "accepted");
                    assert_eq!(receipt["opened"], true);
                    assert_eq!(receipt["queuedSubmissionId"], "queued-item");
                }
                "rollout" => {
                    let receipt = result.unwrap().unwrap();
                    assert_eq!(receipt["status"], "accepted");
                    assert_eq!(retry.value["stage"], "done");
                    assert_eq!(receipt["sessionId"], thread_id);
                    assert!(Action::load(receipt_path, input())
                        .unwrap()
                        .receipt()
                        .unwrap()
                        .is_some());
                }
                _ => {
                    assert!(result.unwrap_err().contains("Inspect the original chat"));
                    assert_eq!(retry.value["status"], "unknown");
                    assert_eq!(retry.value["stage"], "enqueueing");
                }
            }
            let calls = trace(&dir);
            for method in ["thread/start", "thread/name/set", "thread/queue/add"] {
                assert_eq!(
                    calls.iter().filter(|call| call["method"] == method).count(),
                    1,
                    "{recovered_from}: {method}"
                );
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn queue_rejection_keeps_the_created_thread_safe_to_retry() {
        let (dir, installation) = runtime::tests::fake_runtime("queue-reject");
        let path = dir.path().join("action.json");
        let mut action = Action::load(path.clone(), input()).unwrap();
        action.value["transport"] = json!("queue");
        action.value["runtimeReady"] = json!(true);
        action.value["modelSettings"] = json!(settings());
        let nav = ("thread".into(), "operation".into(), None);
        let failure = action
            .ensure_enqueued(&installation, &nav, Vec::new())
            .await
            .unwrap_err();
        assert!(failure.contains("No task was submitted"));
        let mut saved = Action::load(path.clone(), input()).unwrap();
        assert_eq!(saved.value["status"], "rejected");
        assert!(!receipt_outcome_unknown(&path));
        assert!(saved.receipt().unwrap().is_none());
        assert_eq!(
            saved
                .materialize_thread(
                    &installation,
                    dir.path().to_str().unwrap(),
                    false,
                    &ModelChoice::default(),
                    "Task"
                )
                .unwrap(),
            "thread"
        );
    }

    #[cfg(unix)]
    #[tokio::test(start_paused = true)]
    async fn idle_queue_send_only_opens_an_unloaded_chat() {
        let (dir, installation) = runtime::tests::fake_runtime("success");
        let thread_id = "10000000-0000-4000-8000-000000000001";
        let client_id = "operation";
        let locks = dir.path().join("thread-writer-locks");
        std::fs::create_dir(&locks).unwrap();
        let lock = std::fs::File::create(locks.join(format!("{thread_id}.lock"))).unwrap();
        lock.lock().unwrap();
        assert!(runtime::thread_writer_locked(dir.path(), thread_id));
        let path = dir.path().join("action.json");
        let input = json!({"op":"send","id":client_id,"sessionId":thread_id,"text":"follow-up"});
        let mut action = Action::load(path.clone(), input.clone()).unwrap();
        action.value["transport"] = json!("queue");
        let rollout = dir.path().join("rollout.jsonl");
        action.value["rolloutPath"] = json!(rollout);
        let bridge = super::super::tests::bridge();
        let receipt = bridge
            .handoff_queue(
                action,
                installation.clone(),
                thread_id.into(),
                client_id.into(),
                build_input_items("follow-up", &[], &[]).unwrap(),
                true,
                |_, _| panic!("a loaded thread must not steal focus"),
            )
            .await
            .unwrap();
        assert_eq!(receipt["status"], "queued");
        assert_eq!(receipt["opened"], false);
        assert_eq!(receipt["queuedSubmissionId"], "queued-item");
        assert!(bridge.last_nav_thread.lock().unwrap().is_none());

        // Closing the file is not enough: a process another test is spawning holds a copy of the
        // descriptor until it execs, and a `flock` stays held while any copy is open. An explicit
        // unlock releases it for every copy.
        lock.unlock().unwrap();
        drop(lock);
        assert!(!runtime::thread_writer_locked(dir.path(), thread_id));
        let retry = Action::load(path, input).unwrap();
        let receipt = bridge
            .handoff_queue(
                retry,
                installation,
                thread_id.into(),
                client_id.into(),
                Vec::new(),
                true,
                move |_, target| {
                    assert_eq!(target, Some(thread_id));
                    append_rollout(&rollout, client_id);
                    Ok(())
                },
            )
            .await
            .unwrap();
        assert_eq!(receipt["status"], "accepted");
        assert_eq!(receipt["opened"], true);
        assert_eq!(receipt["queuedSubmissionId"], "queued-item");
        assert_eq!(
            runtime::tests::trace(&dir)
                .iter()
                .filter(|call| call["method"] == "thread/queue/add")
                .count(),
            1
        );
    }

    #[cfg(unix)]
    #[tokio::test(start_paused = true)]
    async fn queue_navigation_waits_for_the_previous_open_and_reports_uncorrelated_work_as_queued()
    {
        let (dir, installation) = runtime::tests::fake_runtime("success");
        let previous_rollout = dir.path().join("previous.jsonl");
        let bridge = super::super::tests::bridge();
        *bridge.last_nav_thread.lock().unwrap() = Some((
            "previous-thread".into(),
            "previous-client".into(),
            Some(previous_rollout.clone()),
        ));
        let mark_previous = previous_rollout.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            append_rollout(&mark_previous, "previous-client");
        });
        let mut action = Action::load(dir.path().join("next.json"), input()).unwrap();
        action.value["transport"] = json!("queue");
        action.submitting("next-thread", "enqueueing").unwrap();
        action.queued("next-submission".into()).unwrap();

        let receipt = bridge
            .handoff_queue(
                action,
                installation,
                "next-thread".into(),
                "next-client".into(),
                Vec::new(),
                false,
                move |_, id| {
                    assert_eq!(id, Some("next-thread"));
                    assert!(runtime::rollout_has_client_message(
                        &previous_rollout,
                        "previous-client"
                    ));
                    Ok(())
                },
            )
            .await
            .unwrap();
        assert_eq!(
            receipt,
            json!({
                "status":"queued","sessionId":"next-thread","transport":"queue","opened":true,
                "queuedSubmissionId":"next-submission"
            })
        );
        assert_eq!(
            bridge.last_nav_thread.lock().unwrap().as_ref().unwrap().0,
            "next-thread"
        );
    }

    #[cfg(unix)]
    #[tokio::test(start_paused = true)]
    async fn slow_cold_start_does_not_overwrite_previous_deep_link() {
        let (dir, installation) = runtime::tests::fake_runtime("success");
        let bridge = super::super::tests::bridge();
        *bridge.last_nav_thread.lock().unwrap() = Some((
            "first-thread".into(),
            "first-client".into(),
            Some(dir.path().join("first.jsonl")),
        ));
        let mut action = Action::load(dir.path().join("second.json"), input()).unwrap();
        action.value["transport"] = json!("queue");
        action.submitting("second-thread", "enqueueing").unwrap();
        action.queued("second-submission".into()).unwrap();

        let receipt = bridge
            .handoff_queue(
                action,
                installation,
                "second-thread".into(),
                "second-client".into(),
                Vec::new(),
                false,
                |_, _| panic!("must not overwrite an unsettled cold-start deep link"),
            )
            .await
            .unwrap();
        assert_eq!(
            receipt,
            json!({
                "status":"queued","sessionId":"second-thread","transport":"queue","opened":false,
                "queuedSubmissionId":"second-submission"
            })
        );
        assert_eq!(
            bridge.last_nav_thread.lock().unwrap().as_ref().unwrap().0,
            "first-thread"
        );
    }

    #[test]
    fn a_phone_releases_its_message_id_only_when_submission_cannot_have_happened() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("receipt.json");
        assert!(!receipt_outcome_unknown(&path));
        for (status, unknown) in [
            ("prepared", false),
            ("rejected", false),
            ("unknown", true),
            ("accepted", true),
            ("other", true),
        ] {
            save(&path, &json!({"status":status})).unwrap();
            assert_eq!(receipt_outcome_unknown(&path), unknown, "{status}");
        }
        std::fs::write(&path, b"broken").unwrap();
        assert!(receipt_outcome_unknown(&path));
    }

    fn input() -> Value {
        json!({"op":"create","id":"operation","text":"task"})
    }
    fn settings() -> runtime::ModelSettings {
        runtime::ModelSettings {
            speed: None,
            model: "configured-model".into(),
            reasoning_effort: "max".into(),
        }
    }
    fn error(outcome: CreationOutcome, id: Option<&str>) -> CreationError {
        CreationError {
            message: "injected error".into(),
            stage: "response".into(),
            method: Some("thread/start".into()),
            code: Some(-32602),
            session_id: id.map(str::to_owned),
            outcome,
        }
    }

    #[test]
    fn rejected_retry_and_created_resume_never_duplicate_a_thread_or_first_message() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("op.json");
        let mut action = Action::load(path.clone(), input()).unwrap();
        let mut starts = 0;
        action
            .ensure_thread_with(|id, _, _| {
                assert!(id.is_none());
                starts += 1;
                Err(error(CreationOutcome::Rejected, None))
            })
            .unwrap_err();
        assert_eq!(action.value["status"], "rejected");
        let mut action = Action::load(path.clone(), input()).unwrap();
        assert!(action.receipt().unwrap().is_none());
        action
            .ensure_thread_with(|id, _, created| {
                assert!(id.is_none());
                starts += 1;
                created("thread", &settings()).unwrap();
                Err(error(CreationOutcome::Created, Some("thread")))
            })
            .unwrap_err();
        let mut action = Action::load(path.clone(), input()).unwrap();
        assert_eq!(action.value["status"], "created");
        action
            .ensure_thread_with(|id, saved, _| {
                assert_eq!(id, Some("thread"));
                assert_eq!(saved, Some(&settings()));
                Ok("thread".into())
            })
            .unwrap();
        action.fail_before_submit("activate", "App not ready");
        let mut action = Action::load(path.clone(), input()).unwrap();
        action
            .ensure_thread_with(|_, _, _| {
                panic!("runtime must not run again after activation failed")
            })
            .unwrap();
        action
            .submitting("thread", "thread-follower-start-turn")
            .unwrap();
        // Lost acknowledgment cannot cause either a new thread or a repeated message.
        assert!(Action::load(path.clone(), input())
            .unwrap()
            .receipt()
            .is_err());
        action.accepted().unwrap();
        let duplicate = Action::load(path.clone(), input())
            .unwrap()
            .receipt()
            .unwrap()
            .unwrap();
        assert_eq!(duplicate["sessionId"], "thread");
        assert_eq!(starts, 2);
        assert!(Action::load(path, json!({"different":"content"})).is_err());
    }

    #[test]
    fn a_retry_cannot_change_the_model_picked_for_an_operation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("op.json");
        let picked =
            |model: &str| json!({"op":"create","id":"operation","text":"task","model":model});
        Action::load(path.clone(), picked("model-a"))
            .unwrap()
            .persist()
            .unwrap();
        assert!(Action::load(path.clone(), picked("model-b")).is_err());
        assert!(Action::load(path.clone(), input()).is_err());
        assert!(Action::load(path, picked("model-a")).is_ok());
    }

    #[test]
    fn historical_unknown_and_id_persistence_failure_remain_blocked() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("op.json");
        for id in [Value::Null, json!("thread")] {
            save(
                &path,
                &json!({"input":input(),"status":"unknown","sessionId":id}),
            )
            .unwrap();
            let action = Action::load(path.clone(), input()).unwrap();
            assert!(action.receipt().is_err());
        }
        std::fs::remove_file(&path).unwrap();
        let mut action = Action::load(path.clone(), input()).unwrap();
        action
            .ensure_thread_with(|_, _, created| {
                created("thread", &settings()).unwrap();
                Err(error(CreationOutcome::Unknown, Some("thread")))
            })
            .unwrap_err();
        assert_eq!(action.value["failure"]["sessionId"], "thread");
        assert!(Action::load(path, input()).unwrap().receipt().is_err());
    }

    #[test]
    fn legacy_created_receipts_resolve_settings_once_without_recreating_the_thread() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("op.json");
        save(
            &path,
            &json!({"input":input(),"status":"created","sessionId":"thread","runtimeReady":true}),
        )
        .unwrap();
        let mut action = Action::load(path.clone(), input()).unwrap();
        action
            .ensure_thread_with(|id, saved, created| {
                assert_eq!(id, Some("thread"));
                assert!(saved.is_none());
                created("thread", &settings()).unwrap();
                Ok("thread".into())
            })
            .unwrap();
        let mut retry = Action::load(path, input()).unwrap();
        assert_eq!(retry.model_settings().unwrap(), Some(settings()));
        retry
            .ensure_thread_with(|_, _, _| panic!("resolved settings must be reused"))
            .unwrap();
    }

    #[tokio::test]
    async fn accepted_duplicates_and_lost_acknowledgments_do_not_resubmit_messages() {
        for lost_ack in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("op.json");
            let mut action = Action::load(path.clone(), input()).unwrap();
            let mut messages = 0;
            let result = action
                .submit("thread", "thread-follower-start-turn", || {
                    messages += 1;
                    std::future::ready(if lost_ack {
                        Err("disconnected".into())
                    } else {
                        Ok(json!({}))
                    })
                })
                .await;
            assert_eq!(result.is_ok(), !lost_ack);
            let mut duplicate = Action::load(path, input()).unwrap();
            let retried = duplicate
                .submit("thread", "thread-follower-start-turn", || {
                    messages += 1;
                    std::future::ready(Ok(json!({})))
                })
                .await;
            assert_eq!(retried.is_ok(), !lost_ack);
            assert_eq!(messages, 1);
        }
    }
}
