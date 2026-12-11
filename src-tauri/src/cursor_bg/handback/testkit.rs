//! Test fixtures for the handback: a replica of the way Cursor runs a foreground `Shell` command,
//! so the same text can run "natively" and rewritten and the two be compared.
//!
//! The replica follows `ZshState.execute` in Cursor 3.33 (spec §4.1): `zsh -c` with a fresh
//! session, stdio `[stdin, stdout, stderr, fd3, fd4, fd5]`, the command arriving NUL-terminated on
//! fd5 and ending up as `$1`, a state snapshot replayed from fd3, the command run by
//! `builtin eval "$1"` inside a brace group, and the shell state written back to fd4. It also
//! applies Cursor's rule that a shell whose stdio stays open for more than a grace period after
//! zsh exits has its whole process group killed.

use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub(crate) const ZSH: &str = "/bin/zsh";

/// Env var that makes a test binary behave like the AskHuman CLI (see [`dispatch_as_askhuman`]).
pub(crate) const AS_ASKHUMAN_ENV: &str = "ASKHUMAN_TEST_AS_ASKHUMAN";

/// Cursor's `READ_PIPED_COMMAND`, with a shorter diagnostic.
const READ_PIPED_COMMAND: &str = "IFS= builtin read -r -d '' __cursor_command <&5 2>/dev/null || \
{ builtin printf '%s\\n' 'The command did not run: fd 5 was unreadable' >&2; builtin exit 126; }; \
exec 5<&-; builtin set -- \"$__cursor_command\"; builtin unset __cursor_command; ";

/// A stand-in for Cursor's `dump_zsh_state`: it writes what Cursor carries over to the next command
/// (working directory, exported variables, options, functions, aliases), in a form the tests can
/// compare.
const DUMP_ZSH_STATE: &str = r#"dump_zsh_state() {
  builtin print -r -- "pwd=$PWD"
  builtin print -r -- "[env]"
  builtin typeset -xp | LC_ALL=C command sort
  builtin print -r -- "[options]"
  builtin setopt | LC_ALL=C command sort
  builtin print -r -- "[functions]"
  builtin functions | LC_ALL=C command sort
  builtin print -r -- "[aliases]"
  { builtin alias -L; builtin alias -gL; builtin alias -sL; } | LC_ALL=C command sort
}
"#;

/// The text a snapshot replay evaluates in the tests: a few aliases, functions and variables of the
/// kind a real shell snapshot holds.
pub(crate) const DEFAULT_SNAPSHOT: &str = r#"alias ll='ls -l'
alias grep='grep --color=never'
alias -g NULL='>/dev/null 2>&1'
typeset -x HARNESS_MARK=snapshot
harness_func() { print -r -- "func-ran"; }
harness_cd() { cd /tmp; }
"#;

/// A replica of Cursor's zsh executor for one command.
pub(crate) struct CursorShell {
    /// Evaluated by the shell before the command, like Cursor's replayed snapshot.
    pub snapshot: String,
    /// Whether stdin is an open pipe (what Cursor gives a normal foreground call) or `/dev/null`.
    pub pipe_stdin: bool,
    pub cwd: PathBuf,
    /// Extra environment variables for zsh. The rest of the environment is a minimal fixed one.
    pub env: Vec<(String, String)>,
    /// How long stdout, stderr and fd4 may stay open after zsh exits before the process group is
    /// killed. Cursor uses 5 s; the tests use less.
    pub close_grace: Duration,
    /// The longest a run may take before the test gives up on it.
    pub limit: Duration,
    home: tempfile::TempDir,
}

/// What came out of one run.
#[derive(Debug)]
pub(crate) struct Run {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// What `dump_zsh_state` wrote to fd4; empty when the shell ended before reaching it.
    pub state: String,
    /// When the first byte of stdout reached the reader, counted from the start.
    pub first_stdout_at: Option<Duration>,
    /// zsh's exit code, `None` when a signal ended it.
    pub code: Option<i32>,
    pub signal: Option<i32>,
    /// When zsh itself exited, counted from the start.
    pub zsh_exited_at: Duration,
    /// When stdout, stderr and fd4 had all reached EOF; `None` if the grace period ran out first.
    pub pipes_closed_at: Option<Duration>,
    /// Whether the process group was killed because the pipes stayed open.
    pub group_killed: bool,
    /// The shell's process group (its own pid: the replica gives it a session of its own).
    pub pgid: i32,
}

impl Run {
    pub(crate) fn stdout(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub(crate) fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }

    /// The exit code the way Cursor reports it: a signal counts as `128 + n`.
    pub(crate) fn exit_code(&self) -> i32 {
        self.code
            .or(self.signal.map(|signal| 128 + signal))
            .unwrap_or(-1)
    }

    /// The state dump without the lines that legitimately differ between two runs (`_`).
    pub(crate) fn comparable_state(&self) -> String {
        self.state
            .lines()
            .filter(|line| !line.starts_with("typeset -x _="))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Kills whatever is left in the shell's process group.
    pub(crate) fn kill_group(&self) {
        if self.pgid > 1 {
            unsafe { libc::killpg(self.pgid, libc::SIGKILL) };
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.kill_group();
    }
}

fn dup_high(fd: RawFd) -> std::io::Result<RawFd> {
    let high = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 10) };
    if high < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(high)
}

/// What one reader thread saw of a pipe.
struct Seen {
    bytes: Vec<u8>,
    /// When the first byte arrived.
    first_at: Option<Duration>,
    /// When the pipe reached EOF.
    eof_at: Duration,
}

fn read_all_then_stamp(
    mut source: impl Read + Send + 'static,
    started: Instant,
) -> std::thread::JoinHandle<Seen> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut first_at = None;
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            match source.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    first_at.get_or_insert_with(|| started.elapsed());
                    bytes.extend_from_slice(&chunk[..count]);
                }
            }
        }
        Seen {
            bytes,
            first_at,
            eof_at: started.elapsed(),
        }
    })
}

impl CursorShell {
    pub(crate) fn new() -> Self {
        Self {
            snapshot: DEFAULT_SNAPSHOT.to_string(),
            pipe_stdin: true,
            cwd: std::env::temp_dir(),
            env: Vec::new(),
            close_grace: Duration::from_millis(1500),
            limit: Duration::from_secs(60),
            home: tempfile::TempDir::new().expect("a temporary home"),
        }
    }

    /// The directory used as `HOME`, free of any zsh startup file.
    pub(crate) fn home(&self) -> &Path {
        self.home.path()
    }

    fn script(&self) -> String {
        let suffix = if self.pipe_stdin { "" } else { " < /dev/null" };
        format!(
            "{READ_PIPED_COMMAND}builtin export PATH=\"/usr/bin:/bin:/usr/sbin:/sbin${{PATH:+:$PATH}}\"; \
             snap=$(command cat <&3); builtin unsetopt aliases 2>/dev/null; \
             builtin unalias -m '*' 2>/dev/null || true; {DUMP_ZSH_STATE} builtin eval \"$snap\"; \
             {{ builtin unsetopt nounset 2>/dev/null || true; \
             builtin export PWD=\"$(builtin pwd)\"; builtin setopt aliases 2>/dev/null; \
             builtin eval \"$1\"{suffix}; }}; COMMAND_EXIT_CODE=$?; dump_zsh_state >&4; \
             builtin exit $COMMAND_EXIT_CODE"
        )
    }

    /// Runs `command` the way Cursor does and reports what happened.
    pub(crate) fn run(&self, command: &str) -> Run {
        let started = Instant::now();
        let (snapshot_reader, mut snapshot_writer) = std::io::pipe().expect("snapshot pipe");
        let (state_reader, state_writer) = std::io::pipe().expect("state pipe");
        let (command_reader, mut command_writer) = std::io::pipe().expect("command pipe");
        let sources = [
            snapshot_reader.as_raw_fd(),
            state_writer.as_raw_fd(),
            command_reader.as_raw_fd(),
        ];

        let mut shell = Command::new(ZSH);
        shell
            .arg("-c")
            .arg(self.script())
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("HOME", self.home())
            .env("TERM", "dumb")
            .env("NO_COLOR", "1")
            .env("LC_ALL", "en_US.UTF-8")
            .envs(self.env.iter().map(|(key, value)| (key, value)))
            .current_dir(&self.cwd)
            .stdin(if self.pipe_stdin {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // SAFETY: only async-signal-safe calls (`setsid`, `fcntl`, `dup2`) run between fork and exec.
        unsafe {
            shell.pre_exec(move || {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                let high = [
                    dup_high(sources[0])?,
                    dup_high(sources[1])?,
                    dup_high(sources[2])?,
                ];
                for (target, from) in [3, 4, 5].into_iter().zip(high) {
                    if libc::dup2(from, target) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let mut child = shell.spawn().expect("zsh starts");
        let pgid = child.id() as i32;
        drop(snapshot_reader);
        drop(state_writer);
        drop(command_reader);

        let snapshot = self.snapshot.clone();
        let feed_snapshot = std::thread::spawn(move || {
            let _ = snapshot_writer.write_all(snapshot.as_bytes());
        });
        let mut payload = command.as_bytes().to_vec();
        payload.push(0);
        let feed_command = std::thread::spawn(move || {
            let _ = command_writer.write_all(&payload);
        });

        let stdout = read_all_then_stamp(child.stdout.take().expect("stdout"), started);
        let stderr = read_all_then_stamp(child.stderr.take().expect("stderr"), started);
        let state = read_all_then_stamp(state_reader, started);
        // Cursor keeps its end of the stdin pipe for as long as the call lasts.
        let stdin_guard = child.stdin.take();

        let status = child.wait().expect("zsh exits");
        let zsh_exited_at = started.elapsed();
        feed_snapshot.join().ok();
        feed_command.join().ok();

        // Wait for the three pipes to close, and kill the group if they stay open too long.
        let (done_tx, done_rx) = mpsc::channel();
        let watchers: Vec<_> = [stdout, stderr, state]
            .into_iter()
            .map(|handle| {
                let done = done_tx.clone();
                std::thread::spawn(move || {
                    let result = handle.join().expect("reader");
                    let _ = done.send(());
                    result
                })
            })
            .collect();
        drop(done_tx);
        let mut closed = 0;
        let mut group_killed = false;
        let grace_ends = Instant::now() + self.close_grace;
        while closed < 3 {
            let left = grace_ends.saturating_duration_since(Instant::now());
            match done_rx.recv_timeout(left) {
                Ok(()) => closed += 1,
                Err(_) => {
                    unsafe { libc::killpg(pgid, libc::SIGKILL) };
                    group_killed = true;
                    break;
                }
            }
        }
        let mut results: Vec<Seen> = watchers
            .into_iter()
            .map(|watcher| watcher.join().expect("watcher"))
            .collect();
        drop(stdin_guard);
        let state = results.pop().expect("state");
        let stderr = results.pop().expect("stderr");
        let stdout = results.pop().expect("stdout");
        let pipes_closed_at =
            (!group_killed).then(|| stdout.eof_at.max(stderr.eof_at).max(state.eof_at));
        assert!(
            started.elapsed() < self.limit,
            "a run took longer than {:?}",
            self.limit
        );

        Run {
            first_stdout_at: stdout.first_at,
            stdout: stdout.bytes,
            stderr: stderr.bytes,
            state: String::from_utf8_lossy(&state.bytes).into_owned(),
            code: status.code(),
            signal: status.signal(),
            zsh_exited_at,
            pipes_closed_at,
            group_killed,
            pgid,
        }
    }
}

/// A script that runs this test binary as if it were the AskHuman executable, so a rewritten
/// command can call `'<script>' __bg handback await ...`.
pub(crate) fn askhuman_stand_in(dir: &Path) -> PathBuf {
    let exe = std::env::current_exe().expect("the test binary path");
    let path = dir.join("AskHuman");
    let quoted = exe.to_string_lossy().replace('\'', r"'\''");
    std::fs::write(
        &path,
        format!("#!/bin/sh\n{AS_ASKHUMAN_ENV}=1 exec '{quoted}' \"$@\"\n"),
    )
    .expect("write the stand-in");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
        .expect("make it executable");
    path
}

/// When this test binary is started by [`askhuman_stand_in`], run the AskHuman CLI instead of the
/// test harness.
#[ctor::ctor]
unsafe fn dispatch_as_askhuman() {
    if std::env::var_os(AS_ASKHUMAN_ENV).is_none() {
        return;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("__bg") {
        let code = crate::cursor_bg::run(&args[1..]);
        std::process::exit(code);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell() -> CursorShell {
        CursorShell::new()
    }

    #[test]
    fn the_command_text_arrives_as_the_first_positional_parameter() {
        let run = shell().run("print -r -- \"[$1]\"");
        assert_eq!(run.stdout(), "[print -r -- \"[$1]\"]\n");
        assert_eq!(run.exit_code(), 0);
    }

    #[test]
    fn output_is_split_by_stream_and_the_status_is_the_commands() {
        let run = shell().run("echo out; echo err >&2; false");
        assert_eq!(run.stdout(), "out\n");
        assert_eq!(run.stderr(), "err\n");
        assert_eq!(run.exit_code(), 1);
        assert!(run.state.starts_with("pwd="), "{}", run.state);
    }

    #[test]
    fn a_command_that_exits_skips_the_state_write_back() {
        let run = shell().run("exit 3");
        assert_eq!(run.exit_code(), 3);
        assert_eq!(run.state, "");
    }

    #[test]
    fn the_state_dump_carries_cwd_exports_functions_and_aliases() {
        let run = shell().run("cd /usr && export FROM_TEST=1 && alias extra='echo x'");
        assert!(run.state.contains("pwd=/usr"), "{}", run.state);
        assert!(run.state.contains("FROM_TEST=1"), "{}", run.state);
        assert!(run.state.contains("HARNESS_MARK"), "{}", run.state);
        assert!(run.state.contains("harness_func"), "{}", run.state);
        assert!(run.state.contains("alias ll="), "{}", run.state);
        assert!(run.state.contains("extra="), "{}", run.state);
    }

    #[test]
    fn unexported_variables_do_not_survive_the_command() {
        let run = shell().run("plain_var=1; typeset -x exported_var=2");
        assert!(!run.state.contains("plain_var"), "{}", run.state);
        assert!(run.state.contains("exported_var=2"), "{}", run.state);
    }

    #[test]
    fn the_comparable_state_does_not_depend_on_the_last_command() {
        let shell = shell();
        let first = shell.run("export KEPT=1; true");
        let second = shell.run("export KEPT=1; /usr/bin/true");
        assert_eq!(first.comparable_state(), second.comparable_state());
        assert!(first.comparable_state().contains("KEPT=1"));
    }

    #[test]
    fn the_stand_in_runs_the_askhuman_cli_inside_the_shell() {
        let shell = shell();
        let stand_in = askhuman_stand_in(shell.home());
        let run = shell.run(&format!(
            "'{}' __bg handback explain 'sleep 1'",
            stand_in.display()
        ));
        assert!(
            run.stdout().starts_with("verdict: pure\n"),
            "{}",
            run.stdout()
        );
        assert_eq!(run.exit_code(), 0);
    }

    #[test]
    fn the_snapshot_aliases_and_functions_are_live_in_the_command() {
        let run = shell().run("harness_func; alias ll");
        assert_eq!(run.stdout(), "func-ran\nll='ls -l'\n");
    }

    #[test]
    fn the_shell_leads_a_process_group_of_its_own() {
        let run = shell().run("print -r -- $$ $(ps -o pgid= -p $$ | tr -d ' ')");
        let text = run.stdout();
        let mut parts = text.split_whitespace();
        let pid = parts.next().expect("pid");
        let pgid = parts.next().expect("pgid");
        assert_eq!(pid, pgid);
        assert_eq!(pid, run.pgid.to_string());
    }

    #[test]
    fn stdin_is_an_open_pipe_unless_the_call_closes_it() {
        // `read -t` returns at once at EOF and after the timeout on an open pipe nobody writes to.
        let mut piped = shell();
        piped.pipe_stdin = true;
        let run = piped.run("read -t 0.6 line");
        assert!(
            run.zsh_exited_at >= Duration::from_millis(550),
            "{:?}",
            run.zsh_exited_at
        );

        let mut closed = shell();
        closed.pipe_stdin = false;
        let run = closed.run("read -t 0.6 line");
        assert!(
            run.zsh_exited_at < Duration::from_millis(500),
            "{:?}",
            run.zsh_exited_at
        );
    }

    #[test]
    fn a_job_that_keeps_the_output_pipe_open_triggers_the_close_grace_kill() {
        let mut shell = shell();
        shell.close_grace = Duration::from_millis(400);
        let run = shell.run("sleep 30 &");
        assert!(run.group_killed);
        assert!(run.pipes_closed_at.is_none());
    }

    #[test]
    fn a_job_that_keeps_only_the_state_pipe_open_triggers_it_too() {
        // stdout and stderr are redirected, but fd 4 (the state write-back pipe) is inherited.
        let mut shell = shell();
        shell.close_grace = Duration::from_millis(400);
        let run = shell.run("sleep 30 >/dev/null 2>&1 &");
        assert!(run.group_killed);
    }

    #[test]
    fn a_job_that_lets_go_of_every_pipe_outlives_the_shell_untouched() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let marker = dir.path().join("marker");
        let mut shell = shell();
        shell.close_grace = Duration::from_millis(1500);
        let run = shell.run(&format!(
            "( sleep 1.2; print done >{} ) >/dev/null 2>&1 3>&- 4>&- &",
            marker.display()
        ));
        assert!(!run.group_killed);
        assert!(run.pipes_closed_at.expect("closed") < Duration::from_millis(1000));
        assert!(!marker.exists(), "the job must still be running");
        std::thread::sleep(Duration::from_millis(1800));
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "done\n");
    }
}
