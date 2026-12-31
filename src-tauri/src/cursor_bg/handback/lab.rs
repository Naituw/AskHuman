//! Differential and handback tests (spec §10, L2 and L4).
//!
//! Every test runs real commands in a replica of Cursor's zsh executor ([`CursorShell`]). Rewritten
//! commands call the real waiter: the test binary stands in for AskHuman (see
//! [`askhuman_stand_in`]), so the code under test is exactly the code that ships.
//!
//! The nested processes run with a minimal environment of their own and never see the developer's
//! account: nothing here goes through `paths::state_dir()`; every state directory is explicit and
//! lives under the throwaway `HOME` of the fixture.

use super::super::{
    clean_session_in, inspect_job_state, is_pid_alive, read_job_output, read_json, stop_job_dir,
    JobLifecycleState, JobMeta, OutputReadMode, META_FILE,
};
use super::classify::{classify, Verdict};
use super::job::{create_job, NewJob, EXIT_STATUS_FILE, STDERR_LOG, STDOUT_LOG};
use super::registry::{self, STDERR_CURSOR_FILE, STDOUT_CURSOR_FILE};
use super::rewrite::{self, Params};
use super::testkit::{askhuman_stand_in, CursorShell, Run};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const SESSION: &str = "lab-session";
const NOTICE: &str = "[AskHuman handback]";

struct Lab {
    shell: CursorShell,
    stand_in: PathBuf,
    /// The state directory jobs live in (`<home>/.askhuman/state`).
    state: PathBuf,
}

impl Lab {
    fn new() -> Self {
        let shell = CursorShell::new();
        let stand_in = askhuman_stand_in(shell.home());
        let state = shell.home().join(".askhuman").join("state");
        std::fs::create_dir_all(&state).expect("a state directory");
        Self {
            shell,
            stand_in,
            state,
        }
    }

    /// What the hook would send for `command`, with the job directory it would create.
    fn rewrite_with(&self, command: &str, deadline_ms: u64, exe: &str) -> (String, NewJob) {
        let cwd = self.shell.cwd.to_str().expect("a UTF-8 working directory");
        let job = create_job(&self.state, SESSION, command, cwd).expect("a job directory");
        let Verdict::Pure(plan) = classify(command) else {
            panic!("the lab command is not pure: {command:?}");
        };
        let params = Params {
            exe,
            job_dir: job.dir.to_str().expect("a UTF-8 job directory"),
            deadline_ms,
        };
        let text = rewrite::render(&plan, &params).expect("the rewrite renders");
        (text, job)
    }

    fn rewrite(&self, command: &str, deadline_ms: u64) -> (String, NewJob) {
        self.rewrite_with(command, deadline_ms, self.stand_in.to_str().expect("UTF-8"))
    }

    fn native(&self, command: &str) -> Run {
        self.shell.run(command)
    }

    fn rewritten(&self, command: &str, deadline_ms: u64) -> (Run, NewJob) {
        let (text, job) = self.rewrite(command, deadline_ms);
        (self.shell.run(&text), job)
    }

    fn stand_in(&self) -> &str {
        self.stand_in.to_str().expect("UTF-8")
    }
}

fn job_meta(job: &NewJob) -> JobMeta {
    read_json(&job.dir.join(META_FILE)).expect("the job is registered")
}

fn job_state(job: &NewJob) -> JobLifecycleState {
    inspect_job_state(&job.dir, &job_meta(job)).0
}

fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Splits what a call printed into the output the waiter forwarded and the handback notice.
fn split_notice(stdout: &str) -> (&str, Option<&str>) {
    match stdout.find(NOTICE) {
        Some(at) => (&stdout[..at], Some(&stdout[at..])),
        None => (stdout, None),
    }
}

fn read_now(job: &NewJob) -> String {
    read_job_output(&job.dir, OutputReadMode::Incremental).text
}

/// Deterministic kernel FIFO gate so handback tests never race a wall-clock `sleep` against
/// process startup under heavy parallel test load, with bounded failsafes against hangs.
struct FifoGate {
    path: PathBuf,
    released: bool,
    cancel_tx: Option<std::sync::mpsc::Sender<()>>,
    watchdog: Option<std::thread::JoinHandle<()>>,
}

impl FifoGate {
    fn new(dir: &std::path::Path, name: &str) -> Self {
        let path = dir.join(name);
        let c_path = std::ffi::CString::new(path.to_str().expect("UTF-8 fifo path")).unwrap();
        let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
        assert_eq!(rc, 0, "mkfifo failed: {}", std::io::Error::last_os_error());
        let (cancel_tx, cancel_rx) = std::sync::mpsc::channel();
        let watch_path = path.clone();
        let watchdog = std::thread::spawn(move || {
            if !matches!(
                cancel_rx.recv_timeout(Duration::from_secs(15)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ) {
                return;
            }
            let deadline = Instant::now() + Duration::from_secs(15);
            // Retry only ENXIO/EINTR until `cat '<fifo>'` arrives, bounded so a deleted FIFO exits.
            while Instant::now() < deadline {
                if !matches!(Self::try_open_nonblock(&watch_path), Ok(false)) {
                    return;
                }
                if !matches!(
                    cancel_rx.recv_timeout(Duration::from_millis(50)),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                ) {
                    return;
                }
            }
        });
        Self {
            path,
            released: false,
            cancel_tx: Some(cancel_tx),
            watchdog: Some(watchdog),
        }
    }

    fn try_open_nonblock(path: &std::path::Path) -> Result<bool, std::io::Error> {
        use std::os::unix::fs::OpenOptionsExt;
        match std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
        {
            Ok(_) => Ok(true),
            Err(err)
                if err.raw_os_error() == Some(libc::ENXIO)
                    || err.kind() == std::io::ErrorKind::Interrupted =>
            {
                Ok(false)
            }
            Err(err) => Err(err),
        }
    }

    fn path_str(&self) -> &str {
        self.path.to_str().expect("UTF-8 fifo path")
    }

    fn stop_watchdog(&mut self) {
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.watchdog.take() {
            let _ = handle.join();
        }
    }

    fn release(&mut self) {
        if self.released {
            return;
        }
        self.released = true;
        self.stop_watchdog();
        // Bounded non-blocking rendezvous so a killed reader or deleted FIFO cannot hang the test.
        let mut open_err = None;
        let unblocked = wait_until(Duration::from_secs(5), || {
            match Self::try_open_nonblock(&self.path) {
                Ok(opened) => opened,
                Err(err) => {
                    open_err = Some(err);
                    true
                }
            }
        });
        if let Some(err) = open_err {
            panic!(
                "failed to open handback FIFO {}: {err}",
                self.path.display()
            );
        }
        assert!(
            unblocked,
            "no reader opened handback FIFO {}",
            self.path.display()
        );
    }
}

impl Drop for FifoGate {
    fn drop(&mut self) {
        self.stop_watchdog();
        if !self.released {
            let _ = Self::try_open_nonblock(&self.path);
        }
    }
}

// ===== Native against rewritten =====

const CORPUS: &[&str] = &[
    "echo hello",
    "echo out; echo err >&2",
    "true",
    "false",
    "sh -c 'exit 7'",
    "sh -c 'kill -TERM $$'",
    "exit 5",
    "echo a && echo b || echo c",
    "printf 'no newline at the end'",
    "printf 'a\\nb\\nc\\n' | tr a-z A-Z | sort -r",
    "cat <<'EOF'\nfirst\nsecond $HOME\nEOF",
    "ls /nonexistent-path-for-the-lab",
    "no-such-command-in-the-lab",
    "echo first\nno-such-command-in-the-lab\necho third",
    "cd /usr && pwd",
    "cd /usr && echo \"$PWD\" && false",
    // A redirection that ends the chain is attached to the whole chain by the parser.
    "cd /usr && ls -d bin nonexistent-in-the-lab 2>&1 | sort",
    "cd /usr && ls -d nonexistent-in-the-lab 2>&1",
    "cd /usr && ls -d bin >/dev/null 2>&1 && echo found",
    "print -r -- \"$HARNESS_MARK\"",
    "seq 1 20000",
    "head -c 100000 /dev/zero | wc -c",
    "printf '\\000\\001\\377binary\\n'",
    "sleep 0.2; echo late",
    "for i in 1 2 3; do echo $i; done",
    "if [ -d /usr ]; then echo yes; else echo no; fi",
    "echo $HOME | tr / _",
    "echo ~ | tr / _",
    "echo $(echo nested)",
    "FOO=bar sh -c 'echo $FOO'",
    "echo 'it'\\''s'",
    "echo \"multi\nline\"",
    "ls -d /usr /nonexistent-in-the-lab 2>&1 | sort",
    "wc -c < /dev/null",
    "echo done # a trailing comment",
];

fn assert_same_as_native(lab: &Lab, command: &str, deadline_ms: u64) {
    let native = lab.native(command);
    let (rewritten, job) = lab.rewritten(command, deadline_ms);
    assert_eq!(rewritten.stdout(), native.stdout(), "stdout of {command:?}");
    assert_eq!(rewritten.stderr(), native.stderr(), "stderr of {command:?}");
    assert_eq!(
        rewritten.exit_code(),
        native.exit_code(),
        "exit code of {command:?}"
    );
    // A command that ends the shell skips the state write-back natively; everything else carries
    // over exactly the same working directory, environment, options, functions and aliases.
    if !native.state.is_empty() {
        assert_eq!(
            rewritten.comparable_state(),
            native.comparable_state(),
            "state after {command:?}"
        );
    }
    assert!(!rewritten.group_killed, "{command:?}");
    assert!(
        !job.dir.exists(),
        "the job directory of {command:?} is removed"
    );
}

#[test]
fn rewritten_commands_behave_like_native_ones() {
    let lab = Lab::new();
    for command in CORPUS {
        assert_same_as_native(&lab, command, 30_000);
    }
}

#[test]
fn a_leading_cd_that_fails_runs_nothing_and_leaves_only_an_empty_job_directory() {
    let lab = Lab::new();
    let command = "cd /nonexistent-dir-for-the-lab && echo unreachable 2>&1 | cat";
    let native = lab.native(command);
    let (rewritten, job) = lab.rewritten(command, 30_000);
    assert_ne!(native.exit_code(), 0);
    assert_eq!(rewritten.stdout(), native.stdout());
    assert_eq!(rewritten.stderr(), native.stderr());
    assert_eq!(rewritten.exit_code(), native.exit_code());
    assert_eq!(rewritten.comparable_state(), native.comparable_state());

    // Nothing was forked, so no waiter was there to remove the directory the hook had made. It
    // holds nothing, and the end of the turn takes it away like any other job directory.
    assert!(job.dir.exists());
    for name in [STDOUT_LOG, STDERR_LOG] {
        assert_eq!(std::fs::metadata(job.dir.join(name)).unwrap().len(), 0);
    }
    assert!(!job.dir.join(EXIT_STATUS_FILE).exists());
    assert_eq!(clean_session_in(&lab.state, SESSION, 0), 0);
    assert!(!job.dir.exists());
}

#[test]
fn shell_options_from_the_snapshot_apply_to_the_forked_copy_too() {
    let mut lab = Lab::new();
    lab.shell
        .snapshot
        .push_str("setopt errexit pipefail noclobber\n");
    for command in [
        "false; echo after",
        "false | true; echo after",
        "echo one > /dev/null; echo two",
        "true && echo fine",
    ] {
        let native = lab.native(command);
        let (rewritten, _job) = lab.rewritten(command, 30_000);
        assert_eq!(rewritten.stdout(), native.stdout(), "{command:?}");
        assert_eq!(rewritten.stderr(), native.stderr(), "{command:?}");
        assert_eq!(rewritten.exit_code(), native.exit_code(), "{command:?}");
    }
}

#[test]
fn a_zshexit_hook_in_the_snapshot_runs_once_in_the_main_shell_as_before() {
    // zsh does not run `zshexit` when a subshell exits, so the forked copy cannot run it a second
    // time, and the hook still sees the main shell's exit.
    let mut lab = Lab::new();
    lab.shell
        .snapshot
        .push_str("zshexit() { print -u2 -r -- hook-ran }\n");
    let native = lab.native("sh -c 'exit 9'");
    let (rewritten, _job) = lab.rewritten("sh -c 'exit 9'", 30_000);
    assert_eq!(native.stderr(), "hook-ran\n");
    assert_eq!(rewritten.stderr(), native.stderr());
    assert_eq!(rewritten.exit_code(), 9);
}

#[test]
fn a_command_that_reads_stdin_sees_the_same_stdin_as_natively() {
    // With stdin closed to `/dev/null` (a call that asked for it) both end at once. With the open
    // pipe of a normal call both would wait, which the handback tests below cover.
    let mut lab = Lab::new();
    lab.shell.pipe_stdin = false;
    assert_same_as_native(&lab, "cat", 30_000);
    assert_same_as_native(&lab, "wc -c", 30_000);
}

#[test]
fn a_big_output_arrives_whole_and_in_order() {
    let lab = Lab::new();
    let command = "yes 0123456789abcdef | head -c 30000000";
    let started = Instant::now();
    let native = lab.native(command);
    let native_took = started.elapsed();
    let started = Instant::now();
    let (rewritten, _job) = lab.rewritten(command, 120_000);
    let rewritten_took = started.elapsed();
    eprintln!("30 MB: native {native_took:?}, rewritten {rewritten_took:?}");
    assert_eq!(native.stdout.len(), 30_000_000);
    assert!(rewritten.stdout == native.stdout, "the 30 MB differ");
    assert_eq!(rewritten.exit_code(), 0);
}

#[test]
fn output_is_forwarded_as_it_is_written_not_at_the_end() {
    let lab = Lab::new();
    let (run, _job) = lab.rewritten("echo early; sleep 2; echo late", 30_000);
    assert_eq!(run.stdout(), "early\nlate\n");
    let first = run.first_stdout_at.expect("something arrived");
    assert!(
        first < Duration::from_millis(1500),
        "first output after {first:?}"
    );
    assert!(run.zsh_exited_at >= Duration::from_millis(1900));
}

#[test]
fn the_rewrite_adds_little_time_to_a_call() {
    let lab = Lab::new();
    let median = |mut times: Vec<Duration>| {
        times.sort();
        times[times.len() / 2]
    };
    let native = median((0..7).map(|_| lab.native("true").zsh_exited_at).collect());
    let rewritten = median(
        (0..7)
            .map(|_| lab.rewritten("true", 30_000).0.zsh_exited_at)
            .collect(),
    );
    eprintln!("median of 7 calls of `true`: native {native:?}, rewritten {rewritten:?}");
    assert!(rewritten < native + Duration::from_millis(800));
}

#[test]
fn a_waiter_with_nothing_to_forward_sleeps_instead_of_spinning() {
    let lab = Lab::new();
    let cwd = lab.shell.cwd.to_str().expect("a UTF-8 working directory");
    let job = create_job(&lab.state, SESSION, "sleep 2", cwd).expect("a job directory");
    let mut worker = std::process::Command::new("/bin/sleep")
        .arg("2")
        .spawn()
        .expect("the job");
    // Reaped below with `wait4`, which is what returns the child's resource usage.
    #[allow(clippy::zombie_processes)]
    let waiter = std::process::Command::new(lab.stand_in())
        .args(["__bg", "handback", "await", "--dir"])
        .arg(&job.dir)
        .args(["--ms", "60000", "--pid", &worker.id().to_string()])
        .env_clear()
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("the waiter");
    // What the subshell's EXIT trap writes, put in place after the waiter has started and before
    // the job ends, so the waiter really has to wait for the job.
    let status_file = job.dir.join(EXIT_STATUS_FILE);
    let trap = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1500));
        std::fs::write(status_file, "0\n").expect("the status file");
    });

    // The waiter is a child of this test, so its resource usage comes with its exit status.
    let mut status = 0;
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    let waited = unsafe { libc::wait4(waiter.id() as libc::pid_t, &mut status, 0, &mut usage) };
    assert_eq!(waited, waiter.id() as libc::pid_t);
    trap.join().expect("the status file was written");
    worker.wait().expect("the job ended");

    assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0);
    let micros = |t: libc::timeval| t.tv_sec as u64 * 1_000_000 + t.tv_usec as u64;
    let cpu = Duration::from_micros(micros(usage.ru_utime) + micros(usage.ru_stime));
    eprintln!("a waiter that idled for 2 s used {cpu:?} of CPU");
    // Process start-up is most of it; a loop that polls for output would use far more.
    assert!(cpu < Duration::from_millis(250), "{cpu:?}");
}

#[test]
fn many_calls_at_once_keep_their_own_output() {
    let handles: Vec<_> = (0..24)
        .map(|n| {
            std::thread::spawn(move || {
                let lab = Lab::new();
                let command = format!(
                    "echo out-{n}; sleep 0.3; echo err-{n} >&2; sh -c 'exit {}'",
                    n % 5
                );
                let (run, job) = lab.rewritten(&command, 30_000);
                assert_eq!(run.stdout(), format!("out-{n}\n"));
                assert_eq!(run.stderr(), format!("err-{n}\n"));
                assert_eq!(run.exit_code(), n % 5);
                assert!(!job.dir.exists());
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("a call kept its own output");
    }
}

// ===== The forked form is not used when it is not safe =====

fn assert_original_ran_natively(lab: &Lab, command: &str, text: &str, job: &NewJob) {
    let native = lab.native(command);
    let run = lab.shell.run(text);
    assert_eq!(run.stdout(), native.stdout(), "{command:?}");
    assert_eq!(run.stderr(), native.stderr(), "{command:?}");
    assert_eq!(run.exit_code(), native.exit_code(), "{command:?}");
    if !native.state.is_empty() {
        assert_eq!(
            run.comparable_state(),
            native.comparable_state(),
            "{command:?}"
        );
    }
    // Nothing was forked: the job's logs are as the hook created them and no status was written.
    assert_eq!(
        std::fs::metadata(job.dir.join(STDOUT_LOG)).unwrap().len(),
        0
    );
    assert_eq!(
        std::fs::metadata(job.dir.join(STDERR_LOG)).unwrap().len(),
        0
    );
    assert!(!job.dir.join(EXIT_STATUS_FILE).exists());
    assert!(!registry::is_handback_job(&job.dir));
}

#[test]
fn inside_cursors_sandbox_the_original_runs_in_the_shell_itself() {
    let mut lab = Lab::new();
    lab.shell
        .env
        .push(("CURSOR_SANDBOX".to_string(), "1".to_string()));
    for command in ["echo out; echo err >&2; false", "cd /usr && pwd"] {
        let (text, job) = lab.rewrite(command, 30_000);
        assert_original_ran_natively(&lab, command, &text, &job);
    }
}

#[test]
fn without_an_executable_waiter_the_original_runs_in_the_shell_itself() {
    let lab = Lab::new();
    let command = "echo out; echo err >&2; sh -c 'exit 4'";
    let (text, job) = lab.rewrite_with(command, 30_000, "/nonexistent/AskHuman");
    assert_original_ran_natively(&lab, command, &text, &job);
}

#[test]
fn a_command_that_is_a_function_or_an_alias_of_the_user_runs_in_the_shell_itself() {
    let lab = Lab::new();
    for command in [
        "harness_func",
        "harness_cd",
        "ll /usr | head -3",
        "echo before; harness_func",
    ] {
        let (text, job) = lab.rewrite(command, 30_000);
        assert_original_ran_natively(&lab, command, &text, &job);
    }
}

#[test]
fn a_shell_that_is_not_zsh_runs_the_original() {
    let lab = Lab::new();
    let (text, job) = lab.rewrite("echo from-bash", 30_000);
    let output = std::process::Command::new("/bin/bash")
        .arg("-c")
        .arg(&text)
        .output()
        .expect("bash runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "from-bash\n");
    assert!(!job.dir.join(EXIT_STATUS_FILE).exists());
}

// ===== Failures are loud =====

#[test]
fn logs_that_cannot_be_opened_fail_the_call_with_126() {
    let lab = Lab::new();
    let (text, job) = lab.rewrite("echo should-not-run", 30_000);
    // `stdout.log` can no longer be appended to.
    std::fs::remove_file(job.dir.join(STDOUT_LOG)).unwrap();
    std::fs::create_dir(job.dir.join(STDOUT_LOG)).unwrap();
    let run = lab.shell.run(&text);
    assert_eq!(run.exit_code(), 126, "{}", run.stderr());
    assert!(!run.stdout().contains("should-not-run"));
    assert!(run.stderr().contains("stdout.log"), "{}", run.stderr());
}

#[test]
fn a_job_directory_that_is_gone_fails_the_waiter_with_126() {
    let lab = Lab::new();
    let run = lab.shell.run(&format!(
        "'{}' __bg handback await --dir /nonexistent/bg-0 --ms 1000 --pid 99999",
        lab.stand_in()
    ));
    assert_eq!(run.exit_code(), 126);
    assert!(run.stderr().contains("cannot watch"), "{}", run.stderr());
}

#[test]
fn a_waiter_called_wrongly_says_how_to_call_it() {
    let lab = Lab::new();
    let run = lab
        .shell
        .run(&format!("'{}' __bg handback await --dir", lab.stand_in()));
    assert_eq!(run.exit_code(), 2);
    assert!(run.stderr().contains("usage:"), "{}", run.stderr());
}

/// The pid the waiter of `job` was started with, read from its command line.
fn job_pid_from_waiter(job: &NewJob) -> Option<u32> {
    let pattern = format!("handback await --dir {}", job.dir.display());
    let output = std::process::Command::new("/usr/bin/pgrep")
        .args(["-fl", &pattern])
        .output()
        .ok()?;
    let listing = String::from_utf8_lossy(&output.stdout).into_owned();
    let line = listing.lines().find(|line| line.contains("--pid"))?;
    let after = line.split("--pid").nth(1)?;
    after.split_whitespace().next()?.parse().ok()
}

fn waiter_pid(job: &NewJob) -> Option<u32> {
    let pattern = format!("handback await --dir {}", job.dir.display());
    let output = std::process::Command::new("/usr/bin/pgrep")
        .args(["-f", &pattern])
        .output()
        .ok()?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()?
        .trim()
        .parse()
        .ok()
}

#[test]
fn a_job_whose_shell_is_killed_reports_137() {
    let lab = Lab::new();
    let (text, job) = lab.rewrite("sleep 30", 30_000);
    let shell = std::thread::scope(|scope| {
        let call = scope.spawn(|| lab.shell.run(&text));
        let mut job_pid = None;
        assert!(wait_until(Duration::from_secs(10), || {
            job_pid = job_pid_from_waiter(&job);
            job_pid.is_some()
        }));
        // The subshell dies without running its EXIT trap, so no status is left behind.
        unsafe { libc::kill(job_pid.unwrap() as libc::pid_t, libc::SIGKILL) };
        call.join().expect("the call ends")
    });
    assert_eq!(shell.exit_code(), 137);
    assert!(
        shell.stderr().contains("ended without reporting a status"),
        "{}",
        shell.stderr()
    );
    assert!(!job.dir.exists());
}

#[test]
fn a_killed_waiter_leaves_the_job_running_to_the_end() {
    let lab = Lab::new();
    let (text, job) = lab.rewrite("sleep 1.5; echo finished", 30_000);
    let run = std::thread::scope(|scope| {
        let call = scope.spawn(|| lab.shell.run(&text));
        let mut waiter = None;
        assert!(wait_until(Duration::from_secs(10), || {
            waiter = waiter_pid(&job);
            waiter.is_some()
        }));
        unsafe { libc::kill(waiter.unwrap() as libc::pid_t, libc::SIGKILL) };
        call.join().expect("the call ends")
    });
    // Cursor sees the waiter die; what the job does is not affected.
    assert_eq!(run.exit_code(), 137);
    assert!(wait_until(Duration::from_secs(10), || {
        job.dir.join(EXIT_STATUS_FILE).exists()
    }));
    assert_eq!(
        std::fs::read_to_string(job.dir.join(EXIT_STATUS_FILE)).unwrap(),
        "0\n"
    );
    assert_eq!(
        std::fs::read_to_string(job.dir.join(STDOUT_LOG)).unwrap(),
        "finished\n"
    );
}

// ===== Handback =====

#[test]
fn a_job_that_outlives_its_deadline_is_handed_back_and_keeps_running() {
    let lab = Lab::new();
    let (run, job) = lab.rewritten("echo started; echo oops >&2; sleep 3; echo finished", 1_000);

    // The call ends at the deadline, with the output so far and the notice, and succeeds.
    assert_eq!(run.exit_code(), 0, "{}", run.stderr());
    assert!(
        run.zsh_exited_at >= Duration::from_millis(900),
        "{:?}",
        run.zsh_exited_at
    );
    assert!(
        run.zsh_exited_at < Duration::from_millis(3000),
        "{:?}",
        run.zsh_exited_at
    );
    let out = run.stdout();
    let (forwarded, notice) = split_notice(&out);
    assert_eq!(forwarded, "started\n");
    assert_eq!(run.stderr(), "oops\n");
    let notice = notice.expect("a notice");
    let meta = job_meta(&job);
    assert!(
        notice.contains(&format!("AskHuman job {} (pid {})", job.job_id, meta.pid)),
        "{notice}"
    );
    assert!(notice.contains("after 1s"), "{notice}");
    assert!(
        notice.contains(&format!("AskHuman __bg wait {}", job.job_id)),
        "{notice}"
    );

    // Cursor's five second stdio rule does not touch it: the call's pipes were all closed.
    assert!(!run.group_killed);
    assert!(run.pipes_closed_at.expect("pipes closed") < Duration::from_millis(3000));

    // It is registered with __bg, and what was shown is not shown again.
    assert!(registry::is_handback_job(&job.dir));
    assert_eq!(meta.session_id, SESSION);
    assert_eq!(
        meta.command,
        "echo started; echo oops >&2; sleep 3; echo finished"
    );
    assert_eq!(meta.pgid as i32, run.pgid);
    assert_ne!(meta.pid, meta.pgid);
    assert_eq!(job_state(&job), JobLifecycleState::Running);
    assert_eq!(read_now(&job), "");

    // It finishes by itself; its status and the rest of its output are there to be read.
    assert!(wait_until(Duration::from_secs(10), || job_state(&job)
        != JobLifecycleState::Running));
    let (state, exit, _) = inspect_job_state(&job.dir, &meta);
    assert_eq!(state, JobLifecycleState::Exited);
    assert_eq!(exit.unwrap().exit_code, Some(0));
    assert_eq!(read_now(&job), "finished\n");
    assert_eq!(read_now(&job), "", "a second read has nothing new");
}

#[test]
fn what_was_forwarded_before_the_handback_is_exactly_where_the_read_cursors_start() {
    let lab = Lab::new();
    let mut gate = FifoGate::new(lab.shell.home(), "cursors.fifo");
    let command = format!(
        "seq 1 50000; echo e >&2; cat '{}'; echo tail",
        gate.path_str()
    );
    let (run, job) = lab.rewritten(&command, 1_000);
    let out = run.stdout();
    let (forwarded, notice) = split_notice(&out);
    assert!(notice.is_some());
    assert!(forwarded.starts_with("1\n2\n3\n"));
    assert!(forwarded.ends_with("49999\n50000\n"));
    assert_eq!(
        std::fs::read_to_string(job.dir.join(STDOUT_CURSOR_FILE)).unwrap(),
        forwarded.len().to_string()
    );
    assert_eq!(
        std::fs::read_to_string(job.dir.join(STDERR_CURSOR_FILE)).unwrap(),
        run.stderr().len().to_string()
    );
    gate.release();
    assert!(wait_until(Duration::from_secs(10), || job_state(&job)
        != JobLifecycleState::Running));
    assert_eq!(read_now(&job), "tail\n");
}

#[test]
fn the_two_streams_of_a_handed_back_job_are_read_under_headings() {
    let lab = Lab::new();
    let mut gate = FifoGate::new(lab.shell.home(), "two-streams.fifo");
    let command = format!("cat '{}'; echo to-out; echo to-err >&2", gate.path_str());
    let (run, job) = lab.rewritten(&command, 500);
    assert!(split_notice(&run.stdout()).1.is_some());
    gate.release();
    assert!(wait_until(Duration::from_secs(10), || job_state(&job)
        != JobLifecycleState::Running));
    let all = read_job_output(&job.dir, OutputReadMode::All).text;
    assert_eq!(all, "[stdout]\nto-out\n[stderr]\nto-err\n");
    // Reading everything does not move the cursors; the incremental read still has it all.
    assert_eq!(read_now(&job), all);
    assert_eq!(read_now(&job), "");
    // A tail is taken per stream.
    let tail = read_job_output(&job.dir, OutputReadMode::Tail(1)).text;
    assert_eq!(tail, "[stdout]\nto-out\n[stderr]\nto-err");
}

#[test]
fn a_job_with_only_one_stream_reads_without_headings() {
    let lab = Lab::new();
    let mut gate = FifoGate::new(lab.shell.home(), "one-stream.fifo");
    let command = format!("cat '{}'; echo only-out", gate.path_str());
    let (run, job) = lab.rewritten(&command, 400);
    assert!(split_notice(&run.stdout()).1.is_some());
    gate.release();
    assert!(wait_until(Duration::from_secs(10), || job_state(&job)
        != JobLifecycleState::Running));
    assert_eq!(read_now(&job), "only-out\n");
}

#[test]
fn a_handed_back_job_can_be_stopped() {
    let lab = Lab::new();
    let (run, job) = lab.rewritten("sleep 60", 600);
    assert!(split_notice(&run.stdout()).1.is_some());
    let meta = job_meta(&job);
    assert!(is_pid_alive(meta.pid));

    let (state, _exit) = stop_job_dir(&job.dir, 3_000).expect("stop works");
    assert!(
        matches!(state, JobLifecycleState::Killed | JobLifecycleState::Exited),
        "{state:?}"
    );
    assert!(wait_until(Duration::from_secs(5), || {
        !super::super::is_process_alive_with_sig(meta.pid, &meta.process_start_sig)
    }));
    assert_ne!(job_state(&job), JobLifecycleState::Running);
}

#[test]
fn the_end_of_the_turn_cleans_a_handed_back_job_up_with_its_whole_call() {
    let lab = Lab::new();
    let (run, job) = lab.rewritten("sleep 60", 600);
    assert!(split_notice(&run.stdout()).1.is_some());
    let meta = job_meta(&job);
    assert!(is_pid_alive(meta.pid));

    let stopped = clean_session_in(&lab.state, SESSION, 1_500);
    assert_eq!(stopped, 1);
    assert!(!job.dir.exists());
    assert!(wait_until(Duration::from_secs(5), || {
        !super::super::is_process_alive_with_sig(meta.pid, &meta.process_start_sig)
    }));
    // Nothing of the call's group is left either (its `sleep` was in the group).
    assert!(wait_until(Duration::from_secs(5), || unsafe {
        libc::kill(-(meta.pgid as libc::pid_t), 0) != 0
    }));
}

#[test]
fn a_job_that_ends_around_its_deadline_is_never_lost_or_shown_twice() {
    let lab = Lab::new();
    let mut handed_back = 0;
    let mut completed = 0;
    for deadline_ms in [440, 460, 480, 500, 520, 540, 560, 580, 600, 640] {
        let (run, job) = lab.rewritten("sleep 0.5; echo done", deadline_ms);
        assert_eq!(run.exit_code(), 0, "{deadline_ms} ms");
        let out = run.stdout();
        let (forwarded, notice) = split_notice(&out);
        if notice.is_none() {
            completed += 1;
            assert_eq!(forwarded, "done\n", "{deadline_ms} ms");
            assert!(!job.dir.exists(), "{deadline_ms} ms");
        } else {
            handed_back += 1;
            assert!(
                wait_until(Duration::from_secs(10), || job_state(&job)
                    != JobLifecycleState::Running),
                "{deadline_ms} ms"
            );
            let rest = read_now(&job);
            assert_eq!(format!("{forwarded}{rest}"), "done\n", "{deadline_ms} ms");
        }
    }
    eprintln!("around the deadline: {handed_back} handed back, {completed} completed");
}

#[test]
fn a_status_never_reaches_cursor_as_a_failure_when_the_job_fails_after_the_handback() {
    let lab = Lab::new();
    let mut gate = FifoGate::new(lab.shell.home(), "fail-after.fifo");
    let command = format!("cat '{}'; sh -c 'exit 3'", gate.path_str());
    let (run, job) = lab.rewritten(&command, 400);
    assert_eq!(run.exit_code(), 0);
    assert!(split_notice(&run.stdout()).1.is_some());
    gate.release();
    assert!(wait_until(Duration::from_secs(10), || job_state(&job)
        != JobLifecycleState::Running));
    let (state, exit, _) = inspect_job_state(&job.dir, &job_meta(&job));
    assert_eq!(state, JobLifecycleState::Exited);
    assert_eq!(exit.unwrap().exit_code, Some(3));
}

#[test]
fn a_command_waiting_for_input_is_handed_back_and_ends_when_the_input_closes() {
    // `cat` reads the open stdin pipe of the call. After the handback nobody writes to it; it ends
    // when the pipe is closed, which is when Cursor lets go of the call.
    let lab = Lab::new();
    let (run, job) = lab.rewritten("cat", 600);
    assert!(split_notice(&run.stdout()).1.is_some(), "{}", run.stdout());
    assert!(!run.group_killed);
    assert!(wait_until(Duration::from_secs(10), || job_state(&job)
        != JobLifecycleState::Running));
    let (state, exit, _) = inspect_job_state(&job.dir, &job_meta(&job));
    assert_eq!(state, JobLifecycleState::Exited);
    assert_eq!(exit.unwrap().exit_code, Some(0));
}

/// The descriptors a process has open, as `(fd, name)`.
fn open_files(pid: u32) -> Vec<(i32, String)> {
    let output = std::process::Command::new("/usr/sbin/lsof")
        .args(["-nP", "-p", &pid.to_string(), "-Ffn"])
        .output()
        .expect("lsof runs");
    let listing = String::from_utf8_lossy(&output.stdout).into_owned();
    let mut files = Vec::new();
    let mut fd = None;
    for line in listing.lines() {
        if let Some(number) = line.strip_prefix('f') {
            fd = number.parse::<i32>().ok();
        } else if let Some(name) = line.strip_prefix('n') {
            if let Some(fd) = fd.take() {
                files.push((fd, name.to_string()));
            }
        }
    }
    files
}

#[test]
fn a_handed_back_job_holds_none_of_cursors_pipes_but_its_logs() {
    let mut lab = Lab::new();
    lab.shell.pipe_stdin = false;
    let (run, job) = lab.rewritten("sleep 5", 500);
    assert!(split_notice(&run.stdout()).1.is_some());
    let meta = job_meta(&job);
    let files = open_files(meta.pid);
    let describe = || format!("{files:?}");
    let name_of = |fd: i32| {
        files
            .iter()
            .find(|(number, _)| *number == fd)
            .map(|(_, name)| name.clone())
    };
    assert_eq!(name_of(0).as_deref(), Some("/dev/null"), "{}", describe());
    assert!(
        name_of(1).is_some_and(|name| name.ends_with("/stdout.log")),
        "{}",
        describe()
    );
    assert!(
        name_of(2).is_some_and(|name| name.ends_with("/stderr.log")),
        "{}",
        describe()
    );
    for fd in [3, 4, 5] {
        assert_eq!(name_of(fd), None, "fd {fd} is open: {}", describe());
    }
}

#[test]
fn the_waiter_exits_and_leaves_no_process_of_its_own_behind() {
    let lab = Lab::new();
    let (run, job) = lab.rewritten("sleep 3", 500);
    assert!(split_notice(&run.stdout()).1.is_some());
    assert!(wait_until(Duration::from_secs(5), || waiter_pid(&job).is_none()));
}
