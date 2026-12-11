//! Renders the rewritten command text (spec §5.3).
//!
//! ```text
//! <prefix>if [[ -n ${ZSH_VERSION-} && -z ${CURSOR_SANDBOX-} && -x '<exe>' && -z ${functions[n]-} && -z ${aliases[n]-} ... ]]; then ( __ah_d='<dir>'; builtin trap 'builtin print -r -- $? >|"$__ah_d/exit"' EXIT; builtin exec 3>&- 4>&- >>"$__ah_d/stdout.log" 2>>"$__ah_d/stderr.log" || builtin exit 126; <body>
//! ) &
//! '<exe>' __bg handback await --dir '<dir>' --ms <deadline> --pid $!
//! else
//! <body>
//! fi
//! ```
//!
//! The body is the original text, untouched, and starts on the first line of the rewritten text so
//! that zsh's `(eval):N:` error positions stay what they were. The `else` branch runs the body in
//! the shell itself, exactly as Cursor would have, whenever the forked form is not safe.
//!
//! Nothing here defines a function or a shell variable that outlives the subshell: Cursor carries
//! functions (but not unexported variables) over to the next command.

use super::classify::{parse, Plan};

/// What the rewrite needs to know about its surroundings.
pub(crate) struct Params<'a> {
    /// Absolute path of the AskHuman executable that runs the waiter.
    pub exe: &'a str,
    /// Absolute path of the job directory the hook created.
    pub job_dir: &'a str,
    /// The deadline the call declared, in milliseconds: when the waiter hands the job back.
    pub deadline_ms: u64,
}

/// Single-quotes `raw` for zsh. `None` for text with control characters, which would move the body
/// off the first line and are not valid in a path anyway.
fn shell_quote(raw: &str) -> Option<String> {
    if raw.chars().any(char::is_control) {
        return None;
    }
    Some(format!("'{}'", raw.replace('\'', r"'\''")))
}

/// Renders the rewrite of `plan`. `None` when it cannot be done safely: odd characters in a path,
/// or a result that tree-sitter-bash does not parse cleanly (an original that ends in a line
/// continuation, say). The caller then leaves the command alone.
pub(crate) fn render(plan: &Plan, params: &Params<'_>) -> Option<String> {
    let exe = shell_quote(params.exe)?;
    let dir = shell_quote(params.job_dir)?;
    let mut guards = String::new();
    for name in &plan.command_names {
        let plain = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '+' | '-'));
        if !plain {
            return None;
        }
        guards.push_str(&format!(
            " && -z ${{functions[{name}]-}} && -z ${{aliases[{name}]-}}"
        ));
    }
    let prefix = &plan.prefix;
    let body = &plan.body;
    let ms = params.deadline_ms;
    let text = format!(
        "{prefix}if [[ -n ${{ZSH_VERSION-}} && -z ${{CURSOR_SANDBOX-}} && -x {exe}{guards} ]]; \
         then ( __ah_d={dir}; \
         builtin trap 'builtin print -r -- $? >|\"$__ah_d/exit\"' EXIT; \
         builtin exec 3>&- 4>&- >>\"$__ah_d/stdout.log\" 2>>\"$__ah_d/stderr.log\" \
         || builtin exit 126; {body}\n\
         ) &\n\
         {exe} __bg handback await --dir {dir} --ms {ms} --pid $!\n\
         else\n\
         {body}\n\
         fi"
    );
    let tree = parse(&text)?;
    if tree.root_node().has_error() {
        return None;
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::super::classify::{classify, Verdict};
    use super::*;
    use std::collections::BTreeSet;
    use std::io::Write;
    use std::process::{Command, Stdio};

    const EXE: &str = "/opt/ask human/AskHuman";
    const DIR: &str = "/state/cursor-bg/sess-1/bg-0123abcd";

    fn plan(command: &str) -> Plan {
        match classify(command) {
            Verdict::Pure(plan) => plan,
            Verdict::Impure(why) => panic!("expected a pure command, got `{why}` for {command:?}"),
        }
    }

    fn rendered(command: &str) -> String {
        render(
            &plan(command),
            &Params {
                exe: EXE,
                job_dir: DIR,
                deadline_ms: 45_000,
            },
        )
        .unwrap_or_else(|| panic!("no rewrite for {command:?}"))
    }

    const CORPUS: &[&str] = &[
        "cargo test",
        "cargo test 2>&1 | tail -n 50",
        "make -j8 && make test",
        "echo start; sleep 100; echo done",
        "cd /tmp && cargo test",
        "cd \"$(git rev-parse --show-toplevel)\" && make -j8 && make test",
        "cd /x; cargo test; echo done",
        "cd /x\ncargo test\necho done",
        "[[ -f Cargo.toml ]] && cargo build",
        "if [ -f x ]; then cat x; else echo no; fi",
        "for f in *.txt; do wc -l \"$f\"; done",
        "until curl -sf localhost:8080; do sleep 1; done",
        "python3 - <<'PY'\nprint(1)\nPY",
        "cat <<EOF\nhello $(date)\nEOF",
        "FOO=1 BAR=2 cargo test",
        "echo 'it'\\''s' \"quoted \\\" text\" $'ansi\\tc'",
        "echo hi # a trailing comment",
        "echo one\necho two # last line comment",
        "$HOME/bin/tool --run",
        "exit 3",
        "diff <(sort a) <(sort b)",
        "echo \u{4e2d}\u{6587} \u{1f600}",
    ];

    #[test]
    fn the_rewrite_of_a_plain_command_is_stable() {
        assert_eq!(
            rendered("cargo test"),
            "if [[ -n ${ZSH_VERSION-} && -z ${CURSOR_SANDBOX-} && -x '/opt/ask human/AskHuman' \
             && -z ${functions[cargo]-} && -z ${aliases[cargo]-} ]]; then ( \
             __ah_d='/state/cursor-bg/sess-1/bg-0123abcd'; \
             builtin trap 'builtin print -r -- $? >|\"$__ah_d/exit\"' EXIT; \
             builtin exec 3>&- 4>&- >>\"$__ah_d/stdout.log\" 2>>\"$__ah_d/stderr.log\" \
             || builtin exit 126; cargo test\n\
             ) &\n\
             '/opt/ask human/AskHuman' __bg handback await --dir \
             '/state/cursor-bg/sess-1/bg-0123abcd' --ms 45000 --pid $!\n\
             else\n\
             cargo test\n\
             fi"
        );
    }

    #[test]
    fn a_leading_cd_stays_in_front_of_the_rewrite() {
        let text = rendered("cd /tmp && cargo test");
        assert!(text.starts_with("cd /tmp && if [[ "), "{text}");
        let text = rendered("cd /x\ncargo test");
        assert!(text.starts_with("cd /x\nif [[ "), "{text}");
    }

    #[test]
    fn every_name_that_runs_in_the_shell_gets_a_function_and_alias_guard() {
        let text = rendered("cargo test 2>&1 | grep -E ok | tail -n 5; echo done");
        for name in ["cargo", "echo", "grep", "tail"] {
            assert!(
                text.contains(&format!("-z ${{functions[{name}]-}}")),
                "{name}: {text}"
            );
            assert!(
                text.contains(&format!("-z ${{aliases[{name}]-}}")),
                "{name}: {text}"
            );
        }
        // Names inside a subshell or a substitution never reach the parent shell.
        let text = rendered("(cd sub && make) && echo $(date)");
        assert!(!text.contains("functions[make]"), "{text}");
        assert!(!text.contains("functions[date]"), "{text}");
        assert!(text.contains("functions[echo]"), "{text}");
    }

    #[test]
    fn the_original_appears_twice_and_the_forked_copy_starts_on_its_original_line() {
        for command in CORPUS {
            let plan = plan(command);
            let text = rendered(command);
            assert!(text.starts_with(&plan.prefix), "{command:?}");
            // The forked copy follows the guard that makes a failed redirection loud.
            let marker = "|| builtin exit 126; ";
            let forked_at = text.find(marker).expect("marker") + marker.len();
            assert!(
                text[forked_at..].starts_with(&plan.body),
                "{command:?}\n{text}"
            );
            // The line the forked copy starts on is the line the original started on.
            assert_eq!(
                text[..forked_at].matches('\n').count(),
                plan.prefix.matches('\n').count(),
                "{command:?}\n{text}"
            );
            // The fallback copy is the last thing in the text.
            assert!(
                text.ends_with(&format!("\nelse\n{}\nfi", plan.body)),
                "{command:?}\n{text}"
            );
        }
    }

    #[test]
    fn the_rewrite_never_has_a_syntax_error_and_zsh_accepts_it() {
        let zsh = std::path::Path::new("/bin/zsh");
        for command in CORPUS {
            let text = rendered(command);
            let tree = parse(&text).expect("parsed");
            assert!(!tree.root_node().has_error(), "{command:?}\n{text}");
            if !zsh.exists() {
                continue;
            }
            let mut child = Command::new(zsh)
                .args(["-fn", "-s"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("zsh starts");
            child
                .stdin
                .take()
                .expect("stdin")
                .write_all(text.as_bytes())
                .expect("write");
            let out = child.wait_with_output().expect("zsh exits");
            assert!(
                out.status.success(),
                "zsh -n rejected {command:?}\n{text}\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    /// The names of the commands a permission check sees in `text`: every `command` node's first
    /// word, looking through the `builtin` wrapper the way Cursor's own check does.
    fn command_names(text: &str) -> BTreeSet<String> {
        let tree = parse(text).expect("parsed");
        let mut names = BTreeSet::new();
        let mut stack = vec![tree.root_node()];
        while let Some(node) = stack.pop() {
            if node.kind() == "command" {
                let mut cursor = node.walk();
                let words: Vec<String> = node
                    .children(&mut cursor)
                    .filter(|child| matches!(child.kind(), "command_name" | "word"))
                    .map(|child| text[child.start_byte()..child.end_byte()].to_string())
                    .collect();
                let mut words = words.into_iter().peekable();
                while words.peek().is_some_and(|word| word == "builtin") {
                    words.next();
                }
                if let Some(first) = words.next() {
                    names.insert(first);
                }
            }
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                stack.push(child);
            }
        }
        names
    }

    #[test]
    fn the_rewrite_adds_only_exec_trap_exit_and_the_waiter_to_what_a_permission_check_sees() {
        for command in CORPUS {
            let plan = plan(command);
            let original = command_names(&format!("{}{}", plan.prefix, plan.body));
            let after = command_names(&rendered(command));
            let added: BTreeSet<String> = after.difference(&original).cloned().collect();
            // What the template itself runs, less what the original already ran.
            let expected: BTreeSet<String> = ["exec", "trap", "exit", "'/opt/ask human/AskHuman'"]
                .iter()
                .map(|name| name.to_string())
                .filter(|name| !original.contains(name))
                .collect();
            assert_eq!(added, expected, "{command:?}");
            assert!(original.is_subset(&after), "{command:?}");
        }
    }

    #[test]
    fn paths_are_quoted_so_that_zsh_reads_back_exactly_what_was_given() {
        let zsh = std::path::Path::new("/bin/zsh");
        if !zsh.exists() {
            return;
        }
        for raw in [
            "/plain/path",
            "/with space/and'quote",
            "/dollar $HOME and `tick` and $(sub)",
            "/semi;colon && pipe | amp & hash # star * bang !",
            "/unicode/\u{4e2d}\u{6587}/\u{1f600}",
            "/'''/'",
            "/back\\slash/\"dq\"",
        ] {
            let quoted = shell_quote(raw).expect("quotable");
            let out = Command::new(zsh)
                .args(["-fc", &format!("builtin print -rn -- {quoted}")])
                .output()
                .expect("zsh runs");
            assert_eq!(String::from_utf8_lossy(&out.stdout), raw, "{quoted}");
        }
    }

    #[test]
    fn paths_with_control_characters_are_refused() {
        for bad in ["/a\nb", "/a\rb", "/a\0b", "/a\u{1b}[0m", "/a\tb"] {
            let params = Params {
                exe: bad,
                job_dir: DIR,
                deadline_ms: 1,
            };
            assert!(render(&plan("cargo test"), &params).is_none(), "{bad:?}");
            let params = Params {
                exe: EXE,
                job_dir: bad,
                deadline_ms: 1,
            };
            assert!(render(&plan("cargo test"), &params).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn an_original_that_would_swallow_the_closing_of_the_subshell_is_not_rewritten() {
        // A trailing line continuation joins the `)` onto the original's last line.
        let params = Params {
            exe: EXE,
            job_dir: DIR,
            deadline_ms: 1,
        };
        let plan = Plan {
            prefix: String::new(),
            body: "echo hi \\".to_string(),
            command_names: vec!["echo".to_string()],
        };
        assert!(render(&plan, &params).is_none());
    }

    #[test]
    fn a_hostile_command_name_in_a_plan_is_refused() {
        let params = Params {
            exe: EXE,
            job_dir: DIR,
            deadline_ms: 1,
        };
        for name in ["", "a b", "a]", "a$(x)", "a;b", "a'b", "a\"b"] {
            let plan = Plan {
                prefix: String::new(),
                body: "true".to_string(),
                command_names: vec![name.to_string()],
            };
            assert!(render(&plan, &params).is_none(), "{name:?}");
        }
    }
}
