//! Resident Rex child docks. Only layout operations talk to Rex. Lifecycle broadcasts just
//! wake the connected pane, which can coalesce several changes into one in-memory snapshot.
use super::*;
use crate::agents::registry::{AgentRecord, AgentState, OwnedRexBlock};
use crate::agents::result::TurnOutcome;
use crate::integrations::rex_dock::{DockCheckIn, DockItem, DockSnapshot, DockStatus, Down};
use crate::integrations::terminal_placement::{ParentRexWindow, RexWindowKey};
use serde_json::{json, Value};
use tokio::sync::{mpsc, Notify};

#[cfg(target_os = "macos")]
use super::task_launch::WindowPlacement;
#[cfg(target_os = "macos")]
use crate::integrations::{
    rex,
    rex_dock::{layout, Up},
    terminal_focus,
    terminal_placement::{self, DiscoveredRexBlock, RexDockSpawnUpdate},
};

pub(super) type TrackedWindowChild = DockItem;

#[derive(Default)]
pub(in crate::daemon) struct RexDockManager {
    windows: Mutex<HashMap<RexWindowKey, Window>>,
    connected: AtomicUsize,
}

#[derive(serde::Serialize, serde::Deserialize, PartialEq)]
struct HandoffPeer {
    pid: u32,
    birth: String,
    instance_id: String,
    dock_block_id: String,
}

impl HandoffPeer {
    fn capture(info: &DockCheckIn) -> Option<Self> {
        Some(Self {
            pid: info.pid,
            birth: crate::daemon::recovery::process_birth(info.pid)?,
            instance_id: info.instance_id.clone(),
            dock_block_id: info.dock_block_id.clone(),
        })
    }
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone)]
struct NewSplitGuard {
    split_id: String,
    expected_ratio: f64,
    until: std::time::Instant,
    retries: u8,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Window {
    master_block_id: String,
    dock_block_id: Option<String>,
    // The live connection supplies the next checkpoint. Only a restored slot can be claimed.
    handoff_peer: Option<HandoffPeer>,
    #[serde(skip)]
    disconnected_dock_id: Option<String>,
    #[serde(skip)]
    dock_instance_id: Option<String>,
    #[serde(skip)]
    dock_tx: Option<mpsc::UnboundedSender<Down>>,
    active_block_id: Option<String>,
    detail_open: bool,
    last_applied_v_ratio: Option<f64>,
    manual_height_override: bool,
    #[serde(skip)]
    closing_intentionally: bool,
    child_blocks: Vec<TrackedWindowChild>,
    #[serde(skip)]
    events_abort: Option<tokio::task::AbortHandle>,
    #[serde(skip)]
    changed: Arc<Notify>,
    #[serde(skip)]
    toast: Option<String>,
    // A pending launch or a late hook must not resurrect a block Rex already removed.
    live_blocks: Option<Vec<String>>,
    #[cfg(any(target_os = "macos", test))]
    #[serde(skip)]
    last_master_rows: Option<usize>,
    #[cfg(any(target_os = "macos", test))]
    #[serde(skip)]
    last_chrome_rows: Option<usize>,
    #[cfg(any(target_os = "macos", test))]
    #[serde(skip)]
    guard_new_split: Option<NewSplitGuard>,
}

fn check_in_key(info: &DockCheckIn) -> RexWindowKey {
    (
        info.server.clone(),
        info.session_id.clone(),
        info.window_id.clone(),
    )
}

fn block_key(block: &OwnedRexBlock) -> RexWindowKey {
    (
        block.server.clone(),
        block.session_id.clone(),
        block.window_id.clone(),
    )
}

fn parent_window(key: &RexWindowKey, master: &str) -> ParentRexWindow {
    ParentRexWindow {
        server: key.0.clone(),
        session_id: key.1.clone(),
        window_id: key.2.clone(),
        parent_block_id: master.into(),
    }
}

impl Window {
    fn snapshot(&mut self, handoff: bool) -> DockSnapshot {
        DockSnapshot {
            items: self.child_blocks.clone(),
            active_block_id: self.active_block_id.clone(),
            detail_open: self.detail_open,
            toast: self.toast.take(),
            handoff,
        }
    }

    // Check-in and EOF can both arrive while a Rex command is in flight.
    #[cfg(any(target_os = "macos", test))]
    fn record_dock(&mut self, id: Option<&str>) {
        let Some(id) = id else { return };
        if self.dock_tx.is_none() && self.disconnected_dock_id.as_deref() != Some(id) {
            self.dock_block_id = Some(id.into());
            self.closing_intentionally = false;
        }
    }

    fn retain_live(&mut self, children: Vec<String>) {
        self.child_blocks
            .retain(|item| children.contains(&item.block_id));
        self.live_blocks = Some(children);
    }

    fn stop_events(&mut self) {
        if let Some(handle) = self.events_abort.take() {
            handle.abort();
        }
    }

    #[cfg(any(target_os = "macos", test))]
    fn chrome_rows(&self) -> usize {
        self.last_chrome_rows
            .unwrap_or(crate::integrations::rex_dock::layout::DEFAULT_CHROME_ROWS)
    }

    #[cfg(any(target_os = "macos", test))]
    fn preferred_ratio(&self) -> Option<f64> {
        self.manual_height_override
            .then_some(self.last_applied_v_ratio)
            .flatten()
    }

    #[cfg(any(target_os = "macos", test))]
    fn arm_new_split_guard(&mut self, split_id: Option<String>, ratio: Option<f64>, ttl: Duration) {
        self.guard_new_split = match (split_id, ratio) {
            (Some(split_id), Some(expected_ratio)) if (expected_ratio - 0.5).abs() > 0.015 => {
                Some(NewSplitGuard {
                    split_id,
                    expected_ratio,
                    until: std::time::Instant::now() + ttl,
                    retries: 0,
                })
            }
            _ => None,
        };
    }

    #[cfg(any(target_os = "macos", test))]
    fn has_active_new_split_guard(&self) -> bool {
        self.guard_new_split
            .as_ref()
            .is_some_and(|g| std::time::Instant::now() <= g.until && g.retries < 2)
    }

    #[cfg(any(target_os = "macos", test))]
    fn observe_vertical_ratio(&mut self, actual: Option<f64>) {
        let Some(actual) = actual else { return };
        if self.manual_height_override {
            self.last_applied_v_ratio = Some(actual);
            return;
        }
        match self.last_applied_v_ratio {
            Some(last) if (actual - last).abs() > 0.015 => {
                self.manual_height_override = true;
                self.last_applied_v_ratio = Some(actual);
            }
            None => {
                self.last_applied_v_ratio = Some(actual);
            }
            _ => {}
        }
    }

    #[cfg(any(target_os = "macos", test))]
    fn reset_height_state(&mut self) {
        self.guard_new_split = None;
        self.last_applied_v_ratio = None;
        self.manual_height_override = false;
    }

    fn merge(&mut self, item: DockItem, registered: bool) {
        if item.block_id == self.master_block_id
            || self.dock_block_id.as_ref() == Some(&item.block_id)
            || self
                .live_blocks
                .as_ref()
                .is_some_and(|live| !live.contains(&item.block_id))
        {
            return;
        }
        if let Some(existing) = self
            .child_blocks
            .iter_mut()
            .find(|i| i.block_id == item.block_id)
        {
            if registered {
                *existing = item;
            } else if existing.session_id.is_none() {
                existing.session_id = item.session_id;
                existing.status = item.status;
            }
        } else {
            self.child_blocks.push(item);
        }
    }
}

impl RexDockManager {
    // The caller has checked the kernel socket PID. An atomic install can remove the
    // executable path of the still-running pane, but cannot change its process birth.
    pub(super) fn claim_handoff(&self, info: &DockCheckIn) -> bool {
        let Some(peer) = HandoffPeer::capture(info) else {
            return false;
        };
        let mut windows = self.windows.lock().unwrap();
        let Some(w) = windows.get_mut(&check_in_key(info)) else {
            return false;
        };
        if w.dock_tx.is_some()
            || w.master_block_id != info.master_block_id
            || w.dock_block_id.as_ref() != Some(&info.dock_block_id)
            || w.handoff_peer.as_ref() != Some(&peer)
        {
            return false;
        }
        w.handoff_peer = None;
        true
    }

    pub(super) fn checkpoint(&self, store: &crate::daemon::recovery::Store) -> anyhow::Result<()> {
        // JSON object keys cannot represent the (server, session, window) tuple.
        let windows = self.windows.lock().unwrap();
        store.set_metadata("rex_docks_checkpoint", &windows.iter().collect::<Vec<_>>())
    }

    pub(super) fn restore(&self, store: &crate::daemon::recovery::Store) -> anyhow::Result<()> {
        if let Some(saved) = store
            .metadata::<Option<Vec<(RexWindowKey, Window)>>>("rex_docks_checkpoint")?
            .flatten()
        {
            *self.windows.lock().unwrap() = saved.into_iter().collect();
            store.set_metadata("rex_docks_checkpoint", &Option::<()>::None)?;
        }
        Ok(())
    }

    fn register(
        &self,
        key: &RexWindowKey,
        info: &DockCheckIn,
        tx: mpsc::UnboundedSender<Down>,
    ) -> Option<Arc<Notify>> {
        let peer = HandoffPeer::capture(info);
        let mut windows = self.windows.lock().unwrap();
        let w = windows.entry(key.clone()).or_default();
        if w.closing_intentionally && w.disconnected_dock_id.as_ref() == Some(&info.dock_block_id) {
            return None;
        }
        if w.dock_block_id
            .as_ref()
            .is_some_and(|id| id != &info.dock_block_id)
            && !w.dock_tx.as_ref().is_some_and(|tx| tx.is_closed())
        {
            return None;
        }
        w.stop_events();
        if w.dock_tx.replace(tx).is_none() {
            self.connected.fetch_add(1, Ordering::Relaxed);
        }
        w.dock_instance_id = Some(info.instance_id.clone());
        w.handoff_peer = peer;
        w.master_block_id.clone_from(&info.master_block_id);
        w.dock_block_id = Some(info.dock_block_id.clone());
        w.closing_intentionally = false;
        w.changed = Arc::default();
        Some(w.changed.clone())
    }

    fn unregister(&self, key: &RexWindowKey, instance: &str) -> bool {
        let mut windows = self.windows.lock().unwrap();
        let Some(w) = windows
            .get_mut(key)
            .filter(|w| w.dock_instance_id.as_deref() == Some(instance))
        else {
            return false;
        };
        w.stop_events();
        w.dock_instance_id = None;
        w.handoff_peer = None;
        w.dock_tx = None;
        w.disconnected_dock_id = w.dock_block_id.take();
        self.connected.fetch_sub(1, Ordering::Relaxed);
        !w.closing_intentionally
    }

    #[cfg(target_os = "macos")]
    fn expire_unclaimed(&self, key: &RexWindowKey, dock: &str) -> bool {
        let mut windows = self.windows.lock().unwrap();
        let w = windows.get_mut(key).unwrap();
        if w.dock_tx.is_some() || w.dock_block_id.as_deref() != Some(dock) {
            return false;
        }
        w.closing_intentionally = true;
        w.handoff_peer = None;
        w.disconnected_dock_id = w.dock_block_id.take();
        true
    }

    // Retire the slot before releasing the window permit. The next spawn can
    // arrive before the old TUI reads Close and drops its stream.
    #[cfg(any(target_os = "macos", test))]
    fn retire_dock(&self, key: &RexWindowKey, dock: &str) -> bool {
        let mut windows = self.windows.lock().unwrap();
        let w = windows.get_mut(key).unwrap();
        if w.dock_block_id.as_deref() != Some(dock) || w.closing_intentionally {
            return true;
        }
        w.closing_intentionally = true;
        w.stop_events();
        w.disconnected_dock_id = w.dock_block_id.take();
        w.dock_instance_id = None;
        w.handoff_peer = None;
        let Some(tx) = w.dock_tx.take() else {
            return false;
        };
        self.connected.fetch_sub(1, Ordering::Relaxed);
        tx.send(Down::Close).is_ok()
    }

    #[cfg(target_os = "macos")]
    fn shutdown_windows(&self) -> Vec<ParentRexWindow> {
        self.windows
            .lock()
            .unwrap()
            .iter_mut()
            .filter(|(_, w)| !w.child_blocks.is_empty() || w.dock_tx.is_some())
            .map(|(key, w)| {
                w.closing_intentionally = true;
                w.stop_events();
                if let Some(tx) = &w.dock_tx {
                    let _ = tx.send(Down::Close);
                }
                parent_window(key, &w.master_block_id)
            })
            .collect()
    }

    #[cfg(target_os = "macos")]
    pub(super) fn window(&self, key: &RexWindowKey) -> Option<ParentRexWindow> {
        self.windows
            .lock()
            .unwrap()
            .get(key)
            .map(|w| parent_window(key, &w.master_block_id))
    }

    #[cfg(target_os = "macos")]
    pub(super) fn child_window(&self, block: &DiscoveredRexBlock) -> Option<ParentRexWindow> {
        let windows = self.windows.lock().unwrap();
        let (key, w) = windows.iter().find(|(key, w)| {
            block.server == key.0
                && block.session_id == key.1
                && (block.detached || block.window_id.as_ref() == Some(&key.2))
                && w.child_blocks.iter().any(|c| c.block_id == block.block_id)
        })?;
        Some(parent_window(key, &w.master_block_id))
    }

    #[cfg(target_os = "macos")]
    pub(super) fn bind_session(&self, block: &OwnedRexBlock, sid: &str) {
        let mut windows = self.windows.lock().unwrap();
        if let Some(w) = windows.get_mut(&block_key(block)) {
            if let Some(item) = w
                .child_blocks
                .iter_mut()
                .find(|i| i.block_id == block.block_id)
            {
                item.session_id = Some(sid.into());
                w.changed.notify_one();
            }
        }
    }
}

pub(super) fn push_all_docks(state: &ServerState) {
    if state.rex_docks.connected.load(Ordering::Relaxed) == 0 {
        return;
    }
    for w in state.rex_docks.windows.lock().unwrap().values() {
        if w.dock_tx.is_some() {
            w.changed.notify_one();
        }
    }
}

pub(super) fn status(state: &ServerState, record: &AgentRecord) -> DockStatus {
    let id = &record.session_id;
    if !state
        .registry
        .supervised_for_child(record.kind, id)
        .is_empty()
    {
        DockStatus::WaitingSupervisor
    } else if state.registry.waiting_for_session(id) {
        DockStatus::WaitingHuman
    } else if record.state == AgentState::Working {
        DockStatus::Working
    } else {
        settled(
            record.last_turn_result.as_ref().map(|r| r.outcome),
            record.approved_end.is_some(),
        )
    }
}

fn settled(result: Option<TurnOutcome>, approved: bool) -> DockStatus {
    if result.is_some_and(TurnOutcome::needs_attention) {
        DockStatus::Error
    } else if approved || result == Some(TurnOutcome::Completed) {
        DockStatus::Done
    } else {
        DockStatus::Idle
    }
}

fn refresh_children(state: &ServerState, key: &RexWindowKey) {
    let pending = state.pending_spawns.lock().unwrap().rex_children(key);
    let owned = state
        .agents
        .owned_rex_blocks_in_window(key.0.as_deref(), &key.1, &key.2);
    let mut active = Vec::new();
    for (kind, id, block) in owned {
        if block.dedicated_window {
            continue;
        }
        let Some(r) = state.agents.active_record(kind, &id) else {
            continue;
        };
        let status = status(state, &r);
        active.push(DockItem {
            block_id: block.block_id,
            session_id: Some(id),
            launch_id: Some(block.launch_id),
            parent_block_id: block.parent_block_id,
            parent_session_id: r.parent_session_id,
            agent: kind.as_str().into(),
            label: r
                .explicit_title
                .or(r.title)
                .or(r.spawn_label)
                .unwrap_or_else(|| kind.as_str().into()),
            status,
            detached_supervision: r.supervisor_session_id.is_none(),
            depth: r.spawn_depth.unwrap_or(1).saturating_sub(1),
        });
    }
    let mut windows = state.rex_docks.windows.lock().unwrap();
    let Some(w) = windows.get_mut(key) else {
        return;
    };
    for child in pending {
        w.merge(child, false);
    }
    for child in active {
        w.merge(child, true);
    }
}

fn build_snapshot(state: &ServerState, key: &RexWindowKey) -> DockSnapshot {
    refresh_children(state, key);
    let mut snapshot = {
        let mut windows = state.rex_docks.windows.lock().unwrap();
        let Some(w) = windows.get_mut(key) else {
            return DockSnapshot::default();
        };
        w.snapshot(false)
    };
    let parents: HashMap<_, _> = snapshot
        .items
        .iter()
        .filter_map(|i| Some((i.session_id.clone()?, (i.block_id.clone(), i.depth))))
        .collect();
    for item in &mut snapshot.items {
        if let Some((block, depth)) = item
            .parent_session_id
            .as_ref()
            .and_then(|id| parents.get(id))
        {
            item.parent_block_id = Some(block.clone());
            item.depth = depth + 1;
        }
        // A failed launch may have left its interactive shell in Rex after SessionEnd.
        if let (Some(kind), Some(id)) = (AgentKind::parse(&item.agent), &item.session_id) {
            if !state.agents.has_active_session(kind, id) {
                let result = state.agents.last_turn_result(kind, id);
                item.status = settled(
                    result.map(|r| r.outcome),
                    state.agents.is_approved_end(kind, id),
                );
            }
        }
    }
    snapshot
}

pub(super) async fn handle_dock(
    reader: Reader,
    mut writer: Writer,
    state: &Arc<ServerState>,
    info: DockCheckIn,
) {
    let key = check_in_key(&info);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let Some(changed) = state.rex_docks.register(&key, &info, tx) else {
        let _ = ipc::write_msg(&mut writer, &ServerMsg::RexDock { frame: Down::Close }).await;
        return;
    };
    state.active.fetch_sub(1, Ordering::SeqCst);
    let mut reader = ipc::MessageReader::new(reader);
    if ipc::write_msg(
        &mut writer,
        &ServerMsg::RexDock {
            frame: Down::Welcome,
        },
    )
    .await
    .is_ok()
    {
        #[cfg(target_os = "macos")]
        {
            let mut windows = state.rex_docks.windows.lock().unwrap();
            if let Some(w) = windows
                .get_mut(&key)
                .filter(|w| w.dock_instance_id.as_ref() == Some(&info.instance_id))
            {
                w.events_abort =
                    Some(tokio::spawn(watch_events(state.clone(), key.clone())).abort_handle());
            }
        }
        changed.notify_one();
        loop {
            let frame = tokio::select! {
                frame = rx.recv() => match frame {
                    Some(frame) => frame,
                    None => break,
                },
                _ = changed.notified() => Down::State(build_snapshot(state, &key)),
                incoming = reader.read::<ClientMsg>() => {
                    match incoming {
                        Ok(Some(ClientMsg::RexDock { frame })) => {
                            #[cfg(target_os = "macos")]
                            dispatch(state, &key, &info.instance_id, frame);
                            #[cfg(not(target_os = "macos"))]
                            let _ = frame;
                        }
                        Ok(Some(_)) => {}
                        Ok(None) | Err(_) => break,
                    }
                    continue;
                }
            };
            let last = matches!(
                frame,
                Down::Close | Down::State(DockSnapshot { handoff: true, .. })
            );
            if ipc::write_msg(&mut writer, &ServerMsg::RexDock { frame })
                .await
                .is_err()
                || last
            {
                break;
            }
        }
    }
    state.active.fetch_add(1, Ordering::SeqCst);
    #[cfg(target_os = "macos")]
    if !state.closing.load(Ordering::SeqCst) {
        let windows = state.rex_docks.windows.lock().unwrap();
        if let Some(w) = windows
            .get(&key)
            .filter(|w| w.dock_instance_id.as_ref() == Some(&info.instance_id))
        {
            tokio::spawn(recover(
                state.clone(),
                parent_window(&key, &w.master_block_id),
                Recovery::Disconnected(info.instance_id),
            ));
        }
        return;
    }
    state.rex_docks.unregister(&key, &info.instance_id);
}

#[cfg(target_os = "macos")]
async fn watch_events(state: Arc<ServerState>, key: RexWindowKey) {
    use std::process::Stdio;
    use tokio::io::AsyncBufReadExt;
    let Some(binary) = rex::resolve_binary() else {
        return;
    };
    let Some(master_block_id) = state
        .rex_docks
        .windows
        .lock()
        .unwrap()
        .get(&key)
        .map(|w| w.master_block_id.clone())
    else {
        return;
    };
    let command = terminal_focus::rex_command(&binary, key.0.as_deref());
    let mut child = match tokio::process::Command::from(command)
        .args(["events", "-s", &key.1, "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
    {
        Ok(child) => child,
        Err(e) => return log(&format!("Cannot subscribe to Rex events: {e}")),
    };
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    // Coalesce events received during a layout change, including those caused by Rex itself.
    let layout_dirty = Notify::new();
    layout_dirty.notify_one();
    let (resize_tx, mut resize_rx) = tokio::sync::watch::channel::<Option<usize>>(None);
    tokio::select! {
        _ = async {
            while let Ok(Some(line)) = lines.next_line().await {
                match parse_rex_event(&line, &master_block_id) {
                    Some(RexEventKind::Layout) => layout_dirty.notify_one(),
                    Some(RexEventKind::MasterResized(rows)) => {
                        let changed = state
                            .rex_docks
                            .windows
                            .lock()
                            .unwrap()
                            .get(&key)
                            .is_none_or(|w| w.last_master_rows != Some(rows));
                        if changed {
                            let _ = resize_tx.send(Some(rows));
                        }
                    }
                    None => {}
                }
            }
        } => {}
        _ = async {
            let mut pending_resize_at: Option<tokio::time::Instant> = None;
            loop {
                let sleep_fut = async {
                    if let Some(deadline) = pending_resize_at {
                        tokio::time::sleep_until(deadline).await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                };
                tokio::select! {
                    _ = layout_dirty.notified() => {
                        reconcile_window(&state, &key).await;
                    }
                    changed = resize_rx.changed() => {
                        if changed.is_ok() && resize_rx.borrow_and_update().is_some() {
                            pending_resize_at =
                                Some(tokio::time::Instant::now() + Duration::from_millis(180));
                        }
                    }
                    _ = sleep_fut => {
                        pending_resize_at = None;
                        sync_window_height(&state, &key).await;
                    }
                }
            }
        } => {}
    }
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum RexEventKind {
    Layout,
    MasterResized(usize),
}

#[cfg(any(target_os = "macos", test))]
fn parse_rex_event(line: &str, master_block_id: &str) -> Option<RexEventKind> {
    let outer = serde_json::from_str::<Value>(line).ok()?;
    let ev = if outer["type"].as_str() == Some("session_event") {
        outer.get("payload")?.get("event")?
    } else {
        &outer
    };
    match ev["type"].as_str()? {
        "session_view_changed" | "block_closed" | "window_closed" => Some(RexEventKind::Layout),
        "block_event" => {
            let payload = ev.get("payload")?;
            let name = payload["event"]
                .as_str()
                .or_else(|| payload["name"].as_str())?;
            if name != "size_changed" || payload["block_id"].as_str() != Some(master_block_id) {
                return None;
            }
            let rows = payload.get("payload")?.get("rows")?.as_u64()?;
            usize::try_from(rows)
                .ok()
                .filter(|&r| r > 0)
                .map(RexEventKind::MasterResized)
        }
        _ => None,
    }
}

#[cfg(target_os = "macos")]
pub(super) fn owned_window(state: &ServerState, record: &AgentRecord) -> Option<ParentRexWindow> {
    let block = record.owned_rex_block.as_ref()?;
    let key = block_key(block);
    if let Some(root) = state.rex_docks.window(&key) {
        return Some(root);
    }
    if block.dedicated_window {
        return Some(parent_window(&key, &block.block_id));
    }
    // Restored records can point to the immediate spawner rather than the tab's master.
    let mut master = block.parent_block_id.clone();
    let mut next = record.parent_kind.zip(record.parent_session_id.clone());
    for _ in 0..AgentRegistry::MAX_GRAPH_DEPTH {
        let Some((kind, id)) = next else { break };
        let Some(parent) = state.agents.active_record(kind, &id) else {
            break;
        };
        let Some(owner) = parent.owned_rex_block else {
            break;
        };
        if block_key(&owner) != key {
            break;
        }
        if owner.dedicated_window {
            master = Some(owner.block_id);
            break;
        }
        master = owner.parent_block_id;
        next = parent.parent_kind.zip(parent.parent_session_id);
    }
    master.map(|id| parent_window(&key, &id))
}

/// Share the fallback launcher's window lock through placement and commit.
#[cfg(target_os = "macos")]
pub(super) async fn begin_window(state: &ServerState, window: ParentRexWindow) -> WindowPlacement {
    let guard = terminal_placement::rex_window_lock(&window.key())
        .lock_owned()
        .await;
    window_placement(state, window, guard)
}

#[cfg(target_os = "macos")]
pub(super) fn window_placement(
    state: &ServerState,
    window: ParentRexWindow,
    guard: tokio::sync::OwnedMutexGuard<()>,
) -> WindowPlacement {
    let key = window.key();
    {
        let mut windows = state.rex_docks.windows.lock().unwrap();
        windows.entry(key.clone()).or_insert_with(|| Window {
            master_block_id: window.parent_block_id.clone(),
            ..Default::default()
        });
    }
    refresh_children(state, &key);
    let windows = state.rex_docks.windows.lock().unwrap();
    let w = &windows[&key];
    WindowPlacement {
        window: parent_window(&key, &w.master_block_id),
        persisted: w.child_blocks.iter().map(|i| i.block_id.clone()).collect(),
        dock_block_id: w.dock_block_id.clone(),
        active_detail_block_id: w.active_block_id.clone(),
        detail_open: w.detail_open,
        _guard: guard,
    }
}

#[cfg(target_os = "macos")]
pub(super) fn record_spawn_outcome(
    state: &ServerState,
    window: &ParentRexWindow,
    child: TrackedWindowChild,
    update: Option<&RexDockSpawnUpdate>,
) {
    {
        let mut windows = state.rex_docks.windows.lock().unwrap();
        let w = windows.entry(window.key()).or_default();
        w.master_block_id.clone_from(&window.parent_block_id);
        if let Some(live) = &mut w.live_blocks {
            live.push(child.block_id.clone());
        }
        w.merge(child, false);
        if let Some(update) = update {
            w.record_dock(update.dock_block_id.as_deref());
            w.active_block_id.clone_from(&update.active_block_id);
            w.detail_open = update.detail_open;
            if update.created_vertical_split_id.is_some() {
                w.last_applied_v_ratio = update.vertical_ratio;
                w.arm_new_split_guard(
                    update.created_vertical_split_id.clone(),
                    update.vertical_ratio,
                    Duration::from_millis(1500),
                );
            } else if w.last_applied_v_ratio.is_none() {
                w.last_applied_v_ratio = update.vertical_ratio;
            }
        }
    }
    push_all_docks(state);
}

#[cfg(target_os = "macos")]
pub(super) async fn admit_layout(
    state: &ServerState,
) -> Result<Option<tokio::sync::OwnedRwLockReadGuard<()>>, String> {
    let Some(runtime) = &state.recovery else {
        return Ok(None);
    };
    let permit = runtime.admit().await;
    if runtime.committed.load(Ordering::SeqCst) {
        return Err("daemonDraining".into());
    }
    Ok(Some(permit))
}

#[cfg(target_os = "macos")]
async fn run_layout<T: Send + 'static>(
    state: &Arc<ServerState>,
    window: ParentRexWindow,
    work: impl FnOnce(&ServerState, &WindowPlacement) -> anyhow::Result<T> + Send + 'static,
) -> Result<T, String> {
    // Queue behind the window owner before taking admission. A rollback can change
    // the dock and detail while we wait, so read the placement only after admission.
    let guard = terminal_placement::rex_window_lock(&window.key())
        .lock_owned()
        .await;
    let admission = admit_layout(state).await?;
    let context = window_placement(state, window, guard);
    let state = state.clone();
    // Hold both guards through the Rex mutation and its in-memory commit, even on IPC EOF.
    tokio::task::spawn_blocking(move || {
        let _admission = admission;
        work(&state, &context)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[cfg(target_os = "macos")]
fn invalidate_child_probe(state: &ServerState, key: &RexWindowKey, block_id: &str) {
    let tracked = {
        let windows = state.rex_docks.windows.lock().unwrap();
        windows
            .get(key)
            .and_then(|w| w.child_blocks.iter().find(|item| item.block_id == block_id))
            .and_then(|item| Some((AgentKind::parse(&item.agent)?, item.session_id.clone()?)))
    };
    if let Some((kind, sid)) = tracked.or_else(|| {
        state
            .agents
            .owned_rex_blocks_in_window(key.0.as_deref(), &key.1, &key.2)
            .into_iter()
            .find(|(_, _, block)| !block.dedicated_window && block.block_id == block_id)
            .map(|(kind, sid, _)| (kind, sid))
    }) {
        state.close_coord.invalidate_probe(kind, &sid);
    }
}

#[cfg(target_os = "macos")]
fn dispatch(state: &Arc<ServerState>, key: &RexWindowKey, instance: &str, frame: Up) {
    let (window, shown) = {
        let windows = state.rex_docks.windows.lock().unwrap();
        let Some(w) = windows
            .get(key)
            .filter(|w| w.dock_instance_id.as_deref() == Some(instance))
        else {
            return;
        };
        (
            parent_window(key, &w.master_block_id),
            w.active_block_id.clone().filter(|_| w.detail_open),
        )
    };
    // A layout pressure probe can itself be holding the window lock.
    if let Up::Select { block_id } = &frame {
        if shown.as_ref() != Some(block_id) {
            invalidate_child_probe(state, key, block_id);
        }
    }
    let state = state.clone();
    let key = key.clone();
    let instance = instance.to_owned();
    tokio::spawn(async move {
        match frame {
            Up::Select { block_id } => {
                let result = run_layout(&state, window, move |state, c| {
                    let w = &c.window;
                    let Some(dock) = c.dock_block_id.as_deref() else {
                        return Ok(());
                    };
                    let (preferred_ratio, chrome_rows) = {
                        let windows = state.rex_docks.windows.lock().unwrap();
                        let entry = &windows[&w.key()];
                        if entry.dock_instance_id.as_ref() != Some(&instance) {
                            return Ok(());
                        }
                        (entry.preferred_ratio(), entry.chrome_rows())
                    };
                    let selection = layout::select_child(
                        w.server.as_deref(),
                        &w.session_id,
                        &w.window_id,
                        &w.parent_block_id,
                        dock,
                        c.active_detail_block_id.as_deref(),
                        c.detail_open,
                        &block_id,
                        preferred_ratio,
                        chrome_rows,
                        &c.persisted,
                    )?;
                    // Another probe may have started during the Rex calls.
                    if selection.detail_open {
                        invalidate_child_probe(state, &w.key(), &block_id);
                    }
                    let mut windows = state.rex_docks.windows.lock().unwrap();
                    let entry = windows.get_mut(&w.key()).unwrap();
                    entry.active_block_id = selection.active_block_id;
                    entry.detail_open = selection.detail_open;
                    if selection.created_vertical_split_id.is_some() {
                        entry.last_applied_v_ratio = selection.vertical_ratio;
                        entry.arm_new_split_guard(
                            selection.created_vertical_split_id,
                            selection.vertical_ratio,
                            Duration::from_millis(600),
                        );
                    } else {
                        entry.observe_vertical_ratio(selection.vertical_ratio);
                    }
                    entry.changed.notify_one();
                    Ok(())
                })
                .await;
                if let Err(e) = result {
                    log(&format!("Cannot select Rex child: {e}"));
                    reconcile_window(&state, &key).await;
                }
            }
            Up::Collapse => {
                let result = run_layout(&state, window, move |state, c| {
                    let w = &c.window;
                    let Some(dock) = c.dock_block_id.as_deref() else {
                        return Ok(());
                    };
                    if state.rex_docks.windows.lock().unwrap()[&w.key()]
                        .dock_instance_id
                        .as_ref()
                        != Some(&instance)
                    {
                        return Ok(());
                    }
                    let collapsed = layout::collapse_detail(
                        w.server.as_deref(),
                        &w.session_id,
                        &w.window_id,
                        &w.parent_block_id,
                        dock,
                        c.active_detail_block_id.as_deref(),
                        c.detail_open,
                        &c.persisted,
                    )?;
                    let mut windows = state.rex_docks.windows.lock().unwrap();
                    let entry = windows.get_mut(&w.key()).unwrap();
                    entry.guard_new_split = None;
                    entry.active_block_id = collapsed.active_block_id;
                    entry.detail_open = collapsed.detail_open;
                    entry.changed.notify_one();
                    Ok(())
                })
                .await;
                if let Err(e) = result {
                    log(&format!("Cannot collapse Rex child detail: {e}"));
                    reconcile_window(&state, &key).await;
                }
            }
            Up::Reconcile => {
                reconcile_window(&state, &key).await;
            }
            Up::CheckIn(_) => {}
        }
    });
}

#[cfg(target_os = "macos")]
enum Recovery {
    Shutdown,
    Disconnected(String),
    Unclaimed(String),
}

#[cfg(target_os = "macos")]
async fn recover(state: Arc<ServerState>, window: ParentRexWindow, reason: Recovery) {
    let result = run_layout(&state, window, move |state, c| {
        let w = &c.window;
        // Retire the exact slot under the same admission permit as recovery. A checkpoint
        // taken while waiting for the window must still name the dock awaiting recovery.
        let needed = match reason {
            Recovery::Shutdown => true,
            Recovery::Disconnected(instance) => state.rex_docks.unregister(&w.key(), &instance),
            Recovery::Unclaimed(dock) => state.rex_docks.expire_unclaimed(&w.key(), &dock),
        };
        if !needed {
            return Ok(());
        }
        layout::recover_on_dock_disconnect(
            w.server.as_deref(),
            &w.session_id,
            &w.window_id,
            &w.parent_block_id,
            &c.persisted,
        )?;
        Ok(())
    })
    .await;
    if let Err(e) = result {
        log(&format!("Cannot recover detached Rex children: {e}"));
    }
}

/// Called only after commit, with the old listener closed. Leave every Rex block in place.
pub(super) async fn handoff(state: &ServerState) {
    let mut senders = Vec::new();
    for w in state.rex_docks.windows.lock().unwrap().values_mut() {
        w.stop_events();
        w.closing_intentionally = true;
        if let Some(tx) = w.dock_tx.clone() {
            let _ = tx.send(Down::State(w.snapshot(true)));
            senders.push(tx);
        }
    }
    // Each handler drops its receiver after flushing the final frame. A stuck pane must
    // not hold up exec. Its unclaimed checkpoint gets the same protection as an old TUI.
    let flushed = futures_util::future::join_all(senders.iter().map(|tx| tx.closed()));
    if tokio::time::timeout(Duration::from_secs(2), flushed)
        .await
        .is_err()
    {
        log("Timed out notifying Rex docks of daemon replacement");
    }
}

/// Only docks that existed before accept starts need a check-in deadline. Legacy TUIs
/// exit on EOF and hence have no new socket whose disconnect could trigger recovery.
#[cfg(target_os = "macos")]
pub(super) fn await_restored_docks(
    state: &Arc<ServerState>,
    tasks: &mut Vec<tokio::task::JoinHandle<()>>,
) {
    for (key, w) in state.rex_docks.windows.lock().unwrap().iter() {
        let Some(dock) = w.dock_block_id.clone() else {
            continue;
        };
        let window = parent_window(key, &w.master_block_id);
        let state = state.clone();
        tasks.push(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            recover(state, window, Recovery::Unclaimed(dock)).await;
        }));
    }
}

pub(super) async fn recover_all_on_shutdown(state: &Arc<ServerState>) {
    #[cfg(not(target_os = "macos"))]
    let _ = state;
    #[cfg(target_os = "macos")]
    {
        let recovery = async {
            let mut jobs = tokio::task::JoinSet::new();
            for window in state.rex_docks.shutdown_windows() {
                jobs.spawn(recover(state.clone(), window, Recovery::Shutdown));
            }
            while jobs.join_next().await.is_some() {}
        };
        if tokio::time::timeout(Duration::from_secs(4), recovery)
            .await
            .is_err()
        {
            log("Timed out recovering detached Rex children on shutdown");
        }
    }
}

#[cfg(target_os = "macos")]
fn close_dock(state: &ServerState, window: &ParentRexWindow, dock: &str) -> anyhow::Result<()> {
    if state.rex_docks.retire_dock(&window.key(), dock) {
        return Ok(());
    }
    let payload = json!({"session_id":window.session_id, "block_id":dock, "keep_last":true});
    rex::run_rex_bounded(
        window.server.as_deref(),
        &["api", "call", "block.close", &payload.to_string()],
        Duration::from_secs(5),
    )?;
    Ok(())
}

#[cfg(target_os = "macos")]
async fn reconcile_window(state: &Arc<ServerState>, key: &RexWindowKey) {
    let Some(window) = state.rex_docks.window(key) else {
        return;
    };
    let result = run_layout(state, window, |state, c| {
        let w = &c.window;
        let dock = c.dock_block_id.as_deref();
        let server = w.server.as_deref();
        let outcome = layout::reconcile_after_child_exit(
            server,
            &w.session_id,
            &w.window_id,
            &w.parent_block_id,
            dock,
            c.active_detail_block_id.as_deref(),
            c.detail_open,
            &c.persisted,
        )?;
        if !outcome.closed_children.is_empty() {
            state
                .pending_spawns
                .lock()
                .unwrap()
                .release_closed_blocks(&w.key(), &outcome.closed_children);
        }
        // Event-driven one-shot guard against Rex.app 1.0.2 resetting a newly created vertical
        // split to 0.5 ~15-50ms after mount (bounded to max 2 repairs within TTL, zero polling).
        let guard_repair = if outcome.detail_open && !outcome.close_dock {
            let mut windows = state.rex_docks.windows.lock().unwrap();
            let entry = windows.get_mut(&w.key()).unwrap();
            let now = std::time::Instant::now();
            match &entry.guard_new_split {
                Some(g) if now > g.until || g.retries >= 2 => {
                    entry.guard_new_split = None;
                    None
                }
                Some(g) if outcome.vertical_split_id.as_deref() != Some(g.split_id.as_str()) => {
                    entry.guard_new_split = None;
                    None
                }
                Some(g)
                    if outcome
                        .vertical_split_ratio
                        .is_some_and(|actual| (actual - 0.5).abs() < 1e-6) =>
                {
                    Some((g.split_id.clone(), g.expected_ratio))
                }
                _ => None,
            }
        } else {
            None
        };
        let repaired = if let (Some(dock), Some((split_id, expected_ratio))) = (dock, guard_repair)
        {
            match layout::guard_new_split_ratio(
                server,
                &w.session_id,
                &w.window_id,
                &w.parent_block_id,
                dock,
                outcome.active_block_id.as_deref(),
                &split_id,
                expected_ratio,
                &outcome.live_children,
            ) {
                Ok(true) => Some(expected_ratio),
                Ok(false) => None,
                Err(e) => {
                    log(&format!("Cannot repair Rex vertical split ratio: {e}"));
                    None
                }
            }
        } else {
            None
        };
        {
            let mut windows = state.rex_docks.windows.lock().unwrap();
            let entry = windows.get_mut(&w.key()).unwrap();
            entry.retain_live(outcome.live_children);
            entry.active_block_id = outcome.active_block_id;
            entry.detail_open = outcome.detail_open;
            if outcome.toast.is_some() {
                entry.toast = outcome.toast;
            }
            if outcome.close_dock {
                entry.reset_height_state();
            } else if !outcome.detail_open {
                entry.guard_new_split = None;
            } else if let Some(expected_ratio) = repaired {
                entry.last_applied_v_ratio = Some(expected_ratio);
                if let Some(g) = &mut entry.guard_new_split {
                    g.retries = g.retries.saturating_add(1);
                    if g.retries >= 2 {
                        entry.guard_new_split = None;
                    }
                }
            } else if !entry.has_active_new_split_guard() {
                entry.guard_new_split = None;
                entry.observe_vertical_ratio(outcome.vertical_split_ratio);
            }
            entry.changed.notify_one();
        }
        if let Some(dock) = dock.filter(|_| outcome.close_dock) {
            close_dock(state, w, dock)?;
        }
        Ok(())
    })
    .await;
    if let Err(e) = result {
        log(&format!("Cannot reconcile Rex dock: {e}"));
    }
}

#[cfg(target_os = "macos")]
async fn sync_window_height(state: &Arc<ServerState>, key: &RexWindowKey) {
    let Some(window) = state.rex_docks.window(key) else {
        return;
    };
    let result = run_layout(state, window, |state, c| {
        let w = &c.window;
        let Some(dock) = c.dock_block_id.as_deref().filter(|_| c.detail_open) else {
            return Ok(());
        };
        let (last_applied, manual_override, chrome_rows) = {
            let windows = state.rex_docks.windows.lock().unwrap();
            let entry = &windows[&w.key()];
            if entry.has_active_new_split_guard() {
                return Ok(());
            }
            (
                entry.last_applied_v_ratio,
                entry.manual_height_override,
                entry.chrome_rows(),
            )
        };
        let outcome = layout::sync_dock_height(
            w.server.as_deref(),
            &w.session_id,
            &w.window_id,
            &w.parent_block_id,
            dock,
            c.active_detail_block_id.as_deref(),
            last_applied,
            manual_override,
            chrome_rows,
            &c.persisted,
        )?;
        let mut windows = state.rex_docks.windows.lock().unwrap();
        let entry = windows.get_mut(&w.key()).unwrap();
        if let Some(rows) = outcome.master_rows {
            entry.last_master_rows = Some(rows);
        }
        entry.last_chrome_rows = Some(outcome.chrome_rows);
        if outcome.manual_override_detected {
            entry.manual_height_override = true;
        }
        if let Some(ratio) = outcome.applied_ratio {
            entry.last_applied_v_ratio = Some(ratio);
        }
        Ok(())
    })
    .await;
    if let Err(e) = result {
        log(&format!("Cannot sync Rex dock height: {e}"));
    }
}

#[cfg(target_os = "macos")]
pub(super) fn child_ended(state: &Arc<ServerState>, kind: AgentKind, id: &str) {
    let key = state
        .rex_docks
        .windows
        .lock()
        .unwrap()
        .iter()
        .find_map(|(key, w)| {
            w.child_blocks
                .iter()
                .any(|item| item.agent == kind.as_str() && item.session_id.as_deref() == Some(id))
                .then(|| key.clone())
        });
    if let Some(key) = key {
        let state = state.clone();
        tokio::spawn(async move { reconcile_window(&state, &key).await });
    }
}

#[cfg(target_os = "macos")]
pub(super) async fn ensure_dock_for_window(
    state: &Arc<ServerState>,
    window: ParentRexWindow,
    target: Option<String>,
) -> Result<Value, String> {
    run_layout(state, window, move |state, c| {
        let w = &c.window;
        let server = w.server.as_deref();
        let spec = layout::dock_launch_spec(
            &state.exe_path,
            server,
            &w.session_id,
            &w.window_id,
            &w.parent_block_id,
            "/",
        );
        let (preferred_ratio, chrome_rows) = {
            let windows = state.rex_docks.windows.lock().unwrap();
            let entry = &windows[&w.key()];
            (entry.preferred_ratio(), entry.chrome_rows())
        };
        let outcome = layout::ensure_dock_open(
            server,
            &w.session_id,
            &w.window_id,
            &w.parent_block_id,
            c.dock_block_id.as_deref(),
            c.active_detail_block_id.as_deref(),
            c.detail_open,
            target.as_deref(),
            preferred_ratio,
            chrome_rows,
            &c.persisted,
            &spec,
        )?;
        if let Some(target) = target.as_deref() {
            invalidate_child_probe(state, &w.key(), target);
        }
        if let Some(old) = c
            .dock_block_id
            .as_deref()
            .filter(|_| outcome.dock_block_id.is_none())
        {
            close_dock(state, w, old)?;
        }
        let mut windows = state.rex_docks.windows.lock().unwrap();
        let entry = windows.get_mut(&w.key()).unwrap();
        entry.record_dock(outcome.dock_block_id.as_deref());
        entry.active_block_id.clone_from(&outcome.active_block_id);
        entry.detail_open = outcome.detail_open;
        if outcome.dock_block_id.is_none() {
            entry.reset_height_state();
        } else if outcome.created_vertical_split_id.is_some() {
            entry.last_applied_v_ratio = outcome.vertical_ratio;
            let ttl = if c.dock_block_id.as_deref() != outcome.dock_block_id.as_deref() {
                Duration::from_millis(1500)
            } else {
                Duration::from_millis(600)
            };
            entry.arm_new_split_guard(
                outcome.created_vertical_split_id.clone(),
                outcome.vertical_ratio,
                ttl,
            );
        } else {
            entry.observe_vertical_ratio(outcome.vertical_ratio);
        }
        entry.changed.notify_one();
        Ok(json!({
            "ok":true, "windowId":w.window_id, "dockBlockId":outcome.dock_block_id,
            "activeBlockId":outcome.active_block_id, "detailOpen":outcome.detail_open,
            "liveChildren":outcome.live_children,
        }))
    })
    .await
}

#[cfg(target_os = "macos")]
struct FocusTarget {
    server: Option<String>,
    block_id: String,
    window: Option<ParentRexWindow>,
}

#[cfg(target_os = "macos")]
fn focus_by_launch(state: &ServerState, id: &str) -> Option<FocusTarget> {
    if let Some(block) = state.pending_spawns.lock().unwrap().rex_by_launch(id) {
        let key = block_key(&block);
        let window = if block.dedicated_window {
            None
        } else {
            state.rex_docks.window(&key).or_else(|| {
                block
                    .parent_block_id
                    .as_deref()
                    .map(|master| parent_window(&key, master))
            })
        };
        return Some(FocusTarget {
            server: block.server,
            block_id: block.block_id,
            window,
        });
    }
    for (kind, sid) in state.agents.listed_sessions() {
        let Some(record) = state.agents.active_record(kind, &sid) else {
            continue;
        };
        let Some(block) = &record.owned_rex_block else {
            continue;
        };
        if block.launch_id == id || record.launch_id.as_deref() == Some(id) {
            return Some(FocusTarget {
                server: block.server.clone(),
                block_id: block.block_id.clone(),
                window: if block.dedicated_window {
                    None
                } else {
                    owned_window(state, &record)
                },
            });
        }
    }
    let windows = state.rex_docks.windows.lock().unwrap();
    windows.iter().find_map(|(key, w)| {
        let item = w
            .child_blocks
            .iter()
            .find(|c| c.launch_id.as_deref() == Some(id))?;
        Some(FocusTarget {
            server: key.0.clone(),
            block_id: item.block_id.clone(),
            window: Some(parent_window(key, &w.master_block_id)),
        })
    })
}

pub(super) async fn prepare_rex_focus(
    state: &Arc<ServerState>,
    pid: Option<u32>,
    launch_id: Option<&str>,
) -> Result<(), String> {
    #[cfg(not(target_os = "macos"))]
    let _ = (state, pid, launch_id);
    #[cfg(target_os = "macos")]
    {
        let owner = pid
            .filter(|pid| crate::agents::detect::pid_alive(*pid))
            .and_then(|pid| state.agents.active_session_by_pid(None, pid))
            .and_then(|(kind, id)| state.agents.active_record(kind, &id));
        let (window, target) = if let Some(record) = owner.filter(|r| r.owned_rex_block.is_some()) {
            let block = record.owned_rex_block.as_ref().unwrap();
            if block.dedicated_window {
                return Ok(());
            }
            (owned_window(state, &record), block.block_id.clone())
        } else if let Some(target) = launch_id.and_then(|id| focus_by_launch(state, id)) {
            (target.window, target.block_id)
        } else if let Some(pid) = pid {
            if state.rex_docks.windows.lock().unwrap().is_empty() {
                return Ok(());
            }
            let Ok(Ok(block)) = tokio::task::spawn_blocking(move || {
                terminal_placement::discover_parent_rex_block(pid)
            })
            .await
            else {
                return Ok(());
            };
            (state.rex_docks.child_window(&block), block.block_id)
        } else {
            return Ok(());
        };
        if let Some(window) = window {
            invalidate_child_probe(state, &window.key(), &target);
            ensure_dock_for_window(state, window, Some(target)).await?;
        }
    }
    Ok(())
}

// A retained shell or a launch awaiting its first hook has no Agent PID to inspect.
pub(super) fn focus_receipt(
    state: &ServerState,
    pid: Option<u32>,
    launch_id: Option<&str>,
) -> Value {
    #[cfg(not(target_os = "macos"))]
    let _ = (state, pid, launch_id);
    #[cfg(target_os = "macos")]
    if pid.is_none() {
        if let Some(target) = launch_id.and_then(|id| focus_by_launch(state, id)) {
            return json!({"ok":true, "blockId":target.block_id, "server":target.server});
        }
    }
    json!({"ok":true})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_in(instance: &str) -> DockCheckIn {
        DockCheckIn {
            server: None,
            session_id: "rex".into(),
            window_id: "tab".into(),
            dock_block_id: "dock".into(),
            master_block_id: "master".into(),
            instance_id: instance.into(),
            pid: 1,
        }
    }

    #[tokio::test]
    async fn aborted_live_update_keeps_the_same_rex_dock_and_discards_the_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let path = dir.path().join("requests.sqlite3");
        let runtime = live_update::Runtime::open_at(&path, &state.registry).unwrap();
        let key = (None, "rex".into(), "tab".into());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let changed = state
            .rex_docks
            .register(&key, &check_in("live"), tx)
            .unwrap();
        runtime.checkpoint_handoff_state(&state).unwrap();
        assert!(runtime
            .store
            .metadata::<Value>("rex_docks_checkpoint")
            .unwrap()
            .is_some_and(|snapshot| !snapshot.is_null()));
        runtime.resume_surfaces(&state).await;
        assert_eq!(
            runtime
                .store
                .metadata::<Value>("rex_docks_checkpoint")
                .unwrap(),
            Some(Value::Null)
        );
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        push_all_docks(&state);
        changed.notified().await;
        assert!(state.rex_docks.unregister(&key, "live"));
    }

    #[tokio::test]
    async fn live_update_preserves_rex_dock_and_detail_through_check_in() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("requests.sqlite3");
        let state = test_state(dir.path());
        let runtime = live_update::Runtime::open_at(&path, &state.registry).unwrap();
        let key = (None, "rex".into(), "tab".into());
        let (tx, mut rx) = mpsc::unbounded_channel();
        state
            .rex_docks
            .register(&key, &check_in("live"), tx)
            .unwrap();
        {
            let mut windows = state.rex_docks.windows.lock().unwrap();
            let w = windows.get_mut(&key).unwrap();
            for id in ["detail", "hidden"] {
                w.child_blocks.push(DockItem {
                    block_id: id.into(),
                    session_id: None,
                    launch_id: Some(format!("launch-{id}")),
                    parent_block_id: Some("master".into()),
                    parent_session_id: None,
                    agent: "pi".into(),
                    label: id.into(),
                    status: DockStatus::Idle,
                    detached_supervision: false,
                    depth: 0,
                });
            }
            w.active_block_id = Some("detail".into());
            w.detail_open = true;
            w.retain_live(vec!["detail".into(), "hidden".into()]);
        }
        let before = build_snapshot(&state, &key);
        runtime.checkpoint_handoff_state(&state).unwrap();
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        tokio::join!(handoff(&state), async {
            let Some(Down::State(mut last)) = rx.recv().await else {
                panic!("replacement closed a live Rex dock");
            };
            assert!(std::mem::take(&mut last.handoff));
            assert_eq!(last, before);
            assert!(!state.rex_docks.unregister(&key, "live"));
            drop(rx);
        });
        drop(runtime);

        let next = test_state(dir.path());
        let runtime = live_update::Runtime::open_at(&path, &next.registry).unwrap();
        runtime.restore_handoff_state(&next).unwrap();
        assert_eq!(build_snapshot(&next, &key), before);
        assert_eq!(next.rex_docks.connected.load(Ordering::Relaxed), 0);
        {
            let windows = next.rex_docks.windows.lock().unwrap();
            let w = &windows[&key];
            assert_eq!(w.master_block_id, "master");
            assert_eq!(w.dock_block_id.as_deref(), Some("dock"));
            assert_eq!(w.live_blocks.as_ref().unwrap(), &["detail", "hidden"]);
            assert!(w.dock_tx.is_none() && w.events_abort.is_none());
        }
        let (tx, _rx) = mpsc::unbounded_channel();
        next.rex_docks.register(&key, &check_in("new"), tx).unwrap();
        #[cfg(target_os = "macos")]
        assert!(!next.rex_docks.expire_unclaimed(&key, "dock"));
        assert_eq!(next.rex_docks.connected.load(Ordering::Relaxed), 1);
        assert_eq!(build_snapshot(&next, &key), before);
        assert!(next.rex_docks.unregister(&key, "new"));
        let later = test_state(dir.path());
        runtime.restore_handoff_state(&later).unwrap();
        assert!(later.rex_docks.windows.lock().unwrap().is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn legacy_dock_without_a_second_check_in_releases_the_slot_for_recovery() {
        let manager = RexDockManager::default();
        let key = (None, "rex".into(), "tab".into());
        let mut window = Window::default();
        window.record_dock(Some("dock"));
        manager.windows.lock().unwrap().insert(key.clone(), window);
        assert!(manager.expire_unclaimed(&key, "dock"));
        assert!(!manager.expire_unclaimed(&key, "dock"));
        let (tx, _rx) = mpsc::unbounded_channel();
        assert!(manager
            .register(&key, &check_in("late"), tx.clone())
            .is_none());
        let mut new = check_in("next");
        new.dock_block_id = "replacement".into();
        manager.register(&key, &new, tx).unwrap();
        assert_eq!(manager.connected.load(Ordering::Relaxed), 1);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_disconnect_queued_behind_the_checkpoint_leaves_recovery_to_the_successor() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = test_state(dir.path());
        let path = dir.path().join("requests.sqlite3");
        let runtime = live_update::Runtime::open_at(&path, &state.registry).unwrap();
        Arc::get_mut(&mut state).unwrap().recovery = Some(runtime.clone());
        let key = (None, "rex".into(), "tab".into());
        let (tx, rx) = mpsc::unbounded_channel();
        state
            .rex_docks
            .register(&key, &check_in("live"), tx)
            .unwrap();
        let admission = runtime.close_admission().await;
        drop(rx);
        let window = parent_window(&key, "master");
        let operation = run_layout(&state, window, |_, _| -> anyhow::Result<()> {
            panic!("the old daemon changed Rex after committing the handoff")
        });
        tokio::pin!(operation);
        assert!(futures_util::poll!(&mut operation).is_pending());
        runtime.checkpoint_handoff_state(&state).unwrap();
        runtime.committed.store(true, Ordering::SeqCst);
        drop(admission);
        assert_eq!(operation.await.unwrap_err(), "daemonDraining");
        let next = test_state(dir.path());
        runtime.restore_handoff_state(&next).unwrap();
        assert!(next.rex_docks.expire_unclaimed(&key, "dock"));
    }

    #[test]
    fn rex_event_parser_handles_wrapped_session_events_and_master_resizes() {
        for name in ["session_view_changed", "block_closed", "window_closed"] {
            assert_eq!(
                parse_rex_event(&json!({"type": name}).to_string(), "master"),
                Some(RexEventKind::Layout)
            );
            assert_eq!(
                parse_rex_event(
                    &json!({
                        "type": "session_event",
                        "payload": {
                            "session_id": "s",
                            "event": { "type": name, "payload": {} }
                        }
                    })
                    .to_string(),
                    "master"
                ),
                Some(RexEventKind::Layout)
            );
        }
        assert_eq!(
            parse_rex_event(
                &json!({
                    "type": "session_event",
                    "payload": {
                        "session_id": "s",
                        "event": {
                            "type": "block_event",
                            "payload": {
                                "block_id": "master",
                                "name": "size_changed",
                                "payload": { "columns": 81, "rows": 44 }
                            }
                        }
                    }
                })
                .to_string(),
                "master"
            ),
            Some(RexEventKind::MasterResized(44))
        );
        // Non-master block resizes and unrelated events are ignored.
        assert_eq!(
            parse_rex_event(
                &json!({
                    "type": "session_event",
                    "payload": {
                        "session_id": "s",
                        "event": {
                            "type": "block_event",
                            "payload": {
                                "block_id": "child-1",
                                "name": "size_changed",
                                "payload": { "columns": 69, "rows": 30 }
                            }
                        }
                    }
                })
                .to_string(),
                "master"
            ),
            None
        );
        assert_eq!(
            parse_rex_event(r#"{"type":"block_output","text":"block_closed"}"#, "master"),
            None
        );
    }

    #[test]
    fn vertical_ratio_observation_detects_manual_drag_and_arms_guard_only_off_half() {
        let mut window = Window::default();
        window.observe_vertical_ratio(Some(0.28));
        assert_eq!(window.last_applied_v_ratio, Some(0.28));
        assert!(!window.manual_height_override);
        // Small rounding jitter does not flag manual override.
        window.observe_vertical_ratio(Some(0.285));
        assert!(!window.manual_height_override);
        // User dragging divider to 0.38 marks manual override and preserves preferred_ratio.
        window.observe_vertical_ratio(Some(0.38));
        assert!(window.manual_height_override);
        assert_eq!(window.preferred_ratio(), Some(0.38));
        // Further manual drag updates preferred_ratio.
        window.observe_vertical_ratio(Some(0.22));
        assert_eq!(window.preferred_ratio(), Some(0.22));

        // Guard arms only for ratios materially different from 0.5.
        window.arm_new_split_guard(Some("v1".into()), Some(0.5), Duration::from_millis(600));
        assert!(!window.has_active_new_split_guard());
        window.arm_new_split_guard(Some("v1".into()), Some(0.28), Duration::from_millis(600));
        assert!(window.has_active_new_split_guard());
        window.reset_height_state();
        assert!(!window.has_active_new_split_guard());
        assert!(!window.manual_height_override);
        assert_eq!(window.last_applied_v_ratio, None);
    }

    #[test]
    fn a_stale_disconnect_cannot_unregister_a_new_dock_or_request_recovery() {
        let manager = RexDockManager::default();
        let key = (None, "rex".into(), "tab".into());
        let (old, old_rx) = mpsc::unbounded_channel();
        manager.register(&key, &check_in("old"), old).unwrap();
        let (new, _new_rx) = mpsc::unbounded_channel();
        manager.register(&key, &check_in("new"), new).unwrap();
        assert!(old_rx.is_closed());
        assert!(!manager.unregister(&key, "old"));
        assert_eq!(manager.connected.load(Ordering::Relaxed), 1);
        assert!(manager.unregister(&key, "new"));
        assert_eq!(manager.connected.load(Ordering::Relaxed), 0);
        let mut windows = manager.windows.lock().unwrap();
        let w = windows.get_mut(&key).unwrap();
        w.record_dock(Some("dock"));
        assert!(w.dock_block_id.is_none());
        w.record_dock(Some("replacement"));
        assert_eq!(w.dock_block_id.as_deref(), Some("replacement"));
    }

    #[test]
    fn dissolution_frees_the_slot_before_the_old_stream_disconnects() {
        let manager = RexDockManager::default();
        let key = (None, "rex".into(), "tab".into());
        let (old, mut old_rx) = mpsc::unbounded_channel();
        manager.register(&key, &check_in("old"), old).unwrap();
        assert!(manager.retire_dock(&key, "dock"));
        assert!(manager.windows.lock().unwrap()[&key]
            .dock_block_id
            .is_none());
        let (new, _rx) = mpsc::unbounded_channel();
        assert!(manager
            .register(&key, &check_in("late"), new.clone())
            .is_none());
        let mut replacement = check_in("next");
        replacement.dock_block_id = "dock2".into();
        manager.register(&key, &replacement, new).unwrap();
        assert_eq!(old_rx.try_recv().unwrap(), Down::Close);
        assert!(!manager.unregister(&key, "old"));
        assert_eq!(manager.connected.load(Ordering::Relaxed), 1);
        assert!(manager.unregister(&key, "next"));
        assert_eq!(manager.connected.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn check_in_must_match_the_expected_or_connected_block_until_it_dies() {
        let manager = RexDockManager::default();
        let key = (None, "rex".into(), "tab".into());
        let mut window = Window::default();
        window.record_dock(Some("dock"));
        manager.windows.lock().unwrap().insert(key.clone(), window);
        let mut other = check_in("other");
        other.dock_block_id = "other".into();
        let (tx, _rx) = mpsc::unbounded_channel();
        assert!(manager.register(&key, &other, tx.clone()).is_none());
        let (live, live_rx) = mpsc::unbounded_channel();
        manager.register(&key, &check_in("live"), live).unwrap();
        assert!(manager.register(&key, &other, tx.clone()).is_none());
        assert!(!live_rx.is_closed());
        drop(live_rx);
        manager.register(&key, &other, tx).unwrap();
        assert!(!manager.unregister(&key, "live"));
        assert!(manager.unregister(&key, "other"));
        assert_eq!(manager.connected.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn dock_handshake_and_local_focus_boundary() {
        use crate::agents::session_edit::Op;
        use tokio::io::{duplex, split, AsyncWriteExt};
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let (mut client, daemon) = duplex(4096);
        let (read, write) = split(daemon);
        let mut reader: Reader = Box::new(BufReader::new(read));
        let mut writer: Writer = Box::new(write);
        let focus = Op::PrepareRexFocus {
            pid: None,
            launch_id: Some("launch".into()),
        };
        for op in [
            focus.clone(),
            Op::OnMac {
                host_id: "remote".into(),
                edit: Box::new(focus),
            },
        ] {
            ipc::write_msg(&mut client, &ClientMsg::SessionEdit { op })
                .await
                .unwrap();
        }
        ipc::write_msg(
            &mut client,
            &ClientMsg::RexDock {
                frame: crate::integrations::rex_dock::Up::CheckIn(check_in("live")),
            },
        )
        .await
        .unwrap();
        client.shutdown().await.unwrap();
        assert!(matches!(
            control_loop(&mut reader, &mut writer, &state).await,
            Control::Closed
        ));
        let mut replies = BufReader::new(client);
        for expected in ["unauthenticatedCaller", "remoteRexFocusUnsupported"] {
            assert!(matches!(ipc::read_msg(&mut replies).await.unwrap(),
                Some(ServerMsg::SessionEdit { result: Err(error) }) if error == expected));
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    async fn accepts_dock(state: &Arc<ServerState>, info: &DockCheckIn, pid: u32) -> bool {
        use tokio::io::{duplex, split};
        let (mut client, daemon) = duplex(4096);
        let (read, write) = split(daemon);
        let mut reader: Reader = Box::new(BufReader::new(read));
        let mut writer: Writer = Box::new(write);
        ipc::write_msg(
            &mut client,
            &ClientMsg::RexDock {
                frame: crate::integrations::rex_dock::Up::CheckIn(info.clone()),
            },
        )
        .await
        .unwrap();
        matches!(
            control_loop_from(&mut reader, &mut writer, state, Ok(pid)).await,
            Control::RexDock(_)
        )
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn dock_requires_the_socket_pid_and_daemon_executable() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = test_state(dir.path());
        let exe = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let pid = std::process::id();
        for (claimed, path, accepted) in [
            (pid, "different", false),
            (pid + 1, exe.as_str(), false),
            (pid, exe.as_str(), true),
        ] {
            Arc::get_mut(&mut state).unwrap().exe_path = path.into();
            let mut info = check_in("live");
            info.pid = claimed;
            assert_eq!(accepts_dock(&state, &info, pid).await, accepted);
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn handoff_authenticates_only_the_original_dock_after_binary_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let mut old = test_state(dir.path());
        Arc::get_mut(&mut old).unwrap().exe_path = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let mut info = check_in("same-pane");
        info.pid = std::process::id();
        let key = (None, info.session_id.clone(), info.window_id.clone());
        assert!(accepts_dock(&old, &info, info.pid).await);
        let (tx, _rx) = mpsc::unbounded_channel();
        old.rex_docks.register(&key, &info, tx).unwrap();
        let path = dir.path().join("requests.sqlite3");
        let runtime = live_update::Runtime::open_at(&path, &old.registry).unwrap();
        runtime.checkpoint_handoff_state(&old).unwrap();
        let saved = runtime
            .store
            .metadata::<Value>("rex_docks_checkpoint")
            .unwrap()
            .unwrap();
        let mut next = test_state(dir.path());
        Arc::get_mut(&mut next).unwrap().exe_path = "replacement".into();
        assert!(!accepts_dock(&next, &info, info.pid).await);
        runtime.restore_handoff_state(&next).unwrap();
        assert!(!accepts_dock(&next, &info, info.pid + 1).await);
        for wrong in [
            DockCheckIn {
                instance_id: "other".into(),
                ..info.clone()
            },
            DockCheckIn {
                dock_block_id: "other".into(),
                ..info.clone()
            },
            DockCheckIn {
                window_id: "other".into(),
                ..info.clone()
            },
            DockCheckIn {
                master_block_id: "other".into(),
                ..info.clone()
            },
        ] {
            assert!(!accepts_dock(&next, &wrong, info.pid).await);
        }
        assert!(accepts_dock(&next, &info, info.pid).await);
        assert!(!accepts_dock(&next, &info, info.pid).await);
        let (tx, _rx) = mpsc::unbounded_channel();
        next.rex_docks.register(&key, &info, tx).unwrap();
        assert!(!accepts_dock(&next, &info, info.pid).await);
        assert!(next.rex_docks.unregister(&key, &info.instance_id));
        assert!(!accepts_dock(&next, &info, info.pid).await);

        let mut stale = saved;
        stale[0][1]["handoff_peer"]["birth"] = json!("previous-process");
        runtime
            .store
            .set_metadata("rex_docks_checkpoint", &stale)
            .unwrap();
        runtime.restore_handoff_state(&next).unwrap();
        assert!(!accepts_dock(&next, &info, info.pid).await);
    }

    #[test]
    fn handoff_accepts_older_window_fields() {
        let window: Window = serde_json::from_value(json!({"master_block_id":"master"})).unwrap();
        assert!(!window.detail_open);
        assert!(window.child_blocks.is_empty());
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn handoff_rollback_refreshes_layout_after_admission() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = test_state(dir.path());
        let runtime =
            live_update::Runtime::open_at(&dir.path().join("requests.sqlite3"), &state.registry)
                .unwrap();
        Arc::get_mut(&mut state).unwrap().recovery = Some(runtime.clone());
        let key = (None, "rex".into(), "rollback".into());
        let admission = runtime.close_admission().await;
        let operation = run_layout(&state, parent_window(&key, "master"), |_, c| {
            Ok((
                c.dock_block_id.clone(),
                c.active_detail_block_id.clone(),
                c.detail_open,
            ))
        });
        tokio::pin!(operation);
        assert!(futures_util::poll!(&mut operation).is_pending());
        assert!(terminal_placement::rex_window_lock(&key)
            .try_lock_owned()
            .is_err());
        {
            let mut windows = state.rex_docks.windows.lock().unwrap();
            let w = windows.entry(key).or_default();
            w.record_dock(Some("replacement"));
            w.active_block_id = Some("detail".into());
            w.detail_open = true;
        }
        drop(admission);
        assert_eq!(
            operation.await.unwrap(),
            (Some("replacement".into()), Some("detail".into()), true)
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test(start_paused = true)]
    async fn placement_blocks_recovery_but_shutdown_has_one_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let mut held = Vec::new();
        for tab in ["one", "two"] {
            let key = (None, "rex".into(), tab.into());
            let placement = begin_window(&state, parent_window(&key, "master")).await;
            assert!(terminal_placement::rex_window_lock(&key)
                .try_lock_owned()
                .is_err());
            let (tx, rx) = mpsc::unbounded_channel();
            let mut info = check_in("live");
            info.window_id = tab.into();
            state.rex_docks.register(&key, &info, tx).unwrap();
            held.push((key, placement, rx));
        }
        let start = tokio::time::Instant::now();
        recover_all_on_shutdown(&state).await;
        assert_eq!(start.elapsed().as_secs(), 4);
        for (key, _placement, mut rx) in held {
            assert_eq!(rx.try_recv().unwrap(), Down::Close);
            assert!(!state.rex_docks.unregister(&key, "live"));
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn nested_rows_use_the_birth_parent_but_layout_uses_the_master() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        let agents = &state.agents;
        let kind = AgentKind::Pi;
        agents.upsert_working(kind, "root", None, None);
        for (id, parent, anchor, depth) in [("p", "root", "master", 1), ("c", "p", "block-p", 2)] {
            agents.upsert_working(kind, id, None, None);
            assert!(agents.bind_collab_spawn(
                kind,
                id,
                None,
                Some((kind, parent.into())),
                Some(id.into()),
                depth,
                None,
                None,
                Some("rex".into()),
                false,
                crate::agents::collab::SpawnPermission::AgentDefault,
                None,
                Some(OwnedRexBlock {
                    server: None,
                    session_id: "rex".into(),
                    window_id: "tab".into(),
                    block_id: format!("block-{id}"),
                    parent_window_id: Some("tab".into()),
                    parent_block_id: Some(anchor.into()),
                    dedicated_window: false,
                    launch_id: format!("launch-{id}"),
                })
            ));
        }
        let root = owned_window(&state, &agents.active_record(kind, "c").unwrap()).unwrap();
        assert_eq!(root.parent_block_id, "master");
        let key = root.key();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let changed = state
            .rex_docks
            .register(&key, &check_in("live"), tx)
            .unwrap();
        let snapshot = build_snapshot(&state, &key);
        assert_eq!(snapshot.items.len(), 2);
        let child = &snapshot.items[1];
        assert_eq!(child.parent_block_id.as_deref(), Some("block-p"));
        assert_eq!(child.depth, 1);
        assert!(child.detached_supervision);
        assert_eq!(child.status, DockStatus::Working);
        let probe = state
            .close_coord
            .begin_probe(
                (kind, "c".into()),
                1,
                crate::agents::collab::close_coord::CloseTrigger::AutoGrace,
            )
            .unwrap();
        invalidate_child_probe(&state, &key, "block-c");
        assert!(!probe.is_valid());
        assert_eq!(
            focus_receipt(&state, None, Some("launch-c"))["blockId"],
            "block-c"
        );
        agents.force_idle("c");
        agents.set_supervisor(kind, "c", kind, "root").unwrap();
        agents.set_explicit_title(kind, "c", Some("Review"), None);
        push_all_docks(&state);
        changed.notified().await;
        let updated = build_snapshot(&state, &key);
        assert_eq!(updated.items[1].status, DockStatus::Idle);
        assert_eq!(updated.items[1].label, "Review");
        assert!(!updated.items[1].detached_supervision);
        assert_eq!(updated.items[1].parent_session_id.as_deref(), Some("p"));
        // The native close can arrive before the session-end hook.
        state
            .rex_docks
            .windows
            .lock()
            .unwrap()
            .get_mut(&key)
            .unwrap()
            .retain_live(vec!["block-p".into()]);
        assert_eq!(build_snapshot(&state, &key).items.len(), 1);
        close_dock(&state, &root, "dock").unwrap();
        assert_eq!(rx.try_recv().unwrap(), Down::Close);
        assert!(!state.rex_docks.unregister(&key, "live"));
    }
}
