//! Stable recovery transport for a caller that stays alive while its daemon is replaced.

use super::*;
use crate::daemon::recovery::{Call, ClientOperation, Event, Outcome, Task, VERSION};

pub(crate) async fn available() -> bool {
    request_status()
        .await
        .is_some_and(|status| status.recovery_version == VERSION)
}

pub(super) fn ask_enabled(task: &crate::ipc::TaskRequest) -> bool {
    task.message.development.is_none()
        && !crate::agents::failure::is_card_id(task.native_request_id.as_deref())
}

pub(super) async fn confirm(task: crate::ipc::ConfirmTask) -> Option<crate::models::ConfirmResult> {
    match run(Task::Confirm(Box::new(task)), None).await {
        Outcome::Confirm(result) => Some(result),
        _ => None,
    }
}

struct CancelOnDrop {
    call: Call,
    finished: bool,
    generation: usize,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if self.finished
            || (self.call.daemon_owned
                && (crate::daemon::recovery::handoff_in_progress()
                    || self.generation != crate::daemon::recovery::daemon_generation()))
        {
            return;
        }
        if let Err(error) = self.call.persist_cancellation() {
            eprintln!("askhuman: cannot retain request cancellation: {error}");
        }
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let call = self.call.clone();
            runtime.spawn(async move {
                loop {
                    if available().await {
                        if let Ok((mut reader, mut writer)) = connect_split().await {
                            if write_operation(
                                &mut writer,
                                ClientOperation::Cancel { call: call.clone() },
                            )
                            .await
                            .is_ok()
                            {
                                if let Ok(Some(ServerMsg::Recovery {
                                    version: VERSION,
                                    event,
                                })) = ipc::read_msg::<_, ServerMsg>(&mut reader).await
                                {
                                    if matches!(
                                        serde_json::from_value::<Event>(event),
                                        Ok(Event::Updated)
                                    ) {
                                        call.forget_cancellation();
                                        return;
                                    }
                                }
                            }
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            });
        }
    }
}

async fn write_operation(
    writer: &mut OwnedWriteHalf,
    operation: ClientOperation,
) -> std::io::Result<()> {
    ipc::write_msg(
        writer,
        &ClientMsg::Recover {
            version: VERSION,
            operation: serde_json::to_value(operation)?,
        },
    )
    .await
}

/// What one Status probe says about the daemon.
#[derive(Debug, PartialEq, Eq)]
enum Probe {
    /// It answered.
    Alive,
    /// Nothing is listening (absent, or refusing because it is out of room to accept).
    Absent,
    /// It accepted the connection and did not answer in time: alive but wedged.
    Silent,
    /// Anything else (permission denied, a malformed reply): starting another daemon would not help.
    Unknown,
}

fn classify(result: &std::io::Result<Option<crate::ipc::StatusInfo>>) -> Probe {
    match result {
        Ok(Some(_)) => Probe::Alive,
        Ok(None) => Probe::Absent,
        Err(error) if error.kind() == ErrorKind::TimedOut => Probe::Silent,
        Err(_) => Probe::Unknown,
    }
}

/// Which daemon instance owns the endpoint, as far as `daemon.json` can say: process id and start
/// time. A replaced or restarted daemon has a different one.
type Identity = Option<(u32, u64)>;

fn daemon_identity() -> Identity {
    lifecycle::read_meta().map(|meta| (meta.pid, meta.started_at))
}

/// Whether the daemon that was diagnosed is still the one in front of us. Without an identity
/// there is nothing to compare, so the answer is no.
fn same_instance(diagnosed: Identity, now: Identity) -> bool {
    diagnosed.is_some() && diagnosed == now
}

/// Recovery bootstraps through Status, so an older surviving CLI never asks a newer daemon to
/// replace itself merely because their executable fingerprints differ.
pub(crate) async fn start_if_missing() {
    let diagnosed = daemon_identity();
    let first = classify(&request_status_result().await);
    restore(first, diagnosed).await;
}

/// `available`, but a daemon that accepts connections and does not answer gets the chance to be
/// replaced before the caller settles for another transport (or gives up on this one).
pub(crate) async fn available_or_restore() -> bool {
    let diagnosed = daemon_identity();
    match request_status_result().await {
        Ok(Some(status)) => status.recovery_version == VERSION,
        Err(error) if error.kind() == ErrorKind::TimedOut => {
            restore(Probe::Silent, diagnosed).await;
            available().await
        }
        _ => false,
    }
}

/// Act on a first probe that found no usable daemon.
///
/// A daemon that does not answer is not left alone forever, but replacing one is destructive, so
/// it takes more than one bad moment: the second probe happens under the cross-process spawn lock
/// (siblings queue instead of racing, and the holder waits for readiness before releasing it), the
/// lock must really be held, and `daemon.json` must still name the instance that was diagnosed, so
/// a successor a sibling just started is never mistaken for the wedged one. Two silent probes in a
/// row replace it; so does a job that is alive yet stays unreachable after a start. The spawn
/// ladder of `ensure_running` does the same for the Hello path, which this one cannot use because
/// it must not send a Hello.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WaitStatusOutcome {
    Ready,
    Unreachable,
    /// Socket/status access failed for a non-absence reason (e.g. PermissionDenied): do not replace.
    Blocked,
}

async fn restore(first: Probe, diagnosed: Identity) {
    restore_with(
        first,
        diagnosed,
        acquire_spawn_lock,
        || async { classify(&request_status_result().await) },
        spawn::spawn_detached,
        |outcome| wait_for_status(Duration::from_secs(5), outcome),
        daemon_identity,
        replace,
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn restore_with<L, LFut, P, PFut, S, SFut, W, WFut, R, RFut>(
    first: Probe,
    diagnosed: Identity,
    mut acquire_lock: L,
    mut probe_second: P,
    mut do_spawn: S,
    mut wait_status: W,
    mut current_identity: impl FnMut() -> Identity,
    mut do_replace: R,
) where
    L: FnMut() -> LFut,
    LFut: std::future::Future<Output = SpawnLock>,
    P: FnMut() -> PFut,
    PFut: std::future::Future<Output = Probe>,
    S: FnMut(spawn::SpawnPolicy, std::sync::Arc<crate::file_lock::FileLock>) -> SFut,
    SFut: std::future::Future<Output = std::io::Result<spawn::SpawnOutcome>>,
    W: FnMut(spawn::SpawnOutcome) -> WFut,
    WFut: std::future::Future<Output = WaitStatusOutcome>,
    R: FnMut(std::sync::Arc<crate::file_lock::FileLock>) -> RFut,
    RFut: std::future::Future<Output = ()>,
{
    if matches!(first, Probe::Alive | Probe::Unknown) {
        return;
    }
    // Never register or replace a daemon without holding the cross-process spawn lock.
    let spawn_lock = match acquire_lock().await {
        SpawnLock::Acquired(lock) => lock,
        SpawnLock::TimedOut | SpawnLock::IoError(_) => return,
    };
    let second = probe_second().await;
    match second {
        Probe::Alive | Probe::Unknown => {}
        Probe::Absent => {
            let outcome = match do_spawn(spawn::SpawnPolicy::ReuseAlive, spawn_lock.clone()).await {
                Ok(outcome) => outcome,
                Err(error) => {
                    eprintln!("askhuman: waiting to restore the daemon: {error}");
                    return;
                }
            };
            if wait_status(outcome).await == WaitStatusOutcome::Unreachable
                && matches!(outcome, spawn::SpawnOutcome::ReusedAlive { .. })
                && same_instance(diagnosed, current_identity())
            {
                do_replace(spawn_lock.clone()).await;
            }
        }
        Probe::Silent => {
            if first == Probe::Silent && same_instance(diagnosed, current_identity()) {
                do_replace(spawn_lock.clone()).await;
            }
        }
    }
}

/// Tear the wedged daemon down and start a fresh one. Only a platform service manager can do that
/// (launchd on macOS); elsewhere a second daemon would just lose the single-instance lock, so the
/// caller keeps retrying instead.
async fn replace(spawn_lock: std::sync::Arc<crate::file_lock::FileLock>) {
    if !cfg!(target_os = "macos") {
        return;
    }
    eprintln!("askhuman: the daemon does not answer; replacing it");
    match spawn::spawn_detached(spawn::SpawnPolicy::Replace, spawn_lock).await {
        Ok(outcome) => {
            let _ = wait_for_status(Duration::from_secs(5), outcome).await;
        }
        Err(error) => eprintln!("askhuman: cannot replace the daemon: {error}"),
    }
}

/// Poll Status until the daemon answers, a managed process fails, access is blocked, or `max` elapses.
async fn wait_for_status(max: Duration, outcome: spawn::SpawnOutcome) -> WaitStatusOutcome {
    wait_for_status_with(
        |limit| within(limit, "Status", status_exchange()),
        spawn::spawned_process_exited_async,
        outcome,
        max,
        Duration::from_millis(50),
        Duration::from_millis(200),
    )
    .await
}

async fn wait_for_status_with<P, PFut, E, EFut>(
    mut probe_status: P,
    mut check_exited: E,
    outcome: spawn::SpawnOutcome,
    max: Duration,
    poll_interval: Duration,
    exit_check_interval: Duration,
) -> WaitStatusOutcome
where
    P: FnMut(Duration) -> PFut,
    PFut: std::future::Future<Output = std::io::Result<Option<StatusInfo>>>,
    E: FnMut(Option<u32>) -> EFut,
    EFut: std::future::Future<Output = Option<spawn::ProcessExit>>,
{
    let start = Instant::now();
    let mut last_exit_check: Option<Instant> = None;
    let mut saw_clean_exit = false;
    let mut in_flight_exit: Option<std::pin::Pin<Box<EFut>>> = None;
    loop {
        let elapsed = start.elapsed();
        if elapsed >= max {
            return WaitStatusOutcome::Unreachable;
        }
        let limit = max.saturating_sub(elapsed).min(HANDSHAKE_TIMEOUT);
        match classify(&probe_status(limit).await) {
            Probe::Alive => return WaitStatusOutcome::Ready,
            Probe::Unknown => return WaitStatusOutcome::Blocked,
            Probe::Absent if outcome.is_managed() => {
                let due = last_exit_check.is_none_or(|prev| prev.elapsed() >= exit_check_interval);
                if due && !saw_clean_exit && in_flight_exit.is_none() {
                    in_flight_exit = Some(Box::pin(check_exited(outcome.pid())));
                }
            }
            Probe::Absent | Probe::Silent => {}
        }
        let remaining = max.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return WaitStatusOutcome::Unreachable;
        }
        // Poll at most one in-flight exit check concurrently with the sleep interval so a stalled
        // service-manager query never starves Status probes.
        let sleep = tokio::time::sleep(poll_interval.min(remaining));
        tokio::pin!(sleep);
        let exit = if let Some(fut) = in_flight_exit.as_mut() {
            tokio::select! {
                res = fut.as_mut() => {
                    in_flight_exit = None;
                    last_exit_check = Some(Instant::now());
                    if res.is_none() {
                        sleep.as_mut().await;
                    }
                    res
                }
                _ = &mut sleep => None,
            }
        } else {
            sleep.as_mut().await;
            None
        };
        if let Some(exit) = exit {
            match exit {
                spawn::ProcessExit::Clean(_)
                    if matches!(outcome, spawn::SpawnOutcome::StartedManaged { .. }) =>
                {
                    // Fresh daemon exited 0 (e.g. lost daemon.lock to a resuming sibling);
                    // keep waiting within `max` for the lock holder to answer.
                    saw_clean_exit = true;
                    sleep.as_mut().await;
                }
                spawn::ProcessExit::Clean(_) | spawn::ProcessExit::Failed(_) => {
                    let recheck = max.saturating_sub(start.elapsed());
                    if !recheck.is_zero() {
                        match classify(&probe_status(recheck.min(HANDSHAKE_TIMEOUT)).await) {
                            Probe::Alive => return WaitStatusOutcome::Ready,
                            Probe::Unknown => return WaitStatusOutcome::Blocked,
                            Probe::Absent | Probe::Silent => {}
                        }
                    }
                    return WaitStatusOutcome::Unreachable;
                }
            }
        }
    }
}

pub(super) async fn run(
    task: Task,
    accepted: Option<&std::sync::Mutex<Option<String>>>,
) -> Outcome {
    run_call(task, Call::new(), accepted, true).await
}

async fn run_call(
    task: Task,
    call: Call,
    accepted: Option<&std::sync::Mutex<Option<String>>>,
    acknowledge: bool,
) -> Outcome {
    let mut cancellation = CancelOnDrop {
        call: call.clone(),
        finished: false,
        generation: crate::daemon::recovery::daemon_generation(),
    };
    let mut delay = Duration::from_millis(250);
    loop {
        start_if_missing().await;
        if available().await {
            if let Ok((mut reader, mut writer)) = connect_split().await {
                let sent = write_operation(
                    &mut writer,
                    ClientOperation::Submit {
                        call: call.clone(),
                        task: task.clone(),
                    },
                )
                .await;
                if sent.is_ok() {
                    loop {
                        match ipc::read_msg::<_, ServerMsg>(&mut reader).await {
                            Ok(Some(ServerMsg::Recovery {
                                version: VERSION,
                                event,
                            })) => {
                                match serde_json::from_value::<Event>(event) {
                                    Ok(Event::Accepted { request_id }) => {
                                        if let Some(slot) = accepted {
                                            *slot.lock().unwrap() = Some(request_id);
                                        }
                                        delay = Duration::from_millis(250);
                                    }
                                    Ok(Event::Final { outcome }) => {
                                        cancellation.finished = true;
                                        // The result stays durable even if this best-effort receipt is lost.
                                        if acknowledge {
                                            if let Ok((_, mut acknowledgement)) =
                                                connect_split().await
                                            {
                                                let _ = write_operation(
                                                    &mut acknowledgement,
                                                    ClientOperation::Delivered {
                                                        call: call.clone(),
                                                    },
                                                )
                                                .await;
                                            }
                                        }
                                        return outcome;
                                    }
                                    Ok(Event::Unavailable) | Err(_) => break,
                                    Ok(
                                        Event::Updated
                                        | Event::Updating
                                        | Event::PopupLease { .. }
                                        | Event::HostOutdated
                                        | Event::HostReload { .. }
                                        | Event::HostReloadResult { .. }
                                        | Event::DaemonRestartResult { .. },
                                    ) => {}
                                }
                            }
                            Ok(Some(_)) => {}
                            Ok(None) | Err(_) => break,
                        }
                    }
                }
            }
        }
        tokio::time::sleep(delay).await;
        delay = delay.saturating_mul(2).min(Duration::from_secs(5));
    }
}

pub(super) async fn ask(
    task: crate::ipc::TaskRequest,
    verbose: bool,
    accepted: Option<&std::sync::Mutex<Option<String>>>,
) -> AskFinal {
    let result = recovered_ask_result(run(Task::Ask(Box::new(task)), accepted).await);
    if verbose {
        if let Some(warning) = result.stderr {
            eprintln!("{warning}");
        }
    }
    AskFinal {
        stdout: result.stdout,
        exit_code: result.exit_code,
    }
}

fn recovered_ask_result(outcome: Outcome) -> crate::app::RenderOutcome {
    let reason = match outcome {
        Outcome::Ask(result) => return result,
        Outcome::Cancelled => "The daemon cancelled the request during recovery or shutdown",
        _ => "Recovery ended without a reply to the question",
    };
    crate::app::RenderOutcome {
        stdout: String::new(),
        stderr: Some(format!(
            "AskHuman: {reason}. The question may already have been delivered. Check show_last (--show-last) before retrying."
        )),
        exit_code: 3,
        whats_next_handoff_approved: false,
    }
}

pub(crate) struct OwnedHandle {
    store: std::sync::Arc<crate::daemon::recovery::Store>,
    pub call: Call,
    pub effect: crate::daemon::recovery::OwnedEffect,
    pub presented_select_only: Option<bool>,
    key: String,
}

impl OwnedHandle {
    fn from_saved(
        store: crate::daemon::recovery::Store,
        key: &str,
        saved: &crate::daemon::recovery::OwnedCall,
    ) -> Self {
        Self {
            store: std::sync::Arc::new(store),
            call: saved.call.clone(),
            effect: saved.effect.clone(),
            presented_select_only: match &saved.task {
                Some(Task::Ask(ask)) => Some(ask.select_only),
                _ => None,
            },
            key: key.to_owned(),
        }
    }

    pub async fn claim(&self) -> bool {
        loop {
            match self.store.claim_owned(&self.key) {
                Ok(claimed) => return claimed,
                Err(error) => {
                    eprintln!("askhuman: waiting to save native response intent: {error}")
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    pub async fn complete(&self, success: bool) {
        while let Err(error) = self.store.complete_owned(&self.key, success) {
            eprintln!("askhuman: waiting to save native response receipt: {error}");
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}

pub(crate) fn owned_exists(key: &str) -> anyhow::Result<bool> {
    crate::daemon::recovery::Store::open(
        &crate::paths::config_dir().join("state/requests.sqlite3"),
    )?
    .owned_exists(key)
}

pub(crate) fn cancel_owned(key: &str) -> anyhow::Result<()> {
    crate::daemon::recovery::Store::open(
        &crate::paths::config_dir().join("state/requests.sqlite3"),
    )?
    .cancel_owned(key)
}

pub(crate) async fn run_owned(key: String, task: Task) -> (Outcome, OwnedHandle) {
    run_owned_observed(key, task, None).await
}

pub(crate) fn owned_request_id(key: &str) -> anyhow::Result<Option<String>> {
    let store = crate::daemon::recovery::Store::open(
        &crate::paths::config_dir().join("state/requests.sqlite3"),
    )?;
    let record: Option<crate::daemon::recovery::OwnedCall> =
        store.metadata(&format!("owned/{key}"))?;
    Ok(record
        .and_then(|record| store.resume(&record.call, None).ok().flatten())
        .map(|call| call.request_id))
}

pub(crate) async fn run_owned_observed(
    key: String,
    task: Task,
    accepted: Option<&std::sync::Mutex<Option<String>>>,
) -> (Outcome, OwnedHandle) {
    loop {
        let opened = crate::daemon::recovery::Store::open(
            &crate::paths::config_dir().join("state/requests.sqlite3"),
        );
        if let Ok(store) = opened {
            match store.owned(&key, &task, None) {
                Ok(saved) => {
                    let handle = OwnedHandle::from_saved(store, &key, &saved);
                    if matches!(
                        saved.effect,
                        crate::daemon::recovery::OwnedEffect::Complete
                            | crate::daemon::recovery::OwnedEffect::Submitting
                            | crate::daemon::recovery::OwnedEffect::Unknown
                    ) {
                        return (Outcome::Cancelled, handle);
                    }
                    let Some(task) = saved.task else {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        continue;
                    };
                    let result = run_call(task, saved.call, accepted, false).await;
                    return (result, handle);
                }
                Err(error) => eprintln!("askhuman: waiting to restore native request: {error}"),
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovered_answers_use_the_options_originally_presented() {
        let task =
            |select_only| {
                Task::Ask(Box::new(serde_json::from_value(serde_json::json!({
            "message":{"text":"Continue?"},"questions":[],"isMarkdown":true,
            "source":"Codex App","lang":"en","project":"/project","selectOnly":select_only
        })).unwrap()))
            };
        for original in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let store =
                crate::daemon::recovery::Store::open(&dir.path().join("requests.sqlite3")).unwrap();
            store.owned("card", &task(original), None).unwrap();
            let saved = store.owned("card", &task(!original), None).unwrap();
            let handle = OwnedHandle::from_saved(store, "card", &saved);
            assert_eq!(handle.presented_select_only, Some(original));
        }
    }

    #[test]
    fn a_cancelled_final_event_warns_before_retrying_the_ask() {
        let event = serde_json::from_value::<Event>(serde_json::json!({
            "event": "final", "outcome": { "kind": "cancelled" }
        }))
        .unwrap();
        let Event::Final { outcome } = event else {
            panic!("expected a final event");
        };
        let result = recovered_ask_result(outcome);
        assert_eq!(result.exit_code, 3);
        assert!(result.stdout.is_empty());
        let warning = result.stderr.unwrap();
        for part in [
            "cancelled",
            "shutdown",
            "may already have been delivered",
            "show_last",
            "--show-last",
        ] {
            assert!(warning.contains(part), "{warning}");
        }
    }

    fn status() -> crate::ipc::StatusInfo {
        serde_json::from_value(serde_json::json!({
            "pid": 1, "version": "x", "protocolVersion": 1,
            "uptimeSecs": 0, "socket": "s", "activeRequests": 0
        }))
        .unwrap()
    }

    #[test]
    fn a_probe_tells_a_silent_daemon_from_an_absent_one() {
        assert_eq!(classify(&Ok(Some(status()))), Probe::Alive);
        // Nothing listening: start one.
        assert_eq!(classify(&Ok(None)), Probe::Absent);
        // Accepted and never answered: replace it, do not start a second one next to it.
        assert_eq!(
            classify(&Err(Error::new(ErrorKind::TimedOut, "no answer"))),
            Probe::Silent
        );
        // A daemon we cannot talk to for another reason is not fixed by starting or replacing it.
        for kind in [
            ErrorKind::PermissionDenied,
            ErrorKind::InvalidData,
            ErrorKind::UnexpectedEof,
            ErrorKind::Other,
        ] {
            assert_eq!(
                classify(&Err(Error::from(kind))),
                Probe::Unknown,
                "{kind:?}"
            );
        }
    }

    #[test]
    fn a_daemon_is_only_the_diagnosed_one_if_daemon_json_still_names_it() {
        let old = Some((100, 1_000));
        assert!(same_instance(old, old));
        // A successor a sibling started has another pid, or at least another start time.
        assert!(!same_instance(old, Some((200, 1_000))));
        assert!(!same_instance(old, Some((100, 2_000))));
        // No identity on either side is no evidence, however equal the two nothings are.
        assert!(!same_instance(None, None));
        assert!(!same_instance(old, None));
        assert!(!same_instance(None, old));
    }

    fn temp_lock() -> (
        tempfile::TempDir,
        std::sync::Arc<crate::file_lock::FileLock>,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let lock = std::sync::Arc::new(
            crate::file_lock::FileLock::try_exclusive(&dir.path().join("spawn.lock"))
                .unwrap()
                .unwrap(),
        );
        (dir, lock)
    }

    #[tokio::test]
    async fn restore_does_not_spawn_or_replace_when_spawn_lock_is_not_acquired() {
        for lock_kind in ["timeout", "io"] {
            let spawns = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let replaces = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let spawns_ref = spawns.clone();
            let replaces_ref = replaces.clone();
            restore_with(
                Probe::Absent,
                Some((100, 1_000)),
                || async move {
                    if lock_kind == "timeout" {
                        SpawnLock::TimedOut
                    } else {
                        SpawnLock::IoError(Error::new(ErrorKind::PermissionDenied, "cannot lock"))
                    }
                },
                || async { Probe::Absent },
                move |_, _| {
                    spawns_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    async { Ok(spawn::SpawnOutcome::StartedManaged { pid: Some(1) }) }
                },
                |_| async { WaitStatusOutcome::Unreachable },
                || Some((100, 1_000)),
                move |_| {
                    replaces_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    async {}
                },
            )
            .await;
            assert_eq!(
                spawns.load(std::sync::atomic::Ordering::SeqCst),
                0,
                "{lock_kind} must not spawn unlocked"
            );
            assert_eq!(
                replaces.load(std::sync::atomic::Ordering::SeqCst),
                0,
                "{lock_kind} must not replace unlocked"
            );
        }
    }

    #[tokio::test]
    async fn restore_does_not_replace_when_freshly_started_daemon_fails_to_answer() {
        let (_dir, lock) = temp_lock();
        let lock_slot = std::sync::Arc::new(std::sync::Mutex::new(Some(lock)));
        let replaces = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let replaces_ref = replaces.clone();
        restore_with(
            Probe::Absent,
            Some((100, 1_000)),
            move || {
                let lock = lock_slot.lock().unwrap().take().unwrap();
                async move { SpawnLock::Acquired(lock) }
            },
            || async { Probe::Absent },
            |_, _| async { Ok(spawn::SpawnOutcome::StartedManaged { pid: Some(200) }) },
            |outcome| {
                assert_eq!(
                    outcome,
                    spawn::SpawnOutcome::StartedManaged { pid: Some(200) }
                );
                async { WaitStatusOutcome::Unreachable }
            },
            || Some((100, 1_000)),
            move |_| {
                replaces_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async {}
            },
        )
        .await;
        assert_eq!(replaces.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn restore_does_not_replace_when_wait_status_is_blocked_by_permission_denied() {
        let (_dir, lock) = temp_lock();
        let lock_slot = std::sync::Arc::new(std::sync::Mutex::new(Some(lock)));
        let replaces = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let replaces_ref = replaces.clone();
        restore_with(
            Probe::Absent,
            Some((100, 1_000)),
            move || {
                let lock = lock_slot.lock().unwrap().take().unwrap();
                async move { SpawnLock::Acquired(lock) }
            },
            || async { Probe::Absent },
            |_, _| async { Ok(spawn::SpawnOutcome::ReusedAlive { pid: Some(100) }) },
            |_| async { WaitStatusOutcome::Blocked },
            || Some((100, 1_000)),
            move |_| {
                replaces_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async {}
            },
        )
        .await;
        assert_eq!(replaces.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn wait_for_status_classifies_permission_denied_as_blocked_during_poll_and_exit_recheck()
    {
        // PermissionDenied during regular poll.
        let outcome = wait_for_status_with(
            |_| async { Err(Error::new(ErrorKind::PermissionDenied, "denied")) },
            |_| async { None },
            spawn::SpawnOutcome::ReusedAlive { pid: Some(100) },
            Duration::from_millis(50),
            Duration::from_millis(5),
            Duration::from_millis(5),
        )
        .await;
        assert_eq!(outcome, WaitStatusOutcome::Blocked);

        // PermissionDenied during post-exit recheck.
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls_ref = calls.clone();
        let outcome = wait_for_status_with(
            move |_| {
                let n = calls_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async move {
                    if n == 0 {
                        Ok(None)
                    } else {
                        Err(Error::new(ErrorKind::PermissionDenied, "denied on recheck"))
                    }
                }
            },
            |_| async { Some(spawn::ProcessExit::Failed("exit 1".into())) },
            spawn::SpawnOutcome::ReusedAlive { pid: Some(100) },
            Duration::from_millis(50),
            Duration::from_millis(5),
            Duration::from_millis(5),
        )
        .await;
        assert_eq!(outcome, WaitStatusOutcome::Blocked);
    }

    #[tokio::test]
    async fn restore_replaces_preexisting_alive_job_that_stays_unreachable_for_same_instance() {
        let (_dir, lock) = temp_lock();
        let lock_slot = std::sync::Arc::new(std::sync::Mutex::new(Some(lock)));
        let replaces = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let replaces_ref = replaces.clone();
        restore_with(
            Probe::Absent,
            Some((100, 1_000)),
            move || {
                let lock = lock_slot.lock().unwrap().take().unwrap();
                async move { SpawnLock::Acquired(lock) }
            },
            || async { Probe::Absent },
            |_, _| async { Ok(spawn::SpawnOutcome::ReusedAlive { pid: Some(100) }) },
            |outcome| {
                assert_eq!(outcome, spawn::SpawnOutcome::ReusedAlive { pid: Some(100) });
                async { WaitStatusOutcome::Unreachable }
            },
            || Some((100, 1_000)),
            move |_| {
                replaces_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async {}
            },
        )
        .await;
        assert_eq!(replaces.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn restore_replaces_silent_daemon_only_when_lock_acquired_and_same_instance() {
        // Unlocked timeout: must not replace.
        let replaces = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let replaces_ref = replaces.clone();
        restore_with(
            Probe::Silent,
            Some((100, 1_000)),
            || async { SpawnLock::TimedOut },
            || async { Probe::Silent },
            |_, _| async { Ok(spawn::SpawnOutcome::StartedManaged { pid: None }) },
            |_| async { WaitStatusOutcome::Unreachable },
            || Some((100, 1_000)),
            move |_| {
                replaces_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async {}
            },
        )
        .await;
        assert_eq!(replaces.load(std::sync::atomic::Ordering::SeqCst), 0);

        // Lock acquired, same instance: replaces once.
        let (_dir, lock) = temp_lock();
        let lock_slot = std::sync::Arc::new(std::sync::Mutex::new(Some(lock)));
        let replaces_ref = replaces.clone();
        restore_with(
            Probe::Silent,
            Some((100, 1_000)),
            move || {
                let lock = lock_slot.lock().unwrap().take().unwrap();
                async move { SpawnLock::Acquired(lock) }
            },
            || async { Probe::Silent },
            |_, _| async { Ok(spawn::SpawnOutcome::StartedManaged { pid: None }) },
            |_| async { WaitStatusOutcome::Unreachable },
            || Some((100, 1_000)),
            move |_| {
                replaces_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async {}
            },
        )
        .await;
        assert_eq!(replaces.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn wait_for_status_bounds_stalled_exit_check_to_remaining_budget() {
        let started = Instant::now();
        let outcome = wait_for_status_with(
            |_| async { Ok(None) },
            |_| async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                None
            },
            spawn::SpawnOutcome::StartedManaged { pid: Some(77) },
            Duration::from_millis(40),
            Duration::from_millis(5),
            Duration::from_millis(5),
        )
        .await;
        assert_eq!(outcome, WaitStatusOutcome::Unreachable);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test]
    async fn wait_for_status_observes_ready_daemon_while_exit_check_is_stalled() {
        let probes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let probes_ref = probes.clone();
        let exit_checks = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let exit_checks_ref = exit_checks.clone();
        let started = Instant::now();
        let outcome = wait_for_status_with(
            move |_| {
                let n = probes_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async move {
                    if n >= 2 {
                        Ok(Some(status()))
                    } else {
                        Ok(None)
                    }
                }
            },
            move |_| {
                exit_checks_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    None
                }
            },
            spawn::SpawnOutcome::ReusedAlive { pid: Some(77) },
            Duration::from_secs(2),
            Duration::from_millis(5),
            Duration::from_millis(5),
        )
        .await;
        assert_eq!(outcome, WaitStatusOutcome::Ready);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(exit_checks.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn wait_for_status_keeps_waiting_for_lock_holder_after_fresh_clean_exit() {
        let probes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let probes_ref = probes.clone();
        let exit_checks = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let exit_checks_ref = exit_checks.clone();
        let outcome = wait_for_status_with(
            move |_| {
                let n = probes_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async move {
                    if n >= 3 {
                        Ok(Some(status()))
                    } else {
                        Ok(None)
                    }
                }
            },
            move |_| {
                exit_checks_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async {
                    Some(spawn::ProcessExit::Clean(
                        "state=not running runs=1 last_exit_code=0".into(),
                    ))
                }
            },
            spawn::SpawnOutcome::StartedManaged { pid: Some(88) },
            Duration::from_secs(1),
            Duration::from_millis(5),
            Duration::from_millis(5),
        )
        .await;
        assert_eq!(outcome, WaitStatusOutcome::Ready);
        assert_eq!(exit_checks.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn wait_for_status_returns_ready_when_sibling_answers_during_post_exit_recheck() {
        let probes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let probes_ref = probes.clone();
        let outcome = wait_for_status_with(
            move |_| {
                let n = probes_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async move {
                    // First probe is absent, then sibling answers during the immediate post-exit recheck.
                    if n == 0 {
                        Ok(None)
                    } else {
                        Ok(Some(status()))
                    }
                }
            },
            |_| async {
                Some(spawn::ProcessExit::Failed(
                    "state=not running runs=1 last_exit_code=1".into(),
                ))
            },
            spawn::SpawnOutcome::StartedManaged { pid: Some(89) },
            Duration::from_secs(1),
            Duration::from_millis(5),
            Duration::from_millis(5),
        )
        .await;
        assert_eq!(outcome, WaitStatusOutcome::Ready);
        assert_eq!(probes.load(std::sync::atomic::Ordering::SeqCst), 2);
    }
}
