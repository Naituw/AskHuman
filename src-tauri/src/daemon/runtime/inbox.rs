//! Shared Popup Host dispatch, authenticated request routing, and bounded recovery.
use super::*;
use crate::daemon::popup_inbox::{
    Host, Launch, Lease, Recovery, ReloadComplete, ReloadOutcome, ReloadStart, SavedHost,
};
use inherited::{Ending, Inherited};
use std::collections::HashSet;

pub(super) async fn write_popup_message<W: tokio::io::AsyncWrite + Unpin>(
    writer: &mut W,
    message: &ServerMsg,
    announcement: &super::live_update::PopupAnnouncement,
) -> std::io::Result<()> {
    ipc::write_msg(writer, message).await?;
    announcement.written(message);
    Ok(())
}

/// Upper bound on captured popup host stderr that may reach the daemon log.
const POPUP_HOST_STDERR_LIMIT: usize = 8192;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct PopupBinding {
    #[serde(default)]
    pub birth: Option<String>,
    pub token: String,
    pub pid: u32,
}

pub(super) fn context(
    entry: &InteractionEntry,
) -> Option<Arc<crate::daemon::recovery::RequestContext>> {
    match entry {
        InteractionEntry::Remote(_) => None,
        InteractionEntry::Ask(entry) => entry.request().recovery.clone(),
        InteractionEntry::Confirm(entry) => entry.coordinator.recovery(),
    }
}

pub(super) fn save_independent_lease(
    entry: &InteractionEntry,
    pid: u32,
    tx: &tokio::sync::mpsc::UnboundedSender<ServerMsg>,
) -> bool {
    let Some(context) = context(entry) else {
        return false;
    };
    let binding = PopupBinding {
        birth: crate::daemon::recovery::process_birth(pid),
        token: entry.token().to_string(),
        pid,
    };
    if let Err(error) = context.save("popup/independent", &binding) {
        log(&format!("cannot save popup lease: {error}"));
        return false;
    }
    let _ = tx.send(ServerMsg::Recovery {
        version: crate::daemon::recovery::VERSION,
        event: serde_json::to_value(crate::daemon::recovery::Event::PopupLease {
            token: binding.token,
        })
        .unwrap(),
    });
    true
}

pub(super) fn retained_popup(entry: &InteractionEntry) -> bool {
    context(entry)
        .and_then(|context| {
            context
                .load::<PopupBinding>("popup/independent")
                .ok()
                .flatten()
        })
        .is_some_and(|binding| {
            crate::daemon::recovery::process_alive(binding.pid, binding.birth.as_deref())
        })
}

pub(super) async fn reconnect_popup(
    token: String,
    pid: u32,
    request_id: Option<String>,
    reader: Reader,
    mut writer: Writer,
    state: &Arc<ServerState>,
) {
    while state
        .recovery
        .as_ref()
        .is_some_and(|runtime| runtime.is_restoring())
    {
        if state.closing.load(Ordering::SeqCst) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let entries = state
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
        );
    let entry = entries.into_iter().find(|entry| {
        context(entry)
            .and_then(|context| {
                context
                    .load::<PopupBinding>("popup/independent")
                    .ok()
                    .flatten()
            })
            .is_some_and(|binding| binding.token == token && binding.pid == pid)
    });
    if let Some(entry) = entry {
        let (tx, mut messages) = tokio::sync::mpsc::unbounded_channel();
        let announcement = state.popup_announcement.clone();
        let write_task = tokio::spawn(async move {
            while let Some(message) = messages.recv().await {
                if write_popup_message(&mut writer, &message, &announcement)
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        match entry {
            InteractionEntry::Remote(_) => unreachable!("independent leases are local"),
            InteractionEntry::Ask(entry) => serve_gui(entry, reader, tx, write_task, state).await,
            InteractionEntry::Confirm(entry) => {
                serve_confirm_gui(entry, reader, tx, write_task, state).await
            }
        }
    } else if let Some(id) = request_id {
        if let Some(runtime) = &state.recovery {
            let binding = runtime
                .store
                .load_checkpoint(&id, "popup/independent")
                .ok()
                .flatten()
                .and_then(|value| serde_json::from_value::<PopupBinding>(value).ok());
            if binding.is_some_and(|binding| binding.token == token && binding.pid == pid) {
                let winner =
                    super::live_update::saved_winner(state, &id).unwrap_or_else(|| "system".into());
                let _ = ipc::write_msg(
                    &mut writer,
                    &ServerMsg::Cancel {
                        request_id: id,
                        winner,
                        keep_draft: false,
                    },
                )
                .await;
            }
        }
    } else if let Some(entry) = state.registry.attach_gui(&token) {
        let (tx, mut messages) = tokio::sync::mpsc::unbounded_channel();
        let _ = save_independent_lease(&entry, pid, &tx);
        let announcement = state.popup_announcement.clone();
        let write_task = tokio::spawn(async move {
            while let Some(message) = messages.recv().await {
                if write_popup_message(&mut writer, &message, &announcement)
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        match entry {
            InteractionEntry::Remote(_) => unreachable!("independent leases are local"),
            InteractionEntry::Ask(entry) => serve_gui(entry, reader, tx, write_task, state).await,
            InteractionEntry::Confirm(entry) => {
                serve_confirm_gui(entry, reader, tx, write_task, state).await
            }
        }
    }
}

async fn capture_popup_stderr(
    mut stream: impl tokio::io::AsyncRead + Unpin,
    captured: &mut Vec<u8>,
) {
    use tokio::io::AsyncReadExt;
    let mut buffer = [0u8; 1024];
    loop {
        match stream.read(&mut buffer).await {
            Ok(0) => break,
            Ok(read) => {
                let room = POPUP_HOST_STDERR_LIMIT.saturating_sub(captured.len());
                captured.extend_from_slice(&buffer[..read.min(room)]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

/// Owns the popup host's process until it exits: captures its stderr for the daemon log, reaps
/// it, and ends it early when `abandon` fires (the daemon gave up on the host before it
/// authenticated, so nothing will ever talk to it and nothing else would end it).
async fn reap_popup_host(
    mut child: tokio::process::Child,
    pid: u32,
    abandon: Arc<tokio::sync::Notify>,
    report: impl FnOnce(String),
) {
    let mut stderr = child.stderr.take();
    let mut captured = Vec::new();
    // Whether the stderr reader is done (end of file or a read error). That says nothing about the
    // process, which can keep running without a stderr, so it never ends the wait for the process.
    let mut drain_finished = false;
    let mut abandoned = false;
    let status = {
        let drain = async {
            if let Some(stderr) = stderr.as_mut() {
                capture_popup_stderr(stderr, &mut captured).await;
            }
        };
        tokio::pin!(drain);
        loop {
            tokio::select! {
                biased;
                status = child.wait() => {
                    // A terminal/opener descendant may retain stderr after the host exits.
                    // Bound the diagnostic snapshot without closing a descendant's inherited pipe.
                    if !drain_finished {
                        drain_finished =
                            tokio::time::timeout(Duration::from_millis(100), &mut drain)
                                .await
                                .is_ok();
                    }
                    break status;
                }
                _ = abandon.notified() => {
                    abandoned = true;
                    // A host that never got past the handshake has nothing to save.
                    let _ = child.start_kill();
                    if !drain_finished {
                        drain_finished =
                            tokio::time::timeout(Duration::from_millis(100), &mut drain)
                                .await
                                .is_ok();
                    }
                    break child.wait().await;
                }
                // The host's stderr is at its end while the host is not: keep waiting for either
                // its exit or the order to end it.
                _ = &mut drain, if !drain_finished => {
                    drain_finished = true;
                }
            }
        }
    };
    if !drain_finished {
        if let Some(mut stderr) = stderr {
            tokio::spawn(async move {
                // Discard late output until EOF so writers do not receive SIGPIPE/EPIPE.
                let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
            });
        }
    }
    if abandoned {
        // Being killed is the expected end here, not a crash worth an exit-status report.
        let text = String::from_utf8_lossy(&captured);
        report(format!(
            "popup host pid={pid} was given up before it connected and has been ended: {:?}",
            text.trim_end()
        ));
        return;
    }
    match status {
        Ok(status) if status.success() => {}
        Ok(status) => {
            let text = String::from_utf8_lossy(&captured);
            report(format!(
                "popup host pid={pid} exited with {status}: {:?}",
                text.trim_end()
            ));
        }
        Err(error) => report(format!("popup host pid={pid} wait failed: {error}")),
    }
}

fn terminal(entry: &InteractionEntry) -> bool {
    match entry {
        InteractionEntry::Remote(_) => false,
        InteractionEntry::Ask(entry) => entry.coordinator.is_finalizing(),
        InteractionEntry::Confirm(entry) => entry.coordinator.is_terminal(),
    }
}
fn connect_entry(entry: &InteractionEntry, tx: &tokio::sync::mpsc::UnboundedSender<ServerMsg>) {
    match entry {
        InteractionEntry::Remote(_) => {}
        InteractionEntry::Ask(entry) => {
            entry.gui_connected.store(true, Ordering::SeqCst);
            *entry.gui.lock().unwrap() = Some(tx.clone());
        }
        InteractionEntry::Confirm(entry) => {
            entry.gui_connected.store(true, Ordering::SeqCst);
            *entry.gui.lock().unwrap() = Some(tx.clone());
        }
    }
}
pub(super) fn detach_entry(
    entry: &InteractionEntry,
    tx: &tokio::sync::mpsc::UnboundedSender<ServerMsg>,
) -> bool {
    let (slot, connected) = match entry {
        InteractionEntry::Remote(_) => return false,
        InteractionEntry::Ask(entry) => (&entry.gui, &entry.gui_connected),
        InteractionEntry::Confirm(entry) => (&entry.gui, &entry.gui_connected),
    };
    let mut slot = slot.lock().unwrap();
    if slot
        .as_ref()
        .is_some_and(|current| current.same_channel(tx))
    {
        *slot = None;
        connected.store(false, Ordering::SeqCst);
        return true;
    }
    false
}
// A host can keep its current presentation until pending requests and Settings close.
fn live_effective_persistent(state: &ServerState) -> bool {
    let live = state.popup_inbox.lock().unwrap().effective_persistent();
    live.unwrap_or_else(|| state.config.lock().unwrap().general.new_window_design)
}

pub(super) fn show_entry(
    entry: &InteractionEntry,
    tx: &tokio::sync::mpsc::UnboundedSender<ServerMsg>,
    state: &Arc<ServerState>,
) {
    if terminal(entry) {
        return;
    }
    // A popup ignores AgentResolved before Show. Serialize both with publication of the sender.
    let mut note_mode = match entry {
        InteractionEntry::Ask(note) if note.request().r#async => {
            Some(note.gui_note_mode.lock().unwrap())
        }
        _ => None,
    };
    connect_entry(entry, tx);
    let mut show = entry.show();
    if let InteractionEntry::Remote(remote) = entry {
        remote.held.store(true, Ordering::SeqCst);
        // A notification may be dismissed without ever showing the remote body.
        if !live_effective_persistent(state) {
            remote.shown.store(true, Ordering::SeqCst);
        }
        let _ = tx.send(ServerMsg::Show(show));
        return;
    }
    show.sequence = entry.seq();
    if let InteractionEntry::Ask(entry) = entry {
        if let (Some(last), crate::models::InteractionRequest::Ask(ask)) =
            (note_mode.as_deref_mut(), &mut show.interaction)
        {
            ask.reply_mode = Some(notes::reply_mode(state, entry));
            *last = ask.reply_mode;
        }
        if let Some(resolved) = entry.resolved_agent.lock().unwrap().as_ref() {
            show.agent_kind = resolved.kind.clone().or(show.agent_kind);
            show.agent_pid = resolved.pid.or(show.agent_pid);
        }
    }
    let identity = show
        .agent_kind
        .as_deref()
        .and_then(AgentKind::parse)
        .zip(show.agent_session_id.as_deref())
        .filter(|(_, session_id)| !session_id.trim().is_empty())
        .map(|(kind, session_id)| (kind, session_id.to_string()));
    if let Some((kind, session_id)) = &identity {
        show.agent_session_title = state.agents.cached_session_title(*kind, session_id);
    }
    if tx.send(ServerMsg::Show(show)).is_ok() {
        if let InteractionEntry::Confirm(entry) = entry {
            spawn_confirm_popup_watchdog(entry.clone());
        }
    }
    drop(note_mode);
    refresh_session_title(entry, tx, state);
}

/// Both popup transports attach a sender to each visible request. Push only mode changes.
pub(super) fn refresh_note_modes(state: &Arc<ServerState>) {
    for entry in state.registry.in_flight_entries() {
        if !entry.request().r#async || entry.coordinator.is_finalizing() {
            continue;
        }
        let mut last = entry.gui_note_mode.lock().unwrap();
        let Some(tx) = entry.gui.lock().unwrap().clone() else {
            continue;
        };
        let mode = notes::reply_mode(state, &entry);
        if last.replace(mode) != Some(mode) {
            send_note_mode(state, &entry, &tx, mode);
        }
    }
}

/// Focus also refreshes the resolved Agent identity.
pub(super) fn refresh_note_mode(
    state: &Arc<ServerState>,
    entry: &RequestEntry,
    tx: &tokio::sync::mpsc::UnboundedSender<ServerMsg>,
) {
    if !entry.request().r#async || entry.coordinator.is_finalizing() {
        return;
    }
    let mut last = entry.gui_note_mode.lock().unwrap();
    if !entry
        .gui
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|current| current.same_channel(tx))
    {
        return;
    }
    let mode = notes::reply_mode(state, entry);
    *last = Some(mode);
    send_note_mode(state, entry, tx, mode);
}

fn send_note_mode(
    state: &Arc<ServerState>,
    entry: &RequestEntry,
    tx: &tokio::sync::mpsc::UnboundedSender<ServerMsg>,
    mode: crate::models::ReplyMode,
) {
    let resolved = super::popup_resolved_agent(state, entry);
    if let Err(error) = tx.send(ServerMsg::AgentResolved {
        request_id: Some(entry.request_id.clone()),
        kind: resolved.kind,
        pid: resolved.pid,
        launch_id: resolved.launch_id,
        reply_mode: Some(mode),
    }) {
        log(&format!("cannot refresh note reply mode: {error}"));
    }
}

/// Route a note on either popup transport. Ordinary submissions keep their existing path.
pub(super) async fn submit_ask_answer(
    state: &Arc<ServerState>,
    entry: &Arc<RequestEntry>,
    result: ChannelResult,
    directive: Option<crate::daemon::away::Directive>,
    wake: bool,
) -> Result<bool, String> {
    if !entry.request().r#async || result.action != ChannelAction::Send {
        return Ok(entry
            .coordinator
            .try_submit_with_directive(result, directive));
    }
    if entry.coordinator.is_finalizing() {
        return Ok(false);
    }
    let _operation = if let Some(context) = &entry.request().recovery {
        let Some(operation) = context.operation() else {
            return Ok(false);
        };
        Some(operation)
    } else {
        None
    };
    let reply = notes::route_reply(state, entry, &result, wake)
        .await
        .map_err(notes::Reject::into_reason)?
        .into_reply();
    Ok(entry.coordinator.try_submit_note(result, directive, reply))
}

/// Resolve display metadata off the request critical path in either popup mode.
pub(super) fn refresh_session_title(
    entry: &InteractionEntry,
    tx: &tokio::sync::mpsc::UnboundedSender<ServerMsg>,
    state: &Arc<ServerState>,
) {
    let show = entry.show();
    let kind = show
        .agent_kind
        .as_deref()
        .and_then(AgentKind::parse)
        .or_else(|| {
            if let InteractionEntry::Ask(entry) = entry {
                entry
                    .resolved_agent
                    .lock()
                    .unwrap()
                    .as_ref()
                    .and_then(|resolved| resolved.kind.as_deref().and_then(AgentKind::parse))
            } else {
                None
            }
        });
    if let Some((kind, session_id)) = kind
        .zip(show.agent_session_id.clone())
        .filter(|(_, sid)| !sid.trim().is_empty())
    {
        let request_id = show.request_id.clone();
        let project = show.project.clone();
        let tx = tx.clone();
        let state = state.clone();
        let entry = entry.clone();
        tokio::task::spawn_blocking(move || {
            if terminal(&entry) {
                return;
            }
            let config = state.config.lock().unwrap().codex_desktop.clone();
            let title = crate::agents::title_history::resolve_popup_title_recorded(
                kind,
                &session_id,
                state.agents.cached_session_title(kind, &session_id),
                &config,
                Some(project.as_str()).filter(|project| !project.trim().is_empty()),
            );
            if let Some(title) = title.filter(|_| !terminal(&entry)) {
                let _ = tx.send(ServerMsg::PopupSessionTitle { request_id, title });
            }
        });
    }
}

/// Push an updated session title to every live popup request belonging to `(kind, session_id)`.
/// When `explicit_title` is `None` (title cleared), re-resolves the native title off-thread.
pub(super) fn notify_session_title_changed(
    state: &Arc<ServerState>,
    kind: AgentKind,
    session_id: &str,
    explicit_title: Option<&str>,
) {
    if session_id.trim().is_empty() {
        return;
    }
    let entries = state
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
        );
    for entry in entries {
        if terminal(&entry) {
            continue;
        }
        let show = entry.show();
        if show.agent_session_id.as_deref() != Some(session_id) {
            continue;
        }
        let entry_kind = show
            .agent_kind
            .as_deref()
            .and_then(AgentKind::parse)
            .or_else(|| {
                if let InteractionEntry::Ask(ask) = &entry {
                    ask.resolved_agent
                        .lock()
                        .unwrap()
                        .as_ref()
                        .and_then(|resolved| resolved.kind.as_deref().and_then(AgentKind::parse))
                } else {
                    None
                }
            });
        if entry_kind != Some(kind) {
            continue;
        }
        let tx = match &entry {
            InteractionEntry::Ask(ask) => ask.gui.lock().unwrap().clone(),
            InteractionEntry::Confirm(confirm) => confirm.gui.lock().unwrap().clone(),
            InteractionEntry::Remote(_) => None,
        };
        let Some(tx) = tx else {
            continue;
        };
        if let Some(title) = explicit_title {
            let _ = tx.send(ServerMsg::PopupSessionTitle {
                request_id: show.request_id,
                title: title.to_string(),
            });
        } else {
            refresh_session_title(&entry, &tx, state);
        }
    }
}
pub(super) fn prune_inbox(state: &Arc<ServerState>) {
    let mut host = state.popup_inbox.lock().unwrap();
    let tx = host.sender();
    for request in host.requests() {
        if terminal(&request.value) {
            if let Some(tx) = &tx {
                let winner = match &request.value {
                    InteractionEntry::Remote(_) => continue,
                    InteractionEntry::Ask(entry) => entry.coordinator.winner_channel_id(),
                    InteractionEntry::Confirm(entry) => entry.coordinator.winner_channel_id(),
                }
                .unwrap_or_else(|| "system".into());
                let _ = tx.send(ServerMsg::Cancel {
                    request_id: request.id.clone(),
                    winner,
                    keep_draft: false,
                });
                detach_entry(&request.value, tx);
            }
            host.remove(&request.id);
        }
    }
}
pub(super) fn fail_surface(entry: &InteractionEntry) {
    match entry {
        InteractionEntry::Remote(e) => e.held.store(false, Ordering::SeqCst),
        InteractionEntry::Ask(entry) => {
            entry
                .coordinator
                .surface_lost("popup", "popup host could not be restored");
        }
        InteractionEntry::Confirm(entry) => {
            if entry.mark_failed("popup", "popup host could not be restored") {
                entry
                    .coordinator
                    .fallback(ConfirmFallbackReason::NoAvailableChannel);
            }
        }
    }
}

fn spawn_inbox_process(
    exe: &std::path::Path,
    token: &str,
    handoff_id: Option<&str>,
    abandon: Arc<tokio::sync::Notify>,
) -> std::io::Result<u32> {
    use std::process::{Command, Stdio};
    // Capture the host's stderr so a failed startup is visible in daemon.log, while routine
    // toolkit noise from successful hosts never reaches the log. Applies to every platform:
    // Unix hosts skip the /dev/null redirect, Windows never had one.
    let runtime = tokio::runtime::Handle::try_current().map_err(std::io::Error::other)?;
    let mut command = Command::new(exe);
    crate::executable::inherit_launch_entry(&mut command)?;
    #[cfg(target_os = "linux")]
    crate::display::apply(&mut command);
    command.arg("--popup-host").arg("--token").arg(token);
    if let Some(id) = handoff_id {
        command.arg("--reload-handoff").arg(id);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    crate::daemon::spawn::configure_background(&mut command);
    let child = tokio::process::Command::from(command).spawn()?;
    let pid = child
        .id()
        .ok_or_else(|| std::io::Error::other("spawned popup host has no pid"))?;
    runtime.spawn(reap_popup_host(child, pid, abandon, |message| {
        log(&message)
    }));
    Ok(pid)
}

/// How long a host the daemon started has to authenticate before the daemon gives up on it.
const HOST_STARTUP_TIMEOUT: Duration = Duration::from_secs(5);

fn spawn_inbox_host(lease: Lease, state: &Arc<ServerState>) -> bool {
    spawn_inbox_host_with_handoff(lease, None, state)
}

fn spawn_inbox_host_with_handoff(
    lease: Lease,
    handoff_id: Option<&str>,
    state: &Arc<ServerState>,
) -> bool {
    if state.closing.load(Ordering::SeqCst) {
        return false;
    }
    // The lease may have been given up since it was reserved; a host started for it would be
    // nobody's, and nothing would end it.
    let Some(abandon) = state
        .popup_inbox
        .lock()
        .unwrap()
        .abandon_signal(lease.generation)
    else {
        return false;
    };
    let result = std::env::current_exe()
        .and_then(|exe| spawn_inbox_process(&exe, &lease.token, handoff_id, abandon));
    match result {
        Ok(pid) => log(&format!(
            "popup host started generation={} pid={pid} pending={} handoff={}",
            lease.generation,
            state.popup_inbox.lock().unwrap().requests().len(),
            handoff_id.is_some()
        )),
        Err(error) => {
            log(&format!("failed to start popup host: {error}"));
            recover_inbox(state, lease.generation);
            return false;
        }
    }
    tokio::spawn(expire_unauthenticated(state.clone(), lease.generation));
    true
}

/// Give a host [`HOST_STARTUP_TIMEOUT`] to authenticate, then give its lease up: the process the
/// daemon holds for it is ended and recovery decides what happens to the requests waiting for a
/// host. Also used for a host kept across a live update, whose process is ended too when it is
/// this daemon's own child (see [`adopt_host`]).
pub(super) async fn expire_unauthenticated(state: Arc<ServerState>, generation: u64) {
    let expired = startup_window(
        || state.closing.load(Ordering::SeqCst),
        || {
            state
                .recovery
                .as_ref()
                .is_some_and(|runtime| runtime.is_restoring())
        },
    )
    .await;
    if expired {
        recover(&state, generation, Cause::StartupTimeout);
    }
}

/// Waits out [`HOST_STARTUP_TIMEOUT`]; `true` once it has passed, `false` if the daemon is
/// closing. A daemon that is still restoring does not take hosts in yet (see
/// `handle_popup_host_supported`), so a host's silence says nothing while that lasts: the window
/// starts over for as long as the restore does.
async fn startup_window(closing: impl Fn() -> bool, restoring: impl Fn() -> bool) -> bool {
    loop {
        tokio::time::sleep(HOST_STARTUP_TIMEOUT).await;
        if closing() {
            return false;
        }
        if !restoring() {
            return true;
        }
    }
}

/// Why a host's lease is being recovered.
enum Cause {
    /// A host that had been accepted went away.
    Disconnected,
    /// A host did not authenticate in time. Acts only if it is still waiting, in the same step
    /// that authentication would have taken it in, so a host that got in first is left alone.
    StartupTimeout,
    /// The process of a host kept across a live update is gone before it reconnected. Acts only
    /// if its lease is still waiting, like [`Cause::StartupTimeout`].
    HostExited,
}

pub(super) fn recover_inbox(state: &Arc<ServerState>, generation: u64) {
    recover(state, generation, Cause::Disconnected);
}

/// The host saved by the previous image, ready to be published as the current one. When it is
/// this daemon's own child, inherited across the update, giving its lease up ends the process:
/// no waiter of ours holds it, so nothing else ever would, and a host left running keeps
/// reconnecting to a daemon that no longer expects it.
///
/// That is only done for a host the start time identifies: the one on record is the one the
/// process with that pid has now. Anything less cannot tell the saved host from another child that
/// was given its pid after the host was gone (`process_alive` accepts such a pid, since it only
/// decides whether to wait), and a wrong process must not be ended. Such a host is still waited
/// for and still recovered when it exits. Once identified, the pid stays this process until it is
/// reaped, and [`Inherited`] is the only thing that reaps it: the proof it makes before the signal
/// is that the pid is still unreaped.
pub(super) fn adopt_host(state: &ServerState, saved: SavedHost) -> Host<InteractionEntry> {
    let pid = saved.pid;
    let identified = is_the_saved_process(
        &saved,
        crate::daemon::recovery::process_birth(pid).as_deref(),
    );
    let mut host = Host::restore_for_image(saved, state.startup_fp);
    if identified {
        // Attached before the host is published: no way of giving the lease up can come first.
        let inherited = state.inherited.clone();
        host.end_when_abandoned(move || end_inherited_host(&inherited, pid));
    } else {
        log(&format!(
            "popup host pid={pid} cannot be identified by its start time; it will not be ended if given up"
        ));
    }
    host
}

/// Whether the start time on record is the one the process has now. Neither side being known is
/// not enough, and neither is one of them.
fn is_the_saved_process(saved: &SavedHost, current_birth: Option<&str>) -> bool {
    matches!(
        (saved.birth.as_deref(), current_birth),
        (Some(recorded), Some(current)) if recorded == current
    )
}

fn end_inherited_host(inherited: &Inherited, pid: u32) {
    match inherited.end(pid) {
        Ending::Signalled => log(&format!(
            "popup host pid={pid} was given up before it reconnected; ending it"
        )),
        Ending::Failed(error) => log(&format!("cannot end popup host pid={pid}: {error}")),
        // Not ours to end, or already gone: nothing is left to do.
        Ending::AlreadyGone | Ending::NotOurs => {}
    }
}

/// Recovers the lease of a host kept across a live update as soon as its process is gone, instead
/// of when the startup timer runs out. Does nothing unless the host is this daemon's own inherited
/// child and has not reconnected yet. Call it once the restore is complete: recovery decides what
/// to start from the requests waiting for a host, and those are only all known by then.
///
/// The watcher holds the state weakly. It lasts as long as the host does, and a daemon that
/// resumes after a failed update builds a new state; the old one must not be kept alive for it.
pub(super) fn recover_adopted_host_when_gone(state: &Arc<ServerState>) {
    let Some((generation, pid)) = state.popup_inbox.lock().unwrap().adopted_waiting() else {
        return;
    };
    let Some(mut watch) = state.inherited.watch(pid) else {
        return;
    };
    let state = Arc::downgrade(state);
    tokio::spawn(async move {
        watch.exited().await;
        if let Some(state) = state.upgrade() {
            recover(&state, generation, Cause::HostExited);
        }
    });
}

fn recover(state: &Arc<ServerState>, generation: u64, cause: Cause) {
    if state.closing.load(Ordering::SeqCst) {
        return;
    }
    prune_inbox(state);
    let prewarm = has_display() && warm_enabled(state) && !state.draining.load(Ordering::SeqCst);
    let recovery = {
        let mut host = state.popup_inbox.lock().unwrap();
        match cause {
            Cause::Disconnected => host.disconnected(generation, Instant::now(), prewarm),
            Cause::StartupTimeout => host.startup_timed_out(generation, Instant::now(), prewarm),
            Cause::HostExited => host.host_exited(generation, Instant::now(), prewarm),
        }
    };
    if !matches!(recovery, Recovery::Stale) {
        match cause {
            Cause::StartupTimeout => log("popup host startup timed out"),
            Cause::HostExited => log("popup host exited before it reconnected"),
            Cause::Disconnected => {}
        }
    }
    match recovery {
        Recovery::Restart(lease) => {
            spawn_inbox_host(lease, state);
        }
        Recovery::Failed(requests) => {
            log("popup host recovery limit reached");
            for request in requests {
                fail_surface(&request.value);
            }
        }
        Recovery::Idle => {
            for mirror in state.registry.mirrors() {
                ios_multiplex::RemoteBridge::present(state, mirror);
            }
        }
        Recovery::Stale => {}
    }
}

/// Whether a popup host cannot be started right now because hosts keep failing to start. A
/// surface that depends on a new host must not be committed to meanwhile: the request would wait
/// for a host that is not coming (see [`dispatch_inbox_popup`]).
pub(super) fn popup_launch_blocked(state: &Arc<ServerState>) -> bool {
    state
        .popup_inbox
        .lock()
        .unwrap()
        .would_refuse(Instant::now())
}

/// Returns `false`, registering nothing, when hosts have been failing and none may be started
/// now; the caller treats the popup like any other channel that could not be delivered to.
pub(super) fn dispatch_inbox_popup(entry: InteractionEntry, state: &Arc<ServerState>) -> bool {
    prune_inbox(state);
    let reveal_probe = matches!(&entry, InteractionEntry::Ask(ask)
        if ask.probe == Some(crate::onboarding::probe::ProbeTarget::Popup))
        && (live_effective_persistent(state)
            || state.config.lock().unwrap().general.new_window_design);
    let (tx, launch, added) = {
        let mut host = state.popup_inbox.lock().unwrap();
        let now = Instant::now();
        if host.get(entry.request_id()).is_none() && host.would_refuse(now) {
            return false;
        }
        if matches!(entry, InteractionEntry::Remote(_))
            && host.adopted()
            && host.v7_sender().is_none()
        {
            return true;
        }
        let added = host.enqueue(entry.request_id().to_string(), entry.seq(), entry.clone());
        let launch = if added {
            host.launch(now)
        } else {
            Launch::Running
        };
        let tx = if host.is_reloading() {
            None
        } else if matches!(entry, InteractionEntry::Remote(_)) {
            host.v7_sender()
        } else {
            host.sender().filter(|_| host.visible(entry.request_id()))
        };
        // A cold host consumes this target after receiving its initial requests.
        if added && reveal_probe && tx.is_none() {
            host.request_focus(entry.request_id());
        }
        (tx, launch, added)
    };
    if !added {
        return true;
    }
    if let Some(tx) = tx {
        show_entry(&entry, &tx, state);
        if reveal_probe {
            let _ = tx.send(ServerMsg::FocusPopup {
                request_id: entry.request_id().to_owned(),
                settings_tab: None,
            });
        }
    }
    if let Launch::Started(lease) = launch {
        spawn_inbox_host(lease, state);
    }
    // Startup failure is delivered through the request's channel-failure contract. Do not
    // cancel it again here, or bypass a recovery attempt that is already in flight.
    true
}
pub(super) fn prewarm_inbox(state: &Arc<ServerState>) {
    if !warm_enabled(state) || !has_display() || state.draining.load(Ordering::SeqCst) {
        return;
    }
    // A refused launch (hosts have been failing) just leaves the host cold; a request that
    // arrives later is refused or served by the same rule.
    let launch = state.popup_inbox.lock().unwrap().launch(Instant::now());
    if let Launch::Started(lease) = launch {
        spawn_inbox_host(lease, state);
    }
}
pub(super) fn recycle_inbox(state: &Arc<ServerState>) {
    prune_inbox(state);
    let mut host = state.popup_inbox.lock().unwrap();
    if host.workspace_open
        && !state.draining.load(Ordering::SeqCst)
        && !state.closing.load(Ordering::SeqCst)
    {
        return;
    }
    if let Some(tx) = host.stop_idle() {
        let _ = tx.send(ServerMsg::PopupHostShutdown);
    }
}
/// The existing focus command with no target means "return to the workspace".
/// Use the same generation and cold-start reservation as a real request, without a fake row.
pub(super) async fn open_inbox(state: &Arc<ServerState>, settings_tab: Option<String>) -> bool {
    // `--inbox` can follow `config set` before the debounced watcher delivers the new mode.
    refresh_inbox_config_from_disk(state);
    if !has_display()
        || state.draining.load(Ordering::SeqCst)
        || state.closing.load(Ordering::SeqCst)
    {
        return false;
    }
    let new_window_design = state.config_snapshot().general.new_window_design;
    let (launch, receipt) = {
        let mut host = state.popup_inbox.lock().unwrap();
        // While embedded Settings is already open, keep reusing it even after newWindowDesign
        // was toggled off inside it, so external Settings triggers do not open a second window.
        let reuse_open_settings = host.settings_open && host.sender().is_some();
        if settings_tab.is_some()
            && ((!new_window_design && !reuse_open_settings)
                || host.adopted()
                || host.is_reloading())
        {
            return false;
        }
        if settings_tab.is_none() && !new_window_design && host.effective_persistent() != Some(true)
        {
            return false;
        }
        let launch = host.launch(Instant::now());
        if matches!(launch, Launch::Refused) {
            return false;
        }
        host.workspace_open = true;
        let receipt = if let Some(tab) = settings_tab {
            Some(host.request_settings(tab))
        } else {
            if let Some(tx) = host.sender() {
                let _ = tx.send(ServerMsg::FocusPopup {
                    request_id: String::new(),
                    settings_tab: None,
                });
            } else {
                host.request_focus("");
            }
            None
        };
        (launch, receipt)
    };
    if let Launch::Started(lease) = launch {
        if !spawn_inbox_host(lease, state) {
            return false;
        }
    }
    match receipt {
        Some(receipt) => receipt.await.is_ok(),
        None => true,
    }
}

pub(super) fn focus_inbox_request(state: &Arc<ServerState>, id: &str) -> bool {
    let resolved = if let Some(rest) = id.strip_prefix("remote-origin:") {
        let Some((host, origin_id)) = rest.split_once(':') else {
            return false;
        };
        let Some(entry) = state.registry.remote_by_origin(host, origin_id) else {
            return false;
        };
        entry.request.ui_key.clone()
    } else {
        id.to_string()
    };
    let mut host = state.popup_inbox.lock().unwrap();
    if host.get(&resolved).is_none() {
        return false;
    }
    if let Some(tx) = host.sender() {
        let _ = tx.send(ServerMsg::FocusPopup {
            request_id: resolved,
            settings_tab: None,
        });
    } else {
        host.request_focus(&resolved);
    }
    true
}

pub(super) async fn handle_popup_host<R, W>(
    token: String,
    reader: R,
    writer: W,
    state: &Arc<ServerState>,
) where
    R: tokio::io::AsyncBufRead + Unpin + Send,
    W: tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    handle_popup_host_supported(token, None, Vec::new(), reader, writer, state).await;
}

pub(super) async fn handle_popup_host_supported<R, W>(
    token: String,
    pid: Option<u32>,
    known_ids: Vec<String>,
    reader: R,
    writer: W,
    state: &Arc<ServerState>,
) where
    R: tokio::io::AsyncBufRead + Unpin + Send,
    W: tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    handle_popup_host_version(token, pid, (known_ids, vec![]), 6, reader, writer, state).await
}

pub(super) async fn request_popup_reload(state: &Arc<ServerState>, force: bool) -> ReloadOutcome {
    prune_inbox(state);
    refresh_inbox_config_if_disk_changed(state);
    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
    let start = {
        let mut host = state.popup_inbox.lock().unwrap();
        if state
            .recovery
            .as_ref()
            .is_some_and(|r| r.suspending.load(Ordering::SeqCst))
        {
            return ReloadOutcome {
                status: "busy".into(),
                message: Some("daemon update is in progress".into()),
                pending_count: 0,
            };
        }
        host.request_reload(force, Some(reply_tx))
    };
    match start {
        ReloadStart::Immediate(outcome) => outcome,
        ReloadStart::Coalesced => reply_rx.await.unwrap_or(ReloadOutcome {
            status: "disconnected".into(),
            message: Some("popup reload did not complete".into()),
            pending_count: 0,
        }),
        ReloadStart::RetireEmpty { old_tx } => {
            let _ = old_tx.send(ServerMsg::PopupHostShutdown);
            prewarm_inbox(state);
            broadcast_tray_state(state);
            ReloadOutcome {
                status: "reloaded".into(),
                message: None,
                pending_count: 0,
            }
        }
        ReloadStart::ForceRestart {
            old_tx,
            next,
            pending_count,
        } => {
            log(&format!(
                "forcing popup host reload without draft handoff pending={pending_count}"
            ));
            let _ = old_tx.send(ServerMsg::PopupHostShutdown);
            spawn_inbox_host_with_handoff(next, None, state);
            broadcast_tray_state(state);
            ReloadOutcome {
                status: "reloaded".into(),
                message: None,
                pending_count,
            }
        }
        ReloadStart::WaitHandoff {
            generation,
            handoff_id,
            tx,
        } => {
            let msg = ServerMsg::Recovery {
                version: crate::daemon::recovery::VERSION,
                event: serde_json::to_value(crate::daemon::recovery::Event::HostReload {
                    handoff_id: handoff_id.clone(),
                })
                .unwrap(),
            };
            if tx.send(msg).is_err() {
                let aborted = state
                    .popup_inbox
                    .lock()
                    .unwrap()
                    .abort_reload(generation, &handoff_id);
                if let Some((waiters, pending_count)) = aborted {
                    let outcome = ReloadOutcome {
                        status: "disconnected".into(),
                        message: Some("popup host connection closed before reload started".into()),
                        pending_count,
                    };
                    for waiter in waiters {
                        let _ = waiter.send(outcome.clone());
                    }
                }
            } else {
                let state_timeout = state.clone();
                let timeout_id = handoff_id.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    let (aborted, sender) = {
                        let mut host = state_timeout.popup_inbox.lock().unwrap();
                        let aborted = host.abort_reload(generation, &timeout_id);
                        let sender = aborted.as_ref().and_then(|_| host.sender());
                        (aborted, sender)
                    };
                    if let Some((waiters, pending_count)) = aborted {
                        log(&format!(
                            "popup host reload timed out waiting for draft snapshot generation={generation}"
                        ));
                        let outcome = ReloadOutcome {
                            status: "timeout".into(),
                            message: Some("popup host did not finish saving drafts in time".into()),
                            pending_count,
                        };
                        if let Some(sender) = sender {
                            let _ = sender.send(ServerMsg::Recovery {
                                version: crate::daemon::recovery::VERSION,
                                event: serde_json::to_value(
                                    crate::daemon::recovery::Event::HostReloadResult {
                                        status: outcome.status.clone(),
                                        message: outcome.message.clone(),
                                        pending_count: outcome.pending_count,
                                    },
                                )
                                .unwrap(),
                            });
                        }
                        for waiter in waiters {
                            let _ = waiter.send(outcome.clone());
                        }
                    }
                });
            }
            reply_rx.await.unwrap_or(ReloadOutcome {
                status: "disconnected".into(),
                message: Some("popup reload did not complete".into()),
                pending_count: 0,
            })
        }
    }
}

pub(super) async fn handle_popup_host_version<R, W>(
    token: String,
    pid: Option<u32>,
    known: (Vec<String>, Vec<ipc::PopupRef>),
    protocol: u32,
    reader: R,
    writer: W,
    state: &Arc<ServerState>,
) where
    R: tokio::io::AsyncBufRead + Unpin + Send,
    W: tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    handle_popup_host_v7(
        token, pid, known, protocol, false, None, reader, writer, state,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn handle_popup_host_v7<R, W>(
    token: String,
    pid: Option<u32>,
    known: (Vec<String>, Vec<ipc::PopupRef>),
    protocol: u32,
    reload_handoff: bool,
    effective_persistent: Option<bool>,
    reader: R,
    writer: W,
    state: &Arc<ServerState>,
) where
    R: tokio::io::AsyncBufRead + Unpin + Send,
    W: tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (ids, refs) = known;
    let known_ids: HashSet<String> = ids
        .into_iter()
        .chain(refs.iter().map(|r| r.ui_key.clone()))
        .collect();
    while state
        .recovery
        .as_ref()
        .is_some_and(|runtime| runtime.is_restoring())
    {
        if state.closing.load(Ordering::SeqCst) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // An idle/prewarmed GUI must not keep the daemon alive. The callers waiting for their
    // independent requests provide liveness, including while the host is recovering.
    state.active.fetch_sub(1, Ordering::SeqCst);
    let (tx, mut messages) = tokio::sync::mpsc::unbounded_channel::<ServerMsg>();
    let initial_workspace = effective_persistent
        .unwrap_or_else(|| state.config.lock().unwrap().general.new_window_design);
    let (accepted, is_adopted) = {
        let mut host = state.popup_inbox.lock().unwrap();
        let accepted = host.connect_protocol(&token, tx.clone(), protocol);
        let is_adopted = accepted.is_some() && host.adopted();
        if accepted.is_some() {
            host.set_effective_persistent(initial_workspace);
            host.set_reload_handoff(reload_handoff);
            if is_adopted && protocol == 6 {
                host.restrict_legacy_forms(&known_ids);
            }
        }
        (accepted, is_adopted)
    };
    let Some((generation, recovered)) = accepted else {
        state.active.fetch_add(1, Ordering::SeqCst);
        log("rejected unreserved popup host connection");
        return;
    };
    log(&format!(
        "popup host connected generation={generation} pid={pid:?} known={} recovered={recovered}",
        known_ids.len()
    ));
    if let Some(pid) = pid {
        let saved = {
            let mut host = state.popup_inbox.lock().unwrap();
            host.enable_recovery(pid);
            host.saved()
        };
        if let Some(runtime) = &state.recovery {
            if let Err(error) = runtime.store.set_metadata("popup/host", &saved) {
                log(&format!("cannot save popup host lease: {error}"));
            }
        }
    }
    let failed = Arc::new(tokio::sync::Notify::new());
    let writer_failed = failed.clone();
    let announcement = state.popup_announcement.clone();
    let write_task = tokio::spawn(async move {
        let mut writer = writer;
        while let Some(message) = messages.recv().await {
            if let Err(error) = write_popup_message(&mut writer, &message, &announcement).await {
                log(&format!(
                    "popup host write failed generation={generation} reason={}",
                    ipc::error_summary(&error)
                ));
                break;
            }
        }
        writer_failed.notify_one();
    });
    ios_multiplex::RemoteBridge::reconcile(state, refs).await;
    for id in &known_ids {
        if state.popup_inbox.lock().unwrap().get(id).is_some() {
            continue;
        }
        let restored = state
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
            .find(|entry| entry.request_id() == id);
        if let Some(entry) = restored {
            if let InteractionEntry::Confirm(entry) = &entry {
                entry.start_delivery("popup");
            }
            state
                .popup_inbox
                .lock()
                .unwrap()
                .enqueue(id.clone(), entry.seq(), entry);
        }
    }
    prune_inbox(state);
    if protocol == ipc::PROTOCOL_VERSION {
        let entries = state.registry.mirrors();
        let mut host = state.popup_inbox.lock().unwrap();
        for e in entries
            .into_iter()
            .filter(|e| e.held.load(Ordering::SeqCst))
        {
            host.enqueue(
                e.request.ui_key.clone(),
                e.sequence,
                InteractionEntry::Remote(e),
            );
        }
    }
    let requests = state.popup_inbox.lock().unwrap().requests();
    for request in requests {
        if protocol != ipc::PROTOCOL_VERSION && matches!(request.value, InteractionEntry::Remote(_))
        {
            continue;
        }
        show_entry(&request.value, &tx, state);
    }
    for id in &known_ids {
        if state.popup_inbox.lock().unwrap().get(id).is_none() {
            if id.starts_with("remote/") {
                let _ = tx.send(ServerMsg::PopupSubmissionAck {
                    request_id: id.clone(),
                    winner: None,
                    error: Some("waiting for Origin reconciliation".into()),
                });
                continue;
            }
            let winner =
                super::live_update::saved_winner(state, id).unwrap_or_else(|| "system".into());
            let _ = tx.send(ServerMsg::PopupSubmissionAck {
                request_id: id.clone(),
                winner: Some(winner),
                error: None,
            });
        }
    }
    {
        let update = state.update.lock().unwrap();
        let _ = tx.send(ServerMsg::UpdateState {
            available: update.available,
            latest_version: update.latest_version.clone(),
            pending: update.pending,
        });
    }
    if is_adopted && reload_handoff {
        let _ = tx.send(ServerMsg::Recovery {
            version: crate::daemon::recovery::VERSION,
            event: serde_json::to_value(crate::daemon::recovery::Event::HostOutdated).unwrap(),
        });
    }
    broadcast_tray_state(state);
    if let Some(id) = state.popup_inbox.lock().unwrap().take_focus() {
        let _ = tx.send(ServerMsg::FocusPopup {
            request_id: id,
            settings_tab: None,
        });
    }
    let mut retired = false;
    let mut reloaded = false;
    let mut reader = ipc::MessageReader::new(reader);
    let mut terminals = tokio::time::interval(Duration::from_millis(100));
    terminals.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let reason = loop {
        let message = tokio::select! {
            message = reader.read::<ClientMsg>() => match message {
                Ok(Some(message)) => message,
                Ok(None) => break "eof".to_owned(),
                Err(error) => break ipc::error_summary(&error),
            },
            _ = failed.notified() => break "writer_stopped".to_owned(),
            _ = terminals.tick() => { prune_inbox(state); continue; },
        };
        match message {
            ClientMsg::DesktopV7(op)
                if protocol == ipc::PROTOCOL_VERSION && op.request().is_some() =>
            {
                if let Err(reason) = ios_multiplex::popup_op(state, &op).await {
                    let request = op.request().unwrap().clone();
                    let msg = if let Some(id) = op.submission_id() {
                        let retry = state
                            .registry
                            .remote_by_origin(&request.target_host, &request.origin_request_id)
                            .is_none()
                            || reason == "daemon is updating"
                            || reason == "gateway unavailable";
                        ipc::DesktopEvent::PopupSubmissionAck {
                            request,
                            client_msg_id: id.into(),
                            status: if retry {
                                "retry".into()
                            } else {
                                "invalid".into()
                            },
                            this_desktop_won: false,
                            winner: None,
                            error: Some(reason),
                        }
                    } else {
                        ipc::DesktopEvent::OperationError {
                            host_id: request.target_host,
                            op_id: request.ui_key,
                            error: reason,
                        }
                    };
                    let _ = tx.send(ServerMsg::DesktopV7(Box::new(msg)));
                }
            }
            ClientMsg::FocusRequest { request_id, .. } if request_id.is_empty() => {
                state.popup_inbox.lock().unwrap().workspace_open = true;
            }
            ClientMsg::PopupHostIdle {
                generation: requested,
            } if requested == generation => {
                prune_inbox(state);
                // Refresh from disk when Settings just toggled newWindowDesign so macOS retires
                // a mismatched-chrome host immediately instead of waiting on FSEvents.
                refresh_inbox_config_if_disk_changed(state);
                let (warm, chrome_changed) = {
                    let config = state.config.lock().unwrap();
                    (
                        super::popup_prewarm_requested(&config)
                            && !state.draining.load(Ordering::SeqCst),
                        cfg!(target_os = "macos")
                            && config.general.new_window_design != initial_workspace,
                    )
                };
                let (answered, keep_warm) = {
                    let mut host = state.popup_inbox.lock().unwrap();
                    let empty = host.requests().is_empty();
                    if empty {
                        host.workspace_open = false;
                    }
                    // Finish live requests in their original window. Once idle, replace a
                    // previous build or a window created for the other macOS title bar.
                    let keep_warm = warm && !host.adopted() && !chrome_changed;
                    if empty && !keep_warm {
                        retired = host.retire_idle(generation);
                    }
                    (empty && (keep_warm || retired), keep_warm)
                };
                if answered {
                    let _ = tx.send(ServerMsg::PopupHostIdleAck {
                        generation,
                        keep_warm,
                    });
                    if retired {
                        if warm {
                            log(&format!(
                                "popup host generation={generation} is idle; replacing it to apply the new build or window mode"
                            ));
                        }
                        break "idle_retirement".to_owned();
                    }
                }
            }
            ClientMsg::PopupReady { request_id, .. } => {
                if let Some(entry) = state.popup_inbox.lock().unwrap().get(&request_id) {
                    if let InteractionEntry::Ask(entry) = entry {
                        entry.gui_ready.store(true, Ordering::SeqCst);
                    }
                    if !known_ids.contains(&request_id) {
                        let _ = tx.send(ServerMsg::PresentPopup {
                            request_id,
                            presentation: PopupPresentation::Foreground,
                        });
                    }
                }
            }
            ClientMsg::ConfirmReady { request_id } => {
                if let Some(InteractionEntry::Confirm(entry)) =
                    state.popup_inbox.lock().unwrap().get(&request_id)
                {
                    if !entry.is_ready("popup") {
                        entry.mark_ready("popup", String::new());
                    }
                }
            }
            ClientMsg::Answer {
                request_id,
                action,
                answers,
                directive,
                annotations,
                attachment_annotations,
                wake,
            } => {
                let entry = state.popup_inbox.lock().unwrap().get(&request_id);
                if entry
                    .as_ref()
                    .and_then(context)
                    .is_some_and(|context| context.is_suspended())
                {
                    continue;
                }
                let (winner, error) = match entry {
                    Some(InteractionEntry::Ask(entry)) => {
                        let won = match submit_ask_answer(
                            state,
                            &entry,
                            ChannelResult {
                                action,
                                answers,
                                source_channel_id: "popup".into(),
                                annotations,
                                attachment_annotations,
                                interjections: Vec::new(),
                            },
                            directive,
                            wake,
                        )
                        .await
                        {
                            Ok(won) => won,
                            Err(error) => {
                                if let Err(error) = tx.send(ServerMsg::PopupSubmissionAck {
                                    request_id,
                                    winner: None,
                                    error: Some(error),
                                }) {
                                    log(&format!("cannot return note rejection: {error}"));
                                }
                                continue;
                            }
                        };
                        if !won
                            && entry.request().recovery.is_some()
                            && entry.coordinator.winner_channel_id().is_none()
                        {
                            continue;
                        }
                        (
                            Some(if won {
                                "popup".into()
                            } else {
                                entry
                                    .coordinator
                                    .winner_channel_id()
                                    .unwrap_or_else(|| "system".into())
                            }),
                            None,
                        )
                    }
                    Some(_) => (
                        None,
                        Some("question answer does not match this request".into()),
                    ),
                    None if request_id.starts_with("remote/") => {
                        (None, Some("waiting for Origin reconciliation".into()))
                    }
                    None => (Some("system".into()), None),
                };
                let _ = tx.send(ServerMsg::PopupSubmissionAck {
                    request_id,
                    winner,
                    error,
                });
                prune_inbox(state);
            }
            ClientMsg::ConfirmAnswer {
                request_id,
                choice_index,
                comment,
            } => {
                let entry = state.popup_inbox.lock().unwrap().get(&request_id);
                if entry
                    .as_ref()
                    .and_then(context)
                    .is_some_and(|context| context.is_suspended())
                {
                    continue;
                }
                let (winner, error) = match entry {
                    Some(InteractionEntry::Confirm(entry)) if entry.is_ready("popup") => {
                        let decision = if let Some(claim) = &entry.pairing {
                            match (
                                ios_gateway(state),
                                entry.request.resolve_submission(
                                    choice_index,
                                    comment.clone(),
                                    "popup",
                                ),
                            ) {
                                (Some(g), Ok(result)) => {
                                    let coordinator = entry.coordinator.clone();
                                    g.decide_approval_card(
                                        &claim.ticket_id,
                                        &claim.claim_id,
                                        result.action_id == "allow",
                                        move || {
                                            if coordinator.submit_wire(
                                                choice_index,
                                                comment,
                                                "popup",
                                            )? {
                                                Ok(())
                                            } else {
                                                Err("pairing approval closed".into())
                                            }
                                        },
                                    )
                                    .await
                                    .map(|()| true)
                                }
                                (None, _) => Err("gateway unavailable".into()),
                                (_, Err(e)) => Err(e),
                            }
                        } else {
                            entry
                                .coordinator
                                .submit_wire(choice_index, comment, "popup")
                        };
                        match decision {
                            Ok(false)
                                if entry.coordinator.recovery().is_some()
                                    && entry.coordinator.winner_channel_id().is_none() =>
                            {
                                continue
                            }
                            Ok(won) => (
                                Some(if won {
                                    "popup".into()
                                } else {
                                    entry
                                        .coordinator
                                        .winner_channel_id()
                                        .unwrap_or_else(|| "system".into())
                                }),
                                None,
                            ),
                            Err(error)
                                if entry.coordinator.recovery().is_some()
                                    && error.starts_with("unable to save") =>
                            {
                                continue
                            }
                            Err(error) => (None, Some(error)),
                        }
                    }
                    Some(InteractionEntry::Confirm(_)) => {
                        (None, Some("confirmation is not ready".into()))
                    }
                    Some(_) => (
                        None,
                        Some("confirmation answer does not match this request".into()),
                    ),
                    None if request_id.starts_with("remote/") => {
                        (None, Some("waiting for Origin reconciliation".into()))
                    }
                    None => (Some("system".into()), None),
                };
                let _ = tx.send(ServerMsg::PopupSubmissionAck {
                    request_id,
                    winner,
                    error,
                });
                prune_inbox(state);
            }
            ClientMsg::PopupRows {
                rows,
                settings_open,
                inbox_pinned,
                effective_persistent,
            } => {
                let mut host = state.popup_inbox.lock().unwrap();
                if host.generation() != Some(generation) {
                    continue;
                }
                if let Some(persistent) = effective_persistent {
                    host.set_effective_persistent(persistent);
                }
                host.settings_open = settings_open;
                if host.folded_rows != rows || host.inbox_pinned != inbox_pinned {
                    host.inbox_pinned = inbox_pinned;
                    host.folded_rows = rows;
                    drop(host);
                    broadcast_tray_state(state);
                }
            }
            ClientMsg::PopupFocused { request_id } => {
                let entry = state.popup_inbox.lock().unwrap().get(&request_id);
                if let Some(InteractionEntry::Ask(entry)) = entry {
                    refresh_note_mode(state, &entry, &tx);
                }
            }
            ClientMsg::Recover {
                version: crate::daemon::recovery::VERSION,
                operation,
            } => {
                use crate::daemon::recovery::ClientOperation;
                match serde_json::from_value::<ClientOperation>(operation) {
                    Ok(ClientOperation::PopupHostReload { force }) => {
                        let state = state.clone();
                        tokio::spawn(async move {
                            let outcome = request_popup_reload(&state, force).await;
                            if outcome.status != "reloaded" {
                                let sender = {
                                    let host = state.popup_inbox.lock().unwrap();
                                    (host.generation() == Some(generation))
                                        .then(|| host.sender())
                                        .flatten()
                                };
                                if let Some(sender) = sender {
                                    let _ = sender.send(ServerMsg::Recovery {
                                        version: crate::daemon::recovery::VERSION,
                                        event: serde_json::to_value(
                                            crate::daemon::recovery::Event::HostReloadResult {
                                                status: outcome.status,
                                                message: outcome.message,
                                                pending_count: outcome.pending_count,
                                            },
                                        )
                                        .unwrap(),
                                    });
                                }
                            }
                        });
                    }
                    Ok(ClientOperation::PopupHostReloadReady {
                        generation: requested,
                        handoff_id,
                        ok,
                    }) if requested == generation => {
                        prune_inbox(state);
                        let outcome = state.popup_inbox.lock().unwrap().complete_reload(
                            generation,
                            &handoff_id,
                            ok,
                        );
                        match outcome {
                            ReloadComplete::Restart {
                                old_tx,
                                next,
                                handoff_id,
                                waiters,
                                pending_count,
                            } => {
                                log(&format!(
                                    "popup host generation={generation} saved handoff; replacing with generation={} pending={pending_count}",
                                    next.generation
                                ));
                                if let Some(old_tx) = old_tx {
                                    let _ = old_tx.send(ServerMsg::PopupHostShutdown);
                                }
                                spawn_inbox_host_with_handoff(next, Some(&handoff_id), state);
                                let result = ReloadOutcome {
                                    status: "reloaded".into(),
                                    message: None,
                                    pending_count,
                                };
                                for waiter in waiters {
                                    let _ = waiter.send(result.clone());
                                }
                                reloaded = true;
                                break "reload_handoff".to_owned();
                            }
                            ReloadComplete::Idle { old_tx, waiters } => {
                                if let Some(old_tx) = old_tx {
                                    let _ = old_tx.send(ServerMsg::PopupHostShutdown);
                                }
                                prewarm_inbox(state);
                                let result = ReloadOutcome {
                                    status: "reloaded".into(),
                                    message: None,
                                    pending_count: 0,
                                };
                                for waiter in waiters {
                                    let _ = waiter.send(result.clone());
                                }
                                reloaded = true;
                                break "reload_handoff".to_owned();
                            }
                            ReloadComplete::Aborted {
                                waiters,
                                pending_count,
                            } => {
                                let result = ReloadOutcome {
                                    status: "failed".into(),
                                    message: Some("popup host failed to save drafts".into()),
                                    pending_count,
                                };
                                let _ = tx.send(ServerMsg::Recovery {
                                    version: crate::daemon::recovery::VERSION,
                                    event: serde_json::to_value(
                                        crate::daemon::recovery::Event::HostReloadResult {
                                            status: result.status.clone(),
                                            message: result.message.clone(),
                                            pending_count: result.pending_count,
                                        },
                                    )
                                    .unwrap(),
                                });
                                for waiter in waiters {
                                    let _ = waiter.send(result.clone());
                                }
                            }
                            ReloadComplete::Stale => {
                                let _ = tx.send(ServerMsg::Recovery {
                                    version: crate::daemon::recovery::VERSION,
                                    event: serde_json::to_value(
                                        crate::daemon::recovery::Event::HostReloadResult {
                                            status: "stale".into(),
                                            message: None,
                                            pending_count: 0,
                                        },
                                    )
                                    .unwrap(),
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }
            ClientMsg::PopupDismissed { .. } => {}
            _ => {}
        }
    };
    let requests = state.popup_inbox.lock().unwrap().requests();
    let ids: Vec<_> = requests
        .iter()
        .take(8)
        .map(|request| request.id.as_str())
        .collect();
    log(&format!(
        "popup host disconnected generation={generation} reason={reason} pending={} request_ids={ids:?}",
        requests.len()
    ));
    for request in requests {
        detach_entry(&request.value, &tx);
    }
    drop(tx);
    if reloaded {
        let _ = write_task.await;
    } else if retired {
        let _ = write_task.await;
        // A host retired while warm mode is on was a kept one (see the idle report above): the
        // next one comes from this image. Cold mode and draining start none.
        prune_inbox(state);
        let launch = {
            let mut host = state.popup_inbox.lock().unwrap();
            (!host.requests().is_empty()).then(|| host.launch(Instant::now()))
        };
        if let Some(Launch::Started(lease)) = launch {
            spawn_inbox_host(lease, state);
        } else {
            prewarm_inbox(state);
        }
        for mirror in state.registry.mirrors() {
            ios_multiplex::RemoteBridge::present(state, mirror);
        }
    } else if !state
        .recovery
        .as_ref()
        .is_some_and(|runtime| runtime.suspending.load(Ordering::SeqCst))
    {
        write_task.abort();
        recover_inbox(state, generation);
    }
    broadcast_tray_state(state);
    state.active.fetch_add(1, Ordering::SeqCst);
}

#[cfg(test)]
mod tests;

#[cfg(all(test, unix))]
mod spawn_tests {
    use super::spawn_inbox_process;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    #[tokio::test]
    async fn shared_host_preserves_arguments_and_reaps_exited_child() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("popup-host");
        std::fs::write(
            &exe,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$0.args\"\nprintf '%s' \"${ASKHUMAN_INTERNAL_LAUNCH_ENTRY-}\" > \"$0.entry\"\nexec /bin/sleep 0.1\n",
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();

        let pid = spawn_inbox_process(&exe, "token with spaces", None, Default::default()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if unsafe { libc::kill(pid as libc::pid_t, 0) } == -1 {
                assert_eq!(
                    std::io::Error::last_os_error().raw_os_error(),
                    Some(libc::ESRCH)
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "shared host {pid} was not reaped"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            std::fs::read_to_string(dir.path().join("popup-host.args")).unwrap(),
            "--popup-host\n--token\ntoken with spaces\n"
        );
        let entry = std::fs::read_to_string(dir.path().join("popup-host.entry")).unwrap();
        #[cfg(target_os = "linux")]
        assert_eq!(
            entry,
            crate::executable::launch_path().unwrap().to_str().unwrap()
        );
        #[cfg(not(target_os = "linux"))]
        assert!(entry.is_empty());
    }

    #[tokio::test]
    async fn shared_host_spawn_failure_is_returned() {
        let dir = tempfile::tempdir().unwrap();
        let error = spawn_inbox_process(
            &dir.path().join("missing-popup-host"),
            "token",
            None,
            Default::default(),
        )
        .expect_err("missing host executable must fail");
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }

    #[tokio::test]
    async fn a_shared_host_that_never_connects_is_ended_when_abandoned() {
        ended_when_abandoned("").await;
    }

    /// The daemon stops reading a host's stderr once it hits end of file, which says nothing
    /// about the process: a host that closed (or lost) its stderr and keeps running has to stay
    /// abandonable, otherwise the startup timer would discard the lease and leave it behind.
    #[tokio::test]
    async fn a_shared_host_that_closed_stderr_is_still_ended_when_abandoned() {
        ended_when_abandoned("exec 2>&-\n").await;
    }

    /// Start a host that never connects, let it run `prelude` first, check it keeps running while
    /// the daemon still waits for it, then abandon it and expect it to be ended and reaped.
    ///
    /// The host reports (through a marker file) that `prelude` is done, and the abandon signal is
    /// only sent after that, so a prelude that changes what the daemon sees of the host is always
    /// seen before the signal rather than racing it.
    async fn ended_when_abandoned(prelude: &str) {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("popup-host");
        let ready = dir.path().join("popup-host.ready");
        std::fs::write(
            &exe,
            format!("#!/bin/sh\n{prelude}: > \"$0.ready\"\nexec /bin/sleep 600\n"),
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();

        let abandon = std::sync::Arc::new(tokio::sync::Notify::new());
        let pid = spawn_inbox_process(&exe, "token", None, abandon.clone()).unwrap();
        let start_deadline = Instant::now() + Duration::from_secs(5);
        while !ready.exists() {
            assert!(
                Instant::now() < start_deadline,
                "host {pid} never got going"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // Let the daemon side take in whatever the host just did.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            unsafe { libc::kill(pid as libc::pid_t, 0) },
            0,
            "a host still being waited for keeps running"
        );

        abandon.notify_one();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if unsafe { libc::kill(pid as libc::pid_t, 0) } == -1 {
                assert_eq!(
                    std::io::Error::last_os_error().raw_os_error(),
                    Some(libc::ESRCH)
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "abandoned host {pid} was not ended and reaped"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}
