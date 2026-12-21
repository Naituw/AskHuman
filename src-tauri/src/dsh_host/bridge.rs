//! The resident AskHuman child of a DeepSeek Harness host: `AskHuman __dsh-host`
//! (docs/specs/deepseek-harness-integration.md §6.8, D7).
//!
//! The plugin starts one per host process and talks to it over its standard streams, one JSON
//! frame per line:
//!
//! - plugin → bridge: `hello` (who the host is and what it can do; sent first, and again when
//!   that changes) and `done` (the result of a command);
//! - bridge → plugin: the daemon's frames as they are: `welcome`, `refused`, `run`.
//!
//! In between, the bridge keeps **one** connection to the daemon, which is the subscription the
//! daemon's commands arrive on. It adds only what the plugin cannot know (the link version, its
//! own build and pid), reconnects with a bounded backoff, and runs nothing itself.
//!
//! - It **never starts the daemon.** A host opens whenever the user does; if that could start the
//!   daemon, opening one would keep it running for good. Without a daemon it waits, and the daemon
//!   is there when something needs it.
//! - It ends when its standard input closes (the host is gone, however it went), and on SIGINT or
//!   SIGTERM.
//! - It exits with [`EXIT_RESTART`] when the daemon says this build is older than it: the plugin
//!   starts it again from the file on disk, which is the build that is installed now.

use super::link::{Abilities, CheckIn, Down, Outcome, Up, LINK_VERSION};
use crate::ipc::{self, ClientMsg, MessageReader, ServerMsg};
use serde::Deserialize;
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

/// The exit code that asks the plugin to start the bridge again from the file on disk.
pub const EXIT_RESTART: i32 = 75;

// MARK: - Reconnecting

/// How long to wait before the next try: 1, 2, 4, 8 seconds and then 10, until a connection is
/// accepted.
#[derive(Debug, Default)]
pub struct Backoff {
    failures: u32,
}

impl Backoff {
    pub fn next_delay(&mut self) -> Duration {
        let seconds = (1u64 << self.failures.min(4)).min(10);
        self.failures = self.failures.saturating_add(1);
        Duration::from_secs(seconds)
    }

    pub fn reset(&mut self) {
        self.failures = 0;
    }
}

// MARK: - What the plugin says

/// The plugin's first frame: who the host is, as only the host knows it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hello {
    /// A random id the plugin chose for this host process.
    pub id: String,
    /// The host process (the one that runs the plugin).
    #[serde(default)]
    pub pid: u32,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub dsh_version: Option<String>,
    #[serde(default)]
    pub home: Option<String>,
    #[serde(default)]
    pub launch_id: Option<String>,
    #[serde(default)]
    pub abilities: Abilities,
}

impl Hello {
    fn check_in(&self) -> CheckIn {
        CheckIn {
            id: self.id.clone(),
            link_version: LINK_VERSION,
            version: env!("CARGO_PKG_VERSION").to_string(),
            pid: self.pid,
            bridge_pid: std::process::id(),
            profile: self.profile.clone(),
            dsh_version: self.dsh_version.clone(),
            home: self.home.clone(),
            launch_id: self.launch_id.clone(),
            abilities: self.abilities.clone(),
        }
    }
}

/// A frame from the plugin.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum FromPlugin {
    Hello(Hello),
    Done {
        command_id: String,
        outcome: Outcome,
    },
    SteerConfirmed {
        session_id: String,
        operation_id: String,
    },
    #[serde(other)]
    Unknown,
}

// MARK: - One connection

/// How a connection to the daemon ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Ended {
    /// The daemon closed it, or it broke, after it was accepted.
    Closed,
    /// The connection ended before the daemon accepted this host.
    NotAccepted,
    /// The daemon does not want this bridge; `restart` when it is an older build.
    Refused { reason: String, restart: bool },
    /// The plugin has a new `hello`: the host says something else about itself now.
    Rehello(Hello),
    /// The plugin is gone.
    PluginGone,
}

/// Speaks to the daemon over one connection until it ends. `accepted` is called once when the
/// daemon welcomes the host. What the daemon sends is passed to the plugin through `to_plugin`.
pub async fn session<R, W>(
    reader: R,
    mut writer: W,
    hello: &Hello,
    plugin: &mut mpsc::UnboundedReceiver<FromPlugin>,
    to_plugin: &mpsc::UnboundedSender<Down>,
    mut accepted: impl FnMut(),
) -> Ended
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut reader = MessageReader::new(reader);
    if ipc::write_msg(
        &mut writer,
        &ClientMsg::DshHost {
            frame: Up::CheckIn(hello.check_in()),
        },
    )
    .await
    .is_err()
    {
        return Ended::NotAccepted;
    }
    let mut welcomed = false;
    loop {
        tokio::select! {
            frame = reader.read::<ServerMsg>() => match frame {
                Ok(Some(ServerMsg::DshHost { frame })) => match frame {
                    Down::Welcome => {
                        if !welcomed {
                            welcomed = true;
                            accepted();
                        }
                        if to_plugin.send(Down::Welcome).is_err() {
                            return Ended::PluginGone;
                        }
                    }
                    Down::Refused { reason, restart } => {
                        let _ = to_plugin.send(Down::Refused { reason: reason.clone(), restart });
                        return Ended::Refused { reason, restart };
                    }
                    run @ Down::Run { .. } => {
                        if to_plugin.send(run).is_err() {
                            return Ended::PluginGone;
                        }
                    }
                    Down::Unknown => {}
                },
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => {
                    return if welcomed { Ended::Closed } else { Ended::NotAccepted };
                }
            },
            message = plugin.recv() => {
                let frame = match message {
                    None => return Ended::PluginGone,
                    Some(FromPlugin::Done { command_id, outcome }) => Up::Done { command_id, outcome },
                    Some(FromPlugin::SteerConfirmed { session_id, operation_id }) => Up::SteerConfirmed { session_id, operation_id },
                    Some(FromPlugin::Hello(next)) if &next != hello => return Ended::Rehello(next),
                    Some(FromPlugin::Hello(_) | FromPlugin::Unknown) => continue,
                };
                if ipc::write_msg(&mut writer, &ClientMsg::DshHost { frame }).await.is_err() {
                    return Ended::Closed;
                }
            },
        }
    }
}

// MARK: - The process

/// Connects, serves and reconnects until the plugin is gone or the daemon says this build is too
/// old (the two reasons to return). `connect` makes a connection to the daemon *without starting
/// it*. Returns the exit code.
pub async fn serve<C, Fut, R, W>(
    mut plugin: mpsc::UnboundedReceiver<FromPlugin>,
    to_plugin: mpsc::UnboundedSender<Down>,
    mut connect: C,
) -> i32
where
    C: FnMut() -> Fut,
    Fut: std::future::Future<Output = std::io::Result<(R, W)>>,
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    // Nothing is said to the daemon before the host has said who it is.
    let mut hello = loop {
        match plugin.recv().await {
            Some(FromPlugin::Hello(hello)) => break hello,
            Some(_) => {}
            None => return 0,
        }
    };
    let mut backoff = Backoff::default();
    loop {
        if let Ok((reader, writer)) = connect().await {
            match session(reader, writer, &hello, &mut plugin, &to_plugin, || {
                backoff.reset()
            })
            .await
            {
                Ended::PluginGone => return 0,
                Ended::Refused {
                    reason,
                    restart: true,
                } => {
                    eprintln!("askhuman dsh-host: {reason}; exiting so the plugin starts it again");
                    return EXIT_RESTART;
                }
                Ended::Refused { reason, .. } => eprintln!("askhuman dsh-host: {reason}"),
                Ended::Rehello(next) => {
                    // The new description is sent at once; waiting out a backoff would leave the
                    // host unlisted for no reason.
                    hello = next;
                    continue;
                }
                Ended::Closed | Ended::NotAccepted => {}
            }
        }
        let wait = tokio::time::sleep(backoff.next_delay());
        tokio::pin!(wait);
        loop {
            tokio::select! {
                _ = &mut wait => break,
                message = plugin.recv() => match message {
                    None => return 0,
                    Some(FromPlugin::Hello(next)) => hello = next,
                    // A result for a command of a connection that is gone: the daemon has
                    // forgotten the command with it.
                    Some(_) => {}
                },
            }
        }
    }
}

/// The entry of `AskHuman __dsh-host`.
pub fn main(args: &[String]) -> i32 {
    if !args.is_empty() {
        eprintln!("usage: AskHuman __dsh-host");
        return 2;
    }
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("askhuman dsh-host: could not start: {error}");
            return 1;
        }
    };
    let code = runtime.block_on(async {
        let (frames_in, plugin) = mpsc::unbounded_channel();
        let (to_plugin, frames_out) = mpsc::unbounded_channel();
        // A blocked stdin read on Tokio's blocking pool would keep runtime shutdown waiting
        // for EOF. This dedicated child can leave a detached reader behind on process exit.
        std::thread::spawn(move || {
            read_frames(std::io::stdin().lock(), frames_in);
        });
        let mut writing = tokio::spawn(write_frames(tokio::io::stdout(), frames_out));
        let code = tokio::select! {
            code = serve(plugin, to_plugin, connect_daemon) => code,
            _ = &mut writing => 0,
            _ = shutdown() => 0,
        };
        if code == EXIT_RESTART {
            // serve dropped the last sender. Flush the refusal with a bound in case stdout is stalled.
            let _ = tokio::time::timeout(Duration::from_secs(1), writing).await;
        }
        code
    });
    // Bound teardown so a stalled stdout write on Tokio's blocking pool never hangs exit.
    runtime.shutdown_timeout(Duration::from_millis(50));
    code
}

/// The plugin's lines, as frames. Ends when the stream does, which closes the channel.
pub fn read_frames<R: std::io::BufRead>(mut input: R, frames: mpsc::UnboundedSender<FromPlugin>) {
    let mut line = String::new();
    loop {
        line.clear();
        match input.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        match serde_json::from_str::<FromPlugin>(text) {
            Ok(frame) => {
                if frames.send(frame).is_err() {
                    return;
                }
            }
            Err(error) => {
                eprintln!("askhuman dsh-host: ignored a frame that is not valid: {error}")
            }
        }
    }
}

/// Writes the daemon's frames to the plugin, one line each. Ends when the plugin stops reading.
pub async fn write_frames<W: AsyncWrite + Unpin>(
    mut output: W,
    mut frames: mpsc::UnboundedReceiver<Down>,
) {
    while let Some(frame) = frames.recv().await {
        let Ok(mut line) = serde_json::to_string(&frame) else {
            continue;
        };
        line.push('\n');
        if output.write_all(line.as_bytes()).await.is_err() || output.flush().await.is_err() {
            return;
        }
    }
}

/// A connection to the daemon, which is not started if it is not running.
async fn connect_daemon() -> std::io::Result<(
    tokio::io::BufReader<ipc::transport::OwnedReadHalf>,
    ipc::transport::OwnedWriteHalf,
)> {
    let (reader, writer) = crate::client::connect_stream().await?.into_split();
    Ok((tokio::io::BufReader::new(reader), writer))
}

/// Resolves when the process is asked to stop.
async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = terminate.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[cfg(test)]
mod process_tests {
    use super::*;
    use crate::development::{routing::TARGET_ENV, testkit};
    #[cfg(unix)]
    use crate::onboarding::testutil;
    use std::process::Stdio;
    use tokio::io::{AsyncReadExt, BufReader};
    use tokio::time::timeout;

    const BRIDGE_CHILD_ENV: &str = "ASKHUMAN_TEST_DSH_BRIDGE_CHILD";

    #[test]
    #[ignore = "entry point for the bridge subprocess tests"]
    fn bridge_child() {
        if std::env::var_os(BRIDGE_CHILD_ENV).is_none() {
            return;
        }
        #[cfg(unix)]
        testutil::throwaway_home();
        std::process::exit(crate::dsh_host::bridge_main(&[]));
    }

    enum Stop {
        #[cfg(unix)]
        Signal(libc::c_int),
        Restart,
        Eof,
    }

    async fn check_exit(_test_name: &str, stop: Stop) {
        // On Unix run the fake daemon in its own isolated process too, since bind removes
        // any existing socket at the target path.
        #[cfg(unix)]
        let home = {
            if !testutil::in_child() {
                return testutil::run_in_child(module_path!(), _test_name);
            }
            testutil::throwaway_home()
        };
        #[cfg(not(unix))]
        let root = tempfile::tempdir().unwrap();
        #[cfg(not(unix))]
        let home = root.path().to_path_buf();
        let state = home.join("state");
        let listener = {
            #[cfg(not(unix))]
            let _lock = testkit::process_env_lock();
            #[cfg(not(unix))]
            let _target = testkit::pin_isolated_target(&state);
            ipc::transport::bind().unwrap()
        };
        let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "dsh_host::bridge::process_tests::bridge_child",
                "--ignored",
                "--quiet",
                "--nocapture",
            ])
            .env("HOME", &home)
            .env(BRIDGE_CHILD_ENV, "1")
            .env(TARGET_ENV, testkit::isolated_target_json(&state))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();

        // Wait for the bridge to consume a line and connect before testing shutdown.
        let connected = timeout(Duration::from_secs(5), async {
            let stdin = child.stdin.as_mut().unwrap();
            ipc::write_msg(stdin, &serde_json::json!({"type": "hello", "id": "h"}))
                .await
                .unwrap();
            let mut peer = BufReader::new(listener.accept().await.unwrap().0);
            assert!(matches!(
                ipc::read_msg(&mut peer).await.unwrap(),
                Some(ClientMsg::DshHost {
                    frame: Up::CheckIn(_)
                })
            ));
            peer
        })
        .await;
        let Ok(mut peer) = connected else {
            child.kill().await.unwrap();
            panic!("the bridge did not check in");
        };

        let expected = match stop {
            #[cfg(unix)]
            Stop::Signal(signal) => {
                let pid = child.id().unwrap() as libc::pid_t;
                assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
                0
            }
            Stop::Restart => {
                let frame = Down::Refused {
                    reason: "older".into(),
                    restart: true,
                };
                ipc::write_msg(peer.get_mut(), &ServerMsg::DshHost { frame })
                    .await
                    .unwrap();
                EXIT_RESTART
            }
            Stop::Eof => {
                drop(child.stdin.take());
                0
            }
        };
        // Child::wait closes stdin unless we retain the pipe ourselves.
        let _keep_stdin_open = child.stdin.take();
        let Ok(status) = timeout(Duration::from_secs(2), child.wait()).await else {
            child.kill().await.unwrap();
            panic!("the bridge did not exit within two seconds");
        };
        assert_eq!(status.unwrap().code(), Some(expected));
        assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
        if expected == EXIT_RESTART {
            let mut stdout = String::new();
            child
                .stdout
                .take()
                .unwrap()
                .read_to_string(&mut stdout)
                .await
                .unwrap();
            // The test harness prints a banner before the bridge's first line.
            assert!(stdout.ends_with('\n'), "{stdout:?}");
            let line = stdout.lines().last().unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(line).unwrap(),
                serde_json::json!({"type": "refused", "reason": "older", "restart": true})
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn sigterm_exits_with_stdin_open() {
        check_exit("sigterm_exits_with_stdin_open", Stop::Signal(libc::SIGTERM)).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn sigint_exits_with_stdin_open() {
        check_exit("sigint_exits_with_stdin_open", Stop::Signal(libc::SIGINT)).await;
    }

    #[tokio::test]
    async fn restart_flushes_the_refusal_and_exits_with_stdin_open() {
        check_exit(
            "restart_flushes_the_refusal_and_exits_with_stdin_open",
            Stop::Restart,
        )
        .await;
    }

    #[tokio::test]
    async fn closing_stdin_exits_cleanly() {
        check_exit("closing_stdin_exits_cleanly", Stop::Eof).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsh_host::link::{Command, Outcome};
    use serde_json::json;
    use tokio::io::{BufReader, DuplexStream};

    fn hello() -> Hello {
        Hello {
            id: "host-1".into(),
            pid: 4242,
            profile: Some("web".into()),
            dsh_version: Some("0.2.2-rc.5".into()),
            home: Some("/home/u/.dsh".into()),
            launch_id: None,
            abilities: Abilities {
                send: true,
                steer: true,
                create: true,
                catalog: true,
                title: true,
                missing: Vec::new(),
            },
        }
    }

    /// The daemon's end of one connection.
    struct Daemon {
        reader: MessageReader<BufReader<DuplexStream>>,
        writer: DuplexStream,
    }

    impl Daemon {
        async fn frame(&mut self) -> Up {
            match tokio::time::timeout(Duration::from_secs(5), self.reader.read::<ClientMsg>())
                .await
                .expect("the bridge sent nothing")
                .unwrap()
                .expect("the bridge closed the connection")
            {
                ClientMsg::DshHost { frame } => frame,
                other => panic!("not a host frame: {other:?}"),
            }
        }

        async fn send(&mut self, frame: Down) {
            ipc::write_msg(&mut self.writer, &ServerMsg::DshHost { frame })
                .await
                .unwrap();
        }
    }

    type Pipe = (BufReader<DuplexStream>, DuplexStream);

    fn connection() -> (Pipe, Daemon) {
        let (bridge_out, daemon_in) = tokio::io::duplex(1 << 20);
        let (daemon_out, bridge_in) = tokio::io::duplex(1 << 20);
        (
            (BufReader::new(bridge_in), bridge_out),
            Daemon {
                reader: MessageReader::new(BufReader::new(daemon_in)),
                writer: daemon_out,
            },
        )
    }

    struct Rig {
        plugin: mpsc::UnboundedSender<FromPlugin>,
        frames: mpsc::UnboundedReceiver<Down>,
    }

    impl Rig {
        async fn down(&mut self) -> Down {
            tokio::time::timeout(Duration::from_secs(5), self.frames.recv())
                .await
                .expect("the plugin heard nothing")
                .expect("the bridge dropped the plugin's channel")
        }
    }

    #[test]
    fn the_wait_between_tries_grows_and_starts_over() {
        let mut backoff = Backoff::default();
        let waits: Vec<u64> = (0..7).map(|_| backoff.next_delay().as_secs()).collect();
        assert_eq!(waits, [1, 2, 4, 8, 10, 10, 10]);
        backoff.reset();
        assert_eq!(backoff.next_delay().as_secs(), 1);
    }

    #[test]
    fn the_plugin_speaks_in_lines_of_json() {
        let hello: FromPlugin = serde_json::from_value(json!({
            "type": "hello", "id": "h", "pid": 7, "profile": "web", "dshVersion": "1",
            "home": "/h", "launchId": "l-1",
            "abilities": {"send": true, "create": false, "catalog": true, "missing": ["create"]}
        }))
        .unwrap();
        let FromPlugin::Hello(hello) = hello else {
            panic!("not a hello")
        };
        assert_eq!(hello.launch_id.as_deref(), Some("l-1"));
        assert!(hello.abilities.send && !hello.abilities.create);
        assert_eq!(hello.abilities.missing, ["create"]);

        let leaner: FromPlugin =
            serde_json::from_value(json!({"type": "hello", "id": "h"})).unwrap();
        assert!(matches!(leaner, FromPlugin::Hello(h) if h.pid == 0 && h.profile.is_none()));

        let done: FromPlugin = serde_json::from_value(json!({
            "type": "done", "commandId": "c", "outcome": {"ok": true, "data": {"sessionId": "s"}}
        }))
        .unwrap();
        assert!(matches!(done, FromPlugin::Done { command_id, outcome }
            if command_id == "c" && outcome.ok && outcome.data["sessionId"] == "s"));

        let unknown: FromPlugin = serde_json::from_value(json!({"type": "later", "x": 1})).unwrap();
        assert_eq!(unknown, FromPlugin::Unknown);
    }

    #[test]
    fn the_bridge_adds_what_the_plugin_cannot_know() {
        let check_in = hello().check_in();
        assert_eq!(check_in.link_version, LINK_VERSION);
        assert_eq!(check_in.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(check_in.bridge_pid, std::process::id());
        assert_eq!(check_in.pid, 4242);
        assert_eq!(check_in.id, "host-1");
        assert_eq!(check_in.profile.as_deref(), Some("web"));
        assert!(check_in.abilities.create);
    }

    #[tokio::test]
    async fn the_plugins_lines_become_frames_and_noise_is_skipped() {
        let (frames, mut received) = mpsc::unbounded_channel();
        let input = "\n{\"type\":\"hello\",\"id\":\"h\"}\nnot json\n{\"type\":\"done\",\"commandId\":\"c\",\"outcome\":{\"ok\":false}}\n";
        read_frames(std::io::Cursor::new(input), frames);
        assert!(matches!(received.recv().await, Some(FromPlugin::Hello(_))));
        assert!(matches!(
            received.recv().await,
            Some(FromPlugin::Done { .. })
        ));
        // The end of the stream closes the channel.
        assert!(received.recv().await.is_none());
    }

    #[tokio::test]
    async fn the_daemons_frames_are_written_one_per_line() {
        let (to_plugin, frames) = mpsc::unbounded_channel();
        let (mut read_end, write_end) = tokio::io::duplex(1 << 16);
        let writer = tokio::spawn(write_frames(write_end, frames));
        to_plugin.send(Down::Welcome).unwrap();
        to_plugin
            .send(Down::Run {
                command_id: "c1".into(),
                command: Command::Catalog,
            })
            .unwrap();
        drop(to_plugin);
        writer.await.unwrap();
        let mut text = String::new();
        tokio::io::AsyncReadExt::read_to_string(&mut read_end, &mut text)
            .await
            .unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(lines[0]).unwrap(),
            json!({"type": "welcome"})
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(lines[1]).unwrap(),
            json!({"type": "run", "commandId": "c1", "command": {"kind": "catalog"}})
        );
    }

    /// Runs `serve` with connections that `connections` hands out, one per try.
    fn run_serve(connections: Vec<Pipe>) -> (Rig, tokio::task::JoinHandle<i32>) {
        let (plugin_tx, plugin_rx) = mpsc::unbounded_channel();
        let (to_plugin, frames) = mpsc::unbounded_channel();
        let connections = std::sync::Mutex::new(connections.into_iter());
        let task = tokio::spawn(serve(plugin_rx, to_plugin, move || {
            let next = connections.lock().unwrap().next();
            async move {
                next.ok_or_else(|| std::io::Error::from(std::io::ErrorKind::ConnectionRefused))
            }
        }));
        (
            Rig {
                plugin: plugin_tx,
                frames,
            },
            task,
        )
    }

    #[tokio::test]
    async fn a_command_goes_to_the_plugin_and_its_result_goes_to_the_daemon() {
        let (pipe, mut daemon) = connection();
        let (mut rig, task) = run_serve(vec![pipe]);
        rig.plugin.send(FromPlugin::Hello(hello())).unwrap();

        let Up::CheckIn(check_in) = daemon.frame().await else {
            panic!("the first frame was not a check-in")
        };
        assert_eq!(check_in.id, "host-1");
        assert_eq!(check_in.link_version, LINK_VERSION);
        assert_eq!(check_in.pid, 4242);
        daemon.send(Down::Welcome).await;
        assert_eq!(rig.down().await, Down::Welcome);

        daemon
            .send(Down::Run {
                command_id: "c1".into(),
                command: Command::Catalog,
            })
            .await;
        assert_eq!(
            rig.down().await,
            Down::Run {
                command_id: "c1".into(),
                command: Command::Catalog
            }
        );
        rig.plugin
            .send(FromPlugin::Done {
                command_id: "c1".into(),
                outcome: Outcome::success(json!({"n": 1})),
            })
            .unwrap();
        let Up::Done {
            command_id,
            outcome,
        } = daemon.frame().await
        else {
            panic!("not a result")
        };
        assert_eq!(command_id, "c1");
        assert_eq!(outcome.data["n"], 1);

        rig.plugin
            .send(
                serde_json::from_value(json!({
                    "type":"steerConfirmed", "sessionId":"s1", "operationId":"op1"
                }))
                .unwrap(),
            )
            .unwrap();
        assert_eq!(
            daemon.frame().await,
            Up::SteerConfirmed {
                session_id: "s1".into(),
                operation_id: "op1".into(),
            }
        );

        // The plugin goes away: the bridge ends cleanly.
        drop(rig.plugin);
        assert_eq!(task.await.unwrap(), 0);
    }

    #[tokio::test]
    async fn nothing_is_said_to_the_daemon_before_the_host_has_said_who_it_is() {
        let (pipe, mut daemon) = connection();
        let (rig, _task) = run_serve(vec![pipe]);
        // A result with no host behind it does not start a conversation.
        rig.plugin
            .send(FromPlugin::Done {
                command_id: "c".into(),
                outcome: Outcome::default(),
            })
            .unwrap();
        let nothing = tokio::time::timeout(
            Duration::from_millis(200),
            daemon.reader.read::<ClientMsg>(),
        )
        .await;
        assert!(nothing.is_err(), "the bridge spoke before the hello");
        rig.plugin.send(FromPlugin::Hello(hello())).unwrap();
        assert!(matches!(daemon.frame().await, Up::CheckIn(_)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_ends_is_made_again_after_a_pause() {
        let (first, mut daemon_one) = connection();
        let (second, mut daemon_two) = connection();
        let (mut rig, _task) = run_serve(vec![first, second]);
        rig.plugin.send(FromPlugin::Hello(hello())).unwrap();
        assert!(matches!(daemon_one.frame().await, Up::CheckIn(_)));
        daemon_one.send(Down::Welcome).await;
        assert_eq!(rig.down().await, Down::Welcome);
        // The daemon goes away.
        drop(daemon_one);
        // The same host checks in again on the next connection.
        let Up::CheckIn(check_in) = daemon_two.frame().await else {
            panic!("not a check-in")
        };
        assert_eq!(check_in.id, "host-1");
    }

    #[tokio::test(start_paused = true)]
    async fn a_daemon_that_is_not_running_is_waited_for_not_started() {
        let attempts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (plugin_tx, plugin_rx) = mpsc::unbounded_channel();
        let (to_plugin, _frames) = mpsc::unbounded_channel();
        let counted = attempts.clone();
        let _task = tokio::spawn(serve(plugin_rx, to_plugin, move || {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async {
                Err::<(BufReader<DuplexStream>, DuplexStream), _>(std::io::Error::from(
                    std::io::ErrorKind::ConnectionRefused,
                ))
            }
        }));
        plugin_tx.send(FromPlugin::Hello(hello())).unwrap();
        // 1 + 2 + 4 seconds of waiting: the fourth try is made at the seventh second.
        tokio::time::sleep(Duration::from_secs(7) + Duration::from_millis(50)).await;
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn an_older_build_is_told_to_exit_for_a_restart() {
        let (pipe, mut daemon) = connection();
        let (mut rig, task) = run_serve(vec![pipe]);
        rig.plugin.send(FromPlugin::Hello(hello())).unwrap();
        let _ = daemon.frame().await;
        daemon
            .send(Down::Refused {
                reason: "older".into(),
                restart: true,
            })
            .await;
        assert_eq!(task.await.unwrap(), EXIT_RESTART);
        // The plugin is told too, so it can say why.
        assert!(matches!(
            rig.down().await,
            Down::Refused { restart: true, .. }
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn a_refusal_that_is_not_about_the_build_is_waited_out() {
        let (first, mut daemon_one) = connection();
        let (second, mut daemon_two) = connection();
        let (rig, task) = run_serve(vec![first, second]);
        rig.plugin.send(FromPlugin::Hello(hello())).unwrap();
        let _ = daemon_one.frame().await;
        daemon_one
            .send(Down::Refused {
                reason: "not this one".into(),
                restart: false,
            })
            .await;
        // It tries again later instead of ending.
        assert!(matches!(daemon_two.frame().await, Up::CheckIn(_)));
        assert!(!task.is_finished());
    }

    #[tokio::test]
    async fn a_changed_description_is_sent_at_once() {
        let (first, mut daemon_one) = connection();
        let (second, mut daemon_two) = connection();
        let (mut rig, _task) = run_serve(vec![first, second]);
        rig.plugin.send(FromPlugin::Hello(hello())).unwrap();
        let _ = daemon_one.frame().await;
        daemon_one.send(Down::Welcome).await;
        assert_eq!(rig.down().await, Down::Welcome);

        // The same description changes nothing.
        rig.plugin.send(FromPlugin::Hello(hello())).unwrap();
        let mut changed = hello();
        changed.abilities.create = false;
        changed.abilities.missing = vec!["create".into()];
        rig.plugin.send(FromPlugin::Hello(changed)).unwrap();
        let Up::CheckIn(check_in) = daemon_two.frame().await else {
            panic!("not a check-in")
        };
        assert!(!check_in.abilities.create);
        assert_eq!(check_in.abilities.missing, ["create"]);
    }

    #[tokio::test]
    async fn the_plugin_going_away_while_waiting_ends_the_bridge() {
        let (plugin_tx, plugin_rx) = mpsc::unbounded_channel();
        let (to_plugin, _frames) = mpsc::unbounded_channel();
        let task = tokio::spawn(serve(plugin_rx, to_plugin, || async {
            Err::<(BufReader<DuplexStream>, DuplexStream), _>(std::io::Error::from(
                std::io::ErrorKind::ConnectionRefused,
            ))
        }));
        // No hello yet: closing the stream is all it takes.
        drop(plugin_tx);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), task)
                .await
                .unwrap()
                .unwrap(),
            0
        );

        // Mid-backoff the plugin goes away too.
        let (plugin_tx, plugin_rx) = mpsc::unbounded_channel();
        let (to_plugin, _frames) = mpsc::unbounded_channel();
        let task = tokio::spawn(serve(plugin_rx, to_plugin, || async {
            Err::<(BufReader<DuplexStream>, DuplexStream), _>(std::io::Error::from(
                std::io::ErrorKind::ConnectionRefused,
            ))
        }));
        plugin_tx.send(FromPlugin::Hello(hello())).unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(plugin_tx);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), task)
                .await
                .unwrap()
                .unwrap(),
            0
        );
    }
}
