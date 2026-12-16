//! Todos on the phone, Mac side (docs/specs/ios-todos.md §6): gathers the project list, reads one
//! project's todos and applies the phone's writes through the same `todos.rs` functions the
//! window and the CLI use.
//!
//! Everything works on a [`TodoEnv`] (where `todos.json` lives, what the sync side says) so the
//! tests run against a temp directory; the daemon hands in the real one. The project list itself
//! is assembled by the pure `ios::todos_view`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

use serde_json::Value;

use super::*;
use crate::agents::workspaces::Workspace;
use crate::commands::{rank_todo_projects, RankedTodoProject};
use crate::ios::gateway::TodoApplied;
use crate::ios::todos_view::{self, project_id, Candidate, SyncedProject};
use crate::ios::wire::{self, TODO_MAX_HISTORY, TODO_MAX_PENDING};
use crate::todo_sync::cloudkeys;
use crate::todo_sync::service::{self, ProjectDetails};
use crate::todos::{self, AddError, TodoFile};

/// What the sync side tells the todo screen. Every answer is local metadata: nothing here waits
/// for the network.
pub(super) trait SyncView: Send + Sync {
    /// Sync is on for this Mac.
    fn enabled(&self) -> bool;
    fn status(&self) -> service::Status;
    fn projects(&self) -> Vec<service::SyncProject>;
    /// The local phase of a tick for `key`: a project that has only just appeared gets its todos
    /// materialized before they are read.
    fn before_read(&self, key: &str);
    fn details(&self, key: &str) -> ProjectDetails;
}

struct RealSync {
    env: crate::todo_sync::tick::Env,
}

impl SyncView for RealSync {
    fn enabled(&self) -> bool {
        service::is_enabled()
    }

    fn status(&self) -> service::Status {
        service::status_with(&self.env, service::supported())
    }

    fn projects(&self) -> Vec<service::SyncProject> {
        service::projects_with(&self.env)
    }

    fn before_read(&self, key: &str) {
        service::before_read_with(&self.env, key);
    }

    fn details(&self, key: &str) -> ProjectDetails {
        service::project_details_with(&self.env, key)
    }
}

pub(super) struct TodoEnv {
    path: PathBuf,
    lock: PathBuf,
    history_limit: usize,
    sync: Box<dyn SyncView>,
}

impl TodoEnv {
    pub(super) fn production() -> Self {
        let env = service::production_env();
        Self {
            path: env.todos_path.clone(),
            lock: env.todos_lock.clone(),
            history_limit: env.history_limit,
            sync: Box::new(RealSync { env }),
        }
    }

    fn file(&self) -> TodoFile {
        todos::read_checked_at(&self.path).unwrap_or_default()
    }
}

/// A signature of the todo store that changes whenever something writes to it (the file is
/// replaced atomically, so its modification time and size move with every write). Masked to 52
/// bits so any JSON reader keeps it exact.
pub(super) fn rev_of(path: &Path) -> u64 {
    let Ok(meta) = std::fs::metadata(path) else {
        return 0;
    };
    let nanos = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos() as u64);
    (nanos ^ meta.len().rotate_left(40)) & ((1 << 52) - 1)
}

/// What a project id is looked up in: everything on this Mac that can be a project.
struct World {
    file: TodoFile,
    ranked: Vec<RankedTodoProject>,
    sync: Vec<service::SyncProject>,
    /// The projects of requests still waiting for an answer. The phone adds a todo to the project
    /// of the request it is looking at; an Agent blocked on that request is `waiting`, which the
    /// ranking skips, so the project may be in no list at all (docs/specs/todo-quick-add.md D14).
    /// Only used to resolve ids: it never adds a row to the project list.
    in_flight: Vec<String>,
    enabled: bool,
}

impl World {
    fn gather(
        env: &TodoEnv,
        workspaces: Vec<Workspace>,
        agents: Option<&Value>,
        in_flight: Vec<String>,
    ) -> Self {
        let file = env.file();
        let enabled = env.sync.enabled();
        let sync = if enabled {
            env.sync.projects()
        } else {
            Vec::new()
        };
        let ranked = rank_todo_projects(
            &file,
            workspaces,
            agents,
            sync.iter()
                .flat_map(|project| project.keys.iter().chain(project.cloud_key.iter())),
            todos::now_ms(),
        );
        Self {
            file,
            ranked,
            sync,
            in_flight,
            enabled,
        }
    }

    /// The key a project id names, searched in the lists, in the sync links (any directory of a
    /// synced project resolves, so an id from before the list was re-ranked still works) and in
    /// the projects of the requests still waiting.
    fn resolve(&self, id: &str) -> Option<String> {
        let ranked = self.ranked.iter().map(|project| project.key.as_str());
        let stored = self
            .file
            .projects
            .keys()
            .chain(self.file.history.keys())
            .map(String::as_str);
        let synced = self
            .sync
            .iter()
            .flat_map(|project| project.keys.iter().chain(project.cloud_key.iter()))
            .map(String::as_str);
        let waiting = self.in_flight.iter().map(String::as_str);
        ranked
            .chain(stored)
            .chain(synced)
            .chain(waiting)
            .find(|key| project_id(key) == id)
            .map(str::to_string)
    }
}

fn project_name(key: &str) -> String {
    match cloudkeys::identity_of(key) {
        Some(identity) => todos_view::basename(identity),
        None => crate::project::display_name(key),
    }
}

fn sync_info(status: &service::Status) -> wire::TodoSyncInfo {
    wire::TodoSyncInfo {
        syncing: status.syncing,
        paused: status.paused.clone(),
        helper: status.helper.state.clone(),
        unsynced: status.unsynced as u64,
        last_pull_ms: status.last_pull_ok_ms,
        last_push_ms: status.last_push_ok_ms,
        devices: status
            .devices
            .iter()
            .map(|device| wire::TodoSyncDevice {
                name: device.name.clone(),
                last_sync_ms: device.last_sync_ms,
                this_mac: device.this_mac,
            })
            .collect(),
    }
}

fn projects_of(env: &TodoEnv, world: &World) -> wire::TodoProjects {
    let candidates: Vec<Candidate> = world
        .ranked
        .iter()
        .map(|project| Candidate {
            key: project.key.clone(),
            name: project_name(&project.key),
            pending: project.count,
            history: project.history,
            activity: project.activity_rank,
        })
        .collect();
    let synced: Vec<SyncedProject> = world
        .sync
        .iter()
        .map(|project| SyncedProject {
            identity: project.identity.clone(),
            keys: project.keys.clone(),
            cloud_key: project.cloud_key.clone(),
            macs: project.macs.iter().map(|mac| mac.name.clone()).collect(),
        })
        .collect();
    let (projects, truncated) = todos_view::build_rows(&candidates, &synced);
    wire::TodoProjects {
        rev: rev_of(&env.path),
        mode: if world.enabled { "icloud" } else { "local" }.to_string(),
        sync: world.enabled.then(|| sync_info(&env.sync.status())),
        projects,
        truncated,
    }
}

/// The todos of one project as the phone sees them (docs/specs/ios-todos.md §6.3).
fn list_of(env: &TodoEnv, key: &str, id: &str) -> wire::TodoList {
    // The local phase first: a project that only just appeared has its todos in place.
    env.sync.before_read(key);
    let file = env.file();
    let details = if env.sync.enabled() {
        env.sync.details(key)
    } else {
        ProjectDetails::default()
    };
    let pending_all = file
        .projects
        .get(key)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let history_all = file.history.get(key).map(Vec::as_slice).unwrap_or_default();
    let now_ms = todos::now_ms();
    let pending = pending_all
        .iter()
        .take(TODO_MAX_PENDING)
        .map(|entry| wire::TodoItem {
            id: entry.id.clone(),
            text: entry.text.clone(),
            created_at_ms: entry.created_at_ms,
            agent: entry.agent_kind.clone(),
            auto: false,
            att: entry.attachments.len() as u64,
            by: details
                .created_on
                .get(&entry.id)
                .filter(|device| !device.is_empty())
                .cloned(),
            att_on: details
                .attachments
                .get(&entry.id)
                .map(|hint| wire::TodoAttHint {
                    n: u64::from(hint.count),
                    dev: hint.device.clone(),
                }),
            claimed_by: claimed_by(entry, now_ms),
            reminder_only: entry.reminder_only,
            waiting: entry.waiting().is_some(),
            thread: known_items(&entry.thread),
        })
        .collect();
    // The file keeps the history oldest first; the phone gets the newest first.
    let history = history_all
        .iter()
        .rev()
        .take(TODO_MAX_HISTORY)
        .map(|entry| wire::TodoDone {
            id: entry.id.clone(),
            text: entry.text.clone(),
            created_at_ms: entry.created_at_ms,
            done_at_ms: entry.done_at_ms,
            agent: entry.agent_kind.clone(),
            att: entry.attachments.len() as u64,
            done_on: details
                .done_on
                .get(&entry.id)
                .filter(|origin| !origin.this_mac && !origin.device.is_empty())
                .map(|origin| origin.device.clone()),
            done_by: agent_of(entry.done_by.as_ref()),
            thread: known_items(&entry.thread),
        })
        .collect();
    wire::TodoList {
        id: id.to_string(),
        found: true,
        rev: rev_of(&env.path),
        name: project_name(key),
        // The ⚡ flag is retired: telling phones it means nothing here hides their toggle.
        can_auto: false,
        pending,
        pending_total: pending_all.len() as u64,
        history,
        history_total: history_all.len() as u64,
    }
}

/// The Agent family behind `actor`, `None` for a person or no one.
fn agent_of(actor: Option<&todos::Actor>) -> Option<String> {
    match actor {
        Some(todos::Actor::Agent { agent_kind, .. }) => Some(agent_kind.clone()),
        _ => None,
    }
}

/// The Agent family that holds the todo while its claim has not run out. A reminder for the person shows no
/// claim, as in the window.
fn claimed_by(entry: &todos::TodoEntry, now_ms: u64) -> Option<String> {
    if entry.reminder_only {
        return None;
    }
    agent_of(entry.live_claim(now_ms).map(|claim| &claim.by))
}

/// How many entries of a thread a phone can show: the kinds this build does not know are left out.
fn known_items(thread: &[todos::ThreadItem]) -> u64 {
    thread
        .iter()
        .filter(|item| !matches!(item.body, todos::ThreadBody::Unknown(_)))
        .count() as u64
}

fn entry_of(item: &todos::ThreadItem) -> Option<wire::TodoThreadEntry> {
    let (human, by) = match &item.by {
        todos::Actor::Human => (true, None),
        todos::Actor::Agent { agent_kind, .. } => (false, Some(agent_kind.clone())),
    };
    let base = wire::TodoThreadEntry {
        id: item.id.clone(),
        at_ms: item.at_ms,
        human,
        by,
        kind: String::new(),
        text: String::new(),
        files: Vec::new(),
        options: Vec::new(),
        answer: None,
    };
    match &item.body {
        todos::ThreadBody::Note(note) => Some(wire::TodoThreadEntry {
            kind: "note".to_string(),
            text: note.text.clone(),
            files: note
                .files
                .iter()
                .map(|file| wire::TodoThreadFile {
                    name: file.name.clone(),
                    size: file.size,
                })
                .collect(),
            ..base
        }),
        todos::ThreadBody::Question(asked) => Some(wire::TodoThreadEntry {
            kind: "question".to_string(),
            text: asked.question.clone(),
            options: asked
                .options
                .iter()
                .map(|option| wire::TodoThreadOption {
                    text: option.text.clone(),
                    recommended: option.recommended,
                })
                .collect(),
            answer: asked.answer.as_ref().map(|answer| wire::TodoThreadAnswer {
                at_ms: answer.at_ms,
                human: matches!(answer.by, todos::Actor::Human),
                by: agent_of(Some(&answer.by)),
                selected: answer.selected.clone(),
                text: answer.text.clone(),
            }),
            ..base
        }),
        todos::ThreadBody::Unknown(_) => None,
    }
}

/// One todo by its id alone, with its thread: what a link in a message opens (docs/specs/todo-collaboration.md
/// 6.3). A todo that is not on this Mac comes back as `found: false`.
fn detail_of(env: &TodoEnv, todo_id: &str) -> wire::TodoDetail {
    let file = env.file();
    let rev = rev_of(&env.path);
    let Some(found) = file.locate(todo_id) else {
        return wire::TodoDetail::missing(todo_id, rev);
    };
    let now_ms = todos::now_ms();
    let state = crate::ios::message_refs::state_word(found.state(now_ms)).to_string();
    let project = wire::TodoDetailProject {
        id: project_id(found.project()),
        name: project_name(found.project()),
    };
    let mut detail = wire::TodoDetail::missing(todo_id, rev);
    detail.found = true;
    detail.state = state;
    detail.project = Some(project);
    match &found {
        todos::Located::Pending { entry, .. } => {
            detail.text = entry.text.clone();
            detail.created_at_ms = entry.created_at_ms;
            detail.agent = entry.agent_kind.clone();
            detail.att = entry.attachments.len() as u64;
            detail.claimed_by = claimed_by(entry, now_ms);
            detail.claim_until_ms = entry
                .live_claim(now_ms)
                .filter(|_| !entry.reminder_only)
                .map_or(0, |claim| claim.lease_until_ms);
            detail.reminder_only = entry.reminder_only;
            detail.thread = entry.thread.iter().filter_map(entry_of).collect();
        }
        todos::Located::Done { entry, .. } => {
            detail.text = entry.text.clone();
            detail.created_at_ms = entry.created_at_ms;
            detail.agent = entry.agent_kind.clone();
            detail.att = entry.attachments.len() as u64;
            detail.done_at_ms = entry.done_at_ms;
            detail.done_by = agent_of(entry.done_by.as_ref());
            detail.thread = entry.thread.iter().filter_map(entry_of).collect();
        }
    }
    detail.thread_total = detail.thread.len() as u64;
    detail
}

fn list_by_id(env: &TodoEnv, world: &World, id: &str) -> wire::TodoList {
    match world.resolve(id) {
        Some(key) => list_of(env, &key, id),
        None => wire::TodoList::missing(id, rev_of(&env.path)),
    }
}

/// Applies one validated write (docs/specs/ios-todos.md §6.4) and reads the project back.
fn apply_op(env: &TodoEnv, world: &World, op: &wire::TodoOp) -> TodoApplied {
    let Some(key) = world.resolve(&op.id) else {
        return TodoApplied::refused("notFound", "unknownProject", None);
    };
    let (path, lock) = (env.path.as_path(), env.lock.as_path());
    let todo_id = op.todo_id.as_deref().unwrap_or_default();
    let text = op.text.as_deref().unwrap_or_default();
    let mut created = None;
    let outcome: Result<(), (&'static str, &'static str)> = match op.op.as_str() {
        "add" => {
            // An older phone may still send the retired ⚡ flag: it adds an ordinary todo.
            match todos::add_at(path, lock, &key, text) {
                Ok(entry) => {
                    created = Some(entry.id);
                    Ok(())
                }
                Err(AddError::EmptyInput) => Err(("rejected", "empty")),
                Err(_) => Err(("failed", "persist")),
            }
        }
        "edit" => match todos::set_text_at(path, lock, &key, todo_id, text) {
            Some(_) => Ok(()),
            None => Err(("notFound", "notFound")),
        },
        "complete" => {
            let ids = [todo_id.to_string()];
            // The phone's checkbox: a person ticked it off.
            let completion = todos::Completion::checked();
            if todos::take_as_at(path, lock, &key, &ids, env.history_limit, &completion).is_empty()
            {
                Err(("notFound", "notFound"))
            } else {
                Ok(())
            }
        }
        "restore" => {
            if todos::restore_at(path, lock, &key, todo_id) {
                Ok(())
            } else {
                Err(("notFound", "notFound"))
            }
        }
        "remove" => match todos::remove_checked_at(path, lock, &key, todo_id) {
            Ok(true) => Ok(()),
            Ok(false) => Err(("notFound", "notFound")),
            Err(_) => Err(("failed", "persist")),
        },
        "reorder" => {
            let order = op.order.as_deref().unwrap_or_default();
            // `false` means the order did not change, which is fine.
            todos::reorder_at(path, lock, &key, order);
            Ok(())
        }
        "note" => {
            // The phone attaches no files, so the working directory is never read.
            let written = todos::write_note_at(
                path,
                lock,
                &key,
                todo_id,
                &todos::Actor::Human,
                text,
                &[],
                Path::new(""),
                todos::now_ms(),
            );
            match written {
                Ok(_) => Ok(()),
                Err(todos::ThreadError::NotFound) => Err(("notFound", "notFound")),
                Err(todos::ThreadError::Empty) => Err(("rejected", "empty")),
                Err(todos::ThreadError::TooLong { .. }) => Err(("rejected", "tooLong")),
                Err(todos::ThreadError::Full { .. }) => Err(("rejected", "threadFull")),
                Err(todos::ThreadError::Persist) => Err(("failed", "persist")),
                Err(_) => Err(("rejected", "invalid")),
            }
        }
        "release" => {
            // A person may always let go of an Agent's claim; nothing to let go of is fine too.
            match todos::release_at(
                path,
                lock,
                &key,
                todo_id,
                &todos::Actor::Human,
                todos::now_ms(),
            ) {
                Ok(_) => Ok(()),
                Err(todos::ReleaseError::NotFound) => Err(("notFound", "notFound")),
                Err(todos::ReleaseError::HeldByOther(_)) => Err(("rejected", "held")),
                Err(todos::ReleaseError::Persist) => Err(("failed", "persist")),
            }
        }
        "remind" => {
            let on = op.on.unwrap_or(false);
            match todos::set_reminder_only_at(path, lock, &key, todo_id, on) {
                // `false` means it already was as asked, which is fine.
                Ok(_) => Ok(()),
                Err(todos::ReminderError::NotFound) => Err(("notFound", "notFound")),
                Err(todos::ReminderError::Persist) => Err(("failed", "persist")),
            }
        }
        _ => Err(("rejected", "unsupported")),
    };
    // Also after a refusal: the phone catches up with where things stand.
    let list = Some(list_of(env, &key, &op.id));
    match outcome {
        Ok(()) => TodoApplied::ok(created, list),
        Err((status, reason)) => TodoApplied::refused(status, reason, list),
    }
}

// ---------------------------------------------------------------- daemon entry points

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, fallback: T) -> T {
    tokio::task::spawn_blocking(work).await.unwrap_or(fallback)
}

pub(super) async fn projects(state: &Arc<ServerState>) -> wire::TodoProjects {
    let agents = state.agents.snapshot();
    let in_flight = state.registry.in_flight_projects();
    blocking(
        move || {
            let env = TodoEnv::production();
            let world = World::gather(
                &env,
                crate::agents::workspaces::list(),
                Some(&agents),
                in_flight,
            );
            projects_of(&env, &world)
        },
        wire::TodoProjects::empty(),
    )
    .await
}

pub(super) async fn list(state: &Arc<ServerState>, id: &str) -> wire::TodoList {
    let agents = state.agents.snapshot();
    let in_flight = state.registry.in_flight_projects();
    let id = id.to_string();
    let fallback = wire::TodoList::missing(&id, 0);
    blocking(
        move || {
            let env = TodoEnv::production();
            let world = World::gather(
                &env,
                crate::agents::workspaces::list(),
                Some(&agents),
                in_flight,
            );
            list_by_id(&env, &world, &id)
        },
        fallback,
    )
    .await
}

pub(super) async fn detail(todo_id: &str) -> wire::TodoDetail {
    let todo_id = todo_id.to_string();
    let fallback = wire::TodoDetail::missing(&todo_id, 0);
    blocking(
        move || detail_of(&TodoEnv::production(), &todo_id),
        fallback,
    )
    .await
}

pub(super) async fn apply(state: &Arc<ServerState>, op: &wire::TodoOp) -> TodoApplied {
    let agents = state.agents.snapshot();
    let in_flight = state.registry.in_flight_projects();
    let op = op.clone();
    blocking(
        move || {
            let env = TodoEnv::production();
            let world = World::gather(
                &env,
                crate::agents::workspaces::list(),
                Some(&agents),
                in_flight,
            );
            apply_op(&env, &world, &op)
        },
        TodoApplied::refused("failed", "persist", None),
    )
    .await
}

/// The signature the gateway polls while a phone watches.
pub(super) fn rev() -> u64 {
    rev_of(&todos::todos_file())
}

static REFRESHING: AtomicBool = AtomicBool::new(false);

/// A phone looks at the todos: pull what other devices changed when the last pull is old (the
/// window does the same when it opens). One at a time, in the background.
pub(super) fn refresh() {
    if !service::is_enabled() || REFRESHING.swap(true, Ordering::SeqCst) {
        return;
    }
    tokio::task::spawn_blocking(|| {
        struct Done;
        impl Drop for Done {
            fn drop(&mut self) {
                REFRESHING.store(false, Ordering::SeqCst);
            }
        }
        let _done = Done;
        service::refresh_if_stale();
    });
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::todo_sync::service::{DeviceRow, HelperStatus, Origin, SyncProject};

    #[derive(Default, Clone)]
    struct FakeSync {
        enabled: bool,
        projects: Vec<SyncProject>,
        details: HashMap<String, ProjectDetails>,
        reads: Arc<Mutex<Vec<String>>>,
    }

    impl SyncView for FakeSync {
        fn enabled(&self) -> bool {
            self.enabled
        }

        fn status(&self) -> service::Status {
            service::Status {
                supported: true,
                enabled: self.enabled,
                syncing: true,
                device_name: "Studio".into(),
                paused: Some("quota".into()),
                last_pull_ok_ms: 11,
                last_push_ok_ms: 22,
                unsynced: 3,
                todos: 0,
                history: 0,
                devices: vec![
                    DeviceRow {
                        name: "Studio".into(),
                        last_sync_ms: 5,
                        this_mac: true,
                    },
                    DeviceRow {
                        name: "MacBook".into(),
                        last_sync_ms: 4,
                        this_mac: false,
                    },
                ],
                helper: HelperStatus {
                    bundled: false,
                    needs_approval: false,
                    installation_error: None,
                    state: "running".into(),
                    version: None,
                    environment: None,
                    problem: None,
                    installed: true,
                },
                last_tick: None,
                newer_state: false,
            }
        }

        fn projects(&self) -> Vec<SyncProject> {
            self.projects.clone()
        }

        fn before_read(&self, key: &str) {
            self.reads.lock().unwrap().push(key.to_string());
        }

        fn details(&self, key: &str) -> ProjectDetails {
            self.details.get(key).cloned().unwrap_or_default()
        }
    }

    struct Setup {
        _dir: tempfile::TempDir,
        env: TodoEnv,
        reads: Arc<Mutex<Vec<String>>>,
    }

    fn setup(sync: FakeSync) -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let reads = sync.reads.clone();
        let env = TodoEnv {
            path: dir.path().join("todos.json"),
            lock: dir.path().join("todos.lock"),
            history_limit: 100,
            sync: Box::new(sync),
        };
        Setup {
            _dir: dir,
            env,
            reads,
        }
    }

    impl Setup {
        fn add(&self, key: &str, text: &str) -> String {
            todos::add_at(&self.env.path, &self.env.lock, key, text)
                .unwrap()
                .id
        }

        fn finish(&self, key: &str, id: &str) {
            let taken = todos::take_at(
                &self.env.path,
                &self.env.lock,
                key,
                &[id.to_string()],
                self.env.history_limit,
            );
            assert_eq!(taken.len(), 1);
        }

        fn world(&self) -> World {
            World::gather(&self.env, Vec::new(), None, Vec::new())
        }

        fn world_with(&self, workspaces: Vec<Workspace>) -> World {
            World::gather(&self.env, workspaces, None, Vec::new())
        }

        /// A world in which these projects have a request waiting for an answer.
        fn world_in_flight(&self, projects: &[&str]) -> World {
            let waiting = projects.iter().map(|key| key.to_string()).collect();
            World::gather(&self.env, Vec::new(), None, waiting)
        }

        fn projects(&self) -> wire::TodoProjects {
            projects_of(&self.env, &self.world())
        }

        fn list(&self, key: &str) -> wire::TodoList {
            list_by_id(&self.env, &self.world(), &project_id(key))
        }

        fn apply(&self, key: &str, op: wire::TodoOp) -> TodoApplied {
            apply_op(
                &self.env,
                &self.world(),
                &wire::TodoOp {
                    id: project_id(key),
                    ..op
                },
            )
        }
    }

    fn op(kind: &str) -> wire::TodoOp {
        wire::TodoOp {
            client_msg_id: "m".into(),
            id: String::new(),
            op: kind.into(),
            todo_id: None,
            text: None,
            auto: None,
            order: None,
            on: None,
        }
    }

    fn workspace(path: &str) -> Workspace {
        Workspace {
            path: path.into(),
            label: path.into(),
            last_used_at: 1,
            agents: Vec::new(),
            pinned: false,
            hidden: false,
        }
    }

    fn synced(identity: &str, keys: &[&str], cloud: Option<&str>) -> SyncProject {
        SyncProject {
            identity: identity.into(),
            keys: keys.iter().map(|k| k.to_string()).collect(),
            cloud_key: cloud.map(str::to_string),
            macs: if keys.is_empty() {
                Vec::new()
            } else {
                vec![DeviceRow {
                    name: "Studio".into(),
                    last_sync_ms: 5,
                    this_mac: true,
                }]
            },
        }
    }

    const CLOUD: &str = "icloud:github.com/acme/dotfiles";

    // ------------------------------------------------------------ project list

    #[test]
    fn local_mode_lists_projects_with_todos_then_recent_workspaces() {
        let s = setup(FakeSync::default());
        s.add("/w/app", "one");
        s.add("/w/app", "two");
        s.add("/w/blog", "three");
        let world = s.world_with(vec![workspace("/w/idle")]);
        let list = projects_of(&s.env, &world);
        assert_eq!(list.mode, "local");
        assert!(list.sync.is_none());
        assert!(!list.truncated);
        let summary: Vec<_> = list
            .projects
            .iter()
            .map(|p| {
                (
                    p.name.as_str(),
                    p.pending,
                    p.section.as_str(),
                    p.scope.as_str(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("app", 2, "withTodos", "local"),
                ("blog", 1, "withTodos", "local"),
                ("idle", 0, "recent", "local"),
            ]
        );
        assert_ne!(list.rev, 0, "the store has a signature once it exists");
    }

    #[test]
    fn a_project_with_only_history_and_no_workspace_is_not_listed_like_the_window() {
        let s = setup(FakeSync::default());
        let id = s.add("/w/app", "one");
        s.finish("/w/app", &id);
        assert!(s.projects().projects.is_empty());
        // …but a workspace brings it back with its history count.
        let world = s.world_with(vec![workspace("/w/app")]);
        let list = projects_of(&s.env, &world);
        assert_eq!(list.projects.len(), 1);
        assert_eq!((list.projects[0].pending, list.projects[0].history), (0, 1));
        assert_eq!(list.projects[0].section, "withTodos");
    }

    #[test]
    fn an_empty_store_has_no_projects_and_signature_zero() {
        let s = setup(FakeSync::default());
        let list = s.projects();
        assert!(list.projects.is_empty());
        assert_eq!(list.rev, 0);
    }

    #[test]
    fn icloud_mode_reports_the_sync_facts_and_merges_directories_of_a_repository() {
        let sync = FakeSync {
            enabled: true,
            projects: vec![
                synced("github.com/acme/app", &["/w/app", "/w/app-wt"], None),
                synced("github.com/acme/dotfiles", &[], Some(CLOUD)),
            ],
            ..FakeSync::default()
        };
        let s = setup(sync);
        s.add("/w/app", "one");
        s.add("/w/app-wt", "one");
        s.add("/w/notes", "local only");
        s.add(CLOUD, "from the cloud");
        let list = s.projects();
        assert_eq!(list.mode, "icloud");
        let info = list.sync.expect("sync facts");
        assert!(info.syncing);
        assert_eq!(info.paused.as_deref(), Some("quota"));
        assert_eq!(info.helper, "running");
        assert_eq!(
            (info.unsynced, info.last_pull_ms, info.last_push_ms),
            (3, 11, 22)
        );
        assert_eq!(
            info.devices
                .iter()
                .map(|d| (d.name.as_str(), d.this_mac))
                .collect::<Vec<_>>(),
            [("Studio", true), ("MacBook", false)]
        );
        let rows: Vec<_> = list
            .projects
            .iter()
            .map(|p| (p.name.as_str(), p.scope.as_str(), p.section.as_str()))
            .collect();
        assert_eq!(rows.len(), 3, "{rows:?}");
        assert!(rows.contains(&("app", "synced", "synced")));
        assert!(rows.contains(&("dotfiles", "cloudOnly", "synced")));
        assert!(rows.contains(&("notes", "localOnly", "localOnly")));
        let app = list.projects.iter().find(|p| p.name == "app").unwrap();
        assert_eq!(app.repo.as_deref(), Some("github.com/acme/app"));
        assert_eq!(app.macs, ["Studio"]);
    }

    #[test]
    fn a_finished_cloud_project_still_has_a_row_with_its_history_count() {
        let sync = FakeSync {
            enabled: true,
            projects: vec![synced("github.com/acme/dotfiles", &[], Some(CLOUD))],
            ..FakeSync::default()
        };
        let s = setup(sync);
        let id = s.add(CLOUD, "one");
        s.finish(CLOUD, &id);
        let list = s.projects();
        assert_eq!(list.projects.len(), 1);
        let row = &list.projects[0];
        assert_eq!(
            (row.section.as_str(), row.pending, row.history),
            ("synced", 0, 1)
        );
        assert_eq!(row.id, project_id(CLOUD));
    }

    #[test]
    fn a_finished_synced_project_stays_in_synced() {
        let s = setup(FakeSync {
            enabled: true,
            projects: vec![synced("github.com/acme/app", &["/w/app"], None)],
            ..FakeSync::default()
        });
        let id = s.add("/w/app", "one");
        let before = s.projects();
        assert_eq!(before.projects[0].section, "synced");
        s.finish("/w/app", &id);
        let after = s.projects();
        assert_eq!(after.projects.len(), 1);
        let row = &after.projects[0];
        assert_eq!(row.id, before.projects[0].id);
        assert_eq!(row.section, "synced");
        assert_eq!(row.scope, "synced");
        assert_eq!((row.pending, row.history), (0, 1));
    }

    #[test]
    fn sync_enabled_with_nothing_synced_falls_back_to_the_local_rows() {
        let s = setup(FakeSync {
            enabled: true,
            ..FakeSync::default()
        });
        s.add("/w/app", "one");
        let list = s.projects();
        assert_eq!(list.mode, "icloud");
        assert_eq!(list.projects[0].scope, "local");
    }

    // ------------------------------------------------------------ reading a project

    #[test]
    fn a_list_has_the_queue_in_order_and_the_history_newest_first() {
        let s = setup(FakeSync::default());
        let a = s.add("/w/app", "first");
        s.add("/w/app", "second");
        let c = s.add("/w/app", "third");
        s.finish("/w/app", &a);
        s.finish("/w/app", &c);
        let list = s.list("/w/app");
        assert!(list.found);
        assert_eq!(list.name, "app");
        assert!(!list.can_auto, "the ⚡ flag is retired");
        assert_eq!(
            list.pending
                .iter()
                .map(|t| t.text.as_str())
                .collect::<Vec<_>>(),
            ["second"]
        );
        assert_eq!(list.pending_total, 1);
        assert_eq!(
            list.history
                .iter()
                .map(|t| t.text.as_str())
                .collect::<Vec<_>>(),
            ["third", "first"]
        );
        assert_eq!(list.history_total, 2);
        assert_ne!(list.rev, 0);
    }

    #[test]
    fn reading_runs_the_local_phase_for_the_project_first() {
        let s = setup(FakeSync::default());
        s.add("/w/app", "one");
        s.list("/w/app");
        assert_eq!(*s.reads.lock().unwrap(), ["/w/app"]);
    }

    #[test]
    fn an_unknown_id_is_not_found() {
        let s = setup(FakeSync::default());
        s.add("/w/app", "one");
        let list = s.list("/w/other");
        assert!(!list.found);
        assert!(list.pending.is_empty());
        assert!(s.reads.lock().unwrap().is_empty(), "nothing to materialize");
    }

    #[test]
    fn any_directory_of_a_synced_project_resolves() {
        let s = setup(FakeSync {
            enabled: true,
            projects: vec![synced(
                "github.com/acme/app",
                &["/w/app", "/w/app-wt"],
                None,
            )],
            ..FakeSync::default()
        });
        s.add("/w/app", "one");
        assert!(s.list("/w/app-wt").found, "a replica without todos yet");
        assert!(s.list("/w/app").found);
    }

    #[test]
    fn origins_come_from_the_sync_details() {
        let mut details = ProjectDetails::default();
        let mut sync = FakeSync {
            enabled: true,
            projects: vec![synced("github.com/acme/app", &["/w/app"], None)],
            ..FakeSync::default()
        };
        let s0 = setup(FakeSync::default());
        let a = s0.add("/w/app", "made elsewhere");
        let b = s0.add("/w/app", "files elsewhere");
        let c = s0.add("/w/app", "done elsewhere");
        s0.finish("/w/app", &c);
        details.created_on.insert(a.clone(), "MacBook".into());
        details.attachments.insert(
            b.clone(),
            service::AttachmentHint {
                count: 2,
                device: "MacBook".into(),
            },
        );
        details.done_on.insert(
            c.clone(),
            Origin {
                device: "MacBook".into(),
                this_mac: false,
            },
        );
        sync.details.insert("/w/app".into(), details);
        // Same store, now read through a sync view that knows the origins.
        let env = TodoEnv {
            path: s0.env.path.clone(),
            lock: s0.env.lock.clone(),
            history_limit: 100,
            sync: Box::new(sync),
        };
        let world = World::gather(&env, Vec::new(), None, Vec::new());
        let list = list_by_id(&env, &world, &project_id("/w/app"));
        assert_eq!(list.pending[0].by.as_deref(), Some("MacBook"));
        assert_eq!(
            list.pending[1]
                .att_on
                .as_ref()
                .map(|h| (h.n, h.dev.as_str())),
            Some((2, "MacBook"))
        );
        assert_eq!(list.history[0].done_on.as_deref(), Some("MacBook"));
    }

    #[test]
    fn no_project_offers_the_retired_auto_run_flag() {
        let s = setup(FakeSync {
            enabled: true,
            projects: vec![synced("github.com/acme/dotfiles", &[], Some(CLOUD))],
            ..FakeSync::default()
        });
        s.add(CLOUD, "one");
        s.add("/w/app", "two");
        let cloud = s.list(CLOUD);
        assert_eq!(cloud.name, "dotfiles");
        assert!(!cloud.can_auto);
        // A directory project does not either: phones that still have the toggle hide it.
        let local = s.list("/w/app");
        assert!(!local.can_auto);
        assert!(local.pending.iter().all(|t| !t.auto));
    }

    #[test]
    fn lists_are_capped_and_keep_their_totals() {
        let s = setup(FakeSync::default());
        for i in 0..TODO_MAX_PENDING + 5 {
            s.add("/w/app", &format!("todo {i}"));
        }
        let list = s.list("/w/app");
        assert_eq!(list.pending.len(), TODO_MAX_PENDING);
        assert_eq!(list.pending_total, (TODO_MAX_PENDING + 5) as u64);
        assert_eq!(
            list.pending[0].text, "todo 0",
            "the head of the queue is kept"
        );

        let finished: Vec<String> = todos::list_at(&s.env.path, "/w/app")
            .iter()
            .take(TODO_MAX_HISTORY + 7)
            .map(|entry| entry.id.clone())
            .collect();
        todos::take_at(&s.env.path, &s.env.lock, "/w/app", &finished, 1000);
        let list = s.list("/w/app");
        assert_eq!(
            list.pending.len(),
            TODO_MAX_PENDING + 5 - (TODO_MAX_HISTORY + 7)
        );
        assert_eq!(list.history.len(), TODO_MAX_HISTORY);
        assert_eq!(list.history_total, (TODO_MAX_HISTORY + 7) as u64);
    }

    // ------------------------------------------------------------ writing

    #[test]
    fn add_appends_to_the_queue_and_returns_the_new_id() {
        let s = setup(FakeSync::default());
        s.add("/w/app", "one");
        let result = s.apply(
            "/w/app",
            wire::TodoOp {
                text: Some("two".into()),
                ..op("add")
            },
        );
        assert_eq!(result.status, "ok");
        let id = result.todo_id.expect("the new todo's id");
        let list = result.list.expect("the project afterwards");
        assert_eq!(
            list.pending
                .iter()
                .map(|t| t.text.as_str())
                .collect::<Vec<_>>(),
            ["one", "two"]
        );
        assert_eq!(list.pending[1].id, id);
        assert!(!list.pending[1].auto);
    }

    #[test]
    fn add_from_an_older_phone_ignores_the_retired_auto_run_flag() {
        let s = setup(FakeSync {
            enabled: true,
            projects: vec![synced("github.com/acme/dotfiles", &[], Some(CLOUD))],
            ..FakeSync::default()
        });
        for project in ["/w/app", CLOUD] {
            s.add(project, "x");
            let added = s.apply(
                project,
                wire::TodoOp {
                    text: Some("go".into()),
                    auto: Some(true),
                    ..op("add")
                },
            );
            assert_eq!(added.status, "ok", "{project}");
            let list = added.list.unwrap();
            assert_eq!(list.pending.len(), 2, "{project}");
            assert!(list.pending.iter().all(|t| !t.auto), "{project}");
        }
    }

    #[test]
    fn add_to_a_project_that_has_no_todos_yet_works_when_a_workspace_lists_it() {
        let s = setup(FakeSync::default());
        let world = s.world_with(vec![workspace("/w/fresh")]);
        let result = apply_op(
            &s.env,
            &world,
            &wire::TodoOp {
                id: project_id("/w/fresh"),
                text: Some("first".into()),
                ..op("add")
            },
        );
        assert_eq!(result.status, "ok");
        assert_eq!(result.list.unwrap().pending.len(), 1);
    }

    // The request-page "add todo" (docs/specs/todo-quick-add.md D14): the project of a request that
    // is still waiting resolves even though no list knows it.

    fn add_op(key: &str, text: &str) -> wire::TodoOp {
        wire::TodoOp {
            id: project_id(key),
            text: Some(text.into()),
            ..op("add")
        }
    }

    #[test]
    fn add_to_the_project_of_a_waiting_request_that_no_list_knows() {
        let s = setup(FakeSync::default());
        // Nothing about /w/blocked is stored, ranked, hidden or synced: only its request is waiting.
        let refused = apply_op(&s.env, &s.world(), &add_op("/w/blocked", "note"));
        assert_eq!(
            (refused.status, refused.reason.as_deref()),
            ("notFound", Some("unknownProject")),
            "without the waiting request the id is unknown, as before"
        );
        assert!(todos::list_at(&s.env.path, "/w/blocked").is_empty());

        let world = s.world_in_flight(&["/w/blocked"]);
        let added = apply_op(&s.env, &world, &add_op("/w/blocked", "note"));
        assert_eq!(added.status, "ok");
        let list = added.list.expect("the project afterwards");
        assert_eq!(list.name, "blocked");
        assert_eq!(
            list.pending
                .iter()
                .map(|t| t.text.as_str())
                .collect::<Vec<_>>(),
            ["note"]
        );
        // It landed in the same store, under the same key, the popup writes to.
        let stored = todos::list_at(&s.env.path, "/w/blocked");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].text, "note");
        assert_eq!(stored[0].id, added.todo_id.expect("the new todo's id"));
    }

    #[test]
    fn a_hidden_workspace_resolves_while_its_request_waits() {
        let s = setup(FakeSync::default());
        let mut hidden = workspace("/w/hidden");
        hidden.hidden = true;
        let off_list = World::gather(&s.env, vec![hidden.clone()], None, Vec::new());
        let refused = apply_op(&s.env, &off_list, &add_op("/w/hidden", "note"));
        assert_eq!(refused.reason.as_deref(), Some("unknownProject"));

        let waiting = World::gather(&s.env, vec![hidden], None, vec!["/w/hidden".to_string()]);
        let added = apply_op(&s.env, &waiting, &add_op("/w/hidden", "note"));
        assert_eq!(added.status, "ok");
        assert_eq!(todos::list_at(&s.env.path, "/w/hidden").len(), 1);
    }

    #[test]
    fn a_waiting_request_does_not_add_a_row_to_the_project_list() {
        let s = setup(FakeSync::default());
        s.add("/w/app", "one");
        let world = s.world_in_flight(&["/w/blocked", "/w/app"]);
        let list = projects_of(&s.env, &world);
        assert_eq!(
            list.projects.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["app"],
            "the list is what the desktop sidebar shows; the waiting request only makes ids resolve"
        );
    }

    #[test]
    fn the_todos_of_a_waiting_requests_project_can_be_read() {
        let s = setup(FakeSync::default());
        s.add("/w/blocked", "already queued");
        let world = s.world_in_flight(&["/w/blocked"]);
        let list = list_by_id(&s.env, &world, &project_id("/w/blocked"));
        assert!(list.found);
        assert_eq!(list.pending.len(), 1);
        // A project with no todos at all reads as an empty, found queue.
        let empty = list_by_id(
            &s.env,
            &s.world_in_flight(&["/w/fresh"]),
            &project_id("/w/fresh"),
        );
        assert!(empty.found);
        assert!(empty.pending.is_empty());
    }

    #[test]
    fn edit_changes_the_text_and_keeps_the_rest() {
        let s = setup(FakeSync::default());
        let id = s.add("/w/app", "old");
        let result = s.apply(
            "/w/app",
            wire::TodoOp {
                todo_id: Some(id.clone()),
                text: Some("new".into()),
                ..op("edit")
            },
        );
        assert_eq!(result.status, "ok");
        let item = &result.list.unwrap().pending[0];
        assert_eq!((item.id.as_str(), item.text.as_str()), (id.as_str(), "new"));
    }

    #[test]
    fn complete_moves_the_todo_into_the_history_and_restore_brings_it_back_to_the_end() {
        let s = setup(FakeSync::default());
        let a = s.add("/w/app", "a");
        s.add("/w/app", "b");
        let done = s.apply(
            "/w/app",
            wire::TodoOp {
                todo_id: Some(a.clone()),
                ..op("complete")
            },
        );
        assert_eq!(done.status, "ok");
        let list = done.list.unwrap();
        assert_eq!(list.pending.len(), 1);
        assert_eq!(list.history[0].id, a);
        let back = s.apply(
            "/w/app",
            wire::TodoOp {
                todo_id: Some(a.clone()),
                ..op("restore")
            },
        );
        assert_eq!(back.status, "ok");
        let list = back.list.unwrap();
        assert_eq!(
            list.pending
                .iter()
                .map(|t| t.text.as_str())
                .collect::<Vec<_>>(),
            ["b", "a"]
        );
        assert!(list.history.is_empty());
    }

    #[test]
    fn complete_honors_the_history_limit_setting() {
        let mut s = setup(FakeSync::default());
        s.env.history_limit = 0;
        let a = s.add("/w/app", "a");
        let done = s.apply(
            "/w/app",
            wire::TodoOp {
                todo_id: Some(a),
                ..op("complete")
            },
        );
        assert_eq!(done.status, "ok");
        let list = done.list.unwrap();
        assert!(list.pending.is_empty());
        assert!(
            list.history.is_empty(),
            "limit 0 records nothing, like the window"
        );
    }

    #[test]
    fn remove_drops_the_todo_without_a_history_entry() {
        let s = setup(FakeSync::default());
        let a = s.add("/w/app", "a");
        let result = s.apply(
            "/w/app",
            wire::TodoOp {
                todo_id: Some(a),
                ..op("remove")
            },
        );
        assert_eq!(result.status, "ok");
        let list = result.list.unwrap();
        assert!(list.pending.is_empty() && list.history.is_empty());
    }

    #[test]
    fn reorder_follows_the_given_order_and_keeps_the_ones_it_forgot() {
        let s = setup(FakeSync::default());
        let a = s.add("/w/app", "a");
        let b = s.add("/w/app", "b");
        let c = s.add("/w/app", "c");
        let result = s.apply(
            "/w/app",
            wire::TodoOp {
                order: Some(vec![c.clone(), "ghost".into(), a.clone()]),
                ..op("reorder")
            },
        );
        assert_eq!(result.status, "ok");
        let ids: Vec<_> = result
            .list
            .unwrap()
            .pending
            .iter()
            .map(|t| t.id.clone())
            .collect();
        assert_eq!(ids, [c, a, b]);
    }

    #[test]
    fn the_retired_auto_operation_is_refused_for_every_project() {
        let s = setup(FakeSync {
            enabled: true,
            projects: vec![synced("github.com/acme/dotfiles", &[], Some(CLOUD))],
            ..FakeSync::default()
        });
        for project in ["/w/app", CLOUD] {
            let a = s.add(project, "a");
            let refused = s.apply(
                project,
                wire::TodoOp {
                    todo_id: Some(a),
                    auto: Some(true),
                    ..op("auto")
                },
            );
            assert_eq!(
                (refused.status, refused.reason.as_deref()),
                ("rejected", Some("unsupported")),
                "{project}"
            );
            assert!(!refused.list.unwrap().pending[0].auto, "{project}");
        }
    }

    #[test]
    fn a_write_to_something_that_is_gone_says_so_and_shows_where_things_stand() {
        let s = setup(FakeSync::default());
        s.add("/w/app", "a");
        for kind in ["edit", "complete", "restore", "remove"] {
            let result = s.apply(
                "/w/app",
                wire::TodoOp {
                    todo_id: Some("ghost".into()),
                    text: Some("x".into()),
                    auto: Some(true),
                    ..op(kind)
                },
            );
            assert_eq!(
                (result.status, result.reason.as_deref()),
                ("notFound", Some("notFound")),
                "{kind}"
            );
            assert_eq!(result.list.expect("the list").pending.len(), 1, "{kind}");
        }
        let unknown = apply_op(
            &s.env,
            &s.world(),
            &wire::TodoOp {
                id: "feedfacefeedface".into(),
                text: Some("x".into()),
                ..op("add")
            },
        );
        assert_eq!(
            (unknown.status, unknown.reason.as_deref()),
            ("notFound", Some("unknownProject"))
        );
        assert!(unknown.list.is_none());
    }

    #[test]
    fn an_unknown_operation_is_refused() {
        let s = setup(FakeSync::default());
        s.add("/w/app", "a");
        let result = s.apply("/w/app", op("explode"));
        assert_eq!(
            (result.status, result.reason.as_deref()),
            ("rejected", Some("unsupported"))
        );
    }

    // ------------------------------------------------------------ collaboration

    fn agent(kind: &str) -> todos::Actor {
        todos::Actor::Agent {
            agent_kind: kind.into(),
            session_id: Some("s1".into()),
        }
    }

    impl Setup {
        fn claim(&self, key: &str, id: &str, kind: &str) {
            todos::claim_at(
                &self.env.path,
                &self.env.lock,
                key,
                id,
                &agent(kind),
                todos::now_ms(),
                3_600_000,
            )
            .unwrap();
        }

        fn ask(&self, key: &str, id: &str, kind: &str, question: &str) {
            todos::ask_at(
                &self.env.path,
                &self.env.lock,
                key,
                id,
                &agent(kind),
                question,
                &[todos::AskedOption::new("JSON", true)],
                todos::now_ms(),
            )
            .unwrap();
        }

        fn note(&self, key: &str, id: &str, text: &str) {
            todos::write_note_at(
                &self.env.path,
                &self.env.lock,
                key,
                id,
                &todos::Actor::Human,
                text,
                &[],
                Path::new(""),
                todos::now_ms(),
            )
            .unwrap();
        }
    }

    #[test]
    fn the_list_tells_who_is_on_a_todo_what_waits_for_the_person_and_how_much_was_written() {
        let s = setup(FakeSync::default());
        let plain = s.add("/w/app", "plain");
        let claimed = s.add("/w/app", "claimed");
        let reminder = s.add("/w/app", "reminder");
        let waiting = s.add("/w/app", "waiting");
        s.claim("/w/app", &claimed, "cursor");
        s.note("/w/app", &claimed, "go ahead");
        todos::set_reminder_only_at(&s.env.path, &s.env.lock, "/w/app", &reminder, true).unwrap();
        s.ask("/w/app", &waiting, "claude", "Which format?");

        let list = s.list("/w/app");
        let by_id = |id: &str| list.pending.iter().find(|item| item.id == id).unwrap();
        let item = by_id(&plain);
        assert_eq!(
            (
                item.claimed_by.as_deref(),
                item.reminder_only,
                item.waiting,
                item.thread
            ),
            (None, false, false, 0)
        );
        let item = by_id(&claimed);
        assert_eq!(item.claimed_by.as_deref(), Some("cursor"));
        assert_eq!(item.thread, 1);
        assert!(by_id(&reminder).reminder_only);
        let item = by_id(&waiting);
        assert!(item.waiting);
        assert_eq!(item.thread, 1);
    }

    #[test]
    fn a_reminder_for_the_person_shows_no_claim_even_when_one_is_still_on_its_record() {
        let s = setup(FakeSync::default());
        let id = s.add("/w/app", "mine");
        s.claim("/w/app", &id, "cursor");
        // Mark it as a reminder behind the claim's back, as a synced device could.
        let mut stored: Value =
            serde_json::from_str(&std::fs::read_to_string(&s.env.path).unwrap()).unwrap();
        stored["projects"]["/w/app"][0]["reminderOnly"] = true.into();
        std::fs::write(&s.env.path, serde_json::to_vec(&stored).unwrap()).unwrap();

        let item = &s.list("/w/app").pending[0];
        assert_eq!(item.claimed_by, None);
        assert!(item.reminder_only);
        let detail = detail_of(&s.env, &id);
        assert_eq!((detail.claimed_by, detail.claim_until_ms), (None, 0));
        assert_eq!(detail.state, "pending");
    }

    #[test]
    fn a_finished_todo_says_which_agent_finished_it_and_keeps_its_thread() {
        let s = setup(FakeSync::default());
        let by_agent = s.add("/w/app", "by agent");
        let by_person = s.add("/w/app", "by person");
        s.note("/w/app", &by_agent, "context");
        let ids = [by_agent.clone()];
        todos::take_as_at(
            &s.env.path,
            &s.env.lock,
            "/w/app",
            &ids,
            100,
            &todos::Completion::by_agent(agent("cursor")),
        );
        let ids = [by_person.clone()];
        todos::take_as_at(
            &s.env.path,
            &s.env.lock,
            "/w/app",
            &ids,
            100,
            &todos::Completion::checked(),
        );
        let list = s.list("/w/app");
        let done = |id: &str| list.history.iter().find(|item| item.id == id).unwrap();
        assert_eq!(done(&by_agent).done_by.as_deref(), Some("cursor"));
        assert_eq!(done(&by_agent).thread, 1);
        assert_eq!(done(&by_person).done_by, None);
    }

    #[test]
    fn a_todo_is_read_by_its_id_alone_with_its_thread_oldest_first() {
        let s = setup(FakeSync::default());
        let id = s.add("/w/app", "Write the spec");
        s.claim("/w/app", &id, "cursor");
        s.note("/w/app", &id, "remember the edge cases");
        s.ask("/w/app", &id, "cursor", "Which format?");

        let detail = detail_of(&s.env, &id);
        assert!(detail.found);
        assert_eq!(detail.todo_id, id);
        assert_eq!(detail.text, "Write the spec");
        assert_eq!(detail.state, "waiting", "a question waits for the person");
        let project = detail.project.as_ref().unwrap();
        assert_eq!(project.id, project_id("/w/app"));
        assert_eq!(project.name, "app");
        assert_eq!(detail.claimed_by.as_deref(), Some("cursor"));
        assert!(detail.claim_until_ms > todos::now_ms());
        assert_eq!(detail.thread_total, 2);
        let kinds: Vec<_> = detail.thread.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(kinds, ["note", "question"]);
        assert!(detail.thread[0].human);
        assert_eq!(detail.thread[0].text, "remember the edge cases");
        assert_eq!(detail.thread[1].by.as_deref(), Some("cursor"));
        assert!(!detail.thread[1].human);
        assert_eq!(detail.thread[1].options[0].text, "JSON");
        assert!(detail.thread[1].options[0].recommended);
        assert!(detail.thread[1].answer.is_none());
        assert_eq!(detail.rev, rev_of(&s.env.path));
    }

    #[test]
    fn a_finished_todo_and_a_missing_one_are_read_by_id_too() {
        let s = setup(FakeSync::default());
        let id = s.add("/w/app", "ship it");
        s.note("/w/app", &id, "done soon");
        let ids = [id.clone()];
        todos::take_as_at(
            &s.env.path,
            &s.env.lock,
            "/w/app",
            &ids,
            100,
            &todos::Completion::by_agent(agent("codex")),
        );
        let done = detail_of(&s.env, &id);
        assert!(done.found);
        assert_eq!(done.state, "done");
        assert_eq!(done.done_by.as_deref(), Some("codex"));
        assert!(done.done_at_ms > 0);
        assert_eq!(done.thread.len(), 1);
        assert_eq!(done.claimed_by, None);

        let gone = detail_of(&s.env, "no-such-todo");
        assert!(!gone.found);
        assert_eq!(gone.state, "gone");
        assert!(gone.project.is_none() && gone.thread.is_empty());
    }

    #[test]
    fn a_question_answered_by_the_person_shows_who_answered() {
        let s = setup(FakeSync::default());
        let id = s.add("/w/app", "x");
        s.ask("/w/app", &id, "claude", "Which format?");
        let item_id = todos::read_checked_at(&s.env.path).unwrap().projects["/w/app"][0].thread[0]
            .id
            .clone();
        todos::answer_at(
            &s.env.path,
            &s.env.lock,
            "/w/app",
            &id,
            &item_id,
            &todos::Actor::Human,
            &todos::Reply {
                selected: vec!["JSON".into()],
                text: Some("and keep it small".into()),
            },
            todos::now_ms(),
        )
        .unwrap();
        let detail = detail_of(&s.env, &id);
        let answer = detail.thread[0].answer.as_ref().unwrap();
        assert!(answer.human);
        assert_eq!(answer.selected, ["JSON"]);
        assert_eq!(answer.text.as_deref(), Some("and keep it small"));
        assert_eq!(detail.state, "pending", "nothing waits any more");
    }

    #[test]
    fn the_phone_writes_a_note_as_the_person() {
        let s = setup(FakeSync::default());
        let id = s.add("/w/app", "x");
        let result = s.apply(
            "/w/app",
            wire::TodoOp {
                todo_id: Some(id.clone()),
                text: Some("from my phone".into()),
                ..op("note")
            },
        );
        assert_eq!(result.status, "ok");
        let detail = detail_of(&s.env, &id);
        assert_eq!(detail.thread.len(), 1);
        assert!(detail.thread[0].human);
        assert_eq!(detail.thread[0].text, "from my phone");
        assert_eq!(result.list.unwrap().pending[0].thread, 1);
    }

    #[test]
    fn a_note_on_a_todo_that_is_not_there_or_is_blank_is_refused() {
        let s = setup(FakeSync::default());
        s.add("/w/app", "x");
        let gone = s.apply(
            "/w/app",
            wire::TodoOp {
                todo_id: Some("ghost".into()),
                text: Some("hi".into()),
                ..op("note")
            },
        );
        assert_eq!(
            (gone.status, gone.reason.as_deref()),
            ("notFound", Some("notFound"))
        );
        let id = todos::list_at(&s.env.path, "/w/app")[0].id.clone();
        let blank = s.apply(
            "/w/app",
            wire::TodoOp {
                todo_id: Some(id),
                text: Some("  ".into()),
                ..op("note")
            },
        );
        assert_eq!(
            (blank.status, blank.reason.as_deref()),
            ("rejected", Some("empty"))
        );
    }

    #[test]
    fn the_phone_takes_a_claim_away_from_an_agent_and_turns_the_reminder_on_and_off() {
        let s = setup(FakeSync::default());
        let id = s.add("/w/app", "x");
        s.claim("/w/app", &id, "cursor");
        assert!(s.list("/w/app").pending[0].claimed_by.is_some());

        let released = s.apply(
            "/w/app",
            wire::TodoOp {
                todo_id: Some(id.clone()),
                ..op("release")
            },
        );
        assert_eq!(released.status, "ok");
        assert_eq!(released.list.as_ref().unwrap().pending[0].claimed_by, None);
        // Nothing to let go of is not an error.
        let again = s.apply(
            "/w/app",
            wire::TodoOp {
                todo_id: Some(id.clone()),
                ..op("release")
            },
        );
        assert_eq!(again.status, "ok");

        let on = s.apply(
            "/w/app",
            wire::TodoOp {
                todo_id: Some(id.clone()),
                on: Some(true),
                ..op("remind")
            },
        );
        assert!(on.list.as_ref().unwrap().pending[0].reminder_only);
        let off = s.apply(
            "/w/app",
            wire::TodoOp {
                todo_id: Some(id.clone()),
                on: Some(false),
                ..op("remind")
            },
        );
        assert_eq!(off.status, "ok");
        assert!(!off.list.unwrap().pending[0].reminder_only);

        let ghost = s.apply(
            "/w/app",
            wire::TodoOp {
                todo_id: Some("ghost".into()),
                ..op("release")
            },
        );
        assert_eq!(
            (ghost.status, ghost.reason.as_deref()),
            ("notFound", Some("notFound"))
        );
    }

    #[test]
    fn marking_a_todo_as_a_reminder_drops_the_claim_on_it() {
        let s = setup(FakeSync::default());
        let id = s.add("/w/app", "x");
        s.claim("/w/app", &id, "cursor");
        let result = s.apply(
            "/w/app",
            wire::TodoOp {
                todo_id: Some(id),
                on: Some(true),
                ..op("remind")
            },
        );
        let item = &result.list.unwrap().pending[0];
        assert!(item.reminder_only);
        assert_eq!(item.claimed_by, None);
    }

    // ------------------------------------------------------------ signature

    #[test]
    fn the_signature_moves_with_every_write_and_fits_52_bits() {
        let s = setup(FakeSync::default());
        let mut seen = HashSet::new();
        for i in 0..5 {
            s.add("/w/app", &format!("todo {i}"));
            let rev = rev_of(&s.env.path);
            assert!(rev < (1 << 52));
            assert!(seen.insert(rev), "write {i} did not change the signature");
        }
    }
}
