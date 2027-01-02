//! Durable identities and consumption state for daemon-owned request continuations.
use super::*;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum OwnedEffect {
    Waiting,
    Submitting,
    Complete,
    Unknown,
    Cancelled,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnedCall {
    pub call: Call,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<Task>,
    pub effect: OwnedEffect,
    pub touched_ms: i64,
}

fn metadata_key(key: &str) -> String {
    format!("owned/{key}")
}

fn read(connection: &Connection, key: &str) -> Result<Option<OwnedCall>> {
    let value: Option<String> = connection
        .query_row(
            "SELECT payload FROM metadata WHERE key=?1",
            [metadata_key(key)],
            |row| row.get(0),
        )
        .optional()?;
    value
        .map(|value| serde_json::from_str(&value).map_err(Into::into))
        .transpose()
}

fn write(connection: &Connection, key: &str, record: &OwnedCall) -> Result<()> {
    connection.execute("INSERT INTO metadata(key,payload) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET payload=excluded.payload", params![metadata_key(key), serde_json::to_string(record)?])?;
    connection.execute("INSERT INTO metadata(key,payload) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET payload=excluded.payload", params![format!("consumer/{}", record.call.id), serde_json::to_string(&record.effect)?])?;
    Ok(())
}

fn retire(connection: &Connection, call_id: &str) -> Result<()> {
    connection.execute("UPDATE calls SET delivered=1 WHERE id=?1", [call_id])?;
    connection.execute(
        "DELETE FROM metadata WHERE key=?1",
        [format!("consumer/{call_id}")],
    )?;
    Ok(())
}

impl Store {
    pub fn recover_owned_effects(&self) -> Result<()> {
        let records = self.owned_records("")?;
        let mut connection = self.connection.lock().unwrap();
        let transaction = connection.transaction()?;
        for (key, mut record) in records {
            if record.effect != OwnedEffect::Submitting {
                continue;
            }
            record.effect = OwnedEffect::Unknown;
            record.task = None;
            record.touched_ms = chrono::Utc::now().timestamp_millis();
            write(&transaction, &key, &record)?;
            transaction.execute(
                "UPDATE calls SET delivered=1 WHERE id=?1",
                [&record.call.id],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn owned(&self, key: &str, task: &Task, sequence: Option<u64>) -> Result<OwnedCall> {
        let mut connection = self.connection.lock().unwrap();
        let transaction = connection.transaction()?;
        if let Some(saved) = read(&transaction, key)? {
            let cancelled = lookup(&transaction, &saved.call, None)?
                .is_some_and(|call| matches!(call.outcome, Some(Outcome::Cancelled)));
            if saved.effect != OwnedEffect::Cancelled
                && (saved.effect != OwnedEffect::Waiting || !cancelled)
            {
                return Ok(saved);
            }
            retire(&transaction, &saved.call.id)?;
        }
        let mut call = Call::new();
        call.daemon_owned = true;
        let record = OwnedCall {
            call,
            sequence,
            task: Some(task.clone()),
            effect: OwnedEffect::Waiting,
            touched_ms: chrono::Utc::now().timestamp_millis(),
        };
        write(&transaction, key, &record)?;
        transaction.commit()?;
        Ok(record)
    }

    pub fn owned_exists(&self, key: &str) -> Result<bool> {
        Ok(read(&self.connection.lock().unwrap(), key)?.is_some())
    }

    /// The durable record of one owned call.
    pub fn owned_call(&self, key: &str) -> Result<Option<OwnedCall>> {
        read(&self.connection.lock().unwrap(), key)
    }

    /// Whether the daemon made `call_id` itself, for a card it keeps (a todo's question, a note, a
    /// report), as its own durable record says. The `daemon_owned` flag a call carries is what its
    /// caller wrote and proves nothing; only the record the daemon saved can tell.
    pub fn is_owned_call(&self, call_id: &str) -> Result<bool> {
        Ok(self.connection.lock().unwrap().query_row(
            "SELECT EXISTS(SELECT 1 FROM metadata
                WHERE key GLOB 'owned/*' AND json_extract(payload, '$.call.id') = ?1)",
            [call_id],
            |row| row.get(0),
        )?)
    }

    /// Includes retained cards that have not created a request or saved a show yet.
    pub fn max_pending_sequence(&self) -> Result<Option<u64>> {
        Ok(self.connection.lock().unwrap().query_row(
            "SELECT MAX(sequence) FROM (
                SELECT json_extract(payload, '$.sequence') AS sequence FROM metadata
                WHERE key GLOB 'owned/*' AND json_extract(payload, '$.effect') = 'waiting'
                UNION ALL
                SELECT coalesce(json_extract(payload, '$.show.sequence'), 0) FROM requests
                WHERE outcome IS NULL AND json_type(payload, '$.show') = 'object'
            )",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn cancel_owned(&self, key: &str) -> Result<()> {
        let record = {
            let mut connection = self.connection.lock().unwrap();
            let transaction = connection.transaction()?;
            let Some(mut record) = read(&transaction, key)? else {
                return Ok(());
            };
            if record.effect != OwnedEffect::Waiting {
                return Ok(());
            }
            let decided =
                lookup(&transaction, &record.call, None)?.is_some_and(|call| call.decided);
            record.effect = if decided {
                OwnedEffect::Complete
            } else {
                OwnedEffect::Cancelled
            };
            record.task = None;
            record.touched_ms = chrono::Utc::now().timestamp_millis();
            write(&transaction, key, &record)?;
            transaction.commit()?;
            record
        };
        record.call.persist_cancellation()
    }

    pub fn owned_records(&self, prefix: &str) -> Result<Vec<(String, OwnedCall)>> {
        let connection = self.connection.lock().unwrap();
        let mut statement =
            connection.prepare("SELECT key,payload FROM metadata WHERE key LIKE ?1")?;
        let rows = statement.query_map([format!("owned/{prefix}%")], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (key, payload) = row?;
            Ok((
                key.trim_start_matches("owned/").to_string(),
                serde_json::from_str(&payload)?,
            ))
        })
        .collect()
    }

    /// Only one continuation may begin the external native operation.
    pub fn claim_owned(&self, key: &str) -> Result<bool> {
        let mut connection = self.connection.lock().unwrap();
        let transaction = connection.transaction()?;
        anyhow::ensure!(!handoff_in_progress(), "daemon update is in progress");
        let mut saved = read(&transaction, key)?.context("owned request is missing")?;
        if saved.effect != OwnedEffect::Waiting {
            return Ok(false);
        }
        saved.effect = OwnedEffect::Submitting;
        saved.touched_ms = chrono::Utc::now().timestamp_millis();
        write(&transaction, key, &saved)?;
        transaction.commit()?;
        Ok(true)
    }

    pub fn complete_owned(&self, key: &str, success: bool) -> Result<()> {
        let mut connection = self.connection.lock().unwrap();
        let transaction = connection.transaction()?;
        let mut saved = read(&transaction, key)?.context("owned request is missing")?;
        let call = lookup(&transaction, &saved.call, None)?.context("owned call is missing")?;
        anyhow::ensure!(call.outcome.is_some(), "owned call has no terminal result");
        saved.effect = if success {
            OwnedEffect::Complete
        } else {
            OwnedEffect::Unknown
        };
        saved.touched_ms = chrono::Utc::now().timestamp_millis();
        saved.task = None;
        write(&transaction, key, &saved)?;
        transaction.execute("UPDATE calls SET delivered=1 WHERE id=?1", [&saved.call.id])?;
        transaction.commit()?;
        Ok(())
    }

    /// Renew a failed delivery without clearing the durable source or retrying a human decision.
    pub fn retry_owned(&self, key: &str, observed_call_id: &str) -> Result<()> {
        let mut connection = self.connection.lock().unwrap();
        let transaction = connection.transaction()?;
        let mut saved = read(&transaction, key)?.context("owned request is missing")?;
        if saved.call.id != observed_call_id {
            return Ok(());
        }
        let call = lookup(&transaction, &saved.call, None)?.context("owned call is missing")?;
        if saved.effect != OwnedEffect::Waiting || call.decided || call.outcome.is_none() {
            return Ok(());
        }
        retire(&transaction, &saved.call.id)?;
        saved.call = Call::new();
        saved.call.daemon_owned = true;
        saved.touched_ms = chrono::Utc::now().timestamp_millis();
        write(&transaction, key, &saved)?;
        transaction.commit()?;
        Ok(())
    }

    pub fn pending_daemon_results(&self) -> Result<bool> {
        self.connection.lock().unwrap().query_row(
            "SELECT EXISTS(SELECT 1 FROM calls c JOIN requests r ON r.id=c.request_id JOIN metadata m ON m.key='consumer/'||c.id
             WHERE c.daemon_owned=1 AND c.cancelled=0 AND c.delivered=0 AND m.payload=?1 AND (r.decision IS NOT NULL OR r.outcome IS NOT NULL))",
            [serde_json::to_string(&OwnedEffect::Submitting)?], |row| row.get(0),
        ).map_err(Into::into)
    }
}

pub(super) fn prune(connection: &Connection, cutoff: i64) -> Result<()> {
    let records: Vec<(String, String)> = {
        let mut statement =
            connection.prepare("SELECT key,payload FROM metadata WHERE key LIKE 'owned/%'")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (key, payload) in records {
        let record: OwnedCall = serde_json::from_str(&payload)?;
        if record.touched_ms >= cutoff
            || matches!(
                record.effect,
                OwnedEffect::Waiting | OwnedEffect::Submitting
            )
        {
            continue;
        }
        let waiting: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM calls WHERE id=?1 AND cancelled=0 AND delivered=0)",
            [&record.call.id],
            |row| row.get(0),
        )?;
        if !waiting {
            connection.execute(
                "DELETE FROM metadata WHERE key=?1 OR key=?2",
                params![key, format!("consumer/{}", record.call.id)],
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn task(text: &str) -> Task {
        Task::Ask(Box::new(
            serde_json::from_value(json!({
                "message":{"text":text},"questions":[],"isMarkdown":true,
                "source":"Codex App","lang":"en","project":"/project"
            }))
            .unwrap(),
        ))
    }

    fn accept_pending(store: &Store, owned: &OwnedCall) {
        let request = Request {
            id: owned.call.id.clone(),
            task: owned.task.clone().unwrap(),
            show: None,
            created_at_ms: 1,
        };
        store.accept(&request, &owned.call, "native task").unwrap();
    }

    fn accept(store: &Store, owned: &OwnedCall) {
        accept_pending(store, owned);
        store
            .decide(&owned.call.id, &json!({"answer":"yes"}))
            .unwrap();
        store
            .finish(
                &owned.call.id,
                &Outcome::Ask(crate::app::RenderOutcome {
                    stdout: "yes".into(),
                    stderr: None,
                    exit_code: 0,
                    whats_next_handoff_approved: false,
                }),
            )
            .unwrap();
    }

    fn consumer(store: &Store, call: &Call) -> Option<OwnedEffect> {
        store.metadata(&format!("consumer/{}", call.id)).unwrap()
    }

    fn finished_at(store: &Store, call: &Call) -> i64 {
        store
            .request(&call.id)
            .unwrap()
            .unwrap()
            .finished_at_ms
            .unwrap() as i64
    }

    fn assert_retired(store: &Store, call: &Call) {
        assert!(store.resume(call, None).unwrap().unwrap().delivered);
        assert!(consumer(store, call).is_none());
        assert!(!store.is_owned_call(&call.id).unwrap());
        let finished = finished_at(store, call);
        store.prune(finished + 300_000).unwrap();
        assert!(store.resume(call, None).unwrap().is_some());
        store.prune(finished + 300_001).unwrap();
        assert!(store.resume(call, None).unwrap().is_none());
        assert!(store.request(&call.id).unwrap().is_none());
    }

    #[test]
    fn a_native_consumer_reopens_the_original_call_and_question() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("requests.sqlite3");
        let first = {
            let store = Store::open(&path).unwrap();
            store
                .owned("codex/request", &task("original"), None)
                .unwrap()
        };
        let store = Store::open(&path).unwrap();
        let restored = store
            .owned(
                "codex/request",
                &task("changed locale or presentation"),
                None,
            )
            .unwrap();
        assert_eq!(restored.call.id, first.call.id);
        assert_eq!(
            serde_json::to_value(restored.task).unwrap(),
            serde_json::to_value(first.task).unwrap()
        );
    }

    #[test]
    fn only_the_daemons_own_record_says_a_call_is_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("requests.sqlite3")).unwrap();
        let kept = store
            .owned("todo-question/todo/item", &task("kept"), None)
            .unwrap();
        assert!(store.is_owned_call(&kept.call.id).unwrap());

        // A caller that writes `daemon_owned` into its call is making a claim, and the daemon has no
        // record of it.
        let mut claimed = Call::new();
        claimed.daemon_owned = true;
        accept(
            &store,
            &OwnedCall {
                call: claimed.clone(),
                sequence: None,
                task: Some(task("claimed")),
                effect: OwnedEffect::Waiting,
                touched_ms: 1,
            },
        );
        assert!(!store.is_owned_call(&claimed.id).unwrap());
        assert!(!store.is_owned_call("no such call").unwrap());
    }

    #[test]
    fn a_renewed_card_call_is_the_daemons_own_and_the_one_it_replaced_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("requests.sqlite3")).unwrap();
        let first = store
            .owned("todo-question/todo/item", &task("kept"), None)
            .unwrap();
        accept_pending(&store, &first);
        store
            .finish(
                &first.call.id,
                &Outcome::Ask(crate::app::RenderOutcome {
                    stdout: String::new(),
                    stderr: Some("could not be shown".into()),
                    exit_code: 1,
                    whats_next_handoff_approved: false,
                }),
            )
            .unwrap();

        store
            .retry_owned("todo-question/todo/item", &first.call.id)
            .unwrap();

        let renewed = store
            .owned_call("todo-question/todo/item")
            .unwrap()
            .unwrap();
        assert_ne!(renewed.call.id, first.call.id);
        assert!(store.is_owned_call(&renewed.call.id).unwrap());
        assert_retired(&store, &first.call);
        assert!(consumer(&store, &renewed.call) == Some(OwnedEffect::Waiting));
    }

    #[test]
    fn handoff_waits_only_for_a_claimed_native_operation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("requests.sqlite3");
        let store = Store::open(&path).unwrap();
        let owned = store
            .owned("codex/request", &task("question"), None)
            .unwrap();
        accept(&store, &owned);
        assert!(
            !store.pending_daemon_results().unwrap(),
            "a durable answer may wait for its consumer across a handoff"
        );
        assert!(store.claim_owned("codex/request").unwrap());
        assert!(!store.claim_owned("codex/request").unwrap());
        assert!(store.pending_daemon_results().unwrap());
        store.complete_owned("codex/request", true).unwrap();
        assert!(!store.pending_daemon_results().unwrap());
        let completed = store
            .owned("codex/request", &task("different"), None)
            .unwrap();
        assert!(completed.task.is_none());
        assert!(completed.effect == OwnedEffect::Complete);
        assert!(store.resume(&owned.call, None).unwrap().unwrap().delivered);
    }

    #[test]
    fn an_interrupted_native_send_is_never_dispatched_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("requests.sqlite3");
        {
            let store = Store::open(&path).unwrap();
            let owned = store
                .owned("codex/request", &task("question"), None)
                .unwrap();
            accept(&store, &owned);
            assert!(store.claim_owned("codex/request").unwrap());
        }
        let store = Store::open(&path).unwrap();
        store.recover_owned_effects().unwrap();
        let restored = store
            .owned("codex/request", &task("question"), None)
            .unwrap();
        assert!(restored.effect == OwnedEffect::Unknown);
        assert!(!store.claim_owned("codex/request").unwrap());
        assert!(!store.pending_daemon_results().unwrap());
    }

    #[test]
    fn an_unanswered_native_request_can_return_with_a_fresh_identity_after_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("requests.sqlite3")).unwrap();
        let first = store
            .owned("codex/request", &task("question"), None)
            .unwrap();
        accept_pending(&store, &first);
        store.cancel_call(&first.call).unwrap();
        let returned = store
            .owned("codex/request", &task("question"), None)
            .unwrap();
        assert_ne!(returned.call.id, first.call.id);
        assert_retired(&store, &first.call);
    }

    #[test]
    fn replacing_a_cancelled_outcome_retires_the_uncancelled_waiter() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("requests.sqlite3")).unwrap();
        let first = store
            .owned("codex/request", &task("question"), None)
            .unwrap();
        accept_pending(&store, &first);
        store.finish(&first.call.id, &Outcome::Cancelled).unwrap();
        store
            .owned("codex/request", &task("question"), None)
            .unwrap();
        assert_retired(&store, &first.call);
    }

    #[test]
    fn replacing_a_cancelled_owner_retires_the_call_before_cancellation_is_consumed() {
        let _env = crate::development::testkit::process_env_lock();
        let dir = tempfile::tempdir().unwrap();
        let _pinned = crate::development::testkit::pin_isolated_target(dir.path());
        let store = Store::open(&dir.path().join("requests.sqlite3")).unwrap();
        let first = store
            .owned("codex/request", &task("question"), None)
            .unwrap();
        accept_pending(&store, &first);
        store.cancel_owned("codex/request").unwrap();
        store
            .owned("codex/request", &task("question"), None)
            .unwrap();
        assert_eq!(
            store.consume_cancellations().unwrap(),
            std::slice::from_ref(&first.call.id)
        );
        assert_retired(&store, &first.call);
    }

    #[test]
    fn prune_removes_a_superseded_consumer_and_its_finished_request_in_one_pass() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("requests.sqlite3")).unwrap();
        let key = "codex/request";
        let first = store.owned(key, &task("question"), None).unwrap();
        accept_pending(&store, &first);
        store.finish(&first.call.id, &Outcome::Cancelled).unwrap();

        // Older versions overwrote the owner without retiring the previous consumer.
        let mut current = first.clone();
        current.call = Call::new();
        current.call.daemon_owned = true;
        write(&store.connection.lock().unwrap(), key, &current).unwrap();
        accept(&store, &current);
        assert!(store.claim_owned(key).unwrap());
        assert!(consumer(&store, &first.call).is_some());
        assert!(!store.resume(&first.call, None).unwrap().unwrap().delivered);

        store
            .prune(finished_at(&store, &current.call) + 300_001)
            .unwrap();
        assert!(consumer(&store, &first.call).is_none());
        assert!(store.resume(&first.call, None).unwrap().is_none());
        assert!(store.request(&first.call.id).unwrap().is_none());
        assert!(store.is_owned_call(&current.call.id).unwrap());
        assert!(consumer(&store, &current.call) == Some(OwnedEffect::Submitting));
        assert!(store.pending_daemon_results().unwrap());
    }
}
