//! How a handed-back job appears in the `__bg` registry (spec §5.5): the registration the waiter
//! writes when it gives the job up, and the readers `status`, `wait`, `stop` and `list` use for
//! its two output files and its plain-text exit status.

use super::super::{
    atomic_write_bytes, atomic_write_json, now_ms, process_start_signature, JobExit, JobMeta,
    META_FILE,
};
use super::job::{Spec, EXIT_STATUS_FILE};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::UNIX_EPOCH;

/// Present in a job directory exactly when the job was handed back. It is written before
/// `meta.json`, so anything that can see the job can also see how to read it.
pub(crate) const MARKER_FILE: &str = "handback.json";
/// Read cursors into `stdout.log` and `stderr.log` (the merged `cursor.offset` is for `output.log`).
pub(crate) const STDOUT_CURSOR_FILE: &str = "cursor.stdout.offset";
pub(crate) const STDERR_CURSOR_FILE: &str = "cursor.stderr.offset";

#[derive(Debug, Serialize, Deserialize)]
struct Marker {
    handed_back_at_ms: u64,
    waiter_pid: u32,
}

/// Whether `job_dir` holds a handed-back job (two output files, a plain-text exit status) rather
/// than a job started with `__bg start` (one merged `output.log`, an `exit.json`).
pub(crate) fn is_handback_job(job_dir: &Path) -> bool {
    job_dir.join(MARKER_FILE).is_file()
}

/// The status the subshell's `EXIT` trap left behind, if it has.
pub(crate) fn read_exit_code(job_dir: &Path) -> Option<i32> {
    let text = std::fs::read_to_string(job_dir.join(EXIT_STATUS_FILE)).ok()?;
    text.trim().parse::<i32>().ok().filter(|code| *code >= 0)
}

/// [`read_exit_code`] in the shape the rest of `__bg` uses.
pub(crate) fn read_exit(job_dir: &Path) -> Option<JobExit> {
    let exit_code = read_exit_code(job_dir)?;
    let ended_at_ms = std::fs::metadata(job_dir.join(EXIT_STATUS_FILE))
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or_else(now_ms, |since| since.as_millis() as u64);
    Some(JobExit {
        exit_code: Some(exit_code),
        signal: None,
        ended_at_ms,
        killed_by_harness: false,
    })
}

/// What the waiter knows when it gives a running job up.
pub(crate) struct Handoff<'a> {
    pub spec: &'a Spec,
    /// The subshell that runs the original command.
    pub pid: u32,
    /// The process group of the whole Cursor call.
    pub pgid: u32,
    /// How much of each log has already been shown to the agent.
    pub stdout_forwarded: u64,
    pub stderr_forwarded: u64,
}

/// Registers the job with `__bg`. The registration is complete when `meta.json` exists, so that is
/// written last; a failure leaves nothing behind.
pub(crate) fn register(job_dir: &Path, handoff: &Handoff<'_>) -> std::io::Result<()> {
    let result = (|| {
        atomic_write_json(
            &job_dir.join(MARKER_FILE),
            &Marker {
                handed_back_at_ms: now_ms(),
                waiter_pid: std::process::id(),
            },
        )?;
        atomic_write_bytes(
            &job_dir.join(STDOUT_CURSOR_FILE),
            handoff.stdout_forwarded.to_string().as_bytes(),
        )?;
        atomic_write_bytes(
            &job_dir.join(STDERR_CURSOR_FILE),
            handoff.stderr_forwarded.to_string().as_bytes(),
        )?;
        let meta = JobMeta {
            job_id: handoff.spec.job_id.clone(),
            session_id: handoff.spec.session_id.clone(),
            label: None,
            command: handoff.spec.command.clone(),
            cwd: handoff.spec.cwd.clone(),
            pid: handoff.pid,
            pgid: handoff.pgid,
            process_start_sig: process_start_signature(handoff.pid),
            started_at_ms: handoff.spec.started_at_ms,
        };
        atomic_write_json(&job_dir.join(META_FILE), &meta)
    })();
    if result.is_err() {
        unregister(job_dir);
    }
    result
}

/// Takes the registration back; `meta.json` goes first so the job stops being visible at once.
pub(crate) fn unregister(job_dir: &Path) {
    for name in [
        META_FILE,
        MARKER_FILE,
        STDOUT_CURSOR_FILE,
        STDERR_CURSOR_FILE,
    ] {
        let _ = std::fs::remove_file(job_dir.join(name));
    }
}

#[cfg(test)]
mod tests {
    use super::super::job::create_job;
    use super::*;

    fn spec_of(dir: &Path) -> Spec {
        super::super::super::read_json(&dir.join(super::super::job::SPEC_FILE)).unwrap()
    }

    #[test]
    fn a_job_directory_is_a_handback_job_only_after_registration() {
        let state = tempfile::TempDir::new().unwrap();
        let job = create_job(state.path(), "sess", "make", "/work").unwrap();
        assert!(!is_handback_job(&job.dir));
        let spec = spec_of(&job.dir);
        let handoff = Handoff {
            spec: &spec,
            pid: std::process::id(),
            pgid: 1234,
            stdout_forwarded: 11,
            stderr_forwarded: 7,
        };
        register(&job.dir, &handoff).unwrap();
        assert!(is_handback_job(&job.dir));

        let meta: JobMeta = super::super::super::read_json(&job.dir.join(META_FILE)).unwrap();
        assert_eq!(meta.job_id, job.job_id);
        assert_eq!(meta.session_id, "sess");
        assert_eq!(meta.command, "make");
        assert_eq!(meta.cwd, "/work");
        assert_eq!(meta.pid, std::process::id());
        assert_eq!(meta.pgid, 1234);
        assert_eq!(meta.started_at_ms, spec.started_at_ms);
        assert!(!meta.process_start_sig.is_empty());
        assert_eq!(
            std::fs::read_to_string(job.dir.join(STDOUT_CURSOR_FILE)).unwrap(),
            "11"
        );
        assert_eq!(
            std::fs::read_to_string(job.dir.join(STDERR_CURSOR_FILE)).unwrap(),
            "7"
        );
    }

    #[test]
    fn taking_the_registration_back_leaves_the_job_unregistered() {
        let state = tempfile::TempDir::new().unwrap();
        let job = create_job(state.path(), "sess", "make", "/work").unwrap();
        let spec = spec_of(&job.dir);
        let handoff = Handoff {
            spec: &spec,
            pid: std::process::id(),
            pgid: 1234,
            stdout_forwarded: 0,
            stderr_forwarded: 0,
        };
        register(&job.dir, &handoff).unwrap();
        unregister(&job.dir);
        for name in [
            META_FILE,
            MARKER_FILE,
            STDOUT_CURSOR_FILE,
            STDERR_CURSOR_FILE,
        ] {
            assert!(!job.dir.join(name).exists(), "{name}");
        }
        // The files the job itself writes are not touched.
        assert!(job.dir.join(super::super::job::STDOUT_LOG).exists());
    }

    #[test]
    fn a_registration_that_fails_midway_leaves_nothing_behind() {
        let state = tempfile::TempDir::new().unwrap();
        let job = create_job(state.path(), "sess", "make", "/work").unwrap();
        let spec = spec_of(&job.dir);
        // `meta.json` is a directory, so the last step cannot succeed.
        std::fs::create_dir(job.dir.join(META_FILE)).unwrap();
        let handoff = Handoff {
            spec: &spec,
            pid: std::process::id(),
            pgid: 1,
            stdout_forwarded: 0,
            stderr_forwarded: 0,
        };
        assert!(register(&job.dir, &handoff).is_err());
        assert!(!is_handback_job(&job.dir));
        assert!(!job.dir.join(STDOUT_CURSOR_FILE).exists());
    }

    #[test]
    fn the_exit_status_is_the_plain_integer_the_trap_wrote() {
        let state = tempfile::TempDir::new().unwrap();
        let job = create_job(state.path(), "sess", "make", "/work").unwrap();
        assert_eq!(read_exit_code(&job.dir), None);
        assert!(read_exit(&job.dir).is_none());

        let path = job.dir.join(EXIT_STATUS_FILE);
        for (text, expected) in [
            ("0\n", Some(0)),
            ("7\n", Some(7)),
            ("143", Some(143)),
            ("", None),
            ("-1\n", None),
            ("seven\n", None),
        ] {
            std::fs::write(&path, text).unwrap();
            assert_eq!(read_exit_code(&job.dir), expected, "{text:?}");
        }
        std::fs::write(&path, "42\n").unwrap();
        let exit = read_exit(&job.dir).unwrap();
        assert_eq!(exit.exit_code, Some(42));
        assert_eq!(exit.signal, None);
        assert!(!exit.killed_by_harness);
        assert!(exit.ended_at_ms > 0);
    }
}
