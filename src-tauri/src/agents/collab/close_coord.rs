//! Per-session exclusion between closing and delivering messages.
//! Acquire locks in the order `send_gate -> routing -> pending_spawns -> agents -> close_ops`.
//! The leaf lock protects only in-memory transitions. Guards never hold the lock.

use super::AgentKind;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::sync::Notify;

pub type SessionKey = (AgentKind, String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseTrigger {
    AutoGrace,
    PressureQuota,
    PressureLayout,
    ParentExit,
    ExplicitAgent,
    ExplicitHuman,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClosePhase {
    Probing {
        op_id: u64,
        process_gen: u64,
        trigger: CloseTrigger,
        invalidated: bool,
    },
    Dispatched {
        op_id: u64,
        process_gen: u64,
        trigger: CloseTrigger,
        wrapper_accepted: bool,
    },
}

impl ClosePhase {
    fn invalidate(&mut self) -> bool {
        if let Self::Probing { invalidated, .. } = self {
            *invalidated = true;
            true
        } else {
            false
        }
    }
}

#[derive(Debug, Default)]
struct State {
    next_op_id: u64,
    ops: HashMap<SessionKey, ClosePhase>,
    active_deliveries: HashMap<SessionKey, usize>,
    last_defer_reason: HashMap<SessionKey, &'static str>,
}

#[derive(Debug, Clone, Default)]
pub struct CloseCoordinator {
    state: Arc<Mutex<State>>,
    delivery_notify: Arc<Notify>,
    /// Subscribe before checking whether the worker is still dispatched.
    #[cfg(test)]
    pub dispatch_notify: Arc<Notify>,
}

/// Promotion moves this reservation from the caller to the daemon worker.
#[derive(Debug)]
struct Reservation {
    coordinator: Arc<CloseCoordinator>,
    key: SessionKey,
    op_id: u64,
}

#[must_use = "dropping the guard cancels the probe"]
#[derive(Debug)]
pub struct ProbeGuard(Reservation);

impl ProbeGuard {
    pub(crate) fn is_valid(&self) -> bool {
        matches!(
            self.0.coordinator.lock().ops.get(&self.0.key),
            Some(ClosePhase::Probing { op_id, invalidated: false, .. }) if *op_id == self.0.op_id
        )
    }
}

#[must_use = "keep the guard in the worker until close finishes"]
#[derive(Debug)]
pub struct DispatchedGuard(Reservation);

impl DispatchedGuard {
    pub fn op_id(&self) -> u64 {
        self.0.op_id
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut state = self.coordinator.lock();
        if matches!(
            state.ops.get(&self.key),
            Some(ClosePhase::Probing { op_id, .. } | ClosePhase::Dispatched { op_id, .. })
                if *op_id == self.op_id
        ) {
            let _phase = state.ops.remove(&self.key);
            #[cfg(test)]
            if matches!(_phase, Some(ClosePhase::Dispatched { .. })) {
                drop(state);
                self.coordinator.dispatch_notify.notify_waiters();
            }
        }
    }
}

#[must_use = "keep the guard until delivery and terminal restoration finish"]
#[derive(Debug)]
pub struct DeliveryGuard {
    coordinator: CloseCoordinator,
    key: SessionKey,
}

impl Drop for DeliveryGuard {
    fn drop(&mut self) {
        let mut state = self.coordinator.lock();
        if let Some(count) = state.active_deliveries.get_mut(&self.key) {
            *count -= 1;
            if *count == 0 {
                state.active_deliveries.remove(&self.key);
            }
        }
        drop(state);
        self.coordinator.delivery_notify.notify_waiters();
    }
}

impl CloseCoordinator {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn reserve(
        &self,
        key: SessionKey,
        phase: impl FnOnce(u64) -> ClosePhase,
    ) -> Result<Reservation, &'static str> {
        let mut state = self.lock();
        if state.ops.contains_key(&key) {
            return Err("alreadyClosing");
        }
        if state.active_deliveries.contains_key(&key) {
            return Err("deliveryInProgress");
        }
        state.next_op_id += 1;
        let op_id = state.next_op_id;
        let phase = phase(op_id);
        if matches!(phase, ClosePhase::Dispatched { .. }) {
            state.last_defer_reason.remove(&key);
        }
        state.ops.insert(key.clone(), phase);
        drop(state);
        Ok(Reservation {
            coordinator: Arc::new(self.clone()),
            key,
            op_id,
        })
    }

    pub fn begin_probe(
        &self,
        key: SessionKey,
        process_gen: u64,
        trigger: CloseTrigger,
    ) -> Option<ProbeGuard> {
        self.reserve(key, |op_id| ClosePhase::Probing {
            op_id,
            process_gen,
            trigger,
            invalidated: false,
        })
        .ok()
        .map(ProbeGuard)
    }

    pub fn invalidate_probe(&self, kind: AgentKind, session_id: &str) -> bool {
        let key = (kind, session_id.into());
        let mut state = self.lock();
        state.last_defer_reason.remove(&key);
        state.ops.get_mut(&key).is_some_and(ClosePhase::invalidate)
    }

    pub fn invalidate_all_probes(&self) {
        let mut state = self.lock();
        state.last_defer_reason.clear();
        for phase in state.ops.values_mut() {
            phase.invalidate();
        }
    }

    /// Records the latest auto-close deferral reason for `key`, returning `true` only when the
    /// reason is new or changed so daemon logs stay informative without repeating every minute.
    pub fn note_probe_defer(&self, key: SessionKey, reason: &'static str) -> bool {
        let mut state = self.lock();
        if state.last_defer_reason.get(&key) == Some(&reason) {
            return false;
        }
        state.last_defer_reason.insert(key, reason);
        true
    }

    pub fn clear_probe_defer(&self, kind: AgentKind, session_id: &str) {
        self.lock()
            .last_defer_reason
            .remove(&(kind, session_id.into()));
    }

    pub fn promote_to_dispatched(
        &self,
        guard: ProbeGuard,
        expected_process_gen: u64,
    ) -> Result<DispatchedGuard, &'static str> {
        let ProbeGuard(op) = guard;
        if !Arc::ptr_eq(&op.coordinator.state, &self.state) {
            return Err("sessionChanged");
        }
        let mut state = self.lock();
        if state.active_deliveries.contains_key(&op.key) {
            return Err("deliveryInProgress");
        }
        let phase = state.ops.get_mut(&op.key).ok_or("sessionChanged")?;
        let ClosePhase::Probing {
            op_id,
            process_gen,
            trigger,
            invalidated: false,
        } = *phase
        else {
            return Err("sessionChanged");
        };
        if op_id != op.op_id || process_gen != expected_process_gen {
            return Err("sessionChanged");
        }
        *phase = ClosePhase::Dispatched {
            op_id,
            process_gen,
            trigger,
            wrapper_accepted: false,
        };
        state.last_defer_reason.remove(&op.key);
        Ok(DispatchedGuard(op))
    }

    pub fn reserve_direct_dispatch(
        &self,
        key: SessionKey,
        process_gen: u64,
        trigger: CloseTrigger,
    ) -> Result<DispatchedGuard, &'static str> {
        self.reserve(key, |op_id| ClosePhase::Dispatched {
            op_id,
            process_gen,
            trigger,
            wrapper_accepted: false,
        })
        .map(DispatchedGuard)
    }

    pub fn mark_wrapper_accepted(&self, kind: AgentKind, session_id: &str, op_id: u64) -> bool {
        let mut state = self.lock();
        match state.ops.get_mut(&(kind, session_id.into())) {
            Some(ClosePhase::Dispatched {
                op_id: current,
                wrapper_accepted,
                ..
            }) if *current == op_id => {
                *wrapper_accepted = true;
                true
            }
            _ => false,
        }
    }

    pub fn dispatched_snapshot(
        &self,
        kind: AgentKind,
        session_id: &str,
    ) -> Option<(u64, u64, CloseTrigger, bool)> {
        match self.lock().ops.get(&(kind, session_id.into())) {
            Some(ClosePhase::Dispatched {
                op_id,
                process_gen,
                trigger,
                wrapper_accepted,
            }) => Some((*op_id, *process_gen, *trigger, *wrapper_accepted)),
            _ => None,
        }
    }

    pub fn is_closing(&self, kind: AgentKind, session_id: &str) -> bool {
        self.is_dispatched(kind, session_id)
    }

    pub fn has_dispatched(&self) -> bool {
        self.lock()
            .ops
            .values()
            .any(|phase| matches!(phase, ClosePhase::Dispatched { .. }))
    }

    pub fn begin_delivery(&self, key: SessionKey) -> Result<DeliveryGuard, &'static str> {
        let mut state = self.lock();
        if let Some(phase) = state.ops.get_mut(&key) {
            if !phase.invalidate() {
                return Err("sessionClosing");
            }
        }
        *state.active_deliveries.entry(key.clone()).or_default() += 1;
        state.last_defer_reason.remove(&key);
        Ok(DeliveryGuard {
            coordinator: self.clone(),
            key,
        })
    }

    pub fn is_dispatched(&self, kind: AgentKind, session_id: &str) -> bool {
        self.dispatched_snapshot(kind, session_id).is_some()
    }

    pub fn active_delivery_count(&self, kind: AgentKind, session_id: &str) -> usize {
        self.lock()
            .active_deliveries
            .get(&(kind, session_id.into()))
            .copied()
            .unwrap_or_default()
    }

    /// The caller must still reserve dispatch under the lock after the wait.
    pub async fn wait_deliveries_drained(
        &self,
        kind: AgentKind,
        session_id: &str,
        timeout: Duration,
    ) -> bool {
        tokio::time::timeout(timeout, async {
            loop {
                // Subscribe first so a drop between the count check and await wakes us.
                let notified = self.delivery_notify.notified();
                if self.active_delivery_count(kind, session_id) == 0 {
                    return;
                }
                notified.await;
            }
        })
        .await
        .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::{CloseTrigger::*, *};

    const KIND: AgentKind = AgentKind::Pi;
    const ID: &str = "child";

    fn key() -> SessionKey {
        (KIND, ID.into())
    }

    fn direct(coord: &CloseCoordinator) -> Result<DispatchedGuard, &'static str> {
        coord.reserve_direct_dispatch(key(), 7, ExplicitHuman)
    }

    #[tokio::test]
    async fn cancelling_the_caller_releases_its_probe() {
        let coord = CloseCoordinator::default();
        let caller = coord.clone();
        let (ready, started) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _probe = caller.begin_probe(key(), 7, AutoGrace).unwrap();
            ready.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        started.await.unwrap();
        assert!(!coord.has_dispatched());
        assert!(!coord.is_closing(KIND, ID));
        assert!(coord.begin_probe(key(), 7, PressureQuota).is_none());
        assert_eq!(direct(&coord).unwrap_err(), "alreadyClosing");

        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(direct(&coord).is_ok());
    }

    #[test]
    fn stale_or_invalidated_probes_release_the_reservation_on_failure() {
        let coord = CloseCoordinator::default();
        let probe = coord.begin_probe(key(), 7, ParentExit).unwrap();
        assert_eq!(
            coord.promote_to_dispatched(probe, 8).unwrap_err(),
            "sessionChanged"
        );
        let probe = coord.begin_probe(key(), 8, PressureLayout).unwrap();
        assert!(coord.invalidate_probe(KIND, ID));
        assert!(coord.promote_to_dispatched(probe, 8).is_err());
        assert!(!coord.invalidate_probe(KIND, ID));
        assert!(direct(&coord).is_ok());
    }

    #[test]
    fn a_probe_cannot_promote_a_matching_id_in_another_coordinator() {
        let first = CloseCoordinator::default();
        let second = CloseCoordinator::default();
        let a = first.begin_probe(key(), 7, AutoGrace).unwrap();
        let b = second.begin_probe(key(), 7, AutoGrace).unwrap();
        assert!(second.promote_to_dispatched(a, 7).is_err());
        assert!(direct(&first).is_ok());
        assert!(second.promote_to_dispatched(b, 7).is_ok());
    }

    #[test]
    fn delivery_wins_even_if_it_finishes_before_promotion() {
        let coord = CloseCoordinator::default();
        let probe = coord.begin_probe(key(), 7, AutoGrace).unwrap();
        let delivery = coord.begin_delivery(key()).unwrap();
        drop(delivery);
        assert!(coord.promote_to_dispatched(probe, 7).is_err());

        let probe = coord.begin_probe(key(), 7, PressureQuota).unwrap();
        let delivery = coord.begin_delivery(key()).unwrap();
        assert_eq!(
            coord.promote_to_dispatched(probe, 7).unwrap_err(),
            "deliveryInProgress"
        );
        assert!(coord.begin_probe(key(), 7, AutoGrace).is_none());
        assert_eq!(direct(&coord).unwrap_err(), "deliveryInProgress");
        drop(delivery);
        assert!(direct(&coord).is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn dispatch_blocks_delivery_and_wakes_waiters_on_worker_exit() {
        let coord = CloseCoordinator::default();
        let probe = coord.begin_probe(key(), 7, AutoGrace).unwrap();
        let worker = coord.promote_to_dispatched(probe, 7).unwrap();
        let id = worker.op_id();
        assert_eq!(
            coord.lock().ops.get(&key()),
            Some(&ClosePhase::Dispatched {
                op_id: id,
                process_gen: 7,
                trigger: AutoGrace,
                wrapper_accepted: false,
            })
        );
        assert!(coord.has_dispatched());
        assert!(coord.is_closing(KIND, ID));
        assert!(coord.is_dispatched(KIND, ID));
        assert_eq!(coord.begin_delivery(key()).unwrap_err(), "sessionClosing");
        assert_eq!(coord.active_delivery_count(KIND, ID), 0);
        assert!(coord.begin_probe(key(), 7, AutoGrace).is_none());
        assert_eq!(direct(&coord).unwrap_err(), "alreadyClosing");
        assert!(coord.mark_wrapper_accepted(KIND, ID, id));
        assert_eq!(
            coord.dispatched_snapshot(KIND, ID),
            Some((id, 7, AutoGrace, true))
        );

        let finished = coord.dispatch_notify.notified();
        drop(worker);
        tokio::time::timeout(Duration::from_secs(1), finished)
            .await
            .unwrap();
        assert!(!coord.has_dispatched());
        assert_eq!(coord.dispatched_snapshot(KIND, ID), None);
        assert!(coord.begin_delivery(key()).is_ok());
        let next = direct(&coord).unwrap();
        assert_ne!(next.op_id(), id);
        assert!(!coord.mark_wrapper_accepted(KIND, ID, id));
        assert_eq!(
            coord.dispatched_snapshot(KIND, ID),
            Some((next.op_id(), 7, ExplicitHuman, false))
        );
    }

    #[test]
    fn invalidating_all_probes_preserves_dispatches_across_sessions() {
        let coord = CloseCoordinator::default();
        let worker = coord
            .reserve_direct_dispatch(key(), 7, ExplicitAgent)
            .unwrap();
        let a = coord
            .begin_probe((KIND, "other".into()), 1, AutoGrace)
            .unwrap();
        let b = coord
            .begin_probe((AgentKind::Claude, ID.into()), 2, PressureQuota)
            .unwrap();
        coord.invalidate_all_probes();
        assert!(coord.promote_to_dispatched(a, 1).is_err());
        assert!(coord.promote_to_dispatched(b, 2).is_err());
        assert!(!coord.invalidate_probe(KIND, ID));
        assert_eq!(
            coord.dispatched_snapshot(KIND, ID),
            Some((worker.op_id(), 7, ExplicitAgent, false))
        );
        drop(worker);
        assert!(!coord.has_dispatched());
    }

    #[tokio::test(start_paused = true)]
    async fn drain_waits_for_the_last_delivery_and_wakes_without_delay() {
        let coord = CloseCoordinator::default();
        let last = coord.begin_delivery(key()).unwrap();
        let _other = coord.begin_delivery((AgentKind::Codex, ID.into())).unwrap();
        let timeout = Duration::from_secs(2);
        let start = tokio::time::Instant::now();
        let (drained, ()) = tokio::join!(
            biased;
            coord.wait_deliveries_drained(KIND, ID, timeout),
            async { drop(last) }
        );
        assert!(drained);
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert_eq!(coord.active_delivery_count(KIND, ID), 0);
        assert!(
            coord
                .wait_deliveries_drained(KIND, ID, Duration::ZERO)
                .await
        );
        assert!(direct(&coord).is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn partial_drain_times_out_and_leaves_the_remaining_delivery_protected() {
        let coord = CloseCoordinator::default();
        let first = coord.begin_delivery(key()).unwrap();
        let _delivery = coord.begin_delivery(key()).unwrap();
        assert_eq!(coord.active_delivery_count(KIND, ID), 2);
        let (drained, ()) = tokio::join!(
            biased;
            coord.wait_deliveries_drained(KIND, ID, Duration::from_secs(1)),
            async { drop(first) }
        );
        assert!(!drained);
        assert_eq!(coord.active_delivery_count(KIND, ID), 1);
        assert_eq!(direct(&coord).unwrap_err(), "deliveryInProgress");
    }

    #[test]
    fn probe_defer_logs_on_state_change_and_resets_when_cleared() {
        let coord = CloseCoordinator::default();
        assert!(coord.note_probe_defer(key(), "no input box"));
        assert!(!coord.note_probe_defer(key(), "no input box"));
        assert!(coord.note_probe_defer(key(), "humanFocused"));
        assert!(!coord.note_probe_defer(key(), "humanFocused"));
        coord.clear_probe_defer(KIND, ID);
        assert!(coord.note_probe_defer(key(), "humanFocused"));
        let probe = coord.begin_probe(key(), 1, AutoGrace).unwrap();
        let dispatched = coord.promote_to_dispatched(probe, 1).unwrap();
        drop(dispatched);
        assert!(coord.note_probe_defer(key(), "humanFocused"));
        coord.invalidate_probe(KIND, ID);
        assert!(coord.note_probe_defer(key(), "humanFocused"));
        let _direct = direct(&coord).unwrap();
        assert!(coord.note_probe_defer(key(), "humanFocused"));
    }
}
