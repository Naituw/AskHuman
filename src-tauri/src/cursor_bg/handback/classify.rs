//! Static classification of a foreground `Shell` command: can it run in a forked subshell?
//!
//! The handback rewrite (spec: `docs/specs/cursor-foreground-shell-handback.md` §5.2) moves the
//! original command into a `( ... ) &` subshell of Cursor's own zsh. That is only equivalent to
//! running it in the shell itself when the command has no effect on the shell besides its output
//! and exit status: anything a subshell does to its own state is lost when it exits, whereas Cursor
//! carries the shell's working directory, exported variables, options, functions and aliases over
//! to the next command.
//!
//! The classification is deliberately conservative. It parses the text with tree-sitter-bash (the
//! grammar Cursor's own permission check uses) and answers "pure" only when every construct is
//! known to be harmless; syntax errors, zsh-only syntax and anything unusual make the command
//! "impure", and an impure command is simply left alone.

use std::collections::BTreeSet;
use std::fmt;
use tree_sitter::{Node, Parser, Tree};

/// Longest command text that is rewritten. The rewrite carries the text twice (once for the
/// forked branch, once for the fallback branch) and Cursor's own parser gives up at 256 KB.
pub(crate) const MAX_COMMAND_BYTES: usize = 64 * 1024;

/// Builtins and keywords whose effect stays in the shell that runs them. Inside a subshell, command
/// substitution or process substitution they are harmless (the effect never reached the parent
/// shell in the first place), so they only count outside of those.
const STATEFUL_BUILTINS: &[&str] = &[
    "cd",
    "chdir",
    "pushd",
    "popd",
    "dirs",
    "export",
    "unset",
    "set",
    "setopt",
    "unsetopt",
    "alias",
    "unalias",
    "source",
    ".",
    "eval",
    "exec",
    "trap",
    "umask",
    "ulimit",
    "limit",
    "unlimit",
    "typeset",
    "declare",
    "local",
    "readonly",
    "integer",
    "float",
    "private",
    "read",
    "vared",
    "let",
    "getopts",
    "shift",
    "wait",
    "fg",
    "bg",
    "jobs",
    "disown",
    "suspend",
    "emulate",
    "autoload",
    "zmodload",
    "zstyle",
    "bindkey",
    "compdef",
    "compinit",
    "hash",
    "rehash",
    "unhash",
    "enable",
    "disable",
    "unfunction",
    "return",
    "logout",
    "bye",
    "fc",
    "zcompile",
    "sched",
    "ttyctl",
    "zle",
];

/// zsh-only control words that take a command as an argument. tree-sitter-bash cannot see the
/// command they run, so a stateful builtin behind one would go unnoticed.
const ZSH_CONTROL_WORDS: &[&str] = &[
    "repeat", "foreach", "end", "coproc", "select", "always", "function",
];

/// Precommand modifiers: the word after them (past any options) is the command that runs.
const WRAPPERS: &[&str] = &["command", "builtin", "noglob", "nocorrect", "time"];

/// Words that run the command that follows them (past options and `NAME=value` words), for
/// finding an AskHuman call behind them. The same set the managed `askhuman-timeout` hook looks
/// through, so the two never both claim a command.
const ASKHUMAN_WRAPPERS: &[&str] = &[
    "env",
    "command",
    "builtin",
    "exec",
    "nohup",
    "time",
    "nice",
    "noglob",
    "nocorrect",
];

/// Shells whose `-c` script is looked into for an AskHuman call.
const SHELL_PROGRAMS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh"];

/// How deep nested `sh -c '...'` scripts are looked into.
const MAX_SHELL_NESTING: usize = 3;

/// Why a command must not be moved into a subshell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Impurity {
    /// The dedicated AskHuman timeout hook owns interactive calls.
    RunsAskHuman,
    /// The inner job is managed, but the surrounding shell may still run preparation steps.
    RunsBackgroundManager,
    /// No statement at all (blank text or only comments).
    Empty,
    TooLarge,
    /// tree-sitter-bash reports an error: unfamiliar or zsh-only syntax, or an incomplete command.
    SyntaxError,
    /// A leading `cd` leaves nothing behind it to run.
    NothingToWrap,
    /// A job-control `&`.
    Background,
    /// A zsh-only control word such as `repeat` or `foreach`.
    ZshConstruct(String),
    /// A builtin that changes the state of the shell that runs it.
    StatefulBuiltin(String),
    /// A function definition, `declare`/`export`, `unset` or a bare assignment.
    StatefulConstruct(&'static str),
    /// The command word is built from an expansion, so what runs is not known statically.
    DynamicCommandName,
    /// A command word with characters that cannot be guarded against shell functions.
    UnsupportedCommandName(String),
}

impl fmt::Display for Impurity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RunsAskHuman => {
                f.write_str("the command runs AskHuman, which manages its own wait")
            }
            Self::RunsBackgroundManager => f.write_str("the command runs AskHuman __bg"),
            Self::Empty => f.write_str("the command is empty"),
            Self::TooLarge => write!(f, "the command is larger than {MAX_COMMAND_BYTES} bytes"),
            Self::SyntaxError => f.write_str("the command does not parse cleanly as shell syntax"),
            Self::NothingToWrap => f.write_str("nothing follows the leading `cd`"),
            Self::Background => f.write_str("the command starts a background job with `&`"),
            Self::ZshConstruct(word) => write!(f, "`{word}` is a zsh-only control word"),
            Self::StatefulBuiltin(name) => {
                write!(f, "`{name}` changes the state of the shell that runs it")
            }
            Self::StatefulConstruct(what) => {
                write!(f, "{what} changes the state of the shell that runs it")
            }
            Self::DynamicCommandName => f.write_str("a command name comes from an expansion"),
            Self::UnsupportedCommandName(name) => {
                write!(f, "the command name `{name}` is not a plain word")
            }
        }
    }
}

impl Impurity {
    /// A fixed label for logs. Unlike [`fmt::Display`] it never carries a word of the command.
    pub(crate) fn category(&self) -> &'static str {
        match self {
            Self::RunsAskHuman => "askhuman",
            Self::RunsBackgroundManager => "askhuman_bg",
            Self::Empty => "empty",
            Self::TooLarge => "too_large",
            Self::SyntaxError => "syntax_error",
            Self::NothingToWrap => "nothing_to_wrap",
            Self::Background => "background",
            Self::ZshConstruct(_) => "zsh_construct",
            Self::StatefulBuiltin(_) => "stateful_builtin",
            Self::StatefulConstruct(_) => "stateful_construct",
            Self::DynamicCommandName => "dynamic_command_name",
            Self::UnsupportedCommandName(_) => "unsupported_command_name",
        }
    }
}

/// A command that may run in a forked subshell, split where the subshell starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    /// Text that stays in the shell, ahead of the forked part: a leading `cd X && ` (or
    /// `cd X; ` / `cd X` plus a newline), so the directory change still reaches the next command.
    /// Empty when the whole command is forked.
    pub prefix: String,
    /// The forked part: the original text after `prefix`, byte for byte.
    pub body: String,
    /// The distinct bare command names that run in the shell itself (not inside a subshell or a
    /// substitution). A shell function of such a name might change the shell's state, which the
    /// runtime guard checks.
    pub command_names: Vec<String>,
}

/// The outcome of [`classify`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    Pure(Plan),
    Impure(Impurity),
}

/// Classifies `command`. Never panics, whatever the text.
pub(crate) fn classify(command: &str) -> Verdict {
    match classify_inner(command) {
        Ok(plan) => Verdict::Pure(plan),
        Err(why) => Verdict::Impure(why),
    }
}

fn classify_inner(command: &str) -> Result<Plan, Impurity> {
    if command.trim().is_empty() {
        return Err(Impurity::Empty);
    }
    if command.len() > MAX_COMMAND_BYTES {
        return Err(Impurity::TooLarge);
    }
    // Cursor hands the command to zsh NUL-terminated, so a NUL would cut it short there.
    if command.contains('\0') {
        return Err(Impurity::SyntaxError);
    }
    let tree = parse(command).ok_or(Impurity::SyntaxError)?;
    // Preserve the dedicated interactive timeout even for partially parsed input.
    let askhuman = askhuman_call(tree.root_node(), command, 0);
    if askhuman == Some(Impurity::RunsAskHuman) {
        return Err(Impurity::RunsAskHuman);
    }
    if tree.root_node().has_error() {
        return Err(Impurity::SyntaxError);
    }
    if let Some(why) = askhuman {
        return Err(why);
    }
    let split = leading_cd_split(tree.root_node(), command)?;
    if split == 0 {
        let command_names = scan(tree.root_node(), command)?;
        return Ok(Plan {
            prefix: String::new(),
            body: command.to_string(),
            command_names,
        });
    }
    let (prefix, body) = command.split_at(split);
    // The forked part is judged on its own: its text is what the subshell will run.
    let body_tree = parse(body).ok_or(Impurity::SyntaxError)?;
    if body_tree.root_node().has_error() {
        return Err(Impurity::SyntaxError);
    }
    let command_names = scan(body_tree.root_node(), body)?;
    Ok(Plan {
        prefix: prefix.to_string(),
        body: body.to_string(),
        command_names,
    })
}

/// Parses `src` with the bash grammar.
pub(crate) fn parse(src: &str) -> Option<Tree> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_bash::LANGUAGE.into())
        .ok()?;
    parser.parse(src, None)
}

fn statements<'t>(root: Node<'t>) -> Vec<Node<'t>> {
    let mut cursor = root.walk();
    root.named_children(&mut cursor)
        .filter(|node| node.kind() != "comment")
        .collect()
}

/// Byte offset where the forked part starts: after a leading `cd X &&`, `cd X;` or `cd X` plus a
/// newline; 0 when the command does not start with such a `cd`.
///
/// The leading `cd` stays in the shell (Cursor carries the working directory to the next command),
/// and everything after it is forked. Both forms are equivalent to the original: `cd X && A && B`
/// is `cd X && (A && B)`, and after `cd X;` the rest runs whatever `cd` returned. Anything that
/// would make the split change the control flow (`cd X && A || B`, `cd X && A; B`) is not split;
/// the whole command is then judged as is, and its `cd` makes it impure.
fn leading_cd_split(root: Node<'_>, src: &str) -> Result<usize, Impurity> {
    let statements = statements(root);
    let Some(first) = statements.first().copied() else {
        return Err(Impurity::Empty);
    };
    if is_plain_cd(first, src) {
        let Some(second) = statements.get(1) else {
            return Err(Impurity::NothingToWrap);
        };
        if is_plain_statement_separator(&src[first.end_byte()..second.start_byte()]) {
            return Ok(second.start_byte());
        }
        return Ok(0);
    }
    if statements.len() == 1 {
        return Ok(and_chain_split(first, src).unwrap_or(0));
    }
    Ok(0)
}

/// For `cd X && A && B ...` (a left-nested chain whose every operator is `&&` and whose leftmost
/// operand is a plain `cd`), the start of `A`.
fn and_chain_split(statement: Node<'_>, src: &str) -> Option<usize> {
    if !joins_only_with_and(statement) {
        return None;
    }
    let mut node = chain_of(statement)?;
    loop {
        let mut cursor = node.walk();
        let parts: Vec<Node<'_>> = node
            .children(&mut cursor)
            .filter(|part| part.kind() != "comment")
            .collect();
        let [left, operator, right] = parts.as_slice() else {
            return None;
        };
        if operator.kind() != "&&" {
            return None;
        }
        if let Some(inner) = chain_of(*left) {
            node = inner;
            continue;
        }
        return is_plain_cd(*left, src).then(|| right.start_byte());
    }
}

/// The `&&` chain a statement stands for: the list itself, or the list that tree-sitter-bash
/// hides behind a redirection. It hangs a redirection that ends a chain on the whole chain
/// (`cd d && make 2>&1` is a redirected statement whose body is the list `cd d && make`), and a
/// pipeline that follows takes that as its first operand, although zsh reads
/// `cd d && make 2>&1 | tail` as `cd d && { make 2>&1 | tail }`. The text is what gets split, so
/// where the redirection hangs does not matter; that the chain is one does.
fn chain_of(node: Node<'_>) -> Option<Node<'_>> {
    match node.kind() {
        "list" => Some(node),
        "redirected_statement" => chain_of(node.child_by_field_name("body")?),
        "pipeline" => {
            let mut cursor = node.walk();
            let first = node
                .named_children(&mut cursor)
                .find(|operand| operand.kind() != "comment");
            first.and_then(chain_of)
        }
        _ => None,
    }
}

/// Whether every `&&` or `||` that joins statements at the level of `node`, outside any group,
/// substitution or compound command, is an `&&`. With one `||` among them, what follows a `cd X &&`
/// is no longer simply what `cd` guards.
fn joins_only_with_and(node: Node<'_>) -> bool {
    match node.kind() {
        "list" => {
            let mut cursor = node.walk();
            let children: Vec<Node<'_>> = node.children(&mut cursor).collect();
            children.iter().all(|child| match child.kind() {
                "&&" | "comment" => true,
                _ if !child.is_named() => false,
                _ => joins_only_with_and(*child),
            })
        }
        "pipeline" | "negated_command" => {
            let mut cursor = node.walk();
            let operands: Vec<Node<'_>> = node.named_children(&mut cursor).collect();
            operands.iter().all(|operand| joins_only_with_and(*operand))
        }
        "redirected_statement" => node
            .child_by_field_name("body")
            .is_none_or(joins_only_with_and),
        _ => true,
    }
}

/// Whether the text between two statements is only a `;` or newlines (comments and blanks aside).
fn is_plain_statement_separator(gap: &str) -> bool {
    let without_comments: String = gap
        .lines()
        .map(|line| line.split_once('#').map_or(line, |(code, _)| code))
        .collect::<Vec<_>>()
        .join("\n");
    matches!(without_comments.trim(), "" | ";")
}

fn is_plain_cd(node: Node<'_>, src: &str) -> bool {
    node.kind() == "command"
        && command_words(node, src)
            .is_some_and(|words| matches!(&words.name, CommandName::Plain(name) if name == "cd"))
}

/// What the command word of a `command` node is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CommandName {
    /// A literal word made only of plain characters.
    Plain(String),
    /// Built from an expansion or a glob, but with a literal `/` in it (`$HOME/bin/tool`,
    /// `"$(pwd)/run.sh"`): whatever it expands to is a path, never a builtin, function or alias.
    /// Holds the word as written.
    Path(String),
    /// Built from an expansion and with no literal `/`: what runs is not known statically.
    Dynamic,
}

/// The command word and the literal arguments of a `command` node.
struct Words {
    name: CommandName,
    /// `None` for an argument that is not a plain literal (an expansion, a glob, ...).
    args: Vec<Option<String>>,
}

fn command_words(command: Node<'_>, src: &str) -> Option<Words> {
    let name_node = command.child_by_field_name("name")?;
    let word = name_node.named_child(0)?;
    let name = match plain_word(word, src) {
        Some(plain) => CommandName::Plain(plain),
        None if has_literal_slash(word, src) => CommandName::Path(text(word, src).to_string()),
        None => CommandName::Dynamic,
    };
    let mut cursor = command.walk();
    let args = command
        .children_by_field_name("argument", &mut cursor)
        .map(|arg| literal(arg, src))
        .collect();
    Some(Words { name, args })
}

/// Whether a command word contains a `/` that is literal text, not produced by an expansion.
fn has_literal_slash(node: Node<'_>, src: &str) -> bool {
    match node.kind() {
        "word" | "string_content" | "raw_string" => text(node, src).contains('/'),
        "string" | "concatenation" => {
            let mut cursor = node.walk();
            let found = node
                .named_children(&mut cursor)
                .any(|child| has_literal_slash(child, src));
            found
        }
        _ => false,
    }
}

fn text<'s>(node: Node<'_>, src: &'s str) -> &'s str {
    &src[node.start_byte()..node.end_byte()]
}

/// The text of a node that is a literal with no expansion in it.
fn literal(node: Node<'_>, src: &str) -> Option<String> {
    match node.kind() {
        "word" | "number" => Some(text(node, src).to_string()),
        "raw_string" => {
            let raw = text(node, src);
            raw.strip_prefix('\'')
                .and_then(|inner| inner.strip_suffix('\''))
                .map(str::to_string)
        }
        "string" => {
            let mut cursor = node.walk();
            let plain = node
                .named_children(&mut cursor)
                .all(|child| child.kind() == "string_content");
            let raw = text(node, src);
            plain
                .then(|| {
                    raw.strip_prefix('"')
                        .and_then(|inner| inner.strip_suffix('"'))
                })
                .flatten()
                .map(str::to_string)
        }
        _ => None,
    }
}

/// A literal made only of characters that cannot be a glob, an expansion or an escape.
fn plain_word(node: Node<'_>, src: &str) -> Option<String> {
    let word = literal(node, src)?;
    let plain = !word.is_empty()
        && word.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '_' | '.' | '/' | '+' | '-' | ':' | '@' | '%' | '~' | ',')
        });
    plain.then_some(word)
}

/// The command words a command runs through its precommand modifiers, outermost first
/// (`time command cargo test` runs `time`, `command` and `cargo`). A path-like command word ends
/// the chain without an entry: it cannot be a builtin or a function. `None` when the command word,
/// or the word after a modifier, is not known statically.
fn command_chain(words: &Words) -> Option<Vec<String>> {
    let first = match &words.name {
        CommandName::Plain(name) => name.clone(),
        CommandName::Path(_) => return Some(Vec::new()),
        CommandName::Dynamic => return None,
    };
    let mut chain = vec![first];
    let mut args: &[Option<String>] = &words.args;
    while WRAPPERS.contains(&chain[chain.len() - 1].as_str()) {
        let mut skip = 0;
        while let Some(Some(arg)) = args.get(skip) {
            if arg.len() > 1 && arg.starts_with('-') {
                skip += 1;
            } else {
                break;
            }
        }
        match args.get(skip) {
            None => break,
            Some(None) => return None,
            Some(Some(next)) => {
                chain.push(next.clone());
                args = &args[skip + 1..];
            }
        }
    }
    Some(chain)
}

/// Whether a bare command word can be looked up as `${functions[name]}` by the runtime guard.
fn is_guardable_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '+' | '-'))
}

/// Whether `word` is a path or name that ends in the AskHuman program's name.
fn is_askhuman_program(word: &str) -> bool {
    let base = word
        .rsplit('/')
        .next()
        .unwrap_or(word)
        .trim_matches(['"', '\'']);
    base.eq_ignore_ascii_case("askhuman") || base.eq_ignore_ascii_case("askhuman.exe")
}

/// `NAME=value`, as an environment assignment in front of a command.
fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        name.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// Recognize AskHuman directly, behind a wrapper, or in the `-c` script of a shell.
fn askhuman_word(first: &str, args: &[Option<String>], depth: usize) -> Option<Impurity> {
    if is_askhuman_program(first) {
        return Some(if args.first().and_then(Option::as_deref) == Some("__bg") {
            Impurity::RunsBackgroundManager
        } else {
            Impurity::RunsAskHuman
        });
    }
    let program = first.rsplit('/').next().unwrap_or(first);
    if ASKHUMAN_WRAPPERS.contains(&program) {
        let mut at = 0;
        while let Some(Some(arg)) = args.get(at) {
            if arg == "--" {
                at += 1;
                break;
            }
            if (arg.len() > 1 && arg.starts_with('-')) || is_assignment(arg) {
                at += 1;
            } else {
                break;
            }
        }
        return askhuman_word(args.get(at)?.as_deref()?, &args[at + 1..], depth);
    }
    if SHELL_PROGRAMS.contains(&program) && depth < MAX_SHELL_NESTING {
        for (at, arg) in args.iter().enumerate() {
            let Some(arg) = arg else { break };
            if !arg.starts_with('-') {
                break;
            }
            if arg[1..].contains('c') {
                let script = args.get(at + 1)?.as_deref()?;
                return askhuman_call(parse(script)?.root_node(), script, depth + 1);
            }
        }
    }
    None
}

/// An interactive call anywhere in the tree takes precedence over a managed background job.
fn askhuman_call(root: Node<'_>, src: &str, depth: usize) -> Option<Impurity> {
    let mut found = None;
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.kind() == "command" {
            if let Some(words) = command_words(node, src) {
                let first = match &words.name {
                    CommandName::Plain(name) | CommandName::Path(name) => Some(name.as_str()),
                    CommandName::Dynamic => None,
                };
                if let Some(kind) = first.and_then(|word| askhuman_word(word, &words.args, depth)) {
                    if kind == Impurity::RunsAskHuman {
                        return Some(kind);
                    }
                    found = Some(kind);
                }
            }
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            stack.push(child);
        }
    }
    found
}

/// Walks the tree and returns the command names the runtime guard has to check, or the first
/// reason the text is not pure.
fn scan(root: Node<'_>, src: &str) -> Result<Vec<String>, Impurity> {
    let mut names = BTreeSet::new();
    // The flag says whether the node is inside a subshell, a command substitution or a process
    // substitution: what runs there never reaches the parent shell, forked or not.
    let mut stack: Vec<(Node<'_>, bool)> = vec![(root, false)];
    while let Some((node, isolated)) = stack.pop() {
        if !node.is_named() {
            if node.kind() == "&"
                && node
                    .parent()
                    .is_none_or(|parent| parent.kind() != "binary_expression")
            {
                return Err(Impurity::Background);
            }
            continue;
        }
        let kind = node.kind();
        match kind {
            "function_definition" => {
                return Err(Impurity::StatefulConstruct("a function definition"));
            }
            "declaration_command" if !isolated => {
                return Err(Impurity::StatefulConstruct(
                    "`export`/`declare`/`typeset`/`local`",
                ));
            }
            "unset_command" if !isolated => {
                return Err(Impurity::StatefulConstruct("`unset`"));
            }
            "variable_assignments" if !isolated => {
                return Err(Impurity::StatefulConstruct("an assignment"));
            }
            "variable_assignment" if !isolated => {
                // `FOO=1 cmd` scopes the assignment to the command; a bare assignment does not.
                if node
                    .parent()
                    .is_none_or(|parent| parent.kind() != "command")
                {
                    return Err(Impurity::StatefulConstruct("an assignment"));
                }
            }
            "command" => match command_words(node, src).and_then(|words| command_chain(&words)) {
                Some(chain) => {
                    for name in chain {
                        if ZSH_CONTROL_WORDS.contains(&name.as_str()) {
                            return Err(Impurity::ZshConstruct(name));
                        }
                        if isolated {
                            continue;
                        }
                        if STATEFUL_BUILTINS.contains(&name.as_str()) {
                            return Err(Impurity::StatefulBuiltin(name));
                        }
                        if is_guardable_name(&name) {
                            names.insert(name);
                        } else if !name.contains('/') && name != ":" {
                            return Err(Impurity::UnsupportedCommandName(name));
                        }
                    }
                }
                None if !isolated => return Err(Impurity::DynamicCommandName),
                None => {}
            },
            _ => {}
        }
        let child_isolated = isolated
            || matches!(
                kind,
                "subshell" | "command_substitution" | "process_substitution"
            );
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            stack.push((child, child_isolated));
        }
    }
    Ok(names.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pure(command: &str) -> Plan {
        match classify(command) {
            Verdict::Pure(plan) => plan,
            Verdict::Impure(why) => panic!("expected a pure command, got `{why}` for {command:?}"),
        }
    }

    fn impure(command: &str) -> Impurity {
        match classify(command) {
            Verdict::Impure(why) => why,
            Verdict::Pure(plan) => {
                panic!("expected an impure command, got {plan:?} for {command:?}")
            }
        }
    }

    #[test]
    fn a_plain_command_is_forked_whole() {
        let plan = pure("cargo test");
        assert_eq!(plan.prefix, "");
        assert_eq!(plan.body, "cargo test");
        assert_eq!(plan.command_names, ["cargo"]);
    }

    #[test]
    fn pipelines_lists_and_redirects_are_pure() {
        for command in [
            "cargo test 2>&1 | tail -n 50",
            "make -j8 && make test",
            "a || b && c",
            "echo start; sleep 100; echo done",
            "npm run build 2>&1 | tee build.log",
            "sleep 100",
            "exit 3",
            "[[ -f Cargo.toml ]] && cargo build",
            "if [ -f x ]; then cat x; else echo no; fi",
            "for f in *.txt; do wc -l \"$f\"; done",
            "until curl -sf localhost:8080; do sleep 1; done",
            "while ! pgrep -x server; do sleep 1; done; echo up",
            "python3 - <<'PY'\nprint(1)\nPY",
            "cat <<EOF\nhello $(date)\nEOF",
            "FOO=1 BAR=2 cargo test",
            "env FOO=1 cargo test",
            "! false",
            "{ echo a; echo b; } | sort",
            "case $x in a) echo a;; *) echo other;; esac",
            "echo $(( 1 + 2 ))",
            "echo hi # a trailing comment",
            "./scripts/run.sh --flag",
            "/usr/bin/env python3 -V",
            "~/bin/tool --run",
            "diff <(sort a) <(sort b)",
        ] {
            pure(command);
        }
    }

    #[test]
    fn the_command_names_are_the_distinct_bare_words_that_run_in_the_shell() {
        assert_eq!(
            pure("cargo test 2>&1 | grep -E 'ok|FAILED' | tail -n 5; echo done").command_names,
            ["cargo", "echo", "grep", "tail"]
        );
        // Paths cannot be shell functions; subshells and substitutions never reach the parent.
        assert_eq!(
            pure("./run.sh && (cd sub && make) && echo $(date)").command_names,
            ["echo"]
        );
        assert_eq!(
            pure("time command cargo build").command_names,
            ["cargo", "command", "time"]
        );
        assert_eq!(pure("noglob ls *.rs").command_names, ["ls", "noglob"]);
        assert_eq!(pure("git-lfs ls-files").command_names, ["git-lfs"]);
        assert_eq!(pure("a.b+c-d_e arg").command_names, ["a.b+c-d_e"]);
        // `:` is a builtin that does nothing, so no function guard is needed for it.
        assert_eq!(pure(": && true").command_names, ["true"]);
    }

    #[test]
    fn a_leading_cd_stays_in_the_shell() {
        let plan = pure("cd /tmp && cargo test");
        assert_eq!(plan.prefix, "cd /tmp && ");
        assert_eq!(plan.body, "cargo test");

        let plan = pure("cd \"$(git rev-parse --show-toplevel)\" && make -j8 && make test");
        assert_eq!(plan.prefix, "cd \"$(git rev-parse --show-toplevel)\" && ");
        assert_eq!(plan.body, "make -j8 && make test");
        assert_eq!(plan.command_names, ["make"]);

        let plan = pure("cd /x; cargo test; echo done");
        assert_eq!(plan.prefix, "cd /x; ");
        assert_eq!(plan.body, "cargo test; echo done");

        let plan = pure("cd /x\ncargo test\necho done");
        assert_eq!(plan.prefix, "cd /x\n");
        assert_eq!(plan.body, "cargo test\necho done");

        let plan = pure("cd -- /x # go there\n\ncargo test");
        assert_eq!(plan.prefix, "cd -- /x # go there\n\n");
        assert_eq!(plan.body, "cargo test");

        let plan = pure("cd /x && a | b");
        assert_eq!(plan.prefix, "cd /x && ");
        assert_eq!(plan.body, "a | b");

        let plan = pure("cd /x && (a || b)");
        assert_eq!(plan.body, "(a || b)");
    }

    #[test]
    fn a_redirection_that_ends_the_chain_does_not_hide_the_leading_cd() {
        // tree-sitter-bash hangs such a redirection (and a pipeline after it) on the whole chain.
        for (command, body) in [
            ("cd /x && make 2>&1", "make 2>&1"),
            ("cd /x && make >build.log 2>&1", "make >build.log 2>&1"),
            ("cd /x && make 2>&1 | tail -n 5", "make 2>&1 | tail -n 5"),
            (
                "cd /x && make 2>&1 && make test 2>&1 | tail",
                "make 2>&1 && make test 2>&1 | tail",
            ),
            ("cd /x && a | b 2>&1", "a | b 2>&1"),
            ("cd /x && a | b 2>&1 | c", "a | b 2>&1 | c"),
            ("cd /x && (a || b) 2>&1", "(a || b) 2>&1"),
            ("cd /x && a <in 2>&1 | b", "a <in 2>&1 | b"),
            (
                "cd /x && cat <<EOF | tail\nhi\nEOF",
                "cat <<EOF | tail\nhi\nEOF",
            ),
        ] {
            let plan = pure(command);
            assert_eq!(plan.prefix, "cd /x && ", "{command}");
            assert_eq!(plan.body, body, "{command}");
        }
    }

    #[test]
    fn a_redirection_does_not_let_a_cd_with_a_fallback_through() {
        // The same shapes with a `||`, a `;` or a background `&` somewhere after the `cd`.
        for command in [
            "cd /x && a 2>&1 || b",
            "cd /x && a || b 2>&1",
            "cd /x && a 2>&1 | b || c",
            "cd /x && a || b 2>&1 | c",
            "cd /x && a 2>&1; b",
            "cd /x && a 2>&1 &",
            "cd /x && a 2>&1 && b || c 2>&1 | d",
        ] {
            assert!(
                matches!(
                    impure(command),
                    Impurity::StatefulBuiltin(_) | Impurity::Background
                ),
                "{command}"
            );
        }
    }

    /// Every way to put a redirection, a pipe and a second joiner after a leading `cd X <joiner>`.
    /// Whenever the `cd` is split off, what is forked must not depend on the `cd` succeeding in any
    /// way the original does not: after `&&`, the rest may only be joined with `&&` again.
    #[test]
    fn a_split_never_forks_a_fallback_that_the_cd_was_guarding() {
        let operands = [
            "a",
            "a 2>&1",
            "a >f",
            "a | b",
            "a 2>&1 | b",
            "a | b 2>&1",
            "(a || b)",
            "{ a; b; }",
        ];
        let mut split = 0;
        for first_joiner in ["&&", ";", "\n"] {
            for first in operands {
                for second_joiner in ["&&", "||", ";", "\n", " &\n"] {
                    for second in operands {
                        let command =
                            format!("cd /x {first_joiner} {first} {second_joiner} {second}");
                        let Verdict::Pure(plan) = classify(&command) else {
                            continue;
                        };
                        if plan.prefix.is_empty() {
                            continue;
                        }
                        split += 1;
                        assert_eq!(format!("{}{}", plan.prefix, plan.body), command);
                        assert!(plan.prefix.starts_with("cd /x "), "{command:?}");
                        if first_joiner == "&&" {
                            assert_eq!(second_joiner, "&&", "{command:?}");
                        }
                    }
                }
            }
        }
        assert!(split > 100, "only {split} of the commands were split");
    }

    #[test]
    fn prefix_and_body_always_rebuild_the_original_text() {
        for command in [
            "cd /tmp && cargo test",
            "cd /x; a; b",
            "cd /x\n\n  a",
            "cargo test",
            "cd /x && a && b && c",
            "cd /x && a 2>&1 | b",
            "cd /x && a >f 2>&1 && b",
        ] {
            let plan = pure(command);
            assert_eq!(format!("{}{}", plan.prefix, plan.body), command);
        }
    }

    #[test]
    fn a_cd_that_cannot_be_split_off_without_changing_the_control_flow_is_impure() {
        // `||` and a later `;` make the right operand's fate depend on the `cd`.
        for command in [
            "cd /x && a || b",
            "cd /x || a",
            "cd /x && a; b",
            "cd /x && a && b || c",
            "cd /x & a",
            "a && cd /x && b",
            "cd /x && cd /y && make",
        ] {
            assert!(
                matches!(
                    impure(command),
                    Impurity::StatefulBuiltin(_) | Impurity::Background
                ),
                "{command}"
            );
        }
        assert_eq!(impure("cd /tmp"), Impurity::NothingToWrap);
        assert_eq!(impure("cd /tmp;"), Impurity::NothingToWrap);
    }

    #[test]
    fn state_changing_builtins_are_impure() {
        for (command, builtin) in [
            ("source .venv/bin/activate && pytest", "source"),
            (". env.sh && run", "."),
            ("pushd sub && make", "pushd"),
            ("popd", "popd"),
            ("set -e; cargo test", "set"),
            ("setopt nullglob; ls *.x", "setopt"),
            ("unsetopt x; ls", "unsetopt"),
            ("alias ll='ls -l'; ll", "alias"),
            ("unalias ll", "unalias"),
            ("eval \"$cmd\"", "eval"),
            ("exec cargo test", "exec"),
            ("trap 'rm x' EXIT; sleep 1", "trap"),
            ("umask 077; touch x", "umask"),
            ("ulimit -n 4096; run", "ulimit"),
            ("read line; echo $line", "read"),
            ("let x=1", "let"),
            (
                "while read line; do echo \"$line\"; done < input.txt",
                "read",
            ),
            ("wait", "wait"),
            ("jobs", "jobs"),
            ("disown", "disown"),
            ("autoload -U x", "autoload"),
            ("echo hi | read x", "read"),
            ("command cd /tmp", "cd"),
            ("builtin cd /tmp", "cd"),
            ("time cd /tmp", "cd"),
            ("noglob source x", "source"),
            ("if true; then cd /tmp; fi", "cd"),
            ("true && { cd /tmp; ls; }", "cd"),
            ("return 3", "return"),
        ] {
            assert_eq!(
                impure(command),
                Impurity::StatefulBuiltin(builtin.to_string()),
                "{command}"
            );
        }
    }

    #[test]
    fn state_changing_builtins_inside_a_subshell_or_substitution_are_harmless() {
        for command in [
            "(cd sub && make)",
            "(export A=1; run)",
            "echo $(cd /tmp && pwd)",
            "echo \"$(export A=1; echo $A)\"",
            "diff <(cd a && ls) <(cd b && ls)",
            "(exec cargo test)",
            "(trap 'x' EXIT; run)",
            "(set -e; a; b)",
            "(f() { :; }; f)",
        ] {
            if command.contains("f()") {
                // Function definitions are refused everywhere.
                assert_eq!(
                    impure(command),
                    Impurity::StatefulConstruct("a function definition")
                );
            } else {
                pure(command);
            }
        }
    }

    #[test]
    fn declarations_assignments_and_functions_are_impure() {
        for command in [
            "export A=1 && cargo test",
            "declare -x A=1; cargo test",
            "typeset -g A=1",
            "local x=1",
            "readonly X=1",
            "unset PATH",
            "A=1; cargo test",
            "A=1 B=2",
            "x=$(date); echo $x",
            "f() { cargo test; }; f",
            "function f { :; }; f",
            "! A=1",
        ] {
            assert!(
                matches!(impure(command), Impurity::StatefulConstruct(_)),
                "{command}"
            );
        }
    }

    #[test]
    fn background_jobs_are_impure() {
        for command in [
            "cargo test &",
            "a & b",
            "nohup server &",
            "(a &)",
            "sleep 1 & wait",
        ] {
            assert!(
                matches!(
                    impure(command),
                    Impurity::Background | Impurity::StatefulBuiltin(_)
                ),
                "{command}"
            );
        }
        assert_eq!(impure("cargo test &"), Impurity::Background);
        // An ampersand that is not a job-control operator is fine.
        for command in [
            "a && b",
            "a 2>&1",
            "a &> out.log",
            "echo $((1 & 3))",
            "echo 'a & b'",
            "echo \"a & b\"",
            "echo a\\&b",
        ] {
            pure(command);
        }
    }

    #[test]
    fn zsh_only_control_words_are_impure() {
        for command in [
            "repeat 3 cd /tmp",
            "foreach x (a b); cd $x; end",
            "coproc cat",
            "always",
        ] {
            assert!(
                matches!(
                    impure(command),
                    Impurity::ZshConstruct(_) | Impurity::SyntaxError
                ),
                "{command}"
            );
        }
    }

    #[test]
    fn a_command_name_built_from_an_expansion_is_impure() {
        for command in [
            "$cmd args",
            "\"$cmd\" args",
            "${tool} run",
            "$(which x) run",
            "`which x` run",
            "x$y z",
            "time $cmd",
        ] {
            assert!(
                matches!(
                    impure(command),
                    Impurity::DynamicCommandName | Impurity::SyntaxError
                ),
                "{command}"
            );
        }
        // Expansions in the arguments are fine.
        pure("echo $HOME \"$PWD\" $(date)");
        // A dynamic name inside a substitution is isolated.
        pure("echo $($cmd args)");
    }

    #[test]
    fn a_command_name_with_a_literal_slash_is_a_path_whatever_it_expands_to() {
        for command in [
            "$HOME/bin/tool run",
            "\"$HOME/bin/tool\" run",
            "\"$(git rev-parse --show-toplevel)/scripts/test.sh\"",
            "${ROOT}/run.sh --all",
            "$PWD/gradlew build",
            "x$y/z",
        ] {
            let plan = pure(command);
            assert_eq!(plan.command_names, Vec::<String>::new(), "{command}");
        }
        // The slash must be literal text: one inside an expansion says nothing about the result.
        for command in [
            "${tool/a/b} run",
            "${x:-/usr/bin/y} run",
            "$(echo /bin/ls) run",
        ] {
            assert_eq!(impure(command), Impurity::DynamicCommandName, "{command}");
        }
    }

    #[test]
    fn a_command_name_that_is_not_a_plain_word_is_impure() {
        // These either fail to parse as a plain word or are assignments; none may be pure.
        for command in ["l*", "\\ls", "'a b' arg", "{a,b}", "a=b=c"] {
            assert!(!matches!(classify(command), Verdict::Pure(_)), "{command}");
        }
    }

    #[test]
    fn broken_or_blank_text_is_impure() {
        assert_eq!(impure(""), Impurity::Empty);
        assert_eq!(impure("   \n\t "), Impurity::Empty);
        assert_eq!(impure("# only a comment"), Impurity::Empty);
        assert_eq!(impure("echo \"unterminated"), Impurity::SyntaxError);
        assert_eq!(impure("if then"), Impurity::SyntaxError);
        assert_eq!(impure("a &&"), Impurity::SyntaxError);
        assert_eq!(impure("cd /x &&"), Impurity::SyntaxError);
        assert_eq!(impure("echo ${"), Impurity::SyntaxError);
        assert_eq!(impure("echo a\0b"), Impurity::SyntaxError);
        assert_eq!(
            impure(&"x".repeat(MAX_COMMAND_BYTES + 1)),
            Impurity::TooLarge
        );
        pure(&format!("echo {}", "x".repeat(MAX_COMMAND_BYTES - 10)));
    }

    #[test]
    fn arbitrary_bytes_never_panic() {
        // A deterministic spread of hostile inputs: truncated constructs, odd characters, deep
        // nesting and non-ASCII text.
        let mut inputs: Vec<String> = vec![
            "(((((((((((((((((((((((((((((((a)))))))))))))))))))))))))))))))".into(),
            "\u{0}\u{1}\u{7f}".into(),
            "echo \u{e9}\u{4e2d}\u{6587}\u{1f600}".into(),
            "cd \u{4e2d}\u{6587} && echo ok".into(),
            "<<".into(),
            "<<EOF".into(),
            "$((".into(),
            "$(".into(),
            "`".into(),
            "{".into(),
            "}".into(),
            ";".into(),
            "&&".into(),
            "|".into(),
            "\\".into(),
            "'".into(),
        ];
        for depth in 0..40 {
            inputs.push(format!("{}echo x{}", "(".repeat(depth), ")".repeat(depth)));
            inputs.push(format!("{}a{}", "$(".repeat(depth), ")".repeat(depth)));
        }
        for input in inputs {
            let _ = classify(&input);
        }
    }

    #[test]
    fn the_verdict_does_not_depend_on_surrounding_whitespace_and_comments() {
        let plain = pure("cargo test");
        for command in [
            "  cargo test  ",
            "\ncargo test\n",
            "# note\ncargo test",
            "cargo test # note",
        ] {
            assert_eq!(
                pure(command).command_names,
                plain.command_names,
                "{command}"
            );
        }
    }

    #[test]
    fn impurity_has_a_readable_reason() {
        assert_eq!(
            impure("source x").to_string(),
            "`source` changes the state of the shell that runs it"
        );
        assert_eq!(
            impure("a &").to_string(),
            "the command starts a background job with `&`"
        );
    }

    #[test]
    fn a_command_that_runs_askhuman_is_recognized_wherever_it_hides() {
        for command in [
            "AskHuman ask 'a question'",
            "askhuman --whats-next",
            "/usr/local/bin/AskHuman -q hi",
            "\"$HOME/bin/AskHuman\" ask",
            "AskHuman.exe ask",
            "AskHuman __bg wait bg-1 && AskHuman ask ok",
            "AskHuman ask ok; sh -c 'AskHuman __bg start -- make'",
            "FOO=1 AskHuman ask",
            "env FOO=1 AskHuman ask",
            "env -i -- AskHuman ask",
            "nohup AskHuman ask &",
            "time AskHuman ask",
            "command -p AskHuman ask",
            "exec AskHuman ask",
            "cd /x && AskHuman ask",
            "(AskHuman ask)",
            "echo $(AskHuman ask)",
            "AskHuman ask | tee out",
            "make && AskHuman --whats-next",
            "bash -c 'AskHuman ask'",
            "sh -lc \"AskHuman ask\"",
            "bash -c \"bash -c 'AskHuman ask'\"",
            // Even when something else is wrong with the text.
            "AskHuman ask (",
            "export A=1; AskHuman ask",
        ] {
            assert_eq!(impure(command), Impurity::RunsAskHuman, "{command}");
        }
    }

    #[test]
    fn background_manager_calls_allow_extending_the_surrounding_shell_only() {
        for command in [
            "AskHuman __bg wait bg-1",
            "cd /work && node check.js | head -2; AskHuman __bg start -- make",
            "env FOO=1 /usr/local/bin/AskHuman '__bg' status bg-1",
            "bash -lc 'AskHuman __bg start -- make'",
        ] {
            assert_eq!(
                impure(command),
                Impurity::RunsBackgroundManager,
                "{command}"
            );
        }
    }

    #[test]
    fn mentioning_askhuman_without_running_it_is_no_reason() {
        for command in [
            "cargo test --bin AskHuman",
            "grep -r AskHuman src",
            "echo AskHuman",
            "ls /Applications/AskHuman.app",
            "cat ~/.askhuman/config.json",
            "git commit -m 'AskHuman: fix'",
            "bash -c 'echo AskHuman'",
            "cargo build --manifest-path /x/AskHuman/Cargo.toml",
            "env FOO=AskHuman printenv FOO",
        ] {
            pure(command);
        }
    }

    #[test]
    fn the_category_of_an_impurity_is_a_fixed_label_without_any_of_the_command() {
        for (command, label) in [
            ("AskHuman ask secret-question", "askhuman"),
            ("   ", "empty"),
            ("echo (", "syntax_error"),
            ("cd /x &&", "syntax_error"),
            ("a &", "background"),
            ("repeat 3 echo hi", "zsh_construct"),
            ("source secret-token-file", "stateful_builtin"),
            ("export SECRET_TOKEN=abc", "stateful_construct"),
            ("SECRET_TOKEN=abc", "stateful_construct"),
            ("$SECRET_CMD arg", "dynamic_command_name"),
            ("sec$ret arg", "dynamic_command_name"),
        ] {
            let category = impure(command).category();
            assert_eq!(category, label, "{command:?}");
            assert!(!category.contains("secret") && !category.contains("SECRET"));
        }
        assert_eq!(
            Impurity::TooLarge.category(),
            "too_large",
            "a command over the size limit"
        );
        assert_eq!(Impurity::NothingToWrap.category(), "nothing_to_wrap");
        assert_eq!(
            Impurity::UnsupportedCommandName("we!rd".into()).category(),
            "unsupported_command_name"
        );
    }
}
