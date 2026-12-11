//! CLI `todo` 子命令（spec todo-whats-next D6 + todo-attachments）：
//! add / list / done / attach / detach / rm / clear.
//!
//! 项目 key 取调用 cwd 的 git 根（`project::detect`，与回复历史同规则）；
//! 存储直读直写 `todos.json`（D1 第 9 轮定案，不依赖 daemon 存活，跨平台同一套代码）。

use super::print_line;
use crate::i18n::{self, Lang};
use std::process::exit;

/// Entry point of `AskHuman todo <add|list|done|attach|detach|rm|clear> …` (`args` excludes "todo").
pub fn dispatch(args: &[String], lang: Lang) -> ! {
    let project = crate::project::detect();
    if project.is_empty() {
        // cwd 都取不到（极端环境）：无法归属项目。
        eprintln!("{}cannot determine project", i18n::err_prefix(lang));
        exit(1);
    }
    // iCloud todo sync: a new worktree gets its todos before any of the commands below look.
    crate::todo_sync::service::before_read(&project);
    match args.first().map(String::as_str) {
        Some("add") => {
            guard_delegated_todo("todo_add");
            add(&project, &args[1..], lang)
        }
        // 无子命令时默认 list（顺手查看）。
        Some("list") | None => list(&project, lang),
        Some("done") => {
            guard_delegated_todo("todo_done");
            done(&project, &args[1..], lang)
        }
        Some("rm") => {
            guard_delegated_todo("todo_rm");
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
    if let Some(reason) = crate::agents::external_host::env_delegated_reason() {
        let agent = super::caller_agent_hint()
            .or_else(crate::agents::detect::detect_invoking_agent)
            .map(|k| k.as_str());
        crate::agents::external_host::log_suppressed("cli_todo", agent, None, Some(tool), reason);
        eprintln!("{}", crate::agents::external_host::DELEGATED_MESSAGE);
        exit(2);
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
    let agent = super::caller_agent_hint().or_else(crate::agents::detect::detect_invoking_agent);
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let added = crate::todos::add_with_attachments(project, &text, agent, &files, &cwd);
    let entry = match added {
        Ok(entry) => entry,
        Err(crate::todos::AddError::EmptyInput) => {
            eprintln!(
                "{}{}",
                i18n::err_prefix(lang),
                i18n::tr(lang, "todo.missingText")
            );
            exit(1);
        }
        Err(crate::todos::AddError::Persist) => {
            eprintln!(
                "{}{}",
                i18n::err_prefix(lang),
                i18n::tr(lang, "todo.persistFailed")
            );
            exit(1);
        }
        Err(crate::todos::AddError::Attachment(message)) => {
            cli_error(lang, &message);
        }
    };
    // Prefer the real 1-based index of the new id (never report #0 on a hollow write).
    let n = crate::todos::index_of(project, &entry.id).unwrap_or(0);
    if n == 0 {
        eprintln!(
            "{}{}",
            i18n::err_prefix(lang),
            i18n::tr(lang, "todo.persistFailed")
        );
        exit(1);
    }
    print_line(
        &i18n::tr(lang, "todo.added")
            .replace("{n}", &n.to_string())
            .replace("{text}", text.trim()),
    );
    exit(0);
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

fn list(project: &str, lang: Lang) -> ! {
    let entries = crate::todos::list(project);
    if entries.is_empty() {
        print_line(i18n::tr(lang, "todo.empty"));
        exit(0);
    }
    print_line(
        &i18n::tr(lang, "todo.listHeader")
            .replace("{project}", &crate::project::display_name(project)),
    );
    for (i, entry) in entries.iter().enumerate() {
        print_line(&format!("{:>3}. {}", i + 1, entry.text));
        for (attachment_index, attachment) in entry.attachments.iter().enumerate() {
            let unavailable = if attachment.available() {
                ""
            } else {
                " [missing]"
            };
            let storage = match attachment.storage {
                crate::todo_attachments::TodoAttachmentStorage::Managed => "managed",
                crate::todo_attachments::TodoAttachmentStorage::Reference => "reference",
            };
            print_line(&format!(
                "       📎 {}. {} ({} bytes, {storage}){unavailable}",
                attachment_index + 1,
                attachment.name,
                attachment.size,
            ));
        }
    }
    exit(0);
}

/// `todo done <n>`: the Agent-side twin of ticking the checkbox in the Todos window. The todo
/// leaves the queue and is kept in the restorable execution history, unlike `rm`, which forgets
/// it. One number per call: an extra number silently ignored would read as "all done", and the
/// remaining numbers shift after every completion anyway.
fn done(project: &str, args: &[String], lang: Lang) -> ! {
    if args.len() > 1 {
        cli_error(lang, i18n::tr(lang, "todo.doneOneAtATime"));
    }
    let (entry, index) = todo_by_index(project, args.first().map(String::as_str), lang);
    match crate::todos::complete_checked(project, &entry.id) {
        Ok(Some(done)) => {
            print_line(
                &i18n::tr(lang, "todo.completed")
                    .replace("{n}", &index.to_string())
                    .replace("{text}", &done.text),
            );
            exit(0);
        }
        // Completed or removed elsewhere between reading the queue and committing: say so
        // instead of reporting a success that never happened here.
        Ok(None) => cli_error(
            lang,
            &i18n::tr(lang, "todo.notPending")
                .replace("{n}", &index.to_string())
                .replace("{prog}", &super::help::program_name()),
        ),
        Err(error) => cli_error(lang, &error.to_string()),
    }
}

fn attach(project: &str, args: &[String], lang: Lang) -> ! {
    let (entry, index) = todo_by_index(project, args.first().map(String::as_str), lang);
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
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    match crate::todos::update_attachment_ids(project, &entry.id, &paths, &[], &cwd) {
        Ok(updated) => {
            print_line(&format!(
                "Updated todo #{index}: {} attachment(s)",
                updated.attachments.len()
            ));
            exit(0);
        }
        Err(error) => cli_error(lang, &error.to_string()),
    }
}

fn detach(project: &str, args: &[String], lang: Lang) -> ! {
    let (entry, index) = todo_by_index(project, args.first().map(String::as_str), lang);
    let mut positions = Vec::new();
    for raw in args.iter().skip(1) {
        let Some(position) = raw
            .parse::<usize>()
            .ok()
            .filter(|position| (1..=entry.attachments.len()).contains(position))
        else {
            cli_error(lang, &format!("invalid attachment number: {raw}"));
        };
        if !positions.contains(&position) {
            positions.push(position);
        }
    }
    if positions.is_empty() {
        cli_error(lang, "todo detach requires at least one attachment number");
    }
    let ids: Vec<String> = positions
        .iter()
        .map(|position| entry.attachments[*position - 1].id.clone())
        .collect();
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    match crate::todos::update_attachment_ids(project, &entry.id, &[], &ids, &cwd) {
        Ok(updated) => {
            print_line(&format!(
                "Updated todo #{index}: {} attachment(s)",
                updated.attachments.len()
            ));
            exit(0);
        }
        Err(error) => cli_error(lang, &error.to_string()),
    }
}

fn todo_by_index(project: &str, raw: Option<&str>, lang: Lang) -> (crate::todos::TodoEntry, usize) {
    let raw = raw.unwrap_or("");
    let entries = crate::todos::list(project);
    let Some(index) = raw
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=entries.len()).contains(n))
    else {
        eprintln!(
            "{}{}",
            i18n::err_prefix(lang),
            i18n::tr(lang, "todo.invalidIndex")
                .replace("{n}", raw)
                .replace("{prog}", &super::help::program_name())
        );
        exit(1);
    };
    (entries[index - 1].clone(), index)
}

fn cli_error(lang: Lang, message: &str) -> ! {
    eprintln!("{}{message}", i18n::err_prefix(lang));
    exit(1)
}

fn rm(project: &str, args: &[String], lang: Lang) -> ! {
    let raw = args.first().map(String::as_str).unwrap_or("");
    let entries = crate::todos::list(project);
    // 编号为 `todo list` 显示的 1 基序号。
    let index = raw
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=entries.len()).contains(n));
    let Some(index) = index else {
        eprintln!(
            "{}{}",
            i18n::err_prefix(lang),
            i18n::tr(lang, "todo.invalidIndex")
                .replace("{n}", raw)
                .replace("{prog}", &super::help::program_name())
        );
        exit(1);
    };
    let entry = &entries[index - 1];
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

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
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
}
