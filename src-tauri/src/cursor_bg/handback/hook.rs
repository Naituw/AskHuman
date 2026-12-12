//! The `preToolUse` side of the handback (spec §5.1): decides whether a Cursor `Shell` call is
//! taken over and, if it is, prepares its job directory and renders the rewritten command.
//!
//! Short calls and commands that must stay in the original shell can receive a timeout-only
//! update. This never splits a compound command or starts another job.

use super::classify::{classify, Impurity, Verdict};
use super::job::create_job;
use super::rewrite::{render, Params};
use serde_json::{json, Value};
use std::path::Path;

const MIN_TAKEOVER_TIMEOUT_MS: u64 = 10_000;
const MIN_FOREGROUND_WAIT_MS: u64 = 20_000;
const MAX_EXTRA_WAIT_MS: u64 = 30 * 60 * 1_000;

/// Cursor's own timeout for a rewritten call is this much later than the waiter's, so that
/// Cursor's timer is a fail-safe for a waiter that never returns rather than a race with it
/// (spec §4.2).
const FAIL_SAFE_MARGIN_MS: u64 = 15_000;

/// One `Shell` call as `preToolUse` reports it.
pub(crate) struct Call<'a> {
    pub command: &'a str,
    /// `tool_input.timeout`, in milliseconds. Absent for a native background shell.
    pub timeout_ms: Option<f64>,
    pub cwd: Option<&'a str>,
}

/// What the hook needs from its surroundings.
pub(crate) struct Surroundings<'a> {
    /// Where job directories live (`paths::state_dir()`).
    pub state_dir: &'a Path,
    pub session_id: &'a str,
    /// The AskHuman executable that runs the waiter.
    pub exe: &'a Path,
}

/// What the hook does with a call.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    /// The call is outside this hook's scope.
    Ignore,
    /// Keep the original command and adjust only Cursor's foreground wait.
    TimeoutOnly(u64),
    /// A candidate that is left alone, and why. The label is fixed text, safe to log.
    Skip(&'static str),
    /// Run `command` instead, and let Cursor wait `timeout_ms` for it.
    Rewrite {
        command: String,
        timeout_ms: u64,
        job_id: String,
    },
}

/// A timeout-only decision never creates a job. A native background request or interactive
/// AskHuman call has its own handler. Unparseable input stays untouched.
pub(super) fn timeout_only_ms(verdict: &Verdict, ms: u64) -> Option<u64> {
    match verdict {
        Verdict::Pure(_) if ms > MIN_TAKEOVER_TIMEOUT_MS => None,
        Verdict::Impure(
            Impurity::RunsAskHuman
            | Impurity::Empty
            | Impurity::TooLarge
            | Impurity::SyntaxError
            | Impurity::Background,
        ) => None,
        _ if ms <= MIN_FOREGROUND_WAIT_MS => Some(MIN_FOREGROUND_WAIT_MS),
        _ => Some(ms.saturating_add(ms.min(MAX_EXTRA_WAIT_MS))),
    }
}

pub(crate) fn decide(call: &Call<'_>, around: &Surroundings<'_>) -> Decision {
    if !cfg!(target_os = "macos") {
        return Decision::Ignore;
    }
    let Some(declared) = call.timeout_ms.filter(|ms| ms.is_finite() && *ms > 0.0) else {
        return Decision::Ignore;
    };
    let deadline_ms = declared as u64;
    let verdict = classify(call.command);
    if let Some(timeout_ms) = timeout_only_ms(&verdict, deadline_ms) {
        return if timeout_ms == deadline_ms {
            Decision::Ignore
        } else {
            Decision::TimeoutOnly(timeout_ms)
        };
    }
    let plan = match verdict {
        Verdict::Pure(plan) => plan,
        Verdict::Impure(Impurity::RunsAskHuman) => return Decision::Ignore,
        Verdict::Impure(why) => return Decision::Skip(why.category()),
    };
    let Some(exe) = around.exe.to_str() else {
        return Decision::Skip("executable_path");
    };
    let Ok(job) = create_job(
        around.state_dir,
        around.session_id,
        call.command,
        call.cwd.unwrap_or(""),
    ) else {
        return Decision::Skip("job_directory");
    };
    let rendered = job.dir.to_str().and_then(|job_dir| {
        render(
            &plan,
            &Params {
                exe,
                job_dir,
                deadline_ms,
            },
        )
    });
    match rendered {
        Some(command) => Decision::Rewrite {
            command,
            timeout_ms: deadline_ms.saturating_add(FAIL_SAFE_MARGIN_MS),
            job_id: job.job_id,
        },
        None => {
            // The command will run as it is, so nothing will ever use the directory.
            let _ = std::fs::remove_dir_all(&job.dir);
            Decision::Skip("render")
        }
    }
}

/// The hook's answer for `call`: the object to print, or `None` to print nothing.
pub(crate) fn answer(call: &Call<'_>, around: &Surroundings<'_>) -> Option<Value> {
    match decide(call, around) {
        Decision::Ignore => None,
        Decision::TimeoutOnly(timeout_ms) => {
            audit(
                around.session_id,
                "extended",
                &format!("timeout_ms={timeout_ms}"),
            );
            Some(json!({"updated_input": {"timeout": timeout_ms}}))
        }
        Decision::Skip(reason) => {
            audit(around.session_id, "skipped", reason);
            None
        }
        Decision::Rewrite {
            command,
            timeout_ms,
            job_id,
        } => {
            audit(
                around.session_id,
                "rewritten",
                &format!("job={job_id} timeout_ms={timeout_ms}"),
            );
            Some(json!({"updated_input": {"command": command, "timeout": timeout_ms}}))
        }
    }
}

/// One line in the daemon log per decision about a candidate: what was decided and why, never any
/// of the command.
fn audit(session_id: &str, action: &'static str, reason: &str) {
    crate::daemon::lifecycle::log_guard_audit(crate::daemon::lifecycle::GuardAudit {
        component: "handback",
        action,
        reason,
        tool: Some("Shell"),
        agent: Some("cursor"),
        thread_source: None,
        session_id: Some(session_id),
        thread_id: None,
        turn_id: None,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Fixture {
        state: tempfile::TempDir,
        exe: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                state: tempfile::TempDir::new().unwrap(),
                exe: PathBuf::from("/Applications/AskHuman.app/Contents/MacOS/AskHuman"),
            }
        }

        fn around(&self) -> Surroundings<'_> {
            Surroundings {
                state_dir: self.state.path(),
                session_id: "sess-1",
                exe: &self.exe,
            }
        }

        fn decide(&self, command: &str, timeout_ms: Option<f64>) -> Decision {
            decide(
                &Call {
                    command,
                    timeout_ms,
                    cwd: Some("/work"),
                },
                &self.around(),
            )
        }

        /// Every file and directory the hook has created under the state directory.
        fn leftovers(&self) -> Vec<PathBuf> {
            fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
                for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                    let path = entry.path();
                    found.push(path.clone());
                    if path.is_dir() {
                        walk(&path, found);
                    }
                }
            }
            let mut found = Vec::new();
            walk(self.state.path(), &mut found);
            found
        }
    }

    #[cfg(target_os = "macos")]
    mod macos {
        use super::*;
        use crate::cursor_bg::handback::job::{read_spec, STDERR_LOG, STDOUT_LOG};

        #[test]
        fn a_pure_command_with_a_long_timeout_is_rewritten() {
            let fixture = Fixture::new();
            let decision =
                fixture.decide("cd /work && cargo test 2>&1 | tail -n 5", Some(45_000.0));
            let Decision::Rewrite {
                command,
                timeout_ms,
                job_id,
            } = decision
            else {
                panic!("expected a rewrite, got {decision:?}");
            };
            assert_eq!(timeout_ms, 60_000);
            assert!(command.starts_with("cd /work && if [[ "), "{command}");
            assert_eq!(command.matches("cargo test 2>&1 | tail -n 5").count(), 2);
            assert!(command.contains(
                "'/Applications/AskHuman.app/Contents/MacOS/AskHuman' __bg handback await"
            ));
            assert!(command.contains("--ms 45000 "), "{command}");
            assert!(command.contains(&job_id), "{command}");

            // What the waiter will look for exists, and says what the agent wrote.
            let dir = fixture
                .leftovers()
                .into_iter()
                .find(|path| path.ends_with(&job_id))
                .expect("the job directory");
            assert!(dir.join(STDOUT_LOG).is_file() && dir.join(STDERR_LOG).is_file());
            let spec = read_spec(&dir).expect("the spec");
            assert_eq!(spec.command, "cd /work && cargo test 2>&1 | tail -n 5");
            assert_eq!(spec.cwd, "/work");
            assert_eq!(spec.session_id, "sess-1");
            assert_eq!(spec.job_id, job_id);
        }

        #[test]
        fn cursors_timeout_is_the_waiters_plus_the_fail_safe_margin() {
            let fixture = Fixture::new();
            for (declared, deadline, expected) in [
                (10_001.0, 10_001, 25_001),
                (15_000.0, 15_000, 30_000),
                (20_000.0, 20_000, 35_000),
                (30_000.0, 30_000, 45_000),
                (30_001.0, 30_001, 45_001),
                (45_000.9, 45_000, 60_000),
                (900_000.0, 900_000, 915_000),
                (86_400_000.0, 86_400_000, 86_415_000),
                (1e30, u64::MAX, u64::MAX),
            ] {
                let Decision::Rewrite {
                    command,
                    timeout_ms,
                    ..
                } = fixture.decide("make", Some(declared))
                else {
                    panic!("expected a rewrite for {declared}");
                };
                assert_eq!(timeout_ms, expected, "{declared}");
                assert!(command.contains(&format!("--ms {deadline} ")), "{declared}");
            }
        }

        #[test]
        fn native_background_and_invalid_timeouts_are_ignored() {
            let fixture = Fixture::new();
            for timeout in [
                None,
                Some(0.0),
                Some(-1.0),
                Some(f64::NAN),
                Some(f64::INFINITY),
            ] {
                assert_eq!(
                    fixture.decide("make", timeout),
                    Decision::Ignore,
                    "{timeout:?}"
                );
            }
            assert!(fixture.leftovers().is_empty());
        }

        #[test]
        fn a_command_that_runs_askhuman_is_ignored_without_a_trace() {
            let fixture = Fixture::new();
            for command in [
                "AskHuman 'ready to ship?'",
                "AskHuman __bg status bg-1234abcd; AskHuman ask ok",
                "cd /work && /usr/local/bin/askhuman --whats-next",
                "env FOO=1 nohup AskHuman ask",
                "bash -c 'AskHuman ask'",
            ] {
                assert_eq!(
                    fixture.decide(command, Some(86_400_000.0)),
                    Decision::Ignore,
                    "{command}"
                );
            }
            assert!(fixture.leftovers().is_empty());
        }

        #[test]
        fn short_and_stateful_calls_only_change_the_timeout_without_creating_a_job() {
            let fixture = Fixture::new();
            for (command, ms, expected) in [
                ("pwd", 1, 20_000),
                ("make", 3_000, 20_000),
                ("sleep 1", 9_999, 20_000),
                ("cd /work && make", 10_000, 20_000),
                (
                    "cd /work && check | head -2 && AskHuman __bg start -- build",
                    3_000,
                    20_000,
                ),
                (
                    "cd src && export PATH=/bin && fmt && AskHuman __bg start -- test",
                    8_000,
                    20_000,
                ),
                (
                    "check | head -3; AskHuman __bg start -- build | tail -3",
                    15_000,
                    20_000,
                ),
                ("AskHuman __bg wait bg-1234abcd", 19_999, 20_000),
                ("AskHuman __bg start -- make", 20_001, 40_002),
                ("cd /a && one; cd /b && two; sleep 40", 30_000, 60_000),
                ("source .env && make", 120_000, 240_000),
                ("export CI=1; make", 600_000, 1_200_000),
                ("repeat 3 make", 1_799_999, 3_599_998),
                ("$BUILD_TOOL --all", 1_800_000, 3_600_000),
                ("export CI=1; make", 1_800_001, 3_600_001),
                ("AskHuman __bg start -- make", 3_600_000, 5_400_000),
            ] {
                let call = Call {
                    command,
                    timeout_ms: Some(ms as f64),
                    cwd: None,
                };
                assert_eq!(
                    answer(&call, &fixture.around()),
                    Some(json!({"updated_input": {"timeout": expected}})),
                    "{command} at {ms}ms"
                );
            }
            assert!(fixture.leftovers().is_empty());
        }

        #[test]
        fn malformed_and_background_commands_are_left_alone() {
            let fixture = Fixture::new();
            for (command, label) in [
                ("make &", "background"),
                ("make (", "syntax_error"),
                ("", "empty"),
            ] {
                assert_eq!(
                    fixture.decide(command, Some(120_000.0)),
                    Decision::Skip(label)
                );
            }
            assert!(fixture.leftovers().is_empty());
        }

        #[test]
        fn a_state_directory_that_cannot_be_used_leaves_the_call_alone() {
            let fixture = Fixture::new();
            let blocker = fixture.state.path().join("not-a-directory");
            std::fs::write(&blocker, "").unwrap();
            let decision = decide(
                &Call {
                    command: "make",
                    timeout_ms: Some(45_000.0),
                    cwd: None,
                },
                &Surroundings {
                    state_dir: &blocker,
                    session_id: "sess-1",
                    exe: &fixture.exe,
                },
            );
            assert_eq!(decision, Decision::Skip("job_directory"));
        }

        #[test]
        fn a_text_that_cannot_be_rendered_leaves_no_job_directory_behind() {
            let mut fixture = Fixture::new();
            // A control character in the path would move the command off its first line.
            fixture.exe = PathBuf::from("/opt/ask\nhuman/AskHuman");
            assert_eq!(
                fixture.decide("make", Some(45_000.0)),
                Decision::Skip("render")
            );
            assert!(
                !fixture.leftovers().iter().any(|path| path
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("bg-"))),
                "{:?}",
                fixture.leftovers()
            );
        }

        #[test]
        fn an_executable_path_that_is_not_text_leaves_the_call_alone() {
            use std::os::unix::ffi::OsStrExt;
            let mut fixture = Fixture::new();
            fixture.exe = PathBuf::from(std::ffi::OsStr::from_bytes(b"/opt/\xff/AskHuman"));
            assert_eq!(
                fixture.decide("make", Some(45_000.0)),
                Decision::Skip("executable_path")
            );
            assert!(fixture.leftovers().is_empty());
        }

        #[test]
        fn the_answer_is_the_updated_input_with_exactly_a_command_and_a_timeout() {
            let fixture = Fixture::new();
            let answer = answer(
                &Call {
                    command: "make test",
                    timeout_ms: Some(45_000.0),
                    cwd: None,
                },
                &fixture.around(),
            )
            .expect("an answer");
            let updated = answer["updated_input"].as_object().expect("updated_input");
            assert_eq!(updated.len(), 2, "{answer}");
            assert!(updated["command"].as_str().unwrap().contains("make test"));
            assert_eq!(updated["timeout"], 60_000);
            assert_eq!(answer.as_object().unwrap().len(), 1);
        }

        #[test]
        fn nothing_is_printed_for_a_call_that_is_left_alone() {
            let fixture = Fixture::new();
            let around = fixture.around();
            for (command, timeout_ms) in [
                ("make", None),
                ("export A=1; make", Some(20_000.0)),
                ("AskHuman __bg start -- make", Some(20_000.0)),
                ("AskHuman ask", Some(3_000.0)),
                ("AskHuman ask", Some(86_400_000.0)),
            ] {
                let call = Call {
                    command,
                    timeout_ms,
                    cwd: None,
                };
                assert_eq!(answer(&call, &around), None, "{command}");
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn nothing_is_taken_over_off_macos() {
        let fixture = Fixture::new();
        assert_eq!(fixture.decide("make", Some(45_000.0)), Decision::Ignore);
        assert!(fixture.leftovers().is_empty());
    }
}
