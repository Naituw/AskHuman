use super::*;
use base64::Engine;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWriteExt, ReadBuf};

#[tokio::test]
async fn an_idle_legacy_host_receives_no_recovery_envelopes() {
    let directory = tempfile::tempdir().unwrap();
    let state = test_state(directory.path());
    let lease = state.popup_inbox.lock().unwrap().start().unwrap();
    let (sender, mut messages) = tokio::sync::mpsc::unbounded_channel();
    state
        .popup_inbox
        .lock()
        .unwrap()
        .connect(&lease.token, sender)
        .unwrap();
    assert!(matches!(
        messages.try_recv().unwrap(),
        ServerMsg::PopupHostAccepted { .. }
    ));
    let message = ServerMsg::Recovery {
        version: crate::daemon::recovery::VERSION,
        event: serde_json::json!({"event": "updating", "handoffId": "test"}),
    };
    assert_eq!(
        super::super::live_update::announce_popup_update(&state, message.clone()),
        0
    );
    assert!(matches!(
        messages.try_recv().unwrap(),
        ServerMsg::PopupHostShutdown
    ));
    broadcast_popup_state(&state, message);
    assert!(messages.try_recv().is_err());
}

#[tokio::test]
async fn update_handoff_waits_for_the_popup_notice_to_reach_its_connection() {
    let announcement = Arc::new(super::super::live_update::PopupAnnouncement::default());
    let id = announcement.begin();
    let message = ServerMsg::Recovery {
        version: crate::daemon::recovery::VERSION,
        event: serde_json::json!({"event": "updating", "handoffId": id}),
    };
    let (mut writer, reader) = tokio::io::duplex(1);
    let pending = announcement.clone();
    let notice = message.clone();
    let writing = tokio::spawn(async move {
        write_popup_message(&mut writer, &notice, &pending)
            .await
            .unwrap();
    });
    tokio::task::yield_now().await;
    assert!(!announcement.delivered(&id, 1));
    let mut reader = tokio::io::BufReader::new(reader);
    let delivered = ipc::read_msg::<_, ServerMsg>(&mut reader)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(delivered, ServerMsg::Recovery { event, .. }
        if matches!(serde_json::from_value::<crate::daemon::recovery::Event>(event.clone()), Ok(crate::daemon::recovery::Event::Updating))));
    writing.await.unwrap();
    assert!(announcement.delivered(&id, 1));
    let next = announcement.begin();
    announcement.written(&message);
    assert!(
        !announcement.delivered(&next, 1),
        "a delayed earlier notice cannot acknowledge a later handoff"
    );
}

#[tokio::test]
async fn popup_stderr_capture_drains_beyond_the_retained_limit() {
    let input = vec![b'x'; POPUP_HOST_STDERR_LIMIT * 32];
    let mut stream = std::io::Cursor::new(&input);
    let mut captured = Vec::new();
    capture_popup_stderr(&mut stream, &mut captured).await;
    assert_eq!(captured.len(), POPUP_HOST_STDERR_LIMIT);
    assert_eq!(stream.position(), input.len() as u64);
}

#[tokio::test]
async fn popup_stderr_capture_retries_interrupted_reads() {
    struct Interrupted {
        first: bool,
        rest: std::io::Cursor<Vec<u8>>,
    }
    impl tokio::io::AsyncRead for Interrupted {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buffer: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            if self.first {
                self.first = false;
                return Poll::Ready(Err(std::io::Error::from(std::io::ErrorKind::Interrupted)));
            }
            Pin::new(&mut self.rest).poll_read(cx, buffer)
        }
    }
    let stream = Interrupted {
        first: true,
        rest: std::io::Cursor::new(b"Gdk-Message: fatal protocol error\n".to_vec()),
    };
    let mut captured = Vec::new();
    capture_popup_stderr(stream, &mut captured).await;
    assert_eq!(captured, b"Gdk-Message: fatal protocol error\n");
}

#[cfg(unix)]
#[tokio::test]
async fn popup_reaper_logs_failure_and_reaps_before_descendant_stderr_closes() {
    let directory = tempfile::tempdir().unwrap();
    let descendant_file = directory.path().join("descendant.pid");
    let child = tokio::process::Command::new("/bin/sh")
        .arg("-c")
        .arg("sleep 2 & printf '%s' \"$!\" > \"$1\"; printf 'failure marker\\nend\\n' >&2; exit 7")
        .arg("popup-host-fixture")
        .arg(&descendant_file)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id().unwrap();
    let mut logs = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(1),
        reap_popup_host(child, pid, Default::default(), |message| logs.push(message)),
    )
    .await
    .expect("direct child cleanup must not wait for descendant-held stderr");
    let descendant: libc::pid_t = std::fs::read_to_string(descendant_file)
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(unsafe { libc::kill(descendant, 0) }, 0);
    let mut status = 0;
    assert_eq!(
        unsafe { libc::waitpid(pid as libc::pid_t, &mut status, libc::WNOHANG) },
        -1
    );
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
    assert_eq!(logs.len(), 1);
    assert!(logs[0].contains(&format!("pid={pid} exited with")));
    assert!(logs[0].contains("failure marker\\n"));
    assert!(logs[0].contains("exit status: 7"));
    assert!(!logs[0].contains('\n'));
    // The fixture descendant exits by itself; leave no long-lived test process behind.
    tokio::time::sleep(Duration::from_secs(2)).await;
}

#[cfg(unix)]
#[tokio::test]
async fn popup_reaper_drains_large_stderr_and_keeps_successful_exit_silent() {
    let child = tokio::process::Command::new("/bin/sh")
        .arg("-c")
        .arg("head -c 262144 /dev/zero >&2")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id().unwrap();
    let mut logs = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(3),
        reap_popup_host(child, pid, Default::default(), |message| logs.push(message)),
    )
    .await
    .expect("over-limit stderr must still be drained");
    assert!(
        logs.is_empty(),
        "successful hosts must not emit captured noise"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn popup_reaper_ends_a_host_the_daemon_gave_up_and_reports_it_once() {
    let child = tokio::process::Command::new("/bin/sh")
        .arg("-c")
        .arg("printf 'could not connect\\n' >&2; exec /bin/sleep 600")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id().unwrap();
    let abandon = Arc::new(tokio::sync::Notify::new());
    let logs = std::sync::Mutex::new(Vec::new());
    let reaper = reap_popup_host(child, pid, abandon.clone(), |message| {
        logs.lock().unwrap().push(message)
    });
    tokio::pin!(reaper);

    // Nobody gave up on it: a host that is merely slow keeps running.
    assert!(
        tokio::time::timeout(Duration::from_millis(300), &mut reaper)
            .await
            .is_err()
    );
    assert_eq!(unsafe { libc::kill(pid as libc::pid_t, 0) }, 0);

    abandon.notify_one();
    tokio::time::timeout(Duration::from_secs(3), &mut reaper)
        .await
        .expect("a host the daemon gave up must be ended, not left running");
    let mut status = 0;
    assert_eq!(
        unsafe { libc::waitpid(pid as libc::pid_t, &mut status, libc::WNOHANG) },
        -1,
        "the process was already reaped"
    );
    let logs = logs.lock().unwrap();
    assert_eq!(
        logs.len(),
        1,
        "being ended is reported once, not as a crash"
    );
    assert!(logs[0].contains(&format!("pid={pid} was given up before it connected")));
    assert!(logs[0].contains("could not connect"));
    assert!(!logs[0].contains("exited with"));
}

#[cfg(windows)]
#[tokio::test]
async fn popup_reaper_logs_windows_failure_with_pid_and_escaped_stderr() {
    let child = tokio::process::Command::new("cmd")
        .args([
            "/C",
            "echo failure marker 1>&2 & echo second line 1>&2 & exit /b 7",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id().unwrap();
    let mut logs = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(5),
        reap_popup_host(child, pid, Default::default(), |message| logs.push(message)),
    )
    .await
    .expect("a failed host must be reaped");
    assert_eq!(logs.len(), 1);
    assert!(logs[0].contains(&format!("popup host pid={pid} exited with")));
    assert!(logs[0].contains("exit code: 7"));
    assert!(logs[0].contains("failure marker"));
    assert!(logs[0].contains("second line"));
    assert!(
        !logs[0].contains('\n'),
        "control characters in stderr must stay escaped"
    );
}

#[cfg(windows)]
#[tokio::test]
async fn popup_reaper_drains_windows_stderr_and_keeps_successful_exit_silent() {
    let child = tokio::process::Command::new("cmd")
        .args(["/C", "for /L %i in (1,1,32768) do @echo xxxxxxxxxx 1>&2"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id().unwrap();
    let mut logs = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(10),
        reap_popup_host(child, pid, Default::default(), |message| logs.push(message)),
    )
    .await
    .expect("over-limit stderr must still be drained");
    assert!(
        logs.is_empty(),
        "successful hosts must not emit captured noise"
    );
}

// Run fixtures in a separate test process so native stderr handles and exit codes are real.
const STDERR_FIXTURE_TEST: &str = "daemon::server_impl::inbox::tests::popup_stderr_process_fixture";

fn stderr_fixture_command(mode: &str, ready: &std::path::Path) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", STDERR_FIXTURE_TEST, "--ignored", "--nocapture"])
        .env("ASKHUMAN_STDERR_FIXTURE", mode)
        .env("ASKHUMAN_STDERR_READY", ready)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    command
}

#[test]
#[ignore = "subprocess fixture, invoked by stderr regression tests"]
fn popup_stderr_process_fixture() {
    use std::io::{Read, Write};
    let mode = std::env::var("ASKHUMAN_STDERR_FIXTURE").unwrap();
    let ready = std::env::var_os("ASKHUMAN_STDERR_READY").unwrap();
    match mode.as_str() {
        "hold" => {
            std::fs::write(&ready, "ready").unwrap();
            // The descendant is bounded even if its parent test fails.
            std::thread::sleep(Duration::from_secs(3));
            let result = std::io::stderr()
                .write_all(&vec![b'x'; 256 * 1024])
                .and_then(|()| std::io::stderr().flush());
            std::fs::write(
                std::path::Path::new(&ready).with_extension("written"),
                if result.is_ok() { "ok" } else { "error" },
            )
            .unwrap();
        }
        "descendant" => {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args(["--exact", STDERR_FIXTURE_TEST, "--ignored", "--nocapture"])
                .env("ASKHUMAN_STDERR_FIXTURE", "hold")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::inherit());
            let mut child = command.spawn().unwrap();
            // Wait until the descendant owns the inherited pipe before exiting the direct child.
            let deadline = Instant::now() + Duration::from_secs(5);
            while !std::path::Path::new(&ready).exists() {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("descendant did not become ready");
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            std::io::stderr().write_all(b"descendant marker\n").unwrap();
            std::process::exit(7);
        }
        "overflow" => {
            let mut stderr = std::io::stderr().lock();
            stderr.write_all(b"overflow marker\n").unwrap();
            stderr.write_all(&vec![b'x'; 256 * 1024]).unwrap();
            stderr.flush().unwrap();
            std::process::exit(7);
        }
        "closed" => {
            #[cfg(unix)]
            assert_eq!(unsafe { libc::close(libc::STDERR_FILENO) }, 0);
            #[cfg(windows)]
            unsafe {
                use windows_sys::Win32::Foundation::CloseHandle;
                use windows_sys::Win32::System::Console::{
                    GetStdHandle, SetStdHandle, STD_ERROR_HANDLE,
                };
                assert_ne!(CloseHandle(GetStdHandle(STD_ERROR_HANDLE)), 0);
                assert_ne!(SetStdHandle(STD_ERROR_HANDLE, std::ptr::null_mut()), 0);
            }
            std::fs::write(ready, "ready").unwrap();
            let mut byte = [0];
            std::io::stdin().read_exact(&mut byte).unwrap();
        }
        _ => panic!("unknown stderr fixture"),
    }
}

#[tokio::test]
async fn popup_reaper_bounds_failed_stderr_after_overflow() {
    let directory = tempfile::tempdir().unwrap();
    let child = stderr_fixture_command("overflow", &directory.path().join("ready"))
        .spawn()
        .unwrap();
    let pid = child.id().unwrap();
    let mut logs = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(10),
        reap_popup_host(child, pid, Default::default(), |message| logs.push(message)),
    )
    .await
    .expect("failed over-limit stderr must be drained");
    assert_eq!(logs.len(), 1);
    assert!(logs[0].contains("overflow marker\\n"));
    assert!(logs[0].contains(&format!("pid={pid} exited with")));
    assert!(!logs[0].contains('\n'));
    assert!(logs[0].len() < POPUP_HOST_STDERR_LIMIT + 256);
    assert!(logs[0].matches('x').count() > POPUP_HOST_STDERR_LIMIT / 2);
}

#[tokio::test]
async fn popup_reaper_does_not_wait_for_inherited_stderr_on_any_platform() {
    let directory = tempfile::tempdir().unwrap();
    let child = stderr_fixture_command("descendant", &directory.path().join("ready"))
        .spawn()
        .unwrap();
    let pid = child.id().unwrap();
    let mut logs = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(2),
        reap_popup_host(child, pid, Default::default(), |message| logs.push(message)),
    )
    .await
    .expect("the direct child must finish before its three-second descendant");
    assert_eq!(logs.len(), 1);
    assert!(logs[0].contains("descendant marker"));
    // Late output exceeds the pipe capacity and must still be drained after the reaper returns.
    let written = directory.path().join("ready").with_extension("written");
    tokio::time::timeout(Duration::from_secs(10), async {
        // `fs::write` creates the file before it fills it: wait for the content, not the name.
        while !std::fs::read_to_string(&written).is_ok_and(|text| !text.is_empty()) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the descendant must finish writing after the host exits");
    assert_eq!(std::fs::read_to_string(written).unwrap(), "ok");
}

#[tokio::test]
async fn popup_reaper_waits_for_exit_after_stderr_closes() {
    let directory = tempfile::tempdir().unwrap();
    let ready = directory.path().join("ready");
    let mut child = stderr_fixture_command("closed", &ready).spawn().unwrap();
    let pid = child.id().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !ready.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fixture must close stderr and signal readiness");
    let mut logs = Vec::new();
    {
        let reaper = reap_popup_host(child, pid, Default::default(), |message| logs.push(message));
        tokio::pin!(reaper);
        assert!(
            tokio::time::timeout(Duration::from_millis(150), &mut reaper)
                .await
                .is_err()
        );
        stdin.write_all(b"x").await.unwrap();
        drop(stdin);
        tokio::time::timeout(Duration::from_secs(5), &mut reaper)
            .await
            .expect("reaper must finish once the child exits");
    }
    assert!(logs.is_empty());
}

fn state() -> Arc<ServerState> {
    state_inheriting(Inherited::adopting([]))
}

fn state_inheriting(inherited: Arc<Inherited>) -> Arc<ServerState> {
    let mut config = AppConfig::default();
    config.general.popup_prewarm = false;
    let collab_notify = Arc::new(tokio::sync::Notify::new());
    Arc::new(ServerState {
        activity_timeline: crate::agents::collab::timeline::ActivityTimelineStore::new(
            collab_notify.clone(),
        ),
        collab_notify,
        collab_supervision: Default::default(),
        pending_spawns: Mutex::default(),
        collab_rate_limiter: Mutex::default(),
        collab_audit: crate::agents::collab::audit::PeerAuditStore::for_test(
            &std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()),
        ),
        failure_confirmations: failure_confirmation::Cards::default(),
        startup_fp: lifecycle::Fingerprint { size: 0, hash: 0 },
        instance_id: String::new(),
        exe_path: String::new(),
        restart_hold: Default::default(),
        started_at: 0,
        active: AtomicUsize::new(1),
        idle: Mutex::new(IdleTimer::new()),
        shutdown: Default::default(),
        drain_generation: Default::default(),
        idle_exit: AtomicBool::new(false),
        drain_watch_started: AtomicBool::new(false),
        force_stop: AtomicBool::new(false),
        draining: AtomicBool::new(true),
        exit_intent: Mutex::new(Default::default()),
        closing: AtomicBool::new(false),
        remote: Default::default(),
        registry: RequestRegistry::new(),
        recovery: None,
        popup_announcement: Default::default(),
        popup_focus: Mutex::new(PopupFocusArbiter::new()),
        popup_inbox: Mutex::new(Default::default()),
        inherited,
        dd_router: Default::default(),
        fs_router: Default::default(),
        tg_router: Default::default(),
        sl_router: Default::default(),
        config: Mutex::new(config),
        config_file_stamp: Mutex::new(read_config_file_stamp()),
        update: Mutex::new(Default::default()),
        agents: Arc::new(AgentRegistry::new()),
        agent_controls: crate::agents::control::ControlStore::load(),
        antigravity_trees: Default::default(),
        interject: crate::agents::interject::InterjectStore::new(),
        #[cfg(target_os = "macos")]
        feishu_claims: std::env::temp_dir()
            .join(uuid::Uuid::new_v4().to_string())
            .join("feishu-cli-messages"),
        feishu_queued: Mutex::default(),
        interject_receipt_trace: Mutex::new(Vec::new()),
        away: crate::daemon::away::AwayEngine::in_memory(),
        side_bindings: Default::default(),
        agent_subs: Default::default(),
        tray_subs: Default::default(),
        active_channel: Mutex::new(None),
        inbound_listeners: Default::default(),
        watch: Default::default(),
        select: Default::default(),
        pending_launches: Default::default(),
        launch_marks: Default::default(),
        gui_focus: Default::default(),
        last_waiting: Default::default(),
        replay: Mutex::new(crate::daemon::ask_dedup::ReplayCache::new()),
        ios: Default::default(),
        todo_questions: Default::default(),
        native_titles: Arc::new(crate::agents::native_title::Recording::default()),
    })
}

fn request(
    state: &ServerState,
) -> (
    Arc<RequestEntry>,
    tokio::sync::mpsc::UnboundedReceiver<crate::app::RenderOutcome>,
) {
    let task = serde_json::from_value(serde_json::json!({
        "message": { "text": "isolated IPC regression" },
        "questions": [{ "message": "answer", "predefinedOptions": ["option"] }],
        "isMarkdown": false, "source": "test", "lang": "en",
        "recordHistory": false, "outputFormat": "json"
    }))
    .unwrap();
    let (entry, rx) = state.registry.create(task, None);
    state.popup_inbox.lock().unwrap().enqueue(
        entry.request_id.clone(),
        entry.seq,
        InteractionEntry::Ask(entry.clone()),
    );
    (entry, rx)
}

/// What the daemon does when the CLI caller of a request disconnects (`cli disconnected;
/// cancelling` in `daemon.log`).
fn cancel_as_caller_disconnect(state: &ServerState, entry: &RequestEntry) {
    entry.coordinator.cancel_request("Caller".into(), "caller");
    state.registry.remove(&entry.request_id);
}

/// The host table holds the requests a host has to show. A request nobody is waiting for any more
/// leaves it whichever way it ended: left in, a host that connects later is shown a question that
/// cannot be answered, and the host counts as busy for as long as it lives (so a live update
/// keeps it, still running the previous image's windows, and a configuration change cannot
/// recycle it).
#[tokio::test]
async fn a_request_leaves_the_host_table_whichever_way_it_ended() {
    for caller_disconnected in [false, true] {
        let state = state();
        let (entry, _result) = request(&state);
        if caller_disconnected {
            cancel_as_caller_disconnect(&state, &entry);
        } else {
            entry.coordinator.submit(ChannelResult::cancel("popup"));
        }
        prune_inbox(&state);
        assert!(
            state.popup_inbox.lock().unwrap().requests().is_empty(),
            "caller_disconnected={caller_disconnected}"
        );
    }
}

#[tokio::test]
async fn a_host_that_connects_later_is_not_shown_a_request_its_caller_abandoned() {
    let state = state();
    let (entry, _result) = request(&state);
    cancel_as_caller_disconnect(&state, &entry);

    // What `handle_popup_host_supported` does for a host that has just authenticated.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    prune_inbox(&state);
    for request in state.popup_inbox.lock().unwrap().requests() {
        show_entry(&request.value, &tx, &state);
    }
    assert!(
        rx.try_recv().is_err(),
        "no question for a request nobody awaits"
    );
}

/// The host ends a card once, on the first `Cancel` it hears. The popup channel's own, which keeps
/// the draft (spec `popup-draft-on-cancel`), has to come first; the table's, sent when it drops
/// the request, is then a no-op for the host.
#[tokio::test]
async fn an_abandoned_request_is_cancelled_with_its_draft_kept_before_the_table_drops_it() {
    let state = state();
    let (entry, _result) = request(&state);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let lease = state.popup_inbox.lock().unwrap().start().unwrap();
    state
        .popup_inbox
        .lock()
        .unwrap()
        .connect(&lease.token, tx.clone())
        .unwrap();
    show_entry(&InteractionEntry::Ask(entry.clone()), &tx, &state);

    cancel_as_caller_disconnect(&state, &entry);
    prune_inbox(&state);

    let mut cancels = Vec::new();
    while let Ok(message) = rx.try_recv() {
        if let ServerMsg::Cancel {
            request_id,
            keep_draft,
            ..
        } = message
        {
            assert_eq!(request_id, entry.request_id);
            cancels.push(keep_draft);
        }
    }
    assert_eq!(cancels, [true, false]);
    assert!(state.popup_inbox.lock().unwrap().requests().is_empty());
}

#[tokio::test]
async fn only_local_probes_reveal_the_new_window_after_show() {
    use crate::i18n::Lang;
    use crate::onboarding::probe::{self, ProbeTarget};

    for (persistent, local_probe, live_mode) in [
        (true, true, None),
        (true, true, Some(false)),
        (false, true, None),
        (true, false, None),
    ] {
        let state = state();
        state.config.lock().unwrap().general.new_window_design = persistent;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let lease = state.popup_inbox.lock().unwrap().start().unwrap();
        state
            .popup_inbox
            .lock()
            .unwrap()
            .connect(&lease.token, tx)
            .unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            ServerMsg::PopupHostAccepted { .. }
        ));

        if let Some(mode) = live_mode {
            state
                .popup_inbox
                .lock()
                .unwrap()
                .set_effective_persistent(mode);
        }
        let mut task = probe::build_task(ProbeTarget::Popup, "setup", Lang::En);
        if !local_probe {
            task.native_request_id = None;
        }
        let (entry, _result) = state.registry.create(task, None);
        assert!(dispatch_popup(&entry, &state, "", false));
        assert!(
            matches!(rx.try_recv().unwrap(), ServerMsg::Show(show) if show.request_id == entry.request_id)
        );
        if persistent && local_probe {
            assert!(matches!(rx.try_recv().unwrap(), ServerMsg::FocusPopup {
                request_id, settings_tab: None
            } if request_id == entry.request_id));
        }
        assert!(rx.try_recv().is_err());
    }
}

#[tokio::test]
async fn settings_preview_queues_targeted_focus_for_a_starting_host() {
    let state = state();
    let _lease = state.popup_inbox.lock().unwrap().start().unwrap();
    let task = crate::onboarding::probe::settings_preview("settings", crate::i18n::Lang::En);
    let (entry, _result) = state.registry.create(task, None);
    assert!(dispatch_popup(&entry, &state, "", false));
    let mut host = state.popup_inbox.lock().unwrap();
    assert_eq!(
        host.take_focus().as_deref(),
        Some(entry.request_id.as_str())
    );
    assert!(host.take_focus().is_none());
}

#[tokio::test]
async fn legacy_independent_window_mode_dispatches_to_merged_popup_host() {
    let state = state();
    {
        let mut cfg = state.config.lock().unwrap();
        cfg.channels.popup.window_mode = crate::config::PopupWindowMode::Independent;
        cfg.general.popup_prewarm = true;
    }
    assert!(warm_enabled(&state));

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let lease = state.popup_inbox.lock().unwrap().start().unwrap();
    state
        .popup_inbox
        .lock()
        .unwrap()
        .connect(&lease.token, tx)
        .unwrap();
    assert!(matches!(
        rx.try_recv().unwrap(),
        ServerMsg::PopupHostAccepted { .. }
    ));

    let task = serde_json::from_value(serde_json::json!({
        "message": { "text": "legacy independent dispatch" },
        "questions": [{ "message": "answer", "predefinedOptions": ["ok"] }],
        "isMarkdown": false, "source": "test", "lang": "en",
        "recordHistory": false, "outputFormat": "json"
    }))
    .unwrap();
    let (entry, _result) = state.registry.create(task, None);

    assert!(dispatch_popup(&entry, &state, "", false));
    assert_eq!(state.popup_inbox.lock().unwrap().requests().len(), 1);
    let shown = rx
        .try_recv()
        .expect("merged popup host should receive Show");
    match shown {
        ServerMsg::Show(show) => assert_eq!(show.request_id, entry.request_id),
        other => panic!("expected ServerMsg::Show, got {other:?}"),
    }
}

#[tokio::test]
async fn each_popup_refreshes_renamed_sessions_even_with_a_cached_title() {
    let state = state();
    let home = tempfile::tempdir().unwrap();
    state.config.lock().unwrap().codex_desktop.codex_home =
        home.path().to_string_lossy().into_owned();
    let db = rusqlite::Connection::open(home.path().join("state_5.sqlite")).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE threads(id TEXT PRIMARY KEY,name TEXT,title TEXT); INSERT INTO threads VALUES ('session','Native name','Original prompt');").unwrap();
    state
        .agents
        .update_desktop("session", "Stale cached title", "/tmp", false);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut last_entry = None;
    for expected in ["Native name", "Renamed task", "Stale cached title"] {
        let task = serde_json::from_value(serde_json::json!({
            "message": {"text": "popup title regression"}, "questions": [],
            "isMarkdown": false, "source": "test", "lang": "en",
            "recordHistory": false, "outputFormat": "json",
            "agentKind": "codex", "agentSessionId": "session"
        }))
        .unwrap();
        let (entry, _result) = state.registry.create(task, None);
        let interaction = InteractionEntry::Ask(entry.clone());
        show_entry(&interaction, &tx, &state);
        let Some(ServerMsg::Show(show)) = rx.recv().await else {
            panic!("expected the question before asynchronous title resolution");
        };
        assert_eq!(show.request_id, entry.request_id);
        assert_eq!(
            show.agent_session_title.as_deref(),
            Some("Stale cached title")
        );
        let message = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap();
        let Some(ServerMsg::PopupSessionTitle { request_id, title }) = message else {
            panic!("expected the refreshed native title");
        };
        assert_eq!(request_id, entry.request_id);
        assert_eq!(title, expected);
        if expected == "Native name" {
            db.execute("UPDATE threads SET name='Renamed task'", [])
                .unwrap();
        } else if expected == "Renamed task" {
            db.execute_batch("DROP TABLE threads;").unwrap();
        }
        // Editing the native name does not publish another title into an already-open popup.
        assert!(tokio::time::timeout(Duration::from_millis(25), rx.recv())
            .await
            .is_err());
        last_entry = Some(interaction);
    }
    let interaction = last_entry.unwrap();
    if let InteractionEntry::Ask(entry) = &interaction {
        entry.coordinator.submit(ChannelResult::cancel("popup"));
    }
    show_entry(&interaction, &tx, &state);
    assert!(rx.try_recv().is_err());
}

struct Observed<R> {
    reader: R,
    consumed: Option<tokio::sync::oneshot::Sender<()>>,
}

#[tokio::test(start_paused = true)]
async fn a_host_that_stays_silent_is_given_up_after_the_startup_timeout() {
    use futures_util::FutureExt;
    let state = state();
    let (generation, abandon) = {
        let mut host = state.popup_inbox.lock().unwrap();
        let lease = host.start().unwrap();
        (
            lease.generation,
            host.abandon_signal(lease.generation).unwrap(),
        )
    };
    let timer = tokio::spawn(expire_unauthenticated(state.clone(), generation));

    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(
        state.popup_inbox.lock().unwrap().generation(),
        Some(generation)
    );
    assert!(
        abandon.notified().now_or_never().is_none(),
        "still within the timeout"
    );

    tokio::time::sleep(Duration::from_secs(2)).await;
    timer.await.unwrap();
    // Nobody waits for this host, so recovery has nothing to restart it for; the point is that
    // the lease is gone and the process that held it was told to end.
    assert!(state.popup_inbox.lock().unwrap().generation().is_none());
    assert!(
        abandon.notified().now_or_never().is_some(),
        "the host's process is ended"
    );
}

#[tokio::test(start_paused = true)]
async fn a_host_that_authenticated_in_time_is_left_alone_by_the_startup_timer() {
    use futures_util::FutureExt;
    let state = state();
    let (generation, abandon, token) = {
        let mut host = state.popup_inbox.lock().unwrap();
        let lease = host.start().unwrap();
        (
            lease.generation,
            host.abandon_signal(lease.generation).unwrap(),
            lease.token,
        )
    };
    let timer = tokio::spawn(expire_unauthenticated(state.clone(), generation));
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    state
        .popup_inbox
        .lock()
        .unwrap()
        .connect(&token, tx)
        .unwrap();

    tokio::time::sleep(Duration::from_secs(6)).await;
    timer.await.unwrap();
    let host = state.popup_inbox.lock().unwrap();
    assert_eq!(host.generation(), Some(generation));
    assert!(host.sender().is_some(), "still connected");
    assert!(abandon.notified().now_or_never().is_none(), "never ended");
}

#[tokio::test(start_paused = true)]
async fn the_startup_window_starts_over_while_the_daemon_is_restoring() {
    let restoring = std::sync::atomic::AtomicBool::new(true);
    let closing = std::sync::atomic::AtomicBool::new(false);
    let window = startup_window(
        || closing.load(Ordering::SeqCst),
        || restoring.load(Ordering::SeqCst),
    );
    tokio::pin!(window);

    // Restoring: a host cannot authenticate yet, so its silence says nothing.
    assert!(tokio::time::timeout(Duration::from_secs(12), &mut window)
        .await
        .is_err());
    restoring.store(false, Ordering::SeqCst);
    assert!(tokio::time::timeout(Duration::from_secs(6), &mut window)
        .await
        .expect("the window ends once the restore is over"));
}

#[tokio::test(start_paused = true)]
async fn the_startup_window_is_dropped_when_the_daemon_closes() {
    let closing = std::sync::atomic::AtomicBool::new(false);
    let window = startup_window(|| closing.load(Ordering::SeqCst), || false);
    tokio::pin!(window);
    closing.store(true, Ordering::SeqCst);
    assert!(!tokio::time::timeout(Duration::from_secs(6), &mut window)
        .await
        .expect("a closing daemon ends the wait"));
}

#[tokio::test]
async fn a_popup_is_refused_while_hosts_keep_failing_to_start() {
    let state = state();
    {
        let mut host = state.popup_inbox.lock().unwrap();
        let mut lease = host.start().unwrap();
        for _ in 0..2 {
            lease = match host.disconnected(lease.generation, Instant::now(), true) {
                Recovery::Restart(lease) => lease,
                _ => panic!("expected a restart within the budget"),
            };
        }
        // The third host in a row never came up either: recovery gives up.
        assert!(matches!(
            host.disconnected(lease.generation, Instant::now(), true),
            Recovery::Failed(_)
        ));
    }
    let task = serde_json::from_value(serde_json::json!({
        "message": { "text": "refused popup" }, "questions": [],
        "isMarkdown": false, "source": "test", "lang": "en",
        "recordHistory": false, "outputFormat": "json"
    }))
    .unwrap();
    let (entry, _result) = state.registry.create(task, None);

    assert!(popup_launch_blocked(&state));
    // The popup is reported as undeliverable. Queueing it here would leave the request waiting
    // for a host that is not going to be started, and starting one anyway is how a broken host
    // used to be respawned every few seconds without end.
    assert!(!dispatch_inbox_popup(InteractionEntry::Ask(entry), &state));
    let host = state.popup_inbox.lock().unwrap();
    assert!(host.requests().is_empty());
    assert!(host.generation().is_none(), "no host was started");
}

#[tokio::test]
async fn a_committed_stop_keeps_host_disconnect_out_of_recovery() {
    let state = state();
    let (_entry, mut result) = request(&state);
    let generation = {
        let mut host = state.popup_inbox.lock().unwrap();
        let mut lease = host.start().unwrap();
        // Exhaust the restart budget so a regression cannot launch a GUI child.
        for _ in 0..2 {
            lease = match host.disconnected(lease.generation, Instant::now(), true) {
                Recovery::Restart(lease) => lease,
                _ => panic!("expected recovery lease"),
            };
        }
        lease.generation
    };
    state.closing.store(true, Ordering::SeqCst);
    recover_inbox(&state, generation);
    let host = state.popup_inbox.lock().unwrap();
    assert_eq!(host.generation(), Some(generation));
    assert_eq!(host.requests().len(), 1);
    assert!(result.try_recv().is_err());
}
impl<R: AsyncRead + Unpin> AsyncRead for Observed<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let result = Pin::new(&mut self.reader).poll_read(cx, buf);
        if buf.filled().len() > before {
            if let Some(consumed) = self.consumed.take() {
                let _ = consumed.send(());
            }
        }
        result
    }
}

async fn next<R: tokio::io::AsyncBufRead + Unpin>(reader: &mut ipc::MessageReader<R>) -> ServerMsg {
    tokio::time::timeout(Duration::from_secs(2), reader.read())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
}
async fn ack<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut ipc::MessageReader<R>,
    id: &str,
) -> String {
    loop {
        if let ServerMsg::PopupSubmissionAck {
            request_id,
            winner,
            error,
        } = next(reader).await
        {
            assert_eq!(request_id, id);
            assert!(error.is_none());
            return winner.unwrap();
        }
    }
}

#[tokio::test]
async fn focused_note_refreshes_the_mode_and_returns_exact_rejection_codes() {
    let dir = tempfile::tempdir().unwrap();
    let state = test_state(dir.path());
    let task = serde_json::from_value(serde_json::json!({
        "message": { "text": "For later" },
        "questions": [{ "message": "", "predefinedOptions": ["Received"] }],
        "isMarkdown": false, "source": "test", "lang": "en",
        "async": true, "nativeRequestId": "note/original",
        "agentKind": "pi", "agentSessionId": "session"
    }))
    .unwrap();
    let (entry, _outcome) = state.registry.create(task, None);
    *entry.resolved_agent.lock().unwrap() = Some(request::ResolvedAgent {
        kind: Some("pi".into()),
        pid: Some(42),
        launch_id: Some("launch".into()),
    });
    let lease = {
        let mut host = state.popup_inbox.lock().unwrap();
        host.enqueue(
            entry.request_id.clone(),
            entry.seq,
            InteractionEntry::Ask(entry.clone()),
        );
        host.start().unwrap()
    };
    let (server, client) = tokio::io::duplex(8192);
    let (read, write) = tokio::io::split(server);
    let server_state = state.clone();
    let handler = tokio::spawn(async move {
        handle_popup_host(lease.token, BufReader::new(read), write, &server_state).await;
    });
    let (read, mut write) = tokio::io::split(client);
    let mut reader = ipc::MessageReader::new(BufReader::new(read));
    loop {
        if let ServerMsg::Show(show) = next(&mut reader).await {
            assert_eq!(
                show.interaction.ask().unwrap().reply_mode,
                Some(crate::models::ReplyMode::Off)
            );
            break;
        }
    }
    let answer = ClientMsg::Answer {
        request_id: entry.request_id.clone(),
        action: ChannelAction::Send,
        answers: vec![crate::models::QuestionAnswer {
            user_input: Some("reply".into()),
            ..Default::default()
        }],
        directive: None,
        annotations: Vec::new(),
        attachment_annotations: Vec::new(),
        wake: false,
    };
    for (mode, expected) in [
        (crate::models::ReplyMode::Off, "unavailable"),
        (crate::models::ReplyMode::Wake, "needsWake"),
    ] {
        if mode == crate::models::ReplyMode::Wake {
            state.agents.apply_event(
                AgentKind::Pi,
                LifecycleEvent::SessionStart,
                "session",
                None,
                None,
                0,
            );
            state
                .agent_controls
                .poll(
                    "session",
                    &crate::agents::control::ControlSignal {
                        generation: uuid::Uuid::new_v4().to_string(),
                        pid: 42,
                        idle: true,
                        operation_id: None,
                        status: None,
                        turn_id: None,
                        rename: None,
                    },
                )
                .unwrap();
            ipc::write_msg(
                &mut write,
                &ClientMsg::PopupFocused {
                    request_id: entry.request_id.clone(),
                },
            )
            .await
            .unwrap();
            loop {
                if let ServerMsg::AgentResolved {
                    request_id,
                    kind,
                    pid,
                    launch_id,
                    reply_mode,
                } = next(&mut reader).await
                {
                    assert_eq!(request_id.as_deref(), Some(entry.request_id.as_str()));
                    assert_eq!(kind.as_deref(), Some("pi"));
                    assert_eq!(pid, Some(42));
                    assert_eq!(launch_id.as_deref(), Some("launch"));
                    assert_eq!(reply_mode, Some(mode));
                    break;
                }
            }
        }
        ipc::write_msg(&mut write, &answer).await.unwrap();
        loop {
            if let ServerMsg::PopupSubmissionAck {
                request_id,
                winner,
                error,
            } = next(&mut reader).await
            {
                assert_eq!(request_id, entry.request_id);
                assert!(winner.is_none());
                assert_eq!(error.as_deref(), Some(expected));
                break;
            }
        }
        assert!(!entry.coordinator.is_finalizing());
    }
    handler.abort();
}

#[tokio::test]
async fn popup_rows_update_the_tray_without_changing_individual_requests() {
    let state = state();
    let (note, _n) = request(&state);
    let (other, _o) = request(&state);
    let (ask, _q) = request(&state);
    let lease = state.popup_inbox.lock().unwrap().start().unwrap();
    let (server, client) = tokio::io::duplex(16 * 1024);
    let (read, write) = tokio::io::split(server);
    let cloned = state.clone();
    let handler = tokio::spawn(async move {
        handle_popup_host_v7(
            lease.token,
            None,
            (vec![], vec![]),
            ipc::PROTOCOL_VERSION,
            false,
            Some(false),
            BufReader::new(read),
            write,
            &cloned,
        )
        .await
    });
    let (read, mut write) = tokio::io::split(client);
    let mut reader = ipc::MessageReader::new(BufReader::new(read));
    assert!(matches!(
        next(&mut reader).await,
        ServerMsg::PopupHostAccepted {
            accepts_popup_rows: true,
            ..
        }
    ));
    assert!(!live_effective_persistent(&state));
    // A settled mode update must take effect even when the folded rows stay empty.
    ipc::write_msg(
        &mut write,
        &ClientMsg::PopupRows {
            rows: vec![],
            settings_open: false,
            inbox_pinned: false,
            effective_persistent: Some(true),
        },
    )
    .await
    .unwrap();
    let (tx, mut updates) = tokio::sync::mpsc::unbounded_channel();
    state.tray_subs.lock().unwrap().push(tx);
    let all = vec![&note.request_id, &other.request_id, &ask.request_id];
    for (rows, expected) in [
        (
            vec![vec![note.request_id.clone(), ask.request_id.clone()]],
            vec![&ask.request_id, &other.request_id],
        ),
        (
            vec![vec![note.request_id.clone(), "departed".into()]],
            all.clone(),
        ),
        (
            vec![vec![note.request_id.clone(), other.request_id.clone()]],
            vec![&other.request_id, &ask.request_id],
        ),
        (vec![], all),
    ] {
        let pinned = !rows.is_empty();
        ipc::write_msg(
            &mut write,
            &ClientMsg::PopupRows {
                rows,
                settings_open: false,
                inbox_pinned: pinned,
                effective_persistent: None,
            },
        )
        .await
        .unwrap();
        let update = tokio::time::timeout(Duration::from_secs(2), updates.recv())
            .await
            .unwrap()
            .unwrap();
        let ServerMsg::TrayState {
            active_requests,
            inbox_pinned,
            pending_requests,
            ..
        } = update
        else {
            panic!()
        };
        assert!(live_effective_persistent(&state));
        assert_eq!(inbox_pinned, pinned);
        assert_eq!(active_requests, expected.len());
        assert_eq!(
            pending_requests
                .iter()
                .map(|item| &item.id)
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(state.registry.pending_infos().len(), 3);
    }
    handler.abort();
}

async fn fragmented_answer(external_terminal: bool) {
    let state = state();
    let (first, mut first_result) = request(&state);
    let (second, mut second_result) = request(&state);
    let (other, _other_result) = request(&state);
    let lease = {
        let mut host = state.popup_inbox.lock().unwrap();
        let mut lease = host.start().unwrap();
        // A failing regression must not launch a child process as part of recovery.
        for _ in 0..2 {
            lease = match host.disconnected(lease.generation, Instant::now(), true) {
                Recovery::Restart(lease) => lease,
                _ => panic!("expected reserved recovery lease"),
            };
        }
        lease
    };
    let generation = lease.generation;
    let (server, client) = tokio::io::duplex(8192);
    let (read, write) = tokio::io::split(server);
    let (consumed_tx, consumed_rx) = tokio::sync::oneshot::channel();
    let reader = BufReader::new(Observed {
        reader: read,
        consumed: Some(consumed_tx),
    });
    let run_state = state.clone();
    let handler =
        tokio::spawn(
            async move { handle_popup_host(lease.token, reader, write, &run_state).await },
        );
    let (read, mut write) = tokio::io::split(client);
    let mut reader = ipc::MessageReader::new(BufReader::new(read));
    assert!(
        matches!(next(&mut reader).await, ServerMsg::PopupHostAccepted { generation: g, .. } if g == generation)
    );
    while !matches!(next(&mut reader).await, ServerMsg::UpdateState { .. }) {}

    let mut image = include_bytes!("../../../../icons/32x32.png").to_vec();
    image.resize(328_082, 0);
    let answer = ClientMsg::Answer {
        request_id: first.request_id.clone(),
        action: ChannelAction::Send,
        answers: vec![crate::models::QuestionAnswer {
            selected_options: vec!["option".into()],
            user_input: Some("typed 中文 text".into()),
            images: vec![crate::models::ImageAttachment {
                data: base64::engine::general_purpose::STANDARD.encode(&image),
                media_type: "image/png".into(),
                filename: Some("screenshot.png".into()),
            }],
            ..Default::default()
        }],
        directive: None,
        annotations: Vec::new(),
        attachment_annotations: Vec::new(),
        wake: false,
    };
    let mut bytes = serde_json::to_vec(&answer).unwrap();
    bytes.push(b'\n');
    write.write_all(&bytes[..1024]).await.unwrap();
    consumed_rx.await.unwrap();
    if external_terminal {
        assert!(other
            .coordinator
            .try_submit(ChannelResult::cancel("feishu")));
    }
    tokio::time::advance(Duration::from_millis(350)).await;
    tokio::task::yield_now().await;
    if external_terminal {
        loop {
            let ServerMsg::Cancel {
                request_id, winner, ..
            } = next(&mut reader).await
            else {
                panic!("expected the external terminal to cancel its popup");
            };
            assert_eq!(request_id, other.request_id);
            if winner == "feishu" {
                break;
            }
        }
        assert!(state
            .popup_inbox
            .lock()
            .unwrap()
            .get(&other.request_id)
            .is_none());
    }
    write.write_all(&bytes[1024..]).await.unwrap();
    assert_eq!(ack(&mut reader, &first.request_id).await, "popup");
    let result = first_result.recv().await.unwrap();
    assert_eq!(result.exit_code, 0);
    let json: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
    assert_eq!(json["answers"][0]["user_input"], "typed 中文 text");
    assert_eq!(json["answers"][0]["selected_options"][0], "option");
    let path = json["answers"][0]["files"][0].as_str().unwrap();
    assert_eq!(std::fs::read(path).unwrap(), image);
    assert_eq!(
        state.popup_inbox.lock().unwrap().generation(),
        Some(generation)
    );

    // A duplicate cannot win again, and the next request still uses the same connection.
    ipc::write_msg(&mut write, &answer).await.unwrap();
    assert_eq!(ack(&mut reader, &first.request_id).await, "system");
    assert!(first_result.try_recv().is_err());
    ipc::write_msg(
        &mut write,
        &ClientMsg::Answer {
            request_id: second.request_id.clone(),
            action: ChannelAction::Send,
            answers: vec![crate::models::QuestionAnswer {
                user_input: Some("second".into()),
                ..Default::default()
            }],
            directive: None,
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            wake: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(ack(&mut reader, &second.request_id).await, "popup");
    assert!(second_result
        .recv()
        .await
        .unwrap()
        .stdout
        .contains("second"));
    if !external_terminal {
        other.coordinator.submit(ChannelResult::cancel("timeout"));
    }
    ipc::write_msg(&mut write, &ClientMsg::PopupHostIdle { generation })
        .await
        .unwrap();
    loop {
        if let ServerMsg::PopupHostIdleAck {
            generation: g,
            keep_warm,
        } = next(&mut reader).await
        {
            assert_eq!(g, generation);
            assert!(!keep_warm);
            break;
        }
    }
    handler.await.unwrap();
    assert!(state.popup_inbox.lock().unwrap().generation().is_none());
    let _ = std::fs::remove_dir_all(crate::paths::request_temp_dir(&first.request_id));
}

#[tokio::test(start_paused = true)]
async fn fragmented_image_answer_survives_unchanged_pruning_and_next_submission() {
    fragmented_answer(false).await;
}

#[tokio::test(start_paused = true)]
async fn external_terminal_pruning_preserves_another_partial_answer() {
    fragmented_answer(true).await;
}

#[tokio::test]
async fn eof_and_invalid_json_keep_the_idle_disconnect_contract() {
    for bytes in [&b""[..], &b"{invalid json}\n"[..]] {
        let state = state();
        let lease = state.popup_inbox.lock().unwrap().start().unwrap();
        let (mut writer, reader) = tokio::io::duplex(128);
        writer.write_all(bytes).await.unwrap();
        writer.shutdown().await.unwrap();
        handle_popup_host(
            lease.token,
            BufReader::new(reader),
            tokio::io::sink(),
            &state,
        )
        .await;
        assert!(state.popup_inbox.lock().unwrap().generation().is_none());
        assert_eq!(state.active.load(Ordering::SeqCst), 1);
    }
}

struct BrokenWriter;
impl tokio::io::AsyncWrite for BrokenWriter {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Poll::Ready(Err(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "isolated failure",
        )))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn writer_failure_ends_a_pending_read_without_hanging() {
    let state = state();
    let lease = state.popup_inbox.lock().unwrap().start().unwrap();
    let (_peer, reader) = tokio::io::duplex(128);
    tokio::time::timeout(
        Duration::from_secs(2),
        handle_popup_host(lease.token, BufReader::new(reader), BrokenWriter, &state),
    )
    .await
    .unwrap();
    assert!(state.popup_inbox.lock().unwrap().generation().is_none());
}

#[tokio::test]
async fn prewarmed_idle_host_retires_after_drain_without_reconnecting() {
    assert_idle_host_retires(false).await;
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn prewarmed_host_retires_when_idle_after_window_mode_changes() {
    assert_idle_host_retires(true).await;
}

async fn assert_idle_host_retires(change_window_mode: bool) {
    let state = state();
    state.draining.store(false, Ordering::SeqCst);
    state.config.lock().unwrap().general.popup_prewarm = true;
    let lease = state.popup_inbox.lock().unwrap().start().unwrap();
    let generation = lease.generation;
    let (server, client) = tokio::io::duplex(8192);
    let (read, write) = tokio::io::split(server);
    let run_state = state.clone();
    let handler = tokio::spawn(async move {
        handle_popup_host(lease.token, BufReader::new(read), write, &run_state).await;
    });
    let (read, mut write) = tokio::io::split(client);
    let mut reader = ipc::MessageReader::new(BufReader::new(read));
    assert!(matches!(
        next(&mut reader).await,
        ServerMsg::PopupHostAccepted { .. }
    ));
    assert!(matches!(
        next(&mut reader).await,
        ServerMsg::UpdateState { .. }
    ));
    for keep_warm in [true, false] {
        if !keep_warm {
            if change_window_mode {
                // Suppress the real replacement process in this test.
                state.closing.store(true, Ordering::SeqCst);
                let mut config = state.config.lock().unwrap();
                config.general.new_window_design = !config.general.new_window_design;
            } else {
                state.draining.store(true, Ordering::SeqCst);
            }
        }
        ipc::write_msg(&mut write, &ClientMsg::PopupHostIdle { generation })
            .await
            .unwrap();
        assert!(
            matches!(next(&mut reader).await, ServerMsg::PopupHostIdleAck { generation: g, keep_warm: w } if g == generation && w == keep_warm)
        );
    }
    handler.await.unwrap();
    let host = state.popup_inbox.lock().unwrap();
    if change_window_mode {
        assert_ne!(host.generation(), Some(generation));
    } else {
        assert!(host.generation().is_none());
    }
}

/// A host kept across a live update runs the previous image's windows. It outlives the update for
/// the requests it held; once it is idle it is not kept warm: it retires and one of this image
/// takes its place, so the update reaches the window too.
#[tokio::test]
async fn a_host_kept_across_a_live_update_is_not_kept_warm_once_it_is_idle() {
    let state = state();
    state.draining.store(false, Ordering::SeqCst);
    state.config.lock().unwrap().general.popup_prewarm = true;
    // Whatever replaces the host must not become a real process in a test.
    state.closing.store(true, Ordering::SeqCst);
    *state.popup_inbox.lock().unwrap() = Host::restore(SavedHost {
        fingerprint: None,
        lease: Lease {
            generation: 7,
            token: "saved".into(),
        },
        pid: std::process::id(),
        birth: None,
    });
    let (server, client) = tokio::io::duplex(8192);
    let (read, write) = tokio::io::split(server);
    let run_state = state.clone();
    let handler = tokio::spawn(async move {
        handle_popup_host("saved".into(), BufReader::new(read), write, &run_state).await;
    });
    let (read, mut write) = tokio::io::split(client);
    let mut reader = ipc::MessageReader::new(BufReader::new(read));
    assert!(matches!(
        next(&mut reader).await,
        ServerMsg::PopupHostAccepted { .. }
    ));
    assert!(matches!(
        next(&mut reader).await,
        ServerMsg::UpdateState { .. }
    ));

    ipc::write_msg(&mut write, &ClientMsg::PopupHostIdle { generation: 7 })
        .await
        .unwrap();
    assert!(matches!(
        next(&mut reader).await,
        ServerMsg::PopupHostIdleAck {
            generation: 7,
            keep_warm: false
        }
    ));
    handler.await.unwrap();
    let host = state.popup_inbox.lock().unwrap();
    assert_ne!(host.generation(), Some(7), "the old host's lease is gone");
    assert!(!host.adopted(), "a replacement is this daemon's own host");
}

#[test]
fn an_old_popup_connection_cannot_detach_the_reconnected_window() {
    let state = state();
    let (entry, _) = request(&state);
    let interaction = InteractionEntry::Ask(entry.clone());
    let (old, _) = tokio::sync::mpsc::unbounded_channel();
    let (current, _) = tokio::sync::mpsc::unbounded_channel();
    connect_entry(&interaction, &old);
    connect_entry(&interaction, &current);
    assert!(!detach_entry(&interaction, &old));
    assert!(entry.gui_connected.load(Ordering::SeqCst));
    assert!(entry
        .gui
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .same_channel(&current));
    assert!(detach_entry(&interaction, &current));
    assert!(!entry.gui_connected.load(Ordering::SeqCst));
}

#[tokio::test]
async fn a_restored_ready_form_does_not_take_focus_again() {
    let state = state();
    let (entry, _result) = request(&state);
    let lease = state.popup_inbox.lock().unwrap().start().unwrap();
    let (client, server) = tokio::io::duplex(16 * 1024);
    let (read, mut write) = tokio::io::split(client);
    let (server_read, server_write) = tokio::io::split(server);
    let task_state = state.clone();
    let known = vec![entry.request_id.clone()];
    let task = tokio::spawn(async move {
        handle_popup_host_supported(
            lease.token,
            Some(std::process::id()),
            known,
            tokio::io::BufReader::new(server_read),
            server_write,
            &task_state,
        )
        .await;
    });
    let mut reader = ipc::MessageReader::new(tokio::io::BufReader::new(read));
    loop {
        if matches!(next(&mut reader).await, ServerMsg::UpdateState { .. }) {
            break;
        }
    }
    ipc::write_msg(
        &mut write,
        &ClientMsg::PopupReady {
            request_id: entry.request_id.clone(),
            window_number: None,
        },
    )
    .await
    .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(200), reader.read::<ServerMsg>())
            .await
            .is_err()
    );
    assert!(entry.gui_ready.load(Ordering::SeqCst));
    task.abort();
}

#[tokio::test]
async fn independent_popup_reconnect_clears_the_previous_update_banner() {
    let state = state();
    let (entry, _result) = request(&state);
    let token = entry.token.clone();
    let (client, server) = tokio::io::duplex(16 * 1024);
    let (read, _write) = tokio::io::split(client);
    let (server_read, server_write) = tokio::io::split(server);
    let task_state = state.clone();
    let task = tokio::spawn(async move {
        handle_gui(
            token,
            Box::new(tokio::io::BufReader::new(server_read)),
            Box::new(server_write),
            &task_state,
        )
        .await;
    });
    let mut reader = ipc::MessageReader::new(tokio::io::BufReader::new(read));
    assert!(matches!(next(&mut reader).await, ServerMsg::Show(_)));
    assert!(matches!(
        next(&mut reader).await,
        ServerMsg::UpdateState {
            pending: false,
            available: false,
            ..
        }
    ));
    task.abort();
}

/// Hosts kept across a live update that are this daemon's own children: real processes, nobody
/// holding a waiter for them, as after an in-place update.
#[cfg(unix)]
mod adopted_hosts {
    use super::*;
    use crate::daemon::server_impl::inherited::testing::{
        exists, orphaned, wait_until_zombie, Stranger,
    };
    use crate::daemon::server_impl::inherited::{Gone, Inherited};
    use std::os::unix::process::ExitStatusExt;

    /// Publishes the saved host the way the end of a restore does, and returns its generation.
    fn adopt(state: &Arc<ServerState>, pid: u32, birth: Option<&str>) -> u64 {
        let saved = SavedHost {
            fingerprint: None,
            lease: Lease {
                generation: 7,
                token: "saved".into(),
            },
            pid,
            birth: birth.map(str::to_owned),
        };
        *state.popup_inbox.lock().unwrap() = adopt_host(state, saved);
        7
    }

    /// The start time the daemon records for a running process, as a host's record carries it.
    fn born(pid: u32) -> String {
        crate::daemon::recovery::process_birth(pid).expect("a running child has a start time")
    }

    fn lease_given_up(state: &ServerState) -> bool {
        state.popup_inbox.lock().unwrap().generation().is_none()
    }

    async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn reaped(inherited: &Inherited, pid: u32) -> Gone {
        let mut watch = inherited.watch(pid).expect("an inherited child");
        tokio::time::timeout(Duration::from_secs(10), watch.exited())
            .await
            .expect("the child is reaped")
    }

    #[tokio::test]
    async fn a_kept_host_that_exits_before_it_reconnects_is_recovered_at_once() {
        let (pid, held) = orphaned("read line; exit 0");
        let inherited = Inherited::adopting([pid]);
        inherited.start();
        let state = state_inheriting(inherited.clone());
        adopt(&state, pid, Some(&born(pid)));
        recover_adopted_host_when_gone(&state);

        // No startup timer runs here: only the host's own exit can end the wait.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!lease_given_up(&state), "still waiting while the host runs");

        drop(held);
        eventually("the lease of the exited host is recovered", || {
            lease_given_up(&state)
        })
        .await;
        reaped(&inherited, pid).await;
    }

    #[tokio::test]
    async fn a_kept_host_that_had_exited_before_the_watch_began_is_recovered_at_once() {
        let (pid, held) = orphaned("read line; exit 0");
        // Recorded while it ran, as the previous image did.
        let recorded = born(pid);
        drop(held);
        wait_until_zombie(pid);
        let inherited = Inherited::adopting([pid]);
        let state = state_inheriting(inherited);
        adopt(&state, pid, Some(&recorded));
        recover_adopted_host_when_gone(&state);
        eventually("the lease of the exited host is recovered", || {
            lease_given_up(&state)
        })
        .await;
    }

    #[tokio::test]
    async fn a_kept_host_that_reconnected_is_not_recovered_when_it_exits() {
        let (pid, held) = orphaned("read line; exit 0");
        let inherited = Inherited::adopting([pid]);
        inherited.start();
        let state = state_inheriting(inherited.clone());
        let generation = adopt(&state, pid, Some(&born(pid)));
        recover_adopted_host_when_gone(&state);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        state
            .popup_inbox
            .lock()
            .unwrap()
            .connect("saved", tx)
            .unwrap();

        drop(held);
        reaped(&inherited, pid).await;
        // The watcher has had its notice; a connected host's end is its connection's to report.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let host = state.popup_inbox.lock().unwrap();
        assert_eq!(host.generation(), Some(generation));
        assert!(host.sender().is_some());
    }

    #[tokio::test]
    async fn giving_up_a_kept_host_ends_its_process() {
        let (pid, _held) = orphaned("exec sleep 600");
        let inherited = Inherited::adopting([pid]);
        inherited.start();
        let state = state_inheriting(inherited.clone());
        adopt(&state, pid, Some(&born(pid)));

        // Any way of giving the lease up does it; the startup timer is one of them.
        assert!(state.popup_inbox.lock().unwrap().stop_idle().is_none());

        let Gone::Reaped(status) = reaped(&inherited, pid).await else {
            panic!("a child of ours is reaped");
        };
        assert_eq!(status.signal(), Some(libc::SIGKILL));
        assert!(!exists(pid));
    }

    #[tokio::test]
    async fn a_kept_host_with_no_start_time_on_record_is_not_ended() {
        let (pid, _held) = orphaned("exec sleep 600");
        let inherited = Inherited::adopting([pid]);
        inherited.start();
        let state = state_inheriting(inherited.clone());
        adopt(&state, pid, None);

        assert!(state.popup_inbox.lock().unwrap().stop_idle().is_none());

        // A pid alone does not say that this is the host that was saved.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(exists(pid), "left running");
        inherited.end(pid);
        reaped(&inherited, pid).await;
    }

    #[tokio::test]
    async fn a_kept_host_whose_start_time_is_not_the_one_on_record_is_not_ended() {
        // A pid that another child was given after the host: `process_alive` would not accept
        // this, but the adoption must not depend on it for the one thing it cannot undo.
        let (pid, _held) = orphaned("exec sleep 600");
        let inherited = Inherited::adopting([pid]);
        inherited.start();
        let state = state_inheriting(inherited.clone());
        adopt(&state, pid, Some("an earlier process"));

        assert!(state.popup_inbox.lock().unwrap().stop_idle().is_none());

        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(exists(pid), "left running");
        inherited.end(pid);
        reaped(&inherited, pid).await;
    }

    #[test]
    fn only_a_start_time_that_matches_the_one_on_record_identifies_a_host() {
        let saved = |birth: Option<&str>| SavedHost {
            fingerprint: None,
            lease: Lease {
                generation: 1,
                token: "t".into(),
            },
            pid: 1,
            birth: birth.map(str::to_owned),
        };
        assert!(is_the_saved_process(&saved(Some("a")), Some("a")));
        assert!(!is_the_saved_process(&saved(Some("a")), Some("b")));
        // `process_alive` lets these through; nothing here says it is the same process.
        assert!(!is_the_saved_process(&saved(Some("a")), None));
        assert!(!is_the_saved_process(&saved(None), Some("a")));
        assert!(!is_the_saved_process(&saved(None), None));
    }

    #[tokio::test]
    async fn a_kept_host_that_is_not_our_child_is_neither_watched_nor_ended() {
        let stranger = Stranger::start();
        let inherited = Inherited::adopting([stranger.0]);
        let state = state_inheriting(inherited);
        adopt(&state, stranger.0, Some(&born(stranger.0)));
        recover_adopted_host_when_gone(&state);

        // Its exit would not be noticed, so it is not waited for...
        unsafe { libc::kill(stranger.0 as libc::pid_t, libc::SIGSTOP) };
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!lease_given_up(&state));
        // ...and giving the lease up does not touch it.
        assert!(state.popup_inbox.lock().unwrap().stop_idle().is_none());
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(exists(stranger.0));
        unsafe { libc::kill(stranger.0 as libc::pid_t, libc::SIGCONT) };
    }

    #[tokio::test]
    async fn the_exit_watch_does_not_keep_the_daemon_state_alive() {
        let (pid, held) = orphaned("read line; exit 0");
        let inherited = Inherited::adopting([pid]);
        inherited.start();
        let state = state_inheriting(inherited.clone());
        adopt(&state, pid, Some(&born(pid)));
        recover_adopted_host_when_gone(&state);

        // A daemon that resumes after a failed update builds another state; the old one is not
        // kept for as long as the host lives.
        let weak = Arc::downgrade(&state);
        drop(state);
        assert!(weak.upgrade().is_none());

        drop(held);
        reaped(&inherited, pid).await;
    }
}

#[tokio::test]
async fn v7_accepts_before_replay_and_keeps_an_unknown_remote_submission_recoverable() {
    let state = state();
    let lease = state.popup_inbox.lock().unwrap().start().unwrap();
    let (client, server) = tokio::io::duplex(16 * 1024);
    let (r, mut w) = tokio::io::split(client);
    let mut reader = ipc::MessageReader::new(tokio::io::BufReader::new(r));
    let (r, w2) = tokio::io::split(server);
    let request = ipc::PopupRef {
        ui_key: "remote/retained".into(),
        target_host: "offline".into(),
        origin_request_id: "held".into(),
    };
    let known = (vec![], vec![request.clone()]);
    let task = tokio::spawn(async move {
        handle_popup_host_version(
            lease.token,
            None,
            known,
            7,
            tokio::io::BufReader::new(r),
            w2,
            &state,
        )
        .await;
    });
    assert!(matches!(
        next(&mut reader).await,
        ServerMsg::PopupHostAccepted {
            protocol_version: 7,
            ..
        }
    ));
    assert!(matches!(
        next(&mut reader).await,
        ServerMsg::PopupSubmissionAck {
            winner: None,
            error: Some(_),
            ..
        }
    ));
    assert!(matches!(
        next(&mut reader).await,
        ServerMsg::UpdateState { .. }
    ));
    let op=ipc::DesktopOp::PopupAnswer{request,submission:serde_json::from_value(serde_json::json!({"requestId":"held","clientMsgId":"queued","action":"cancel","answers":[]})).unwrap()};
    ipc::write_msg(&mut w, &ClientMsg::DesktopV7(Box::new(op)))
        .await
        .unwrap();
    assert!(
        matches!(next(&mut reader).await,ServerMsg::DesktopV7(e) if matches!(e.as_ref(),ipc::DesktopEvent::PopupSubmissionAck{winner:None,this_desktop_won:false,status,client_msg_id,..} if status=="retry" && client_msg_id=="queued"))
    );
    task.abort();
}

fn remote_form(state: &ServerState) -> Arc<crate::daemon::request::RemoteEntry> {
    let remote = ipc::PopupRef {
        ui_key: "remote/form".into(),
        target_host: "office".into(),
        origin_request_id: "original".into(),
    };
    let summary=serde_json::from_value(serde_json::json!({"id":"original","kind":"ask","project":{"name":"project","key":"/project"},"agent":{"kind":"claude","label":"Claude"},"createdAt":3,"preview":"question","contentHash":"hash","size":10})).unwrap();
    state
        .registry
        .insert_mirror(crate::daemon::request::Mirror {
            request: remote,
            sequence: 12,
            host_name: "Office".into(),
            host_icon: None,
            summary,
            view: None,
            from_snapshot: false,
            draft_binding: None,
        })
}

fn push_design_change(
    state: &Arc<ServerState>,
    initial: bool,
    settings_open: bool,
) -> tokio::sync::mpsc::UnboundedReceiver<ServerMsg> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    {
        let mut host = state.popup_inbox.lock().unwrap();
        let lease = host.start().unwrap();
        host.connect_protocol(&lease.token, tx, ipc::PROTOCOL_VERSION)
            .unwrap();
        host.set_effective_persistent(initial);
        host.settings_open = settings_open;
    }
    assert!(matches!(
        rx.try_recv().unwrap(),
        ServerMsg::PopupHostAccepted { .. }
    ));
    state.config.lock().unwrap().general.new_window_design = !initial;
    let config = state.config_snapshot();
    broadcast_popup_config(
        state,
        serde_json::to_value(config.general).ok(),
        &config.experimental,
    );
    assert!(
        matches!(rx.try_recv().unwrap(), ServerMsg::ConfigChanged { general }
        if general["newWindowDesign"] == !initial)
    );
    rx
}

#[tokio::test]
async fn idle_classic_host_applies_enable_before_the_next_probe_and_remote_arrival() {
    let state = state();
    let rx = push_design_change(&state, false, false);
    // No PopupRows acknowledgement has arrived yet.
    assert_persistent_delivery(&state, rx);
}

#[tokio::test]
async fn deferred_classic_switch_reveals_previews_and_waits_for_remote_visibility() {
    let state = state();
    let rx = push_design_change(&state, true, true);
    assert_persistent_delivery(&state, rx);
}

fn assert_persistent_delivery(
    state: &Arc<ServerState>,
    mut rx: tokio::sync::mpsc::UnboundedReceiver<ServerMsg>,
) {
    let task = crate::onboarding::probe::settings_preview("settings", crate::i18n::Lang::En);
    let (entry, _result) = state.registry.create(task, None);
    assert!(dispatch_popup(&entry, state, "", false));
    assert!(
        matches!(rx.try_recv().unwrap(), ServerMsg::Show(show) if show.request_id == entry.request_id)
    );
    assert!(matches!(rx.try_recv().unwrap(), ServerMsg::FocusPopup {
        request_id, settings_tab: None
    } if request_id == entry.request_id));

    let remote = remote_form(state);
    assert!(dispatch_inbox_popup(
        InteractionEntry::Remote(remote.clone()),
        state
    ));
    assert!(matches!(rx.try_recv().unwrap(), ServerMsg::Show(_)));
    assert!(remote.held.load(Ordering::SeqCst));
    assert!(!remote.shown.load(Ordering::SeqCst));
}

#[tokio::test]
async fn adopted_v6_host_finishes_local_forms_without_acquiring_remote_forms() {
    let state = state();
    let (ask, _) = request(&state);
    let saved = crate::daemon::popup_inbox::SavedHost {
        fingerprint: None,
        lease: Lease {
            generation: 7,
            token: "adopted".into(),
        },
        pid: std::process::id(),
        birth: None,
    };
    *state.popup_inbox.lock().unwrap() = Host::restore(saved);
    let entry = remote_form(&state);
    entry.held.store(true, Ordering::SeqCst);
    assert!(dispatch_inbox_popup(
        InteractionEntry::Remote(entry.clone()),
        &state
    ));
    assert!(state
        .popup_inbox
        .lock()
        .unwrap()
        .get(&entry.request.ui_key)
        .is_none());
    let (client, server) = tokio::io::duplex(16 * 1024);
    let (r, mut w) = tokio::io::split(client);
    let mut reader = ipc::MessageReader::new(tokio::io::BufReader::new(r));
    let (r, w2) = tokio::io::split(server);
    let known = vec![ask.request_id.clone()];
    let cloned = state.clone();
    let task = tokio::spawn(async move {
        handle_popup_host_supported(
            "adopted".into(),
            None,
            known,
            tokio::io::BufReader::new(r),
            w2,
            &cloned,
        )
        .await;
    });
    assert!(matches!(
        next(&mut reader).await,
        ServerMsg::PopupHostAccepted {
            protocol_version: 6,
            ..
        }
    ));
    assert!(matches!(next(&mut reader).await,ServerMsg::Show(s) if s.request_id==ask.request_id));
    assert!(matches!(
        next(&mut reader).await,
        ServerMsg::UpdateState { .. }
    ));
    cancel_as_caller_disconnect(&state, &ask);
    prune_inbox(&state);
    assert!(
        matches!(next(&mut reader).await, ServerMsg::Cancel { request_id, .. } if request_id == ask.request_id)
    );
    // This test observes the retirement boundary without launching a real replacement process.
    state.config.lock().unwrap().channels.popup.enabled = false;
    ipc::write_msg(&mut w, &ClientMsg::PopupHostIdle { generation: 7 })
        .await
        .unwrap();
    loop {
        match next(&mut reader).await {
            ServerMsg::PopupHostIdleAck {
                keep_warm: false, ..
            } => break,
            ServerMsg::Cancel { request_id, .. } if request_id == ask.request_id => continue,
            unexpected => panic!("unexpected frame on v6 host: {unexpected:?}"),
        }
    }
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
    assert!(entry.held.load(Ordering::SeqCst));
    assert!(state
        .registry
        .remote_by_origin("office", "original")
        .is_some());
}

#[tokio::test]
async fn adopted_reloadable_host_receives_outdated_and_hands_off_on_reload() {
    let state = state();
    let (ask, _) = request(&state);
    *state.popup_inbox.lock().unwrap() = Host::restore(SavedHost {
        fingerprint: None,
        lease: Lease {
            generation: 7,
            token: "adopted-v7".into(),
        },
        pid: std::process::id(),
        birth: None,
    });
    assert!(state.popup_inbox.lock().unwrap().enqueue(
        ask.request_id.clone(),
        ask.seq,
        InteractionEntry::Ask(ask.clone())
    ));

    let (client, server) = tokio::io::duplex(16 * 1024);
    let (r, mut w) = tokio::io::split(client);
    let mut reader = ipc::MessageReader::new(tokio::io::BufReader::new(r));
    let (r, w2) = tokio::io::split(server);
    let known_ids = vec![ask.request_id.clone()];
    let cloned = state.clone();
    let task = tokio::spawn(async move {
        handle_popup_host_v7(
            "adopted-v7".into(),
            Some(std::process::id()),
            (known_ids, vec![]),
            ipc::PROTOCOL_VERSION,
            true,
            Some(true),
            tokio::io::BufReader::new(r),
            w2,
            &cloned,
        )
        .await;
    });

    assert!(matches!(
        next(&mut reader).await,
        ServerMsg::PopupHostAccepted {
            protocol_version: ipc::PROTOCOL_VERSION,
            accepts_popup_rows: true,
            generation: 7,
            recovered: false,
        }
    ));
    assert!(
        matches!(next(&mut reader).await, ServerMsg::Show(s) if s.request_id == ask.request_id)
    );
    assert!(matches!(
        next(&mut reader).await,
        ServerMsg::UpdateState { .. }
    ));
    assert!(matches!(
        next(&mut reader).await,
        ServerMsg::Recovery { version: crate::daemon::recovery::VERSION, event }
        if matches!(serde_json::from_value::<crate::daemon::recovery::Event>(event.clone()), Ok(crate::daemon::recovery::Event::HostOutdated))
    ));
    assert!(state.popup_inbox.lock().unwrap().adopted());
    assert!(state.popup_inbox.lock().unwrap().reloadable());

    // Request a lossless reload; the daemon sends Event::HostReload to the connected host.
    let reload_state = state.clone();
    let reload_wait = tokio::spawn(async move { request_popup_reload(&reload_state, false).await });
    let handoff_id = match next(&mut reader).await {
        ServerMsg::Recovery {
            version: crate::daemon::recovery::VERSION,
            event,
        } => match serde_json::from_value::<crate::daemon::recovery::Event>(event) {
            Ok(crate::daemon::recovery::Event::HostReload { handoff_id }) => handoff_id,
            other => panic!("expected HostReload event, got {other:?}"),
        },
        other => panic!("expected Recovery frame, got {other:?}"),
    };

    // Prevent spawning a real GUI subprocess while verifying lease transition and shutdown.
    state.closing.store(true, Ordering::SeqCst);
    ipc::write_msg(
        &mut w,
        &ClientMsg::Recover {
            version: crate::daemon::recovery::VERSION,
            operation: serde_json::to_value(
                crate::daemon::recovery::ClientOperation::PopupHostReloadReady {
                    generation: 7,
                    handoff_id,
                    ok: true,
                },
            )
            .unwrap(),
        },
    )
    .await
    .unwrap();

    assert!(matches!(
        next(&mut reader).await,
        ServerMsg::PopupHostShutdown
    ));
    let outcome = tokio::time::timeout(Duration::from_secs(2), reload_wait)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(outcome.status, "reloaded");
    assert_eq!(outcome.pending_count, 1);
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
    let host = state.popup_inbox.lock().unwrap();
    assert!(!host.adopted());
    assert_eq!(host.generation(), Some(8));
    assert_eq!(host.requests().len(), 1);
}

/// `--inbox` right after enabling persistent mode must not wait for the 300ms config watcher.
#[tokio::test]
async fn open_inbox_applies_a_just_written_persistent_flag_before_focus() {
    const CHILD: &str = "ASKHUMAN_TEST_OPEN_INBOX_CONFIG_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().canonicalize().unwrap();
        #[cfg(target_os = "linux")]
        let _display = std::os::unix::net::UnixListener::bind(home.join("wayland-0")).unwrap();
        let state = home.join("state");
        std::fs::create_dir(&state).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "daemon::server_impl::inbox::tests::open_inbox_applies_a_just_written_persistent_flag_before_focus",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("HOME", &home)
            .env(
                crate::development::routing::TARGET_ENV,
                crate::development::testkit::isolated_target_json(&state),
            )
            .env("WAYLAND_DISPLAY", home.join("wayland-0"))
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "stdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let connect_idle = |state: &ServerState| {
        let mut host = state.popup_inbox.lock().unwrap();
        let lease = host.start().unwrap();
        let (sender, mut messages) = tokio::sync::mpsc::unbounded_channel();
        host.connect(&lease.token, sender).unwrap();
        assert!(matches!(
            messages.try_recv().unwrap(),
            ServerMsg::PopupHostAccepted { .. }
        ));
        messages
    };

    let directory = tempfile::tempdir().unwrap();
    let state = test_state(directory.path());
    state.config.lock().unwrap().general.new_window_design = false;
    let mut config = state.config_snapshot();
    std::fs::create_dir_all(crate::paths::config_dir()).unwrap();
    config.save_to(&crate::paths::config_file()).unwrap();
    state.draining.store(false, Ordering::SeqCst);
    let mut messages = connect_idle(&state);

    // A preview reads delivery from disk without consuming the channel watcher's update.
    state.config.lock().unwrap().channels.popup.enabled = false;
    let preview = refresh_inbox_config_from_disk(&state);
    assert!(development_popup_enabled(&preview, None, true));
    assert!(!state.config_snapshot().channels.popup.enabled);
    state.config.lock().unwrap().channels.popup.enabled = true;

    config.general.new_window_design = true;
    config.save_to(&crate::paths::config_file()).unwrap();
    assert!(open_inbox(&state, None).await);

    let first = messages.try_recv().unwrap();
    assert!(
        matches!(first, ServerMsg::ConfigChanged { ref general } if general["newWindowDesign"] == true),
        "expected ConfigChanged with newWindowDesign, got {first:?}"
    );
    let next = messages.try_recv().unwrap();
    #[cfg(not(target_os = "macos"))]
    assert!(matches!(
        next,
        ServerMsg::FocusPopup { request_id, settings_tab: None } if request_id.is_empty()
    ));
    #[cfg(target_os = "macos")]
    {
        // The replacement host must rebuild the title bar before taking the queued focus.
        assert!(matches!(next, ServerMsg::PopupHostShutdown));
        let mut host = state.popup_inbox.lock().unwrap();
        assert_eq!(host.take_focus().as_deref(), Some(""));
    }

    // An idle host connected after the refresh would see any duplicate broadcast or recycle.
    let state = test_state(directory.path());
    config.experimental.agent_notes = false;
    config.experimental.inbox_raise_on_ask = true;
    config.experimental.inbox_mini_style = crate::config::InboxMiniStyle::Line;
    config.experimental.inbox_system_notifications = false;
    config.save_to(&crate::paths::config_file()).unwrap();
    refresh_inbox_config_from_disk(&state);
    let refreshed = state.config_snapshot();
    assert!(refreshed.experimental.inbox_raise_on_ask);
    assert_eq!(
        refreshed.experimental.inbox_mini_style,
        crate::config::InboxMiniStyle::Line
    );
    assert!(!refreshed.experimental.inbox_system_notifications);
    assert!(state.config_snapshot().experimental.agent_notes);
    let mut messages = connect_idle(&state);
    on_config_changed(&state).await;
    assert!(!state.config_snapshot().experimental.agent_notes);
    assert!(messages.try_recv().is_err());
}

/// Turning off `newWindowDesign` inside embedded Settings keeps that panel open until dismissed;
/// another Settings trigger must reuse it instead of letting the GUI host open a second window.
#[tokio::test]
async fn open_inbox_reuses_open_embedded_settings_after_classic_switch() {
    const CHILD: &str = "ASKHUMAN_TEST_OPEN_INBOX_REUSE_SETTINGS_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().canonicalize().unwrap();
        #[cfg(target_os = "linux")]
        let _display = std::os::unix::net::UnixListener::bind(home.join("wayland-0")).unwrap();
        let state = home.join("state");
        std::fs::create_dir(&state).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "daemon::server_impl::inbox::tests::open_inbox_reuses_open_embedded_settings_after_classic_switch",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("HOME", &home)
            .env(
                crate::development::routing::TARGET_ENV,
                crate::development::testkit::isolated_target_json(&state),
            )
            .env("WAYLAND_DISPLAY", home.join("wayland-0"))
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "stdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let directory = tempfile::tempdir().unwrap();
    let state = test_state(directory.path());
    state.draining.store(false, Ordering::SeqCst);
    let mut config = state.config_snapshot();
    config.general.new_window_design = false;
    std::fs::create_dir_all(crate::paths::config_dir()).unwrap();
    config.save_to(&crate::paths::config_file()).unwrap();
    state.config.lock().unwrap().general.new_window_design = false;

    let mut messages = {
        let mut host = state.popup_inbox.lock().unwrap();
        let lease = host.start().unwrap();
        let (sender, mut messages) = tokio::sync::mpsc::unbounded_channel();
        host.connect(&lease.token, sender).unwrap();
        assert!(matches!(
            messages.try_recv().unwrap(),
            ServerMsg::PopupHostAccepted { .. }
        ));
        host.workspace_open = true;
        host.settings_open = true;
        messages
    };

    assert!(open_inbox(&state, Some("remote".into())).await);
    assert!(matches!(
        messages.try_recv().unwrap(),
        ServerMsg::FocusPopup { request_id, settings_tab: Some(tab) }
            if request_id.is_empty() && tab == "remote"
    ));

    // Once embedded Settings closes, Classic mode falls back to the standalone Settings window
    // and rejects stale tray open_inbox requests.
    state.popup_inbox.lock().unwrap().settings_open = false;
    assert!(!open_inbox(&state, Some("popup".into())).await);
    assert!(!open_inbox(&state, None).await);
    assert!(messages.try_recv().is_err());

    // Saving a toggle to disk updates the daemon on the next stamp check without waiting for FSEvents.
    config.general.new_window_design = true;
    config.save_to(&crate::paths::config_file()).unwrap();
    refresh_inbox_config_if_disk_changed(&state);
    assert!(state.config_snapshot().general.new_window_design);
    assert!(matches!(
        messages.try_recv().unwrap(),
        ServerMsg::ConfigChanged { ref general } if general["newWindowDesign"] == true
    ));
}
