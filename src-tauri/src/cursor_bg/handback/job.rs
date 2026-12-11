//! The directory of a handback job (spec §5.5).
//!
//! It lives in the `__bg` session layout, `<state>/cursor-bg/<session>/<job>/`, and is created by
//! the `preToolUse` hook before the rewrite is sent, so everything the rewritten command touches
//! already exists when it runs:
//!
//! | file | written by | content |
//! |---|---|---|
//! | `spec.json` | the hook | what the waiter needs to register the job |
//! | `stdout.log`, `stderr.log` | the forked subshell | the two output streams, appended |
//! | `exit` | the subshell's `EXIT` trap | the exit status, as plain text |
//! | `handback.json`, `meta.json` | the waiter, at handback | registers the job with `__bg` |
//! | `cursor.stdout.offset`, `cursor.stderr.offset` | `__bg status` / `wait` | read cursors |

use super::super::{atomic_write_json, bg_job_dir, ensure_private_dir, generate_job_id, now_ms};
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};

pub(crate) const SPEC_FILE: &str = "spec.json";
pub(crate) const STDOUT_LOG: &str = "stdout.log";
pub(crate) const STDERR_LOG: &str = "stderr.log";
/// The exit status the subshell's `EXIT` trap writes (a plain integer).
pub(crate) const EXIT_STATUS_FILE: &str = "exit";

/// What the hook records for the waiter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Spec {
    pub session_id: String,
    pub job_id: String,
    /// The command exactly as the agent wrote it (not the rewritten text).
    pub command: String,
    pub cwd: String,
    pub started_at_ms: u64,
}

// The hook that creates job directories is not wired up yet; until it is, only the tests do.

/// A freshly created job directory.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct NewJob {
    pub dir: PathBuf,
    pub job_id: String,
}

/// Creates the directory of a new job: private (`0700`), with both logs present and empty (`0600`)
/// and `spec.json` written.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn create_job(
    base_state_dir: &Path,
    session_id: &str,
    command: &str,
    cwd: &str,
) -> std::io::Result<NewJob> {
    let job_id = generate_job_id();
    let dir = bg_job_dir(base_state_dir, session_id, &job_id);
    ensure_private_dir(&dir)?;
    for name in [STDOUT_LOG, STDERR_LOG] {
        create_private_file(&dir.join(name))?;
    }
    let spec = Spec {
        session_id: session_id.to_string(),
        job_id: job_id.clone(),
        command: command.to_string(),
        cwd: cwd.to_string(),
        started_at_ms: now_ms(),
    };
    atomic_write_json(&dir.join(SPEC_FILE), &spec)?;
    Ok(NewJob { dir, job_id })
}

/// The spec the hook wrote, if the directory has a readable one.
pub(crate) fn read_spec(job_dir: &Path) -> Option<Spec> {
    super::super::read_json(&job_dir.join(SPEC_FILE))
}

#[cfg_attr(not(test), allow(dead_code))]
fn create_private_file(path: &Path) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_job_has_private_empty_logs_and_a_spec() {
        let state = tempfile::TempDir::new().unwrap();
        let job = create_job(state.path(), "sess-1", "cargo test", "/work").unwrap();
        assert!(job.job_id.starts_with("bg-"));
        assert_eq!(job.dir, bg_job_dir(state.path(), "sess-1", &job.job_id));
        for name in [STDOUT_LOG, STDERR_LOG] {
            assert_eq!(std::fs::metadata(job.dir.join(name)).unwrap().len(), 0);
        }
        let spec: Spec = super::super::super::read_json(&job.dir.join(SPEC_FILE)).unwrap();
        assert_eq!(spec.session_id, "sess-1");
        assert_eq!(spec.job_id, job.job_id);
        assert_eq!(spec.command, "cargo test");
        assert_eq!(spec.cwd, "/work");
        assert!(spec.started_at_ms > 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode =
                |path: PathBuf| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(job.dir.clone()), 0o700);
            assert_eq!(mode(job.dir.join(STDOUT_LOG)), 0o600);
            assert_eq!(mode(job.dir.join(STDERR_LOG)), 0o600);
        }
    }

    #[test]
    fn two_jobs_never_share_a_directory() {
        let state = tempfile::TempDir::new().unwrap();
        let a = create_job(state.path(), "sess-1", "a", "/").unwrap();
        let b = create_job(state.path(), "sess-1", "b", "/").unwrap();
        assert_ne!(a.dir, b.dir);
    }

    #[test]
    fn a_session_id_that_is_not_a_safe_path_component_stays_inside_the_state_directory() {
        let state = tempfile::TempDir::new().unwrap();
        let job = create_job(state.path(), "../../escape", "a", "/").unwrap();
        assert!(job.dir.starts_with(state.path()), "{}", job.dir.display());
        let spec: Spec = super::super::super::read_json(&job.dir.join(SPEC_FILE)).unwrap();
        assert_eq!(spec.session_id, "../../escape");
    }
}
