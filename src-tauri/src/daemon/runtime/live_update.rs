//! Recoverable callers wait on durable requests instead of owning their lifetime through a socket.

use super::*;
use crate::daemon::handoff::Intent;
use crate::daemon::recovery::{
    Call, ClientOperation, Event, Outcome, OwnedCall, OwnedEffect, Request, RequestContext, Saved,
    Store, Task, VERSION,
};
use anyhow::{Context, Result};
use sha2::Digest;
use tokio::sync::watch;

#[derive(Default)]
pub(super) struct PopupAnnouncement(Mutex<(String, usize)>);

impl PopupAnnouncement {
    pub(super) fn begin(&self) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        *self.0.lock().unwrap() = (id.clone(), 0);
        id
    }

    pub(super) fn written(&self, message: &ServerMsg) {
        let ServerMsg::Recovery {
            version: VERSION,
            event,
        } = message
        else {
            return;
        };
        if event["event"] != "updating" {
            return;
        }
        let Some(id) = event["handoffId"].as_str() else {
            return;
        };
        let mut current = self.0.lock().unwrap();
        if current.0 == id {
            current.1 += 1;
        }
    }

    pub(super) fn delivered(&self, id: &str, expected: usize) -> bool {
        let current = self.0.lock().unwrap();
        current.0 == id && current.1 >= expected
    }
}

pub(super) fn announce_popup_update(state: &ServerState, message: ServerMsg) -> usize {
    let mut senders = Vec::new();
    {
        let host = state.popup_inbox.lock().unwrap();
        if let Some(sender) = host.sender() {
            if host.saved().is_some() {
                senders.push(sender);
            } else {
                // An empty legacy host can retire, but cannot decode recovery envelopes.
                let _ = sender.send(ServerMsg::PopupHostShutdown);
            }
        }
    }
    for slot in state
        .registry
        .in_flight_entries()
        .into_iter()
        .map(|entry| entry.gui.clone())
        .chain(
            state
                .registry
                .in_flight_confirm_entries()
                .into_iter()
                .map(|entry| entry.gui.clone()),
        )
    {
        if let Some(sender) = slot.lock().unwrap().as_ref() {
            if !senders.iter().any(|existing| existing.same_channel(sender)) {
                senders.push(sender.clone());
            }
        }
    }
    senders
        .into_iter()
        .filter(|sender| sender.send(message.clone()).is_ok())
        .count()
}

pub(super) struct Runtime {
    pub store: Arc<Store>,
    workers: Mutex<HashMap<String, Arc<Worker>>>,
    submissions: tokio::sync::Mutex<()>,
    admission: Arc<tokio::sync::RwLock<()>>,
    restoring: AtomicBool,
    initialized: AtomicBool,
    update_worker: Mutex<UpdateWorker>,
    pub committed: AtomicBool,
    pub(super) transition: tokio::sync::Mutex<()>,
    pub suspending: AtomicBool,
    last_prune_ms: std::sync::atomic::AtomicI64,
}

struct Worker {
    tasks: Mutex<Vec<tokio::task::AbortHandle>>,
    context: Arc<RequestContext>,
    events: watch::Sender<Option<Event>>,
    caller: Mutex<Option<Writer>>,
}

pub(super) fn saved_winner(state: &ServerState, id: &str) -> Option<String> {
    let saved = state.recovery.as_ref()?.store.request(id).ok()??;
    let decision = saved.decision?;
    if let Some(answer) = decision.get("answer") {
        return serde_json::from_value::<ChannelResult>(answer.clone())
            .ok()
            .map(|answer| answer.source_channel_id);
    }
    serde_json::from_value::<crate::models::ConfirmResult>(decision.get("confirm")?.clone())
        .ok()
        .map(|answer| answer.source_channel_id)
}

pub(super) struct LegacyWaiter {
    context: Arc<RequestContext>,
    call: Call,
    pub delivered: bool,
}

// A shared worker announces the terminal result to every waiter. Resolve a
// successful answer through the same authenticated call as a reconnect, including
// callers that were moved from a second worker onto the first request.
fn event_for_call(store: &Store, call: &Call, event: Event) -> Event {
    if !matches!(&event, Event::Final { outcome: Outcome::Ask(answer) } if answer.exit_code == 0) {
        return event;
    }
    match store.resume(call, None) {
        Ok(Some(saved)) => match saved.outcome {
            Some(outcome @ Outcome::Ask(_)) => Event::Final { outcome },
            _ => Event::Unavailable,
        },
        Err(error) => {
            log(&format!(
                "cannot resolve the answer for a recovery caller: {error}"
            ));
            Event::Unavailable
        }
        Ok(None) => Event::Unavailable,
    }
}

impl LegacyWaiter {
    pub(super) fn answer(&self, answer: RenderOutcome) -> Option<RenderOutcome> {
        let event = Event::Final {
            outcome: Outcome::Ask(answer),
        };
        match event_for_call(&self.context.store, &self.call, event) {
            Event::Final {
                outcome: Outcome::Ask(answer),
            } => Some(answer),
            _ => None,
        }
    }
}

impl Drop for LegacyWaiter {
    fn drop(&mut self) {
        if let Err(error) = self.context.finish_legacy(&self.call, self.delivered) {
            log(&format!("cannot finish legacy recovery waiter: {error}"));
            let _ = self.call.persist_cancellation();
        }
    }
}

pub(super) fn legacy_waiter(
    task: &TaskRequest,
    entry: &request::RequestEntry,
) -> Result<Option<LegacyWaiter>> {
    let Some(context) = &entry.request().recovery else {
        return Ok(None);
    };
    let mut call = Call::new();
    call.pid = task.caller_pid;
    call.daemon_owned = false;
    call.legacy = true;
    context.store.attach(
        &entry.request_id,
        &call,
        &crate::daemon::ask_dedup::fingerprint(task),
    )?;
    Ok(Some(LegacyWaiter {
        context: context.clone(),
        call,
        delivered: false,
    }))
}

impl Runtime {
    pub fn release_workers(&self) {
        let workers = std::mem::take(&mut *self.workers.lock().unwrap());
        for worker in workers.into_values() {
            for task in worker.tasks.lock().unwrap().drain(..) {
                task.abort();
            }
        }
    }

    pub async fn abort_update(&self, state: &Arc<ServerState>) {
        if !self.committed.load(Ordering::SeqCst) && self.suspending.load(Ordering::SeqCst) {
            self.resume_surfaces(state).await;
        }
    }
    pub fn cancel_pending(&self) -> Result<()> {
        let workers: Vec<_> = self.workers.lock().unwrap().values().cloned().collect();
        for worker in workers {
            worker.context.suspend();
            if self
                .store
                .request(&worker.context.id)?
                .is_some_and(|saved| saved.decision.is_none() && saved.outcome.is_none())
            {
                self.store.finish(&worker.context.id, &Outcome::Cancelled)?;
                worker.events.send_replace(Some(Event::Final {
                    outcome: Outcome::Cancelled,
                }));
                self.stop_waiter(&worker.context.id);
            }
        }
        Ok(())
    }

    pub fn open(registry: &RequestRegistry) -> Result<Arc<Self>> {
        Self::open_at(
            &crate::paths::config_dir().join("state/requests.sqlite3"),
            registry,
        )
    }

    pub(super) fn open_at(path: &std::path::Path, registry: &RequestRegistry) -> Result<Arc<Self>> {
        let store = Store::open(path)?;
        // Legacy submissions can arrive while workers are still being restored.
        if let Some(sequence) = store.max_pending_sequence()? {
            registry.restore_sequence(sequence);
        }
        Ok(Arc::new(Self {
            store: Arc::new(store),
            workers: Mutex::new(HashMap::new()),
            submissions: tokio::sync::Mutex::new(()),
            admission: Arc::new(tokio::sync::RwLock::new(())),
            restoring: AtomicBool::new(true),
            initialized: AtomicBool::new(false),
            update_worker: Mutex::new(UpdateWorker::Idle),
            committed: AtomicBool::new(false),
            transition: tokio::sync::Mutex::new(()),
            suspending: AtomicBool::new(false),
            last_prune_ms: std::sync::atomic::AtomicI64::new(0),
        }))
    }

    pub fn is_restoring(&self) -> bool {
        self.restoring.load(Ordering::SeqCst)
    }

    pub async fn admit(&self) -> tokio::sync::OwnedRwLockReadGuard<()> {
        self.admission.clone().read_owned().await
    }

    pub async fn close_admission(&self) -> tokio::sync::OwnedRwLockWriteGuard<()> {
        self.admission.clone().write_owned().await
    }

    #[cfg(target_os = "macos")]
    pub(super) async fn prepare_gui_handoff(&self, state: &ServerState) -> bool {
        let _transition = self.transition.lock().await;

        // A recoverable submit owns this mutex until its worker starts. Close both admission
        // paths in the same order, so a request cannot be persisted while the daemon exits.
        let _submitting = self.submissions.lock().await;
        let _admission = self.close_admission().await;
        let mut intent = state.exit_intent.lock().unwrap();
        if *intent != Intent::Exit
            || self.is_restoring()
            || state.closing.load(Ordering::SeqCst)
            || state.draining.load(Ordering::SeqCst)
            || !replacement_drain_ready(state)
            || !lifecycle::launch_fingerprint().same_as(&state.startup_fp)
        {
            return false;
        }
        *intent = Intent::MoveToGui;
        self.suspending.store(true, Ordering::SeqCst);
        state.draining.store(true, Ordering::SeqCst);
        true
    }

    pub async fn restore(self: &Arc<Self>, state: &Arc<ServerState>) -> Result<()> {
        if !self.initialized.load(Ordering::SeqCst) {
            self.store.discard_unowned()?;
            self.store.recover_owned_effects()?;
            state
                .failure_confirmations
                .reconcile_deliveries(&self.store)?;
            let saved: Option<crate::daemon::popup_inbox::SavedHost> = self
                .store
                .metadata::<Option<crate::daemon::popup_inbox::SavedHost>>("popup/host")?
                .flatten();
            if let Some(saved) = saved {
                let alive =
                    crate::daemon::recovery::process_alive(saved.pid, saved.birth.as_deref());
                log(&format!(
                    "popup host handoff restore generation={} pid={} alive={alive}",
                    saved.lease.generation, saved.pid
                ));
                if alive {
                    *state.popup_inbox.lock().unwrap() = inbox::adopt_host(state, saved);
                }
            }
            if let Some(mut focus) = self.store.metadata::<PopupFocusArbiter>("popup/focus")? {
                let mut live = std::collections::HashSet::new();
                for saved in self.store.requests()? {
                    if saved.outcome.is_some() {
                        continue;
                    }
                    let binding = self
                        .store
                        .load_checkpoint(&saved.request.id, "popup/independent")?
                        .map(serde_json::from_value::<inbox::PopupBinding>)
                        .transpose()?;
                    if binding.is_some_and(|binding| {
                        crate::daemon::recovery::process_alive(
                            binding.pid,
                            binding.birth.as_deref(),
                        )
                    }) {
                        live.insert(saved.request.id);
                    }
                }
                focus.retain_live(&live);
                *state.popup_focus.lock().unwrap() = focus;
            }
            if let Some(checkpoint) = self
                .store
                .metadata::<Option<ios_multiplex::MultiplexCheckpoint>>("multiplex_checkpoint")?
                .flatten()
            {
                ios_multiplex::RemoteBridge::restore(state, checkpoint)?;
                self.store
                    .set_metadata("multiplex_checkpoint", &Option::<()>::None)?;
            }
            self.initialized.store(true, Ordering::SeqCst);
        }
        self.maintain(state)?;
        let saved_requests = self.store.requests()?;
        for (key, entry) in replay_entries(&saved_requests, now_ms()) {
            state.replay.lock().unwrap().put(&key, entry);
        }
        for saved in saved_requests {
            if saved.outcome.is_none()
                && (saved.decision.is_some() || self.store.active_calls(&saved.request.id)? > 0)
            {
                let worker = self.start(saved.request, true, state);
                wait_started(worker.events.subscribe()).await;
                if matches!(*worker.events.borrow(), Some(Event::Unavailable)) {
                    anyhow::bail!("request restoration is temporarily unavailable");
                }
            }
        }
        let generation = state.popup_inbox.lock().unwrap().generation();
        if let Some(generation) = generation {
            // The host kept across the update has to find its way back; a daemon that inherited
            // it as a child ends it if it gives the lease up (`inbox::adopt_host`).
            tokio::spawn(inbox::expire_unauthenticated(state.clone(), generation));
        }
        self.restoring.store(false, Ordering::SeqCst);
        // A host that is gone before it reconnects is not waited for any longer than that.
        inbox::recover_adopted_host_when_gone(state);
        Ok(())
    }

    pub(super) async fn submit(
        self: &Arc<Self>,
        call: &Call,
        task: Task,
        state: &Arc<ServerState>,
    ) -> Result<watch::Receiver<Option<Event>>> {
        let _submitting = self.submissions.lock().await;
        if self.is_restoring()
            || self.suspending.load(Ordering::SeqCst)
            || state.draining.load(Ordering::SeqCst)
        {
            anyhow::bail!("daemon update is in progress");
        }
        let hash = format!("{:x}", sha2::Sha256::digest(serde_json::to_vec(&task)?));
        if let Some(resumed) = self.store.resume(call, Some(&hash))? {
            return self.subscribe(
                resumed.request_id,
                resumed.outcome,
                resumed.cancelled,
                state,
            );
        }
        if let Task::Ask(task) = &task {
            if let Some(key) = crate::daemon::ask_dedup::session_key(task) {
                let fingerprint = crate::daemon::ask_dedup::coalesce_fingerprint(task);
                let existing = state
                    .registry
                    .in_flight_entries()
                    .into_iter()
                    .find(|entry| {
                        entry.session_key.as_deref() == Some(&key)
                            && entry.coalesce_fingerprint == fingerprint
                            && !entry.coordinator.is_finalizing()
                            && entry.request().recovery.is_some()
                    });
                if let Some(entry) = existing {
                    let attached = self.store.attach(&entry.request_id, call, &hash)?;
                    return self.subscribe(
                        attached.request_id,
                        attached.outcome,
                        attached.cancelled,
                        state,
                    );
                }
            }
        }
        let request = Request {
            id: call.id.clone(),
            task,
            show: None,
            created_at_ms: now_ms(),
        };
        self.store.accept(&request, call, &hash)?;
        let worker = self.start(request, false, state);
        let receiver = worker.events.subscribe();
        wait_started(receiver.clone()).await;
        Ok(receiver)
    }

    fn subscribe(
        self: &Arc<Self>,
        request_id: String,
        outcome: Option<Outcome>,
        cancelled: bool,
        state: &Arc<ServerState>,
    ) -> Result<watch::Receiver<Option<Event>>> {
        if let Some(outcome) = outcome {
            let (_, receiver) = watch::channel(Some(Event::Final { outcome }));
            return Ok(receiver);
        }
        if cancelled {
            anyhow::bail!("the caller cancelled this request");
        }
        if let Some(worker) = self.workers.lock().unwrap().get(&request_id) {
            return Ok(worker.events.subscribe());
        }
        let saved = self
            .store
            .request(&request_id)?
            .context("saved request is missing")?;
        // The worker may have committed and retired between attach and subscribe.
        if let Some(outcome) = saved.outcome {
            return Ok(watch::channel(Some(Event::Final { outcome })).1);
        }
        Ok(self.start(saved.request, true, state).events.subscribe())
    }

    fn start(
        self: &Arc<Self>,
        request: Request,
        restoring: bool,
        state: &Arc<ServerState>,
    ) -> Arc<Worker> {
        let mut workers = self.workers.lock().unwrap();
        if let Some(worker) = workers.get(&request.id) {
            return worker.clone();
        }
        let (caller, handler) = tokio::io::duplex(64 * 1024);
        let (caller_read, caller_write) = tokio::io::split(caller);
        let (handler_read, handler_write) = tokio::io::split(handler);
        let (events, _) = watch::channel(None);
        let worker = Arc::new(Worker {
            tasks: Mutex::new(Vec::new()),
            context: RequestContext::new(self.store.clone(), request.id.clone(), restoring),
            events,
            caller: Mutex::new(Some(Box::new(caller_write))),
        });
        workers.insert(request.id.clone(), worker.clone());
        drop(workers);
        let setup = worker.context.operation();
        let context = worker.context.clone();
        let run_state = state.clone();
        let handler = tokio::spawn(async move {
            let reader: Reader = Box::new(BufReader::new(handler_read));
            let writer: Writer = Box::new(handler_write);
            match request.task {
                Task::Ask(task) => {
                    handle_submit_recoverable(*task, reader, writer, &run_state, Some(context))
                        .await
                }
                Task::Confirm(task) => {
                    handle_submit_confirm_recoverable(
                        *task,
                        reader,
                        writer,
                        &run_state,
                        Some(context),
                    )
                    .await
                }
            }
        });
        worker.tasks.lock().unwrap().push(handler.abort_handle());
        let runtime = self.clone();
        let observe_worker = worker.clone();
        let observer = tokio::spawn(async move {
            let mut setup = setup;
            let mut reader = BufReader::new(caller_read);
            let mut warning = None;
            loop {
                let mut outcome = match ipc::read_msg::<_, ServerMsg>(&mut reader).await {
                    Ok(Some(
                        ServerMsg::Accepted { request_id }
                        | ServerMsg::ConfirmAccepted { request_id },
                    )) => {
                        observe_worker
                            .events
                            .send_replace(Some(Event::Accepted { request_id }));
                        setup.take();
                        continue;
                    }
                    Ok(Some(ServerMsg::Warn { text })) => {
                        warning = Some(text);
                        continue;
                    }
                    Ok(Some(ServerMsg::Final { stdout, exit_code })) => {
                        Outcome::Ask(crate::app::RenderOutcome {
                            stdout,
                            stderr: warning.take(),
                            exit_code,
                        })
                    }
                    Ok(Some(ServerMsg::ConfirmFinal { result })) => Outcome::Confirm(result),
                    Ok(Some(ServerMsg::ConfirmFallback { reason })) => Outcome::Fallback(reason),
                    Ok(Some(_)) => continue,
                    Ok(None) | Err(_) => {
                        // During a handoff the next daemon resumes the saved request.
                        if runtime.suspending.load(Ordering::SeqCst) {
                            return;
                        }
                        observe_worker.events.send_replace(Some(Event::Unavailable));
                        runtime
                            .workers
                            .lock()
                            .unwrap()
                            .remove(&observe_worker.context.id);
                        return;
                    }
                };
                if !observe_worker.context.is_finished() {
                    loop {
                        match observe_worker.context.finish(&outcome) {
                            Ok(saved) => {
                                outcome = saved;
                                observe_worker.context.mark_finished();
                                break;
                            }
                            Err(error) => {
                                if let Ok(Some(saved)) =
                                    runtime.store.request(&observe_worker.context.id)
                                {
                                    if let Some(saved_outcome) = saved.outcome {
                                        outcome = saved_outcome;
                                        observe_worker.context.mark_finished();
                                        break;
                                    }
                                }
                                log(&format!("cannot save recovery result: {error}"));
                            }
                        }
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
                observe_worker
                    .events
                    .send_replace(Some(Event::Final { outcome }));
                runtime
                    .workers
                    .lock()
                    .unwrap()
                    .remove(&observe_worker.context.id);
                return;
            }
        });
        worker.tasks.lock().unwrap().push(observer.abort_handle());
        worker
    }

    fn cancel(&self, call: &Call) -> Result<()> {
        if let Some(id) = self.store.cancel_call(call)? {
            self.stop_waiter(&id);
        }
        Ok(())
    }

    fn stop_waiter(&self, id: &str) {
        if let Some(worker) = self.workers.lock().unwrap().get(id) {
            if let Some(mut caller) = worker.caller.lock().unwrap().take() {
                tokio::spawn(async move {
                    use tokio::io::AsyncWriteExt;
                    let _ = caller.shutdown().await;
                });
            }
        }
    }

    pub fn maintain(&self, state: &ServerState) -> Result<()> {
        if self.suspending.load(Ordering::SeqCst) {
            return Ok(());
        }
        for id in self.store.consume_cancellations()? {
            self.stop_waiter(&id);
        }
        for call in self.store.process_calls()? {
            if !crate::daemon::recovery::process_alive(call.pid, call.birth.as_deref()) {
                if let Some(id) = self.store.cancel_absent_call(&call.id)? {
                    self.stop_waiter(&id);
                }
            }
        }
        // Prune deletes entries older than 5 minutes/days; running once per 60s avoids a 2s write txn.
        const PRUNE_INTERVAL_MS: i64 = 60_000;
        let now = now_ms() as i64;
        let last = self.last_prune_ms.load(Ordering::Relaxed);
        // An unreadable queue can still reference completed requests. Retain
        // their outcomes until a restart can reconcile the original snapshot.
        if state.interject.recovery_available()
            && (last == 0 || now.saturating_sub(last) >= PRUNE_INTERVAL_MS)
        {
            self.store
                .prune_except(now, &state.interject.checkpointed_requests())?;
            self.last_prune_ms.store(now, Ordering::Relaxed);
        }
        Ok(())
    }
}

/// The replay entries to rebuild after a restart: answers handed out inside the replay window,
/// except those whose conversation sent a note afterwards (the same rule `notes::intercept` applies
/// to the live cache). Later answers overwrite earlier ones, as they do in the live cache.
pub(super) fn replay_entries(saved: &[Saved], now: u64) -> Vec<(String, ask_dedup::ReplayEntry)> {
    let mut last_note: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
    for item in saved {
        let Task::Ask(task) = &item.request.task else {
            continue;
        };
        if let Some(key) = ask_dedup::conversation_key(task).filter(|_| task.r#async) {
            let at = last_note.entry(key).or_default();
            *at = (*at).max(item.request.created_at_ms);
        }
    }
    saved
        .iter()
        .filter_map(|item| {
            let (Task::Ask(task), Some(Outcome::Ask(outcome)), Some(finished)) =
                (&item.request.task, &item.outcome, item.finished_at_ms)
            else {
                return None;
            };
            let ago = Duration::from_millis(now.saturating_sub(finished));
            let decision = item.decision.as_ref()?;
            let answered = decision
                .get("answer")
                .and_then(|value| serde_json::from_value::<ChannelResult>(value.clone()).ok())
                .is_some_and(|answer| answer.action == ChannelAction::Send);
            if !answered || ago > ask_dedup::REPLAY_WINDOW {
                return None;
            }
            let key = ask_dedup::session_key(task)?;
            if last_note.get(&key).is_some_and(|note| *note > finished) {
                return None;
            }
            // The terminal outcome still belongs to the original call on reconnect.
            // Older decisions and ordinary answers have no separate replay rendering.
            let outcome = match decision.get(crate::daemon::recovery::REPLAY_ANSWER) {
                Some(replay) => serde_json::from_value(replay.clone()).ok()?,
                None => outcome.clone(),
            };
            Some((
                key,
                ask_dedup::ReplayEntry {
                    fingerprint: ask_dedup::fingerprint(task),
                    outcome,
                    request_id: item.request.id.clone(),
                    finished_at: Instant::now().checked_sub(ago).unwrap_or_else(Instant::now),
                },
            ))
        })
        .collect()
}

async fn wait_started(mut receiver: watch::Receiver<Option<Event>>) {
    loop {
        if receiver.borrow().is_some() {
            return;
        }
        if receiver.changed().await.is_err() {
            return;
        }
    }
}

async fn send(writer: &mut Writer, event: Event) -> std::io::Result<()> {
    ipc::write_msg(
        writer,
        &ServerMsg::Recovery {
            version: VERSION,
            event: serde_json::to_value(event)?,
        },
    )
    .await
}

async fn save_outcome(context: &RequestContext, outcome: Outcome) -> Outcome {
    loop {
        match context.finish(&outcome) {
            Ok(saved) => {
                context.mark_finished();
                return saved;
            }
            Err(error) => {
                if let Ok(Some(saved)) = context.store.request(&context.id) {
                    if let Some(terminal) = saved.outcome {
                        context.mark_finished();
                        return terminal;
                    }
                }
                log(&format!("cannot retain terminal request result: {error}"));
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Owned metadata is the unread source. Polling reuses the same call and never starts a daemon
/// through a client reconnect. Explicit shutdown leaves it waiting for the next ordinary start.
pub(super) async fn maintain_owned_asks(state: &Arc<ServerState>, prefix: &str) -> Result<()> {
    let Some(runtime) = &state.recovery else {
        return Ok(());
    };
    if !can_present_owned(state, runtime) {
        return Ok(());
    }
    for (key, record) in runtime.store.owned_records(prefix)? {
        if state.closing.load(Ordering::SeqCst) || runtime.suspending.load(Ordering::SeqCst) {
            break;
        }
        present_owned_record(state, runtime, &key, record).await?;
    }
    Ok(())
}

/// Shows a retained note without waiting for the next maintenance tick.
pub(super) async fn present_owned(state: &Arc<ServerState>, key: &str) -> Result<()> {
    let Some(runtime) = &state.recovery else {
        return Ok(());
    };
    if !can_present_owned(state, runtime) {
        return Ok(());
    }
    match runtime.store.owned_call(key)? {
        Some(record) => present_owned_record(state, runtime, key, record).await,
        None => Ok(()),
    }
}

fn can_present_owned(state: &ServerState, runtime: &Runtime) -> bool {
    !(runtime.is_restoring()
        || runtime.suspending.load(Ordering::SeqCst)
        || state.closing.load(Ordering::SeqCst))
}

async fn present_owned_record(
    state: &Arc<ServerState>,
    runtime: &Arc<Runtime>,
    key: &str,
    record: OwnedCall,
) -> Result<()> {
    if record.effect != OwnedEffect::Waiting {
        return Ok(());
    }
    let Some(task) = record.task else {
        return Ok(());
    };
    let record = runtime.store.owned(key, &task, record.sequence)?;
    let events = runtime.submit(&record.call, task, state).await?;
    let event = events.borrow().clone();
    if let Some(Event::Final { outcome }) = event {
        let decided = runtime
            .store
            .resume(&record.call, None)?
            .is_some_and(|call| call.decided);
        if decided {
            runtime.store.complete_owned(key, true)?;
        } else if !matches!(outcome, Outcome::Cancelled) {
            // A delivery failure is not an acknowledgement. Renew the owned call next tick.
            runtime.store.retry_owned(key, &record.call.id)?;
        }
    }
    Ok(())
}

pub(super) async fn save_ask(
    entry: &request::RequestEntry,
    outcome: RenderOutcome,
) -> RenderOutcome {
    let Some(context) = entry.request().recovery.as_ref() else {
        return outcome;
    };
    saved_ask_result(save_outcome(context, Outcome::Ask(outcome)).await)
}

fn saved_ask_result(saved: Outcome) -> RenderOutcome {
    match saved {
        Outcome::Ask(outcome) => outcome,
        Outcome::Cancelled => {
            super::interrupted_ask("The daemon cancelled the request during recovery")
        }
        _ => super::interrupted_ask(
            "The daemon recovered a different result type instead of a reply",
        ),
    }
}

pub(super) async fn save_confirm(
    entry: &request::ConfirmEntry,
    outcome: ConfirmOutcome,
) -> ConfirmOutcome {
    let Some(context) = entry.coordinator.recovery() else {
        return outcome;
    };
    let outcome = match outcome {
        ConfirmOutcome::Final(result) => Outcome::Confirm(result),
        ConfirmOutcome::Fallback(reason) => Outcome::Fallback(reason),
    };
    match save_outcome(&context, outcome).await {
        Outcome::Confirm(result) => ConfirmOutcome::Final(result),
        Outcome::Fallback(reason) => ConfirmOutcome::Fallback(reason),
        _ => ConfirmOutcome::Fallback(ConfirmFallbackReason::InternalError),
    }
}

pub(super) async fn handle(
    version: u32,
    operation: serde_json::Value,
    reader: Reader,
    mut writer: Writer,
    state: &Arc<ServerState>,
) {
    if version != VERSION {
        let _ = send(&mut writer, Event::Unavailable).await;
        return;
    }
    let operation = match serde_json::from_value::<ClientOperation>(operation) {
        Ok(operation) => operation,
        Err(_) => {
            let _ = send(&mut writer, Event::Unavailable).await;
            return;
        }
    };
    if let ClientOperation::PopupHostReload { force } = operation {
        let outcome = inbox::request_popup_reload(state, force).await;
        let _ = send(
            &mut writer,
            Event::HostReloadResult {
                status: outcome.status,
                message: outcome.message,
                pending_count: outcome.pending_count,
            },
        )
        .await;
        return;
    }
    let Some(runtime) = state.recovery.clone() else {
        let _ = send(&mut writer, Event::Unavailable).await;
        return;
    };
    let (call, subscribed) = match operation {
        ClientOperation::DaemonRestart { yield_if_idle } => {
            let (reply, notify_shutdown) =
                runtime.request_daemon_restart(state, yield_if_idle).await;
            let _ = send(
                &mut writer,
                Event::DaemonRestartResult {
                    status: reply.status.into(),
                    reason: reply.reason,
                    active_requests: reply.active_requests,
                },
            )
            .await;
            if notify_shutdown {
                state.shutdown.notify_one();
            }
            return;
        }
        ClientOperation::Popup {
            token,
            pid,
            request_id,
        } => {
            inbox::reconnect_popup(token, pid, request_id, reader, writer, state).await;
            return;
        }
        ClientOperation::PopupHostV7 {
            desktop_protocol,
            effective_persistent,
            token,
            pid,
            known_ids,
            known_refs,
            reload_handoff,
            ..
        } => {
            if desktop_protocol == ipc::PROTOCOL_VERSION {
                inbox::handle_popup_host_v7(
                    token,
                    Some(pid),
                    (known_ids, known_refs),
                    desktop_protocol,
                    reload_handoff,
                    effective_persistent,
                    reader,
                    writer,
                    state,
                )
                .await;
            }
            return;
        }
        ClientOperation::PopupHostReload { .. } | ClientOperation::PopupHostReloadReady { .. } => {
            let _ = send(&mut writer, Event::Unavailable).await;
            return;
        }
        ClientOperation::PopupHost {
            token,
            pid,
            known_ids,
        } => {
            inbox::handle_popup_host_supported(token, Some(pid), known_ids, reader, writer, state)
                .await;
            return;
        }
        ClientOperation::WarmPopup { pid } => {
            handle_gui_warm_supported(reader, writer, state, Some(pid)).await;
            return;
        }
        ClientOperation::Submit { call, task } => {
            let subscribed = runtime.submit(&call, task, state).await;
            (call, subscribed)
        }
        ClientOperation::Resume { call } => {
            let subscribed = runtime.store.resume(&call, None).and_then(|resumed| {
                let resumed = resumed.context("unknown recovery call")?;
                runtime.subscribe(
                    resumed.request_id,
                    resumed.outcome,
                    resumed.cancelled,
                    state,
                )
            });
            (call, subscribed)
        }
        ClientOperation::Cancel { call } => {
            if runtime.cancel(&call).is_ok() {
                let _ = send(&mut writer, Event::Updated).await;
            }
            return;
        }
        ClientOperation::Delivered { call } => {
            if runtime.store.delivered(&call).is_ok() {
                let _ = send(&mut writer, Event::Updated).await;
            }
            return;
        }
    };
    let mut events = match subscribed {
        Ok(receiver) => receiver,
        Err(error) => {
            log(&format!("recovery subscription failed: {error}"));
            let _ = send(&mut writer, Event::Unavailable).await;
            return;
        }
    };
    let mut reader = ipc::MessageReader::new(reader);
    loop {
        let event = events.borrow_and_update().clone();
        if let Some(event) = event {
            let event = event_for_call(&runtime.store, &call, event);
            let finished = matches!(event, Event::Final { .. } | Event::Unavailable);
            if send(&mut writer, event).await.is_err() || finished {
                return;
            }
        }
        tokio::select! {
            changed = events.changed() => { if changed.is_err() { return; } }
            message = reader.read::<ClientMsg>() => {
                if matches!(message, Ok(Some(ClientMsg::Recover { .. }))) { continue; }
                if !runtime.suspending.load(Ordering::SeqCst) && !state.closing.load(Ordering::SeqCst)
                    && !call.daemon_owned && !crate::daemon::recovery::process_alive(call.pid, call.birth.as_deref()) {
                    if let Err(error) = runtime.cancel(&call) { log(&format!("cannot cancel departed recovery caller: {error}")); }
                }
                return;
            }
        }
    }
}

struct Target {
    path: std::path::PathBuf,
    fingerprint: lifecycle::Fingerprint,
    compatible: bool,
}

async fn probe_target_capabilities() -> Result<Target> {
    let target = crate::executable::launch_path()?;
    let fingerprint = lifecycle::fingerprint_at(&target);
    // The commit step proves the target did not change since this measurement; a target that
    // cannot even be measured now has nothing to compare against.
    if fingerprint.is_unknown() {
        anyhow::bail!("cannot read the installed binary");
    }
    let mut command = tokio::process::Command::new(&target);
    crate::development::clear_client_context(command.as_std_mut());
    command.arg("--recovery-capabilities");
    command.kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(5), command.output()).await??;
    anyhow::ensure!(
        output.status.success(),
        "installed binary failed its capability probe"
    );
    let capabilities: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    anyhow::ensure!(
        capabilities["desktopProtocol"].is_u64(),
        "invalid recovery capabilities"
    );
    let current = crate::daemon::recovery::capabilities();
    let incompatible = capabilities["desktopProtocol"] != ipc::PROTOCOL_VERSION
        || capabilities["multiplexCheckpoint"] != 1
        || capabilities["recovery"] != VERSION
        || capabilities["maxSchema"].as_u64().unwrap_or(0)
            < current["maxSchema"].as_u64().unwrap_or(0)
        || capabilities["minSchema"].as_u64().unwrap_or(u64::MAX)
            > current["maxSchema"].as_u64().unwrap_or(0);
    Ok(Target {
        path: target,
        fingerprint,
        compatible: !incompatible,
    })
}

struct DaemonRestartReply {
    status: &'static str,
    reason: Option<String>,
    active_requests: usize,
}

enum Preparation {
    Committed,
    Blocked(String),
}

enum UpdateWorker {
    Idle,
    Running,
    Incompatible(lifecycle::Fingerprint),
}

/// Clears an uncommitted `ReplaceOwnBinary` intent only when no drain is active, so an existing
/// drain is never orphaned and activity-mode idle exit stays unblocked.
fn clear_idle_replacement_intent(state: &ServerState) {
    let mut intent = state.exit_intent.lock().unwrap();
    if *intent == Intent::ReplaceOwnBinary && !state.draining.load(Ordering::SeqCst) {
        intent.clear_to_exit();
    }
}

/// A temporary blocker postpones replacement while the daemon keeps accepting work.
pub(super) fn begin(state: &Arc<ServerState>) {
    let Some(runtime) = state.recovery.clone() else {
        return;
    };
    let mut worker = runtime.update_worker.lock().unwrap();
    match *worker {
        UpdateWorker::Running => return,
        UpdateWorker::Incompatible(fp) if fp == lifecycle::launch_fingerprint() => {
            drop(worker);
            clear_idle_replacement_intent(state);
            return;
        }
        _ => *worker = UpdateWorker::Running,
    }
    drop(worker);
    let state = state.clone();
    tokio::spawn(async move {
        loop {
            // Retire under the same lock an explicit restart holds when it promises a retry.
            let transition = runtime.transition.lock().await;
            if runtime.restarting(&state)
                || *state.exit_intent.lock().unwrap() != Intent::ReplaceOwnBinary
                || !crate::development::routing::replacement_compatible()
            {
                *runtime.update_worker.lock().unwrap() = UpdateWorker::Idle;
                return;
            }
            let fp = lifecycle::launch_fingerprint();

            let target = match probe_target_capabilities().await {
                Ok(target) if target.compatible => target,
                Ok(_) => {
                    log("cannot live update daemon: installed binary has incompatible recovery capabilities");
                    {
                        let mut worker = runtime.update_worker.lock().unwrap();
                        if lifecycle::launch_fingerprint() != fp {
                            continue;
                        }
                        *worker = UpdateWorker::Incompatible(fp);
                    }
                    clear_idle_replacement_intent(&state);
                    return;
                }
                Err(error) => {
                    // Keep retrying transient probe failures (such as a temporary busy/exec timeout)
                    // rather than caching them as permanent incompatibility for this fingerprint.
                    log(&format!("waiting to complete the daemon update: {error}"));
                    drop(transition);
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    continue;
                }
            };
            match runtime.prepare(&state, target).await {
                Ok(Preparation::Committed) => {
                    *runtime.update_worker.lock().unwrap() = UpdateWorker::Idle;
                    state.shutdown.notify_one();
                    return;
                }
                Ok(Preparation::Blocked(_)) => {}
                Err(error) => log(&format!("waiting to complete the daemon update: {error}")),
            }
            drop(transition);
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}

impl Runtime {
    fn restarting(&self, state: &ServerState) -> bool {
        state.closing.load(Ordering::SeqCst)
            || self.committed.load(Ordering::SeqCst)
            || self.suspending.load(Ordering::SeqCst)
    }

    async fn request_daemon_restart(
        &self,
        state: &Arc<ServerState>,
        yield_if_idle: bool,
    ) -> (DaemonRestartReply, bool) {
        let _transition = self.transition.lock().await;
        let reply = |status, reason, notify| {
            (
                DaemonRestartReply {
                    status,
                    reason,
                    active_requests: state.registry.active_count(),
                },
                notify,
            )
        };
        let blocked = |reason| reply("blocked", Some(reason), false);
        {
            let mut intent = state.exit_intent.lock().unwrap();
            if self.restarting(state) {
                return reply("restarting", None, false);
            }
            // Clear any pre-existing drain (from Stop or YieldToClient) before evaluating restart.
            // Any Stop arriving after this lock is released still owns the exit.
            if state.draining.load(Ordering::SeqCst) {
                cancel_drain(state);
                intent.clear_to_exit();
            }
        }
        let target = if yield_if_idle {
            None
        } else {
            if !crate::development::routing::replacement_compatible() {
                return blocked("installed binary is incompatible with the current fixture".into());
            }
            match probe_target_capabilities().await {
                Ok(target) => Some(target),
                Err(error) => return blocked(error.to_string()),
            }
        };
        if target.as_ref().is_some_and(|t| !t.compatible)
            && (!replacement_drain_ready(state) || state.registry.held_count() != 0)
        {
            return blocked("installed binary has incompatible recovery capabilities".into());
        }
        if target.as_ref().is_none_or(|t| !t.compatible) {
            let _submitting = self.submissions.lock().await;
            let Ok(_admission) =
                tokio::time::timeout(Duration::from_secs(15), self.close_admission()).await
            else {
                return blocked("timed out waiting for active request admission".into());
            };
            let mut intent = state.exit_intent.lock().unwrap();
            if *intent == Intent::Stop {
                return blocked("restart interrupted by explicit stop".into());
            }
            if !replacement_drain_ready(state)
                || state.registry.held_count() != 0
                || self.is_restoring()
            {
                return blocked(
                    if yield_if_idle {
                        "cannot switch to a different AskHuman binary while requests are active"
                    } else {
                        "installed binary has incompatible recovery capabilities"
                    }
                    .into(),
                );
            }
            if let Some(target) = target {
                if !lifecycle::fingerprint_at(&target.path).same_as(&target.fingerprint) {
                    return blocked("update target changed during handoff".into());
                }
                intent.override_for_restart();
            } else {
                *intent = Intent::YieldToClient;
            }
            if state.draining.load(Ordering::SeqCst) {
                cancel_drain(state);
            }
            state.draining.store(true, Ordering::SeqCst);
            return reply("restarting", None, true);
        }
        {
            let mut worker = self.update_worker.lock().unwrap();
            if matches!(*worker, UpdateWorker::Incompatible(_)) {
                *worker = UpdateWorker::Idle;
            }
        }
        let result = match self.blocking_reason(state) {
            Ok(None) => {
                {
                    let mut intent = state.exit_intent.lock().unwrap();
                    if *intent == Intent::Stop {
                        return blocked("restart interrupted by explicit stop".into());
                    }
                    intent.override_for_restart();
                }
                self.prepare(state, target.unwrap()).await
            }
            Ok(Some(reason)) => Ok(Preparation::Blocked(reason)),
            Err(error) => Err(error),
        };
        let mut intent = state.exit_intent.lock().unwrap();
        if *intent == Intent::Stop {
            return blocked("restart interrupted by explicit stop".into());
        }
        let reason = match result {
            Ok(Preparation::Committed) => return reply("restarting", None, true),
            Ok(Preparation::Blocked(reason))
                if lifecycle::launch_fingerprint().differs_from(&state.startup_fp) =>
            {
                if state.draining.load(Ordering::SeqCst) {
                    cancel_drain(state);
                }
                intent.override_for_restart();
                drop(intent);
                begin(state);
                return reply("deferred", Some(reason), false);
            }
            Err(error) if lifecycle::launch_fingerprint().differs_from(&state.startup_fp) => {
                if state.draining.load(Ordering::SeqCst) {
                    cancel_drain(state);
                }
                intent.override_for_restart();
                drop(intent);
                begin(state);
                return reply("deferred", Some(error.to_string()), false);
            }
            Ok(Preparation::Blocked(reason)) => reason,
            Err(error) => error.to_string(),
        };
        if state.draining.load(Ordering::SeqCst) {
            cancel_drain(state);
        }
        intent.clear_to_exit();
        blocked(reason)
    }

    fn blocking_reason(&self, state: &ServerState) -> Result<Option<String>> {
        if self.is_restoring() {
            return Ok(Some("daemon is still restoring requests".into()));
        }
        if self.store.has_legacy_waiters()? {
            return Ok(Some(
                "legacy caller(s) without recovery support are waiting".into(),
            ));
        }
        if self.store.pending_daemon_results()? {
            return Ok(Some("pending daemon-side request writes".into()));
        }
        if state
            .registry
            .in_flight_entries()
            .iter()
            .any(|entry| entry.request().recovery.is_none())
        {
            return Ok(Some(
                "legacy caller(s) without recovery support are waiting".into(),
            ));
        }
        if state
            .registry
            .in_flight_confirm_entries()
            .iter()
            .any(|entry| entry.pairing.is_none() && entry.coordinator.recovery().is_none())
        {
            return Ok(Some(
                "a confirmation without recovery support is waiting".into(),
            ));
        }
        if !state.popup_inbox.lock().unwrap().can_suspend() {
            return Ok(Some("popup host cannot suspend right now".into()));
        }
        for entry in state
            .registry
            .in_flight_entries()
            .into_iter()
            .map(InteractionEntry::Ask)
            .chain(
                state
                    .registry
                    .in_flight_confirm_entries()
                    .into_iter()
                    .map(InteractionEntry::Confirm),
            )
        {
            let gui = match &entry {
                InteractionEntry::Remote(_) => unreachable!("owned request iterator"),
                InteractionEntry::Ask(entry) => entry.gui_connected.load(Ordering::SeqCst),
                InteractionEntry::Confirm(entry) => entry.gui_connected.load(Ordering::SeqCst),
            };
            if gui
                && state
                    .popup_inbox
                    .lock()
                    .unwrap()
                    .get(entry.request_id())
                    .is_none()
                && !inbox::retained_popup(&entry)
            {
                return Ok(Some("an independent popup cannot suspend right now".into()));
            }
        }
        Ok(None)
    }

    async fn prepare(&self, state: &Arc<ServerState>, target: Target) -> Result<Preparation> {
        let mut event = serde_json::to_value(Event::Updating)?;
        let _submitting = self.submissions.lock().await;
        let Ok(admission) =
            tokio::time::timeout(Duration::from_secs(15), self.close_admission()).await
        else {
            return Ok(Preparation::Blocked(
                "timed out waiting for active request admission".into(),
            ));
        };
        if let Some(reason) = self.blocking_reason(state)? {
            return Ok(Preparation::Blocked(reason));
        }
        {
            let intent = state.exit_intent.lock().unwrap();
            anyhow::ensure!(
                *intent == Intent::ReplaceOwnBinary,
                "update interrupted by explicit stop"
            );
            let host = state.popup_inbox.lock().unwrap();
            if !host.can_suspend() {
                return Ok(Preparation::Blocked(
                    "popup host cannot suspend right now".into(),
                ));
            }
            self.suspending.store(true, Ordering::SeqCst);
        }
        crate::daemon::recovery::set_handoff(true);
        state.draining.store(true, Ordering::SeqCst);
        let contexts: Vec<_> = self
            .workers
            .lock()
            .unwrap()
            .values()
            .map(|worker| worker.context.clone())
            .collect();
        for context in &contexts {
            context.begin_recovery();
            context.suspend();
        }
        let announcement = state.popup_announcement.begin();
        event["handoffId"] = announcement.clone().into();
        let updating = ServerMsg::Recovery {
            version: VERSION,
            event,
        };
        let popup_connections = announce_popup_update(state, updating);
        broadcast_tray_state(state);
        // `suspending` is already raised, so a router that finishes connecting from here on is not
        // installed: whoever connected it pauses it before letting go of its slot (see
        // `conn_slot`). `settled` waits for connects that were already under way (bounded by their
        // own timeouts), so once it returns every router there will be is installed and ours to
        // pause. Connects that have not started yet see the flag and never begin.
        let (dingtalk, feishu, telegram, slack) = tokio::join!(
            state.dd_router.settled(),
            state.fs_router.settled(),
            state.tg_router.settled(),
            state.sl_router.settled(),
        );
        if let Some(router) = dingtalk {
            router.pause().await;
        }
        if let Some(router) = feishu {
            router.pause().await;
        }
        if let Some(router) = telegram {
            router.pause().await;
        }
        if let Some(router) = slack {
            router.pause().await;
        }
        for entry in state.registry.in_flight_entries() {
            if !entry.coordinator.is_finalizing() {
                entry.coordinator.suspend();
            }
        }
        for entry in state.registry.in_flight_confirm_entries() {
            if !entry.coordinator.is_terminal() {
                entry.pause.notify_waiters();
            }
        }
        let prepared = async {
            let boundary_started = Instant::now();
            loop {
                anyhow::ensure!(
                    boundary_started.elapsed() < Duration::from_secs(30),
                    "waiting for active state writes before updating"
                );
                if *state.exit_intent.lock().unwrap()
                    != super::super::handoff::Intent::ReplaceOwnBinary
                {
                    anyhow::bail!("update interrupted by explicit stop");
                }
                let finalizing = self
                    .store
                    .requests()?
                    .iter()
                    .any(|saved| saved.decision.is_some() && saved.outcome.is_none());
                if contexts.iter().all(|context| context.is_quiescent())
                    && state
                        .popup_announcement
                        .delivered(&announcement, popup_connections)
                    && !finalizing
                    && !self.store.pending_daemon_results()?
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            for context in &contexts {
                context.flush()?;
            }
            // Initial lease publication may have failed; handoff must persist the current host.
            self.store
                .set_metadata("popup/host", &state.popup_inbox.lock().unwrap().saved())?;
            self.store
                .set_metadata("popup/focus", &*state.popup_focus.lock().unwrap())?;
            // Waits for a gateway that is still being built (it finds the handoff under way and
            // shuts itself down), then suspends the installed one.
            if let Some(slot) = state.ios.settled().await {
                slot.gateway.suspend().await.map_err(anyhow::Error::msg)?;
                state.ios.invalidate();
            }
            self.store
                .set_metadata("multiplex_checkpoint", &state.remote.checkpoint(state))?;
            anyhow::ensure!(
                lifecycle::fingerprint_at(&target.path).same_as(&target.fingerprint),
                "update target changed during handoff"
            );
            let intent = state.exit_intent.lock().unwrap();
            anyhow::ensure!(
                *intent == Intent::ReplaceOwnBinary,
                "update interrupted by explicit stop"
            );
            #[cfg(windows)]
            super::super::handoff::prepare()?;
            self.committed.store(true, Ordering::SeqCst);
            drop(intent);
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if let Err(error) = prepared {
            self.resume_surfaces(state).await;
            drop(admission);
            return Err(error);
        }
        // Requests accepted at the final boundary remain on disk for the successor.
        drop(admission);
        Ok(Preparation::Committed)
    }

    pub async fn repair_surfaces(&self, state: &Arc<ServerState>) {
        if self.is_restoring()
            || self.suspending.load(Ordering::SeqCst)
            || state.closing.load(Ordering::SeqCst)
        {
            return;
        }
        let config = state.config_snapshot();
        let popup = popup_should_dispatch(&config, has_display());
        for entry in state.registry.in_flight_entries() {
            let Some(context) = entry.request().recovery.as_ref() else {
                continue;
            };
            if !context.is_recovering()
                || !context.is_ready()
                || !context.can_restart_surfaces()
                || entry.coordinator.is_finalizing()
            {
                continue;
            }
            let Some(_operation) = context.operation() else {
                continue;
            };
            let mut warnings: Writer = Box::new(tokio::io::sink());
            attach_im_channels(
                &entry,
                state,
                &mut warnings,
                Lang::resolve(&entry.show.lang),
                popup,
                None,
                false,
                None,
                None,
            )
            .await;
            // While hosts keep failing to start no popup can be backed, so leave the surface for a
            // later pass instead of registering one that would wait for a host that is not coming.
            if popup
                && !entry.coordinator.has_channel("popup")
                && !inbox::popup_launch_blocked(state)
            {
                entry
                    .coordinator
                    .register(Arc::new(GuiHelperPopupChannel::new(
                        entry.request_id.clone(),
                        entry.gui.clone(),
                    )));
                if !dispatch_popup(&entry, state, "", false) {
                    // Hosts started failing between the check and the dispatch.
                    inbox::fail_surface(&InteractionEntry::Ask(entry.clone()));
                }
            }
        }
        for entry in state.registry.in_flight_confirm_entries() {
            let Some(context) = entry.coordinator.recovery() else {
                continue;
            };
            if !context.is_recovering()
                || !context.is_ready()
                || !context.can_restart_surfaces()
                || entry.coordinator.is_terminal()
            {
                continue;
            }
            let Some(_operation) = context.operation() else {
                continue;
            };
            let popup_available = popup
                || (config.channels.auto_activation
                    && mac_admitted(state, &entry.request_id).await);
            let candidates = confirm_im_candidates(&entry, state, &config, popup_available);
            let retry: Vec<_> = candidates
                .into_iter()
                .filter(|channel| entry.retry_delivery(channel))
                .collect();
            attach_confirm_im_channels(&entry, state, &config, &retry).await;
            if popup && !inbox::popup_launch_blocked(state) && entry.retry_delivery("popup") {
                let entry = InteractionEntry::Confirm(entry);
                if !dispatch_interaction_popup(entry.clone(), state, "", false) {
                    // Hosts started failing between the check and the dispatch.
                    inbox::fail_surface(&entry);
                }
            }
        }
    }

    pub async fn resume_surfaces(&self, state: &Arc<ServerState>) {
        if let Err(error) = self
            .store
            .set_metadata("multiplex_checkpoint", &Option::<()>::None)
        {
            log(&format!(
                "cannot discard aborted multiplex checkpoint: {error}"
            ));
        }
        self.committed.store(false, Ordering::SeqCst);
        for worker in self.workers.lock().unwrap().values() {
            worker.context.resume();
        }
        self.suspending.store(false, Ordering::SeqCst);
        crate::daemon::recovery::set_handoff(false);
        {
            let intent = state.exit_intent.lock().unwrap();
            if *intent != Intent::Stop {
                state.draining.store(false, Ordering::SeqCst);
            }
        }
        if state.closing.load(Ordering::SeqCst) {
            return;
        }
        state.dd_router.invalidate();
        state.fs_router.invalidate();
        state.tg_router.invalidate();
        state.sl_router.invalidate();
        ensure_ios_gateway(state).await;
        let config = state.config_snapshot();
        for entry in state.registry.in_flight_confirm_entries() {
            if !entry.coordinator.is_terminal() {
                let popup_ready =
                    entry.is_ready("popup") && entry.gui_connected.load(Ordering::SeqCst);
                entry.delivery.lock().unwrap().clear();
                if popup_ready && popup_should_dispatch(&config, has_display()) {
                    entry.start_delivery("popup");
                    entry.mark_ready("popup", String::new());
                }
            }
        }
        self.repair_surfaces(state).await;
        broadcast_popup_state(
            state,
            ServerMsg::Recovery {
                version: VERSION,
                event: serde_json::to_value(Event::Updated).unwrap(),
            },
        );
        broadcast_tray_state(state);
    }
}

#[tokio::test]
async fn blocked_restart_clears_yield_to_client_drain() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = test_state(dir.path());
    let runtime = Runtime::open_at(&dir.path().join("requests.sqlite3"), &state.registry).unwrap();
    Arc::get_mut(&mut state).unwrap().recovery = Some(runtime.clone());
    *state.exit_intent.lock().unwrap() = Intent::YieldToClient;
    begin_drain(&state);
    assert!(state.draining.load(Ordering::SeqCst));
    let (reply, shutdown) = runtime.request_daemon_restart(&state, true).await;
    assert_eq!(reply.status, "blocked");
    assert!(!shutdown);
    assert!(!state.draining.load(Ordering::SeqCst));
    assert_eq!(*state.exit_intent.lock().unwrap(), Intent::Exit);
}

#[tokio::test]
async fn idle_yield_survives_a_disconnected_restart_caller() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = test_state(dir.path());
    let runtime = Runtime::open_at(&dir.path().join("requests.sqlite3"), &state.registry).unwrap();
    Arc::get_mut(&mut state).unwrap().recovery = Some(runtime.clone());
    *state.exit_intent.lock().unwrap() = Intent::Stop;
    begin_drain(&state);
    let (reply, shutdown) = runtime.request_daemon_restart(&state, true).await;
    assert_eq!(reply.status, "blocked");
    assert!(!shutdown);
    assert!(!state.draining.load(Ordering::SeqCst));
    assert_eq!(*state.exit_intent.lock().unwrap(), Intent::Exit);

    runtime.restoring.store(false, Ordering::SeqCst);
    let (caller, writer) = tokio::io::duplex(256);
    drop(caller);
    handle(
        VERSION,
        serde_json::to_value(ClientOperation::DaemonRestart {
            yield_if_idle: true,
        })
        .unwrap(),
        Box::new(tokio::io::empty()),
        Box::new(writer),
        &state,
    )
    .await;
    assert_eq!(*state.exit_intent.lock().unwrap(), Intent::YieldToClient);
    assert!(state.draining.load(Ordering::SeqCst));
    tokio::select! {
        biased;
        _ = state.shutdown.notified() => {}
        _ = std::future::ready(()) => panic!("lost shutdown on write failure"),
    }
}

#[tokio::test]
async fn late_stop_cannot_abort_a_committed_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = test_state(dir.path());
    let runtime = Runtime::open_at(&dir.path().join("requests.sqlite3"), &state.registry).unwrap();
    Arc::get_mut(&mut state).unwrap().recovery = Some(runtime.clone());
    *state.exit_intent.lock().unwrap() = Intent::ReplaceOwnBinary;
    runtime.suspending.store(true, Ordering::SeqCst);
    runtime.committed.store(true, Ordering::SeqCst);
    assert!(!request_stop(&state, true, "stop"));
    runtime.abort_update(&state).await;
    assert_eq!(*state.exit_intent.lock().unwrap(), Intent::ReplaceOwnBinary);
    assert!(runtime.committed.load(Ordering::SeqCst));
    assert!(runtime.suspending.load(Ordering::SeqCst));
}

#[cfg(test)]
mod replay_entries_tests {
    use super::*;
    use serde_json::json;

    const NOW: u64 = 2_000_000;

    fn task(session: &str, note: bool) -> TaskRequest {
        serde_json::from_value(json!({
            "message": {"text": "Report"},
            "questions": [{"message": "Anything else?", "predefinedOptions": ["Done"]}],
            "isMarkdown": true, "source": "Codex", "lang": "en",
            "async": note, "agentKind": "codex", "agentSessionId": session, "fromMcp": true,
        }))
        .unwrap()
    }

    /// An ask that was answered (or cancelled) at `finished`.
    fn ask(id: &str, session: &str, finished: u64, action: &str) -> Saved {
        Saved {
            finished_at_ms: Some(finished),
            request: Request {
                id: id.into(),
                task: Task::Ask(Box::new(task(session, false))),
                show: None,
                created_at_ms: finished - 1_000,
            },
            decision: Some(
                json!({"answer": {"action": action, "answers": [], "sourceChannelId": "popup"}}),
            ),
            outcome: Some(Outcome::Ask(crate::app::RenderOutcome {
                stdout: id.into(),
                stderr: None,
                exit_code: 0,
            })),
        }
    }

    /// A note submission that was accepted at `created`.
    fn note(session: &str, created: u64) -> Saved {
        Saved {
            finished_at_ms: None,
            request: Request {
                id: format!("note-{created}"),
                task: Task::Ask(Box::new(task(session, true))),
                show: None,
                created_at_ms: created,
            },
            decision: None,
            outcome: None,
        }
    }

    fn replayed(saved: &[Saved], session: &str) -> Option<String> {
        let mut cache = ask_dedup::ReplayCache::new();
        for (key, entry) in replay_entries(saved, NOW) {
            cache.put(&key, entry);
        }
        let fingerprint = ask_dedup::fingerprint(&task(session, false));
        cache
            .get_fresh(
                &ask_dedup::session_key(&task(session, false)).unwrap(),
                &fingerprint,
                Instant::now(),
            )
            .map(|hit| hit.request_id)
    }

    #[test]
    fn a_cancelled_recovery_explains_why_the_ask_ended() {
        let result = saved_ask_result(Outcome::Cancelled);
        assert_eq!(result.exit_code, 3);
        assert!(result.stdout.is_empty());
        let reason = result.stderr.unwrap();
        assert!(reason.contains("cancelled") && reason.contains("show_last"));
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn coalesced_calls_share_the_answer_but_only_one_gets_the_numbered_batch() {
        use crate::agents::interject::{InterjectStore, PollOutcome};
        use crate::onboarding::testutil;

        // This is an ordinary history-enabled ask, isolated from the user's history.
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "coalesced_calls_share_the_answer_but_only_one_gets_the_numbered_batch",
            );
        }
        for (numbered, cancelled, fail_write) in [
            (false, 0, false),
            (true, 0, false),
            (true, 1, false),
            (true, 2, false),
            (true, 2, true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("requests.sqlite3");
            let mut state = test_state(dir.path());
            let runtime = Runtime::open_at(&path, &state.registry).unwrap();
            // test_state starts in drain mode. Admit a real follower on a restored
            // runtime while keeping the isolated daemon's popup surface disabled.
            let server = Arc::get_mut(&mut state).unwrap();
            server.recovery = Some(runtime.clone());
            let config = server.config.get_mut().unwrap();
            config.experimental.agent_notes = true;
            config.channels.popup.enabled = false;
            server.draining.store(false, Ordering::SeqCst);
            runtime.restore(&state).await.unwrap();
            let original = Call::new();
            let follower = Call::new();
            let task = task("session", false);
            let request = Request {
                id: original.id.clone(),
                task: Task::Ask(Box::new(task.clone())),
                show: None,
                created_at_ms: NOW,
            };
            runtime
                .store
                .accept(&request, &original, "original")
                .unwrap();
            let context = RequestContext::new(runtime.store.clone(), request.id.clone(), false);
            let source = SessionInterjections::for_task(&state, &task, None);
            assert!(source.is_some());
            let (entry, mut answers) = state
                .registry
                .create_recoverable(task.clone(), None, None, context.clone(), source)
                .unwrap();
            // Supply the worker's shared notification without starting a real prompt.
            let (events, first) = watch::channel(None);
            runtime.workers.lock().unwrap().insert(
                request.id.clone(),
                Arc::new(Worker {
                    context,
                    tasks: Mutex::default(),
                    events: events.clone(),
                    caller: Mutex::default(),
                }),
            );
            // The recoverable follower must outrank even an earlier legacy socket.
            let (attached, legacy_rx) = state
                .registry
                .try_attach(
                    entry.session_key.as_deref().unwrap(),
                    &entry.coalesce_fingerprint,
                )
                .unwrap();
            let legacy = legacy_waiter(&task, &attached).unwrap().unwrap();
            let legacy_call = legacy.call.clone();
            let second = runtime
                .submit(&follower, request.task.clone(), &state)
                .await
                .unwrap();
            assert_eq!(runtime.store.active_calls(&request.id).unwrap(), 3);
            if numbered {
                state
                    .interject
                    .append_feishu("session", "numbered", "owner");
            }
            state.interject.append("session", "ordinary", vec![], None);
            let mut result = ChannelResult::cancel("popup");
            result.action = ChannelAction::Send;
            result.answers.push(crate::models::QuestionAnswer {
                user_input: Some("shared answer".into()),
                ..Default::default()
            });
            assert!(entry.coordinator.try_submit(result));
            let answer = answers.recv().await.unwrap();
            for call in [&original, &follower].into_iter().take(cancelled) {
                runtime.cancel(call).unwrap();
            }
            assert_eq!(
                runtime.store.active_calls(&request.id).unwrap(),
                (3 - cancelled) as u64
            );
            let answer = save_ask(&entry, answer).await;
            let queue_path = dir.path().join("interject.json");
            if cancelled == 2 {
                // A restart before the only remaining socket writes its final
                // frame must recover the reserved batch with one warning.
                assert!(completed_interjections(&runtime.store, &request.id)
                    .unwrap()
                    .is_empty());
                assert!(state.interject_receipt_trace.lock().unwrap().is_empty());
                assert!(matches!(
                    state.interject.poll_codex("session"),
                    PollOutcome::None
                ));
                let restored = InterjectStore::load_reconciled(&queue_path, |id| {
                    completed_interjections(&runtime.store, id)
                });
                let batch = restored.snapshot("session");
                assert_eq!(batch.len(), 2);
                assert!(batch[0]
                    .1
                    .message
                    .starts_with("numbered\n[AskHuman recovery]"));
                assert_eq!(batch[1].1.message, "ordinary");
            }
            let outcome = Outcome::Ask(answer.clone());
            events.send_replace(Some(Event::Final {
                outcome: outcome.clone(),
            }));
            let check = |index: usize, stdout: &str| {
                assert!(stdout.contains("shared answer"));
                assert_eq!(stdout.contains("numbered"), numbered && index == cancelled);
                assert_eq!(stdout.contains("ordinary"), !numbered || index == cancelled);
            };
            for (index, (call, receiver)) in [(&original, first), (&follower, second)]
                .into_iter()
                .enumerate()
            {
                let event = receiver.borrow().clone().unwrap();
                let Event::Final {
                    outcome: Outcome::Ask(answer),
                } = event_for_call(&runtime.store, call, event)
                else {
                    panic!("missing shared answer");
                };
                check(index, &answer.stdout);
            }
            // Keep input open so a broken output tests the final write, not EOF.
            let (_input, reader) = tokio::io::duplex(1);
            let (client, writer) = tokio::io::duplex(1024);
            let serving = handle_coalesced(
                attached,
                legacy_rx,
                Box::new(BufReader::new(reader)),
                Box::new(writer),
                Some(legacy),
            );
            let receive = async {
                let mut client = BufReader::new(client);
                assert!(matches!(
                    ipc::read_msg(&mut client).await.unwrap(),
                    Some(ServerMsg::Accepted { .. })
                ));
                if fail_write {
                    drop(client);
                    entry.broadcast_outcome(&answer);
                    return;
                }
                entry.broadcast_outcome(&answer);
                let Some(ServerMsg::Final {
                    stdout,
                    exit_code: 0,
                }) = ipc::read_msg(&mut client).await.unwrap()
                else {
                    panic!("missing legacy answer");
                };
                check(2, &stdout);
            };
            tokio::join!(serving, receive);
            if cancelled == 2 {
                let completed = completed_interjections(&runtime.store, &request.id).unwrap();
                assert_eq!(
                    state.interject_receipt_trace.lock().unwrap().len(),
                    usize::from(!fail_write)
                );
                if fail_write {
                    assert!(completed.is_empty());
                    let PollOutcome::Message {
                        delivery,
                        receipt_channels,
                    } = state.interject.poll_codex("session")
                    else {
                        panic!("lost the batch after a failed final write");
                    };
                    assert_eq!(delivery.text, "numbered\n\nordinary");
                    assert_eq!(receipt_channels, ["feishu"]);
                    assert_eq!(
                        InterjectStore::load_from(&queue_path).queued_text("session"),
                        delivery.text
                    );
                } else {
                    assert_eq!(completed.len(), 2);
                    assert!(state.interject.snapshot("session").is_empty());
                }
            }
            let mut impostor = original.clone();
            impostor.secret = Call::new().secret;
            assert!(matches!(
                event_for_call(
                    &runtime.store,
                    &impostor,
                    Event::Final {
                        outcome: outcome.clone()
                    }
                ),
                Event::Unavailable
            ));

            // Neither an acknowledgement nor a repeated finalizer can move the batch.
            if let Some(recipient) = [&original, &follower].get(cancelled) {
                runtime.store.delivered(recipient).unwrap();
            }
            runtime.store.finish(&request.id, &outcome).unwrap();
            drop((entry, state, runtime));
            let reopened = Store::open(&path).unwrap();
            for (index, call) in [&original, &follower, &legacy_call].into_iter().enumerate() {
                let saved = reopened.resume(call, None).unwrap().unwrap();
                assert_eq!(saved.request_id, request.id);
                let failed_legacy = index == 2 && fail_write;
                assert_eq!(saved.cancelled, index < cancelled || failed_legacy);
                assert_eq!(
                    saved.delivered,
                    !failed_legacy && (index == cancelled || index == 2)
                );
                let Some(Outcome::Ask(answer)) = saved.outcome else {
                    panic!("missing recovered answer");
                };
                check(index, &answer.stdout);
            }
            let late_call = Call::new();
            let late = reopened.attach(&request.id, &late_call, "late").unwrap();
            let Some(Outcome::Ask(answer)) = late.outcome else {
                panic!("missing answer for late attachment");
            };
            check(3, &answer.stdout);
            let resumed = reopened.resume(&late_call, Some("late")).unwrap().unwrap();
            let Some(Outcome::Ask(answer)) = resumed.outcome else {
                panic!("missing answer after the late caller reconnects");
            };
            check(3, &answer.stdout);
        }
    }

    #[test]
    fn a_recent_answer_is_rebuilt_and_a_later_one_replaces_it() {
        let saved = [
            ask("first", "s", NOW - 40_000, "send"),
            ask("second", "s", NOW - 10_000, "send"),
        ];
        assert_eq!(replayed(&saved, "s").as_deref(), Some("second"));
    }

    #[test]
    fn cancelled_and_expired_asks_are_not_rebuilt() {
        let window = ask_dedup::REPLAY_WINDOW.as_millis() as u64;
        assert!(replayed(&[ask("cancelled", "s", NOW - 10_000, "cancel")], "s").is_none());
        assert!(replayed(&[ask("old", "s", NOW - window - 1_000, "send")], "s").is_none());
    }

    #[test]
    fn a_note_sent_after_the_answer_supersedes_it() {
        let saved = [
            ask("answered", "s", NOW - 40_000, "send"),
            note("s", NOW - 30_000),
        ];
        assert!(replayed(&saved, "s").is_none());
    }

    #[test]
    fn a_note_sent_before_the_answer_or_by_another_conversation_does_not() {
        let before = [
            note("s", NOW - 50_000),
            ask("answered", "s", NOW - 40_000, "send"),
        ];
        assert_eq!(replayed(&before, "s").as_deref(), Some("answered"));

        let other = [
            ask("answered", "s", NOW - 40_000, "send"),
            note("other", NOW - 30_000),
        ];
        assert_eq!(replayed(&other, "s").as_deref(), Some("answered"));
    }

    #[test]
    fn an_answer_given_after_the_note_is_replayable_again() {
        let saved = [
            ask("before", "s", NOW - 60_000, "send"),
            note("s", NOW - 50_000),
            ask("after", "s", NOW - 10_000, "send"),
        ];
        assert_eq!(replayed(&saved, "s").as_deref(), Some("after"));
    }
}
