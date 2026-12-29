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
//! A `Stop` hook that wants to confirm the end is held at a gate until then, and told to ask, or
//! not to when the root will wake up again anyway. A live update carries the tree and transcript offsets
//! across handoff so the next scan resumes where the previous daemon stopped.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::oneshot;

use super::{broadcast_agents_state, now_ms, ServerState};
use crate::agents::result::{Observation, TurnResult};
use crate::agents::{AgentKind, LifecycleEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StopGateOutcome {
    Release,
    Skip,
}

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
}

/// The answer to a `Stop` hook that wants to confirm the end.
pub(super) enum Gate {
    /// Ask the human now.
    Card,
    /// Do not ask: a sub-agent's own end, a pause for background work, or a root that will be woken
    /// again by a message it has not read.
    Skip,
    /// A sub-agent is still running: wait for the answer.
    Hold(oneshot::Receiver<StopGateOutcome>),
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
    /// `Stop` hooks waiting at the gate for the tree to go idle.
    holds: Vec<oneshot::Sender<StopGateOutcome>>,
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
            holds: Vec::new(),
        }
    }

    /// Ends every waiting hook with `outcome`; returns how many were still listening.
    fn release(&mut self, outcome: impl Fn() -> StopGateOutcome) -> usize {
        self.holds
            .drain(..)
            .map(|hold| hold.send(outcome()).is_ok())
            .filter(|listening| *listening)
            .count()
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
    /// conversation → (background task id → last seen time). Tracks non-subagent background work
    /// (`run_command`, `schedule`, etc.) so `Stop(fullyIdle == false)` never settles while a
    /// background task is still running.
    tasks: HashMap<String, HashMap<String, Instant>>,
    /// Conversations whose last report was a `Stop` that left work running, and when. Any
    /// conversation, in a tree or not: it is what the conversation did last that matters, and the
    /// next thing it does (a turn, a tool, a final `Stop`) ends the pause.
    paused: HashMap<String, Instant>,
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
        self.paused
            .retain(|id, at| keep(id) && now.duration_since(*at) < TASK_STALE);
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

    /// Whether any message between two conversations of the tree is still unread.
    fn unread(&self, root: &str) -> bool {
        let mut members = self.descendants(root);
        members.push(root.to_string());
        let now = self.now();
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

    fn parking_blocker(&self, root: &str) -> Option<&'static str> {
        let now = self.now();
        if self
            .paused
            .get(root)
            .is_none_or(|at| now.saturating_duration_since(*at) >= TASK_STALE)
        {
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

    /// The end of `root`'s turn, if everything it waited for is done. Hooks held at the gate are
    /// answered first: they ask the human (or are told not to), and the registry's turn then ends
    /// the way their decision says.
    fn settle(&mut self, root: &str) -> Option<TurnResult> {
        let running = self.running_descendants(root);
        let unread = self.unread(root);
        let tasks = self.running_tasks(root);
        let node = self.nodes.get_mut(root)?;
        if !node.holds.is_empty() {
            if running {
                return None;
            }
            let outcome = || {
                if unread || tasks {
                    StopGateOutcome::Skip
                } else {
                    StopGateOutcome::Release
                }
            };
            if node.release(outcome) > 0 {
                node.end = None;
                return None;
            }
        }
        if running || unread || tasks {
            return None;
        }
        node.end.take()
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
}

#[derive(Serialize, Deserialize)]
struct NodeCheckpoint {
    seen_at_ms: u64,
    running: bool,
    ended_at_ms: Option<u64>,
    last_running_ms: Option<u64>,
    end: Option<TurnResult>,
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
        let timestamp = |seen| wall.saturating_sub(now.duration_since(seen).as_millis() as u64);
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
                .map(|(id, tasks)| (id, instants(tasks)))
                .collect(),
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
        let child_node = if let Some(ended_at) = inner.early_finals.remove(child) {
            Node {
                ended_at: Some(ended_at),
                ..Node::with_seen(false, ended_at)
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

    fn offset(&self, id: &str) -> u64 {
        self.lock().offsets.get(id).copied().unwrap_or(0)
    }

    /// Takes in what a pass over `id`'s transcript found; returns the conversations it linked.
    /// `restarted` means the file was shorter than the last offset (replaced): what this
    /// conversation had sent, read, or started is counted again from the start.
    fn apply(&self, id: &str, found: Found, offset: u64, restarted: bool) -> Vec<String> {
        let mut inner = self.lock();
        inner.offsets.insert(id.to_string(), offset);
        if restarted {
            inner.sent.retain(|(from, _), _| from != id);
            inner.read.retain(|(reader, _), _| reader != id);
            inner.tasks.remove(id);
        }
        let now = inner.now();
        let now_sys = SystemTime::now();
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
            let seen = age.and_then(|age| now.checked_sub(age)).unwrap_or(now);
            inner
                .tasks
                .entry(id.to_string())
                .or_default()
                .insert(task_id, seen);
        }
        for task_id in found.tasks_active {
            if let Some(tasks) = inner.tasks.get_mut(id) {
                if let Some(seen) = tasks.get_mut(&task_id) {
                    *seen = now;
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
        let now = inner.now();
        if seen == Seen::Final {
            inner.tasks.remove(id);
        }
        match &seen {
            Seen::Waiting(_) => {
                inner.paused.insert(id.to_string(), now);
            }
            Seen::Running | Seen::Final => {
                inner.paused.remove(id);
            }
        }
        let child = inner.parent.contains_key(id);
        if !child {
            match seen {
                Seen::Final => {
                    inner.early_finals.insert(id.to_string(), now);
                }
                Seen::Running => {
                    inner.early_finals.remove(id);
                }
                Seen::Waiting(_) => {}
            }
        }
        if !child && !inner.nodes.contains_key(id) {
            return Recorded::default();
        }
        let root = inner.root_of(id);
        let generation = if child {
            let Some(node) = inner.nodes.get_mut(id) else {
                return Recorded::default();
            };
            node.seen = now;
            node.running = seen != Seen::Final;
            node.ended_at = (seen == Seen::Final).then_some(now);
            inner.nodes.get(&root).map_or(0, |root| root.generation)
        } else {
            let wait_for_subagents =
                matches!(seen, Seen::Waiting(_)) && inner.waiting_on_subagents(id);
            let Some(node) = inner.nodes.get_mut(id) else {
                return Recorded::default();
            };
            node.seen = now;
            match seen {
                Seen::Waiting(end) => {
                    // Only arm a deferred turn end when this `Stop(fullyIdle == false)` is waiting
                    // on sub-agent work. A pause for a background command or timer leaves `end`
                    // empty so `settle()` keeps the session working.
                    node.end = wait_for_subagents.then_some(end);
                }
                // A root that works again has nothing left to wait for, and a hook still held at the
                // gate is for a Stop that no longer is the last word.
                Seen::Running => {
                    node.last_running = Some(now);
                    node.generation = node.generation.wrapping_add(1);
                    node.end = None;
                    node.release(|| StopGateOutcome::Skip);
                }
                Seen::Final => {
                    node.generation = node.generation.wrapping_add(1);
                    node.end = None;
                    node.release(|| StopGateOutcome::Skip);
                }
            }
            node.generation
        };
        Recorded {
            child,
            root: Some(root),
            generation,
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
            node.release(|| StopGateOutcome::Skip);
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

    /// What a `Stop` hook that wants to confirm the end is told. `end` is how the turn ends when
    /// the `Stop` left work running (`final_stop` is false).
    pub fn gate(&self, id: &str, final_stop: bool, end: Option<TurnResult>) -> Gate {
        let mut inner = self.lock();
        if inner.parent.contains_key(id) {
            return Gate::Skip;
        }
        if !inner.nodes.contains_key(id) {
            // No sub-agent: a final Stop is the end, and a Stop that left work running is a pause
            // for background work that is not the human's to confirm.
            return if final_stop { Gate::Card } else { Gate::Skip };
        }
        if inner.unread(id) {
            return Gate::Skip;
        }
        if final_stop {
            return Gate::Card;
        }
        if inner.running_tasks(id) {
            return Gate::Skip;
        }
        if inner.running_descendants(id) {
            let (hold, wait) = oneshot::channel();
            let Some(node) = inner.nodes.get_mut(id) else {
                return Gate::Skip;
            };
            node.end = end;
            node.holds.push(hold);
            return Gate::Hold(wait);
        }
        if inner.child_just_finished(id) {
            return Gate::Card;
        }
        Gate::Skip
    }

    /// Settles what time alone has decided (a sub-agent that went silent), and forgets trees nobody
    /// has heard of for a day. Returns the roots whose turn ended.
    pub fn sweep(&self) -> Vec<(String, TurnResult)> {
        let mut inner = self.lock();
        let roots: Vec<String> = inner
            .nodes
            .iter()
            .filter(|(id, node)| {
                !inner.parent.contains_key(*id) && (node.end.is_some() || !node.holds.is_empty())
            })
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
    /// turn has not ended, but the model is not working either. It reads nothing that is queued
    /// for its next hook until one of those is done, while what is typed into its terminal is
    /// read at once and starts a turn.
    pub fn parked_on_tasks(&self, id: &str) -> bool {
        self.parking_blocker(id).is_none()
    }

    /// Whether `id`'s last report was a non-final `Stop(fullyIdle == false)` that left background
    /// work or sub-agents running within the same logical turn.
    pub fn is_paused(&self, id: &str) -> bool {
        let inner = self.lock();
        let now = inner.now();
        inner
            .paused
            .get(id)
            .is_some_and(|at| now.saturating_duration_since(*at) < TASK_STALE)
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
                    *seen = now;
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

    pub(super) fn parking_blocker(&self, id: &str) -> Option<&'static str> {
        let inner = self.lock();
        inner.parking_blocker(&inner.root_of(id))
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
    /// Background tasks this conversation started, with each step's `created_at` timestamp.
    pub tasks_started: Vec<(String, Option<SystemTime>)>,
    /// Background tasks that emitted a progress heartbeat (still running).
    pub tasks_active: Vec<String>,
    /// Background tasks that finished, were canceled, or fired a one-shot timer.
    pub tasks_ended: Vec<String>,
}

#[cfg(test)]
use crate::agents::activity::ANTIGRAVITY_BG_TASK_STILL_RUNNING as BG_TASK_STILL_RUNNING;
use crate::agents::activity::{
    antigravity_normalized_uuid as normalized, antigravity_parse_system_messages,
    antigravity_started_task as started_task, antigravity_strip_step_timestamps,
    AntigravitySystemMessage, ANTIGRAVITY_BG_TASK_STARTED as BG_TASK_STARTED,
    ANTIGRAVITY_SYSTEM_MESSAGE_PREFIX as MESSAGE,
};

/// The result of an `invoke_subagent` call begins with this line (after the step's timestamps).
const CREATED: &str = "Created the following subagent:";

fn step_time(step: &Value) -> Option<SystemTime> {
    let raw = step.get("created_at")?.as_str()?.trim();
    let parsed = chrono::DateTime::parse_from_rfc3339(raw).ok()?;
    Some(SystemTime::from(parsed))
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
/// read by this conversation, while `<uuid>/task-<id>` senders are background task notifications.
fn parse_system_messages(content: &str, found: &mut Found) {
    for message in antigravity_parse_system_messages(content) {
        match message {
            AntigravitySystemMessage::Agent(conv) => found.read.push(conv),
            AntigravitySystemMessage::TaskActive(task_id) => found.tasks_active.push(task_id),
            AntigravitySystemMessage::TaskEnded(task_id) => found.tasks_ended.push(task_id),
        }
    }
}

fn scan_line(line: &str, found: &mut Found) {
    if !(line.contains(CREATED)
        || line.contains(BG_TASK_STARTED)
        || line.contains("send_message")
        || line.contains(MESSAGE))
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
            found.tasks_started.push((task_id, step_at));
        }
    }
    // Other step types are counted once they are done.
    if status != Some("DONE") {
        return;
    }
    match step.get("type").and_then(Value::as_str) {
        Some("GENERIC") => {
            if let Some(child) = created_by(&step) {
                found.created.push((child, step_at));
            }
        }
        Some("PLANNER_RESPONSE") => {
            let calls = step.get("tool_calls").and_then(Value::as_array);
            for call in calls.into_iter().flatten() {
                if call.get("name").and_then(Value::as_str) == Some("send_message") {
                    if let Some(recipient) = call["args"]["Recipient"].as_str().and_then(normalized)
                    {
                        found.sent.push((recipient, step_at));
                    }
                }
            }
        }
        Some("SYSTEM_MESSAGE") => {
            if let Some(content) = step.get("content").and_then(Value::as_str) {
                parse_system_messages(content, found);
            }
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

/// Reads what the transcripts of `ids` gained since the last look. A conversation found to be a
/// sub-agent stops being a session of its own: its record, which a hook of its own may already
/// have created, is dropped.
async fn refresh(state: &Arc<ServerState>, ids: Vec<String>) {
    for id in ids {
        let Some(path) = state.antigravity_trees.transcript(&id) else {
            continue;
        };
        let from = state.antigravity_trees.offset(&id);
        let Ok((found, offset, restarted)) =
            tokio::task::spawn_blocking(move || scan_file(&path, from)).await
        else {
            continue;
        };
        for child in state.antigravity_trees.apply(&id, found, offset, restarted) {
            if state.agents.forget_session(AgentKind::Antigravity, &child) {
                state.agents.persist();
                broadcast_agents_state(state);
            }
        }
    }
}

/// What one hook event told the tree, kept until its follow-up.
pub(super) struct Folded {
    /// The conversation is a sub-agent: the registry must ignore the event.
    pub child: bool,
    seen: Seen,
    root: Option<String>,
    generation: u64,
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
        (seen == Seen::Final).then(|| state.antigravity_trees.parked_on_tasks(id));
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
        .unwrap_or_else(|| state.antigravity_trees.parked_on_tasks(id));
    if folded.scan {
        refresh(state, vec![id.to_string()]).await;
        // The event itself may be what made the conversation a root: a `Stop` can be the first
        // thing to show its sub-agents.
        if root.is_none() && state.antigravity_trees.in_tree(id) {
            let recorded = state.antigravity_trees.record(id, folded.seen.clone());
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
pub(super) async fn gate(
    state: &Arc<ServerState>,
    id: &str,
    event: LifecycleEvent,
    observation: Option<&Observation>,
) -> Gate {
    // What the conversation created so far, then what the whole tree sent and read.
    refresh(state, vec![id.to_string()]).await;
    refresh(state, state.antigravity_trees.tree_of(id)).await;
    super::inbox::refresh_note_modes(state);
    state.antigravity_trees.gate(
        id,
        event == LifecycleEvent::TurnEnd,
        observation.and_then(|o| o.deferred_end.clone()),
    )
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
    super::agent_control::apply(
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
        assert_eq!(trees.record(ROOT, Seen::Running), Recorded::default());
        assert_eq!(trees.record(ROOT, Seen::Final), Recorded::default());
        assert!(trees.settle(ROOT).is_none());
    }

    #[test]
    fn a_child_that_finished_before_linking_does_not_hold_the_parent() {
        let trees = Trees::default();
        assert_eq!(trees.record(CHILD, Seen::Final), Recorded::default());
        assert!(trees.link_at(ROOT, CHILD, Some(SystemTime::now())));
        assert!(!trees.has_running_descendants(ROOT));
        assert!(matches!(
            trees.gate(ROOT, false, Some(end(TurnOutcome::Completed))),
            Gate::Card
        ));
    }

    #[test]
    fn a_child_that_resumed_before_linking_holds_the_parent() {
        let trees = Trees::default();
        trees.record(CHILD, Seen::Final);
        trees.record(CHILD, Seen::Running);
        assert!(trees.link_at(ROOT, CHILD, Some(SystemTime::now())));
        assert!(trees.has_running_descendants(ROOT));
        assert!(matches!(
            trees.gate(ROOT, false, Some(end(TurnOutcome::Completed))),
            Gate::Hold(_)
        ));
    }

    #[test]
    fn nested_fast_child_that_owned_subtree_does_not_hold_grandparent() {
        const GRANDCHILD: &str = "grandchild";
        let trees = Trees::default();
        assert!(trees.link_at(CHILD, GRANDCHILD, Some(SystemTime::now())));
        trees.record(GRANDCHILD, Seen::Final);
        trees.record(CHILD, Seen::Final);
        assert!(trees.link_at(ROOT, CHILD, Some(SystemTime::now())));
        assert!(!trees.has_running_descendants(ROOT));
        assert!(matches!(
            trees.gate(ROOT, false, Some(end(TurnOutcome::Completed))),
            Gate::Card
        ));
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
        assert_eq!(
            recorded,
            Recorded {
                child: true,
                root: Some(ROOT.into()),
                generation: 0,
            }
        );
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
        assert!(is_card(&trees.gate(ROOT, true, None)));
        // A Stop that left a background task running is not an end to confirm.
        assert!(is_skip(&trees.gate(
            ROOT,
            false,
            Some(end(TurnOutcome::Completed))
        )));
    }

    #[test]
    fn a_sub_agent_never_raises_a_card() {
        let trees = waiting_tree();
        assert!(is_skip(&trees.gate(CHILD, true, None)));
        assert!(is_skip(&trees.gate(CHILD, false, None)));
    }

    #[test]
    fn a_root_with_a_running_sub_agent_waits_and_is_then_told_to_ask() {
        let trees = waiting_tree();
        trees.record(CHILD, Seen::Running);
        let Gate::Hold(mut wait) = trees.gate(ROOT, false, Some(end(TurnOutcome::Completed)))
        else {
            panic!("a sub-agent is still running");
        };
        assert!(wait.try_recv().is_err(), "nothing to say yet");
        trees.record(CHILD, Seen::Final);
        // The root did not settle: the hook that was waiting asks the human, and decides.
        assert!(trees.settle(ROOT).is_none());
        assert!(matches!(wait.try_recv(), Ok(StopGateOutcome::Release)));
        // Nothing is left to settle behind the card's back.
        assert!(trees.settle(ROOT).is_none());
    }

    #[test]
    fn a_waiting_hook_is_told_not_to_ask_when_a_message_still_wakes_the_root() {
        let trees = waiting_tree();
        trees.record(CHILD, Seen::Running);
        let Gate::Hold(mut wait) = trees.gate(ROOT, false, Some(end(TurnOutcome::Completed)))
        else {
            panic!("a sub-agent is still running");
        };
        // The sub-agent sent its result and finished while the root sat in the hook.
        trees.apply(CHILD, found(&[], &[ROOT], &[]), 10, false);
        trees.record(CHILD, Seen::Final);
        assert!(trees.settle(ROOT).is_none());
        assert!(matches!(wait.try_recv(), Ok(StopGateOutcome::Skip)));
        // The root's own end is not settled yet: it wakes for the message first.
        assert!(trees.settle(ROOT).is_none());
    }

    #[test]
    fn a_waiting_hook_is_released_when_the_root_works_again() {
        let trees = waiting_tree();
        trees.record(CHILD, Seen::Running);
        let Gate::Hold(mut wait) = trees.gate(ROOT, false, Some(end(TurnOutcome::Completed)))
        else {
            panic!("a sub-agent is still running");
        };
        trees.record(ROOT, Seen::Running);
        assert!(matches!(wait.try_recv(), Ok(StopGateOutcome::Skip)));
    }

    #[test]
    fn a_hook_that_gave_up_waiting_does_not_hold_the_turn() {
        let trees = waiting_tree();
        trees.record(CHILD, Seen::Running);
        let Gate::Hold(wait) = trees.gate(ROOT, false, Some(end(TurnOutcome::Completed))) else {
            panic!("a sub-agent is still running");
        };
        // The hook was killed: nobody listens any more.
        drop(wait);
        trees.record(CHILD, Seen::Final);
        assert!(trees.settle(ROOT).is_some(), "the turn ends without a card");
    }

    #[test]
    fn a_stop_that_ends_everything_still_waits_for_an_unread_message() {
        let trees = waiting_tree();
        trees.record(CHILD, Seen::Final);
        trees.apply(CHILD, found(&[], &[ROOT], &[]), 10, false);
        assert!(is_skip(&trees.gate(ROOT, true, None)));
        trees.apply(ROOT, found(&[], &[], &[CHILD]), 10, false);
        assert!(is_card(&trees.gate(ROOT, true, None)));
    }

    #[test]
    fn an_idle_tree_asks_at_once() {
        let trees = waiting_tree();
        trees.record(CHILD, Seen::Final);
        assert!(is_card(&trees.gate(
            ROOT,
            false,
            Some(end(TurnOutcome::Completed))
        )));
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
        assert!(is_skip(&trees.gate(
            ROOT,
            false,
            Some(end(TurnOutcome::Completed))
        )));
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
        assert!(is_skip(&trees.gate(
            ROOT,
            false,
            Some(end(TurnOutcome::Completed))
        )));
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
        state.config.lock().unwrap().agent_collaboration.enabled = true;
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
    async fn follow_up_respects_activity_backoff_until_a_child_unblocks_the_root() {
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

        state.antigravity_trees.link(ROOT, GRANDCHILD);
        assert!(!state.antigravity_trees.parked_on_tasks(ROOT));
        let child = record(&state, GRANDCHILD, LifecycleEvent::TurnEnd, None).unwrap();
        follow_up(&state, GRANDCHILD, child).await;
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
        let original = Trees::default();
        original.record(CHILD, Seen::Final);
        let mut snapshot = serde_json::to_value(original.checkpoint()).unwrap();
        let restored = Trees::default();
        restored.restore(serde_json::from_value(snapshot.clone()).unwrap());
        assert!(restored.link(ROOT, CHILD));
        assert!(!restored.has_running_descendants(ROOT));

        snapshot.as_object_mut().unwrap().remove("early_finals");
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
        // Once the sub-agent is done only the task is left. A sub-agent is parked as its root is.
        trees.record(CHILD, Seen::Final);
        assert!(trees.parked_on_tasks(ROOT));
        assert!(trees.parked_on_tasks(CHILD));
    }

    #[test]
    fn a_held_gate_skips_if_a_background_task_is_still_running_when_the_subagent_ends() {
        let trees = waiting_tree();
        trees.record(CHILD, Seen::Running);
        let Gate::Hold(mut wait) = trees.gate(ROOT, false, Some(end(TurnOutcome::Completed)))
        else {
            panic!("a sub-agent is still running");
        };
        let mut started = Found::default();
        started
            .tasks_started
            .push((format!("{ROOT}/task-42"), None));
        trees.apply(ROOT, started, 10, false);
        trees.record(CHILD, Seen::Final);
        assert!(trees.settle(ROOT).is_none());
        assert!(matches!(wait.try_recv(), Ok(StopGateOutcome::Skip)));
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
    fn out_of_order_child_stop_only_applies_within_grace_and_same_turn() {
        let trees = Trees::default();
        trees.link(ROOT, CHILD);
        trees.record(ROOT, Seen::Running);
        trees.record(CHILD, Seen::Final);
        // Within grace in the same turn: the gate confirms.
        assert!(is_card(&trees.gate(
            ROOT,
            false,
            Some(end(TurnOutcome::Completed))
        )));
        // Once the grace window has elapsed, a later `fullyIdle == false` is treated as a
        // background task pause, not as that finished sub-agent.
        trees.lock().nodes.get_mut(CHILD).unwrap().ended_at =
            Some(Instant::now() - CHILD_FINAL_RACE_GRACE - Duration::from_secs(1));
        assert!(is_skip(&trees.gate(
            ROOT,
            false,
            Some(end(TurnOutcome::Completed))
        )));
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
}

#[cfg(test)]
mod events;
