//! Activity samples use the receiver's clock. A new authenticated session starts a new sequence.

use super::wire::PeerActivity;
use std::collections::HashSet;

pub const MAX_PENDING_PER_PEER: usize = 30;
pub const ACTIVE_HEARTBEAT_MS: i64 = 60_000;
const ACTIVITY_TTL_MS: i64 = 90_000;

#[derive(Default)]
pub struct MacReceiver {
    pub nonce: String,
    pub paused: bool,
    pub deflate: bool,
    pub full_view: bool,
    pub advertised_delay: u64,
    pub reserved: HashSet<String>,
    pub confirmed: HashSet<String>,
    pub receive_rev: u64,
    pub inbox_rev: u64,
    pub watch_generation: Option<u64>,
    pub held: Vec<String>,
    pub synced: bool,
    pub(crate) activity: Option<(i64, PeerActivity)>,
}

impl MacReceiver {
    pub fn record(&mut self, now: i64, activity: PeerActivity) {
        if !self.paused
            && self
                .activity
                .as_ref()
                .is_none_or(|(_, old)| activity.seq > old.seq)
        {
            self.activity = Some((now, activity));
        }
    }

    pub fn active(&self, request: Option<&str>, now: i64, delay: u64) -> bool {
        self.synced
            && !self.paused
            && request.is_none_or(|id| self.confirmed.contains(id))
            && self.activity.as_ref().is_some_and(|(at, sample)| {
                let age = now.saturating_sub(*at).max(0);
                sample.active
                    && age <= ACTIVITY_TTL_MS
                    && sample.idle_secs.saturating_add(age as u64 / 1000) < delay
            })
    }
}
