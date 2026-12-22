//! Generation-scoped ownership of the instance's shared Popup Host.
use crate::ipc::ServerMsg;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Lease {
    pub generation: u64,
    pub token: String,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct SavedHost {
    #[serde(default)]
    pub fingerprint: Option<crate::daemon::lifecycle::Fingerprint>,
    pub lease: Lease,
    pub pid: u32,
    #[serde(default)]
    pub birth: Option<String>,
}
enum Phase {
    Absent,
    Starting(Lease),
    Connected {
        lease: Lease,
        tx: UnboundedSender<ServerMsg>,
        effective_persistent: Option<bool>,
    },
}
#[derive(Clone)]
pub struct Assignment<T> {
    pub id: String,
    pub sequence: u64,
    pub value: T,
}
pub enum Recovery<T> {
    Stale,
    Idle,
    Restart(Lease),
    Failed(Vec<Assignment<T>>),
}

/// What asking for a host does right now.
pub enum Launch {
    /// A host was reserved; the caller starts the process for this lease.
    Started(Lease),
    /// One is already starting or connected.
    Running,
    /// Too many hosts failed recently (the same budget recovery uses): start none.
    Refused,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReloadOutcome {
    pub status: String,
    pub message: Option<String>,
    pub pending_count: usize,
}

pub enum ReloadStart {
    WaitHandoff {
        generation: u64,
        handoff_id: String,
        tx: UnboundedSender<ServerMsg>,
    },
    ForceRestart {
        old_tx: UnboundedSender<ServerMsg>,
        next: Lease,
        pending_count: usize,
    },
    RetireEmpty {
        old_tx: UnboundedSender<ServerMsg>,
    },
    Coalesced,
    Immediate(ReloadOutcome),
}

pub enum ReloadComplete {
    Stale,
    Aborted {
        waiters: Vec<tokio::sync::oneshot::Sender<ReloadOutcome>>,
        pending_count: usize,
    },
    Restart {
        old_tx: Option<UnboundedSender<ServerMsg>>,
        next: Lease,
        handoff_id: String,
        waiters: Vec<tokio::sync::oneshot::Sender<ReloadOutcome>>,
        pending_count: usize,
    },
    Idle {
        old_tx: Option<UnboundedSender<ServerMsg>>,
        waiters: Vec<tokio::sync::oneshot::Sender<ReloadOutcome>>,
    },
}

struct PendingReload {
    generation: u64,
    handoff_id: String,
    waiters: Vec<tokio::sync::oneshot::Sender<ReloadOutcome>>,
}

/// Hosts that may fail in a row within [`FAILURE_WINDOW`] before no more are started.
const FAILURE_BUDGET: usize = 2;
const FAILURE_WINDOW: Duration = Duration::from_secs(30);

/// How the host process the daemon holds for the lease that is still `Starting` is ended when the
/// daemon gives that lease up.
enum Owned {
    /// A process this daemon image started and waits for: told to end through the signal its
    /// waiter listens to.
    Spawned(std::sync::Arc<tokio::sync::Notify>),
    /// A child inherited across a live update, which has no waiter to tell: ended by this call,
    /// in the step that gives the lease up.
    Inherited(Box<dyn FnOnce() + Send>),
}

pub struct Host<T> {
    phase: Phase,
    desktop_protocol: u32,
    legacy_forms: Option<HashSet<String>>,
    /// Presentation only. Entries in the ledger still have independent lifetimes.
    pub(super) folded_rows: Vec<Vec<String>>,
    pub(super) settings_open: bool,
    pub(super) inbox_pinned: bool,
    generation: u64,
    requests: BTreeMap<String, Assignment<T>>,
    failures: VecDeque<Instant>,
    recovered: bool,
    focus: Option<String>,
    /// The user has an open workspace even when there are no outstanding requests.
    pub workspace_open: bool,
    pending_settings: Vec<(String, tokio::sync::oneshot::Sender<()>)>,
    recovery_pid: Option<u32>,
    recovery_birth: Option<String>,
    host_fingerprint: Option<crate::daemon::lifecycle::Fingerprint>,
    adopted_outdated: bool,
    /// True when the connected host advertised draft-preserving reload handoff support.
    reload_handoff: bool,
    /// Active reload waiting for the retiring host to persist its draft snapshot.
    reloading: Option<PendingReload>,
    /// Ends the host process this daemon holds for the lease that is still `Starting`; fired when
    /// the daemon gives that lease up before the host authenticated, dropped when it does. Present
    /// only while `phase` is `Starting` with a host this daemon owns: one it started itself, or a
    /// child it inherited across a live update ([`Host::end_when_abandoned`]). A host kept across
    /// an update that is not this daemon's child has none, and is left to end itself.
    owned_child: Option<Owned>,
}
impl<T> Default for Host<T> {
    fn default() -> Self {
        Self {
            phase: Phase::Absent,
            desktop_protocol: 0,
            legacy_forms: None,
            folded_rows: Vec::new(),
            settings_open: false,
            inbox_pinned: false,
            generation: 0,
            requests: BTreeMap::new(),
            failures: VecDeque::new(),
            recovered: false,
            focus: None,
            workspace_open: false,
            pending_settings: Vec::new(),
            recovery_pid: None,
            recovery_birth: None,
            host_fingerprint: None,
            adopted_outdated: false,
            reload_handoff: false,
            reloading: None,
            owned_child: None,
        }
    }
}
impl<T: Clone> Host<T> {
    #[cfg(test)]
    pub fn restore(saved: SavedHost) -> Self {
        Self::restore_for_image(saved, crate::daemon::lifecycle::current_fingerprint())
    }

    pub fn restore_for_image(
        saved: SavedHost,
        startup_fp: crate::daemon::lifecycle::Fingerprint,
    ) -> Self {
        Self {
            generation: saved.lease.generation,
            phase: Phase::Starting(saved.lease),
            recovery_pid: Some(saved.pid),
            recovery_birth: saved.birth,
            recovered: false,
            host_fingerprint: saved.fingerprint,
            adopted_outdated: saved
                .fingerprint
                .is_none_or(|fp| fp.differs_from(&startup_fp)),
            ..Self::default()
        }
    }

    /// Whether the current host was kept across a live update, whether or not it has reconnected
    /// yet. Such a host outlives the update only for the requests it held: what it runs is older
    /// than this daemon, so once it is idle it is replaced instead of kept warm.
    pub fn adopted(&self) -> bool {
        self.adopted_outdated && !matches!(self.phase, Phase::Absent)
    }

    pub fn set_reload_handoff(&mut self, supported: bool) {
        self.reload_handoff = supported;
    }

    pub fn reloadable(&self) -> bool {
        matches!(self.phase, Phase::Connected { .. }) && self.reload_handoff
    }

    pub fn is_reloading(&self) -> bool {
        self.reloading.is_some()
    }

    pub fn request_reload(
        &mut self,
        force: bool,
        reply: Option<tokio::sync::oneshot::Sender<ReloadOutcome>>,
    ) -> ReloadStart {
        if let Some(pending) = &mut self.reloading {
            if let Some(tx) = reply {
                pending.waiters.push(tx);
            }
            return ReloadStart::Coalesced;
        }
        match &self.phase {
            Phase::Absent => ReloadStart::Immediate(ReloadOutcome {
                status: "noHost".into(),
                message: None,
                pending_count: 0,
            }),
            Phase::Starting(_) => ReloadStart::Immediate(ReloadOutcome {
                status: "starting".into(),
                message: Some("popup host is already starting".into()),
                pending_count: self.requests.len(),
            }),
            Phase::Connected { lease, tx, .. } => {
                let generation = lease.generation;
                let tx = tx.clone();
                // Even without cards an open workspace can be editing settings.
                if self.requests.is_empty() && !(self.workspace_open && self.reload_handoff) {
                    self.abandon_owned();
                    self.phase = Phase::Absent;
                    self.recovered = false;
                    self.legacy_forms = None;
                    self.reload_handoff = false;
                    self.failures.clear();
                    return ReloadStart::RetireEmpty { old_tx: tx };
                }
                if self.reload_handoff {
                    let handoff_id = uuid::Uuid::new_v4().to_string();
                    self.reloading = Some(PendingReload {
                        generation,
                        handoff_id: handoff_id.clone(),
                        waiters: reply.into_iter().collect(),
                    });
                    return ReloadStart::WaitHandoff {
                        generation,
                        handoff_id,
                        tx,
                    };
                }
                if force {
                    let pending_count = self.requests.len();
                    self.abandon_owned();
                    self.phase = Phase::Absent;
                    self.recovered = false;
                    self.legacy_forms = None;
                    self.reload_handoff = false;
                    self.failures.clear();
                    let next = self.begin().expect("forced reload host is absent");
                    return ReloadStart::ForceRestart {
                        old_tx: tx,
                        next,
                        pending_count,
                    };
                }
                ReloadStart::Immediate(ReloadOutcome {
                    status: "unsupported".into(),
                    message: Some(
                        "the running popup host predates draft-preserving reload; finish active cards or pass --force".into(),
                    ),
                    pending_count: self.requests.len(),
                })
            }
        }
    }

    pub fn complete_reload(
        &mut self,
        generation: u64,
        handoff_id: &str,
        ok: bool,
    ) -> ReloadComplete {
        let matches = self
            .reloading
            .as_ref()
            .is_some_and(|p| p.generation == generation && p.handoff_id == handoff_id);
        if !matches || self.generation() != Some(generation) {
            return ReloadComplete::Stale;
        }
        let pending = self.reloading.take().unwrap();
        let pending_count = self.requests.len();
        if !ok {
            return ReloadComplete::Aborted {
                waiters: pending.waiters,
                pending_count,
            };
        }
        let old_tx = self.sender();
        self.abandon_owned();
        self.phase = Phase::Absent;
        self.recovered = false;
        self.legacy_forms = None;
        self.reload_handoff = false;
        self.failures.clear();
        if self.requests.is_empty() && !self.workspace_open {
            return ReloadComplete::Idle {
                old_tx,
                waiters: pending.waiters,
            };
        }
        let next = self.begin().expect("reloading host is absent");
        ReloadComplete::Restart {
            old_tx,
            next,
            handoff_id: pending.handoff_id,
            waiters: pending.waiters,
            pending_count,
        }
    }

    pub fn abort_reload(
        &mut self,
        generation: u64,
        handoff_id: &str,
    ) -> Option<(Vec<tokio::sync::oneshot::Sender<ReloadOutcome>>, usize)> {
        let matches = self
            .reloading
            .as_ref()
            .is_some_and(|p| p.generation == generation && p.handoff_id == handoff_id);
        if !matches {
            return None;
        }
        let pending = self.reloading.take()?;
        Some((pending.waiters, self.requests.len()))
    }

    /// Makes giving up the restored lease end its host process, by running `end`. For a host that
    /// is this daemon's own child, inherited across a live update: nothing waits for it and nothing
    /// else would ever end it. Attach it before the host is published, so that no way of giving
    /// the lease up can precede it. A lease that is not waiting, or whose host is already
    /// owned, is left as it is.
    pub fn end_when_abandoned(&mut self, end: impl FnOnce() + Send + 'static) {
        if matches!(self.phase, Phase::Starting(_)) && self.owned_child.is_none() {
            self.owned_child = Some(Owned::Inherited(Box::new(end)));
        }
    }

    /// The generation and process of a host kept across a live update that has not reconnected
    /// yet. A host this daemon started itself has no process id on record until it authenticates.
    pub fn adopted_waiting(&self) -> Option<(u64, u32)> {
        match &self.phase {
            Phase::Starting(lease) => Some((lease.generation, self.recovery_pid?)),
            _ => None,
        }
    }

    pub fn enable_recovery(&mut self, pid: u32) {
        self.recovery_pid = Some(pid);
        self.recovery_birth = crate::daemon::recovery::process_birth(pid);
    }

    pub fn saved(&self) -> Option<SavedHost> {
        let lease = match &self.phase {
            Phase::Starting(lease) | Phase::Connected { lease, .. } => lease,
            Phase::Absent => return None,
        };
        Some(SavedHost {
            fingerprint: self.host_fingerprint,
            lease: lease.clone(),
            pid: self.recovery_pid?,
            birth: self.recovery_birth.clone(),
        })
    }

    pub fn can_suspend(&self) -> bool {
        !self.is_reloading() && (self.requests.is_empty() || self.saved().is_some())
    }

    pub fn detach(&mut self) {
        if let Phase::Connected { lease, .. } = &self.phase {
            self.phase = Phase::Starting(lease.clone());
        }
    }

    /// Reserve a host. Only [`Host::launch`] and [`Host::disconnected`] do this outside tests, so
    /// no caller can start hosts without the failure budget applying.
    fn begin(&mut self) -> Option<Lease> {
        if !matches!(self.phase, Phase::Absent) {
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        let lease = Lease {
            generation: self.generation,
            token: uuid::Uuid::new_v4().to_string(),
        };
        self.phase = Phase::Starting(lease.clone());
        self.recovery_pid = None;
        self.recovery_birth = None;
        self.adopted_outdated = false;
        self.host_fingerprint = Some(crate::daemon::lifecycle::current_fingerprint());
        self.reload_handoff = false;
        self.reloading = None;
        self.legacy_forms = None;
        self.owned_child = Some(Owned::Spawned(Default::default()));
        Some(lease)
    }

    /// Reserve a host regardless of the failure budget, to set up a phase.
    #[cfg(test)]
    pub fn start(&mut self) -> Option<Lease> {
        self.begin()
    }

    /// Start a host for a request or a prewarm, unless one exists or the recent failures say that
    /// starting another would only make things worse. Every way of starting a host except
    /// recovery's own restart goes through here, and recovery applies the same budget in
    /// [`Host::disconnected`], so a failing host cannot be restarted faster by a different path.
    pub fn launch(&mut self, now: Instant) -> Launch {
        if !matches!(self.phase, Phase::Absent) {
            return Launch::Running;
        }
        if self.over_budget(now) {
            return Launch::Refused;
        }
        Launch::Started(self.begin().expect("an absent host starts"))
    }

    /// Whether [`Host::launch`] would refuse right now. For callers that must not commit to a
    /// popup surface (register a channel, spend a delivery attempt) they could not back with a host.
    pub fn would_refuse(&mut self, now: Instant) -> bool {
        matches!(self.phase, Phase::Absent) && self.over_budget(now)
    }

    fn expire_failures(&mut self, now: Instant) {
        while self
            .failures
            .front()
            .is_some_and(|failure| now.duration_since(*failure) >= FAILURE_WINDOW)
        {
            self.failures.pop_front();
        }
    }

    fn over_budget(&mut self, now: Instant) -> bool {
        self.expire_failures(now);
        self.failures.len() > FAILURE_BUDGET
    }

    /// The signal that ends the process started for `generation`, while that lease is still the
    /// one being waited for. `None` once the host authenticated or the lease was given up: a host
    /// that is no longer expected must not be started for it.
    pub fn abandon_signal(&self, generation: u64) -> Option<std::sync::Arc<tokio::sync::Notify>> {
        match (&self.phase, &self.owned_child) {
            (Phase::Starting(lease), Some(Owned::Spawned(signal)))
                if lease.generation == generation =>
            {
                Some(signal.clone())
            }
            _ => None,
        }
    }

    /// The daemon gives up on the host it started: end its process. Called under the same lock
    /// as every phase change, so a host that authenticates concurrently either got in first (and
    /// has nothing to end) or never will.
    fn abandon_owned(&mut self) {
        match self.owned_child.take() {
            Some(Owned::Spawned(signal)) => signal.notify_one(),
            Some(Owned::Inherited(end)) => end(),
            None => {}
        }
    }

    pub fn enqueue(&mut self, id: String, sequence: u64, value: T) -> bool {
        if self.requests.contains_key(&id) {
            return false;
        }
        self.requests.insert(
            id.clone(),
            Assignment {
                id,
                sequence,
                value,
            },
        );
        true
    }

    #[cfg(test)]
    pub fn connect(&mut self, token: &str, tx: UnboundedSender<ServerMsg>) -> Option<(u64, bool)> {
        self.connect_protocol(token, tx, 6)
    }
    pub fn v7_sender(&self) -> Option<UnboundedSender<ServerMsg>> {
        if self.desktop_protocol == crate::ipc::PROTOCOL_VERSION {
            self.sender()
        } else {
            None
        }
    }

    pub fn connect_protocol(
        &mut self,
        token: &str,
        tx: UnboundedSender<ServerMsg>,
        protocol: u32,
    ) -> Option<(u64, bool)> {
        let Phase::Starting(lease) = &self.phase else {
            return None;
        };
        if lease.token != token {
            return None;
        }
        let lease = lease.clone();
        let generation = lease.generation;
        // Queue authentication before publishing the sender. Concurrent assignments must never
        // put Show ahead of the handshake expected by the host's bootstrap reader.
        self.desktop_protocol = protocol;
        self.folded_rows.clear();
        self.settings_open = false;
        self.inbox_pinned = false;
        let _ = tx.send(ServerMsg::PopupHostAccepted {
            protocol_version: protocol,
            accepts_popup_rows: true,
            generation,
            recovered: self.recovered,
        });
        self.phase = Phase::Connected {
            lease,
            tx,
            effective_persistent: None,
        };
        self.flush_settings();
        // Authenticated: this host is no longer the daemon's to end on a timeout.
        self.owned_child = None;
        Some((generation, self.recovered))
    }

    /// Keep the caller waiting through cold start so it can open standalone on failure.
    pub fn request_settings(&mut self, tab: String) -> tokio::sync::oneshot::Receiver<()> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.pending_settings.push((tab, tx));
        self.flush_settings();
        rx
    }

    fn flush_settings(&mut self) {
        let Some(tx) = self.sender() else { return };
        for (tab, receipt) in self.pending_settings.drain(..) {
            if !receipt.is_closed()
                && tx
                    .send(ServerMsg::FocusPopup {
                        request_id: String::new(),
                        settings_tab: Some(tab),
                    })
                    .is_ok()
            {
                let _ = receipt.send(());
            }
        }
    }

    pub fn effective_persistent(&self) -> Option<bool> {
        match &self.phase {
            Phase::Connected {
                effective_persistent,
                ..
            } => *effective_persistent,
            _ => None,
        }
    }

    /// ConfigChanged takes effect before the next Show unless an editor holds the current mode.
    pub fn expect_mode_if_idle(&mut self, persistent: bool) {
        if self.requests.is_empty() && !self.settings_open {
            self.set_effective_persistent(persistent);
        }
    }

    pub fn set_effective_persistent(&mut self, persistent: bool) {
        if let Phase::Connected {
            effective_persistent,
            ..
        } = &mut self.phase
        {
            *effective_persistent = Some(persistent);
        }
    }

    pub fn sender(&self) -> Option<UnboundedSender<ServerMsg>> {
        match &self.phase {
            Phase::Connected { tx, .. } => Some(tx.clone()),
            _ => None,
        }
    }

    pub fn restore_generation(&mut self, generation: u64) {
        self.generation = self.generation.max(generation);
    }

    pub fn generation(&self) -> Option<u64> {
        match &self.phase {
            Phase::Absent => None,
            Phase::Starting(lease) | Phase::Connected { lease, .. } => Some(lease.generation),
        }
    }

    /// An adopted v6 process can finish only the local forms it brought to the handshake.
    pub fn restrict_legacy_forms(&mut self, ids: &HashSet<String>) {
        self.legacy_forms = Some(
            ids.iter()
                .filter(|id| !id.starts_with("remote/"))
                .cloned()
                .collect(),
        );
    }
    pub fn visible(&self, id: &str) -> bool {
        self.legacy_forms
            .as_ref()
            .is_none_or(|ids| ids.contains(id))
    }
    pub fn get(&self, id: &str) -> Option<T> {
        self.requests
            .get(id)
            .filter(|_| self.visible(id))
            .map(|request| request.value.clone())
    }

    pub fn requests(&self) -> Vec<Assignment<T>> {
        let mut requests: Vec<_> = self
            .requests
            .values()
            .filter(|r| self.visible(&r.id))
            .cloned()
            .collect();
        requests.sort_by(|a, b| a.sequence.cmp(&b.sequence).then_with(|| a.id.cmp(&b.id)));
        requests
    }

    pub fn request_focus(&mut self, id: &str) {
        self.focus = Some(id.to_owned());
    }
    pub fn take_focus(&mut self) -> Option<String> {
        self.focus
            .take()
            .filter(|id| id.is_empty() || self.requests.contains_key(id))
    }
    pub fn remove(&mut self, id: &str) {
        self.requests.remove(id);
    }

    /// An idle host may retire only after every daemon-side assignment has ended. A request
    /// arriving before this check keeps the same host; one arriving afterwards starts a new lease.
    pub fn retire_idle(&mut self, generation: u64) -> bool {
        if self.generation() != Some(generation) || self.requests.keys().any(|id| self.visible(id))
        {
            return false;
        }
        self.abandon_owned();
        self.phase = Phase::Absent;
        self.recovered = false;
        self.legacy_forms = None;
        self.reload_handoff = false;
        self.reloading = None;
        self.failures.clear();
        true
    }

    /// Limit recovery to two restarts in thirty seconds. Neither an old connection's EOF nor
    /// its startup timeout may retire a newer host or consume its restart budget.
    pub fn disconnected(&mut self, generation: u64, now: Instant, prewarm: bool) -> Recovery<T> {
        if self.generation() != Some(generation) {
            return Recovery::Stale;
        }
        let was_connected =
            matches!(self.phase, Phase::Connected { .. }) || self.recovery_pid.is_some();
        // A host that never authenticated is still running somewhere; it must not outlive its lease.
        self.abandon_owned();
        self.phase = Phase::Absent;
        self.reload_handoff = false;
        if let Some(pending) = self.reloading.take() {
            let outcome = ReloadOutcome {
                status: "disconnected".into(),
                message: Some("popup host disconnected during reload".into()),
                pending_count: self.requests.len(),
            };
            for waiter in pending.waiters {
                let _ = waiter.send(outcome.clone());
            }
        }
        self.workspace_open = false;
        self.pending_settings.clear();
        if self.requests.is_empty() && !prewarm {
            return Recovery::Idle;
        }
        self.expire_failures(now);
        self.failures.push_back(now);
        if self.failures.len() > FAILURE_BUDGET {
            return Recovery::Failed(std::mem::take(&mut self.requests).into_values().collect());
        }
        self.recovered = !self.requests.is_empty() && (self.recovered || was_connected);
        Recovery::Restart(self.begin().expect("disconnected host is absent"))
    }

    /// The host of `generation` did not authenticate in time. Unlike [`Host::disconnected`] this
    /// acts only on a lease that is still waiting, in the same step that [`Host::connect`] would
    /// have accepted the host in: a host that authenticated a moment before is left alone.
    pub fn startup_timed_out(
        &mut self,
        generation: u64,
        now: Instant,
        prewarm: bool,
    ) -> Recovery<T> {
        self.lose_waiting(generation, now, prewarm)
    }

    /// The host process of `generation` is gone before it authenticated: there is nothing left to
    /// wait for, so the lease is recovered now instead of when the startup timer runs out. Acts
    /// like [`Host::startup_timed_out`], only on a lease that is still waiting. A host that
    /// authenticated first is a connection's to lose: its end of the connection recovers it.
    pub fn host_exited(&mut self, generation: u64, now: Instant, prewarm: bool) -> Recovery<T> {
        self.lose_waiting(generation, now, prewarm)
    }

    fn lose_waiting(&mut self, generation: u64, now: Instant, prewarm: bool) -> Recovery<T> {
        match &self.phase {
            Phase::Starting(lease) if lease.generation == generation => {
                self.disconnected(generation, now, prewarm)
            }
            _ => Recovery::Stale,
        }
    }

    pub fn stop_idle(&mut self) -> Option<UnboundedSender<ServerMsg>> {
        if !self.requests.is_empty() {
            return None;
        }
        let tx = self.sender();
        self.abandon_owned();
        self.phase = Phase::Absent;
        self.reload_handoff = false;
        self.reloading = None;
        tx
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn concurrent_requests_reserve_only_one_host() {
        let host = std::sync::Arc::new(std::sync::Mutex::new(Host::<()>::default()));
        let workers: Vec<_> = (0..12)
            .map(|i| {
                let host = host.clone();
                std::thread::spawn(move || {
                    let mut host = host.lock().unwrap();
                    host.enqueue(format!("r{i}"), i, ());
                    host.start().is_some()
                })
            })
            .collect();
        assert_eq!(
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .filter(|launched| *launched)
                .count(),
            1
        );
        assert_eq!(host.lock().unwrap().requests().len(), 12);
    }
    #[test]
    fn authentication_is_single_use_and_snapshot_is_ordered() {
        let mut host = Host::default();
        host.enqueue("later".into(), 8, ());
        host.enqueue("first".into(), 3, ());
        let lease = host.start().unwrap();
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        assert!(host.connect("wrong", tx.clone()).is_none());
        assert_eq!(
            host.connect(&lease.token, tx.clone()),
            Some((lease.generation, false))
        );
        assert!(host.connect(&lease.token, tx).is_none());
        assert_eq!(
            host.requests()
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["first", "later"]
        );
    }
    #[test]
    fn retaining_a_host_for_handoff_preserves_the_lease_without_a_reopened_notice() {
        let mut host = Host::<()>::restore(SavedHost {
            fingerprint: None,
            lease: Lease {
                generation: 7,
                token: "saved".into(),
            },
            pid: std::process::id(),
            birth: None,
        });
        host.enqueue("r".into(), 1, ());
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        assert_eq!(host.connect("saved", tx), Some((7, false)));
    }

    #[test]
    fn a_retained_host_that_cannot_reconnect_still_warns_when_rebuilt() {
        let mut host = Host::<()>::restore(SavedHost {
            fingerprint: None,
            lease: Lease {
                generation: 7,
                token: "saved".into(),
            },
            pid: std::process::id(),
            birth: None,
        });
        host.enqueue("r".into(), 1, ());
        let Recovery::Restart(lease) = host.disconnected(7, Instant::now(), true) else {
            panic!("host must restart");
        };
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        assert_eq!(
            host.connect(&lease.token, tx),
            Some((lease.generation, true))
        );
    }

    #[test]
    fn only_connected_hosts_with_pending_requests_need_a_reopened_notice() {
        for connected in [false, true] {
            let mut host = Host::default();
            host.enqueue("r".into(), 1, ());
            let first = host.start().unwrap();
            if connected {
                let (tx, _) = tokio::sync::mpsc::unbounded_channel();
                host.connect(&first.token, tx).unwrap();
            }
            let Recovery::Restart(second) =
                host.disconnected(first.generation, Instant::now(), true)
            else {
                panic!("host must restart");
            };
            let (tx, _) = tokio::sync::mpsc::unbounded_channel();
            assert_eq!(
                host.connect(&second.token, tx),
                Some((second.generation, connected))
            );
        }
    }

    #[test]
    fn stale_disconnect_cannot_replace_recovery_host() {
        let mut host = Host::default();
        host.enqueue("r".into(), 1, ());
        let first = host.start().unwrap();
        let Recovery::Restart(second) = host.disconnected(first.generation, Instant::now(), false)
        else {
            panic!()
        };
        assert!(matches!(
            host.disconnected(first.generation, Instant::now(), false),
            Recovery::Stale
        ));
        assert_eq!(host.generation(), Some(second.generation));
        assert_eq!(host.requests().len(), 1);
    }
    #[test]
    fn acceptance_precedes_messages_from_the_published_sender() {
        let mut host = Host::<()>::default();
        let lease = host.start().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        host.connect(&lease.token, tx).unwrap();
        host.sender()
            .unwrap()
            .send(ServerMsg::PopupHostShutdown)
            .unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            ServerMsg::PopupHostAccepted { .. }
        ));
        assert!(matches!(
            rx.try_recv().unwrap(),
            ServerMsg::PopupHostShutdown
        ));
    }
    #[test]
    fn an_empty_workspace_can_decline_reload_while_settings_are_unsaved() {
        let mut host = Host::<()>::default();
        let lease = host.start().unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        host.connect(&lease.token, tx).unwrap();
        host.workspace_open = true;
        host.set_reload_handoff(true);
        for ok in [false, true] {
            let ReloadStart::WaitHandoff {
                generation,
                handoff_id,
                ..
            } = host.request_reload(false, None)
            else {
                panic!()
            };
            let result = host.complete_reload(generation, &handoff_id, ok);
            if ok {
                assert!(matches!(
                    result,
                    ReloadComplete::Restart {
                        pending_count: 0,
                        ..
                    }
                ));
            } else {
                assert!(matches!(result, ReloadComplete::Aborted { .. }));
                assert!(host.sender().is_some());
            }
        }
    }

    #[test]
    fn failed_start_releases_the_settings_caller_to_open_standalone() {
        let mut host = Host::<()>::default();
        let lease = host.start().unwrap();
        let mut receipt = host.request_settings("general".into());
        host.disconnected(lease.generation, Instant::now(), false);
        assert!(matches!(
            receipt.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        ));
    }

    #[test]
    fn settings_follow_authentication_and_preserve_the_full_target() {
        let mut host = Host::<()>::default();
        let lease = host.start().unwrap();
        let mut receipt = host.request_settings("remote/telegram#token".into());
        assert!(matches!(
            receipt.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        host.connect(&lease.token, tx).unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(ServerMsg::PopupHostAccepted { .. })
        ));
        assert!(
            matches!(rx.try_recv(), Ok(ServerMsg::FocusPopup { settings_tab: Some(tab), .. }) if tab == "remote/telegram#token")
        );
        assert_eq!(receipt.try_recv(), Ok(()));
        assert_eq!(host.request_settings(String::new()).try_recv(), Ok(()));
        assert!(
            matches!(rx.try_recv(), Ok(ServerMsg::FocusPopup { settings_tab: Some(tab), .. }) if tab.is_empty())
        );
    }

    #[test]
    fn workspace_focus_survives_a_cold_start_but_a_gone_row_is_never_retargeted() {
        let mut host = Host::<()>::default();
        host.request_focus("");
        assert_eq!(host.take_focus().as_deref(), Some(""));
        assert!(host.requests().is_empty());
        host.request_focus("gone");
        assert!(host.take_focus().is_none());
    }

    #[test]
    fn idle_close_does_not_drop_an_arriving_request() {
        let mut host = Host::default();
        let first = host.start().unwrap();
        host.enqueue("r".into(), 1, ());
        assert!(!host.retire_idle(first.generation));
        host.remove("r");
        assert!(host.retire_idle(first.generation));
        host.enqueue("next".into(), 2, ());
        let next = host.start().unwrap();
        assert!(!host.retire_idle(first.generation));
        assert_eq!(host.generation(), Some(next.generation));
    }
    /// Whether the signal that ends a host process has been fired (consumes the permit).
    fn fired(signal: &std::sync::Arc<tokio::sync::Notify>) -> bool {
        use futures_util::FutureExt;
        signal.notified().now_or_never().is_some()
    }

    #[test]
    fn a_host_that_never_authenticated_is_ended_with_its_lease() {
        let mut host = Host::<()>::default();
        host.enqueue("r".into(), 1, ());
        let lease = host.start().unwrap();
        let signal = host.abandon_signal(lease.generation).expect("owned");
        assert!(
            !fired(&signal),
            "a host still being waited for is left alone"
        );

        let Recovery::Restart(next) =
            host.startup_timed_out(lease.generation, Instant::now(), false)
        else {
            panic!("the request needs another host");
        };
        assert!(fired(&signal), "the timed-out host's process is ended");

        // The replacement has a signal of its own, which the old lease's host cannot fire.
        let replacement = host.abandon_signal(next.generation).expect("owned");
        assert!(!std::sync::Arc::ptr_eq(&signal, &replacement));
        assert!(!fired(&replacement));
        assert!(host.abandon_signal(lease.generation).is_none());
    }

    #[test]
    fn a_host_that_authenticated_first_is_never_ended_by_the_timeout() {
        let mut host = Host::<()>::default();
        host.enqueue("r".into(), 1, ());
        let lease = host.start().unwrap();
        let signal = host.abandon_signal(lease.generation).unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        host.connect(&lease.token, tx).unwrap();

        // The timer fires after the host got in: nothing happens to it.
        assert!(matches!(
            host.startup_timed_out(lease.generation, Instant::now(), false),
            Recovery::Stale
        ));
        assert!(host.sender().is_some(), "still connected");
        assert!(host.abandon_signal(lease.generation).is_none());
        assert!(!fired(&signal));

        // Later it dies on its own: recovery restarts it, and still nobody ends the old process.
        assert!(matches!(
            host.disconnected(lease.generation, Instant::now(), false),
            Recovery::Restart(_)
        ));
        assert!(!fired(&signal));
    }

    #[test]
    fn the_timeout_and_the_authentication_of_one_lease_cannot_both_win() {
        // The host authenticates after the timeout gave its lease up: it is turned away, and the
        // process that would have used the lease was already ordered to end.
        let mut host = Host::<()>::default();
        host.enqueue("r".into(), 1, ());
        let lease = host.start().unwrap();
        let signal = host.abandon_signal(lease.generation).unwrap();
        assert!(matches!(
            host.startup_timed_out(lease.generation, Instant::now(), false),
            Recovery::Restart(_)
        ));
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        assert!(host.connect(&lease.token, tx).is_none());
        assert!(fired(&signal));
    }

    #[test]
    fn retiring_a_host_that_has_not_connected_ends_its_process() {
        let mut host = Host::<()>::default();
        let lease = host.start().unwrap();
        let signal = host.abandon_signal(lease.generation).unwrap();
        // A prewarm host, nobody waiting for it: recycling it must not leave the process behind.
        assert!(host.stop_idle().is_none(), "no connection to tell");
        assert!(fired(&signal));
        assert!(host.generation().is_none());
    }

    fn restored(generation: u64) -> Host<()> {
        Host::restore(SavedHost {
            fingerprint: None,
            lease: Lease {
                generation,
                token: "saved".into(),
            },
            pid: std::process::id(),
            birth: Some("born".into()),
        })
    }

    #[test]
    fn restored_host_is_outdated_only_across_different_images() {
        let mut saved = restored(7).saved().unwrap();
        let fp = crate::daemon::lifecycle::Fingerprint { size: 1, hash: 42 };
        saved.fingerprint = Some(fp);
        assert!(!Host::<()>::restore_for_image(saved.clone(), fp).adopted());
        let other = crate::daemon::lifecycle::Fingerprint { hash: 43, ..fp };
        let old = Host::<()>::restore_for_image(saved, other);
        assert!(old.adopted());
        assert_eq!(old.saved().unwrap().fingerprint, Some(fp));
    }

    #[test]
    fn adopted_legacy_host_only_owns_local_forms_from_its_handshake() {
        let mut host = restored(7);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        host.connect_protocol("saved", tx, 6).unwrap();
        host.restrict_legacy_forms(&HashSet::from(["existing".into(), "remote/new".into()]));
        for id in ["existing", "new-local", "remote/new"] {
            host.enqueue(id.into(), 1, ());
        }
        assert_eq!(host.requests().len(), 1);
        assert!(host.get("new-local").is_none());
        assert!(!host.retire_idle(7));
        host.remove("existing");
        assert!(host.retire_idle(7));
        assert_eq!(host.requests().len(), 2);
    }

    /// Counts how often the means of ending an inherited host process is used.
    fn ender() -> (
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
        impl FnOnce() + Send + 'static,
    ) {
        let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hit = count.clone();
        (count, move || {
            hit.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        })
    }

    fn times(count: &std::sync::atomic::AtomicUsize) -> usize {
        count.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[test]
    fn a_host_kept_across_an_update_with_no_means_of_ending_it_is_only_forgotten() {
        // Not this daemon's child (a launchd replacement reparented it): left to end itself.
        let mut host = restored(7);
        assert!(host.abandon_signal(7).is_none());
        assert!(matches!(
            host.disconnected(7, Instant::now(), true),
            Recovery::Restart(_)
        ));
    }

    #[test]
    fn an_inherited_host_is_ended_by_every_way_of_giving_its_lease_up() {
        type GiveUp = fn(&mut Host<()>);
        let ways: [(&str, GiveUp); 5] = [
            ("recycled while idle", |host| {
                assert!(host.stop_idle().is_none());
            }),
            ("retired while idle", |host| {
                assert!(host.retire_idle(7));
            }),
            ("startup timed out", |host| {
                host.startup_timed_out(7, Instant::now(), false);
            }),
            ("exited", |host| {
                host.host_exited(7, Instant::now(), false);
            }),
            ("disconnected", |host| {
                host.disconnected(7, Instant::now(), false);
            }),
        ];
        for (name, give_up) in ways {
            let mut host = restored(7);
            let (count, end) = ender();
            host.end_when_abandoned(end);
            assert_eq!(times(&count), 0, "{name}: ended before it was given up");

            give_up(&mut host);
            assert_eq!(times(&count), 1, "{name}");
            assert!(host.generation().is_none_or(|generation| generation != 7));

            // Once is all: nothing else of the old lease is left to end.
            host.stop_idle();
            host.startup_timed_out(7, Instant::now(), false);
            assert_eq!(times(&count), 1, "{name}: ended twice");
        }
    }

    #[test]
    fn an_inherited_host_that_reconnected_is_not_the_daemons_to_end() {
        let mut host = restored(7);
        let (count, end) = ender();
        host.end_when_abandoned(end);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        assert_eq!(host.connect("saved", tx), Some((7, false)));

        // It authenticated first: neither the timer nor its later loss ends the process.
        assert!(matches!(
            host.startup_timed_out(7, Instant::now(), false),
            Recovery::Stale
        ));
        assert!(matches!(
            host.disconnected(7, Instant::now(), false),
            Recovery::Idle
        ));
        assert_eq!(times(&count), 0);
    }

    #[test]
    fn only_a_lease_waiting_for_a_host_nobody_owns_takes_the_means_of_ending_it() {
        // Nothing reserved.
        let mut host = Host::<()>::default();
        let (count, end) = ender();
        host.end_when_abandoned(end);
        host.start().unwrap();
        host.stop_idle();
        assert_eq!(times(&count), 0, "no lease was waiting when it was offered");

        // A host this daemon started has its own waiter.
        let mut host = Host::<()>::default();
        let lease = host.start().unwrap();
        let (count, end) = ender();
        host.end_when_abandoned(end);
        assert!(host.abandon_signal(lease.generation).is_some());
        host.stop_idle();
        assert_eq!(times(&count), 0, "the spawned host's waiter ends it");

        // Already authenticated.
        let mut host = restored(7);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        host.connect("saved", tx).unwrap();
        let (count, end) = ender();
        host.end_when_abandoned(end);
        host.disconnected(7, Instant::now(), false);
        assert_eq!(times(&count), 0);
    }

    /// A host kept across a live update was started by an older image than the daemon holding it.
    /// It is marked for as long as that lease lasts; a host started afterwards is this daemon's own.
    #[test]
    fn a_host_kept_across_an_update_is_adopted_until_its_lease_ends() {
        let mut host = restored(7);
        assert!(host.adopted(), "waiting for it to reconnect");
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        host.connect("saved", tx).unwrap();
        assert!(host.adopted(), "reconnected, still the previous image's");

        assert!(host.retire_idle(7));
        assert!(!host.adopted(), "no lease, no host");
        let Launch::Started(next) = host.launch(Instant::now()) else {
            panic!("a host is started for the next lease");
        };
        assert_eq!(next.generation, 8);
        assert!(!host.adopted(), "the next host is this daemon's own");

        let mut started = Host::<()>::default();
        started.start().unwrap();
        assert!(!started.adopted());
        assert!(!Host::<()>::default().adopted());
    }

    #[test]
    fn replacing_a_lost_adopted_host_starts_one_that_is_not() {
        let mut host = restored(7);
        host.enqueue("r".into(), 1, ());
        let Recovery::Restart(next) = host.host_exited(7, Instant::now(), false) else {
            panic!("a request waiting for the lost host needs another one");
        };
        assert_eq!(next.generation, 8);
        assert!(!host.adopted());
    }

    #[test]
    fn a_kept_host_is_waiting_for_only_until_it_reconnects() {
        let mut host = restored(7);
        assert_eq!(host.adopted_waiting(), Some((7, std::process::id())));

        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        host.connect("saved", tx).unwrap();
        assert_eq!(host.adopted_waiting(), None);

        // A host this daemon started has no process on record before it authenticates.
        let mut started = Host::<()>::default();
        started.start().unwrap();
        assert_eq!(started.adopted_waiting(), None);
        assert_eq!(Host::<()>::default().adopted_waiting(), None);
    }

    #[test]
    fn a_host_that_exited_is_recovered_only_while_its_lease_is_waiting() {
        let now = Instant::now();

        // Waiting, with a request that needs a host: replaced, and the loss counts.
        let mut host = restored(7);
        host.enqueue("r".into(), 1, ());
        let Recovery::Restart(next) = host.host_exited(7, now, false) else {
            panic!("a waiting lease with a request needs another host");
        };
        assert_eq!(next.generation, 8);

        // Another generation, or one that authenticated: not this lease's to lose.
        assert!(matches!(host.host_exited(7, now, false), Recovery::Stale));
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        host.connect(&next.token, tx).unwrap();
        assert!(matches!(host.host_exited(8, now, false), Recovery::Stale));
        assert!(host.sender().is_some(), "still connected");
    }

    #[test]
    fn an_idle_host_that_exits_costs_no_restart_budget() {
        // The usual case: the host was idle, saw its connection end at the update and left.
        let now = Instant::now();
        let mut host = Host::<()>::default();
        for _ in 0..20 {
            let lease = host.start().unwrap();
            assert!(matches!(
                host.host_exited(lease.generation, now, false),
                Recovery::Idle
            ));
        }
        assert!(!host.would_refuse(now), "nothing was counted as a failure");

        // With a request waiting each loss is a failure, and the budget stops the restarts.
        let mut host = restored(7);
        host.enqueue("r".into(), 1, ());
        let mut generation = 7;
        for _ in 0..2 {
            let Recovery::Restart(next) = host.host_exited(generation, now, false) else {
                panic!("within the budget");
            };
            generation = next.generation;
        }
        assert!(matches!(
            host.host_exited(generation, now, false),
            Recovery::Failed(_)
        ));
    }

    #[test]
    fn every_way_of_starting_a_host_shares_the_failure_budget() {
        let mut host = Host::<()>::default();
        host.enqueue("r".into(), 1, ());
        let t0 = Instant::now();
        let Launch::Started(mut lease) = host.launch(t0) else {
            panic!("a first host starts");
        };
        assert!(matches!(host.launch(t0), Launch::Running));
        assert!(!host.would_refuse(t0), "a host is already starting");

        // Two restarts are allowed; the third failure gives the request up.
        for _ in 0..2 {
            let Recovery::Restart(next) = host.disconnected(lease.generation, t0, false) else {
                panic!("within the budget");
            };
            lease = next;
        }
        assert!(matches!(
            host.disconnected(lease.generation, t0, false),
            Recovery::Failed(_)
        ));

        // A new request must not start another host straight away: that is how a broken host
        // used to be respawned every few seconds without limit.
        let soon = t0 + Duration::from_secs(6);
        assert!(host.would_refuse(soon));
        assert!(matches!(host.launch(soon), Launch::Refused));
        assert!(host.generation().is_none(), "nothing was started");

        // The failures age out of the window and starting is allowed again.
        let later = t0 + Duration::from_secs(31);
        assert!(!host.would_refuse(later));
        assert!(matches!(host.launch(later), Launch::Started(_)));
    }

    #[test]
    fn a_host_that_lived_resets_the_failure_budget() {
        let mut host = Host::<()>::default();
        let t0 = Instant::now();
        let mut lease = host.start().unwrap();
        host.enqueue("r".into(), 1, ());
        for _ in 0..2 {
            let Recovery::Restart(next) = host.disconnected(lease.generation, t0, false) else {
                panic!("within the budget");
            };
            lease = next;
        }
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        host.connect(&lease.token, tx).unwrap();
        host.remove("r");
        assert!(host.retire_idle(lease.generation));
        assert!(
            !host.would_refuse(t0),
            "a healthy host cleared the failures"
        );
    }

    #[test]
    fn repeated_crashes_fail_surfaces_after_bounded_recovery() {
        let mut host = Host::default();
        host.enqueue("r".into(), 1, ());
        let now = Instant::now();
        let mut lease = host.start().unwrap();
        for _ in 0..2 {
            let Recovery::Restart(next) = host.disconnected(lease.generation, now, false) else {
                panic!()
            };
            lease = next;
        }
        let Recovery::Failed(requests) = host.disconnected(lease.generation, now, false) else {
            panic!()
        };
        assert_eq!(requests[0].id, "r");
        assert!(host.requests().is_empty());
    }

    #[test]
    fn reload_handoff_preserves_requests_without_burning_failure_budget_or_setting_recovered() {
        let mut host = Host::<()>::restore(SavedHost {
            fingerprint: None,
            lease: Lease {
                generation: 7,
                token: "old".into(),
            },
            pid: std::process::id(),
            birth: None,
        });
        host.enqueue("r1".into(), 1, ());
        host.enqueue("r2".into(), 2, ());
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        assert_eq!(host.connect("old", tx), Some((7, false)));
        host.set_reload_handoff(true);
        assert!(host.adopted());
        assert!(host.reloadable());

        let (w1, _rx1) = tokio::sync::oneshot::channel();
        let ReloadStart::WaitHandoff {
            generation,
            handoff_id,
            ..
        } = host.request_reload(false, Some(w1))
        else {
            panic!("expected WaitHandoff");
        };
        assert_eq!(generation, 7);
        assert!(host.is_reloading());
        assert!(!host.can_suspend());

        // Concurrent reload request coalesces onto the same in-flight handoff.
        let (w2, _rx2) = tokio::sync::oneshot::channel();
        assert!(matches!(
            host.request_reload(false, Some(w2)),
            ReloadStart::Coalesced
        ));

        // A request arriving mid-reload is queued for the replacement host.
        assert!(host.enqueue("r3".into(), 3, ()));

        let ReloadComplete::Restart {
            next,
            handoff_id: completed_id,
            waiters,
            pending_count,
            ..
        } = host.complete_reload(7, &handoff_id, true)
        else {
            panic!("expected Restart");
        };
        assert_eq!(completed_id, handoff_id);
        assert_eq!(waiters.len(), 2);
        assert_eq!(pending_count, 3);
        assert!(!host.adopted());
        assert!(!host.is_reloading());

        let (tx_new, _rx_new) = tokio::sync::mpsc::unbounded_channel();
        assert_eq!(
            host.connect(&next.token, tx_new),
            Some((next.generation, false)),
            "intentional reload must not trigger the unexpected-exit recovered notice"
        );
        assert_eq!(
            host.requests()
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["r1", "r2", "r3"]
        );
        assert!(!host.would_refuse(Instant::now()));
    }

    #[test]
    fn reload_refuses_older_host_without_force_and_allows_force_restart() {
        let mut host = Host::<()>::restore(SavedHost {
            fingerprint: None,
            lease: Lease {
                generation: 3,
                token: "legacy".into(),
            },
            pid: std::process::id(),
            birth: None,
        });
        host.enqueue("r1".into(), 1, ());
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        host.connect("legacy", tx).unwrap();
        assert!(host.adopted());
        assert!(!host.reloadable());

        let ReloadStart::Immediate(outcome) = host.request_reload(false, None) else {
            panic!("expected Immediate refusal for older host");
        };
        assert_eq!(outcome.status, "unsupported");
        assert_eq!(host.generation(), Some(3));

        let ReloadStart::ForceRestart {
            next,
            pending_count,
            ..
        } = host.request_reload(true, None)
        else {
            panic!("expected ForceRestart");
        };
        assert_eq!(pending_count, 1);
        assert_eq!(next.generation, 4);
        assert!(!host.adopted());
        assert_eq!(host.requests().len(), 1);
    }

    #[test]
    fn reload_abort_or_timeout_keeps_existing_host_and_requests_intact() {
        let mut host = Host::<()>::restore(SavedHost {
            fingerprint: None,
            lease: Lease {
                generation: 9,
                token: "tok".into(),
            },
            pid: std::process::id(),
            birth: None,
        });
        host.enqueue("r1".into(), 1, ());
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        host.connect("tok", tx).unwrap();
        host.set_reload_handoff(true);

        let (w1, _rx1) = tokio::sync::oneshot::channel();
        let ReloadStart::WaitHandoff { handoff_id, .. } = host.request_reload(false, Some(w1))
        else {
            panic!("expected WaitHandoff");
        };
        let (waiters, pending) = host.abort_reload(9, &handoff_id).unwrap();
        assert_eq!(waiters.len(), 1);
        assert_eq!(pending, 1);
        assert!(!host.is_reloading());
        assert_eq!(host.generation(), Some(9));
        assert!(host.sender().is_some());
        assert_eq!(host.requests().len(), 1);
    }
}
