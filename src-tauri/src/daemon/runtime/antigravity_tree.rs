//! Sub-agent conversations of Antigravity, folded into the conversation that started them
//! (`docs/specs/antigravity-deep-integration.md`, D17).
//!
//! A sub-agent is a conversation of its own with its own hooks. Left alone it would show up as a
//! second session, raise its own confirmation card, and "end its turn" while the conversation the
//! person is watching goes on. The host never says which conversation started which, but the
//! transcripts do: the result of the parent's `invoke_subagent` call names the new conversation,
//! and the same files say which messages were sent between conversations and which were read.
//!
//! A *tree* is a root (the conversation the person talks to) and its descendants. Descendants are
//! never sessions of their own: the registry ignores their events (`Observation::subagent`) and
//! their activity only keeps the root alive. A root whose last `Stop` left work running
//! (`fullyIdle == false`) has not ended its turn; it ends when
//!
//! * every descendant has reported its own final `Stop`, and
//! * no message between two conversations of the tree is still unread (the root is woken by it).
//!
//! `Stop(fullyIdle == false)` never holds the synchronous `Stop` hook: `gate` always skips
//! non-final stops immediately so terminal typing, LS RPC steers, and supervised inbox wakes are
//! never blocked while sub-agents run. If a root still finishes before its last child without a
//! follow-up `Stop(fullyIdle == true)`, `settle` ends the root's turn once all descendants finish.
//! A live update carries the tree and transcript offsets across handoff so the next scan resumes
//! where the previous daemon stopped.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{broadcast_agents_state, now_ms, ServerState};
use crate::agents::result::{Observation, TurnResult};
use crate::agents::{AgentKind, LifecycleEvent};

/// A conversation that reported nothing for this long no longer counts as running: the host died
/// or the conversation was dropped, and nothing will say so. The registry gives up on a silent
/// working session after the same time.
const STALE: Duration = Duration::from_secs(crate::agents::registry::WORKING_BACKSTOP_SECS);
/// A message nobody read for this long stops counting as unread. A root reads one within seconds
/// of going idle; a longer silence means the host dropped it, or this module misses how it was
/// read, and neither may keep a turn from ever ending.
const UNREAD_GRACE: Duration = Duration::from_secs(2 * 60);
/// How long a background task without progress notifications still counts as running. Real
/// completion/cancellation messages and a final `Stop(fullyIdle == true)` clear tasks immediately;
/// this only bounds an orphaned task whose host crashed before reporting its end.
const TASK_STALE: Duration = Duration::from_secs(2 * 60 * 60);
#[cfg(test)]
pub(super) const TASK_STALE_FOR_TEST: Duration = TASK_STALE;
/// How long we wait for `agy` to inject `Subagent <id> has gone idle` after a sub-agent finishes
/// without having called `send_message` to its parent in its final work cycle. On `agy 1.6.5`
/// this wakeup arrives within ~0-0.5s; bounding it ensures older hosts that never emit a system
/// idle notice still settle cleanly on the next sweep.
const IDLE_NOTICE_GRACE: Duration = Duration::from_secs(15);
/// Narrow grace window for out-of-order hook delivery when a sub-agent's final `Stop` reaches the
/// daemon just before the root's `Stop(fullyIdle == false)` for the same turn.
const CHILD_FINAL_RACE_GRACE: Duration = Duration::from_secs(5);
/// How long a tree that reported nothing is remembered.
const FORGET_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
/// One pass over a transcript reads at most this much of what was appended since the last one.
const MAX_SCAN_BYTES: u64 = 8 * 1024 * 1024;
/// A tree is a few levels deep at most; this only guards the walk to the root against a cycle.
const MAX_DEPTH: usize = 16;

/// What a hook event says about the conversation it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Seen {
    /// It is working (a session start, an invocation).
    Running,
    /// Its `Stop` left work running; this is how its turn ends once that work is done.
    Waiting(TurnResult),
    /// Its `Stop` ended everything it was doing.
    Final,
}

/// What the tree makes of one event.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Recorded {
    /// The conversation is a sub-agent of another one.
    pub child: bool,
    /// The root whose tree the event may have finished.
    pub root: Option<String>,
    /// Generation of the root node when this event was recorded, used by `follow_up` to avoid
    /// arming a stale `Waiting` after a newer `Running`/`Final` event already arrived.
    pub generation: u64,
    /// Per-daemon monotonic event sequence assigned to this event, preventing a stale first-link
    /// `follow_up` from replaying an obsolete `Waiting` after a newer steer arrived.
    pub seq: u64,
}

/// The answer to a `Stop` hook that wants to confirm the end.
pub(super) enum Gate {
    /// Ask the human now.
    Card,
    /// Do not ask: a sub-agent's own end, any non-final pause (`fullyIdle == false`), or a root
    /// that will be woken again by a message it has not read.
    Skip,
}

struct Node {
    /// When the conversation last reported anything.
    seen: Instant,
    /// It reported something and has not reported a final `Stop` since. Only a descendant's flag
    /// matters; a new descendant is running until it says otherwise.
    running: bool,
    /// When a descendant last reported a final `Stop` (cleared when it runs again). Used to
    /// distinguish an out-of-order sub-agent finish from a later pause for a background task.
    ended_at: Option<Instant>,
    /// When a root last reported `Seen::Running`. A sub-agent that finished before the root's
    /// current turn cannot explain a later `Stop(fullyIdle == false)`.
    last_running: Option<Instant>,
    /// Monotonically incremented on a root's `Running` and `Final` events so an async `follow_up`
    /// never arms a `Waiting` from an earlier turn.
    generation: u64,
    /// A root's last `Stop` left sub-agent work running: how its turn ends once that work is done.
    end: Option<TurnResult>,
    /// Whether this descendant's post-finish system idle notice was already observed by its parent
    /// (via the parent running again or reading the `Subagent <id> has gone idle` step).
    idle_notice_cleared: bool,
}

impl Node {
    fn with_seen(running: bool, seen: Instant) -> Self {
        Node {
            seen,
            running,
            ended_at: None,
            last_running: None,
            generation: 0,
            end: None,
            idle_notice_cleared: false,
        }
    }
}

struct Sent {
    count: u32,
    /// `None` when the message's transcript timestamp was already older than `UNREAD_GRACE` when
    /// discovered (for example on a post-restart rescan).
    at: Option<Instant>,
}

#[derive(Default)]
struct Inner {
    /// Sub-agent → the conversation that created it.
    parent: HashMap<String, String>,
    /// Every conversation of a tree.
    nodes: HashMap<String, Node>,
    /// A fast child can finish before its parent's transcript reveals the link.
    early_finals: HashMap<String, Instant>,
    /// How far each transcript has been read.
    offsets: HashMap<String, u64>,
    /// (sender, recipient) → messages sent.
    sent: HashMap<(String, String), Sent>,
    /// (reader, sender) → messages read.
    read: HashMap<(String, String), u32>,
    /// The orphan grace starts at the last heartbeat or a known timer deadline, whichever
    /// is later. A completion message or final Stop removes the task immediately.
    tasks: HashMap<String, HashMap<String, Instant>>,
    /// Conversations whose last report was a `Stop` that left work running, and when. Any
    /// conversation, in a tree or not: it is what the conversation did last that matters, and the
    /// next thing it does (a turn, a tool, a final `Stop`) ends the pause.
    paused: HashMap<String, Instant>,
    /// Conversations whose transcript has been scanned → recipients of `send_message` in their
    /// last tool-call step (cleared when any non-`send_message` tool or incoming message follows).
    /// Presence distinguishes real transcripts from synthetic unit tests without transcript files.
    tails: HashMap<String, Vec<String>>,
    /// Monotonic in-memory sequence for ordering concurrent `record` / `follow_up` calls.
    seq: u64,
    /// Latest event sequence recorded for each conversation id.
    last_event_seq: HashMap<String, u64>,
    /// Root conversations whose owning session ended (retired). Prevents an in-flight transcript
    /// scan from creating phantom `running: true` descendants after retirement; cleared if the
    /// same conversation id starts running again.
    retired: HashSet<String>,
    /// Conversations whose transcript ended with an incoming tree wakeup (`SYSTEM_MESSAGE` from a
    /// tree member or `sender=system` sub-agent idle notice) while still `paused`, awaiting their
    /// `PreInvocation` (`Seen::Running`). Bounded by `IDLE_NOTICE_GRACE`.
    wakeup_pending_at: HashMap<String, Instant>,
    /// Monotonic virtual clock offset used by tests to advance time forward without subtracting
    /// from `Instant::now()` (which can underflow on freshly booted Linux or Windows VMs).
    #[cfg(test)]
    clock_offset: Duration,
}

impl Inner {
    fn now(&self) -> Instant {
        #[cfg(test)]
        {
            Instant::now() + self.clock_offset
        }
        #[cfg(not(test))]
        {
            Instant::now()
        }
    }

    fn root_of(&self, id: &str) -> String {
        let mut at = id;
        for _ in 0..MAX_DEPTH {
            match self.parent.get(at) {
                Some(parent) => at = parent,
                None => break,
            }
        }
        at.to_string()
    }

    /// A tree ages as a unit.
    fn prune(&mut self, now: Instant) {
        let fresh: HashSet<_> = self
            .nodes
            .iter()
            .filter(|(_, node)| now.duration_since(node.seen) < FORGET_AFTER)
            .map(|(id, _)| self.root_of(id))
            .collect();
        let omitted: HashSet<_> = self
            .nodes
            .keys()
            .filter(|id| !fresh.contains(&self.root_of(id)))
            .cloned()
            .collect();
        let keep = |id: &String| !omitted.contains(id);
        self.parent.retain(|id, _| keep(id));
        self.nodes.retain(|id, _| keep(id));
        self.early_finals
            .retain(|_, at| now.duration_since(*at) < FORGET_AFTER);
        self.offsets.retain(|id, _| keep(id));
        self.sent.retain(|(from, to), _| keep(from) && keep(to));
        self.read
            .retain(|(reader, sender), _| keep(reader) && keep(sender));
        self.tasks.retain(|id, tasks| {
            tasks.retain(|_, seen| now.duration_since(*seen) < TASK_STALE);
            keep(id) && !tasks.is_empty()
        });
        self.paused.retain(|id, at| {
            keep(id) && (now.duration_since(*at) < TASK_STALE || self.tasks.contains_key(id))
        });
        self.tails.retain(|id, _| {
            keep(id) && (self.nodes.contains_key(id) || self.early_finals.contains_key(id))
        });
        self.last_event_seq.retain(|id, _| {
            keep(id)
                && (self.nodes.contains_key(id)
                    || self.paused.contains_key(id)
                    || self.tasks.contains_key(id)
                    || self.early_finals.contains_key(id))
        });
        self.retired.retain(|id| keep(id));
        self.wakeup_pending_at
            .retain(|id, at| keep(id) && now.saturating_duration_since(*at) < IDLE_NOTICE_GRACE);
    }

    /// Every conversation below `of`, at any depth.
    fn descendants(&self, of: &str) -> Vec<String> {
        self.parent
            .keys()
            .filter(|child| self.is_below(child, of))
            .cloned()
            .collect()
    }

    fn is_below(&self, id: &str, of: &str) -> bool {
        let mut at = id;
        for _ in 0..MAX_DEPTH {
            match self.parent.get(at) {
                Some(above) if above == of => return true,
                Some(above) => at = above,
                None => return false,
            }
        }
        false
    }

    fn running_descendants(&self, root: &str) -> bool {
        let now = self.now();
        self.descendants(root).iter().any(|child| {
            self.nodes.get(child).is_some_and(|node| {
                node.running && now.saturating_duration_since(node.seen) < STALE
            })
        })
    }

    /// Whether any finished descendant ended without sending a final `send_message` to its parent
    /// in its last work cycle, so `agy` is about to wake that parent with a system idle notice.
    fn pending_idle_notice(&self, root: &str) -> bool {
        let now = self.now();
        self.descendants(root).into_iter().any(|child| {
            let Some(parent) = self.parent.get(&child) else {
                return false;
            };
            let Some(node) = self.nodes.get(&child) else {
                return false;
            };
            if node.running || node.idle_notice_cleared {
                return false;
            }
            let Some(last_notified) = self.tails.get(&child) else {
                return false;
            };
            if last_notified.iter().any(|recipient| recipient == parent) {
                return false;
            }
            node.ended_at
                .is_some_and(|ended| now.saturating_duration_since(ended) < IDLE_NOTICE_GRACE)
        })
    }

    /// Whether any message between two conversations of the tree is still unread (including a
    /// silent sub-agent finish whose system idle notification is about to wake its parent, or a
    /// tree `SYSTEM_MESSAGE` written to a paused root's transcript before its `PreInvocation`).
    fn unread(&self, root: &str) -> bool {
        let now = self.now();
        if self.pending_idle_notice(root)
            || self
                .wakeup_pending_at
                .get(root)
                .is_some_and(|at| now.saturating_duration_since(*at) < IDLE_NOTICE_GRACE)
        {
            return true;
        }
        let mut members = self.descendants(root);
        members.push(root.to_string());
        self.sent.iter().any(|((from, to), sent)| {
            members.contains(from)
                && members.contains(to)
                && sent
                    .at
                    .is_some_and(|at| now.saturating_duration_since(at) < UNREAD_GRACE)
                && sent.count
                    > self
                        .read
                        .get(&(to.clone(), from.clone()))
                        .copied()
                        .unwrap_or(0)
        })
    }

    /// Whether `id` has any non-subagent background task (`run_command`, `schedule`, …) still in
    /// flight.
    fn running_tasks(&self, id: &str) -> bool {
        let now = self.now();
        self.tasks.get(id).is_some_and(|tasks| {
            tasks
                .values()
                .any(|seen| now.saturating_duration_since(*seen) < TASK_STALE)
        })
    }

    fn is_paused(&self, id: &str) -> bool {
        self.paused.get(id).is_some_and(|at| {
            self.now().saturating_duration_since(*at) < TASK_STALE || self.running_tasks(id)
        })
    }

    fn parking_blocker(&self, root: &str) -> Option<&'static str> {
        if !self.is_paused(root) {
            Some("working")
        } else if !self.running_tasks(root) {
            Some("pausedNoTrackedTasks")
        } else if self.running_descendants(root) {
            Some("pausedRunningDescendants")
        } else if self.unread(root) {
            Some("pausedUnreadTreeMessage")
        } else {
            None
        }
    }

    /// Why `root` is not currently parked for live steer / supervised inbox wakeup. Unlike
    /// [`Self::parking_blocker`], running built-in sub-agents keep the root wakeable as
    /// `EffectiveState::Parked` because `Stop(fullyIdle == false)` no longer holds the hook.
    fn wake_parking_blocker(&self, root: &str) -> Option<&'static str> {
        if !self.is_paused(root) {
            Some("working")
        } else if self.unread(root) {
            Some("pausedUnreadTreeMessage")
        } else if !self.running_tasks(root) && !self.running_descendants(root) {
            Some("pausedNoTrackedWork")
        } else {
            None
        }
    }

    /// Whether a descendant of `root` reported a final `Stop` within [`CHILD_FINAL_RACE_GRACE`]
    /// during `root`'s current turn. Covers the narrow hook-reordering race where a child's final
    /// `Stop` reaches the daemon right before the root's `Stop(fullyIdle == false)`.
    fn child_just_finished(&self, root: &str) -> bool {
        let now = self.now();
        let root_turn = self.nodes.get(root).and_then(|node| node.last_running);
        self.descendants(root).iter().any(|child| {
            self.nodes.get(child).is_some_and(|node| {
                !node.running
                    && node.ended_at.is_some_and(|ended| {
                        now.saturating_duration_since(ended) < CHILD_FINAL_RACE_GRACE
                            && root_turn.is_none_or(|started| ended >= started)
                    })
            })
        })
    }

    /// Whether a root's `Stop(fullyIdle == false)` is waiting on sub-agent work (rather than on a
    /// background command or timer).
    fn waiting_on_subagents(&self, root: &str) -> bool {
        !self.running_tasks(root)
            && (self.running_descendants(root)
                || self.unread(root)
                || self.child_just_finished(root))
    }

    /// Marks finished direct children of `parent` as having had any pending system idle notice
    /// observed, once `parent` runs again or finishes its own turn.
    fn clear_child_idle_notices(&mut self, parent: &str) {
        let children: Vec<String> = self
            .parent
            .iter()
            .filter_map(|(child, p)| (p == parent).then_some(child.clone()))
            .collect();
        for child in children {
            if let Some(node) = self.nodes.get_mut(&child) {
                if !node.running {
                    node.idle_notice_cleared = true;
                }
            }
        }
    }

    fn record_inner(&mut self, id: &str, seen: Seen, seq: u64) -> Recorded {
        let now = self.now();
        if seen == Seen::Final {
            self.tasks.remove(id);
        }
        match &seen {
            Seen::Waiting(_) => {
                self.retired.remove(id);
                self.paused.insert(id.to_string(), now);
            }
            Seen::Running => {
                self.retired.remove(id);
                self.paused.remove(id);
                self.wakeup_pending_at.remove(id);
                self.clear_child_idle_notices(id);
            }
            Seen::Final => {
                self.paused.remove(id);
                self.wakeup_pending_at.remove(id);
                self.clear_child_idle_notices(id);
            }
        }
        let child = self.parent.contains_key(id);
        if !child {
            match seen {
                Seen::Final => {
                    self.early_finals.insert(id.to_string(), now);
                }
                Seen::Running => {
                    self.early_finals.remove(id);
                }
                Seen::Waiting(_) => {}
            }
        }
        if !child && !self.nodes.contains_key(id) {
            return Recorded {
                seq,
                ..Recorded::default()
            };
        }
        let root = self.root_of(id);
        let generation = if child {
            let Some(node) = self.nodes.get_mut(id) else {
                return Recorded {
                    seq,
                    ..Recorded::default()
                };
            };
            node.seen = now;
            node.running = seen != Seen::Final;
            node.ended_at = (seen == Seen::Final).then_some(now);
            node.idle_notice_cleared = false;
            self.nodes.get(&root).map_or(0, |root| root.generation)
        } else {
            let wait_for_subagents =
                matches!(seen, Seen::Waiting(_)) && self.waiting_on_subagents(id);
            let Some(node) = self.nodes.get_mut(id) else {
                return Recorded {
                    seq,
                    ..Recorded::default()
                };
            };
            node.seen = now;
            match seen {
                Seen::Waiting(end) => {
                    // Only arm a deferred turn end when this `Stop(fullyIdle == false)` is waiting
                    // on sub-agent work. A pause for a background command or timer leaves `end`
                    // empty so `settle()` keeps the session working.
                    node.end = wait_for_subagents.then_some(end);
                }
                // A root that works again has nothing left to wait for.
                Seen::Running => {
                    node.last_running = Some(now);
                    node.generation = node.generation.wrapping_add(1);
                    node.end = None;
                }
                Seen::Final => {
                    node.generation = node.generation.wrapping_add(1);
                    node.end = None;
                }
            }
            node.generation
        };
        Recorded {
            child,
            root: Some(root),
            generation,
            seq,
        }
    }

    /// The end of `root`'s turn, if everything it waited for is done.
    fn settle(&mut self, root: &str) -> Option<TurnResult> {
        if self.running_descendants(root) || self.unread(root) || self.running_tasks(root) {
            return None;
        }
        let end = self.nodes.get_mut(root)?.end.take()?;
        self.paused.remove(root);
        Some(end)
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct AntigravityTreeCheckpoint {
    parent: HashMap<String, String>,
    nodes: HashMap<String, NodeCheckpoint>,
    #[serde(default)]
    early_finals: HashMap<String, u64>,
    offsets: HashMap<String, u64>,
    sent: Vec<SentCheckpoint>,
    read: Vec<(String, String, u32)>,
    paused: HashMap<String, u64>,
    tasks: HashMap<String, HashMap<String, u64>>,
    #[serde(default)]
    tails: HashMap<String, Vec<String>>,
}

#[derive(Serialize, Deserialize)]
struct NodeCheckpoint {
    seen_at_ms: u64,
    running: bool,
    ended_at_ms: Option<u64>,
    last_running_ms: Option<u64>,
    end: Option<TurnResult>,
    #[serde(default)]
    idle_notice_cleared: bool,
}

#[derive(Serialize, Deserialize)]
struct SentCheckpoint {
    from: String,
    to: String,
    count: u32,
    at_ms: Option<u64>,
}

/// The groups of conversations the daemon knows of.
#[derive(Default)]
pub(super) struct Trees {
    inner: Mutex<Inner>,
    /// Where tests keep the transcripts, instead of the account's Antigravity directories.
    #[cfg(test)]
    home: Mutex<Option<std::path::PathBuf>>,
}

impl Trees {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn checkpoint(&self) -> AntigravityTreeCheckpoint {
        let mut inner = self.lock();
        let now = inner.now();
        let wall = now_ms();
        inner.prune(now);
        let millis = |duration: Duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
        let timestamp = |seen: Instant| {
            if seen > now {
                wall.saturating_add(millis(seen.duration_since(now)))
            } else {
                wall.saturating_sub(millis(now.duration_since(seen)))
            }
        };
        let timestamps = |entries: &HashMap<String, Instant>| {
            entries
                .iter()
                .map(|(id, &at)| (id.clone(), timestamp(at)))
                .collect()
        };
        AntigravityTreeCheckpoint {
            parent: inner.parent.clone(),
            early_finals: timestamps(&inner.early_finals),
            nodes: inner
                .nodes
                .iter()
                .map(|(id, node)| {
                    (
                        id.clone(),
                        NodeCheckpoint {
                            seen_at_ms: timestamp(node.seen),
                            running: node.running,
                            ended_at_ms: node.ended_at.map(timestamp),
                            last_running_ms: node.last_running.map(timestamp),
                            end: node.end.clone(),
                            idle_notice_cleared: node.idle_notice_cleared,
                        },
                    )
                })
                .collect(),
            offsets: inner
                .offsets
                .iter()
                .filter(|(id, _)| {
                    inner.nodes.contains_key(*id)
                        || inner.tasks.contains_key(*id)
                        || inner.paused.contains_key(*id)
                        || inner.early_finals.contains_key(*id)
                        || inner.tails.contains_key(*id)
                        || inner.sent.keys().any(|(from, _)| from == *id)
                        || inner.read.keys().any(|(reader, _)| reader == *id)
                })
                .map(|(id, &offset)| (id.clone(), offset))
                .collect(),
            sent: inner
                .sent
                .iter()
                .map(|((from, to), sent)| SentCheckpoint {
                    from: from.clone(),
                    to: to.clone(),
                    count: sent.count,
                    at_ms: sent
                        .at
                        .filter(|at| now.duration_since(*at) < UNREAD_GRACE)
                        .map(timestamp),
                })
                .collect(),
            read: inner
                .read
                .iter()
                .map(|((reader, sender), &count)| (reader.clone(), sender.clone(), count))
                .collect(),
            paused: timestamps(&inner.paused),
            tasks: inner
                .tasks
                .iter()
                .map(|(id, tasks)| (id.clone(), timestamps(tasks)))
                .collect(),
            tails: inner.tails.clone(),
        }
    }

    pub(super) fn restore(&self, checkpoint: AntigravityTreeCheckpoint) {
        let now = Instant::now();
        let wall = now_ms();
        let instant = |ms| {
            let age = Duration::from_millis(wall.saturating_sub(ms)).min(FORGET_AFTER);
            now.checked_sub(age).unwrap_or(now)
        };
        let instants = |entries: HashMap<String, u64>| {
            entries
                .into_iter()
                .map(|(id, ms)| (id, instant(ms)))
                .collect()
        };
        let mut saved = Inner {
            parent: checkpoint.parent,
            early_finals: instants(checkpoint.early_finals),
            nodes: checkpoint
                .nodes
                .into_iter()
                .map(|(id, node)| {
                    (
                        id,
                        Node {
                            ended_at: node.ended_at_ms.map(instant),
                            last_running: node.last_running_ms.map(instant),
                            end: node.end,
                            idle_notice_cleared: node.idle_notice_cleared,
                            ..Node::with_seen(node.running, instant(node.seen_at_ms))
                        },
                    )
                })
                .collect(),
            offsets: checkpoint.offsets,
            sent: checkpoint
                .sent
                .into_iter()
                .map(|sent| {
                    let at = sent
                        .at_ms
                        .map(instant)
                        .filter(|at| now.duration_since(*at) < UNREAD_GRACE);
                    (
                        (sent.from, sent.to),
                        Sent {
                            count: sent.count,
                            at,
                        },
                    )
                })
                .collect(),
            read: checkpoint
                .read
                .into_iter()
                .map(|(reader, sender, count)| ((reader, sender), count))
                .collect(),
            paused: instants(checkpoint.paused),
            tasks: checkpoint
                .tasks
                .into_iter()
                .map(|(id, tasks)| {
                    let tasks = tasks
                        .into_iter()
                        .map(|(task, ms)| {
                            let at = if ms > wall {
                                future_task_time(now, Duration::from_millis(ms - wall))
                            } else {
                                instant(ms)
                            };
                            (task, at)
                        })
                        .collect();
                    (id, tasks)
                })
                .collect(),
            tails: checkpoint.tails,
            seq: 0,
            last_event_seq: HashMap::new(),
            retired: HashSet::new(),
            wakeup_pending_at: HashMap::new(),
            #[cfg(test)]
            clock_offset: Duration::ZERO,
        };
        saved.prune(now);
        *self.lock() = saved;
    }

    /// The step log of a conversation, wherever the host keeps it.
    fn transcript(&self, id: &str) -> Option<std::path::PathBuf> {
        #[cfg(test)]
        if let Some(home) = self.home.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return crate::agents::title::antigravity_transcript_in(&home, id);
        }
        crate::agents::title::transcript_path(AgentKind::Antigravity, id)
    }

    #[cfg(test)]
    pub fn look_in(&self, home: &Path) {
        *self.home.lock().unwrap_or_else(|e| e.into_inner()) = Some(home.to_path_buf());
    }

    /// Records that `parent` created `child`. Returns whether the link is new. A conversation has
    /// one parent (the first one that named it), and never an ancestor of its own as a child.
    #[cfg(test)]
    pub fn link(&self, parent: &str, child: &str) -> bool {
        self.link_at(parent, child, None)
    }

    /// Same as [`Self::link`], using the step's `created_at` timestamp when available so a
    /// historical sub-agent rediscovered after a daemon restart is not treated as freshly running
    /// for another full [`STALE`] window.
    fn link_at(&self, parent: &str, child: &str, created_at: Option<SystemTime>) -> bool {
        if parent == child {
            return false;
        }
        let mut inner = self.lock();
        if inner.parent.contains_key(child) {
            return false;
        }
        let mut at = parent;
        for _ in 0..MAX_DEPTH {
            if at == child {
                return false;
            }
            match inner.parent.get(at) {
                Some(above) => at = above,
                None => break,
            }
        }
        let now = inner.now();
        inner.parent.insert(child.to_string(), parent.to_string());
        inner
            .nodes
            .entry(parent.to_string())
            .or_insert_with(|| Node::with_seen(false, now));
        let root_retired = inner.retired.contains(&inner.root_of(parent));
        let child_node = if let Some(ended_at) = inner.early_finals.remove(child) {
            Node {
                ended_at: Some(ended_at),
                ..Node::with_seen(false, ended_at)
            }
        } else if root_retired {
            Node {
                idle_notice_cleared: true,
                ..Node::with_seen(false, now)
            }
        } else {
            match step_age(created_at, SystemTime::now()) {
                Some(age) if age >= STALE => Node::with_seen(false, now),
                Some(age) => Node::with_seen(true, now.checked_sub(age).unwrap_or(now)),
                // Without a step timestamp, assume a newly linked sub-agent is about to run.
                None => Node::with_seen(true, now),
            }
        };
        inner.nodes.insert(child.to_string(), child_node);
        true
    }

    /// The conversation and every one below it, for reading their transcripts.
    pub fn tree_of(&self, id: &str) -> Vec<String> {
        let inner = self.lock();
        let mut ids = vec![id.to_string()];
        ids.extend(inner.descendants(id));
        ids
    }

    /// Descendants of `id` partitioned into currently running vs historical (completed/stale),
    /// so bounded discovery scans can prioritize live conversations ahead of historical ones.
    fn descendants_by_running(&self, id: &str) -> (Vec<String>, Vec<String>) {
        let inner = self.lock();
        let now = inner.now();
        let mut running = Vec::new();
        let mut historical = Vec::new();
        for child in inner.descendants(id) {
            let is_running = inner.nodes.get(&child).is_some_and(|node| {
                node.running && now.saturating_duration_since(node.seen) < STALE
            });
            if is_running {
                running.push(child);
            } else {
                historical.push(child);
            }
        }
        (running, historical)
    }

    fn offset(&self, id: &str) -> u64 {
        self.lock().offsets.get(id).copied().unwrap_or(0)
    }

    /// Commits a transcript scan only if `id`'s offset has not advanced since `expected_from`,
    /// preventing concurrent scans from double-counting messages or tasks.
    fn apply_cas(
        &self,
        id: &str,
        expected_from: u64,
        found: Found,
        offset: u64,
        restarted: bool,
    ) -> Result<Vec<String>, ()> {
        let inner = self.lock();
        let current = inner.offsets.get(id).copied().unwrap_or(0);
        if current != expected_from {
            return Err(());
        }
        Ok(self.apply_locked(inner, id, found, offset, restarted))
    }

    #[cfg(test)]
    fn apply(&self, id: &str, found: Found, offset: u64, restarted: bool) -> Vec<String> {
        let inner = self.lock();
        self.apply_locked(inner, id, found, offset, restarted)
    }

    /// Takes in what a pass over `id`'s transcript found; returns the conversations it linked.
    /// `restarted` means the file was shorter than the last offset (replaced): what this
    /// conversation had sent, read, or started is counted again from the start.
    fn apply_locked(
        &self,
        mut inner: std::sync::MutexGuard<'_, Inner>,
        id: &str,
        found: Found,
        offset: u64,
        restarted: bool,
    ) -> Vec<String> {
        inner.offsets.insert(id.to_string(), offset);
        if restarted {
            inner.sent.retain(|(from, _), _| from != id);
            inner.read.retain(|(reader, _), _| reader != id);
            inner.tasks.remove(id);
            inner.tails.remove(id);
            inner.wakeup_pending_at.remove(id);
        }
        let now = inner.now();
        let now_sys = SystemTime::now();
        if let Some(recipients) = found.last_notified {
            inner.tails.insert(id.to_string(), recipients);
        } else if found.saw_steps {
            inner.tails.entry(id.to_string()).or_default();
        }
        // If the latest step in a paused conversation's transcript is an incoming tree wakeup
        // (`SYSTEM_MESSAGE` from a sub-agent or `sender=system` idle notice) with no subsequent
        // `PLANNER_RESPONSE`, hold settlement until its `PreInvocation` (`Seen::Running`) arrives.
        match found.tail_is_tree_wakeup {
            Some(true) if inner.paused.contains_key(id) => {
                inner.wakeup_pending_at.insert(id.to_string(), now);
            }
            Some(false) => {
                inner.wakeup_pending_at.remove(id);
            }
            _ => {}
        }
        // Only clear a child's pending idle notice from transcript text when the parent is NOT
        // paused: a paused parent must wait for its own `PreInvocation` (`Seen::Running`) so a
        // child follow-up that sees the written notice first cannot prematurely settle the root.
        if !inner.paused.contains_key(id) {
            for child_id in found.idle_notices_read {
                if inner
                    .parent
                    .get(&child_id)
                    .is_some_and(|parent| parent == id)
                {
                    if let Some(node) = inner.nodes.get_mut(&child_id) {
                        node.idle_notice_cleared = true;
                    }
                }
            }
        }
        for (recipient, at) in found.sent {
            let age = step_age(at, now_sys);
            let sent_at = match age {
                Some(age) if age >= UNREAD_GRACE => None,
                Some(age) => Some(now.checked_sub(age).unwrap_or(now)),
                None => Some(now),
            };
            let sent = inner
                .sent
                .entry((id.to_string(), recipient))
                .or_insert(Sent {
                    count: 0,
                    at: sent_at,
                });
            sent.count += 1;
            sent.at = sent_at;
        }
        for sender in found.read {
            *inner.read.entry((id.to_string(), sender)).or_insert(0) += 1;
        }
        for (task_id, at) in found.tasks_started {
            let age = step_age(at, now_sys);
            if age.is_some_and(|age| age >= TASK_STALE) {
                continue;
            }
            let seen = match at.and_then(|at| at.duration_since(now_sys).ok()) {
                Some(remaining) => future_task_time(now, remaining),
                None => age.and_then(|age| now.checked_sub(age)).unwrap_or(now),
            };
            inner
                .tasks
                .entry(id.to_string())
                .or_default()
                .insert(task_id, seen);
        }
        for task_id in found.tasks_active {
            if let Some(tasks) = inner.tasks.get_mut(id) {
                if let Some(seen) = tasks.get_mut(&task_id) {
                    *seen = (*seen).max(now);
                }
            }
        }
        for task_id in found.tasks_ended {
            if let Some(tasks) = inner.tasks.get_mut(id) {
                tasks.remove(&task_id);
                if tasks.is_empty() {
                    inner.tasks.remove(id);
                }
            }
        }
        drop(inner);
        found
            .created
            .into_iter()
            .filter_map(|(child, at)| self.link_at(id, &child, at).then_some(child))
            .collect()
    }

    pub(super) fn is_child(&self, id: &str) -> bool {
        self.lock().parent.contains_key(id)
    }

    /// Whether the conversation is part of a tree, as a root or as a sub-agent.
    fn in_tree(&self, id: &str) -> bool {
        self.lock().nodes.contains_key(id)
    }

    /// Records an event without creating a tree for an unlinked conversation.
    pub fn record(&self, id: &str, seen: Seen) -> Recorded {
        let mut inner = self.lock();
        inner.seq = inner.seq.wrapping_add(1);
        let seq = inner.seq;
        inner.last_event_seq.insert(id.to_string(), seq);
        inner.record_inner(id, seen, seq)
    }

    fn is_latest_seq(&self, id: &str, seq: u64) -> bool {
        self.lock().last_event_seq.get(id) == Some(&seq)
    }

    /// Replays an unlinked event onto a freshly discovered tree node only if no newer event has
    /// been recorded for `id` while transcript scanning yielded.
    fn record_first_link_if_latest(&self, id: &str, seen: Seen, seq: u64) -> Option<Recorded> {
        let mut inner = self.lock();
        if inner.last_event_seq.get(id) != Some(&seq) {
            return None;
        }
        Some(inner.record_inner(id, seen, seq))
    }

    /// Retires stale paused, background-task, and running-descendant state when an owning
    /// Antigravity root session ends (process death, PID rotation, TTL expiry, SessionEnd, or
    /// explicit force-close), while preserving parent links so stray late sub-agent hooks remain
    /// folded and invalidating any in-flight first-link `follow_up` sequences.
    pub(super) fn retire(&self, id: &str) {
        let mut inner = self.lock();
        if inner.parent.contains_key(id) {
            return;
        }
        inner.seq = inner.seq.wrapping_add(1);
        let seq = inner.seq;
        inner.last_event_seq.insert(id.to_string(), seq);
        inner.retired.insert(id.to_string());
        inner.paused.remove(id);
        inner.wakeup_pending_at.remove(id);
        inner.tasks.remove(id);
        let descendants = inner.descendants(id);
        if let Some(node) = inner.nodes.get_mut(id) {
            node.end = None;
            node.running = false;
            node.generation = node.generation.wrapping_add(1);
        }
        for child in descendants {
            inner.last_event_seq.insert(child.clone(), seq);
            inner.paused.remove(&child);
            inner.wakeup_pending_at.remove(&child);
            inner.tasks.remove(&child);
            if let Some(node) = inner.nodes.get_mut(&child) {
                node.running = false;
                node.end = None;
                node.idle_notice_cleared = true;
            }
        }
    }

    /// Re-evaluates a root's `Seen::Waiting` after `refresh` has scanned the latest transcript
    /// lines (which may have revealed a newly started background task or a newly created
    /// sub-agent).
    fn reconcile_waiting(&self, root: &str, seen: &Seen, generation: u64) {
        let Seen::Waiting(end) = seen else {
            return;
        };
        let mut inner = self.lock();
        if inner.nodes.get(root).map(|node| node.generation) != Some(generation) {
            return;
        }
        let wait_for_subagents = inner.waiting_on_subagents(root);
        let has_tasks = inner.running_tasks(root);
        let Some(node) = inner.nodes.get_mut(root) else {
            return;
        };
        if has_tasks {
            node.end = None;
        } else if wait_for_subagents {
            node.end = Some(end.clone());
        } else {
            node.end = None;
        }
    }

    /// The end of `root`'s turn, once everything it waited for is done.
    pub fn settle(&self, root: &str) -> Option<TurnResult> {
        self.lock().settle(root)
    }

    /// What a `Stop` hook that wants to confirm the end is told. Only a genuine final `Stop`
    /// (`fullyIdle == true`) for a root with no unread inter-agent message may raise a card;
    /// sub-agents and all non-final stops (`fullyIdle == false`) skip immediately without holding.
    pub fn gate(&self, id: &str, final_stop: bool) -> Gate {
        let inner = self.lock();
        if inner.parent.contains_key(id) || !final_stop {
            return Gate::Skip;
        }
        if inner.nodes.contains_key(id) && inner.unread(id) {
            return Gate::Skip;
        }
        Gate::Card
    }

    /// Settles what time alone has decided (a sub-agent that went silent), and forgets trees nobody
    /// has heard of for a day. Returns the roots whose turn ended.
    pub fn sweep(&self) -> Vec<(String, TurnResult)> {
        let mut inner = self.lock();
        let roots: Vec<String> = inner
            .nodes
            .iter()
            .filter(|(id, node)| !inner.parent.contains_key(*id) && node.end.is_some())
            .map(|(id, _)| id.clone())
            .collect();
        let ended = roots
            .into_iter()
            .filter_map(|root| inner.settle(&root).map(|end| (root, end)))
            .collect();
        let now = inner.now();
        inner.prune(now);
        ended
    }

    /// Folded children have no registry records. Count only those still running.
    pub(super) fn has_running_descendants(&self, id: &str) -> bool {
        self.lock().running_descendants(id)
    }

    /// Puts a conversation in the state of one that waits for a background command.
    #[cfg(test)]
    pub(super) fn park_for_test(&self, id: &str) {
        let mut inner = self.lock();
        let now = inner.now();
        inner.paused.insert(id.to_string(), now);
        inner
            .tasks
            .entry(id.to_string())
            .or_default()
            .insert(format!("{id}/task-1"), now);
    }

    /// Advances the test virtual clock forward to simulate elapsed wall time without underflowing
    /// `Instant::now()` on low-uptime VMs.
    #[cfg(test)]
    pub(super) fn age_for_test(&self, delta: Duration) {
        self.lock().clock_offset += delta;
    }

    /// Whether the conversation's last `Stop` left only background commands or timers running: its
    /// turn has not ended, but the model is not working either. Used for `ParkedOnBackground`
    /// quiescence and backstop keepalive; see [`Self::parked_for_wakeup`] for live steer / inbox
    /// wake routing.
    pub fn parked_on_tasks(&self, id: &str) -> bool {
        self.parking_blocker(id).is_none()
    }

    /// Whether the conversation's last `Stop(fullyIdle == false)` paused waiting on background
    /// tasks and/or running built-in sub-agents with no unread inter-agent message, so incoming
    /// steers and supervised inbox wakes should target `EffectiveState::Parked` immediately.
    pub fn parked_for_wakeup(&self, id: &str) -> bool {
        self.wake_parking_blocker(id).is_none()
    }

    /// Whether `id`'s last report was a non-final `Stop(fullyIdle == false)` that left background
    /// work or sub-agents running within the same logical turn.
    pub fn is_paused(&self, id: &str) -> bool {
        self.lock().is_paused(id)
    }

    /// Keeps existing paused state, tracked background tasks, and tree liveness fresh for sessions
    /// waiting on an in-flight `AskHuman` request so waits longer than `TASK_STALE` do not expire
    /// `paused` before the wake-up `PreInvocation(0)` arrives. Never inserts new entries.
    pub(super) fn refresh_by_session_ids(&self, session_ids: &[String]) -> bool {
        if session_ids.is_empty() {
            return false;
        }
        let mut inner = self.lock();
        let now = inner.now();
        let mut hit = false;
        for id in session_ids {
            if let Some(at) = inner.paused.get_mut(id) {
                *at = now;
                hit = true;
            }
            if let Some(tasks) = inner.tasks.get_mut(id) {
                for seen in tasks.values_mut() {
                    *seen = (*seen).max(now);
                    hit = true;
                }
            }
            if let Some(node) = inner.nodes.get_mut(id) {
                node.seen = now;
                hit = true;
            }
        }
        hit
    }

    #[cfg(test)]
    pub(super) fn parking_blocker(&self, id: &str) -> Option<&'static str> {
        let inner = self.lock();
        inner.parking_blocker(&inner.root_of(id))
    }

    #[cfg(not(test))]
    fn parking_blocker(&self, id: &str) -> Option<&'static str> {
        let inner = self.lock();
        inner.parking_blocker(&inner.root_of(id))
    }

    pub(super) fn wake_parking_blocker(&self, id: &str) -> Option<&'static str> {
        let inner = self.lock();
        inner.wake_parking_blocker(&inner.root_of(id))
    }

    pub(super) fn parked_session_ids(&self) -> Vec<String> {
        let inner = self.lock();
        inner
            .paused
            .keys()
            .filter(|id| !inner.parent.contains_key(*id) && inner.parking_blocker(id).is_none())
            .cloned()
            .collect()
    }
}

/// What one pass over a transcript found.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Found {
    /// Conversations this one created, with each step's `created_at` timestamp when present.
    pub created: Vec<(String, Option<SystemTime>)>,
    /// Recipients of the messages it sent, with each step's `created_at` timestamp when present.
    pub sent: Vec<(String, Option<SystemTime>)>,
    /// Senders of the messages it read.
    pub read: Vec<String>,
    /// The task deadline for one-shot timers, otherwise the creation time.
    pub tasks_started: Vec<(String, Option<SystemTime>)>,
    /// Background tasks that emitted a progress heartbeat (still running).
    pub tasks_active: Vec<String>,
    /// Background tasks that finished, were canceled, or fired a one-shot timer.
    pub tasks_ended: Vec<String>,
    /// Whether this pass parsed at least one completed step from a real transcript.
    pub saw_steps: bool,
    /// Recipients notified by a trailing `send_message`-only planner step, or `Some([])` when
    /// subsequent non-`send_message` tool work or a new incoming message occurred afterward.
    pub last_notified: Option<Vec<String>>,
    /// Sub-agent IDs announced via `sender=system` `"Subagent <uuid> has gone idle"`.
    pub idle_notices_read: Vec<String>,
    /// Whether the last turn-boundary step scanned was an incoming tree `SYSTEM_MESSAGE` (an
    /// inter-agent message or a `sender=system` sub-agent idle notice) without a subsequent
    /// `PLANNER_RESPONSE` or `USER_INPUT`.
    pub tail_is_tree_wakeup: Option<bool>,
}

#[cfg(test)]
use crate::agents::activity::ANTIGRAVITY_BG_TASK_STILL_RUNNING as BG_TASK_STILL_RUNNING;
use crate::agents::activity::{
    antigravity_normalized_uuid as normalized, antigravity_parse_system_messages,
    antigravity_started_task as started_task, antigravity_strip_step_timestamps,
    antigravity_task_description, AntigravitySystemMessage,
    ANTIGRAVITY_BG_TASK_STARTED as BG_TASK_STARTED, ANTIGRAVITY_SYSTEM_MESSAGE_PREFIX as MESSAGE,
};

/// The result of an `invoke_subagent` call begins with this line (after the step's timestamps).
const CREATED: &str = "Created the following subagent:";

fn step_time(step: &Value) -> Option<SystemTime> {
    let raw = step.get("created_at")?.as_str()?.trim();
    let parsed = chrono::DateTime::parse_from_rfc3339(raw).ok()?;
    Some(SystemTime::from(parsed))
}

fn timer_deadline(step: &Value, created: Option<SystemTime>) -> Option<SystemTime> {
    let description = antigravity_task_description(step)?.strip_prefix("Timer: ")?;
    let mut duration = description.split(", Prompt: ").next()?.trim();
    let mut seconds = 0u64;
    for (unit, scale) in [('d', 86_400), ('h', 3600), ('m', 60), ('s', 1)] {
        if let Some((n, rest)) = duration.split_once(unit) {
            seconds = seconds.checked_add(n.parse::<u64>().ok()?.checked_mul(scale)?)?;
            duration = rest.trim_start();
        }
    }
    // Timers longer than the tree retention window get only the ordinary orphan grace.
    if !duration.is_empty() || seconds == 0 || seconds > FORGET_AFTER.as_secs() {
        return None;
    }
    // Some step logs only include the creation timestamp in the tool result header.
    let created = created.or_else(|| {
        let header = step["content"]
            .as_str()?
            .lines()
            .next()?
            .strip_prefix("Created At: ")?;
        chrono::DateTime::parse_from_rfc3339(header.trim())
            .ok()
            .map(SystemTime::from)
    })?;
    created.checked_add(Duration::from_secs(seconds))
}

// Bound the grace period's starting point even with clock skew or a damaged checkpoint.
fn future_task_time(now: Instant, remaining: Duration) -> Instant {
    now.checked_add(remaining.min(FORGET_AFTER)).unwrap_or(now)
}

fn step_age(at: Option<SystemTime>, now_sys: SystemTime) -> Option<Duration> {
    Some(now_sys.duration_since(at?).unwrap_or(Duration::ZERO))
}

/// The conversation a finished `invoke_subagent` step created. Only the first line of the result
/// counts, so a command that merely prints a transcript containing the sentence does not.
fn created_by(step: &Value) -> Option<String> {
    let content = step.get("content")?.as_str()?;
    let body = antigravity_strip_step_timestamps(content).join("\n");
    let rest = body.strip_prefix(CREATED)?;
    let object = rest.find('{').map(|start| &rest[start..])?;
    let created: Value = serde_json::Deserializer::from_str(object)
        .into_iter::<Value>()
        .next()?
        .ok()?;
    normalized(created.get("conversationId")?.as_str()?)
}

/// Parses `[Message] ` headers from a `SYSTEM_MESSAGE`: bare UUID senders are inter-agent messages
/// read by this conversation, `<uuid>/task-<id>` senders are background task notifications, and
/// `sender=system` `"Subagent <uuid> has gone idle"` records that the parent read a child's
/// automatic idle notice.
fn parse_system_messages(content: &str, found: &mut Found) {
    for message in antigravity_parse_system_messages(content) {
        match message {
            AntigravitySystemMessage::Agent(conv) => found.read.push(conv),
            AntigravitySystemMessage::TaskActive(task_id) => found.tasks_active.push(task_id),
            AntigravitySystemMessage::TaskEnded(task_id) => found.tasks_ended.push(task_id),
        }
    }
    for line in content.lines() {
        let Some(rest) = line.strip_prefix(MESSAGE) else {
            continue;
        };
        if !rest.contains(" sender=system ") {
            continue;
        }
        let Some(after) = rest.split(" content=Subagent ").nth(1) else {
            continue;
        };
        let Some(uuid_token) = after
            .strip_suffix(" has gone idle")
            .or_else(|| after.split_once(" has gone idle").map(|(head, _)| head))
        else {
            continue;
        };
        if let Some(child_id) = normalized(uuid_token) {
            found.idle_notices_read.push(child_id);
        }
    }
}

fn scan_line(line: &str, found: &mut Found) {
    if !(line.contains(CREATED)
        || line.contains(BG_TASK_STARTED)
        || line.contains("send_message")
        || line.contains(MESSAGE)
        || line.contains("\"PLANNER_RESPONSE\"")
        || line.contains("\"USER_INPUT\""))
    {
        return;
    }
    let Ok(step) = serde_json::from_str::<Value>(line) else {
        return;
    };
    let status = step.get("status").and_then(Value::as_str);
    let step_at = step_time(&step);
    // Background task steps are recorded with `status == "RUNNING"` and stay that way in the
    // append-only log; their completion arrives later as a `SYSTEM_MESSAGE`.
    if step.get("type").and_then(Value::as_str) == Some("GENERIC")
        && matches!(status, Some("RUNNING" | "DONE"))
    {
        if let Some(task_id) = started_task(&step) {
            // Only a known deadline can move the start of the orphan grace into the future.
            let at = timer_deadline(&step, step_at)
                .or_else(|| step_at.filter(|at| *at <= SystemTime::now()));
            found.tasks_started.push((task_id, at));
        }
    }
    // Other step types are counted once they are done.
    if status != Some("DONE") {
        return;
    }
    found.saw_steps = true;
    match step.get("type").and_then(Value::as_str) {
        Some("GENERIC") => {
            if let Some(child) = created_by(&step) {
                found.created.push((child, step_at));
            }
        }
        Some("PLANNER_RESPONSE") => {
            found.tail_is_tree_wakeup = Some(false);
            let calls = step.get("tool_calls").and_then(Value::as_array);
            let mut sent_recipients = Vec::new();
            let mut has_other_tool = false;
            for call in calls.into_iter().flatten() {
                if call.get("name").and_then(Value::as_str) == Some("send_message") {
                    if let Some(recipient) = call["args"]["Recipient"].as_str().and_then(normalized)
                    {
                        found.sent.push((recipient.clone(), step_at));
                        sent_recipients.push(recipient);
                    }
                } else {
                    has_other_tool = true;
                }
            }
            if has_other_tool {
                found.last_notified = Some(Vec::new());
            } else if !sent_recipients.is_empty() {
                found.last_notified = Some(sent_recipients);
            }
        }
        Some("SYSTEM_MESSAGE") => {
            found.last_notified = Some(Vec::new());
            if let Some(content) = step.get("content").and_then(Value::as_str) {
                let prev_reads = found.read.len();
                let prev_idle = found.idle_notices_read.len();
                parse_system_messages(content, found);
                if found.read.len() > prev_reads || found.idle_notices_read.len() > prev_idle {
                    found.tail_is_tree_wakeup = Some(true);
                }
            }
        }
        Some("USER_INPUT") => {
            found.last_notified = Some(Vec::new());
            found.tail_is_tree_wakeup = Some(false);
        }
        _ => {}
    }
}

/// Reads the complete lines appended to a transcript since `from`. Returns what they say, the new
/// offset, and whether the file was shorter than `from` (so it was read from its start again).
fn scan_file(path: &Path, from: u64) -> (Found, u64, bool) {
    let mut found = Found::default();
    let Ok(mut file) = std::fs::File::open(path) else {
        return (found, from, false);
    };
    let Ok(len) = file.metadata().map(|meta| meta.len()) else {
        return (found, from, false);
    };
    let restarted = from > len;
    let start = if restarted { 0 } else { from };
    if start == len || file.seek(SeekFrom::Start(start)).is_err() {
        return (found, start, restarted);
    }
    let mut buffer = Vec::new();
    if file.take(MAX_SCAN_BYTES).read_to_end(&mut buffer).is_err() {
        return (found, start, restarted);
    }
    // Only a complete line is read: the host may be in the middle of writing the last one. A chunk
    // without any line break that fills the whole allowance is one enormous step (a tool's output);
    // it is skipped rather than blocking every later step.
    let consumed = match buffer.iter().rposition(|byte| *byte == b'\n') {
        Some(at) => at + 1,
        None if buffer.len() as u64 >= MAX_SCAN_BYTES => buffer.len(),
        None => 0,
    };
    for line in String::from_utf8_lossy(&buffer[..consumed]).lines() {
        scan_line(line, &mut found);
    }
    (found, start + consumed as u64, restarted)
}

/// Reads what `id`'s transcript gained since the last look using offset CAS so concurrent scans
/// never double-count messages or tasks. Returns any newly linked sub-agent IDs.
async fn refresh_one(state: &Arc<ServerState>, id: &str) -> Vec<String> {
    let Some(path) = state.antigravity_trees.transcript(id) else {
        return Vec::new();
    };
    for _ in 0..4 {
        let from = state.antigravity_trees.offset(id);
        let scan_path = path.clone();
        let Ok((found, offset, restarted)) =
            tokio::task::spawn_blocking(move || scan_file(&scan_path, from)).await
        else {
            return Vec::new();
        };
        match state
            .antigravity_trees
            .apply_cas(id, from, found, offset, restarted)
        {
            Ok(linked) => {
                for child in &linked {
                    if state.agents.forget_session(AgentKind::Antigravity, child) {
                        state.agents.persist();
                        broadcast_agents_state(state);
                    }
                }
                return linked;
            }
            Err(()) => continue,
        }
    }
    Vec::new()
}

/// Reads what the transcripts of `ids` gained since the last look. A conversation found to be a
/// sub-agent stops being a session of its own: its record, which a hook of its own may already
/// have created, is dropped.
async fn refresh(state: &Arc<ServerState>, ids: Vec<String>) {
    for id in ids {
        let _ = refresh_one(state, &id).await;
    }
}

/// What one hook event told the tree, kept until its follow-up.
pub(super) struct Folded {
    /// The conversation is a sub-agent: the registry must ignore the event.
    pub child: bool,
    seen: Seen,
    root: Option<String>,
    generation: u64,
    seq: u64,
    /// A child's final Stop can unblock its root in `record`, before the scan.
    parked_before_final: Option<bool>,
    /// The event may have named a sub-agent (a session start has no transcript yet).
    scan: bool,
}

/// Takes in one event before the registry sees it. Cheap and synchronous: a hook is usually
/// waiting for the daemon's answer. A sub-agent's event keeps its root alive.
pub(super) fn record(
    state: &Arc<ServerState>,
    id: &str,
    event: LifecycleEvent,
    observation: Option<&Observation>,
) -> Option<Folded> {
    let seen = match event {
        LifecycleEvent::TurnEnd => Seen::Final,
        LifecycleEvent::Activity => match observation.and_then(|o| o.deferred_end.clone()) {
            Some(end) => Seen::Waiting(end),
            None => Seen::Running,
        },
        LifecycleEvent::SessionStart | LifecycleEvent::TurnStart => Seen::Running,
        _ => return None,
    };
    let parked_before_final =
        (seen == Seen::Final).then(|| state.antigravity_trees.parked_for_wakeup(id));
    let recorded = state.antigravity_trees.record(id, seen.clone());
    if let (true, Some(root)) = (recorded.child, recorded.root.as_deref()) {
        state
            .agents
            .touch_activity(AgentKind::Antigravity, root, None);
    }
    Some(Folded {
        child: recorded.child,
        seen,
        root: recorded.root,
        generation: recorded.generation,
        seq: recorded.seq,
        parked_before_final,
        scan: event != LifecycleEvent::SessionStart,
    })
}

/// After an event, once its hook has been answered: finds the sub-agents the conversation created
/// by now, and ends the root's turn if everything it waited for is done.
pub(super) async fn follow_up(state: &Arc<ServerState>, id: &str, folded: Folded) {
    let mut root = folded.root;
    let mut generation = folded.generation;
    let mut child = folded.child;
    let was_parked = folded
        .parked_before_final
        .unwrap_or_else(|| state.antigravity_trees.parked_for_wakeup(id));
    if folded.scan {
        // Abort before scanning if a newer event or retirement superseded an unlinked event, so
        // a delayed follow-up cannot discover and link phantom running descendants after close.
        if root.is_none() && !state.antigravity_trees.is_latest_seq(id, folded.seq) {
            return;
        }
        refresh(state, vec![id.to_string()]).await;
        // The event itself may be what made the conversation a root: a `Stop` can be the first
        // thing to show its sub-agents. Replay only if no newer event arrived while scanning.
        if root.is_none() && state.antigravity_trees.in_tree(id) {
            let Some(recorded) = state.antigravity_trees.record_first_link_if_latest(
                id,
                folded.seen.clone(),
                folded.seq,
            ) else {
                return;
            };
            root = recorded.root;
            generation = recorded.generation;
            child = recorded.child;
        }
    }
    let Some(root) = root else {
        if !was_parked {
            super::collab::wake_if_parked(state, id, "followUp");
        }
        return;
    };
    refresh(state, state.antigravity_trees.tree_of(&root)).await;
    if !child {
        state
            .antigravity_trees
            .reconcile_waiting(&root, &folded.seen, generation);
    }
    if let Some(end) = state.antigravity_trees.settle(&root) {
        end_turn(state, &root, end);
    } else {
        // Folded descendants can start or finish without a registry transition.
        super::inbox::refresh_note_modes(state);
        if !was_parked {
            super::collab::wake_if_parked(state, &root, "followUp");
        }
    }
}

/// Answers a `Stop` hook that wants to confirm the end of `id`'s turn.
pub(super) async fn gate(state: &Arc<ServerState>, id: &str, event: LifecycleEvent) -> Gate {
    if event != LifecycleEvent::TurnEnd {
        return Gate::Skip;
    }
    // Scan active Antigravity roots first, then running folded descendants, and only then
    // historical descendants so accumulated finished sub-agents in another tree cannot exhaust
    // the scan budget before an active root or live parent is checked.
    if !state.antigravity_trees.is_child(id) {
        let active_roots: Vec<String> = state
            .agents
            .active_session_ids()
            .into_iter()
            .filter(|sid| sid != id && state.agents.has_active_session(AgentKind::Antigravity, sid))
            .collect();
        let mut seen = HashSet::new();
        let mut queue = std::collections::VecDeque::new();
        let mut running_desc = Vec::new();
        let mut historical_desc = Vec::new();
        for sid in active_roots {
            if seen.insert(sid.clone()) {
                queue.push_back(sid.clone());
            }
            let (running, historical) = state.antigravity_trees.descendants_by_running(&sid);
            running_desc.extend(running);
            historical_desc.extend(historical);
        }
        for sid in running_desc.into_iter().chain(historical_desc) {
            if sid != id && seen.insert(sid.clone()) {
                queue.push_back(sid);
            }
        }
        let mut scanned = 0usize;
        while let Some(candidate) = queue.pop_front() {
            if scanned >= 64 || state.antigravity_trees.is_child(id) {
                break;
            }
            scanned += 1;
            for child in refresh_one(state, &candidate).await {
                if child != id && seen.insert(child.clone()) {
                    // Newly linked children are fresh and should be explored ahead of historical ones.
                    queue.push_front(child);
                }
            }
        }
        if !state.antigravity_trees.is_child(id) {
            let _ = refresh_one(state, id).await;
        }
    }
    if state.antigravity_trees.is_child(id) {
        return Gate::Skip;
    }
    // What the conversation created so far, then what the whole tree sent and read.
    refresh(state, state.antigravity_trees.tree_of(id)).await;
    super::inbox::refresh_note_modes(state);
    state.antigravity_trees.gate(id, true)
}

/// Ends what time alone has decided; called with the registry's own periodic sweeps.
pub(super) fn sweep(state: &Arc<ServerState>) {
    for (root, end) in state.antigravity_trees.sweep() {
        end_turn(state, &root, end);
    }
}

fn end_turn(state: &Arc<ServerState>, root: &str, end: TurnResult) {
    let observation = Observation {
        result: Some(end),
        ..Observation::default()
    };
    super::agent_control::apply_if_active(
        state,
        AgentKind::Antigravity,
        root,
        LifecycleEvent::TurnEnd,
        observation,
        None,
    );
    broadcast_agents_state(state);
    state.watch.notify.notify_one();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::result::TurnOutcome;

    const ROOT: &str = "11111111-1111-4111-8111-111111111111";
    const CHILD: &str = "22222222-2222-4222-8222-222222222222";
    const GRANDCHILD: &str = "33333333-3333-4333-8333-333333333333";
    const PARENT_TRANSCRIPT: &str =
        include_str!("antigravity_tree/fixtures/parent-transcript.jsonl");

    fn end(outcome: TurnOutcome) -> TurnResult {
        TurnResult {
            notify: None,
            id: String::new(),
            outcome,
            source: Some("hook".into()),
            turn_id: None,
            reason: None,
            summary: None,
            at: 0,
        }
    }

    fn found(created: &[&str], sent: &[&str], read: &[&str]) -> Found {
        Found {
            created: created.iter().map(|id| ((*id).to_string(), None)).collect(),
            sent: sent.iter().map(|id| ((*id).to_string(), None)).collect(),
            read: read.iter().map(|id| (*id).to_string()).collect(),
            ..Found::default()
        }
    }

    fn created_ids(found: &Found) -> Vec<&str> {
        found.created.iter().map(|(id, _)| id.as_str()).collect()
    }

    fn sent_ids(found: &Found) -> Vec<&str> {
        found.sent.iter().map(|(id, _)| id.as_str()).collect()
    }

    // ---- reading transcripts ----

    #[test]
    fn the_result_of_invoke_subagent_names_the_conversation_it_created() {
        let mut found = Found::default();
        for line in PARENT_TRANSCRIPT.lines() {
            scan_line(line, &mut found);
        }
        // The recorded run (ids sanitized): one creation, one message the root read.
        assert_eq!(created_ids(&found), [CHILD]);
        assert!(found.created[0].1.is_some());
        assert_eq!(found.read, [CHILD]);
        assert!(found.sent.is_empty());
    }

    #[test]
    fn a_command_that_prints_the_sentence_does_not_create_a_conversation() {
        // The sentence in the middle of a command's output is not the result of the tool.
        let output = format!(
            "Created At: 2026-11-16T02:07:21+08:00\nCompleted At: 2026-11-16T02:07:21+08:00\nCommand output:\n{CREATED}\n{{\"conversationId\": \"{GRANDCHILD}\"}}"
        );
        let step = serde_json::json!({
            "type": "GENERIC", "source": "MODEL", "status": "DONE", "content": output,
        });
        let mut found = Found::default();
        scan_line(&step.to_string(), &mut found);
        assert!(found.created.is_empty());
        // Nor does one that is still running, or an id that is not a conversation id.
        let running = serde_json::json!({
            "type": "GENERIC", "status": "RUNNING",
            "content": format!("{CREATED}\n{{\"conversationId\": \"{GRANDCHILD}\"}}"),
        });
        scan_line(&running.to_string(), &mut found);
        let bogus = serde_json::json!({
            "type": "GENERIC", "status": "DONE",
            "content": format!("{CREATED}\n{{\"conversationId\": \"../../etc\"}}"),
        });
        scan_line(&bogus.to_string(), &mut found);
        assert!(found.created.is_empty());
    }

    #[test]
    fn messages_are_counted_by_who_sent_them_and_who_read_them() {
        let sent = serde_json::json!({
            "type": "PLANNER_RESPONSE", "status": "DONE", "content": "",
            "tool_calls": [
                {"name": "send_message", "args": {"Message": "ok", "Recipient": ROOT}},
                {"name": "view_file", "args": {"AbsolutePath": "/x"}},
            ],
        });
        let two = serde_json::json!({
            "type": "SYSTEM_MESSAGE", "status": "DONE", "source": "SYSTEM",
            "content": format!(
                "The following is a <SYSTEM_MESSAGE> ...\n<SYSTEM_MESSAGE>\n[Message] timestamp=t sender={CHILD} priority=P content=sender={GRANDCHILD} [Message] decoy\n[Message] timestamp=t sender={GRANDCHILD} priority=P content=hi\n</SYSTEM_MESSAGE>"
            ),
        });
        let mut found = Found::default();
        scan_line(&sent.to_string(), &mut found);
        scan_line(&two.to_string(), &mut found);
        assert_eq!(sent_ids(&found), [ROOT]);
        // Each header counts once; whatever a message says in its own text is not a sender.
        assert_eq!(found.read, [CHILD, GRANDCHILD]);
    }

    #[test]
    fn an_unfinished_step_is_counted_once_it_is_done() {
        let unfinished = serde_json::json!({
            "type": "PLANNER_RESPONSE", "status": "GENERATING",
            "tool_calls": [{"name": "send_message", "args": {"Recipient": ROOT}}],
        });
        let mut found = Found::default();
        scan_line(&unfinished.to_string(), &mut found);
        assert!(found.sent.is_empty());
    }

    fn write(path: &Path, text: &str) {
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn a_pass_reads_only_complete_lines_and_resumes_where_it_stopped() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("transcript_full.jsonl");
        let lines: Vec<&str> = PARENT_TRANSCRIPT.lines().collect();
        // Everything but the last line, which the host is still writing.
        let (head, last) = lines.split_at(lines.len() - 1);
        let partial = &last[0][..last[0].len() / 2];
        write(&path, &format!("{}\n{partial}", head.join("\n")));
        let (first, offset, restarted) = scan_file(&path, 0);
        assert!(!restarted);
        assert_eq!(created_ids(&first), [CHILD]);
        assert!(first.read.is_empty(), "the last line was not complete yet");
        assert_eq!(offset as usize, head.join("\n").len() + 1);
        // The line is finished and one more arrives: only the new ones are read.
        write(&path, &format!("{}\n", lines.join("\n")));
        let (second, offset, _) = scan_file(&path, offset);
        assert!(second.created.is_empty());
        assert_eq!(second.read, [CHILD]);
        assert_eq!(offset as usize, PARENT_TRANSCRIPT.len());
        // Nothing new: nothing found and the offset stays.
        let (third, again, _) = scan_file(&path, offset);
        assert_eq!(third, Found::default());
        assert_eq!(again, offset);
    }

    #[test]
    fn a_shorter_file_is_read_again_from_the_start() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("transcript_full.jsonl");
        write(&path, PARENT_TRANSCRIPT);
        let (_, offset, _) = scan_file(&path, 0);
        write(&path, "");
        let (found, restarted_at, restarted) = scan_file(&path, offset);
        assert!(restarted);
        assert_eq!((found, restarted_at), (Found::default(), 0));
        // A missing file is not news.
        let (found, same, restarted) = scan_file(&directory.path().join("missing"), 7);
        assert_eq!((found, same, restarted), (Found::default(), 7, false));
    }

    #[test]
    fn one_enormous_line_does_not_block_the_steps_after_it() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("transcript_full.jsonl");
        let mut text = "x".repeat(MAX_SCAN_BYTES as usize);
        text.push('\n');
        text.push_str(PARENT_TRANSCRIPT);
        write(&path, &text);
        // The first pass fills its allowance with the line and skips it...
        let (first, offset, _) = scan_file(&path, 0);
        assert_eq!(first, Found::default());
        // ...and the next one reads what follows.
        let (second, _, _) = scan_file(&path, offset);
        assert_eq!(created_ids(&second), [CHILD]);
    }

    // ---- the trees ----

    #[test]
    fn a_conversation_has_one_parent_and_never_a_descendant_for_a_parent() {
        let trees = Trees::default();
        assert!(trees.link(ROOT, CHILD));
        assert!(!trees.link(ROOT, CHILD), "a known link is not new");
        assert!(!trees.link(GRANDCHILD, CHILD), "the first parent stays");
        assert!(trees.link(CHILD, GRANDCHILD));
        assert!(!trees.link(GRANDCHILD, ROOT), "no cycle");
        assert!(!trees.link(ROOT, ROOT));
        assert!(trees.is_child(CHILD) && trees.is_child(GRANDCHILD) && !trees.is_child(ROOT));
        let mut tree = trees.tree_of(ROOT);
        tree.sort();
        assert_eq!(tree, [ROOT, CHILD, GRANDCHILD]);
        assert_eq!(trees.tree_of(CHILD), [CHILD, GRANDCHILD]);
    }

    #[test]
    fn what_a_pass_found_links_and_counts() {
        let trees = Trees::default();
        let linked = trees.apply(ROOT, found(&[CHILD], &[], &[CHILD]), 100, false);
        assert_eq!(linked, [CHILD]);
        assert_eq!(trees.offset(ROOT), 100);
        // The same creation seen again is not new.
        assert!(trees
            .apply(ROOT, found(&[CHILD], &[], &[]), 200, false)
            .is_empty());
    }

    #[test]
    fn events_outside_every_tree_are_left_alone() {
        let trees = Trees::default();
        let first = trees.record(ROOT, Seen::Running);
        assert!(!first.child && first.root.is_none() && first.generation == 0 && first.seq > 0);
        let second = trees.record(ROOT, Seen::Final);
        assert!(!second.child && second.root.is_none() && second.seq > first.seq);
        assert!(trees.settle(ROOT).is_none());
    }

    #[test]
    fn a_child_that_finished_before_linking_links_as_idle_and_allows_settlement() {
        let trees = Trees::default();
        let recorded = trees.record(CHILD, Seen::Final);
        assert!(!recorded.child && recorded.root.is_none());
        assert!(trees.link_at(ROOT, CHILD, Some(SystemTime::now())));
        assert!(!trees.has_running_descendants(ROOT));
        assert!(is_skip(&trees.gate(ROOT, false)));
        assert!(is_card(&trees.gate(ROOT, true)));
        trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));
        assert!(trees.settle(ROOT).is_some());
        assert!(!trees.is_paused(ROOT));
    }

    #[test]
    fn a_child_that_resumed_before_linking_stays_running_without_holding_the_gate() {
        let trees = Trees::default();
        trees.record(CHILD, Seen::Final);
        trees.record(CHILD, Seen::Running);
        assert!(trees.link_at(ROOT, CHILD, Some(SystemTime::now())));
        assert!(trees.has_running_descendants(ROOT));
        assert!(is_skip(&trees.gate(ROOT, false)));
        trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));
        assert!(trees.settle(ROOT).is_none());
        assert!(trees.parked_for_wakeup(ROOT));
    }

    #[test]
    fn nested_fast_child_that_owned_subtree_links_as_idle_under_grandparent() {
        const GRANDCHILD: &str = "grandchild";
        let trees = Trees::default();
        assert!(trees.link_at(CHILD, GRANDCHILD, Some(SystemTime::now())));
        trees.record(GRANDCHILD, Seen::Final);
        trees.record(CHILD, Seen::Final);
        assert!(trees.link_at(ROOT, CHILD, Some(SystemTime::now())));
        assert!(!trees.has_running_descendants(ROOT));
        assert!(is_skip(&trees.gate(ROOT, false)));
        assert!(is_card(&trees.gate(ROOT, true)));
    }

    /// A root that stopped with work left, and its sub-agent.
    fn waiting_tree() -> Trees {
        let trees = Trees::default();
        trees.link(ROOT, CHILD);
        trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));
        trees
    }

    #[test]
    fn the_root_ends_when_its_last_sub_agent_reports_its_final_stop() {
        let trees = waiting_tree();
        // The sub-agent has not said a word yet, and the root still waits.
        assert!(trees.settle(ROOT).is_none());
        let recorded = trees.record(CHILD, Seen::Running);
        assert!(recorded.child);
        assert_eq!(recorded.root.as_deref(), Some(ROOT));
        assert_eq!(recorded.generation, 0);
        assert!(trees.settle(ROOT).is_none());
        trees.record(CHILD, Seen::Waiting(end(TurnOutcome::Completed)));
        assert!(
            trees.settle(ROOT).is_none(),
            "a Stop that left work running is not final for a sub-agent either"
        );
        trees.record(CHILD, Seen::Final);
        let result = trees.settle(ROOT).expect("the whole tree is idle");
        assert_eq!(result.outcome, TurnOutcome::Completed);
        // The end is delivered once.
        assert!(trees.settle(ROOT).is_none());
    }

    #[test]
    fn the_end_keeps_the_outcome_of_the_stop_that_left_work_running() {
        let trees = Trees::default();
        trees.link(ROOT, CHILD);
        trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Incomplete)));
        trees.record(CHILD, Seen::Final);
        assert_eq!(
            trees.settle(ROOT).map(|result| result.outcome),
            Some(TurnOutcome::Incomplete)
        );
    }

    #[test]
    fn a_root_that_works_again_has_nothing_left_to_wait_for() {
        let trees = waiting_tree();
        trees.record(ROOT, Seen::Running);
        trees.record(CHILD, Seen::Final);
        assert!(trees.settle(ROOT).is_none());
        // Its next Stop that leaves nothing running ends it for real, through its own hook.
        trees.record(ROOT, Seen::Final);
        assert!(trees.settle(ROOT).is_none());
    }

    #[test]
    fn every_level_of_the_tree_has_to_be_idle() {
        let trees = Trees::default();
        trees.link(ROOT, CHILD);
        trees.link(CHILD, GRANDCHILD);
        trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));
        trees.record(CHILD, Seen::Final);
        assert!(
            trees.settle(ROOT).is_none(),
            "the grandchild is still running"
        );
        let recorded = trees.record(GRANDCHILD, Seen::Final);
        assert_eq!(recorded.root.as_deref(), Some(ROOT));
        assert!(trees.settle(ROOT).is_some());
    }

    #[test]
    fn a_message_nobody_read_yet_keeps_the_turn_open() {
        let trees = waiting_tree();
        trees.record(CHILD, Seen::Final);
        // The sub-agent's last act was a message to the root, which is still blocked in its hook.
        trees.apply(CHILD, found(&[], &[ROOT], &[]), 10, false);
        assert!(trees.settle(ROOT).is_none(), "the root wakes for it");
        // The root reads it.
        trees.apply(ROOT, found(&[], &[], &[CHILD]), 10, false);
        assert!(trees.settle(ROOT).is_some());
    }

    #[test]
    fn a_message_nobody_reads_for_long_stops_counting() {
        let trees = waiting_tree();
        trees.record(CHILD, Seen::Final);
        trees.apply(CHILD, found(&[], &[ROOT], &[]), 10, false);
        assert!(trees.settle(ROOT).is_none());
        // The host dropped it, or the log never showed it being read: it must not hold the turn
        // for ever.
        for sent in trees.lock().sent.values_mut() {
            sent.at = None;
        }
        assert!(trees.settle(ROOT).is_some());
    }

    #[test]
    fn a_sub_agent_that_went_silent_stops_counting_as_running() {
        let trees = waiting_tree();
        trees.record(CHILD, Seen::Running);
        assert!(trees.settle(ROOT).is_none());
        trees.lock().nodes.get_mut(CHILD).unwrap().seen =
            Instant::now() - STALE - Duration::from_secs(1);
        let ended = trees.sweep();
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0].0, ROOT);
    }

    #[test]
    fn a_tree_nobody_heard_of_for_a_day_is_forgotten_with_its_counts() {
        let trees = waiting_tree();
        trees.apply(CHILD, found(&[], &[ROOT], &[]), 10, false);
        {
            let mut inner = trees.lock();
            for node in inner.nodes.values_mut() {
                node.seen = Instant::now() - FORGET_AFTER - Duration::from_secs(1);
            }
        }
        trees.sweep();
        let inner = trees.lock();
        assert!(inner.nodes.is_empty() && inner.parent.is_empty());
        assert!(inner.offsets.is_empty() && inner.sent.is_empty() && inner.read.is_empty());
    }

    #[test]
    fn a_replaced_log_counts_its_messages_again_from_the_start() {
        let trees = waiting_tree();
        trees.apply(CHILD, found(&[], &[ROOT, ROOT], &[]), 10, false);
        trees.apply(ROOT, found(&[], &[], &[CHILD, CHILD]), 10, false);
        // The sender's file is replaced: its two messages are counted once more, so the root's two
        // readings no longer cover them... unless the replacement has them only once.
        trees.apply(CHILD, found(&[], &[ROOT], &[]), 5, true);
        assert_eq!(
            trees
                .lock()
                .sent
                .get(&(CHILD.into(), ROOT.into()))
                .map(|s| s.count),
            Some(1)
        );
    }

    // ---- the gate ----

    fn is_card(gate: &Gate) -> bool {
        matches!(gate, Gate::Card)
    }

    fn is_skip(gate: &Gate) -> bool {
        matches!(gate, Gate::Skip)
    }

    #[test]
    fn a_conversation_without_sub_agents_asks_only_when_it_is_really_done() {
        let trees = Trees::default();
        assert!(is_card(&trees.gate(ROOT, true)));
        // A Stop that left a background task running is not an end to confirm.
        assert!(is_skip(&trees.gate(ROOT, false)));
    }

    #[test]
    fn a_sub_agent_never_raises_a_card() {
        let trees = waiting_tree();
        assert!(is_skip(&trees.gate(CHILD, true)));
        assert!(is_skip(&trees.gate(CHILD, false)));
    }

    #[test]
    fn a_root_with_a_running_sub_agent_skips_the_gate_and_settles_on_child_end() {
        let trees = waiting_tree();
        trees.record(CHILD, Seen::Running);
        assert!(is_skip(&trees.gate(ROOT, false)));
        assert!(trees.is_paused(ROOT));
        assert!(trees.parked_for_wakeup(ROOT));
        assert!(!trees.parked_on_tasks(ROOT));
        assert!(trees.settle(ROOT).is_none());
        trees.record(CHILD, Seen::Final);
        assert_eq!(
            trees.settle(ROOT).map(|result| result.outcome),
            Some(TurnOutcome::Completed)
        );
        assert!(!trees.is_paused(ROOT));
        assert!(!trees.parked_for_wakeup(ROOT));
        assert!(trees.settle(ROOT).is_none());
    }

    #[test]
    fn a_stop_that_ends_everything_still_waits_for_an_unread_message() {
        let trees = waiting_tree();
        trees.record(CHILD, Seen::Final);
        trees.apply(CHILD, found(&[], &[ROOT], &[]), 10, false);
        assert!(is_skip(&trees.gate(ROOT, true)));
        trees.apply(ROOT, found(&[], &[], &[CHILD]), 10, false);
        assert!(is_card(&trees.gate(ROOT, true)));
    }

    #[test]
    fn a_nonfinal_stop_with_idle_tree_skips_and_only_final_stop_asks() {
        let trees = waiting_tree();
        trees.record(CHILD, Seen::Final);
        assert!(is_skip(&trees.gate(ROOT, false)));
        assert!(is_card(&trees.gate(ROOT, true)));
    }

    fn task_step(description: &str, age_minutes: i64, header_only: bool) -> Value {
        let at = (chrono::Utc::now() - chrono::Duration::minutes(age_minutes)).to_rfc3339();
        let mut step = serde_json::json!({
            "type":"GENERIC","status":"RUNNING",
            "content":format!("Created At: {at}\n{BG_TASK_STARTED}{ROOT}/task-1\nTask Description: {description}")
        });
        if !header_only {
            step["created_at"] = Value::String(at);
        }
        step
    }

    #[test]
    fn issue45_review_timer_parses_spaced_units_but_not_spaces_inside_units() {
        let created = SystemTime::UNIX_EPOCH;
        for (duration, seconds) in [
            ("3h 45m", 13_500),
            ("9h 57m 45s", 35_865),
            ("56m 15s", 3_375),
            ("3h45m", 13_500),
            ("1d", 86_400),
        ] {
            let step = task_step(&format!("Timer: {duration}, Prompt: Check CI"), 0, false);
            assert_eq!(
                timer_deadline(&step, Some(created)),
                Some(created + Duration::from_secs(seconds)),
                "{duration}"
            );
        }
        for duration in ["4 h", "4h bogus", "4h 5 m", "0s", "45m 3h"] {
            let step = task_step(&format!("Timer: {duration}"), 0, false);
            assert_eq!(timer_deadline(&step, Some(created)), None, "{duration}");
        }
        let step = serde_json::json!({"content":format!(
            "Created At:   1970-01-01T00:00:00Z  \n{BG_TASK_STARTED}{ROOT}/task-1\nTask Description: Timer: 3h 45m"
        )});
        assert_eq!(
            timer_deadline(&step, None),
            Some(created + Duration::from_secs(13_500))
        );
    }

    #[test]
    fn issue45_review_oversized_timers_use_the_ordinary_orphan_grace() {
        for duration in ["999999999h", "87600h", "1d 1s"] {
            let step = task_step(&format!("Timer: {duration}"), 0, false);
            let trees = Trees::default();
            let mut found = Found::default();
            scan_line(&step.to_string(), &mut found);
            trees.apply(ROOT, found, 1, false);
            trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));
            assert!(trees.parked_on_tasks(ROOT));
            trees.age_for_test(TASK_STALE);
            trees.sweep();
            assert!(!trees.parked_on_tasks(ROOT), "{duration}");
        }
    }

    #[test]
    fn issue45_review_future_task_times_are_bounded_on_scan_and_restore() {
        for restore in [true, false] {
            let trees = Trees::default();
            trees.park_for_test(ROOT);
            let task = format!("{ROOT}/task-1");
            if restore {
                let mut checkpoint = trees.checkpoint();
                checkpoint
                    .tasks
                    .get_mut(ROOT)
                    .unwrap()
                    .insert(task.clone(), u64::MAX);
                trees.restore(checkpoint);
            } else {
                let mut found = Found::default();
                found
                    .tasks_started
                    .push((task.clone(), Some(SystemTime::now() + 2 * FORGET_AFTER)));
                trees.apply(ROOT, found, 1, false);
            }
            let saved = trees.checkpoint().tasks[ROOT][&task];
            assert!(
                saved.saturating_sub(now_ms()) <= 86_400_000,
                "restore={restore}, saved={saved}"
            );
            trees.age_for_test(FORGET_AFTER + TASK_STALE + Duration::from_secs(1));
            trees.sweep();
            assert!(!trees.parked_on_tasks(ROOT));
            assert!(trees.checkpoint().tasks.is_empty());
        }
    }

    #[test]
    fn issue45_timer_uses_creation_time_across_late_scan_and_handoff() {
        for (description, header_only) in [
            ("Timer: 4h", false),
            ("Timer: 240m, Prompt: Check CI", true),
            ("Timer: 3h 45m, Prompt: Check CI", false),
        ] {
            let trees = Trees::default();
            let mut found = Found::default();
            scan_line(
                &task_step(description, 150, header_only).to_string(),
                &mut found,
            );
            trees.apply(ROOT, found, 1, false);
            trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));
            assert!(trees.parked_on_tasks(ROOT), "late scan: {description}");
            let restored = Trees::default();
            restored.restore(trees.checkpoint());
            restored.age_for_test(Duration::from_secs(85 * 60));
            restored.sweep();
            assert!(restored.parked_for_wakeup(ROOT), "3h55m: {description}");
            restored.age_for_test(TASK_STALE + Duration::from_secs(6 * 60));
            restored.sweep();
            assert!(
                !restored.parked_on_tasks(ROOT),
                "deadline plus grace: {description}"
            );
        }
    }

    #[test]
    fn issue45_ordinary_tasks_and_unknown_timers_still_expire_in_two_hours() {
        for description in [
            "build",
            "Timer: later",
            "build Timer: 4h",
            "Timer: 4h bogus",
        ] {
            let trees = Trees::default();
            let mut found = Found::default();
            scan_line(&task_step(description, 0, false).to_string(), &mut found);
            trees.apply(ROOT, found, 1, false);
            trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));
            assert!(trees.parked_on_tasks(ROOT));
            trees.age_for_test(TASK_STALE);
            trees.sweep();
            assert!(!trees.parked_for_wakeup(ROOT), "{description}");
            assert!(trees.parked_session_ids().is_empty());
        }
    }

    #[test]
    fn issue45_timer_fire_or_final_stop_cancels_the_extended_wait() {
        for final_stop in [false, true] {
            let trees = Trees::default();
            let mut found = Found::default();
            scan_line(&task_step("Timer: 4h", 0, true).to_string(), &mut found);
            trees.apply(ROOT, found, 1, false);
            trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));
            trees.age_for_test(Duration::from_secs(3 * 3600));
            trees.sweep();
            assert!(trees.parked_on_tasks(ROOT));
            if final_stop {
                trees.record(ROOT, Seen::Final);
            } else {
                let mut fired = Found::default();
                parse_system_messages(
                    &format!(
                        "[Message] timestamp=t sender={ROOT}/task-1 priority=P content=Check CI"
                    ),
                    &mut fired,
                );
                trees.apply(ROOT, fired, 2, false);
            }
            assert!(!trees.parked_on_tasks(ROOT));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn issue45_pidless_timer_keeps_supervision_until_the_orphan_deadline() {
        use crate::agents::registry::WORKING_BACKSTOP_SECS;
        use crate::onboarding::testutil;
        use AgentKind::{Antigravity, Codex};
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "issue45_pidless_timer_keeps_supervision_until_the_orphan_deadline",
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        state.config.lock().unwrap().agent_collaboration.enabled = Some(true);
        let trees = &state.antigravity_trees;
        trees.look_in(dir.path());
        let step = task_step("Timer: 4h, Prompt: Check CI", 0, true);
        write(&task_transcript(dir.path()), &format!("{step}\n"));
        state.agents.upsert_working(Antigravity, ROOT, None, None);
        state
            .agents
            .upsert_working(Codex, CHILD, Some(std::process::id()), None);
        state
            .agents
            .set_supervisor(Codex, CHILD, Antigravity, ROOT)
            .unwrap();
        trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));
        refresh(&state, vec![ROOT.into()]).await;
        assert!(trees.parked_on_tasks(ROOT));
        let mut elapsed = 0;
        for minute in [60, 121, 151, 181, 235, 240, 359, 361, 422] {
            let delta = (minute - elapsed) * 60;
            elapsed = minute;
            trees.age_for_test(Duration::from_secs(delta));
            state.agents.age_for_test(delta);
            trees.sweep();
            assert!(super::super::refresh_in_flight_keepalive(&state).is_empty());
            let mut ended = Vec::new();
            state.agents.ttl_sweep(&mut ended);
            state.agents.working_backstop_sweep(WORKING_BACKSTOP_SECS);
            for (kind, id, reason) in ended {
                super::super::collab::session_ended(&state, kind, &id, reason);
            }
            if minute <= 359 {
                assert!(
                    state.agents.session_working(Antigravity, ROOT),
                    "demoted or expired at {minute}m"
                );
                assert!(trees.is_paused(ROOT) && trees.parked_for_wakeup(ROOT));
                assert_eq!(
                    state.agents.supervisor_of(Codex, CHILD),
                    Some((Antigravity, ROOT.into()))
                );
            } else {
                assert!(!trees.parked_on_tasks(ROOT));
            }
        }
        assert!(!state.agents.has_active_session(Antigravity, ROOT));
        assert!(state.agents.has_active_session(Codex, CHILD));
        assert_eq!(state.agents.supervisor_of(Codex, CHILD), None);
    }

    #[test]
    fn background_task_start_progress_and_end_are_parsed_from_transcript() {
        let task_cmd = format!("{ROOT}/task-101");
        let task_cancel = format!("{ROOT}/task-102");
        let task_timer = format!("{ROOT}/task-103");
        let started_cmd = serde_json::json!({
            "type": "GENERIC",
            "status": "RUNNING",
            "created_at": "2026-12-06T13:54:16Z",
            "content": format!("Created At: 2026-12-06T21:54:16+08:00\n{BG_TASK_STARTED}{task_cmd}\nTask Description: cargo test"),
        });
        let started_cancel = serde_json::json!({
            "type": "GENERIC",
            "status": "RUNNING",
            "content": format!("Created At: 2026-12-06T21:55:00+08:00\n{BG_TASK_STARTED}{task_cancel}\nTask Description: grep"),
        });
        let started_timer = serde_json::json!({
            "type": "GENERIC",
            "status": "RUNNING",
            "content": format!("Created At: 2026-12-06T21:56:00+08:00\n{BG_TASK_STARTED}{task_timer}\nTask Description: Timer: 6m"),
        });
        // A regular command whose stdout quotes the background task phrase must not register a task.
        let decoy = serde_json::json!({
            "type": "GENERIC",
            "status": "DONE",
            "content": format!("Created At: 2026-12-06T21:56:01+08:00\nCompleted At: 2026-12-06T21:56:02+08:00\nCommand exited with code 0.\n\nCommand output:\n{BG_TASK_STARTED}{ROOT}/task-999"),
        });
        let progress = serde_json::json!({
            "type": "SYSTEM_MESSAGE",
            "status": "DONE",
            "content": format!("<SYSTEM_MESSAGE>\n[Message] timestamp=t sender={task_cmd} priority=P content={BG_TASK_STILL_RUNNING}300s: cargo test\n</SYSTEM_MESSAGE>"),
        });
        let finished = serde_json::json!({
            "type": "SYSTEM_MESSAGE",
            "status": "DONE",
            "content": format!("<SYSTEM_MESSAGE>\n[Message] timestamp=t sender={task_cmd} priority=P content=Task id \"{task_cmd}\" finished with result:\n</SYSTEM_MESSAGE>"),
        });
        let canceled = serde_json::json!({
            "type": "SYSTEM_MESSAGE",
            "status": "DONE",
            "content": format!("<SYSTEM_MESSAGE>\n[Message] timestamp=t sender={task_cancel} priority=P content=Task id \"{task_cancel}\" was canceled with result:\n</SYSTEM_MESSAGE>"),
        });
        let timer_fired = serde_json::json!({
            "type": "SYSTEM_MESSAGE",
            "status": "DONE",
            "content": format!("<SYSTEM_MESSAGE>\n[Message] timestamp=t sender={task_timer} priority=P content=Check progress of CI run\n</SYSTEM_MESSAGE>"),
        });

        let mut found = Found::default();
        for step in [
            started_cmd,
            started_cancel,
            started_timer,
            decoy,
            progress,
            finished,
            canceled,
            timer_fired,
        ] {
            scan_line(&step.to_string(), &mut found);
        }
        let started: Vec<&str> = found
            .tasks_started
            .iter()
            .map(|(id, _)| id.as_str())
            .collect();
        assert_eq!(
            started,
            [task_cmd.as_str(), task_cancel.as_str(), task_timer.as_str()]
        );
        assert_eq!(found.tasks_active, [task_cmd.as_str()]);
        assert_eq!(
            found.tasks_ended,
            [task_cmd.as_str(), task_cancel.as_str(), task_timer.as_str()]
        );
    }

    #[test]
    fn a_root_with_finished_subagents_does_not_settle_when_waiting_for_a_background_task() {
        let trees = Trees::default();
        trees.link(ROOT, CHILD);
        trees.record(CHILD, Seen::Final);
        // A later turn starts after the sub-agent already finished.
        trees.record(ROOT, Seen::Running);
        // Even without a tracked background task, a `Stop(fullyIdle == false)` with no running
        // sub-agent must neither settle the turn nor trigger Stop confirmation.
        trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));
        assert!(trees.settle(ROOT).is_none());
        assert!(is_skip(&trees.gate(ROOT, false)));
    }

    #[test]
    fn a_running_background_task_prevents_settling_even_when_a_subagent_finishes() {
        let trees = Trees::default();
        trees.link(ROOT, CHILD);
        trees.record(CHILD, Seen::Running);
        let task_id = format!("{ROOT}/task-1011");
        let mut started = Found::default();
        started.tasks_started.push((task_id.clone(), None));
        trees.apply(ROOT, started, 10, false);

        // With a background task running, the gate skips instead of holding or confirming.
        assert!(is_skip(&trees.gate(ROOT, false)));
        trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));
        trees.record(CHILD, Seen::Final);
        assert!(
            trees.settle(ROOT).is_none(),
            "background task is still running"
        );

        // A final Stop clears any tracked tasks for the conversation.
        trees.record(ROOT, Seen::Final);
        assert!(!trees.lock().running_tasks(ROOT));
    }

    fn task_transcript(home: &Path) -> std::path::PathBuf {
        let path = home.join(format!(
            ".gemini/antigravity-cli/brain/{ROOT}/.system_generated/logs/transcript_full.jsonl"
        ));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let step = serde_json::json!({
            "type": "GENERIC", "status": "RUNNING",
            "content": format!("Tool is running as a background task with task id: {ROOT}/task-1\nTask Description: build")
        });
        std::fs::write(&path, format!("{step}\n")).unwrap();
        path
    }

    fn supervisor_with_queued_inbox(home: &Path) -> Arc<ServerState> {
        use super::super::collab::observe_lifecycle;
        use crate::agents::collab::supervision::INBOX_TAG;
        use AgentKind::{Antigravity, Pi};

        let state = super::super::test_state(home);
        state.config.lock().unwrap().agent_collaboration.enabled = Some(true);
        state.antigravity_trees.look_in(home);
        task_transcript(home);
        state.agents.upsert_working(Antigravity, ROOT, None, None);
        state.agents.upsert_working(Pi, CHILD, None, None);
        state
            .agents
            .set_supervisor(Pi, CHILD, Antigravity, ROOT)
            .unwrap();
        assert!(observe_lifecycle(
            &state,
            Pi,
            CHILD,
            LifecycleEvent::TurnEnd,
            false
        ));
        assert!(state.interject.has_tagged_notice(ROOT, INBOX_TAG));
        state
    }

    fn nonfinal_stop(state: &Arc<ServerState>) -> Folded {
        use crate::agents::antigravity_hook::{wire, Ask, HookEvent};

        let stop = serde_json::json!({"conversationId": ROOT, "fullyIdle": false, "terminationReason": "NO_TOOL_CALL"});
        let crate::ipc::ClientMsg::AgentEvent {
            event, observation, ..
        } = wire(HookEvent::Stop, &stop, Ask::Nothing)
        else {
            unreachable!()
        };
        let event = LifecycleEvent::parse(&event).unwrap();
        assert_eq!(event, LifecycleEvent::Activity);
        let folded = record(state, ROOT, event, observation.as_deref()).unwrap();
        assert!(matches!(folded.seen, Seen::Waiting(_)));
        super::super::collab::observe_lifecycle(state, AgentKind::Antigravity, ROOT, event, false);
        folded
    }

    #[tokio::test]
    async fn standalone_stop_wakes_a_queued_inbox_when_follow_up_discovers_the_task() {
        use crate::agents::collab::supervision::INBOX_TAG;
        let dir = tempfile::tempdir().unwrap();
        let state = supervisor_with_queued_inbox(dir.path());
        let folded = nonfinal_stop(&state);
        assert!(folded.root.is_none());
        let routing = &state.collab_supervision.routing;
        assert!(routing.lock().unwrap().in_flight.is_empty());
        follow_up(&state, ROOT, folded).await;
        assert!(!state.antigravity_trees.in_tree(ROOT));
        let sup = (AgentKind::Antigravity, ROOT.to_owned());
        assert!(routing.lock().unwrap().in_flight.contains(&sup));
        // The test daemon has no transport. A rejected attempt restores the tagged pointer.
        state.collab_notify.notified().await;
        assert_eq!(routing.lock().unwrap().retries[&sup].attempts, 1);
        assert!(state.interject.has_tagged_notice(ROOT, INBOX_TAG));
    }

    #[tokio::test]
    async fn follow_up_respects_activity_backoff_until_unread_message_unblocks_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let state = supervisor_with_queued_inbox(dir.path());
        refresh(&state, vec![ROOT.into()]).await;
        let folded = nonfinal_stop(&state);
        let routing = &state.collab_supervision.routing;
        let sup = (AgentKind::Antigravity, ROOT.to_owned());
        assert!(routing.lock().unwrap().in_flight.contains(&sup));
        state.collab_notify.notified().await;
        let next_at = routing.lock().unwrap().retries[&sup].next_at;
        assert!(next_at > Instant::now());
        follow_up(&state, ROOT, folded).await;
        assert!(routing.lock().unwrap().in_flight.is_empty());
        assert_eq!(routing.lock().unwrap().retries[&sup].next_at, next_at);

        // Linking a running sub-agent keeps the paused root wakeable while parked_on_tasks stays false.
        state.antigravity_trees.link(ROOT, GRANDCHILD);
        assert!(!state.antigravity_trees.parked_on_tasks(ROOT));
        assert!(state.antigravity_trees.parked_for_wakeup(ROOT));
        let child = record(&state, GRANDCHILD, LifecycleEvent::TurnEnd, None).unwrap();
        follow_up(&state, GRANDCHILD, child).await;
        assert!(routing.lock().unwrap().in_flight.is_empty());
        assert_eq!(routing.lock().unwrap().retries[&sup].next_at, next_at);

        // An unread tree message blocks wakeup; clearing it via transcript scan wakes immediately.
        state
            .antigravity_trees
            .apply(GRANDCHILD, found(&[], &[ROOT], &[]), 10, false);
        assert!(!state.antigravity_trees.parked_for_wakeup(ROOT));
        assert_eq!(
            state.antigravity_trees.wake_parking_blocker(ROOT),
            Some("pausedUnreadTreeMessage")
        );
        let child_msg = record(&state, GRANDCHILD, LifecycleEvent::TurnEnd, None).unwrap();
        state
            .antigravity_trees
            .apply(ROOT, found(&[], &[], &[GRANDCHILD]), 10, false);
        follow_up(&state, GRANDCHILD, child_msg).await;
        assert!(routing.lock().unwrap().in_flight.contains(&sup));
        state.collab_notify.notified().await;
        assert_eq!(routing.lock().unwrap().retries[&sup].attempts, 2);
    }

    #[tokio::test]
    async fn checkpoint_resumes_after_finished_children_and_reads_new_task_completions() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        let trees = &state.antigravity_trees;
        trees.look_in(dir.path());
        let path = task_transcript(dir.path());
        let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        let created = serde_json::json!({
            "type": "GENERIC", "status": "DONE",
            "content": format!("{CREATED}\n{}", serde_json::json!({"conversationId": CHILD}))
        });
        writeln!(file, "{created}").unwrap();
        refresh(&state, vec![ROOT.into()]).await;
        assert!(trees.has_running_descendants(ROOT));
        trees.record(CHILD, Seen::Final);
        trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));
        assert!(trees.parked_on_tasks(ROOT));
        let offset = trees.offset(ROOT);
        assert!(offset > 0);
        let checkpoint = trees.checkpoint();
        let completion = serde_json::json!({
            "type": "SYSTEM_MESSAGE", "status": "DONE",
            "content": format!("<SYSTEM_MESSAGE>\n[Message] timestamp=t sender={ROOT}/task-1 priority=P content=Task id \"{ROOT}/task-1\" finished with result:\n</SYSTEM_MESSAGE>")
        });
        writeln!(file, "{completion}").unwrap();

        let next = super::super::test_state(dir.path());
        let restored = &next.antigravity_trees;
        restored.look_in(dir.path());
        restored.restore(checkpoint);
        assert_eq!(restored.offset(ROOT), offset);
        assert!(restored.parked_on_tasks(ROOT));
        refresh(&next, vec![ROOT.into()]).await;
        assert!(restored.offset(ROOT) > offset);
        assert!(restored.is_child(CHILD));
        assert!(!restored.has_running_descendants(ROOT));
        assert!(!restored.lock().running_tasks(ROOT));
        assert!(!restored.parked_on_tasks(ROOT));
    }

    #[test]
    fn checkpoint_preserves_early_finals_and_accepts_older_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let child_log = dir.path().join(format!(
            ".gemini/antigravity-cli/brain/{CHILD}/.system_generated/logs/transcript_full.jsonl"
        ));
        std::fs::create_dir_all(child_log.parent().unwrap()).unwrap();
        let sent_step = serde_json::json!({
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "content": "",
            "tool_calls": [{"name": "send_message", "args": {"Recipient": ROOT, "Message": "hi"}}],
        });
        std::fs::write(&child_log, format!("{sent_step}\n")).unwrap();

        let original = Trees::default();
        original.look_in(dir.path());
        let (found_child, offset, restarted) = scan_file(&child_log, 0);
        assert!(offset > 0 && !restarted);
        original.apply(CHILD, found_child, offset, restarted);
        original.record(CHILD, Seen::Final);
        let mut snapshot = serde_json::to_value(original.checkpoint()).unwrap();
        let restored = Trees::default();
        restored.restore(serde_json::from_value(snapshot.clone()).unwrap());
        assert_eq!(restored.offset(CHILD), offset);
        assert!(restored.link(ROOT, CHILD));
        assert!(!restored.has_running_descendants(ROOT));
        // Rescanning from the preserved offset must not double-count the child's send_message.
        let (rescan, offset2, restarted2) = scan_file(&child_log, restored.offset(CHILD));
        assert_eq!(offset2, offset);
        restored.apply(CHILD, rescan, offset2, restarted2);
        restored.apply(ROOT, found(&[], &[], &[CHILD]), 10, false);
        assert!(
            !restored.lock().unread(ROOT),
            "one read must cover the single pre-handoff send_message"
        );

        snapshot.as_object_mut().unwrap().remove("early_finals");
        snapshot.as_object_mut().unwrap().remove("tails");
        let legacy = Trees::default();
        legacy.restore(serde_json::from_value(snapshot).unwrap());
        assert!(legacy.link(ROOT, CHILD));
        assert!(legacy.has_running_descendants(ROOT));
    }

    #[test]
    fn checkpoint_keeps_deferred_end_until_the_last_child_finishes() {
        let original = waiting_tree();
        let restored = Trees::default();
        restored.restore(original.checkpoint());
        assert!(restored.settle(ROOT).is_none());
        assert_eq!(
            restored.record(CHILD, Seen::Final).root.as_deref(),
            Some(ROOT)
        );
        assert_eq!(restored.settle(ROOT), Some(end(TurnOutcome::Completed)));
        assert_eq!(restored.settle(ROOT), None);
    }

    #[test]
    fn restored_message_counts_block_parking_until_the_last_message_is_read() {
        let trees = Trees::default();
        trees.park_for_test(ROOT);
        trees.link(ROOT, CHILD);
        trees.record(CHILD, Seen::Final);
        trees.apply(CHILD, found(&[], &[ROOT, ROOT], &[]), 100, false);
        trees.apply(ROOT, found(&[], &[], &[CHILD]), 50, false);
        let restored = Trees::default();
        restored.restore(trees.checkpoint());
        assert_eq!(
            restored.parking_blocker(ROOT),
            Some("pausedUnreadTreeMessage")
        );
        restored.apply(ROOT, found(&[], &[], &[CHILD]), 90, false);
        assert!(restored.parked_on_tasks(ROOT));
    }

    #[test]
    fn checkpoint_omits_expired_standalone_offsets_without_rewinding_live_scans() {
        let trees = Trees::default();
        trees.apply(ROOT, Found::default(), 10, false);
        trees.apply("expired", Found::default(), 20, false);
        trees.apply("active", Found::default(), 30, false);
        trees.record("expired", Seen::Waiting(end(TurnOutcome::Completed)));
        *trees.lock().paused.get_mut("expired").unwrap() -= TASK_STALE;
        trees.record("active", Seen::Waiting(end(TurnOutcome::Completed)));
        trees.sweep();

        let checkpoint = trees.checkpoint();
        assert_eq!(checkpoint.offsets, HashMap::from([("active".into(), 30)]));
        assert_eq!(trees.offset(ROOT), 10);
        assert_eq!(trees.offset("expired"), 20);
    }

    #[test]
    fn checkpoint_expires_old_entries_and_preserves_a_fresh_multilevel_tree() {
        let trees = Trees::default();
        trees.park_for_test(ROOT);
        trees.park_for_test("other");
        trees.link("other", "middle");
        trees.link("middle", CHILD);
        trees.record("middle", Seen::Final);
        trees.link("other", GRANDCHILD);
        trees.park_for_test("expired");
        {
            let mut inner = trees.lock();
            inner.nodes.get_mut(GRANDCHILD).unwrap().seen -= STALE;
            *inner.paused.get_mut("expired").unwrap() -= TASK_STALE;
            *inner
                .tasks
                .get_mut("expired")
                .unwrap()
                .get_mut("expired/task-1")
                .unwrap() -= TASK_STALE;
        }
        let mut checkpoint = trees.checkpoint();
        assert!(!checkpoint.tasks.contains_key("expired"));
        assert!(!checkpoint.paused.contains_key("expired"));
        assert_eq!(checkpoint.parent[CHILD], "middle");
        assert!(!checkpoint.nodes["middle"].running);
        // A future timestamp is clamped and entries that expired during handoff are dropped.
        checkpoint.paused.insert(ROOT.into(), u64::MAX);
        checkpoint.paused.insert("expired".into(), 0);
        checkpoint
            .tasks
            .get_mut(ROOT)
            .unwrap()
            .insert("old".into(), 0);
        let trees = Trees::default();
        trees.restore(checkpoint);
        assert!(!trees.lock().paused.contains_key("expired"));
        assert_eq!(trees.lock().tasks[ROOT].len(), 1);
        assert!(trees.lock().paused[ROOT] <= Instant::now());
        assert!(trees.is_child(GRANDCHILD));
        assert_eq!(trees.parked_session_ids(), [ROOT]);
        assert!(trees.parked_on_tasks(ROOT));
        assert!(!trees.parked_on_tasks("other"));
        trees.record(CHILD, Seen::Final);
        assert!(trees.parked_on_tasks("other"));
    }

    #[test]
    fn a_conversation_is_parked_while_only_background_tasks_run_after_its_last_stop() {
        let trees = Trees::default();
        let task = |trees: &Trees, n: u32| {
            let mut found = Found::default();
            found.tasks_started.push((format!("{ROOT}/task-{n}"), None));
            trees.apply(ROOT, found, 10, false);
        };
        // Nothing paused it yet.
        task(&trees, 1);
        assert!(!trees.parked_on_tasks(ROOT));
        trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));
        assert!(trees.parked_on_tasks(ROOT));
        // Any later report from the conversation means it is working again.
        trees.record(ROOT, Seen::Running);
        assert!(!trees.parked_on_tasks(ROOT));
        // A stop with nothing running is no pause on tasks.
        let trees = Trees::default();
        trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));
        assert!(!trees.parked_on_tasks(ROOT));
        // The final stop clears the tasks with the pause.
        let trees = Trees::default();
        task(&trees, 2);
        trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));
        trees.record(ROOT, Seen::Final);
        assert!(!trees.parked_on_tasks(ROOT));
    }

    #[test]
    fn a_conversation_waiting_on_a_sub_agent_as_well_is_not_parked_on_tasks() {
        let trees = Trees::default();
        trees.link(ROOT, CHILD);
        trees.record(CHILD, Seen::Running);
        let mut found = Found::default();
        found.tasks_started.push((format!("{ROOT}/task-1"), None));
        trees.apply(ROOT, found, 10, false);
        trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));
        assert!(!trees.parked_on_tasks(ROOT));
        assert!(trees.parked_for_wakeup(ROOT));
        // Once the sub-agent is done only the task is left. A sub-agent is parked as its root is.
        trees.record(CHILD, Seen::Final);
        assert!(trees.parked_on_tasks(ROOT));
        assert!(trees.parked_on_tasks(CHILD));
        assert!(trees.parked_for_wakeup(ROOT));
    }

    #[test]
    fn a_historical_subagent_older_than_stale_is_linked_as_not_running() {
        let trees = Trees::default();
        let old = SystemTime::now() - STALE - Duration::from_secs(60);
        let mut found = Found::default();
        found.created.push((CHILD.to_string(), Some(old)));
        assert_eq!(trees.apply(ROOT, found, 100, false), [CHILD]);
        assert!(trees.is_child(CHILD));
        assert!(
            !trees.lock().running_descendants(ROOT),
            "an hours-old sub-agent discovered after restart must not count as running"
        );
        // A recent sub-agent still counts as running.
        let recent = SystemTime::now() - Duration::from_secs(10);
        let mut fresh = Found::default();
        fresh.created.push((GRANDCHILD.to_string(), Some(recent)));
        assert_eq!(trees.apply(ROOT, fresh, 200, false), [GRANDCHILD]);
        assert!(trees.lock().running_descendants(ROOT));
    }

    #[test]
    fn out_of_order_child_stop_settles_only_within_grace_and_same_turn() {
        let trees = Trees::default();
        trees.link(ROOT, CHILD);
        trees.record(ROOT, Seen::Running);
        trees.record(CHILD, Seen::Final);
        // Non-final Stop always skips the confirmation gate even within grace.
        assert!(is_skip(&trees.gate(ROOT, false)));
        // Within grace in the same turn: Waiting arms deferred settlement to idle.
        trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));
        assert!(trees.settle(ROOT).is_some());
        assert!(!trees.is_paused(ROOT));
        // Once the grace window has elapsed, a later `fullyIdle == false` is treated as a
        // background task pause, not as that finished sub-agent.
        trees.lock().nodes.get_mut(CHILD).unwrap().ended_at =
            Some(Instant::now() - CHILD_FINAL_RACE_GRACE - Duration::from_secs(1));
        trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));
        assert!(trees.settle(ROOT).is_none());
        assert!(is_skip(&trees.gate(ROOT, false)));
    }

    #[test]
    fn refresh_by_session_ids_keeps_in_flight_paused_alive_while_orphans_expire() {
        let trees = Trees::default();
        let orphan = "orphan-session";
        trees.link(ROOT, CHILD);
        trees.record(CHILD, Seen::Running);
        trees.park_for_test(ROOT);
        trees.park_for_test(orphan);

        // Unpaused / unknown sessions are never inserted by refresh.
        assert!(!trees.refresh_by_session_ids(&["never-paused".into()]));
        assert!(!trees.is_paused("never-paused"));

        // Age past TASK_STALE - 10s, refresh only ROOT, then advance another 20s and sweep.
        trees.age_for_test(TASK_STALE - Duration::from_secs(10));
        assert!(trees.refresh_by_session_ids(&[ROOT.into()]));
        trees.age_for_test(Duration::from_secs(20));
        trees.sweep();

        assert!(trees.is_paused(ROOT));
        assert!(trees.parked_on_tasks(ROOT));
        assert!(!trees.is_paused(orphan));
        assert!(!trees.parked_on_tasks(orphan));
        // Refreshing ROOT must not keep a silent sub-agent child alive past STALE.
        assert!(!trees.has_running_descendants(ROOT));

        // Even past FORGET_AFTER, keeping ROOT refreshed retains its paused state and tasks.
        trees.age_for_test(FORGET_AFTER - Duration::from_secs(10));
        assert!(trees.refresh_by_session_ids(&[ROOT.into()]));
        trees.age_for_test(Duration::from_secs(20));
        trees.sweep();
        assert!(trees.is_paused(ROOT));
        assert!(trees.parked_on_tasks(ROOT));
    }

    #[test]
    fn nonfinal_stop_with_running_subagent_skips_instead_of_holding() {
        let trees = waiting_tree();
        trees.record(CHILD, Seen::Running);
        assert!(is_skip(&trees.gate(ROOT, false)));
    }

    #[tokio::test]
    async fn follow_up_wakes_queued_inbox_when_stop_discovers_running_subagent() {
        use super::super::collab::observe_lifecycle;
        use crate::agents::collab::supervision::INBOX_TAG;
        use AgentKind::{Antigravity, Pi};

        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        state.config.lock().unwrap().agent_collaboration.enabled = Some(true);
        state.antigravity_trees.look_in(dir.path());
        let path = dir.path().join(format!(
            ".gemini/antigravity-cli/brain/{ROOT}/.system_generated/logs/transcript_full.jsonl"
        ));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let created = serde_json::json!({
            "type": "GENERIC",
            "status": "DONE",
            "content": format!("{CREATED}\n{}", serde_json::json!({"conversationId": CHILD}))
        });
        std::fs::write(&path, format!("{created}\n")).unwrap();

        state.agents.upsert_working(Antigravity, ROOT, None, None);
        state.agents.upsert_working(Pi, GRANDCHILD, None, None);
        state
            .agents
            .set_supervisor(Pi, GRANDCHILD, Antigravity, ROOT)
            .unwrap();
        assert!(observe_lifecycle(
            &state,
            Pi,
            GRANDCHILD,
            LifecycleEvent::TurnEnd,
            false
        ));
        assert!(state.interject.has_tagged_notice(ROOT, INBOX_TAG));

        let folded = nonfinal_stop(&state);
        assert!(folded.root.is_none());
        let routing = &state.collab_supervision.routing;
        assert!(routing.lock().unwrap().in_flight.is_empty());

        follow_up(&state, ROOT, folded).await;
        assert!(state.antigravity_trees.has_running_descendants(ROOT));
        assert!(!state.antigravity_trees.parked_on_tasks(ROOT));
        let sup = (AgentKind::Antigravity, ROOT.to_owned());
        assert!(routing.lock().unwrap().in_flight.contains(&sup));
        state.collab_notify.notified().await;
        assert_eq!(routing.lock().unwrap().retries[&sup].attempts, 1);
    }

    #[test]
    fn silent_child_finish_holds_settlement_until_parent_wakes_or_grace_expires() {
        let trees = Trees::default();
        trees.link(ROOT, CHILD);
        trees.record(ROOT, Seen::Running);
        trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));

        // Case B child ran a tool and ended silently without calling send_message.
        let mut child_found = Found::default();
        let work_step = serde_json::json!({
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "content": "",
            "tool_calls": [{"name": "run_command", "args": {"CommandLine": "sleep 3"}}],
        });
        let reply_step = serde_json::json!({
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "content": "SILENT_END",
        });
        scan_line(&work_step.to_string(), &mut child_found);
        scan_line(&reply_step.to_string(), &mut child_found);
        trees.apply(CHILD, child_found, 100, false);
        trees.record(CHILD, Seen::Final);

        // Must NOT settle immediately while agy's automatic `Subagent has gone idle` is arriving.
        assert!(trees.settle(ROOT).is_none());
        assert!(trees.is_paused(ROOT));
        assert_eq!(
            trees.wake_parking_blocker(ROOT),
            Some("pausedUnreadTreeMessage")
        );

        // Older hosts that never emit a system idle notice still settle after IDLE_NOTICE_GRACE.
        trees.age_for_test(IDLE_NOTICE_GRACE + Duration::from_secs(1));
        assert_eq!(
            trees.settle(ROOT).map(|r| r.outcome),
            Some(TurnOutcome::Completed)
        );
        assert!(!trees.is_paused(ROOT));
    }

    #[test]
    fn fast_root_after_child_send_message_settles_immediately() {
        let trees = Trees::default();
        trees.link(ROOT, CHILD);
        trees.record(ROOT, Seen::Running);

        // A_fast_root child called send_message as its final tool, then streamed prose.
        let mut child_found = Found::default();
        let send_step = serde_json::json!({
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "content": "",
            "tool_calls": [{"name": "send_message", "args": {"Recipient": ROOT, "Message": "PING"}}],
        });
        let prose_step = serde_json::json!({
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "content": "Long final summary...",
        });
        scan_line(&send_step.to_string(), &mut child_found);
        scan_line(&prose_step.to_string(), &mut child_found);
        trees.apply(CHILD, child_found, 100, false);
        // Root already read the child's message and paused before child finished streaming.
        trees.apply(ROOT, found(&[], &[], &[CHILD]), 100, false);
        trees.record(ROOT, Seen::Waiting(end(TurnOutcome::Completed)));
        trees.record(CHILD, Seen::Final);

        assert_eq!(
            trees.settle(ROOT).map(|r| r.outcome),
            Some(TurnOutcome::Completed)
        );
        assert!(!trees.is_paused(ROOT));
    }

    #[tokio::test]
    async fn stale_first_link_follow_up_does_not_overwrite_newer_steer() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        state.antigravity_trees.look_in(dir.path());
        let path = dir.path().join(format!(
            ".gemini/antigravity-cli/brain/{ROOT}/.system_generated/logs/transcript_full.jsonl"
        ));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let created = serde_json::json!({
            "type": "GENERIC",
            "status": "DONE",
            "content": format!("{CREATED}\n{}", serde_json::json!({"conversationId": CHILD}))
        });
        std::fs::write(&path, format!("{created}\n")).unwrap();

        // Capture an unlinked Waiting event before its follow-up scans the transcript.
        let stale_folded = nonfinal_stop(&state);
        assert!(stale_folded.root.is_none());

        // A newer steer arrives, clears paused, and links the child first.
        let steer_folded = record(&state, ROOT, LifecycleEvent::TurnStart, None).unwrap();
        follow_up(&state, ROOT, steer_folded).await;
        assert!(state.antigravity_trees.in_tree(ROOT));
        assert!(!state.antigravity_trees.is_paused(ROOT));

        // Resuming the older Waiting follow-up must NOT re-pause the active turn or arm end.
        follow_up(&state, ROOT, stale_folded).await;
        assert!(!state.antigravity_trees.is_paused(ROOT));
        assert!(!state.antigravity_trees.parked_for_wakeup(ROOT));
        state.antigravity_trees.record(CHILD, Seen::Final);
        assert!(state.antigravity_trees.settle(ROOT).is_none());
    }

    #[test]
    fn concurrent_transcript_scans_of_same_offset_do_not_double_count_messages() {
        let dir = tempfile::tempdir().unwrap();
        let child_log = dir.path().join("child.jsonl");
        let sent_step = serde_json::json!({
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "content": "",
            "tool_calls": [{"name": "send_message", "args": {"Recipient": ROOT, "Message": "hi"}}],
        });
        std::fs::write(&child_log, format!("{sent_step}\n")).unwrap();

        let trees = Trees::default();
        trees.link(ROOT, CHILD);
        let from = trees.offset(CHILD);
        // Simulate two concurrent scans observing the same starting offset before either commits.
        let (found_a, offset_a, restarted_a) = scan_file(&child_log, from);
        let (found_b, offset_b, restarted_b) = scan_file(&child_log, from);
        assert!(trees
            .apply_cas(CHILD, from, found_a, offset_a, restarted_a)
            .is_ok());
        assert!(trees
            .apply_cas(CHILD, from, found_b, offset_b, restarted_b)
            .is_err());

        // One ROOT read must cover the single message (sent == 1, read == 1 -> no phantom unread).
        trees.apply(ROOT, found(&[], &[], &[CHILD]), 10, false);
        assert!(!trees.lock().unread(ROOT));
    }

    #[tokio::test]
    async fn retirement_between_first_link_record_and_follow_up_blocks_stale_replay() {
        let dir = tempfile::tempdir().unwrap();
        let state = super::super::test_state(dir.path());
        state.antigravity_trees.look_in(dir.path());
        let path = dir.path().join(format!(
            ".gemini/antigravity-cli/brain/{ROOT}/.system_generated/logs/transcript_full.jsonl"
        ));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let created = serde_json::json!({
            "type": "GENERIC",
            "status": "DONE",
            "content": format!("{CREATED}\n{}", serde_json::json!({"conversationId": CHILD}))
        });
        std::fs::write(&path, format!("{created}\n")).unwrap();

        let stale_folded = nonfinal_stop(&state);
        assert!(stale_folded.root.is_none());

        // Owning session ends and retires before the earlier follow-up finishes scanning.
        state.antigravity_trees.retire(ROOT);
        assert!(!state.antigravity_trees.is_paused(ROOT));

        follow_up(&state, ROOT, stale_folded).await;
        assert!(!state.antigravity_trees.is_paused(ROOT));
        assert!(!state.antigravity_trees.parked_for_wakeup(ROOT));
        assert!(!state.antigravity_trees.has_running_descendants(ROOT));
        assert!(state.antigravity_trees.settle(ROOT).is_none());

        // Even if a scan was already in flight when retire() ran, linking under a retired root
        // must never create a phantom running descendant.
        let (found_created, offset, restarted) = scan_file(&path, 0);
        let _ = state
            .antigravity_trees
            .apply_cas(ROOT, 0, found_created, offset, restarted);
        assert!(!state.antigravity_trees.has_running_descendants(ROOT));
    }
}

#[cfg(test)]
mod events;
