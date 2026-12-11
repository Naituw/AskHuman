//! Whole-system tests of the sync core: several simulated Macs — each with its own `todos.json` edited
//! through the real `todos::*_at` operations, its own `state.json` sidecar and its own clock — around
//! one in-memory cloud with injectable faults and crash points.
//!
//! The random tests print their seed; everything except the todo uuids is deterministic, so a failing
//! seed can be replayed on its own (`cargo test todo_sync::sim -- --nocapture`).

use super::links::testing::MapResolver;
use super::model::{Entity, ItemEntity, PauseReason, St, State};
use super::threads;
use super::tick::{self, Env, Failpoints, Opts, TickError, TickReport};
use super::transport::mem::{Cloud, Faults, MemTransport};
use super::transport::{
    AccountInfo, AccountStatus, FetchPage, NetError, OutRecord, SaveResult, Transport,
};
use crate::todos::{
    self, Actor, AskedOption, DoneHow, DoneTodoEntry, Reply, ThreadBody, ThreadItem, TodoEntry,
    TodoFile,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::time::Duration;

const P1: &str = "github.com/acme/app";
const P2: &str = "github.com/acme/tools";
/// Large enough that trimming never kicks in unless a test wants it.
const LIMIT: usize = 1000;
/// How long a claim lasts in these tests (the default lease).
const LEASE_MS: u64 = 2 * 3_600_000;

fn real_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_millis() as u64
}

/// xorshift64*: small, deterministic, good enough for choosing operations.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

/// One simulated Mac.
struct Device {
    name: String,
    _root: tempfile::TempDir,
    env: Env,
    resolver: MapResolver,
    transport: MemTransport,
    /// (project key, identity) of every directory the user has todos in on this Mac.
    dirs: Vec<(String, Option<String>)>,
    keys: Vec<String>,
    /// The reasons of the detached ticks the service asked this Mac to start (see the `Effects` impl).
    spawned: RefCell<Vec<String>>,
    now: u64,
}

impl Device {
    fn new(name: &str, cloud: &Rc<RefCell<Cloud>>, dirs: &[(&str, Option<&str>)]) -> Device {
        let root = tempfile::tempdir().expect("tempdir");
        let state_dir = root.path().join("state");
        std::fs::create_dir_all(&state_dir).expect("state dir");
        let env = Env {
            todos_path: state_dir.join("todos.json"),
            todos_lock: state_dir.join("todos.lock"),
            dir: state_dir.join("todo-sync"),
            history_limit: LIMIT,
            device_name: name.to_string(),
        };
        Device {
            name: name.to_string(),
            _root: root,
            env,
            resolver: MapResolver::new(dirs),
            transport: MemTransport::new(cloud),
            dirs: dirs
                .iter()
                .map(|(k, p)| (k.to_string(), p.map(str::to_string)))
                .collect(),
            keys: dirs.iter().map(|(k, _)| k.to_string()).collect(),
            spawned: RefCell::new(Vec::new()),
            now: real_now_ms(),
        }
    }

    fn enable(&self) {
        tick::enable(&self.env, self.now).expect("enable");
    }

    fn tick_with(&mut self, fp: &Failpoints) -> Result<TickReport, TickError> {
        self.now += 1_000;
        tick::full(
            &self.env,
            &self.resolver,
            &mut self.transport,
            &self.keys,
            self.now,
            fp,
            &Opts::default(),
        )
    }

    fn tick(&mut self) -> TickReport {
        match self.tick_with(&Failpoints::off()) {
            Ok(r) => r,
            Err(e) => panic!("{}: tick failed: {e}", self.name),
        }
    }

    /// The local phase alone (what the CLI / popup do before reading).
    fn read_only(&mut self) -> TickReport {
        self.now += 1;
        tick::local_only(
            &self.env,
            &self.resolver,
            &self.keys,
            self.now,
            &Failpoints::off(),
            Duration::from_millis(50),
        )
        .expect("local_only")
    }

    fn state(&self) -> State {
        tick::peek(&self.env)
            .expect("peek")
            .expect("sync is enabled")
    }

    fn keys_of(&self, identity: &str) -> Vec<String> {
        self.dirs
            .iter()
            .filter(|(_, p)| p.as_deref() == Some(identity))
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// The user starts working in a new directory (a fresh clone, a new worktree).
    fn give_directory(&mut self, key: &str, identity: &str) {
        self.dirs
            .push((key.to_string(), Some(identity.to_string())));
        self.keys.push(key.to_string());
        self.resolver.set(key, Some(identity));
    }

    fn remove_project(&mut self, identity: &str) -> usize {
        self.now += 1_000;
        tick::remove_project(
            &self.env,
            &self.resolver,
            &self.keys,
            identity,
            self.now,
            &Failpoints::off(),
        )
        .expect("remove_project")
    }

    // ---- what the user sees ----

    fn queue(&self, key: &str) -> Vec<(String, String)> {
        todos::list_at(&self.env.todos_path, key)
            .into_iter()
            .map(|e| (e.id, e.text))
            .collect()
    }

    fn texts(&self, key: &str) -> Vec<String> {
        self.queue(key).into_iter().map(|(_, t)| t).collect()
    }

    fn done(&self, key: &str) -> BTreeSet<(String, String)> {
        todos::history_at(&self.env.todos_path, key)
            .into_iter()
            .map(|e| (e.id, e.text))
            .collect()
    }

    fn done_texts(&self, key: &str) -> BTreeSet<String> {
        self.done(key).into_iter().map(|(_, t)| t).collect()
    }

    fn id_of(&self, key: &str, text: &str) -> String {
        self.queue(key)
            .into_iter()
            .chain(self.done(key))
            .find(|(_, t)| t == text)
            .unwrap_or_else(|| panic!("{}: no todo {text:?} in {key}", self.name))
            .0
    }

    fn file(&self) -> TodoFile {
        todos::read_checked_at(&self.env.todos_path).expect("todos.json")
    }

    // ---- what the user does ----

    fn add(&self, key: &str, text: &str) -> String {
        todos::add_at(&self.env.todos_path, &self.env.todos_lock, key, text)
            .expect("add")
            .id
    }

    fn edit(&self, key: &str, id: &str, text: &str) -> bool {
        todos::set_text_at(&self.env.todos_path, &self.env.todos_lock, key, id, text).is_some()
    }

    fn remove(&self, key: &str, id: &str) -> bool {
        todos::remove_at(&self.env.todos_path, &self.env.todos_lock, key, id)
    }

    fn take(&self, key: &str, ids: &[String]) -> usize {
        todos::take_at(
            &self.env.todos_path,
            &self.env.todos_lock,
            key,
            ids,
            self.env.history_limit,
        )
        .len()
    }

    fn restore(&self, key: &str, id: &str) -> bool {
        todos::restore_at(&self.env.todos_path, &self.env.todos_lock, key, id)
    }

    fn reorder(&self, key: &str, ids: &[String]) -> bool {
        todos::reorder_at(&self.env.todos_path, &self.env.todos_lock, key, ids)
    }

    fn clear_history(&self, key: &str) -> usize {
        todos::clear_history_at(&self.env.todos_path, &self.env.todos_lock, key)
    }

    fn clear_queue(&self, key: &str) -> usize {
        todos::clear_at(&self.env.todos_path, &self.env.todos_lock, key)
    }

    fn set_created(&self, key: &str, id: &str, ms: u64) {
        let session = todos::Session::open(&self.env.todos_path, &self.env.todos_lock);
        let mut file = session.read().expect("read");
        for e in file.projects.get_mut(key).into_iter().flatten() {
            if e.id == id {
                e.created_at_ms = ms;
            }
        }
        assert!(session.write(file));
    }

    /// Give the todo `id` in directory `key` attachments called `names` (the files themselves do not matter).
    fn set_attachments(&self, key: &str, id: &str, names: &[&str]) {
        let session = todos::Session::open(&self.env.todos_path, &self.env.todos_lock);
        let mut file = session.read().expect("read");
        for e in file.projects.get_mut(key).into_iter().flatten() {
            if e.id == id {
                e.attachments = names
                    .iter()
                    .map(|name| crate::todo_attachments::TodoAttachment {
                        id: format!("att-{name}"),
                        name: (*name).into(),
                        size: 1,
                        is_image: false,
                        source_path: String::new(),
                        path: String::new(),
                        storage: crate::todo_attachments::TodoAttachmentStorage::Managed,
                        thumbnail_path: None,
                        source_modified_ms: None,
                        added_by: None,
                    })
                    .collect();
            }
        }
        assert!(session.write(file));
    }

    // ---- what Agents and people do with a todo's thread and marks ----

    fn claim(&self, key: &str, id: &str, by: &Actor) -> bool {
        todos::claim_at(
            &self.env.todos_path,
            &self.env.todos_lock,
            key,
            id,
            by,
            self.now,
            LEASE_MS,
        )
        .is_ok()
    }

    fn release(&self, key: &str, id: &str, by: &Actor) -> bool {
        todos::release_at(
            &self.env.todos_path,
            &self.env.todos_lock,
            key,
            id,
            by,
            self.now,
        )
        .is_ok()
    }

    fn set_reminder_only(&self, key: &str, id: &str, on: bool) -> bool {
        todos::set_reminder_only_at(&self.env.todos_path, &self.env.todos_lock, key, id, on).is_ok()
    }

    /// `None` when the todo refuses the note (another Agent holds it).
    fn try_note(&self, key: &str, id: &str, by: &Actor, text: &str) -> Option<String> {
        todos::write_note_at(
            &self.env.todos_path,
            &self.env.todos_lock,
            key,
            id,
            by,
            text,
            &[],
            std::path::Path::new("/"),
            self.now,
        )
        .ok()
        .map(|appended| appended.item.id)
    }

    fn note(&self, key: &str, id: &str, by: &Actor, text: &str) -> String {
        self.try_note(key, id, by, text).expect("note")
    }

    /// `None` when the todo refuses the question (another Agent holds it).
    fn try_ask(
        &self,
        key: &str,
        id: &str,
        by: &Actor,
        question: &str,
        options: &[&str],
    ) -> Option<String> {
        let options: Vec<AskedOption> = options
            .iter()
            .enumerate()
            .map(|(i, o)| AskedOption::new(*o, i == 0))
            .collect();
        todos::ask_at(
            &self.env.todos_path,
            &self.env.todos_lock,
            key,
            id,
            by,
            question,
            &options,
            self.now,
        )
        .ok()
        .map(|appended| appended.item.id)
    }

    fn ask(&self, key: &str, id: &str, by: &Actor, question: &str, options: &[&str]) -> String {
        self.try_ask(key, id, by, question, options).expect("ask")
    }

    fn answer(&self, key: &str, id: &str, item: &str, pick: &str) -> bool {
        todos::answer_at(
            &self.env.todos_path,
            &self.env.todos_lock,
            key,
            id,
            item,
            &Actor::Human,
            &Reply {
                selected: vec![pick.into()],
                text: None,
            },
            self.now,
        )
        .is_ok()
    }

    fn remove_item(&self, key: &str, id: &str, item: &str) -> bool {
        todos::remove_item_at(&self.env.todos_path, &self.env.todos_lock, key, id, item).is_ok()
    }

    /// An Agent reports the todo done.
    fn complete(&self, key: &str, id: &str, by: &Actor) -> bool {
        todos::complete_for_agent_at(
            &self.env.todos_path,
            &self.env.todos_lock,
            key,
            id,
            by,
            self.now,
            self.env.history_limit,
        )
        .is_ok()
    }

    /// A person ticks the todo off.
    fn check_off(&self, key: &str, id: &str) -> bool {
        todos::take_checked_by_person_at(
            &self.env.todos_path,
            &self.env.todos_lock,
            key,
            id,
            self.env.history_limit,
        )
        .is_ok_and(|taken| taken.is_some())
    }

    fn entry(&self, key: &str, id: &str) -> Option<TodoEntry> {
        todos::list_at(&self.env.todos_path, key)
            .into_iter()
            .find(|e| e.id == id)
    }

    fn finished(&self, key: &str, id: &str) -> Option<DoneTodoEntry> {
        todos::history_at(&self.env.todos_path, key)
            .into_iter()
            .find(|e| e.id == id)
    }

    /// The thread of a todo, queued or finished.
    fn thread(&self, key: &str, id: &str) -> Vec<ThreadItem> {
        match (self.entry(key, id), self.finished(key, id)) {
            (Some(e), _) => e.thread,
            (None, Some(d)) => d.thread,
            (None, None) => panic!("{}: no todo {id} in {key}", self.name),
        }
    }

    fn open_questions(&self) -> Vec<todos::OpenQuestion> {
        todos::open_questions_at(&self.env.todos_path)
    }
}

fn cursor(session: &str) -> Actor {
    Actor::Agent {
        agent_kind: "cursor".into(),
        session_id: Some(session.into()),
    }
}

fn claude(session: &str) -> Actor {
    Actor::Agent {
        agent_kind: "claude".into(),
        session_id: Some(session.into()),
    }
}

/// A thread as every Mac must show it: no conversations, no "came from elsewhere" flag.
fn thread_view(thread: &[ThreadItem]) -> Vec<String> {
    thread
        .iter()
        .map(|item| {
            let mut body = serde_json::to_value(&item.body).expect("body");
            if let Some(answer) = threads::answer_of_item(item) {
                body["answer"] = serde_json::to_value(answer).expect("answer");
            }
            format!(
                "{}|{}|{:?}|{body}",
                item.id,
                item.at_ms,
                threads::who_of(&item.by)
            )
        })
        .collect()
}

fn item_view(s: &State) -> BTreeMap<String, ItemEntity> {
    s.items
        .iter()
        .map(|(id, r)| (id.clone(), r.e.clone()))
        .collect()
}

/// What the entities say a todo's replica in `key` of `d` must show of its thread and marks.
fn assert_marks_and_threads(
    d: &Device,
    key: &str,
    entities: &BTreeMap<String, Entity>,
    items: &BTreeMap<String, ItemEntity>,
    ctx: &str,
) {
    let file = d.file();
    let expected_thread = |todo: &str| -> Vec<String> {
        let mut live: Vec<(&String, &ItemEntity)> = items
            .iter()
            .filter(|(_, e)| e.todo == todo && !e.del.as_ref().is_some_and(|r| r.v))
            .collect();
        live.sort_by(|a, b| (a.1.at, a.0).cmp(&(b.1.at, b.0)));
        let thread: Vec<ThreadItem> = live
            .iter()
            .map(|(id, e)| threads::thread_item(id, e, ""))
            .collect();
        thread_view(&thread)
    };
    for t in file.projects.get(key).into_iter().flatten() {
        let Some(e) = entities.get(&t.id) else {
            continue;
        };
        assert_eq!(
            thread_view(&t.thread),
            expected_thread(&t.id),
            "{ctx}: thread of {} in {}:{key}",
            t.id,
            d.name
        );
        // A todo marked "only remind me" shows no claim, whichever register was written last.
        let reminder = e.ro.as_ref().is_some_and(|r| r.v);
        let want =
            e.cl.as_ref()
                .and_then(|r| r.v.as_ref())
                .filter(|c| c.until > d.now && !reminder)
                .map(|c| (c.ak.clone(), c.ms));
        let got = t
            .live_claim(d.now)
            .map(|c| (threads::claim_info(c).ak, c.at_ms));
        assert_eq!(got, want, "{ctx}: claim of {} in {}:{key}", t.id, d.name);
        assert_eq!(
            t.reminder_only,
            e.ro.as_ref().is_some_and(|r| r.v),
            "{ctx}: reminder mark of {} in {}:{key} (entity: {:?}, file entry: {t:?}, state: {:?})",
            t.id,
            d.name,
            e.ro,
            d.state()
                .snapshot
                .get(key)
                .map(|s| s.marks.get(&t.id).cloned())
        );
    }
    for done in file.history.get(key).into_iter().flatten() {
        let Some(e) = entities.get(&done.id) else {
            continue;
        };
        assert_eq!(
            thread_view(&done.thread),
            expected_thread(&done.id),
            "{ctx}: thread of finished {} in {}:{key}",
            done.id,
            d.name
        );
        assert_eq!(
            done.reminder_only,
            e.ro.as_ref().is_some_and(|r| r.v),
            "{ctx}: reminder mark of finished {} in {}:{key} (entity: {:?}/{:?}, file entry: {done:?}, snapshot: {:?}, other replicas: {:?})",
            done.id,
            d.name,
            e.ro,
            e.st,
            d.state().snapshot.get(key).map(|s| s.marks.get(&done.id).cloned()),
            d.keys_of(&e.p)
                .iter()
                .map(|k| (k.clone(), d.finished(k, &done.id).map(|x| x.reminder_only), d.entry(k, &done.id).map(|x| x.reminder_only)))
                .collect::<Vec<_>>()
        );
        if let Some(by) = e.dn.as_ref().and_then(|dn| dn.by.as_ref()) {
            assert!(
                done.done_by
                    .as_ref()
                    .is_some_and(|actor| threads::is_who(actor, by)),
                "{ctx}: who finished {} in {}:{key}",
                done.id,
                d.name
            );
        }
        if let Some(how) = e.dn.as_ref().and_then(|dn| dn.how.as_deref()) {
            assert_eq!(
                done.done_how.map(threads::how_name),
                Some(how),
                "{ctx}: how {} was finished in {}:{key}",
                done.id,
                d.name
            );
        }
    }
}

/// Faults off, then ticks until nothing moves any more.
fn settle(devs: &mut [Device], cloud: &Rc<RefCell<Cloud>>, ctx: &str) {
    cloud.borrow_mut().faults = Faults::default();
    for _round in 0..16 {
        let mut moved = false;
        for d in devs.iter_mut() {
            let r = d.tick();
            moved |=
                r.file_changed || r.pushed > 0 || r.merged > 0 || r.conflicts > 0 || r.unacked > 0;
        }
        if !moved {
            return;
        }
    }
    panic!("{ctx}: replicas did not settle");
}

/// Two rounds so every change reaches everybody, then a third that must find nothing to do.
fn sync_all(devs: &mut [Device], ctx: &str) {
    for _round in 0..2 {
        for d in devs.iter_mut() {
            d.tick();
        }
    }
    for d in devs.iter_mut() {
        let r = d.tick();
        assert!(
            !r.file_changed && r.pushed == 0 && r.merged == 0 && r.conflicts == 0 && r.unacked == 0,
            "{ctx}: {} was not idle after syncing: {r:?}",
            d.name
        );
    }
}

fn entity_view(s: &State) -> BTreeMap<String, super::model::Entity> {
    s.entities
        .iter()
        .map(|(id, r)| (id.clone(), r.e.clone()))
        .collect()
}

/// After settling: every replica of a project shows the same queue and history, every device holds
/// the same entities, nothing is waiting for upload, and the files agree with the entities.
/// (who, queue, history) of the first replica looked at.
type Replica = (String, Vec<(String, String)>, BTreeSet<(String, String)>);

fn assert_converged(devs: &[Device], projects: &[&str], ctx: &str) {
    let reference = entity_view(&devs[0].state());
    for d in devs {
        let s = d.state();
        assert!(
            s.entities.values().all(|r| !r.dirty),
            "{ctx}: {} still has unacknowledged entities",
            d.name
        );
        assert_eq!(
            entity_view(&s),
            reference,
            "{ctx}: entities of {} differ from {}",
            d.name,
            devs[0].name
        );
    }
    let item_reference = item_view(&devs[0].state());
    for d in devs {
        let s = d.state();
        assert!(
            s.items.values().all(|r| !r.dirty),
            "{ctx}: {} still has unacknowledged thread items",
            d.name
        );
        assert_eq!(
            item_view(&s),
            item_reference,
            "{ctx}: thread items of {} differ from {}",
            d.name,
            devs[0].name
        );
    }
    for p in projects {
        let pending: BTreeSet<String> = reference
            .iter()
            .filter(|(_, e)| e.p == *p && e.st.v == St::Pending)
            .map(|(id, _)| id.clone())
            .collect();
        let done: BTreeSet<String> = reference
            .iter()
            .filter(|(_, e)| e.p == *p && e.st.v == St::Done)
            .map(|(id, _)| id.clone())
            .collect();
        let mut first: Option<Replica> = None;
        for d in devs {
            for key in d.keys_of(p) {
                assert_marks_and_threads(d, &key, &reference, &item_reference, ctx);
                let q = d.queue(&key);
                let h = d.done(&key);
                let ids: BTreeSet<String> = q.iter().map(|(id, _)| id.clone()).collect();
                assert_eq!(
                    ids.len(),
                    q.len(),
                    "{ctx}: duplicate ids in {}:{key}",
                    d.name
                );
                assert_eq!(
                    ids, pending,
                    "{ctx}: {}:{key} queue differs from the pending entities",
                    d.name
                );
                let hids: BTreeSet<String> = h.iter().map(|(id, _)| id.clone()).collect();
                assert_eq!(
                    hids, done,
                    "{ctx}: {}:{key} history differs from the done entities",
                    d.name
                );
                match &first {
                    None => first = Some((format!("{}:{key}", d.name), q, h)),
                    Some((who, fq, fh)) => {
                        assert_eq!(
                            &q, fq,
                            "{ctx}: queue of {}:{key} differs from {who}",
                            d.name
                        );
                        assert_eq!(
                            &h, fh,
                            "{ctx}: history of {}:{key} differs from {who}",
                            d.name
                        );
                    }
                }
            }
        }
    }
}

fn three_macs(cloud: &Rc<RefCell<Cloud>>) -> Vec<Device> {
    let mut devs = vec![
        Device::new(
            "d0",
            cloud,
            &[
                ("/d0/a", Some(P1)),
                ("/d0/b", Some(P1)),
                ("/d0/p2", Some(P2)),
                ("/d0/solo", None),
            ],
        ),
        Device::new("d1", cloud, &[("/d1/a", Some(P1)), ("/d1/p2", Some(P2))]),
        Device::new("d2", cloud, &[("/d2/a", Some(P1)), ("/d2/solo", None)]),
    ];
    // Clocks that disagree by minutes: ordering must come from the HLCs, not from wall clocks.
    devs[1].now -= 4 * 60_000;
    devs[2].now += 9 * 60_000;
    for d in &devs {
        d.enable();
    }
    devs
}

// ---- scenarios ------------------------------------------------------------------------------------

#[test]
fn a_device_that_never_enabled_sync_is_untouched() {
    let cloud = Cloud::shared(1);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    a.add("/a", "one");
    let before = std::fs::read(&a.env.todos_path).unwrap();

    let r = a.read_only();
    assert!(r.disabled && !r.file_changed);
    let r = a.tick();
    assert!(r.disabled);
    tick::restart_from_local(&a.env).unwrap();
    tick::clear_cloud(&a.env, &mut a.transport, a.now).unwrap();

    assert_eq!(std::fs::read(&a.env.todos_path).unwrap(), before);
    assert!(
        !a.env.dir.exists(),
        "no sidecar may appear before sync is enabled"
    );
    let c = cloud.borrow();
    assert_eq!((c.saves, c.fetches), (0, 0));
    assert!(c.records.is_empty());
}

#[test]
fn first_sync_round_trip_between_two_devices() {
    let cloud = Cloud::shared(1);
    let mut a = Device::new("Studio", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("Air", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    a.add("/a", "one");
    a.add("/a", "two");

    let ra = a.tick();
    assert!(ra.pulled && ra.pushed == 2, "{ra:?}");
    let rb = b.tick();
    assert!(rb.pulled && rb.file_changed, "{rb:?}");
    assert_eq!(b.texts("/b"), ["one", "two"]);

    b.add("/b", "three");
    b.tick();
    a.tick();
    assert_eq!(a.texts("/a"), ["one", "two", "three"]);

    // The device records travel too.
    let names: BTreeSet<String> = a.state().devices.values().map(|d| d.name.clone()).collect();
    assert!(
        names.contains("Studio") && names.contains("Air"),
        "{names:?}"
    );
}

#[test]
fn concurrent_edits_to_different_fields_both_survive() {
    let cloud = Cloud::shared(2);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    a.add("/a", "one");
    a.add("/a", "two");
    a.add("/a", "three");
    a.tick();
    b.tick();
    a.tick();

    // A rewrites a text, B reorders: neither may undo the other.
    let one = a.id_of("/a", "one");
    a.edit("/a", &one, "one!");
    let three = b.id_of("/b", "three");
    let two = b.id_of("/b", "two");
    let one_b = b.id_of("/b", "one");
    assert!(b.reorder("/b", &[three.clone(), one_b, two]));

    a.tick();
    b.tick();
    a.tick();
    b.tick();
    assert_eq!(a.texts("/a"), ["three", "one!", "two"]);
    assert_eq!(b.texts("/b"), ["three", "one!", "two"]);
    assert_converged(&[a, b], &[P1], "different fields");
}

#[test]
fn first_sync_interleaves_by_creation_time() {
    let cloud = Cloud::shared(3);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    for (text, at) in [("a1", 10_000), ("a2", 30_000)] {
        let id = a.add("/a", text);
        a.set_created("/a", &id, at);
    }
    for (text, at) in [("b1", 20_000), ("b2", 40_000)] {
        let id = b.add("/b", text);
        b.set_created("/b", &id, at);
    }
    a.tick();
    b.tick();
    a.tick();
    assert_eq!(b.texts("/b"), ["a1", "b1", "a2", "b2"]);
    assert_eq!(a.texts("/a"), ["a1", "b1", "a2", "b2"]);
}

#[test]
fn offline_edits_wait_and_a_first_sync_that_cannot_connect_changes_nothing() {
    let cloud = Cloud::shared(4);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    a.add("/a", "one");
    a.tick();

    cloud.borrow_mut().faults.offline = 100;
    b.add("/b", "mine");
    let before = std::fs::read(&b.env.todos_path).unwrap();
    let r = b.tick();
    assert!(r.offline && !r.pulled, "{r:?}");
    // Not even the local phase may run before the first pull (order keys are minted against the cloud).
    assert!(!b.read_only().file_changed);
    assert_eq!(std::fs::read(&b.env.todos_path).unwrap(), before);

    a.add("/a", "two");
    cloud.borrow_mut().faults = Faults::default();
    a.tick();
    b.tick();
    a.tick();
    b.tick();
    let expected: BTreeSet<String> = ["one", "two", "mine"].map(String::from).into();
    assert_eq!(b.texts("/b").into_iter().collect::<BTreeSet<_>>(), expected);
    assert_eq!(a.texts("/a"), b.texts("/b"));
    assert_converged(&[a, b], &[P1], "offline first sync");
}

#[test]
fn an_expired_token_restarts_from_nothing() {
    let cloud = Cloud::shared(5);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    for i in 0..6 {
        a.add("/a", &format!("t{i}"));
    }
    a.tick();
    b.tick();
    // Every outstanding token dies; B only knows an old one.
    cloud.borrow_mut().epoch += 1;
    a.add("/a", "later");
    a.tick();
    let r = b.tick();
    assert!(r.pulled && r.fetched >= 7, "{r:?}");
    assert_eq!(b.texts("/b"), a.texts("/a"));
    assert_eq!(b.texts("/b").len(), 7);
}

#[test]
fn a_lost_acknowledgement_never_duplicates_and_clears_the_dirty_flag() {
    let cloud = Cloud::shared(6);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    a.add("/a", "one");
    a.tick();

    a.add("/a", "two");
    cloud.borrow_mut().faults.lost_ack = 100;
    let r = a.tick();
    assert!(r.offline, "{r:?}");
    assert_eq!(a.state().entities.values().filter(|r| r.dirty).count(), 1);
    cloud.borrow_mut().faults = Faults::default();
    // The server already has it: our own record comes back with the next pull and settles it.
    let r = a.tick();
    assert_eq!(r.unacked, 0, "{r:?}");
    assert_eq!(a.state().entities.values().filter(|r| r.dirty).count(), 0);

    b.tick();
    assert_eq!(b.texts("/b"), ["one", "two"]);
    let todo_records = cloud
        .borrow()
        .records
        .values()
        .filter(|r| r.rtype == "Todo")
        .count();
    assert_eq!(todo_records, 2);
    assert_converged(&[a, b], &[P1], "lost ack");
}

#[test]
fn deleting_a_record_on_the_server_is_never_a_user_deletion() {
    let cloud = Cloud::shared(7);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    a.add("/a", "one");
    a.add("/a", "two");
    a.tick();
    b.tick();

    let id = a.id_of("/a", "one");
    cloud.borrow_mut().delete_record(&id);
    // A learns the record vanished: it keeps its copy and uploads it again.
    a.tick();
    a.tick();
    assert_eq!(a.texts("/a"), ["one", "two"]);
    assert!(cloud.borrow().records.contains_key(&id));
    b.tick();
    assert_eq!(b.texts("/b"), ["one", "two"]);
}

#[test]
fn history_clear_is_global_and_trimming_stays_local() {
    let cloud = Cloud::shared(8);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.env.history_limit = 2;
    a.enable();
    b.enable();
    for t in ["t1", "t2", "t3"] {
        a.add("/a", t);
    }
    a.tick();
    b.tick();
    for t in ["t1", "t2", "t3"] {
        let id = a.id_of("/a", t);
        assert_eq!(a.take("/a", &[id]), 1);
        // A tick in between: the third execution trims t1 out of A's history, which must read as
        // "trimmed here", not as "deleted".
        a.tick();
    }
    b.tick();
    a.tick();
    // A shows only its newest two; the first is just trimmed locally and still done everywhere else.
    assert_eq!(a.done_texts("/a"), ["t2", "t3"].map(String::from).into());
    assert_eq!(
        b.done_texts("/b"),
        ["t1", "t2", "t3"].map(String::from).into()
    );

    // A device that joins later sees the full history too.
    let mut c = Device::new("C", &cloud, &[("/c", Some(P1))]);
    c.enable();
    c.tick();
    assert_eq!(c.done_texts("/c").len(), 3);

    // Clearing the history is global (T16).
    assert_eq!(a.clear_history("/a"), 2);
    a.tick();
    b.tick();
    c.tick();
    a.tick();
    assert!(a.done("/a").is_empty() && b.done("/b").is_empty() && c.done("/c").is_empty());
    let t1 = a
        .state()
        .entities
        .values()
        .find(|r| r.e.text.v == "t1")
        .map(|r| r.e.st.v);
    assert_eq!(
        t1,
        Some(St::Deleted),
        "history that was only trimmed locally is cleared as well"
    );
    let mut devs = vec![a, b, c];
    settle(&mut devs, &cloud, "history clear");
    assert_converged(&devs, &[P1], "history clear");
}

#[test]
fn a_new_directory_of_a_known_project_gets_its_replica_without_the_network() {
    let cloud = Cloud::shared(9);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    a.enable();
    a.add("/a", "one");
    a.add("/a", "two");
    a.tick();

    // A new worktree with the same remote shows the project's todos on its first read.
    a.dirs.push(("/a-wt".into(), Some(P1.into())));
    a.keys.push("/a-wt".into());
    a.resolver.set("/a-wt", Some(P1));
    cloud.borrow_mut().faults.offline = 100;
    let r = a.read_only();
    assert!(r.file_changed, "{r:?}");
    assert_eq!(a.texts("/a-wt"), ["one", "two"]);

    // Editing there is an edit of the shared project.
    a.add("/a-wt", "three");
    cloud.borrow_mut().faults = Faults::default();
    a.tick();
    assert_eq!(a.texts("/a"), ["one", "two", "three"]);
}

#[test]
fn replicas_that_differ_only_in_attachment_files_still_settle() {
    // Found on real data: a todo that sits in two directories of one Mac, with attachment files in only
    // one of them, made every tick re-stamp the hint and upload a record, forever.
    let cloud = Cloud::shared(11);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    let id = a.add("/a", "one");
    a.tick();
    a.give_directory("/a-wt", P1);
    a.set_attachments("/a", &id, &["shot.png", "log.txt"]);

    let mut devs = vec![a, b];
    // `sync_all` ends with a round in which nothing may move: no upload, no merge, no file change.
    sync_all(&mut devs, "attachments in one replica");
    settle(&mut devs, &cloud, "attachments in one replica");
    for _ in 0..3 {
        for d in devs.iter_mut() {
            let r = d.tick();
            assert_eq!(r.pushed, 0, "{}: still uploading every tick: {r:?}", d.name);
        }
    }

    // The other Mac sees the real hint (the files live on A), and the replica never got files.
    let hint = devs[1].state().entities[&id].e.att.clone().expect("hint");
    assert_eq!(hint.n, 2);
    assert_eq!(hint.names, ["shot.png", "log.txt"]);
    assert_eq!(devs[0].state().device_id, hint.dev);
    assert!(devs[0].file().projects["/a-wt"][0].attachments.is_empty());
}

#[test]
fn an_account_switch_pauses_and_restarting_from_local_republishes() {
    let cloud = Cloud::shared(10);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    a.add("/a", "one");
    a.add("/a", "two");
    a.tick();
    b.tick();

    // This Mac is now signed in with another Apple ID whose zone is empty.
    {
        let mut c = cloud.borrow_mut();
        c.account.hash = Some("account-2".into());
        c.records.clear();
        c.deleted.clear();
        c.zone = false;
        c.epoch += 1;
    }
    let r = a.tick();
    assert_eq!(r.paused, Some(PauseReason::AccountChanged), "{r:?}");
    assert!(
        cloud.borrow().records.is_empty(),
        "nothing may be uploaded into the other account"
    );
    a.add("/a", "three");
    let r = a.read_only();
    assert_eq!(r.paused, Some(PauseReason::AccountChanged));
    assert_eq!(a.texts("/a"), ["one", "two", "three"]);

    // The user decides to publish this Mac's list into the new account.
    tick::restart_from_local(&a.env).unwrap();
    let r = a.tick();
    assert!(r.paused.is_none() && r.pushed == 3, "{r:?}");
    let r = b.tick();
    assert_eq!(r.paused, Some(PauseReason::AccountChanged));
    tick::restart_from_local(&b.env).unwrap();
    b.tick();
    a.tick();
    b.tick();
    assert_eq!(b.texts("/b"), ["one", "two", "three"]);
    assert_eq!(a.texts("/a"), b.texts("/b"));
    assert_converged(&[a, b], &[P1], "account switch");
}

#[test]
fn clearing_icloud_data_pauses_everybody_until_somebody_republishes() {
    let cloud = Cloud::shared(11);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    a.add("/a", "one");
    a.tick();
    b.tick();
    b.add("/b", "two");
    b.tick();
    a.tick();

    tick::clear_cloud(&a.env, &mut a.transport, a.now).unwrap();
    assert_eq!(
        a.state().paused.map(|p| p.reason),
        Some(PauseReason::ZoneMissing)
    );
    assert!(cloud.borrow().records.is_empty());

    // B finds the zone gone: it pauses and keeps its todos; it never silently re-creates the zone.
    let before = b.texts("/b");
    let r = b.tick();
    assert_eq!(r.paused, Some(PauseReason::ZoneMissing), "{r:?}");
    assert!(!cloud.borrow().zone);
    assert_eq!(b.texts("/b"), before);

    tick::restart_from_local(&b.env).unwrap();
    let r = b.tick();
    assert!(r.paused.is_none() && r.pushed == 2, "{r:?}");
    tick::restart_from_local(&a.env).unwrap();
    a.tick();
    b.tick();
    assert_eq!(a.texts("/a"), ["one", "two"]);
    assert_converged(&[a, b], &[P1], "cleared iCloud data");
}

#[test]
fn signing_out_pauses_and_signing_back_in_resumes_by_itself() {
    let cloud = Cloud::shared(12);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    a.enable();
    a.add("/a", "one");
    a.tick();

    cloud.borrow_mut().account.status = AccountStatus::NoAccount;
    a.add("/a", "two");
    let r = a.tick();
    assert_eq!(r.paused, Some(PauseReason::NotSignedIn), "{r:?}");
    assert_eq!(
        cloud
            .borrow()
            .records
            .values()
            .filter(|r| r.rtype == "Todo")
            .count(),
        1
    );

    cloud.borrow_mut().account.status = AccountStatus::Available;
    let r = a.tick();
    assert!(r.paused.is_none() && r.pushed == 1, "{r:?}");
    assert!(a.state().paused.is_none());
}

#[test]
fn a_full_icloud_pauses_and_an_explicit_resume_retries() {
    let cloud = Cloud::shared(13);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    a.enable();
    a.tick();
    cloud.borrow_mut().quota_full = true;
    a.add("/a", "one");
    let r = a.tick();
    assert_eq!(r.paused, Some(PauseReason::Quota), "{r:?}");
    assert_eq!(a.texts("/a"), ["one"]);

    cloud.borrow_mut().quota_full = false;
    // Still paused: it is the user who says "I made room".
    assert_eq!(a.tick().paused, Some(PauseReason::Quota));
    assert!(tick::resume(&a.env).unwrap());
    let r = a.tick();
    assert!(r.paused.is_none() && r.pushed == 1, "{r:?}");
}

#[test]
fn an_unreadable_sidecar_is_rebuilt_without_duplicating_or_losing_anything() {
    let cloud = Cloud::shared(14);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    a.add("/a", "one");
    a.add("/a", "two");
    a.tick();
    b.tick();
    let records_before = cloud.borrow().records.len();

    std::fs::write(super::store::state_file(&a.env.dir), b"{ this is not json").unwrap();
    let r = a.tick();
    assert!(r.rebuilt, "{r:?}");
    assert_eq!(a.texts("/a"), ["one", "two"]);
    a.tick();
    b.tick();
    assert_eq!(b.texts("/b"), ["one", "two"]);
    // The rebuilt device is a new device (it has a new id), nothing else is new.
    assert_eq!(cloud.borrow().records.len(), records_before + 1);
    assert_converged(&[a, b], &[P1], "rebuilt sidecar");
}

#[test]
fn a_sidecar_from_a_newer_build_is_left_alone() {
    let cloud = Cloud::shared(15);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    a.enable();
    a.add("/a", "one");
    a.tick();

    let path = super::store::state_file(&a.env.dir);
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    json["schema"] = serde_json::json!(999);
    let bytes = serde_json::to_vec(&json).unwrap();
    std::fs::write(&path, &bytes).unwrap();

    assert!(matches!(
        a.tick_with(&Failpoints::off()),
        Err(TickError::NewerSchema(999))
    ));
    assert_eq!(
        std::fs::read(&path).unwrap(),
        bytes,
        "a newer sidecar must not be rewritten"
    );
    a.add("/a", "two");
    assert!(matches!(
        tick::local_only(
            &a.env,
            &a.resolver,
            &a.keys,
            a.now,
            &Failpoints::off(),
            Duration::ZERO
        ),
        Err(TickError::NewerSchema(999))
    ));
}

#[test]
fn a_corrupt_todos_file_is_never_read_as_everything_deleted() {
    let cloud = Cloud::shared(16);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    a.add("/a", "one");
    a.add("/a", "two");
    a.tick();
    b.tick();

    std::fs::write(&a.env.todos_path, b"{ broken").unwrap();
    let r = a.tick_with(&Failpoints::off());
    assert!(matches!(r, Err(TickError::Todos(_))), "{r:?}");
    assert_eq!(std::fs::read(&a.env.todos_path).unwrap(), b"{ broken");
    b.tick();
    assert_eq!(
        b.texts("/b"),
        ["one", "two"],
        "nothing was deleted elsewhere"
    );
}

#[test]
fn a_directory_that_moves_to_another_project_does_not_delete_in_the_old_one() {
    let cloud = Cloud::shared(17);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    a.add("/a", "one");
    a.add("/a", "two");
    a.tick();
    b.tick();

    // The directory's remote now points at another repository.
    a.resolver.set("/a", Some(P2));
    a.dirs[0].1 = Some(P2.into());
    a.tick();
    a.tick();
    b.tick();
    assert_eq!(
        b.texts("/b"),
        ["one", "two"],
        "the old project keeps its todos"
    );
    assert_eq!(a.texts("/a").len(), 2, "the directory keeps what it shows");
    let moved: Vec<_> = a
        .state()
        .entities
        .values()
        .filter(|r| r.e.p == P2 && r.e.st.v == St::Pending)
        .map(|r| r.e.text.v.clone())
        .collect();
    assert_eq!(moved.len(), 2, "they joined the new project under new ids");
}

// ---- threads, claims and who finished ---------------------------------------------------------

#[test]
fn a_thread_travels_with_its_todo_and_an_answer_travels_back() {
    let cloud = Cloud::shared(41);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    let id = a.add("/a", "migrate the schema");
    a.tick();
    b.tick();

    let agent = cursor("session-on-a");
    let note = a.note(
        "/a",
        &id,
        &agent,
        "Plan: add the column, backfill, drop the old one",
    );
    a.now += 10;
    let ask = a.ask(
        "/a",
        &id,
        &agent,
        "Backfill in one migration?",
        &["Yes", "No"],
    );
    assert_eq!(a.open_questions().len(), 1);
    a.tick();
    b.tick();

    // B shows the whole thread, and the Agent is only a family there.
    let thread = b.thread("/b", &id);
    let ids: Vec<&str> = thread.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, [note.as_str(), ask.as_str()]);
    assert!(thread.iter().all(|i| i.remote), "it was written on A");
    assert!(thread.iter().all(|i| matches!(
        &i.by,
        Actor::Agent { agent_kind, session_id: None } if agent_kind == "cursor"
    )));
    assert!(
        b.entry("/b", &id).unwrap().waiting_question().is_some(),
        "B knows the todo waits for a person"
    );
    assert!(
        b.open_questions().is_empty(),
        "the card belongs to the Mac the Agent asked from"
    );

    // The person answers on B.
    assert!(b.answer("/b", &id, &ask, "No"));
    b.tick();
    a.tick();
    let item = a
        .thread("/a", &id)
        .into_iter()
        .find(|i| i.id == ask)
        .unwrap();
    let answer = item
        .asked()
        .unwrap()
        .answer
        .clone()
        .expect("the answer arrived");
    assert_eq!(answer.selected, ["No"]);
    assert_eq!(
        item.by, agent,
        "A keeps its own copy, conversation included"
    );
    assert!(!item.remote);
    assert!(
        a.open_questions().is_empty(),
        "so A's card has nothing left to ask"
    );

    let mut devs = vec![a, b];
    settle(&mut devs, &cloud, "thread round trip");
    assert_converged(&devs, &[P1], "thread round trip");
}

#[test]
fn two_answers_at_once_settle_on_the_later_one_everywhere() {
    let cloud = Cloud::shared(42);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    let id = a.add("/a", "decide");
    let ask = {
        a.tick();
        b.tick();
        a.ask("/a", &id, &cursor("sa"), "Which one?", &["Yes", "No"])
    };
    a.tick();
    b.tick();

    // Both people answer before they hear from each other; B's answer is the later one.
    assert!(a.answer("/a", &id, &ask, "Yes"));
    b.now = a.now + 60_000;
    assert!(b.answer("/b", &id, &ask, "No"));
    a.tick();
    b.tick();
    let mut devs = vec![a, b];
    settle(&mut devs, &cloud, "concurrent answers");
    for (d, key) in devs.iter().zip(["/a", "/b"]) {
        let item = d
            .thread(key, &id)
            .into_iter()
            .find(|i| i.id == ask)
            .unwrap();
        assert_eq!(
            item.asked().unwrap().answer.as_ref().unwrap().selected,
            ["No"],
            "{}",
            d.name
        );
    }
    assert_converged(&devs, &[P1], "concurrent answers");
}

#[test]
fn a_claim_shows_on_the_other_mac_until_it_is_released_or_its_lease_runs_out() {
    let cloud = Cloud::shared(43);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    let id = a.add("/a", "refactor the loader");
    a.tick();
    b.tick();

    let agent = cursor("sa");
    assert!(a.claim("/a", &id, &agent));
    a.tick();
    b.tick();
    let entry = b.entry("/b", &id).unwrap();
    let claim = entry.live_claim(b.now).expect("B sees who works on it");
    assert_eq!(
        claim.by,
        Actor::Agent {
            agent_kind: "cursor".into(),
            session_id: None
        },
        "a family, never a conversation"
    );

    // A renewal inside a step is not even sent; one that adds a lot is.
    a.now += 10 * 60_000;
    assert!(a.claim("/a", &id, &agent));
    let r = a.tick();
    assert_eq!(r.pushed, 0, "{r:?}");
    a.now += 100 * 60_000;
    assert!(a.claim("/a", &id, &agent));
    let r = a.tick();
    assert_eq!(r.pushed, 1, "{r:?}");
    b.tick();
    let longer = b.entry("/b", &id).unwrap().claim.unwrap().lease_until_ms;
    assert_eq!(
        longer,
        a.entry("/a", &id).unwrap().claim.unwrap().lease_until_ms
    );

    // Released on A: B stops showing it.
    assert!(a.release("/a", &id, &agent));
    a.tick();
    b.tick();
    assert!(b.entry("/b", &id).unwrap().claim.is_none());

    // A lease that runs out needs nobody to say so.
    a.now += 1_000;
    assert!(a.claim("/a", &id, &agent));
    a.tick();
    b.tick();
    let held = b.entry("/b", &id).unwrap();
    assert!(held.live_claim(b.now).is_some());
    assert!(held.live_claim(b.now + 5 * 3_600_000).is_none());

    let mut devs = vec![a, b];
    settle(&mut devs, &cloud, "claims");
    assert_converged(&devs, &[P1], "claims");
}

#[test]
fn two_claims_at_once_settle_on_one_holder_everywhere() {
    let cloud = Cloud::shared(44);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    let id = a.add("/a", "one task, two Agents");
    a.tick();
    b.tick();

    // Neither Mac knows about the other's claim (the claim is advice, not a lock).
    assert!(a.claim("/a", &id, &cursor("sa")));
    b.now = a.now + 5_000;
    assert!(b.claim("/b", &id, &claude("sb")));
    let mut devs = vec![a, b];
    settle(&mut devs, &cloud, "concurrent claims");
    let on_a = devs[0].entry("/a", &id).unwrap().claim.unwrap();
    let on_b = devs[1].entry("/b", &id).unwrap().claim.unwrap();
    assert_eq!(threads::claim_info(&on_a).ak, threads::claim_info(&on_b).ak);
    assert_eq!(on_a.at_ms, on_b.at_ms);
    assert_converged(&devs, &[P1], "concurrent claims");
}

#[test]
fn who_finished_a_todo_and_its_thread_reach_the_other_mac_and_survive_a_restore() {
    let cloud = Cloud::shared(45);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    let ship = a.add("/a", "ship the release");
    let docs = a.add("/a", "update the docs");
    a.tick();
    b.tick();

    let agent = cursor("sa");
    a.note("/a", &ship, &agent, "tagged v1.2");
    a.ask("/a", &ship, &agent, "Announce it?", &["Yes", "No"]);
    assert!(a.complete("/a", &ship, &agent));
    // B ticks the other one off.
    assert!(b.check_off("/b", &docs));
    for _ in 0..2 {
        a.tick();
        b.tick();
    }

    let done = b.finished("/b", &ship).expect("in B's history");
    assert_eq!(
        done.done_by,
        Some(Actor::Agent {
            agent_kind: "cursor".into(),
            session_id: None
        })
    );
    assert_eq!(done.done_how, Some(DoneHow::Agent));
    assert_eq!(done.thread.len(), 2, "a finished todo keeps its thread");
    let by_person = a.finished("/a", &docs).expect("in A's history");
    assert_eq!(by_person.done_by, Some(Actor::Human));
    assert_eq!(by_person.done_how, Some(DoneHow::Checked));

    // Restoring it on B brings the todo back on A with its thread.
    assert!(b.restore("/b", &ship));
    b.tick();
    a.tick();
    assert_eq!(a.entry("/a", &ship).unwrap().thread.len(), 2);

    let mut devs = vec![a, b];
    settle(&mut devs, &cloud, "completion");
    assert_converged(&devs, &[P1], "completion");
}

#[test]
fn only_remind_me_follows_the_todo_and_a_removed_note_disappears_everywhere() {
    let cloud = Cloud::shared(46);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    let id = a.add("/a", "call the landlord");
    a.tick();
    b.tick();

    assert!(a.set_reminder_only("/a", &id, true));
    let keep = a.note("/a", &id, &Actor::Human, "number is on the fridge");
    let drop = a.note("/a", &id, &Actor::Human, "never mind, wrong todo");
    a.tick();
    b.tick();
    assert!(b.entry("/b", &id).unwrap().reminder_only);
    assert_eq!(b.thread("/b", &id).len(), 2);

    assert!(b.remove_item("/b", &id, &drop));
    assert!(b.set_reminder_only("/b", &id, false));
    b.tick();
    a.tick();
    assert!(!a.entry("/a", &id).unwrap().reminder_only);
    let ids: Vec<String> = a.thread("/a", &id).into_iter().map(|i| i.id).collect();
    assert_eq!(ids, [keep]);

    let mut devs = vec![a, b];
    settle(&mut devs, &cloud, "reminder and removal");
    assert_converged(&devs, &[P1], "reminder and removal");
}

#[test]
fn the_replicas_of_one_project_on_a_mac_share_its_thread() {
    let cloud = Cloud::shared(47);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1)), ("/a-wt", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    let id = a.add("/a", "tidy the CI config");
    a.tick();
    b.tick();

    let ask = a.ask(
        "/a",
        &id,
        &cursor("sa"),
        "Drop the old runner?",
        &["Yes", "No"],
    );
    a.tick();
    let in_worktree = a.thread("/a-wt", &id);
    assert_eq!(in_worktree.len(), 1, "the worktree shows it after one tick");
    assert!(!in_worktree[0].remote, "the same Mac wrote it");

    // The person answers in the worktree; the other replica and the other Mac follow.
    assert!(a.answer("/a-wt", &id, &ask, "Yes"));
    a.tick();
    b.tick();
    for (d, key) in [(&a, "/a"), (&b, "/b")] {
        let item = d.thread(key, &id).into_iter().next().unwrap();
        assert!(item.asked().unwrap().answer.is_some(), "{}:{key}", d.name);
    }
    let mut devs = vec![a, b];
    settle(&mut devs, &cloud, "replicas");
    assert_converged(&devs, &[P1], "replicas");
}

// ---- crash injection ------------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    a_queue: Vec<String>,
    a_done: BTreeSet<String>,
    b_queue: Vec<String>,
    b_done: BTreeSet<String>,
    todo_records: usize,
    /// The thread of the todo both Macs wrote to, by what it says (ids and times differ per run).
    a_thread: Vec<String>,
    b_thread: Vec<String>,
    /// Its claim and "only remind me" mark.
    a_marks: String,
    b_marks: String,
    /// Whether the history entry of the todo that was finished carries the "only remind me" mark.
    a_done_mark: bool,
    b_done_mark: bool,
}

/// What a thread says, whichever ids and times its items got.
fn thread_texts(thread: &[ThreadItem]) -> Vec<String> {
    let mut out: Vec<String> = thread
        .iter()
        .map(|item| match &item.body {
            ThreadBody::Note(note) => format!("note: {}", note.text),
            ThreadBody::Question(asked) => format!(
                "question: {} -> {:?}",
                asked.question,
                asked.answer.as_ref().map(|a| a.selected.clone())
            ),
            ThreadBody::Unknown(_) => "unknown".to_string(),
        })
        .collect();
    out.sort();
    out
}

fn marks_text(d: &Device, key: &str, id: &str) -> String {
    let entry = d.entry(key, id).expect("the todo is queued");
    format!(
        "claim={:?} reminder_only={}",
        entry.live_claim(d.now).map(|c| threads::claim_info(c).ak),
        entry.reminder_only
    )
}

/// Two Macs edit concurrently (different fields of the same todos), then `who` ticks — crashing at the
/// given failpoints, one after the other — and everything settles.
fn crash_scenario(who: usize, crashes: &[u32]) -> (Outcome, u64) {
    let cloud = Cloud::shared(21);
    cloud.borrow_mut().page = 4;
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    for t in ["one", "two", "three"] {
        a.add("/a", t);
    }
    a.tick();
    b.tick();
    a.tick();

    let one = a.id_of("/a", "one");
    a.edit("/a", &one, "one!");
    let two = a.id_of("/a", "two");
    a.take("/a", &[two]);
    a.add("/a", "four");

    let three = b.id_of("/b", "three");
    b.remove("/b", &three);
    let two = b.id_of("/b", "two");
    b.edit("/b", &two, "two!");

    // A thread, a claim and a mark ride along with the edits: an Agent claims `one` on A and writes
    // to it, a person writes to it on B, and B marks `two` (which A finishes meanwhile).
    let agent = cursor("sa");
    assert!(a.claim("/a", &one, &agent));
    a.note("/a", &one, &agent, "plan");
    a.ask("/a", &one, &agent, "Ship it?", &["Yes", "No"]);
    let one_on_b = b.id_of("/b", "one");
    b.note("/b", &one_on_b, &Actor::Human, "remember the docs");
    assert!(b.set_reminder_only("/b", &two, true));

    let mut devs = vec![a, b];
    let mut seen = 0;
    for (i, &at) in crashes.iter().enumerate() {
        let fp = Failpoints::crash_at(at);
        let r = devs[who].tick_with(&fp);
        if i == 0 {
            seen = fp.seen();
        }
        match r {
            Ok(_) | Err(TickError::Crash(_)) => {}
            Err(e) => panic!("crash at {crashes:?}: unexpected error {e}"),
        }
    }
    if crashes.is_empty() {
        let fp = Failpoints::off();
        devs[who].tick_with(&fp).unwrap();
        seen = fp.seen();
    }
    settle(
        &mut devs,
        &cloud,
        &format!("crashes {crashes:?} on device {who}"),
    );
    assert_converged(
        &devs,
        &[P1],
        &format!("crashes {crashes:?} on device {who}"),
    );
    let todo_records = cloud
        .borrow()
        .records
        .values()
        .filter(|r| r.rtype == "Todo")
        .count();
    let out = Outcome {
        a_queue: devs[0].texts("/a"),
        a_done: devs[0].done_texts("/a"),
        b_queue: devs[1].texts("/b"),
        b_done: devs[1].done_texts("/b"),
        todo_records,
        a_thread: thread_texts(&devs[0].thread("/a", &one)),
        b_thread: thread_texts(&devs[1].thread("/b", &one)),
        a_marks: marks_text(&devs[0], "/a", &one),
        b_marks: marks_text(&devs[1], "/b", &one),
        a_done_mark: devs[0]
            .finished("/a", &two)
            .expect("finished")
            .reminder_only,
        b_done_mark: devs[1]
            .finished("/b", &two)
            .expect("finished")
            .reminder_only,
    };
    (out, seen)
}

#[test]
fn a_crash_at_any_point_converges_to_the_same_result() {
    for who in [0usize, 1] {
        let (expected, points) = crash_scenario(who, &[]);
        assert_eq!(expected.a_queue, ["one!", "four"], "{expected:?}");
        assert_eq!(expected.a_done, ["two!".to_string()].into(), "{expected:?}");
        assert_eq!(expected.a_queue, expected.b_queue);
        assert_eq!(expected.a_thread, expected.b_thread, "{expected:?}");
        assert_eq!(expected.a_thread.len(), 3, "{expected:?}");
        assert_eq!(expected.a_marks, expected.b_marks, "{expected:?}");
        assert_eq!(
            expected.a_marks, "claim=Some(\"cursor\") reminder_only=false",
            "{expected:?}"
        );
        assert!(expected.a_done_mark && expected.b_done_mark, "{expected:?}");
        assert!(
            points >= 6,
            "the tick should pass many failpoints, saw {points}"
        );
        for first in 0..points as u32 + 2 {
            let (got, _) = crash_scenario(who, &[first]);
            assert_eq!(got, expected, "crash at failpoint {first} on device {who}");
            // …and a second crash during the recovery.
            for second in [0u32, 1, 2, 4, 6, 9, 13] {
                let (got, _) = crash_scenario(who, &[first, second]);
                assert_eq!(
                    got, expected,
                    "crashes at {first} then {second} on device {who}"
                );
            }
        }
    }
}

// ---- random runs ----------------------------------------------------------------------------------

#[derive(Default, Clone)]
struct Model {
    queue: Vec<(String, String)>,
    done: BTreeMap<String, String>,
}

fn model_done(m: &Model) -> BTreeSet<(String, String)> {
    m.done.iter().map(|(i, t)| (i.clone(), t.clone())).collect()
}

/// One random user action on `key`, applied to the real file and to the model. Returns a description.
fn user_op(
    rng: &mut Rng,
    d: &Device,
    key: &str,
    m: &mut Model,
    counter: &mut usize,
    clears: bool,
) -> String {
    *counter += 1;
    let n = *counter;
    let roll = rng.below(100);
    let choice = match roll {
        0..=29 => "add",
        30..=44 => "remove",
        45..=59 => "edit",
        60..=74 => "reorder",
        75..=89 => "execute",
        90..=96 => "restore",
        97 if clears => "clear-history",
        98..=99 if clears => "clear-queue",
        _ => "add",
    };
    let choice = match choice {
        "remove" | "edit" | "execute" if m.queue.is_empty() => "add",
        "reorder" if m.queue.len() < 2 => "add",
        "restore" if m.done.is_empty() => "add",
        c => c,
    };
    match choice {
        "add" => {
            let text = format!("t{n}");
            let id = d.add(key, &text);
            m.queue.push((id, text.clone()));
            format!("add {text}")
        }
        "remove" => {
            let i = rng.below(m.queue.len());
            let (id, text) = m.queue.remove(i);
            assert!(d.remove(key, &id));
            format!("remove {text}")
        }
        "edit" => {
            let i = rng.below(m.queue.len());
            let text = format!("{}~{n}", m.queue[i].1.split('~').next().unwrap());
            assert!(d.edit(key, &m.queue[i].0, &text));
            m.queue[i].1 = text.clone();
            format!("edit -> {text}")
        }
        "reorder" => {
            let from = rng.below(m.queue.len());
            let to = rng.below(m.queue.len());
            let item = m.queue.remove(from);
            m.queue.insert(to, item);
            let ids: Vec<String> = m.queue.iter().map(|(i, _)| i.clone()).collect();
            d.reorder(key, &ids);
            format!("move {from} -> {to}")
        }
        "execute" => {
            let count = 1 + rng.below(m.queue.len().min(2));
            let mut picked: BTreeSet<usize> = BTreeSet::new();
            while picked.len() < count {
                picked.insert(rng.below(m.queue.len()));
            }
            let ids: Vec<String> = picked.iter().map(|&i| m.queue[i].0.clone()).collect();
            assert_eq!(d.take(key, &ids), count);
            let mut kept = Vec::new();
            let mut names = Vec::new();
            for (i, (id, text)) in m.queue.drain(..).enumerate() {
                if picked.contains(&i) {
                    names.push(text.clone());
                    m.done.insert(id, text);
                } else {
                    kept.push((id, text));
                }
            }
            m.queue = kept;
            format!("execute {names:?}")
        }
        "restore" => {
            let i = rng.below(m.done.len());
            let id = m.done.keys().nth(i).cloned().unwrap();
            let text = m.done.remove(&id).unwrap();
            assert!(d.restore(key, &id));
            m.queue.push((id, text.clone()));
            format!("restore {text}")
        }
        "clear-history" => {
            d.clear_history(key);
            m.done.clear();
            "clear history".into()
        }
        "clear-queue" => {
            d.clear_queue(key);
            m.queue.clear();
            "clear queue".into()
        }
        other => unreachable!("{other}"),
    }
}

/// One random action on a todo's thread or marks, on whatever this replica shows. Returns what it
/// did, or `None` when there was nothing to act on.
fn thread_op(rng: &mut Rng, d: &Device, key: &str, counter: &mut usize) -> Option<String> {
    let queue = d.queue(key);
    if queue.is_empty() {
        return None;
    }
    *counter += 1;
    let n = *counter;
    let (id, text) = queue[rng.below(queue.len())].clone();
    let agent = if rng.chance(50) {
        cursor(&format!("s{}", n % 3))
    } else {
        claude(&format!("s{}", n % 3))
    };
    let thread = d.thread(key, &id);
    Some(match rng.below(8) {
        0 | 1 => {
            d.try_note(key, &id, &agent, &format!("note {n}"))?;
            format!("note on {text}")
        }
        2 => {
            d.try_ask(key, &id, &agent, &format!("question {n}"), &["Yes", "No"])?;
            format!("ask on {text}")
        }
        3 | 4 => {
            let open = thread.iter().find(|i| i.is_open_question())?;
            let pick = if rng.chance(50) { "Yes" } else { "No" };
            d.answer(key, &id, &open.id, pick);
            format!("answer {pick} on {text}")
        }
        5 => {
            if thread.is_empty() {
                return None;
            }
            let item = &thread[rng.below(thread.len())];
            d.remove_item(key, &id, &item.id);
            format!("remove an item of {text}")
        }
        6 => {
            if rng.chance(60) {
                d.claim(key, &id, &agent);
                format!("claim {text}")
            } else {
                d.release(key, &id, &agent);
                format!("release {text}")
            }
        }
        _ => {
            let on = rng.chance(50);
            d.set_reminder_only(key, &id, on);
            format!("reminder_only={on} on {text}")
        }
    })
}

/// No concurrency at all: after every action everybody syncs, so the replicas must equal a plain
/// model of "one shared list" exactly — order included.
fn run_sequential(seed: u64, steps: usize) -> BTreeMap<String, usize> {
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut rng = Rng::new(seed);
    let cloud = Cloud::shared(seed);
    cloud.borrow_mut().page = 3;
    let mut devs = three_macs(&cloud);
    sync_all(&mut devs, "initial");

    let mut models: BTreeMap<&str, Model> =
        BTreeMap::from([(P1, Model::default()), (P2, Model::default())]);
    let mut solo: BTreeMap<(usize, String), Vec<(String, String)>> = BTreeMap::new();
    let mut log: Vec<String> = Vec::new();
    let mut counter = 0usize;

    for step in 0..steps {
        let ctx = format!("seed {seed} step {step}");
        if rng.chance(8) {
            // A local-only directory (no remote): never synced, never touched.
            let di = if rng.chance(50) { 0 } else { 2 };
            let key = devs[di]
                .dirs
                .iter()
                .find(|(_, p)| p.is_none())
                .unwrap()
                .0
                .clone();
            counter += 1;
            let text = format!("solo{counter}");
            let id = devs[di].add(&key, &text);
            solo.entry((di, key)).or_default().push((id, text));
            log.push(format!("#{step} solo add"));
        } else {
            let p = if rng.chance(75) { P1 } else { P2 };
            let mut options = Vec::new();
            for (di, d) in devs.iter().enumerate() {
                for key in d.keys_of(p) {
                    options.push((di, key));
                }
            }
            let (di, key) = options[rng.below(options.len())].clone();
            let model = models.get_mut(p).unwrap();
            let what = user_op(&mut rng, &devs[di], &key, model, &mut counter, true);
            let kind = what.split_whitespace().next().unwrap_or("?").to_string();
            *kinds.entry(kind).or_default() += 1;
            log.push(format!("#{step} {}:{key} {what}", devs[di].name));
        }
        sync_all(&mut devs, &ctx);

        let recent = || {
            log.iter()
                .rev()
                .take(6)
                .rev()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n  ")
        };
        for (p, model) in &models {
            for d in &devs {
                for key in d.keys_of(p) {
                    assert_eq!(
                        d.queue(&key),
                        model.queue,
                        "{ctx}: queue of {}:{key} differs from the model\n  {}",
                        d.name,
                        recent()
                    );
                    assert_eq!(
                        d.done(&key),
                        model_done(model),
                        "{ctx}: history of {}:{key} differs from the model\n  {}",
                        d.name,
                        recent()
                    );
                }
            }
        }
        for ((di, key), expected) in &solo {
            assert_eq!(
                &devs[*di].queue(key),
                expected,
                "{ctx}: local-only {key} changed"
            );
        }
    }
    assert_converged(&devs, &[P1, P2], &format!("seed {seed} end"));
    let st = devs[0].state();
    for expected in solo.values() {
        for (id, _) in expected {
            assert!(
                !st.entities.contains_key(id),
                "a local-only todo became an entity"
            );
        }
    }
    kinds
}

/// How many seeds a randomized test runs: `TODO_SYNC_SOAK=<n>` turns the suite into a soak run.
fn seeds(default: u64) -> u64 {
    std::env::var("TODO_SYNC_SOAK")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

#[test]
fn sequential_runs_match_a_plain_list_model() {
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for seed in 1..=seeds(6) {
        for (k, n) in run_sequential(seed, 90) {
            *kinds.entry(k).or_default() += n;
        }
    }
    // The run must actually have exercised every kind of action.
    for kind in ["add", "remove", "edit", "move", "execute", "restore"] {
        assert!(
            kinds.get(kind).copied().unwrap_or(0) > 0,
            "no {kind} was generated: {kinds:?}"
        );
    }
}

#[derive(Default)]
struct IdOps {
    project: &'static str,
    removed: bool,
    executed: bool,
    restored: bool,
}

/// Concurrent edits on three Macs with offline spells, lost acknowledgements, redelivery, token expiry,
/// skewed clocks and crashes at random failpoints; afterwards everything must converge, and todos nobody
/// touched (or only removed, or only executed) must be in the state that implies.
fn run_chaos(seed: u64, steps: usize) {
    let mut rng = Rng::new(seed ^ 0x5eed);
    let cloud = Cloud::shared(seed);
    cloud.borrow_mut().page = 3;
    let mut devs = three_macs(&cloud);
    let rough = Faults {
        offline: 12,
        lost_ack: 8,
        redeliver: 20,
        expire: 3,
    };
    cloud.borrow_mut().faults = rough.clone();

    let mut ids: HashMap<String, IdOps> = HashMap::new();
    let mut solo: BTreeMap<(usize, String), Vec<(String, String)>> = BTreeMap::new();
    let mut counter = 0usize;
    let mut log: Vec<String> = Vec::new();
    let mut crashes = 0usize;
    let mut thread_ops = 0usize;

    for step in 0..steps {
        let di = rng.below(devs.len());
        match rng.below(100) {
            0..=44 => {
                let (key, identity) = devs[di].dirs[rng.below(devs[di].dirs.len())].clone();
                counter += 1;
                match identity {
                    None => {
                        // Local-only directory: add or remove, tracked exactly.
                        let list = solo.entry((di, key.clone())).or_default();
                        if list.is_empty() || rng.chance(70) {
                            let text = format!("solo{counter}");
                            let id = devs[di].add(&key, &text);
                            list.push((id, text));
                        } else {
                            let (id, _) = list.remove(rng.below(list.len()));
                            assert!(devs[di].remove(&key, &id));
                        }
                    }
                    Some(identity) => {
                        let project: &'static str = if identity == P1 { P1 } else { P2 };
                        // Some of the time the action is on a thread or a mark, not on the list.
                        if rng.chance(30) {
                            if let Some(what) = thread_op(&mut rng, &devs[di], &key, &mut counter) {
                                thread_ops += 1;
                                log.push(format!("#{step} {}:{key} {what}", devs[di].name));
                                continue;
                            }
                        }
                        // Act on what this Mac currently shows.
                        let mut model = Model {
                            queue: devs[di].queue(&key),
                            done: devs[di].done(&key).into_iter().collect(),
                        };
                        let before = model.clone();
                        let what =
                            user_op(&mut rng, &devs[di], &key, &mut model, &mut counter, false);
                        log.push(format!("#{step} {}:{key} {what}", devs[di].name));
                        // Record which todos were touched how.
                        let now_ids: BTreeSet<&String> =
                            model.queue.iter().map(|(i, _)| i).collect();
                        for (id, _) in &model.queue {
                            let e = ids.entry(id.clone()).or_default();
                            e.project = project;
                            if before.done.contains_key(id) {
                                e.restored = true;
                            }
                        }
                        for (id, _) in &before.queue {
                            if !now_ids.contains(id) {
                                let e = ids.entry(id.clone()).or_default();
                                e.project = project;
                                if model.done.contains_key(id) {
                                    e.executed = true;
                                } else {
                                    e.removed = true;
                                }
                            }
                        }
                    }
                }
            }
            45..=89 => {
                let fp = if rng.chance(10) {
                    Failpoints::crash_at(rng.below(30) as u32)
                } else {
                    Failpoints::off()
                };
                match devs[di].tick_with(&fp) {
                    Ok(_) => {}
                    Err(TickError::Crash(_)) => crashes += 1,
                    Err(TickError::Net(super::transport::NetError::TokenExpired)) => {}
                    Err(e) => panic!(
                        "seed {seed} step {step}: {} tick failed: {e}",
                        devs[di].name
                    ),
                }
            }
            90..=94 => {
                devs[di].now += rng.below(180_000) as u64;
            }
            _ => {
                cloud.borrow_mut().faults = if rng.chance(50) {
                    Faults::default()
                } else {
                    rough.clone()
                };
            }
        }
    }

    let ctx = format!("seed {seed} ({crashes} crashes)");
    assert!(
        thread_ops > 0,
        "{ctx}: no thread or mark action was generated"
    );
    settle(&mut devs, &cloud, &ctx);
    assert_converged(&devs, &[P1, P2], &ctx);

    let st = devs[0].state();
    let recent = || {
        log.iter()
            .rev()
            .take(12)
            .rev()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n  ")
    };
    for (id, ops) in &ids {
        let Some(rec) = st.entities.get(id) else {
            // Added and removed again between two syncs: nobody ever needed to hear about it.
            assert!(
                ops.removed && !ops.executed && !ops.restored,
                "{ctx}: todo {id} never reached the entities\n  {}",
                recent()
            );
            continue;
        };
        assert_eq!(rec.e.p, ops.project, "{ctx}: todo {id} changed project");
        let touched = ops.removed || ops.executed || ops.restored;
        if !touched {
            assert_eq!(
                rec.e.st.v,
                St::Pending,
                "{ctx}: untouched todo {id} is not pending\n  {}",
                recent()
            );
        } else if ops.removed && !ops.executed && !ops.restored {
            assert_eq!(
                rec.e.st.v,
                St::Deleted,
                "{ctx}: removed todo {id} came back\n  {}",
                recent()
            );
        } else if ops.executed && !ops.removed && !ops.restored {
            assert_eq!(
                rec.e.st.v,
                St::Done,
                "{ctx}: executed todo {id} is not done\n  {}",
                recent()
            );
        }
    }
    for ((di, key), expected) in &solo {
        assert_eq!(
            &devs[*di].queue(key),
            expected,
            "{ctx}: local-only {key} changed"
        );
        for (id, _) in expected {
            assert!(
                !st.entities.contains_key(id),
                "{ctx}: a local-only todo became an entity"
            );
        }
    }
}

#[test]
fn chaotic_runs_converge() {
    for seed in 1..=seeds(10) {
        run_chaos(seed, 260);
    }
}

#[test]
fn trimming_the_history_locally_never_resurrects_or_deletes_elsewhere() {
    // A keeps two history entries, B keeps all of them; both keep executing and syncing.
    let cloud = Cloud::shared(30);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.env.history_limit = 2;
    a.enable();
    b.enable();
    let mut rng = Rng::new(30);
    let mut counter = 0usize;
    for step in 0..40 {
        let on_a = rng.chance(50);
        let (d, key) = if on_a { (&a, "/a") } else { (&b, "/b") };
        // Act on what this Mac shows (A's history is trimmed).
        let mut shown = Model {
            queue: d.queue(key),
            done: d.done(key).into_iter().collect(),
        };
        user_op(&mut rng, d, key, &mut shown, &mut counter, false);
        a.tick();
        b.tick();
        a.tick();
        b.tick();
        assert_eq!(
            a.queue("/a"),
            b.queue("/b"),
            "step {step}: queues must agree"
        );
        let a_done = a.done("/a");
        assert!(
            a_done.len() <= 2,
            "step {step}: A's history exceeds its limit"
        );
        assert!(
            a_done.is_subset(&b.done("/b")),
            "step {step}: A's trimmed history must be a subset of B's"
        );
    }
}

// ---- cost of the local phase ----------------------------------------------------------------------

fn median(mut xs: Vec<f64>) -> f64 {
    xs.sort_by(|a, b| a.partial_cmp(b).expect("no NaN"));
    xs[xs.len() / 2]
}

/// Plan V8: the local phase runs in front of every read (CLI, popup, Stop card, whats-next), so it has to
/// stay cheap on the stress tier of spec §9.9 — 200 projects, 2000 todos, 2000 history entries.
/// Not part of the normal run (the numbers only mean something when optimized):
/// `cargo test --release local_phase -- --ignored --nocapture`
#[test]
#[ignore = "benchmark"]
fn the_local_phase_is_cheap_on_stress_data() {
    use std::time::Instant;

    let cloud = Cloud::shared(99);
    cloud.borrow_mut().page = 500;
    let dirs: Vec<(String, String)> = (0..200)
        .map(|i| (format!("/p/{i}"), format!("github.com/acme/p{i}")))
        .collect();
    let pairs: Vec<(&str, Option<&str>)> = dirs
        .iter()
        .map(|(k, p)| (k.as_str(), Some(p.as_str())))
        .collect();
    let mut a = Device::new("A", &cloud, &pairs);
    a.enable();

    let mut file = TodoFile::default();
    for (n, (key, _)) in dirs.iter().enumerate() {
        let queue: Vec<todos::TodoEntry> = (0..10)
            .map(|j| todos::TodoEntry {
                id: uuid::Uuid::new_v4().to_string(),
                text: format!(
                    "project {n} todo {j}: a sentence about as long as a real task description"
                ),
                created_at_ms: 1_000 + j as u64,
                agent_kind: None,
                attachments: vec![],
                ..Default::default()
            })
            .collect();
        let history: Vec<todos::DoneTodoEntry> = (0..10)
            .map(|j| todos::DoneTodoEntry {
                id: uuid::Uuid::new_v4().to_string(),
                text: format!(
                    "project {n} done {j}: a sentence about as long as a real task description"
                ),
                created_at_ms: 500 + j as u64,
                agent_kind: None,
                done_at_ms: 2_000 + j as u64,
                attachments: vec![],
                ..Default::default()
            })
            .collect();
        file.projects.insert(key.clone(), queue);
        file.history.insert(key.clone(), history);
    }
    let session = todos::Session::open(&a.env.todos_path, &a.env.todos_lock);
    assert!(session.write(file));
    drop(session);
    let size = std::fs::metadata(&a.env.todos_path).unwrap().len();

    let t = Instant::now();
    a.tick();
    let first = t.elapsed();
    let t = Instant::now();
    a.tick();
    let second = t.elapsed();

    let mut local = Vec::new();
    for _ in 0..30 {
        let t = Instant::now();
        let r = a.read_only();
        local.push(t.elapsed().as_secs_f64() * 1000.0);
        assert!(!r.file_changed);
    }
    let mut baseline = Vec::new();
    for _ in 0..30 {
        let t = Instant::now();
        let f = todos::read_checked_at(&a.env.todos_path).unwrap();
        baseline.push(t.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(f.projects.len(), 200);
    }
    println!(
        "todos.json {} KiB, first sync {:?}, idle tick {:?}",
        size / 1024,
        first,
        second
    );
    println!(
        "local phase (idle): median {:.1} ms; reading todos.json alone: median {:.1} ms",
        median(local),
        median(baseline)
    );

    // What the iCloud mode of the todos window reads on open: the sidecar, grouped by project.
    let state_size = std::fs::metadata(a.env.dir.join("state.json"))
        .map(|m| m.len())
        .unwrap_or(0);
    let mut listing = Vec::new();
    for _ in 0..30 {
        let t = Instant::now();
        let projects = super::service::projects_with(&a.env);
        listing.push(t.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(projects.len(), 200);
    }
    println!(
        "state.json {} KiB; todo_sync_projects: median {:.1} ms",
        state_size / 1024,
        median(listing)
    );
}

// ---- hooks and the production helper -----------------------------------------------------------

/// What the real client does when the helper app cannot be used: the account step fails, softly.
struct Failing(NetError);

impl Transport for Failing {
    fn account(&mut self) -> Result<AccountInfo, NetError> {
        Err(self.0.clone())
    }
    fn ensure(&mut self) -> Result<(), NetError> {
        unreachable!("the account step already failed")
    }
    fn fetch(&mut self, _token: Option<&str>) -> Result<FetchPage, NetError> {
        unreachable!("the account step already failed")
    }
    fn save(&mut self, _records: &[OutRecord]) -> Result<Vec<SaveResult>, NetError> {
        unreachable!("the account step already failed")
    }
    fn delete_zone(&mut self) -> Result<(), NetError> {
        unreachable!("the account step already failed")
    }
}

impl Device {
    /// One tick through a transport of the test's choosing, `after_ms` later than the last one.
    fn tick_via<T: Transport>(
        &mut self,
        transport: &mut T,
        opts: &Opts,
        after_ms: u64,
    ) -> TickReport {
        self.now += after_ms;
        tick::full(
            &self.env,
            &self.resolver,
            transport,
            &self.keys,
            self.now,
            &Failpoints::off(),
            opts,
        )
        .expect("tick")
    }
}

#[test]
fn a_helper_that_is_gone_is_soft_and_everything_local_still_happens() {
    let cloud = Cloud::shared(10);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    a.enable();
    a.add("/a", "one");
    a.tick();

    a.add("/a", "two");
    let mut gone = Failing(NetError::Unavailable(
        "the sync helper is not running".into(),
    ));
    let r = a.tick_via(&mut gone, &Opts::default(), 1_000);
    assert_eq!(
        r.unavailable.as_deref(),
        Some("the sync helper is not running")
    );
    assert!(!r.offline && !r.timed_out && r.paused.is_none(), "{r:?}");
    // The edit became an entity that waits for the cloud; nothing was lost.
    assert_eq!(a.state().entities.values().filter(|e| e.dirty).count(), 1);
    assert_eq!(a.texts("/a"), ["one", "two"]);

    // The helper is back: the waiting entity goes out.
    let r = a.tick();
    assert_eq!(r.pushed, 1, "{r:?}");
    assert_eq!(a.state().entities.values().filter(|e| e.dirty).count(), 0);
}

#[test]
fn a_call_that_ran_out_of_time_is_not_an_outage() {
    let cloud = Cloud::shared(11);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    a.enable();
    a.add("/a", "one");
    a.tick();

    let mut slow = Failing(NetError::TimedOut);
    let r = a.tick_via(&mut slow, &Opts::default(), 1_000);
    assert!(
        r.timed_out && !r.offline && r.unavailable.is_none(),
        "{r:?}"
    );
    assert!(a.state().paused.is_none());
}

#[test]
fn a_recent_pull_lets_whats_next_skip_the_network_but_not_the_local_phase() {
    let cloud = Cloud::shared(12);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1)), ("/a2", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    b.add("/b", "from b");
    b.tick();
    a.tick();
    assert_eq!(a.texts("/a2"), ["from b"]);

    let fresh = Opts {
        deadline: None,
        fresh_within_ms: Some(20_000),
    };
    // 5 s after the pull: nothing is fetched, yet this Mac's own edit is already an entity.
    a.add("/a", "local edit");
    let fetches = cloud.borrow().fetches;
    let mut mem = MemTransport::new(&cloud);
    let r = a.tick_via(&mut mem, &fresh, 5_000);
    assert!(r.fresh && !r.pulled && r.pushed == 0, "{r:?}");
    assert_eq!(cloud.borrow().fetches, fetches);
    assert_eq!(a.state().entities.values().filter(|e| e.dirty).count(), 1);

    // 30 s after: stale, so it pulls (and, being allowed to, pushes).
    let r = a.tick_via(&mut mem, &fresh, 25_000);
    assert!(r.pulled && !r.fresh && r.pushed == 1, "{r:?}");

    // A device that never completed a pull is never "fresh".
    let c_cloud = Cloud::shared(13);
    let mut c = Device::new("C", &c_cloud, &[("/c", Some(P1))]);
    c.enable();
    let mut mem = MemTransport::new(&c_cloud);
    let r = c.tick_via(&mut mem, &fresh, 0);
    assert!(r.pulled && !r.fresh, "{r:?}");
}

#[test]
fn a_tick_with_a_deadline_does_not_queue_behind_a_running_one() {
    let cloud = Cloud::shared(14);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    a.enable();
    a.tick();

    let _running = super::store::lock_blocking(&a.env.dir).unwrap();
    let started = std::time::Instant::now();
    let opts = Opts {
        deadline: Some(started + Duration::from_millis(150)),
        fresh_within_ms: None,
    };
    let mut mem = MemTransport::new(&cloud);
    let r = a.tick_via(&mut mem, &opts, 1_000);
    assert!(r.busy && !r.pulled, "{r:?}");
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn renaming_a_mac_reaches_the_other_macs() {
    let cloud = Cloud::shared(15);
    let mut a = Device::new("Studio", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("Air", &cloud, &[("/b", Some(P1))]);
    a.enable();
    b.enable();
    a.tick();
    b.tick();

    a.env.device_name = "Office Studio".to_string();
    a.tick();
    b.tick();
    assert_eq!(a.state().device_name, "Office Studio");
    let names: BTreeSet<String> = b.state().devices.values().map(|d| d.name.clone()).collect();
    assert!(
        names.contains("Office Studio") && !names.contains("Studio"),
        "{names:?}"
    );

    // An empty configured name keeps the stored one.
    a.env.device_name = String::new();
    a.tick();
    assert_eq!(a.state().device_name, "Office Studio");
}

// ---- projects without a directory here (virtual keys) ---------------------------------------------

fn virtual_key(identity: &str) -> String {
    super::cloudkeys::key_of(identity)
}

#[test]
fn a_project_without_a_directory_here_shows_up_under_a_virtual_key_and_can_be_edited() {
    let cloud = Cloud::shared(31);
    let mut a = Device::new("Studio", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("Air", &cloud, &[]);
    a.enable();
    b.enable();
    for t in ["one", "two", "three"] {
        a.add("/a", t);
    }
    a.tick();

    let r = b.tick();
    assert!(r.pulled && r.file_changed, "{r:?}");
    let vk = virtual_key(P1);
    assert_eq!(b.texts(&vk), ["one", "two", "three"]);
    assert!(
        b.state().links.contains_key(&vk),
        "the replica is linked like a directory"
    );

    // Everything the window offers works on it: add, edit, complete, reorder, delete.
    b.add(&vk, "four");
    let one = b.id_of(&vk, "one");
    b.edit(&vk, &one, "one!");
    let two = b.id_of(&vk, "two");
    b.take(&vk, std::slice::from_ref(&two));
    let four = b.id_of(&vk, "four");
    let three = b.id_of(&vk, "three");
    b.reorder(&vk, &[four.clone(), one.clone(), three.clone()]);
    b.tick();
    a.tick();
    assert_eq!(a.texts("/a"), ["four", "one!", "three"]);
    assert_eq!(
        a.done_texts("/a"),
        ["two".to_string()].into(),
        "completed on the other Mac"
    );

    // …and back again.
    let three_on_a = a.id_of("/a", "three");
    a.remove("/a", &three_on_a);
    a.tick();
    b.tick();
    assert_eq!(b.texts(&vk), ["four", "one!"]);
    assert_eq!(b.done_texts(&vk), ["two".to_string()].into());

    // A Mac with a virtual replica is not counted as having the project.
    let b_id = b.state().device_id;
    let a_state = a.state();
    assert!(
        a_state.devices[&b_id].projects.is_empty(),
        "{:?}",
        a_state.devices[&b_id]
    );
    let a_id = a_state.device_id.clone();
    assert_eq!(a_state.devices[&a_id].projects, [P1.to_string()]);
    assert_idle(&mut [a, b]);
}

/// Nothing left to do anywhere (every device's next tick is a no-op).
fn assert_idle(devs: &mut [Device]) {
    for _ in 0..2 {
        for d in devs.iter_mut() {
            d.tick();
        }
    }
    for d in devs.iter_mut() {
        let r = d.tick();
        assert!(
            !r.file_changed && r.pushed == 0 && r.merged == 0 && r.conflicts == 0 && r.unacked == 0,
            "{} was not idle: {r:?}",
            d.name
        );
    }
}

#[test]
fn a_project_that_is_all_done_keeps_its_history_under_the_virtual_key() {
    let cloud = Cloud::shared(32);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[]);
    a.enable();
    b.enable();
    let id = a.add("/a", "ship it");
    a.take("/a", &[id]);
    a.tick();
    b.tick();
    let vk = virtual_key(P1);
    assert!(b.texts(&vk).is_empty());
    assert_eq!(b.done_texts(&vk), ["ship it".to_string()].into());

    // Restoring it from the history there brings it back everywhere.
    let id = b.id_of(&vk, "ship it");
    assert!(b.restore(&vk, &id));
    b.tick();
    a.tick();
    assert_eq!(a.texts("/a"), ["ship it"]);
}

#[test]
fn a_directory_that_appears_takes_the_replica_over_without_losing_a_pending_edit() {
    let cloud = Cloud::shared(33);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[]);
    a.enable();
    b.enable();
    for t in ["one", "two"] {
        a.add("/a", t);
    }
    a.tick();
    b.tick();
    let vk = virtual_key(P1);
    assert_eq!(b.texts(&vk), ["one", "two"]);

    // An edit that has not been through a tick yet, then the repository is cloned on B.
    b.add(&vk, "mine");
    b.give_directory("/b", P1);
    let r = b.tick();
    assert!(r.file_changed, "{r:?}");

    assert_eq!(b.texts("/b"), ["one", "two", "mine"]);
    let file = b.file();
    assert!(
        !file.projects.contains_key(&vk) && !file.history.contains_key(&vk),
        "the replica is gone: {:?}",
        file.projects.keys().collect::<Vec<_>>()
    );
    let s = b.state();
    assert!(!s.links.contains_key(&vk) && !s.snapshot.contains_key(&vk));
    assert_eq!(s.links["/b"].p.as_deref(), Some(P1));

    a.tick();
    assert_eq!(a.texts("/a"), ["one", "two", "mine"]);
    let entities = a
        .state()
        .entities
        .values()
        .filter(|r| r.e.p == P1 && r.e.st.v == St::Pending)
        .count();
    assert_eq!(entities, 3, "adopting the replica created no duplicates");
    assert_idle(&mut [a, b]);
}

#[test]
fn removing_a_project_from_icloud_empties_every_mac_and_nothing_else() {
    let cloud = Cloud::shared(34);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1)), ("/a2", Some(P2))]);
    let mut b = Device::new("B", &cloud, &[("/b2", Some(P2))]);
    let mut c = Device::new("C", &cloud, &[("/c", Some(P1))]);
    for d in [&a, &b, &c] {
        d.enable();
    }
    a.add("/a", "keep me not");
    let done = a.add("/a", "finished");
    a.take("/a", &[done]);
    a.add("/a2", "tools");
    a.tick();
    b.tick();
    c.tick();
    let vk = virtual_key(P1);
    assert_eq!(b.texts(&vk), ["keep me not"]);

    assert_eq!(a.remove_project(P1), 2, "the todo and the finished one");
    assert!(
        a.texts("/a").is_empty() && a.done("/a").is_empty(),
        "at once"
    );
    assert_eq!(a.texts("/a2"), ["tools"], "other projects are untouched");
    a.tick();
    b.tick();
    c.tick();

    assert!(b.texts(&vk).is_empty() && b.done(&vk).is_empty());
    assert!(!b.file().projects.contains_key(&vk), "the replica is gone");
    assert!(c.texts("/c").is_empty() && c.done("/c").is_empty());
    assert_eq!(b.texts("/b2"), ["tools"]);
    assert_eq!(
        c.state()
            .entities
            .values()
            .filter(|r| r.e.st.v == St::Deleted)
            .count(),
        2
    );

    // Removing is not a ban: a todo added afterwards starts the project again.
    c.add("/c", "fresh start");
    c.tick();
    a.tick();
    b.tick();
    assert_eq!(a.texts("/a"), ["fresh start"]);
    assert_eq!(b.texts(&vk), ["fresh start"]);
    assert_eq!(a.remove_project("github.com/acme/unknown"), 0);
}

#[test]
fn clearing_the_history_of_a_virtual_project_clears_it_everywhere() {
    let cloud = Cloud::shared(35);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[]);
    a.enable();
    b.enable();
    for t in ["x", "y"] {
        let id = a.add("/a", t);
        a.take("/a", &[id]);
    }
    a.add("/a", "open");
    a.tick();
    b.tick();
    let vk = virtual_key(P1);
    assert_eq!(b.done_texts(&vk).len(), 2);

    assert_eq!(b.clear_history(&vk), 2);
    b.tick();
    a.tick();
    assert!(a.done("/a").is_empty(), "T16: clearing is global");
    assert_eq!(a.texts("/a"), ["open"]);
}

/// The hand-over, crashed at every failpoint (and twice): B edits its replica, then gets a directory.
fn handover_scenario(crashes: &[u32]) -> (Outcome, u64) {
    let cloud = Cloud::shared(36);
    cloud.borrow_mut().page = 4;
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[]);
    a.enable();
    b.enable();
    for t in ["one", "two", "three"] {
        a.add("/a", t);
    }
    a.tick();
    b.tick();
    let vk = virtual_key(P1);
    b.add(&vk, "four");
    let two = b.id_of(&vk, "two");
    b.take(&vk, &[two]);
    let one = b.id_of(&vk, "one");
    b.edit(&vk, &one, "one!");
    b.give_directory("/b", P1);

    let mut devs = vec![a, b];
    let mut seen = 0;
    for (i, &at) in crashes.iter().enumerate() {
        let fp = Failpoints::crash_at(at);
        let r = devs[1].tick_with(&fp);
        if i == 0 {
            seen = fp.seen();
        }
        match r {
            Ok(_) | Err(TickError::Crash(_)) => {}
            Err(e) => panic!("crash at {crashes:?}: unexpected error {e}"),
        }
    }
    if crashes.is_empty() {
        let fp = Failpoints::off();
        devs[1].tick_with(&fp).unwrap();
        seen = fp.seen();
    }
    let ctx = format!("hand-over, crashes {crashes:?}");
    settle(&mut devs, &cloud, &ctx);
    assert_converged(&devs, &[P1], &ctx);
    assert!(
        !devs[1].file().projects.contains_key(&vk) && !devs[1].state().links.contains_key(&vk),
        "{ctx}: the replica must be gone"
    );
    let todo_records = cloud
        .borrow()
        .records
        .values()
        .filter(|r| r.rtype == "Todo")
        .count();
    let out = Outcome {
        a_queue: devs[0].texts("/a"),
        a_done: devs[0].done_texts("/a"),
        b_queue: devs[1].texts("/b"),
        b_done: devs[1].done_texts("/b"),
        todo_records,
        a_thread: Vec::new(),
        b_thread: Vec::new(),
        a_marks: String::new(),
        b_marks: String::new(),
        a_done_mark: false,
        b_done_mark: false,
    };
    (out, seen)
}

#[test]
fn a_crash_while_a_directory_takes_over_a_replica_converges_to_the_same_result() {
    let (expected, points) = handover_scenario(&[]);
    assert_eq!(expected.a_queue, ["one!", "three", "four"], "{expected:?}");
    assert_eq!(expected.a_done, ["two".to_string()].into(), "{expected:?}");
    assert_eq!(expected.a_queue, expected.b_queue);
    assert_eq!(expected.a_done, expected.b_done);
    assert!(points >= 6, "saw only {points} failpoints");
    for first in 0..points as u32 + 2 {
        let (got, _) = handover_scenario(&[first]);
        assert_eq!(got, expected, "crash at failpoint {first}");
        for second in [0u32, 1, 3, 6, 10] {
            let (got, _) = handover_scenario(&[first, second]);
            assert_eq!(got, expected, "crashes at {first} then {second}");
        }
    }
}

// ---- what the window asks the service ------------------------------------------------------------

/// What the service sees of a simulated Mac: its own directories and their identities, no
/// processes. Nothing in these tests reaches the real machine's workspaces or git configs.
impl super::service::Effects for Device {
    fn launch_helper(&self) {}

    fn spawn_tick(&self, reason: &str) {
        self.spawned.borrow_mut().push(reason.to_string());
    }

    fn resolver(&self) -> &dyn super::identity::IdentityResolver {
        &self.resolver
    }

    fn known_keys(&self, current: Option<&str>) -> Vec<String> {
        let mut keys = self.keys.clone();
        keys.extend(current.filter(|p| !p.is_empty()).map(str::to_string));
        keys.sort();
        keys.dedup();
        keys
    }
}

#[test]
fn the_window_can_list_projects_with_their_macs_and_where_todos_came_from() {
    use super::model::Att;
    use super::service::{self, AttachmentHint, ProjectDetails};

    let cloud = Cloud::shared(37);
    let mut a = Device::new(
        "Studio",
        &cloud,
        &[("/a", Some(P1)), ("/a-wt", Some(P1)), ("/a2", Some(P2))],
    );
    let mut b = Device::new("Air", &cloud, &[]);
    let mut c = Device::new("Mini", &cloud, &[("/c", Some(P1))]);
    for d in [&a, &b, &c] {
        d.enable();
    }
    let one = a.add("/a", "from studio");
    let two = a.add("/a", "finish me");
    a.take("/a", std::slice::from_ref(&two));
    a.add("/a2", "tools");
    // Two rounds, so the device records reach everybody.
    for _ in 0..2 {
        a.tick();
        b.tick();
        c.tick();
    }
    let vk = virtual_key(P1);

    // Air has no directory of the project: it is the replica, and the others are where to work on it.
    let list = service::projects_with(&b.env);
    assert_eq!(list.len(), 2, "{list:?}");
    let p1 = list.iter().find(|p| p.identity == P1).unwrap();
    assert!(p1.keys.is_empty());
    assert_eq!(p1.cloud_key.as_deref(), Some(vk.as_str()));
    let macs: Vec<_> = p1
        .macs
        .iter()
        .map(|m| (m.name.as_str(), m.this_mac))
        .collect();
    assert_eq!(macs, [("Mini", false), ("Studio", false)]);

    // Studio has two directories of it, and they are one project.
    let list = service::projects_with(&a.env);
    let p1 = list.iter().find(|p| p.identity == P1).unwrap();
    assert_eq!(p1.keys, ["/a", "/a-wt"]);
    assert_eq!(p1.cloud_key, None);
    let macs: Vec<_> = p1
        .macs
        .iter()
        .map(|m| (m.name.as_str(), m.this_mac))
        .collect();
    assert_eq!(macs, [("Studio", true), ("Mini", false)]);
    let p2 = list.iter().find(|p| p.identity == P2).unwrap();
    assert_eq!(p2.keys, ["/a2"]);
    assert_eq!(p2.macs.len(), 1);

    // Where todos came from, seen from Air and from Studio.
    let d = service::project_details_with(&b.env, &vk);
    assert_eq!(d.created_on.get(&one).map(String::as_str), Some("Studio"));
    assert_eq!(d.created_on.len(), 1, "only pending todos carry an origin");
    assert_eq!(d.done_on.len(), 1);
    assert_eq!(
        d.done_on[&two],
        service::Origin {
            device: "Studio".into(),
            this_mac: false
        }
    );
    assert!(d.attachments.is_empty());
    let d = service::project_details_with(&a.env, "/a-wt");
    assert!(d.created_on.is_empty(), "everything here began here");
    assert!(d.done_on[&two].this_mac);
    assert_eq!(
        service::project_details_with(&a.env, "/nowhere"),
        ProjectDetails::default()
    );

    // An attachment hint from another Mac shows as "N files on Studio"; one's own is not a hint.
    let a_id = a.state().device_id;
    let mut s = b.state();
    let h = s.stamp(b.now);
    s.entities.get_mut(&one).unwrap().e.att = Some(Att {
        n: 2,
        names: vec!["shot.png".into()],
        dev: a_id,
        h,
    });
    super::store::save(&b.env.dir, &s).unwrap();
    let d = service::project_details_with(&b.env, &vk);
    assert_eq!(
        d.attachments[&one],
        AttachmentHint {
            count: 2,
            device: "Studio".into()
        }
    );
}

#[test]
fn removing_a_project_from_the_window_goes_through_the_service() {
    use super::service;

    let cloud = Cloud::shared(38);
    let mut a = Device::new("A", &cloud, &[("/a", Some(P1))]);
    let mut b = Device::new("B", &cloud, &[]);
    a.enable();
    b.enable();
    a.add("/a", "one");
    a.add("/a", "two");
    a.tick();
    b.tick();
    let vk = virtual_key(P1);

    // Asked by the key of the replica, as the window does for a project this Mac has no directory of.
    assert_eq!(service::remove_project_with(&b.env, &vk, &b).unwrap(), 2);
    assert_eq!(
        *b.spawned.borrow(),
        ["remove"],
        "the push is not left to the poll"
    );
    assert!(!b.file().projects.contains_key(&vk));
    assert!(!b.state().links.contains_key(&vk));
    b.tick();
    a.tick();
    assert!(a.texts("/a").is_empty());

    // Unknown keys and projects that are already empty change nothing and start nothing.
    b.spawned.borrow_mut().clear();
    assert_eq!(
        service::remove_project_with(&b.env, "/nowhere", &b).unwrap(),
        0
    );
    // A directory this Mac has is linked through this Mac's resolver, never by reading its disk.
    a.resolver.seen.borrow_mut().clear();
    assert_eq!(service::remove_project_with(&a.env, "/a", &a).unwrap(), 0);
    assert!(a.resolver.seen.borrow().iter().any(|k| k == "/a"));
    assert!(b.spawned.borrow().is_empty());
    assert!(a.spawned.borrow().is_empty());
}
