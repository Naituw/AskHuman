//! CLI `todo` subcommands (specs todo-whats-next D6, todo-attachments, todo-collaboration):
//! add / list / show / claim / release / note / ask-later / done / attach / detach / rm / clear /
//! help.
//!
//! The project key is the git root of the caller's cwd (`project::detect`, the same rule as the
//! reply history). Storage is read and written directly in `todos.json` (todo-whats-next D1, round
//! 9: no dependency on a live daemon, one code path on every platform).
//!
//! `add` / `list` / `show` / `claim` / `release` / `note` / `ask-later` / `done` / `attach` / `detach` / `help` run through the todo command
//! layer (`crate::todo_command`), the same one the MCP `todo` tool uses, so what a caller may do is
//! decided in one place; this file words the result for a terminal. `rm` and `clear` are the
//! person's housekeeping and still act on the store directly.

use super::print_line;
use crate::agents::AgentKind;
use crate::i18n::{self, Lang};
use crate::todo_command::{
    self, AttachmentRef, Caller, TodoAction, TodoError, TodoOutcome, TodoRef, TodoRequest,
};
use crate::todos::Actor;
use std::process::exit;

/// Entry point of `AskHuman todo <add|list|show|claim|release|note|ask-later|done|attach|detach|rm|clear|help> …`
/// (`args` excludes "todo").
pub fn dispatch(args: &[String], lang: Lang) -> ! {
    let verb = args.first().map(String::as_str);
    // The help needs no project.
    if matches!(verb, Some("help" | "-h" | "--help")) {
        print_line(&todo_command::help_text(
            args.get(1).map(String::as_str),
            lang,
        ));
        exit(0);
    }
    let project = crate::project::detect();
    if project.is_empty() {
        // cwd 都取不到（极端环境）：无法归属项目。
        eprintln!("{}cannot determine project", i18n::err_prefix(lang));
        exit(1);
    }
    match verb {
        Some("add") => {
            guard_delegated_todo("todo_add");
            add(&project, &args[1..], lang)
        }
        // 无子命令时默认 list（顺手查看）。
        Some("list") | None => {
            super::guard_silent("cli_todo", "todo_list");
            list(&project, args.get(1..).unwrap_or_default(), lang)
        }
        Some("show") => {
            super::guard_silent("cli_todo", "todo_show");
            show(&project, &args[1..], lang)
        }
        Some("claim") => {
            guard_delegated_todo("todo_claim");
            claim(&project, &args[1..], lang)
        }
        Some("release") => {
            guard_delegated_todo("todo_release");
            release(&project, &args[1..], lang)
        }
        Some("note") => {
            guard_delegated_todo("todo_note");
            note(&project, &args[1..], lang)
        }
        Some("ask-later") => {
            guard_delegated_todo("todo_ask_later");
            ask_later(&project, &args[1..], lang)
        }
        Some("done") => {
            guard_delegated_todo("todo_done");
            done(&project, &args[1..], lang)
        }
        Some("rm") => {
            guard_delegated_todo("todo_rm");
            // The verbs below do not run through the command layer, which is what brings in the
            // iCloud todo sync (a new worktree gets its todos before anything looks).
            crate::todo_sync::service::before_read(&project);
            rm(&project, &args[1..], lang)
        }
        Some("attach") => {
            guard_delegated_todo("todo_attach");
            attach(&project, &args[1..], lang)
        }
        Some("detach") => {
            guard_delegated_todo("todo_detach");
            detach(&project, &args[1..], lang)
        }
        Some("clear") => {
            guard_delegated_todo("todo_clear");
            crate::todo_sync::service::before_read(&project);
            clear(&project, &args[1..], lang)
        }
        Some(other) => {
            eprintln!(
                "{}{}",
                i18n::err_prefix(lang),
                i18n::tr(lang, "todo.unknownSubcommand").replace("{cmd}", other)
            );
            exit(1);
        }
    }
}

fn guard_delegated_todo(tool: &'static str) {
    super::guard_silent("cli_todo", tool);
    if let Some(reason) = crate::agents::external_host::env_delegated_reason() {
        let agent = super::caller_agent_hint()
            .or_else(crate::agents::detect::detect_invoking_agent)
            .map(|k| k.as_str());
        crate::agents::external_host::log_suppressed("cli_todo", agent, None, Some(tool), reason);
        eprintln!("{}", crate::agents::external_host::DELEGATED_MESSAGE);
        exit(2);
    }
}

/// Who runs this command. An Agent is told apart from a person the way `away off` does it: also by
/// the Agent host processes above this one, so a cleared environment does not turn an Agent into a
/// person.
fn caller(project: &str) -> Caller {
    let origin = super::caller_agent_hint().or_else(crate::agents::detect::detect_invoking_agent);
    let actor = if let Some(kind) = origin {
        agent_actor(kind, super::caller_context(), || {
            super::cfgio::block_on(crate::client::agents_snapshot_if_running())
        })
    } else if crate::agents::detect::has_any_agent_ancestor_from_self() {
        Actor::Agent {
            agent_kind: "unknown".to_string(),
            session_id: None,
        }
    } else {
        Actor::Human
    };
    Caller {
        project: project.to_string(),
        actor,
        origin,
        cwd: std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
    }
}

fn agent_actor(
    kind: AgentKind,
    context: super::CallerContext,
    snapshot: impl FnOnce() -> Option<serde_json::Value>,
) -> Actor {
    Actor::Agent {
        agent_kind: kind.as_str().to_string(),
        session_id: super::resolve_active_session_id(kind, &context, snapshot),
    }
}

/// Runs a request; a refusal is printed and ends the process.
fn run(project: &str, request: &TodoRequest, lang: Lang) -> TodoOutcome {
    run_as(&caller(project), request, lang)
}

/// [`run`] for a caller that is already known (the verbs that also need to know who is reading).
fn run_as(caller: &Caller, request: &TodoRequest, lang: Lang) -> TodoOutcome {
    let outcome = match todo_command::execute(caller, request) {
        Ok(outcome) => outcome,
        Err(error) => cli_error(lang, &error_message(&error, lang)),
    };
    if !request.files.is_empty() {
        warn_about_ios_files(&outcome, lang);
    }
    outcome
}

fn warn_about_ios_files(outcome: &TodoOutcome, lang: Lang) {
    let warn = |name: &str, size| {
        if let Some(warning) = super::file_attachment::oversized_ios_warning(name, size, lang) {
            eprintln!("{warning}");
        }
    };
    match outcome {
        TodoOutcome::Added { entry, .. } => {
            for file in &entry.attachments {
                warn(&file.name, file.size);
            }
        }
        TodoOutcome::Updated { entry, added, .. } => {
            for file in entry.attachments.iter().rev().take(*added) {
                warn(&file.name, file.size);
            }
        }
        TodoOutcome::Noted { item, .. } => {
            if let crate::todos::ThreadBody::Note(note) = &item.body {
                for file in &note.files {
                    warn(&file.name, file.size);
                }
            }
        }
        _ => {}
    }
}

/// The words of a refusal for a terminal. Messages that name a command say which program to run.
fn error_message(error: &TodoError, lang: Lang) -> String {
    let prog = super::help::program_name();
    match error {
        TodoError::MissingText => i18n::tr(lang, "todo.missingText").to_string(),
        TodoError::MissingNote => i18n::tr(lang, "todo.noteUsage").to_string(),
        TodoError::MissingQuestion => i18n::tr(lang, "todo.askLaterUsage").to_string(),
        TodoError::Persist => i18n::tr(lang, "todo.persistFailed").to_string(),
        TodoError::NotPending { index } => i18n::tr(lang, "todo.notPending")
            .replace("{n}", &index.to_string())
            .replace("{prog}", &prog),
        TodoError::TodoNotFound(reference) if todo_command::is_cli_position(reference) => {
            i18n::tr(lang, "todo.invalidIndex")
                .replace("{n}", reference)
                .replace("{prog}", &prog)
        }
        TodoError::TodoNotFound(reference) => i18n::tr(lang, "todo.notFound")
            .replace("{ref}", reference)
            .replace("{prog}", &prog),
        TodoError::AlreadyCompleted(id) => {
            i18n::tr(lang, "todo.alreadyCompleted").replace("{id}", id)
        }
        // A missing reference is the same mistake as a wrong one.
        TodoError::MissingTodo(_) => i18n::tr(lang, "todo.invalidIndex")
            .replace("{n}", "")
            .replace("{prog}", &prog),
        TodoError::AmbiguousTodo { prefix, matches } => i18n::tr(lang, "todo.ambiguous")
            .replace("{ref}", prefix)
            .replace("{n}", &matches.len().to_string())
            .replace("{ids}", &matches.join(", ")),
        TodoError::AttachmentNotFound(id) => {
            i18n::tr(lang, "todo.invalidAttachment").replace("{n}", id)
        }
        TodoError::Denied(todo_command::Denial::NotYourAttachment { name, .. }) => {
            i18n::tr(lang, "todo.attachmentNotYours").replace("{name}", name)
        }
        other => todo_command::error_text(other),
    }
}

fn add(project: &str, args: &[String], lang: Lang) -> ! {
    let (retired_auto, files, text) = match parse_add_args(args) {
        Ok(parsed) => parsed,
        Err(message) => cli_error(lang, &message),
    };
    if retired_auto {
        // Auto-run todos were retired; keep old prompts that still pass the flag working.
        eprintln!("{}", i18n::tr(lang, "todo.autoRetired"));
    }
    let mut request = TodoRequest::new(TodoAction::Add);
    request.text = Some(text);
    request.files = files;
    let TodoOutcome::Added { index, entry } = run(project, &request, lang) else {
        cli_error(lang, "unexpected result of todo add");
    };
    print_line(&added_text(index, &entry, lang));
    exit(0);
}

fn added_text(index: usize, entry: &crate::todos::TodoEntry, lang: Lang) -> String {
    let added = i18n::tr(lang, "todo.added")
        .replace("{n}", &index.to_string())
        .replace("{id}", &entry.id)
        .replace("{text}", &entry.text);
    format!("{added}\n{}", ref_line(entry, lang))
}

fn ref_line(entry: &crate::todos::TodoEntry, lang: Lang) -> String {
    i18n::tr(lang, "todo.showRef").replace("{ref}", &crate::todo_refs::link(&entry.text, &entry.id))
}

/// Returns `(saw_retired_auto_flag, files, text)`.
fn parse_add_args(args: &[String]) -> Result<(bool, Vec<String>, String), String> {
    let mut retired_auto = false;
    let mut files = Vec::new();
    let mut words = Vec::new();
    let mut i = 0;
    let mut text_only = false;
    while i < args.len() {
        let arg = &args[i];
        if text_only {
            words.push(arg.clone());
        } else {
            match arg.as_str() {
                "--" => text_only = true,
                "--auto" => retired_auto = true,
                "-f" | "--file" => {
                    i += 1;
                    let Some(path) = args.get(i) else {
                        return Err(format!("{arg} requires a file path"));
                    };
                    files.push(path.clone());
                }
                _ if arg.starts_with('-') => {
                    return Err(format!("unknown todo add option: {arg} (use `--` before text that starts with '-')"));
                }
                _ => words.push(arg.clone()),
            }
        }
        i += 1;
    }
    Ok((retired_auto, files, words.join(" ")))
}

fn list(project: &str, args: &[String], lang: Lang) -> ! {
    let mut with_ids = false;
    for arg in args {
        match arg.as_str() {
            "--ids" => with_ids = true,
            other => cli_error(lang, &format!("unknown todo list option: {other}")),
        }
    }
    let reader = caller(project);
    let TodoOutcome::Listed { entries, now_ms } =
        run_as(&reader, &TodoRequest::new(TodoAction::List), lang)
    else {
        cli_error(lang, "unexpected result of todo list");
    };
    if entries.is_empty() {
        print_line(i18n::tr(lang, "todo.empty"));
        exit(0);
    }
    print_line(
        &i18n::tr(lang, "todo.listHeader")
            .replace("{project}", &crate::project::display_name(project)),
    );
    for (i, entry) in entries.iter().enumerate() {
        let status = status_tag(entry, &reader.actor, now_ms, lang)
            .map(|tag| format!("  [{tag}]"))
            .unwrap_or_default();
        if with_ids {
            print_line(&format!(
                "{:>3}. [{}] {}{status}",
                i + 1,
                entry.id,
                entry.text
            ));
            // The ids are for naming a todo stably; the ref is for mentioning it to the person.
            print_line(&format!("       {}", ref_line(entry, lang)));
        } else {
            print_line(&format!("{:>3}. {}{status}", i + 1, entry.text));
        }
        for (attachment_index, attachment) in entry.attachments.iter().enumerate() {
            print_line(&attachment_line(attachment_index + 1, attachment));
        }
    }
    exit(0);
}

/// One attachment as `list` shows it, a summary; [`print_todo`] adds where the file is.
fn attachment_line(number: usize, attachment: &crate::todo_attachments::TodoAttachment) -> String {
    let unavailable = if attachment.available() {
        ""
    } else {
        " [missing]"
    };
    let storage = match attachment.storage {
        crate::todo_attachments::TodoAttachmentStorage::Managed => "managed",
        crate::todo_attachments::TodoAttachmentStorage::Reference => "reference",
    };
    format!(
        "       📎 {number}. {} ({} bytes, {storage}){unavailable}",
        attachment.name, attachment.size,
    )
}

/// `todo show <todo>`: one todo in full, which `list` only summarizes.
fn show(project: &str, args: &[String], lang: Lang) -> ! {
    if args.len() > 1 {
        cli_error(lang, i18n::tr(lang, "todo.showOneAtATime"));
    }
    let mut request = TodoRequest::new(TodoAction::Get);
    request.todo = Some(todo_ref(args.first(), lang));
    let reader = caller(project);
    match run_as(&reader, &request, lang) {
        TodoOutcome::Got {
            index,
            entry,
            now_ms,
        } => {
            print_todo(index, &entry, &reader.actor, now_ms, lang);
        }
        TodoOutcome::GotCompleted { entry } => {
            for line in completed_todo_lines(entry, lang) {
                print_line(&line);
            }
        }
        _ => cli_error(lang, "unexpected result of todo show"),
    }
    exit(0);
}

/// One todo in full: what `show` prints, and what `claim` hands to the Agent that took the todo (its
/// attachments and thread, with the answers the person gave, are what it needs to start).
fn print_todo(
    index: usize,
    entry: &crate::todos::TodoEntry,
    viewer: &Actor,
    now_ms: u64,
    lang: Lang,
) {
    for line in todo_lines(index, entry, viewer, now_ms, lang) {
        print_line(&line);
    }
}

/// The lines of [`print_todo`].
fn todo_lines(
    index: usize,
    entry: &crate::todos::TodoEntry,
    viewer: &Actor,
    now_ms: u64,
    lang: Lang,
) -> Vec<String> {
    let lines = vec![
        i18n::tr(lang, "todo.showHeader")
            .replace("{n}", &index.to_string())
            .replace("{id}", &entry.id),
        entry.text.clone(),
        status_line(entry, viewer, now_ms, lang),
    ];
    todo_details(lines, entry, lang)
}

fn completed_todo_lines(entry: crate::todos::DoneTodoEntry, lang: Lang) -> Vec<String> {
    let mut lines = vec![
        i18n::tr(lang, "todo.completedHeader").replace("{id}", &entry.id),
        entry.text.clone(),
        i18n::tr(lang, "todo.completedAt")
            .replace("{time}", &todo_command::absolute_time(entry.done_at_ms)),
    ];
    if let Some(by) = &entry.done_by {
        lines.push(
            i18n::tr(lang, "todo.completedBy")
                .replace("{who}", &todo_command::actor_label(by, lang)),
        );
    }
    todo_details(lines, &entry.into(), lang)
}

fn todo_details(
    mut lines: Vec<String>,
    entry: &crate::todos::TodoEntry,
    lang: Lang,
) -> Vec<String> {
    lines.push(ref_line(entry, lang));
    if let Some(agent) = entry.agent_kind.as_deref() {
        lines.push(i18n::tr(lang, "todo.showOrigin").replace("{agent}", agent));
    }
    if let Some(stamp) = i64::try_from(entry.created_at_ms / 1000)
        .ok()
        .filter(|seconds| *seconds > 0)
        .and_then(crate::local_time::absolute)
    {
        lines.push(i18n::tr(lang, "todo.showAdded").replace("{time}", &stamp));
    }
    if entry.attachments.is_empty() {
        lines.push(i18n::tr(lang, "todo.showNoAttachments").to_string());
    } else {
        lines.push(i18n::tr(lang, "todo.showAttachments").to_string());
        for (attachment_index, attachment) in entry.attachments.iter().enumerate() {
            lines.push(attachment_line(attachment_index + 1, attachment));
            // The one that took the todo reads its files: say where they are (a missing one says so on
            // the line above).
            lines.push(format!(
                "          {}",
                i18n::tr(lang, "todo.attachmentPath").replace("{path}", &attachment.path)
            ));
        }
    }
    if !entry.thread.is_empty() {
        lines.push(
            i18n::tr(lang, "todo.showThread").replace("{n}", &entry.thread.len().to_string()),
        );
        lines.extend(todo_command::thread_lines(&entry.thread, lang));
    }
    lines
}

/// The short tag `list` puts after a todo that is not simply waiting.
fn status_tag(
    entry: &crate::todos::TodoEntry,
    viewer: &Actor,
    now_ms: u64,
    lang: Lang,
) -> Option<String> {
    use todo_command::TodoStatus;
    match todo_command::status_of(entry, viewer, now_ms) {
        TodoStatus::Pending => todo_command::person_replied(entry, viewer, now_ms)
            .then(|| i18n::tr(lang, "todo.tagReplied").to_string()),
        TodoStatus::ReminderOnly => Some(i18n::tr(lang, "todo.tagReminder").to_string()),
        TodoStatus::WaitingForHuman(_) => Some(i18n::tr(lang, "todo.tagWaiting").to_string()),
        TodoStatus::ClaimedByYou(_) => Some(i18n::tr(lang, "todo.tagClaimedByYou").to_string()),
        TodoStatus::ClaimedByOther(claim) => Some(
            i18n::tr(lang, "todo.tagClaimed")
                .replace("{who}", &todo_command::describe_actor(&claim.by)),
        ),
    }
}

/// The full status line `show` prints.
fn status_line(entry: &crate::todos::TodoEntry, viewer: &Actor, now_ms: u64, lang: Lang) -> String {
    use todo_command::TodoStatus;
    let times = |claim: &crate::todos::Claim| {
        (
            todo_command::absolute_time(claim.at_ms),
            todo_command::absolute_time(claim.lease_until_ms),
        )
    };
    match todo_command::status_of(entry, viewer, now_ms) {
        TodoStatus::Pending => i18n::tr(lang, "todo.statusPending").to_string(),
        TodoStatus::ReminderOnly => i18n::tr(lang, "todo.statusReminder").to_string(),
        TodoStatus::WaitingForHuman(waiting) => i18n::tr(lang, "todo.statusWaiting")
            .replace("{since}", &todo_command::absolute_time(waiting.asked_at_ms))
            .replace("{question}", waiting.question.lines().next().unwrap_or("")),
        TodoStatus::ClaimedByYou(claim) => {
            let (since, until) = times(&claim);
            i18n::tr(lang, "todo.statusClaimedByYou")
                .replace("{since}", &since)
                .replace("{until}", &until)
        }
        TodoStatus::ClaimedByOther(claim) => {
            let (since, until) = times(&claim);
            i18n::tr(lang, "todo.statusClaimed")
                .replace("{who}", &todo_command::describe_actor(&claim.by))
                .replace("{since}", &since)
                .replace("{until}", &until)
        }
    }
}

/// `todo claim <todo>`: an Agent takes a todo so that no other Agent starts it. The todo stays in
/// the queue, labelled as in progress.
fn claim(project: &str, args: &[String], lang: Lang) -> ! {
    if args.len() > 1 {
        cli_error(lang, i18n::tr(lang, "todo.claimOneAtATime"));
    }
    let mut request = TodoRequest::new(TodoAction::Claim);
    request.todo = Some(todo_ref(args.first(), lang));
    let claimer = caller(project);
    let TodoOutcome::Claimed {
        index,
        entry,
        claim,
        renewed,
        now_ms,
    } = run_as(&claimer, &request, lang)
    else {
        cli_error(lang, "unexpected result of todo claim");
    };
    let key = if renewed {
        "todo.claimRenewed"
    } else {
        "todo.claimed"
    };
    print_line(
        &i18n::tr(lang, key)
            .replace("{n}", &index.to_string())
            .replace("{text}", &entry.text)
            .replace(
                "{until}",
                &todo_command::absolute_time(claim.lease_until_ms),
            ),
    );
    // The todo in full, as `show` prints it: spec todo-collaboration says a claim hands over the
    // whole todo with the answers the person gave since it was asked.
    print_todo(index, &entry, &claimer.actor, now_ms, lang);
    exit(0);
}

/// `todo release <todo>`: gives a claimed todo back to the queue.
fn release(project: &str, args: &[String], lang: Lang) -> ! {
    if args.len() > 1 {
        cli_error(lang, i18n::tr(lang, "todo.releaseOneAtATime"));
    }
    let mut request = TodoRequest::new(TodoAction::Release);
    request.todo = Some(todo_ref(args.first(), lang));
    let TodoOutcome::Released {
        index,
        entry,
        released,
    } = run(project, &request, lang)
    else {
        cli_error(lang, "unexpected result of todo release");
    };
    let key = if released.is_some() {
        "todo.released"
    } else {
        "todo.releaseNothing"
    };
    print_line(
        &i18n::tr(lang, key)
            .replace("{n}", &index.to_string())
            .replace("{text}", &entry.text),
    );
    exit(0);
}

/// `todo note <todo> [-f <file>]... <text>`: writes progress or a result on a todo's thread. Files are
/// attached to the todo and named in the note.
fn note(project: &str, args: &[String], lang: Lang) -> ! {
    let Some(reference) = args.first() else {
        cli_error(lang, i18n::tr(lang, "todo.noteUsage"));
    };
    let (files, text) = match parse_note_args(&args[1..]) {
        Ok(parsed) => parsed,
        Err(message) => cli_error(lang, &message),
    };
    let mut request = TodoRequest::new(TodoAction::Note);
    request.todo = Some(todo_ref(Some(reference), lang));
    request.text = Some(text.clone());
    request.files = files;
    let TodoOutcome::Noted { index, entry, .. } = run(project, &request, lang) else {
        cli_error(lang, "unexpected result of todo note");
    };
    let message = match index {
        Some(index) => i18n::tr(lang, "todo.noted").replace("{n}", &index.to_string()),
        None => i18n::tr(lang, "todo.notedCompleted").replace("{id}", &entry.id),
    };
    print_line(&message.replace("{text}", text.trim()));
    exit(0);
}

/// `(files, text)` of `todo note`.
fn parse_note_args(args: &[String]) -> Result<(Vec<String>, String), String> {
    let mut files = Vec::new();
    let mut words = Vec::new();
    let mut text_only = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if text_only {
            words.push(arg.clone());
        } else {
            match arg.as_str() {
                "--" => text_only = true,
                "-f" | "--file" => {
                    i += 1;
                    let Some(path) = args.get(i) else {
                        return Err(format!("{arg} requires a file path"));
                    };
                    files.push(path.clone());
                }
                _ if arg.starts_with('-') => {
                    return Err(format!(
                        "unknown todo note option: {arg} (use `--` before text that starts with '-')"
                    ));
                }
                _ => words.push(arg.clone()),
            }
        }
        i += 1;
    }
    Ok((files, words.join(" ")))
}

/// `todo ask-later <todo> -q <question> [-o <option>]... [-o! <option>]...`: leaves the person a
/// question on the todo and does not wait for the answer.
fn ask_later(project: &str, args: &[String], lang: Lang) -> ! {
    let Some(reference) = args.first() else {
        cli_error(lang, i18n::tr(lang, "todo.askLaterUsage"));
    };
    let (question, options) = match parse_ask_later_args(&args[1..]) {
        Ok(parsed) => parsed,
        Err(message) => cli_error(lang, &message),
    };
    let mut request = TodoRequest::new(TodoAction::AskLater);
    request.todo = Some(todo_ref(Some(reference), lang));
    request.text = Some(question.clone());
    request.options = options;
    let TodoOutcome::Asked { index, .. } = run(project, &request, lang) else {
        cli_error(lang, "unexpected result of todo ask-later");
    };
    // The daemon is what puts the question in front of the person (a card), so one has to be running.
    // Best effort: the question is on the thread whatever happens, and the next daemon shows it.
    let _ = super::cfgio::block_on(crate::client::ensure_running());
    print_line(
        &i18n::tr(lang, "todo.asked")
            .replace("{n}", &index.to_string())
            .replace("{text}", question.trim()),
    );
    exit(0);
}

/// `(question, options)` of `todo ask-later`: the flags of `ask` (`-q`, `-o`, `-o!`); the question may
/// also be the words that follow the todo.
fn parse_ask_later_args(
    args: &[String],
) -> Result<(String, Vec<crate::todos::AskedOption>), String> {
    let mut flagged: Option<String> = None;
    let mut words: Vec<String> = Vec::new();
    let mut options = Vec::new();
    let mut text_only = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if text_only {
            words.push(arg.clone());
            i += 1;
            continue;
        }
        let recommended = match arg.as_str() {
            "--" => {
                text_only = true;
                i += 1;
                continue;
            }
            "-q" | "--question" => None,
            "-o" | "--option" => Some(false),
            "-o!" | "--option!" => Some(true),
            _ if arg.starts_with('-') => {
                return Err(format!(
                    "unknown todo ask-later option: {arg} (use `--` before text that starts with '-')"
                ));
            }
            _ => {
                words.push(arg.clone());
                i += 1;
                continue;
            }
        };
        i += 1;
        let Some(value) = args.get(i) else {
            return Err(format!("{arg} requires a value"));
        };
        match recommended {
            None if flagged.is_some() => {
                return Err("todo ask-later takes one question".to_string());
            }
            None => flagged = Some(value.clone()),
            Some(recommended) => {
                options.push(crate::todos::AskedOption::new(value.clone(), recommended))
            }
        }
        i += 1;
    }
    let question = match (flagged, words.is_empty()) {
        (Some(question), true) => question,
        (None, false) => words.join(" "),
        (Some(_), false) => {
            return Err("give the question once: either after -q or as plain words".to_string())
        }
        (None, true) => String::new(),
    };
    Ok((question, options))
}

/// `todo done <todo>`: the Agent-side twin of ticking the checkbox in the Todos window. The todo
/// leaves the queue and is kept in the restorable execution history, unlike `rm`, which forgets
/// it. One todo per call: an extra argument silently ignored would read as "all done", and the
/// remaining numbers shift after every completion anyway.
fn done(project: &str, args: &[String], lang: Lang) -> ! {
    if args.len() > 1 {
        cli_error(lang, i18n::tr(lang, "todo.doneOneAtATime"));
    }
    let mut request = TodoRequest::new(TodoAction::Done);
    request.todo = Some(todo_ref(args.first(), lang));
    let TodoOutcome::Done { index, entry } = run(project, &request, lang) else {
        cli_error(lang, "unexpected result of todo done");
    };
    print_line(
        &i18n::tr(lang, "todo.completed")
            .replace("{n}", &index.to_string())
            .replace("{text}", &entry.text),
    );
    exit(0);
}

fn attach(project: &str, args: &[String], lang: Lang) -> ! {
    let reference = todo_ref(args.first(), lang);
    let mut paths = Vec::new();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-f" | "--file" => {
                i += 1;
                let Some(path) = args.get(i) else {
                    cli_error(lang, "-f/--file requires a file path");
                };
                paths.push(path.clone());
            }
            other => cli_error(lang, &format!("unexpected todo attach argument: {other}")),
        }
        i += 1;
    }
    if paths.is_empty() {
        cli_error(lang, "todo attach requires at least one -f/--file path");
    }
    let mut request = TodoRequest::new(TodoAction::Update);
    request.todo = Some(reference);
    request.files = paths;
    print_updated(run(project, &request, lang))
}

fn detach(project: &str, args: &[String], lang: Lang) -> ! {
    let reference = todo_ref(args.first(), lang);
    let removals: Vec<AttachmentRef> = args
        .iter()
        .skip(1)
        .map(|raw| match raw.parse::<usize>() {
            Ok(number) => AttachmentRef::Number(number),
            Err(_) => AttachmentRef::Id(raw.clone()),
        })
        .collect();
    if removals.is_empty() {
        cli_error(lang, "todo detach requires at least one attachment number");
    }
    let mut request = TodoRequest::new(TodoAction::Update);
    request.todo = Some(reference);
    request.remove_attachments = removals;
    print_updated(run(project, &request, lang))
}

fn print_updated(outcome: TodoOutcome) -> ! {
    let TodoOutcome::Updated { index, entry, .. } = outcome else {
        eprintln!("unexpected result of todo update");
        exit(1);
    };
    print_line(&format!(
        "Updated todo #{index}: {} attachment(s)",
        entry.attachments.len()
    ));
    exit(0);
}

/// The todo a command names: its number in `todo list`, its id, or the start of its id.
fn todo_ref(raw: Option<&String>, lang: Lang) -> TodoRef {
    TodoRef::from_cli(raw.map(String::as_str).unwrap_or(""))
        .unwrap_or_else(|error| cli_error(lang, &error_message(&error, lang)))
}

fn cli_error(lang: Lang, message: &str) -> ! {
    eprintln!("{}{message}", i18n::err_prefix(lang));
    exit(1)
}

fn rm(project: &str, args: &[String], lang: Lang) -> ! {
    let reference = todo_ref(args.first(), lang);
    let (index, entry) = todo_command::Store::account()
        .pending(project, &reference)
        .unwrap_or_else(|error| cli_error(lang, &error_message(&error, lang)));
    // 并发下条目可能已被别处删除（best-effort，与 D11 一致）：仍按成功报告，最终状态一致。
    if let Err(error) = crate::todos::remove_checked(project, &entry.id) {
        cli_error(lang, &error.to_string());
    }
    print_line(
        &i18n::tr(lang, "todo.removed")
            .replace("{n}", &index.to_string())
            .replace("{text}", &entry.text),
    );
    exit(0);
}

fn clear(project: &str, args: &[String], lang: Lang) -> ! {
    let entries = crate::todos::list(project);
    if entries.is_empty() {
        print_line(i18n::tr(lang, "todo.empty"));
        exit(0);
    }
    // 交互确认（D6：clear 需确认），`--yes`/`-y` 跳过（脚本用）。
    let skip_confirm = args.iter().any(|a| a == "--yes" || a == "-y");
    if !skip_confirm && !confirm_clear(entries.len(), lang) {
        print_line(i18n::tr(lang, "todo.clearAborted"));
        exit(0);
    }
    let removed = match crate::todos::clear_checked(project) {
        Ok(removed) => removed,
        Err(error) => cli_error(lang, &error.to_string()),
    };
    print_line(&i18n::tr(lang, "todo.cleared").replace("{n}", &removed.to_string()));
    exit(0);
}

/// 读取一行确认（y/yes 才通过）；stdin 不可读 / EOF 视为取消。
fn confirm_clear(count: usize, lang: Lang) -> bool {
    use std::io::{BufRead, Write};
    let prompt = i18n::tr(lang, "todo.clearConfirm").replace("{n}", &count.to_string());
    let mut out = std::io::stdout();
    let _ = write!(out, "{prompt}").and_then(|_| out.flush());
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line).is_err() {
        return false;
    }
    matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CHAT: &str = "ab123456-1234-4321-8123-123456789012";
    const OTHER: &str = "bc123456-1234-4321-8123-123456789012";

    fn antigravity(id: &str, snapshot: Option<serde_json::Value>) -> Actor {
        let context = super::super::caller_context_from_env(&std::collections::HashMap::from([(
            "ANTIGRAVITY_CONVERSATION_ID".into(),
            id.into(),
        )]));
        agent_actor(AgentKind::Antigravity, context, || snapshot)
    }

    #[test]
    fn only_a_live_antigravity_match_confirms_the_environment_candidate() {
        for state in ["working", "idle"] {
            let snapshot = json!([{"kind":"antigravity", "sessionId":CHAT, "state":state}]);
            assert_eq!(
                antigravity(&CHAT.to_uppercase(), Some(snapshot)),
                Actor::Agent {
                    agent_kind: "antigravity".into(),
                    session_id: Some(CHAT.into()),
                }
            );
        }
        let misses = json!([
            {"kind":"antigravity", "sessionId":CHAT, "state":"ended"},
            {"kind":"codex", "sessionId":CHAT, "state":"working"},
            {"kind":"antigravity", "sessionId":OTHER, "state":"idle"}
        ]);
        for snapshot in [None, Some(misses)] {
            assert_eq!(
                antigravity(CHAT, snapshot),
                Actor::Agent {
                    agent_kind: "antigravity".into(),
                    session_id: None,
                }
            );
        }
    }

    #[test]
    fn an_authoritative_session_needs_no_snapshot() {
        let context = super::super::CallerContext {
            agent_session_id: Some(CHAT.into()),
            ..Default::default()
        };
        let actor = agent_actor(AgentKind::Antigravity, context, || panic!("unexpected IPC"));
        assert_eq!(
            actor,
            Actor::Agent {
                agent_kind: "antigravity".into(),
                session_id: Some(CHAT.into()),
            }
        );
    }

    #[test]
    fn another_active_antigravity_session_cannot_renew_or_release_a_claim() {
        use crate::todos;
        let snapshot = json!([
            {"kind":"antigravity", "sessionId":CHAT, "state":"working"},
            {"kind":"antigravity", "sessionId":OTHER, "state":"working"}
        ]);
        let owner = antigravity(CHAT, Some(snapshot.clone()));
        let other = antigravity(OTHER, Some(snapshot));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("todos.json");
        let lock = dir.path().join("todos.lock");
        let id = todos::add_at(&path, &lock, "p", "task").unwrap().id;
        let claim = todos::claim_at(&path, &lock, "p", &id, &owner, 100, 1000)
            .unwrap()
            .claim;
        assert_eq!(
            todos::claim_at(&path, &lock, "p", &id, &other, 200, 1000),
            Err(todos::ClaimError::Taken(claim.clone()))
        );
        assert_eq!(
            todos::release_at(&path, &lock, "p", &id, &other, 200),
            Err(todos::ReleaseError::HeldByOther(claim))
        );
    }

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn add_reports_the_stored_id_and_a_copyable_reference() {
        let entry = crate::todos::TodoEntry {
            id: "todo-42".into(),
            text: "Review [draft]".into(),
            ..Default::default()
        };
        for (lang, header, label) in [
            (Lang::En, "Added todo", "Ref: "),
            (Lang::Zh, "已添加待办", "引用："),
        ] {
            assert_eq!(
                added_text(3, &entry, lang),
                format!("{header} #3 (id: todo-42): Review [draft]\n{label}[Review (draft)](askhuman://todo/todo-42)")
            );
        }
    }

    #[test]
    fn add_parser_supports_repeated_files_and_dash_text() {
        let parsed = parse_add_args(&args(&[
            "-f", "a.md", "--file", "b.png", "--", "-leading", "task",
        ]))
        .unwrap();
        assert!(!parsed.0, "no retired flag was passed");
        assert_eq!(parsed.1, vec!["a.md", "b.png"]);
        assert_eq!(parsed.2, "-leading task");
    }

    #[test]
    fn add_parser_still_accepts_the_retired_auto_flag_and_reports_it() {
        let parsed = parse_add_args(&args(&["--auto", "task"])).unwrap();
        assert!(parsed.0, "the caller is told the flag was ignored");
        assert_eq!(parsed.2, "task");
    }

    #[test]
    fn add_parser_rejects_missing_file_value_and_unknown_flags() {
        assert!(parse_add_args(&args(&["task", "-f"])).is_err());
        assert!(parse_add_args(&args(&["--wat", "task"])).is_err());
    }

    #[test]
    fn note_parser_takes_files_words_and_dash_text() {
        let (files, text) = parse_note_args(&args(&[
            "-f", "a.log", "--file", "b.png", "build", "is", "green",
        ]))
        .unwrap();
        assert_eq!(files, vec!["a.log", "b.png"]);
        assert_eq!(text, "build is green");
        let (no_files, dashed) = parse_note_args(&args(&["--", "-5%", "faster"])).unwrap();
        assert!(no_files.is_empty());
        assert_eq!(dashed, "-5% faster");
        assert!(parse_note_args(&args(&["x", "-f"])).is_err());
        assert!(parse_note_args(&args(&["--wat", "x"])).is_err());
        // No words is left for the command layer to refuse, so that its wording is shared.
        assert_eq!(parse_note_args(&args(&["-f", "a.log"])).unwrap().1, "");
    }

    #[test]
    fn ask_later_parser_follows_the_flags_of_ask() {
        use crate::todos::AskedOption;
        let (question, options) =
            parse_ask_later_args(&args(&["-q", "Release now?", "-o!", "Yes", "-o", "No"])).unwrap();
        assert_eq!(question, "Release now?");
        assert_eq!(
            options,
            vec![AskedOption::new("Yes", true), AskedOption::new("No", false)]
        );
        // The question may be plain words after the todo, with or without options.
        let (plain, none) = parse_ask_later_args(&args(&["Release", "now?"])).unwrap();
        assert_eq!(plain, "Release now?");
        assert!(none.is_empty());
        let (mixed, one) =
            parse_ask_later_args(&args(&["Release", "now?", "--option", "Yes"])).unwrap();
        assert_eq!(mixed, "Release now?");
        assert_eq!(one, vec![AskedOption::new("Yes", false)]);
        // The question is given once, one way.
        assert!(parse_ask_later_args(&args(&["-q", "a", "-q", "b"])).is_err());
        assert!(parse_ask_later_args(&args(&["-q", "a", "b"])).is_err());
        assert!(parse_ask_later_args(&args(&["-q"])).is_err());
        assert!(parse_ask_later_args(&args(&["--wat", "x"])).is_err());
        assert_eq!(parse_ask_later_args(&args(&["-o", "Yes"])).unwrap().0, "");
    }

    #[test]
    fn thread_refusals_are_worded_for_the_terminal_in_both_languages() {
        use crate::todos::{Actor, ThreadError, Waiting};
        let waiting = Waiting {
            item_id: "i".into(),
            asked_at_ms: 1_800_000_000_000,
            asked_by: Actor::Human,
            question: "Release now?".into(),
            open: 1,
        };
        for lang in [Lang::En, Lang::Zh] {
            let usage = error_message(&TodoError::MissingNote, lang);
            assert!(usage.contains("note"), "{usage}");
            let ask = error_message(&TodoError::MissingQuestion, lang);
            assert!(ask.contains("ask-later"), "{ask}");
            let waits = error_message(
                &TodoError::WaitingForHuman {
                    text: "write docs".into(),
                    waiting: Box::new(waiting.clone()),
                },
                lang,
            );
            assert!(waits.contains("Release now?"), "{waits}");
            let long = error_message(
                &TodoError::Thread(ThreadError::TooLong { limit: 4000 }),
                lang,
            );
            assert!(long.contains("4000"), "{long}");
            for text in [usage, ask, waits, long] {
                assert!(!text.contains('{'), "{text}");
            }
        }
    }

    #[test]
    fn a_refusal_is_worded_for_the_terminal_in_both_languages() {
        for lang in [Lang::En, Lang::Zh] {
            // A number that names no todo, an id that names none, an id start that fits several.
            let number = error_message(&TodoError::TodoNotFound("7".into()), lang);
            assert!(
                number.contains('7') && number.contains("todo list"),
                "{number}"
            );
            let id = error_message(&TodoError::TodoNotFound("a1b2c3".into()), lang);
            assert!(id.contains("a1b2c3") && id.contains("todo list"), "{id}");
            let several = error_message(
                &TodoError::AmbiguousTodo {
                    prefix: "a1b2".into(),
                    matches: vec!["a1b2-1".into(), "a1b2-2".into()],
                },
                lang,
            );
            assert!(
                several.contains("a1b2-1, a1b2-2") && several.contains('2'),
                "{several}"
            );
            let denied = error_message(
                &TodoError::Denied(todo_command::Denial::NotYourAttachment {
                    name: "spec.pdf".into(),
                    id: "att".into(),
                }),
                lang,
            );
            assert!(denied.contains("spec.pdf"), "{denied}");
            // No placeholder is left unfilled.
            for text in [number, id, several, denied] {
                assert!(!text.contains('{'), "{text}");
            }
        }
    }

    #[test]
    fn the_list_tags_a_todo_the_human_replied_on_for_an_agent_only() {
        use crate::todos::{Note, ThreadBody, ThreadItem, TodoEntry};
        let agent = Actor::Agent {
            agent_kind: "cursor".into(),
            session_id: Some("s1".into()),
        };
        let note = |at_ms: u64, by: &Actor| ThreadItem {
            id: format!("note-{at_ms}"),
            at_ms,
            by: by.clone(),
            body: ThreadBody::Note(Note {
                text: "progress".into(),
                files: Vec::new(),
            }),
            remote: false,
        };
        let mut entry = TodoEntry {
            id: "todo-1".into(),
            text: "ship it".into(),
            thread: vec![note(1_000, &agent)],
            ..Default::default()
        };
        let tag =
            |entry: &TodoEntry, viewer: &Actor, lang: Lang| status_tag(entry, viewer, 5_000, lang);

        // Only an Agent has written, so nobody has replied.
        assert_eq!(tag(&entry, &agent, Lang::En), None);

        // The person writes back: an Agent reading the list is told, in its own language.
        entry.thread.push(note(2_000, &Actor::Human));
        let english = tag(&entry, &agent, Lang::En).unwrap();
        assert!(
            english.contains("the human replied") && english.contains("`todo show`"),
            "{english}"
        );
        assert!(tag(&entry, &agent, Lang::Zh)
            .unwrap()
            .contains("人类在上一条 Agent 留言之后回复了"));
        // A person reading the list is not told what an Agent is told.
        assert_eq!(tag(&entry, &Actor::Human, Lang::En), None);

        // An Agent's newer note has taken the reply up: nobody waits any more.
        entry.thread.push(note(3_000, &agent));
        assert_eq!(tag(&entry, &agent, Lang::En), None);
    }

    #[test]
    fn show_and_claim_say_where_the_files_are_and_list_stays_a_summary() {
        use crate::todo_attachments::{TodoAttachment, TodoAttachmentStorage};
        use crate::todos::TodoEntry;
        let attachment = |name: &str, storage, path: &str| TodoAttachment {
            id: format!("id-{name}"),
            name: name.into(),
            size: 12,
            is_image: false,
            source_path: "/somewhere/else.txt".into(),
            path: path.into(),
            storage,
            thumbnail_path: None,
            source_modified_ms: None,
            added_by: None,
        };
        let entry = TodoEntry {
            id: "todo-1".into(),
            text: "read these".into(),
            attachments: vec![
                attachment(
                    "info.txt",
                    TodoAttachmentStorage::Managed,
                    "/state/todo-attachments/t1/info.txt",
                ),
                attachment(
                    "huge.bin",
                    TodoAttachmentStorage::Reference,
                    "/work/huge.bin",
                ),
            ],
            ..Default::default()
        };
        let viewer = Actor::Agent {
            agent_kind: "cursor".into(),
            session_id: Some("s1".into()),
        };

        let english = todo_lines(1, &entry, &viewer, 5_000, Lang::En).join("\n");
        // The managed copy is what an Agent reads, whether or not the original is still where it was;
        // a file that is not there says so on its own line.
        assert!(
            english.contains("path: /state/todo-attachments/t1/info.txt")
                && english.contains("path: /work/huge.bin"),
            "{english}"
        );
        assert!(english.contains("huge.bin (12 bytes, reference) [missing]"));
        assert!(!english.contains("/somewhere/else.txt"));
        let chinese = todo_lines(1, &entry, &viewer, 5_000, Lang::Zh).join("\n");
        assert!(chinese.contains("路径：/work/huge.bin"), "{chinese}");

        let completed = crate::todos::DoneTodoEntry {
            id: entry.id.clone(),
            text: entry.text.clone(),
            attachments: entry.attachments.clone(),
            done_by: Some(viewer),
            done_at_ms: 5_000,
            thread: vec![crate::todos::ThreadItem {
                id: "note".into(),
                at_ms: 6_000,
                by: Actor::Human,
                remote: false,
                body: crate::todos::ThreadBody::Note(crate::todos::Note {
                    text: "Read the report".into(),
                    files: vec![],
                }),
            }],
            ..Default::default()
        };
        for (lang, label) in [(Lang::En, "Completed todo"), (Lang::Zh, "已完成待办")] {
            let shown = completed_todo_lines(completed.clone(), lang).join("\n");
            for part in [
                label,
                "todo-1",
                "cursor",
                "Read the report",
                "/work/huge.bin",
                &todo_command::absolute_time(5_000),
            ] {
                assert!(shown.contains(part), "{shown}");
            }
            assert!(!shown.contains("#1"));
        }

        // `list` prints the same attachments by `attachment_line` alone: no path.
        let summary = attachment_line(1, &entry.attachments[0]);
        assert!(!summary.contains("/state/"), "{summary}");
    }
}
