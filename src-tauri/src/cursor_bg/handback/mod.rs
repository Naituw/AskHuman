//! Transparent timeout handback for long foreground Cursor `Shell` commands.
//!
//! Cursor adopts a foreground `Shell` call into its own background registry once it outlives its
//! `block_until_ms`, and starts a billed wake-up turn when the adopted command exits. This module
//! keeps such a call out of that registry: a `preToolUse` hook rewrites the command so that the
//! original runs, unchanged, in a forked subshell of Cursor's own zsh, and `AskHuman __bg handback
//! await` waits for it in the foreground. At the declared deadline the still-running job is handed
//! back to the `__bg` registry, so the call itself ends normally and nothing is adopted.
//!
//! Spec and decisions: `docs/specs/cursor-foreground-shell-handback.md`.

pub(crate) mod classify;

use classify::{Impurity, Verdict};
use std::io::Read;

/// `AskHuman __bg handback <subcommand> ...` (`args` are the arguments after `handback`).
///
/// The subcommands are internal: `explain` shows why a command is or is not rewritten.
pub(super) fn run(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("explain") => explain(&args[1..]),
        Some(other) => {
            eprintln!("unknown __bg handback subcommand: {other}");
            2
        }
        None => {
            eprintln!("usage: AskHuman __bg handback explain (--stdin | <command>)");
            2
        }
    }
}

/// `explain (--stdin | <command>)`: prints whether the command would be rewritten and how it would
/// be split, or the reason it would be left alone.
fn explain(args: &[String]) -> i32 {
    let command = match args {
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
            eprintln!("usage: AskHuman __bg handback explain (--stdin | <command>)");
            return 2;
        }
    };
    print!("{}", explain_text(&command));
    0
}

/// The report `explain` prints for `command`.
fn explain_text(command: &str) -> String {
    match classify::classify(command) {
        Verdict::Pure(plan) => format!(
            "verdict: pure\nprefix: {:?}\nbody: {:?}\nguarded_names: {}\n",
            plan.prefix,
            plan.body,
            plan.command_names.join(" ")
        ),
        Verdict::Impure(why) => {
            let mut text = format!("verdict: impure\nreason: {why}\n");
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

    #[test]
    fn explain_reports_the_split_of_a_pure_command() {
        assert_eq!(
            explain_text("cd /x && cargo test | tail"),
            "verdict: pure\nprefix: \"cd /x && \"\nbody: \"cargo test | tail\"\nguarded_names: cargo tail\n"
        );
    }

    #[test]
    fn explain_reports_why_a_command_is_left_alone() {
        assert_eq!(
            explain_text("source env.sh && run"),
            "verdict: impure\nreason: `source` changes the state of the shell that runs it\n"
        );
        assert!(explain_text("echo \"x").contains("hint:"));
    }
}
