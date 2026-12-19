//! Foreground timeout extensions and transparent handback for Cursor `Shell` commands.
//!
//! Cursor adopts a foreground `Shell` call into its own background registry once it outlives its
//! `block_until_ms`, and starts a billed wake-up turn when the adopted command exits. This module
//! keeps such a call out of that registry: a `preToolUse` hook rewrites the command so that the
//! original runs, unchanged, in a forked subshell of Cursor's own zsh, and `AskHuman __bg handback
//! await` waits for it in the foreground. At the declared deadline the still-running job is handed
//! back to the `__bg` registry, so the call itself ends normally and nothing is adopted.
//!
//! Spec and decisions: `docs/specs/cursor-foreground-shell-handback.md`.

// The waiter and its event source exist on macOS only (the rewrite is only ever sent there), so
// what only they use is unused elsewhere.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

pub(crate) mod classify;
pub(crate) mod hook;
pub(crate) mod job;
#[cfg(target_os = "macos")]
mod kq;
#[cfg(all(test, target_os = "macos"))]
mod lab;
pub(crate) mod registry;
pub(crate) mod rewrite;
#[cfg(all(test, target_os = "macos"))]
mod testkit;
#[cfg(target_os = "macos")]
mod waiter;

use classify::{Impurity, Verdict};
use std::io::Read;

/// `AskHuman __bg handback <subcommand> ...` (`args` are the arguments after `handback`).
///
/// The subcommands are internal: `await` is the foreground half of a rewritten command and
/// `explain` shows why a command is or is not rewritten.
pub(super) fn run(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("await") => run_await(&args[1..]),
        Some("explain") => explain(&args[1..]),
        Some(other) => {
            eprintln!("unknown __bg handback subcommand: {other}");
            2
        }
        None => {
            eprintln!("{EXPLAIN_USAGE}");
            2
        }
    }
}

/// `handback await` (`args` are the arguments after `await`): waits for a forked job, forwarding
/// its output, and returns the exit status of the whole rewritten command.
#[cfg(target_os = "macos")]
pub(crate) fn run_await(args: &[String]) -> i32 {
    waiter::run(args)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn run_await(_args: &[String]) -> i32 {
    eprintln!("AskHuman __bg handback await is only available on macOS");
    1
}

const EXPLAIN_USAGE: &str =
    "usage: AskHuman __bg handback explain [--ms <deadline>] (--stdin | <command>)";

/// The deadline `explain` shows when `--ms` is not given.
const EXPLAIN_DEFAULT_MS: u64 = 45_000;

/// `explain [--ms <deadline>] (--stdin | <command>)`: prints whether the command would be rewritten
/// and how it would be split, with the text a rewrite would send, or the reason it would be left
/// alone.
fn explain(args: &[String]) -> i32 {
    let mut deadline_ms = EXPLAIN_DEFAULT_MS;
    let mut rest = args;
    if let [flag, value, tail @ ..] = rest {
        if flag == "--ms" {
            let Ok(parsed) = value.parse::<u64>() else {
                eprintln!("invalid --ms value: {value}\n{EXPLAIN_USAGE}");
                return 2;
            };
            deadline_ms = parsed;
            rest = tail;
        }
    }
    let command = match rest {
        [flag] if flag == "--stdin" => {
            let mut text = String::new();
            if let Err(err) = std::io::stdin().read_to_string(&mut text) {
                eprintln!("failed to read the command from stdin: {err}");
                return 1;
            }
            text
        }
        [command] => command.clone(),
        _ => {
            eprintln!("{EXPLAIN_USAGE}");
            return 2;
        }
    };
    let exe = std::env::current_exe()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "AskHuman".to_string());
    let params = rewrite::Params {
        exe: &exe,
        job_dir: "<job-dir>",
        deadline_ms,
    };
    print!("{}", explain_text(&command, &params));
    0
}

/// The report `explain` prints for `command`.
fn explain_text(command: &str, params: &rewrite::Params<'_>) -> String {
    if params.deadline_ms == 0 {
        return "rewrite: none (native background request)\n".to_string();
    }
    let verdict = classify::classify(command);
    let timeout = hook::timeout_only_ms(&verdict, params.deadline_ms, command);
    match verdict {
        Verdict::Pure(plan) => {
            let mut text = format!(
                "verdict: pure\nprefix: {:?}\nbody: {:?}\nguarded_names: {}\n",
                plan.prefix,
                plan.body,
                plan.command_names.join(" ")
            );
            if let Some(ms) = timeout {
                text.push_str(&format!("rewrite: none (timeout only)\ntimeout_ms: {ms}\n"));
                return text;
            }
            match rewrite::render(&plan, params) {
                Some(rewritten) => text.push_str(&format!("rewrite:\n{rewritten}\n")),
                None => text.push_str("rewrite: none (the rewritten text is not safe to send)\n"),
            }
            text
        }
        Verdict::Impure(why) => {
            let mut text = format!("verdict: impure\nreason: {why}\n");
            if let Some(ms) = timeout {
                text.push_str(&format!("timeout_ms: {ms}\n"));
            }
            if why == Impurity::SyntaxError {
                text.push_str("hint: tree-sitter-bash could not parse the text cleanly\n");
            }
            text
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> rewrite::Params<'static> {
        rewrite::Params {
            exe: "/bin/AskHuman",
            job_dir: "/jobs/bg-1",
            deadline_ms: 45_000,
        }
    }

    #[test]
    fn explain_reports_the_split_and_the_rewrite_of_a_pure_command() {
        let text = explain_text("cd /x && cargo test | tail", &params());
        assert!(
            text.starts_with(
                "verdict: pure\nprefix: \"cd /x && \"\nbody: \"cargo test | tail\"\n\
                 guarded_names: cargo tail\nrewrite:\ncd /x && if [[ -n ${ZSH_VERSION-}"
            ),
            "{text}"
        );
        assert!(text.contains("--ms 45000 --pid $!"), "{text}");
    }

    #[test]
    fn explain_reports_timeout_only_without_suggesting_a_wrapper() {
        let native = rewrite::Params {
            deadline_ms: 0,
            ..params()
        };
        assert!(explain_text("pwd", &native).contains("native background"));
        let short = rewrite::Params {
            deadline_ms: 3_000,
            ..params()
        };
        assert!(explain_text("pwd", &short)
            .ends_with("rewrite: none (timeout only)\ntimeout_ms: 20000\n"));
        assert!(
            explain_text("AskHuman __bg start -- make", &short).ends_with("timeout_ms: 20000\n")
        );
        assert!(
            explain_text("AskHuman __bg wait bg-1 --timeout 120", &short)
                .ends_with("timeout_ms: 135000\n")
        );
        assert!(!explain_text("AskHuman ask ok", &short).contains("timeout_ms"));
    }

    #[test]
    fn explain_reports_why_a_command_is_not_wrapped() {
        assert_eq!(
            explain_text("source env.sh && run", &params()),
            "verdict: impure\nreason: `source` changes the state of the shell that runs it\ntimeout_ms: 90000\n"
        );
        assert!(explain_text("echo \"x", &params()).contains("hint:"));
    }
}
