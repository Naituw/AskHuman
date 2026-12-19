//! The one place that still knows the environment variables that used to name an instance.
//!
//! An instance is named on the command line (`--instance ...`) or pinned by the resolved target
//! (`routing::TARGET_ENV`). The variables below were a second, parallel channel for the same fact,
//! and every reader had to guess whether a leftover value was junk or intent. Nothing reads or
//! writes them any more. One that shows up in a command's environment therefore comes from a
//! person, a script or an Agent that still expects it to choose or isolate an instance, and running
//! the command anyway would silently use the everyday one. So the process refuses once, at the
//! entry point, and names the replacement.
//!
//! This file and the two scripts that prove its refusal against a real process and a real Agent are
//! the only places allowed to spell the names. `scripts/lint-repo-invariants.mjs` enforces that,
//! and reads `RETIRED` below as the single list, so a new name is added here and nowhere else.

use crate::dev_instance::{classify_command, CommandClass};
use std::ffi::OsString;

/// The retired names. The first chose an instance's data directory; the second kept the keychain
/// untouched. Their replacements are `--instance isolated --home <dir>`, which implies both.
pub(crate) const RETIRED: [&str; 2] = ["ASKHUMAN_HOME", "ASKHUMAN_NO_KEYCHAIN"];

/// The retired variables `lookup` reports as set to a non-empty value, in a stable order.
fn present(lookup: impl Fn(&str) -> Option<OsString>) -> Vec<&'static str> {
    RETIRED
        .into_iter()
        .filter(|name| lookup(name).is_some_and(|value| !value.is_empty()))
        .collect()
}

/// The refusal for `argv` (full arguments including the program name), or `None` when the command
/// may run. Help and version output never touch an instance, so a person who is checking how to
/// fix the environment can still read them.
pub fn refusal(argv: &[String], lookup: impl Fn(&str) -> Option<OsString>) -> Option<String> {
    if classify_command(argv) == CommandClass::Meta {
        return None;
    }
    let names = present(lookup);
    if names.is_empty() {
        return None;
    }
    let verb = if names.len() == 1 { "it" } else { "them" };
    let list = names.join(" and ");
    let unset = names.join(" ");
    Some(format!(
        concat!(
            "AskHuman: {list} {be} set, but AskHuman no longer reads {verb}; the command was not run.",
            "\nAn instance is named on the command line, never in the environment.",
            "\n  Use the everyday instance:  unset {unset}   (PowerShell: Remove-Item Env:<NAME>)",
            "\n  Work in a sandbox instead:  AskHuman --instance isolated --home <dir> <command>",
            "\n    A sandbox has its own data directory and never touches the keychain.",
        ),
        list = list,
        be = if names.len() == 1 { "is" } else { "are" },
        verb = verb,
        unset = unset,
    ))
}

/// Entry-point check for the real process: print the refusal and exit with status 1. Status 1, not
/// the blocking status some Agent hooks reserve, so a stale variable never stops an Agent's tool.
pub fn refuse_or_continue() {
    let argv: Vec<String> = std::env::args().collect();
    if let Some(message) = refusal(&argv, |name| std::env::var_os(name)) {
        eprintln!("{message}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn argv(rest: &[&str]) -> Vec<String> {
        std::iter::once("AskHuman")
            .chain(rest.iter().copied())
            .map(str::to_string)
            .collect()
    }

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: HashMap<String, OsString> = pairs
            .iter()
            .map(|(name, value)| ((*name).to_string(), OsString::from(value)))
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn a_clean_environment_runs_everything() {
        for rest in [&["hello?"][..], &["config", "set"], &["daemon", "status"]] {
            assert_eq!(refusal(&argv(rest), env(&[])), None, "{rest:?}");
        }
    }

    #[test]
    fn an_empty_value_counts_as_unset() {
        let empty = env(&[("ASKHUMAN_HOME", ""), ("ASKHUMAN_NO_KEYCHAIN", "")]);
        assert_eq!(refusal(&argv(&["hello?"]), empty), None);
    }

    #[test]
    fn every_command_that_is_not_meta_is_refused_the_same_way() {
        // The question, the todo list, hooks, the MCP server and administering commands alike:
        // there is no longer a class of command that guesses what the variable meant.
        for rest in [
            &["hello?"][..],
            &["--whats-next"],
            &["--no-reply", "note"],
            &["--async", "note"],
            &["todo", "add", "x"],
            &["mcp"],
            &["__agent-hook", "codex", "stop"],
            &["__bg", "status"],
            &["config", "set"],
            &["daemon", "status"],
            &["--settings"],
            &["dev", "target"],
            &["--instance", "isolated", "--home", "/tmp/x", "hello?"],
            &["--caller-agent", "codex", "hello?"],
        ] {
            let message = refusal(&argv(rest), env(&[("ASKHUMAN_HOME", "/tmp/sandbox")]))
                .unwrap_or_else(|| panic!("{rest:?} was not refused"));
            assert!(message.contains("ASKHUMAN_HOME is set"), "{message}");
            assert!(message.contains("the command was not run"), "{message}");
        }
    }

    #[test]
    fn help_and_version_still_work() {
        for rest in [
            &["--help"][..],
            &["-h"],
            &["--version"],
            &["-v"],
            &["--agent-help"],
            &["--scripting-help"],
        ] {
            assert_eq!(
                refusal(&argv(rest), env(&[("ASKHUMAN_HOME", "/tmp/sandbox")])),
                None,
                "{rest:?}"
            );
        }
    }

    #[test]
    fn the_message_names_the_way_out() {
        let message = refusal(
            &argv(&["hello?"]),
            env(&[("ASKHUMAN_HOME", "/tmp/sandbox")]),
        )
        .unwrap();
        assert!(message.contains("unset ASKHUMAN_HOME"), "{message}");
        assert!(
            message.contains("AskHuman --instance isolated --home <dir>"),
            "{message}"
        );
    }

    #[test]
    fn both_variables_are_named_in_one_message() {
        let message = refusal(
            &argv(&["hello?"]),
            env(&[
                ("ASKHUMAN_HOME", "/tmp/sandbox"),
                ("ASKHUMAN_NO_KEYCHAIN", "1"),
            ]),
        )
        .unwrap();
        assert!(
            message.contains("ASKHUMAN_HOME and ASKHUMAN_NO_KEYCHAIN are set"),
            "{message}"
        );
        assert!(
            message.contains("unset ASKHUMAN_HOME ASKHUMAN_NO_KEYCHAIN"),
            "{message}"
        );
    }

    #[test]
    fn the_keychain_variable_alone_is_refused_too() {
        let message = refusal(&argv(&["hello?"]), env(&[("ASKHUMAN_NO_KEYCHAIN", "1")])).unwrap();
        assert!(message.contains("ASKHUMAN_NO_KEYCHAIN is set"), "{message}");
        assert!(!message.contains("ASKHUMAN_HOME"), "{message}");
    }
}
