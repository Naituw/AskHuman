//! `AskHuman __bg handback await --dir <job dir> --ms <deadline> --pid <job pid>`: the foreground
//! half of a rewritten command (spec §5.4).
//!
//! It copies what the job writes to its own stdout and stderr as it is written and exits with the
//! job's exit status, so the call looks the way it would have looked natively. If the declared
//! deadline passes with the job still running, it hands the job back to the `__bg` registry
//! (spec §5.5) and returns, so the call ends normally and Cursor never adopts it.
//!
//! Everything it waits for is an event: output growth, the job's exit and the deadline all wake the
//! same `kqueue` wait. Nothing polls.

use super::job::{read_spec, Spec, SPEC_FILE, STDERR_LOG, STDOUT_LOG};
use super::kq::{Kqueue, Ready};
use super::registry::{self, Handoff};
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const USAGE: &str =
    "usage: AskHuman __bg handback await --dir <job dir> --ms <deadline> --pid <job pid>";

/// What a command killed by SIGKILL reports. Used when the job ended without leaving a status, which
/// happens only when its shell was killed by a signal that cannot be caught.
const KILLED_STATUS: i32 = 137;
/// What a failed redirection reports; used when the job's logs cannot be opened.
const CANNOT_OPEN_STATUS: i32 = 126;
const COPY_BUFFER_BYTES: usize = 64 * 1024;
/// A deadline further away than this is treated as this: far enough to mean "never", near enough
/// that adding it to the current time cannot overflow.
const MAX_DEADLINE_MS: u64 = 366 * 24 * 60 * 60 * 1000;

struct Args {
    dir: PathBuf,
    deadline: Duration,
    pid: u32,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let (mut dir, mut millis, mut pid) = (None, None, None);
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        let value = rest
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        match flag.as_str() {
            "--dir" => dir = Some(PathBuf::from(value)),
            "--ms" => {
                millis = Some(
                    value
                        .parse::<u64>()
                        .map_err(|_| format!("invalid --ms value: {value}"))?,
                );
            }
            "--pid" => {
                pid = Some(
                    value
                        .parse::<u32>()
                        .ok()
                        .filter(|pid| *pid > 1)
                        .ok_or_else(|| format!("invalid --pid value: {value}"))?,
                );
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    match (dir, millis, pid) {
        (Some(dir), Some(millis), Some(pid)) => Ok(Args {
            dir,
            deadline: Duration::from_millis(millis.min(MAX_DEADLINE_MS)),
            pid,
        }),
        _ => Err("--dir, --ms and --pid are all required".to_string()),
    }
}

/// `handback await` (`args` are the arguments after `await`). The result is the exit status of the
/// whole rewritten command.
pub(crate) fn run(args: &[String]) -> i32 {
    let started = Instant::now();
    let args = match parse_args(args) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("{error}\n{USAGE}");
            return 2;
        }
    };
    match Waiter::start(&args, started) {
        Ok(waiter) => waiter.run(),
        Err(error) => {
            eprintln!(
                "AskHuman handback: cannot watch {}: {error}",
                args.dir.display()
            );
            CANNOT_OPEN_STATUS
        }
    }
}

#[derive(Clone, Copy)]
enum Sink {
    Stdout,
    Stderr,
}

impl Sink {
    fn write(self, bytes: &[u8]) -> std::io::Result<()> {
        match self {
            Sink::Stdout => {
                let mut out = std::io::stdout().lock();
                out.write_all(bytes)?;
                out.flush()
            }
            Sink::Stderr => {
                let mut err = std::io::stderr().lock();
                err.write_all(bytes)?;
                err.flush()
            }
        }
    }
}

/// One of the job's two logs, copied to the matching stream of this process.
struct Stream {
    file: File,
    sink: Sink,
    /// How many bytes of the log have been copied.
    forwarded: u64,
    /// Whether what was copied last ended a line (true before anything was copied).
    at_line_start: bool,
    /// The sink refused a write, because whoever reads this process's output is gone.
    sink_closed: bool,
}

impl Stream {
    fn open(path: &Path, sink: Sink) -> std::io::Result<Self> {
        Ok(Self {
            file: File::open(path)?,
            sink,
            forwarded: 0,
            at_line_start: true,
            sink_closed: false,
        })
    }

    /// Copies whatever the job appended since the last call.
    fn drain(&mut self, buffer: &mut [u8]) {
        while !self.sink_closed {
            match self.file.read(buffer) {
                Ok(0) => return,
                Ok(count) => {
                    if self.sink.write(&buffer[..count]).is_err() {
                        self.sink_closed = true;
                        return;
                    }
                    self.forwarded += count as u64;
                    self.at_line_start = buffer[count - 1] == b'\n';
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(_) => return,
            }
        }
    }
}

enum Handback {
    /// The job is registered with `__bg` and the notice has been printed.
    Done,
    /// The job ended while it was being registered; the registration was taken back.
    JobEnded,
    /// The job cannot be handed back safely; the waiter keeps waiting, as a native call would.
    Impossible(String),
}

struct Waiter<'a> {
    args: &'a Args,
    deadline: Instant,
    kq: Kqueue,
    stdout: Stream,
    stderr: Stream,
    job_exited: bool,
    buffer: Vec<u8>,
}

impl<'a> Waiter<'a> {
    fn start(args: &'a Args, started: Instant) -> std::io::Result<Self> {
        let stdout = Stream::open(&args.dir.join(STDOUT_LOG), Sink::Stdout)?;
        let stderr = Stream::open(&args.dir.join(STDERR_LOG), Sink::Stderr)?;
        let kq = Kqueue::new()?;
        kq.watch_file(stdout.file.as_raw_fd())?;
        kq.watch_file(stderr.file.as_raw_fd())?;
        // The status file only appears when the job is ending, so it also settles the case where the
        // job was already gone before the watch could be placed.
        let job_exited = !kq.watch_exit(args.pid)? || registry::read_exit_code(&args.dir).is_some();
        Ok(Self {
            args,
            deadline: started + args.deadline,
            kq,
            stdout,
            stderr,
            job_exited,
            buffer: vec![0; COPY_BUFFER_BYTES],
        })
    }

    fn drain(&mut self) {
        self.stdout.drain(&mut self.buffer);
        self.stderr.drain(&mut self.buffer);
    }

    fn run(mut self) -> i32 {
        let mut may_hand_back = true;
        loop {
            self.drain();
            if self.job_exited {
                return self.finish();
            }
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if may_hand_back && remaining.is_zero() {
                match self.hand_back() {
                    Handback::Done => return 0,
                    Handback::JobEnded => self.job_exited = true,
                    Handback::Impossible(reason) => {
                        eprintln!(
                            "AskHuman handback: the command is still running but cannot be handed \
                             back ({reason}); it keeps running in the foreground."
                        );
                        may_hand_back = false;
                    }
                }
                continue;
            }
            let timeout = may_hand_back.then_some(remaining);
            match self.kq.wait(timeout) {
                Ok(events) => {
                    if events.contains(&Ready::ProcessExited) {
                        self.job_exited = true;
                    }
                }
                Err(error) => {
                    eprintln!("AskHuman handback: waiting for the command failed: {error}");
                    return 1;
                }
            }
        }
    }

    /// The job is gone: show the rest of its output and report its status.
    fn finish(&mut self) -> i32 {
        self.drain();
        let status = match registry::read_exit_code(&self.args.dir) {
            Some(status) => status,
            None => {
                eprintln!(
                    "AskHuman handback: the command's shell ended without reporting a status \
                     (it was probably killed); reporting {KILLED_STATUS}."
                );
                KILLED_STATUS
            }
        };
        remove_job_dir(&self.args.dir);
        status
    }

    fn hand_back(&mut self) -> Handback {
        let Some(spec) = read_spec(&self.args.dir) else {
            return Handback::Impossible("the job's spec is unreadable".to_string());
        };
        let Some(pgid) = dedicated_group(self.args.pid) else {
            return Handback::Impossible(
                "the job does not run in a process group of its own call".to_string(),
            );
        };
        // Everything written so far is shown before the read cursors are recorded, so what the
        // agent reads later starts exactly where this output ends.
        self.drain();
        let handoff = Handoff {
            spec: &spec,
            pid: self.args.pid,
            pgid,
            stdout_forwarded: self.stdout.forwarded,
            stderr_forwarded: self.stderr.forwarded,
        };
        if let Err(error) = registry::register(&self.args.dir, &handoff) {
            return Handback::Impossible(format!("registering the job failed: {error}"));
        }
        // The job may have ended while it was being registered. Then there is nothing to hand back.
        if self.job_has_ended() {
            registry::unregister(&self.args.dir);
            return Handback::JobEnded;
        }
        let mut text = String::new();
        if !self.stdout.at_line_start {
            text.push('\n');
        }
        text.push_str(&notice(
            &spec,
            self.args.pid,
            &self.args.dir,
            self.args.deadline,
        ));
        let _ = Sink::Stdout.write(text.as_bytes());
        Handback::Done
    }

    /// Whether the job has ended, as far as can be told without waiting.
    fn job_has_ended(&self) -> bool {
        if registry::read_exit_code(&self.args.dir).is_some() {
            return true;
        }
        matches!(
            self.kq.wait(Some(Duration::ZERO)),
            Ok(events) if events.contains(&Ready::ProcessExited)
        )
    }
}

/// The group of the job, if it is the group of this very call. Killing a group is how `__bg stop`
/// ends a job, so it must never be a group that contains anything but this call's processes: that
/// is the case when the group was made by the `setsid` Cursor starts every command with, which
/// makes its id the id of its session.
fn dedicated_group(pid: u32) -> Option<u32> {
    let pid = pid as libc::pid_t;
    // SAFETY: plain queries about the process table.
    let (group, session, own) = unsafe { (libc::getpgid(pid), libc::getsid(pid), libc::getpgrp()) };
    (group > 1 && group == session && group == own).then_some(group as u32)
}

fn notice(spec: &Spec, pid: u32, dir: &Path, deadline: Duration) -> String {
    let id = &spec.job_id;
    format!(
        "[AskHuman handback] The command is still running after {secs}s. It was NOT moved to \
         Cursor's background registry; it continues as AskHuman job {id} (pid {pid}).\n\
         Output so far is shown above; it keeps being written to {out} and {err}.\n\
         Next: AskHuman __bg wait {id}  (default 10s, --timeout up to 30m)  |  AskHuman __bg status {id}  \
         |  AskHuman __bg stop {id}\n",
        secs = deadline.as_secs(),
        out = dir.join(STDOUT_LOG).display(),
        err = dir.join(STDERR_LOG).display(),
    )
}

/// Removes the directory of a job that ran to the end inside the call. Only a directory that holds
/// the spec of a job is removed.
fn remove_job_dir(dir: &Path) {
    let is_job = dir.join(SPEC_FILE).is_file()
        && dir
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("bg-"));
    if is_job {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| part.to_string()).collect()
    }

    #[test]
    fn the_arguments_are_a_directory_a_deadline_and_a_pid() {
        let args = parse_args(&strings(&[
            "--dir",
            "/state/bg-1",
            "--ms",
            "45000",
            "--pid",
            "321",
        ]))
        .unwrap();
        assert_eq!(args.dir, PathBuf::from("/state/bg-1"));
        assert_eq!(args.deadline, Duration::from_millis(45_000));
        assert_eq!(args.pid, 321);
        // The order does not matter.
        assert!(parse_args(&strings(&["--pid", "9", "--ms", "1", "--dir", "/d"])).is_ok());
    }

    #[test]
    fn a_deadline_that_is_too_far_away_to_matter_cannot_overflow_the_clock() {
        let args = parse_args(&strings(&[
            "--dir",
            "/d",
            "--ms",
            "18446744073709551615",
            "--pid",
            "9",
        ]))
        .unwrap();
        assert_eq!(args.deadline, Duration::from_millis(MAX_DEADLINE_MS));
        // Adding it to the current time is what the waiter does next.
        assert!(Instant::now().checked_add(args.deadline).is_some());
    }

    #[test]
    fn missing_malformed_and_unknown_arguments_are_refused() {
        for bad in [
            vec![],
            vec!["--dir", "/d", "--ms", "1"],
            vec!["--dir", "/d", "--ms", "x", "--pid", "9"],
            vec!["--dir", "/d", "--ms", "1", "--pid", "0"],
            vec!["--dir", "/d", "--ms", "1", "--pid", "1"],
            vec!["--dir", "/d", "--ms", "1", "--pid", "-5"],
            vec!["--dir", "/d", "--ms", "1", "--pid"],
            vec!["--dir", "/d", "--ms", "1", "--pid", "9", "--extra", "1"],
        ] {
            assert!(parse_args(&strings(&bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_notice_names_the_job_and_how_to_follow_it() {
        let spec = Spec {
            session_id: "sess".to_string(),
            job_id: "bg-0123abcd".to_string(),
            command: "make".to_string(),
            cwd: "/work".to_string(),
            started_at_ms: 1,
        };
        let text = notice(
            &spec,
            4321,
            Path::new("/state/cursor-bg/sess/bg-0123abcd"),
            Duration::from_millis(45_000),
        );
        assert_eq!(
            text,
            "[AskHuman handback] The command is still running after 45s. It was NOT moved to \
             Cursor's background registry; it continues as AskHuman job bg-0123abcd (pid 4321).\n\
             Output so far is shown above; it keeps being written to \
             /state/cursor-bg/sess/bg-0123abcd/stdout.log and \
             /state/cursor-bg/sess/bg-0123abcd/stderr.log.\n\
             Next: AskHuman __bg wait bg-0123abcd  (default 10s, --timeout up to 30m)  |  \
             AskHuman __bg status bg-0123abcd  |  AskHuman __bg stop bg-0123abcd\n"
        );
    }

    #[test]
    fn a_process_in_a_group_that_is_not_the_waiters_is_not_handed_back() {
        use std::os::unix::process::CommandExt;
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("5")
            .process_group(0)
            .spawn()
            .unwrap();
        assert_eq!(dedicated_group(child.id()), None);
        child.kill().unwrap();
        child.wait().unwrap();
        // A process that does not exist has no group at all.
        assert_eq!(dedicated_group(child.id()), None);
    }

    #[test]
    fn only_a_directory_that_holds_a_job_spec_is_removed() {
        let state = tempfile::TempDir::new().unwrap();
        let job = super::super::job::create_job(state.path(), "sess", "make", "/work").unwrap();
        let other = state.path().join("bg-other");
        std::fs::create_dir(&other).unwrap();
        let not_a_job_name = state.path().join("elsewhere");
        std::fs::create_dir(&not_a_job_name).unwrap();
        std::fs::write(not_a_job_name.join(SPEC_FILE), "{}").unwrap();

        remove_job_dir(&other);
        assert!(other.exists(), "no spec, so it is not a job directory");
        remove_job_dir(&not_a_job_name);
        assert!(not_a_job_name.exists(), "the name is not a job id");
        remove_job_dir(&job.dir);
        assert!(!job.dir.exists());
    }
}
