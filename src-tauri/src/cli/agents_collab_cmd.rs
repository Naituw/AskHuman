//! Agent collaboration commands. The daemon owns identity checks and delivery decisions.
use super::cfgio::{block_on, t};
use crate::agents::collab::{CollabAction, CollabCaller, CollabRequest, SpawnPermission};
use crate::agents::{detect, AgentKind};
use crate::i18n::Lang;
use serde_json::Value;
use std::time::Duration;

pub(crate) const RESPONSE_TIMEOUT: Duration = Duration::from_secs(360);

pub(super) fn usage(sub: &str, lang: Lang) -> String {
    let (syntax, en, zh) = match sub {
        "list" => ("[--all] [--tree] [--title <substr>] [--limit N] [--json]", "List sessions and their current activity.", "列出会话及当前活动。"),
        "read" => ("<target> [--limit N] [--max-chars M] [--full] [--json]", "Read status, activity and recent messages.", "查看状态、活动和最近消息。"),
        "wait" => ("(<target> | --any) [--timeout SEC] [--json]", "Wait for a session to settle (default 60s, maximum 300s).", "等待会话静默（默认 60 秒，最长 300 秒）。"),
        "send" => ("<target> [--no-wake | --idle-only] [--dry-run] [-f <path>]... [--json] (--stdin | [--] <message>)\n       AskHuman agents send --history [--session <id>] [--limit N] [--json]", "Send a message. Idle sessions may wake unless you specify --no-wake.", "发送消息。默认可唤醒空闲会话，--no-wake 禁止唤醒。"),
        "spawn" => ("<agent> [--cwd <dir>] [--title <t>] [--label <l>] [--model <m>] [--effort <e>] [--permission <default|yolo|read-only>] [--placement <auto|split|float|tab>] [--keep-open] [--detached] [--json] (--stdin | [--] <task>)", "Start a child in the parent directory. --detached skips supervision. Read-only is a prompt instruction.", "默认在父会话工作目录创建子 Agent。--detached 跳过托管。只读要求通过提示词传达。"),
        "history" => ("[--session <id>] [--limit N] [--json]", "Review message delivery history.", "查看消息投递记录。"),
        _ => unreachable!(),
    };
    let mut help = format!(
        "{} AskHuman agents {sub} {syntax}\n{}",
        t(lang, "Usage:", "用法："),
        t(lang, en, zh)
    );
    if syntax.contains("<target>") {
        help.push_str(&t(
            lang,
            " Target: kind:session_id or a unique prefix (optionally kind:prefix).",
            " 目标：kind:session_id 或唯一前缀（可带 kind:）。",
        ));
    }
    help
}

pub(crate) fn caller(mcp_bound: bool) -> CollabCaller {
    let env = detect::env_snapshot();
    let context = super::caller_context_with_hint(&env, super::CALLER_AGENT_HINT.get().copied());
    let kind = context
        .agent_kind
        .as_deref()
        .and_then(AgentKind::parse)
        .or_else(|| detect::walk_any_agent_from_self().map(|(kind, _)| kind));
    CollabCaller {
        kind,
        session_id: context.agent_session_id,
        pid: std::process::id(),
        cwd: std::env::current_dir()
            .ok()
            .map(|p| p.to_string_lossy().into_owned()),
        antigravity_candidates: context.agent_session_candidate.into_iter().collect(),
        mcp_bound,
        human_script_candidate: !mcp_bound
            && !context.from_mcp
            && kind.is_none()
            && super::CALLER_AGENT_HINT.get().is_none()
            // A session marker alone can be insufficient to identify a family.
            && !AgentKind::ALL.iter().any(|kind| env.contains_key(detect::session_id_env_var(*kind)))
            && !detect::has_any_agent_ancestor_from_self(),
    }
}

struct Command {
    action: CollabAction,
    json: bool,
    stdin: bool,
    files: Vec<String>,
}

// Parse without reading stdin or touching files so the host can check the same grammar.
fn parse<'a>(sub: &str, args: &'a [String]) -> Result<Command, &'a str> {
    let (sub, args) = if sub == "send" && args.first().is_some_and(|a| a == "--history") {
        ("history", &args[1..])
    } else {
        (sub, args)
    };
    let mut args = args.iter().map(String::as_str);
    let mut flags = Vec::new();
    let mut positional = Vec::new();
    let mut files = Vec::new();
    let positive = |s: &str| s.parse::<usize>().ok().filter(|n| *n > 0);
    let (mut title, mut session, mut limit, mut max_chars, mut timeout_secs) =
        (None, None, None, None, None);
    let (mut cwd, mut label, mut model, mut effort, mut placement) = (None, None, None, None, None);
    let mut permission = SpawnPermission::AgentDefault;
    while let Some(arg) = args.next() {
        if !arg.starts_with('-') {
            positional.push(arg);
            continue;
        }
        if arg != "-f" && flags.contains(&arg) {
            return Err(arg);
        }
        flags.push(arg);
        let mut value = || {
            args.next()
                .filter(|v| !v.starts_with('-') && !v.trim().is_empty())
                .ok_or(arg)
        };
        match (sub, arg) {
            (_, "--json")
            | ("list", "--all" | "--tree")
            | ("read", "--full")
            | ("wait", "--any")
            | ("send", "--stdin" | "--dry-run" | "--idle-only" | "--no-wake") => {}
            ("spawn", "--stdin" | "--keep-open" | "--detached") => {}
            ("spawn", "--cwd") => cwd = Some(value()?.to_owned()),
            ("spawn", "--label") => label = Some(value()?.to_owned()),
            ("spawn", "--model") => model = Some(value()?.to_owned()),
            ("spawn", "--effort") => effort = Some(value()?.to_owned()),
            ("spawn", "--permission") => {
                permission = SpawnPermission::parse(value()?).ok_or(arg)?
            }
            ("spawn", "--placement") => {
                placement = Some(crate::config::RexPlacementMode::parse(value()?).ok_or(arg)?)
            }
            ("list" | "spawn", "--title") => title = Some(value()?.to_owned()),
            ("history", "--session") => session = Some(value()?.to_owned()),
            ("list" | "read" | "history", "--limit") => {
                limit = Some(positive(value()?).ok_or(arg)?);
            }
            ("read", "--max-chars") => {
                max_chars = Some(positive(value()?).ok_or(arg)?);
            }
            ("wait", "--timeout") => {
                timeout_secs = Some(
                    value()?
                        .parse::<u64>()
                        .ok()
                        .filter(|n| (1..=300).contains(n))
                        .ok_or(arg)?,
                )
            }
            ("send", "-f") => files.push(value()?.to_owned()),
            ("send" | "spawn", "--") if positional.len() == 1 && !flags.contains(&"--stdin") => {
                positional.push(args.next().ok_or(arg)?);
                if args.next().is_some() {
                    return Err(arg);
                }
                break;
            }
            _ => return Err(arg),
        }
    }
    if positional.iter().any(|s| s.trim().is_empty()) {
        return Err("empty argument");
    }
    let has = |s| flags.contains(&s);
    let stdin = has("--stdin");
    let action = match (sub, positional.as_slice()) {
        ("list", []) => CollabAction::List {
            all: has("--all"),
            tree: has("--tree"),
            title,
            limit,
        },
        ("history", []) => CollabAction::History { session, limit },
        ("read", [target]) => CollabAction::Read {
            target: target.to_string(),
            limit,
            max_chars,
            full: has("--full"),
        },
        ("wait", targets) if targets.len() == usize::from(!has("--any")) => CollabAction::Wait {
            target: targets.first().map(|s| s.to_string()),
            any: has("--any"),
            timeout_secs,
        },
        ("spawn", [agent, rest @ ..]) if rest.len() == usize::from(!stdin) => CollabAction::Spawn {
            agent: AgentKind::parse(agent).ok_or("agent")?,
            task: rest.first().unwrap_or(&"").to_string(),
            cwd,
            title,
            label,
            model,
            effort,
            permission,
            placement,
            keep_open: has("--keep-open"),
            detached: has("--detached"),
        },
        ("send", [target, rest @ ..])
            if rest.len() == usize::from(!stdin) && !(has("--no-wake") && has("--idle-only")) =>
        {
            CollabAction::Send {
                target: target.to_string(),
                message: rest.first().unwrap_or(&"").to_string(),
                attachments: Vec::new(),
                no_wake: has("--no-wake"),
                idle_only: has("--idle-only"),
                dry_run: has("--dry-run"),
            }
        }
        _ => return Err("arguments"),
    };
    Ok(Command {
        action,
        json: has("--json"),
        stdin,
        files,
    })
}

pub(crate) fn valid_usage(sub: &str, args: &[String]) -> bool {
    parse(sub, args).is_ok()
}

pub(super) fn run(sub: &str, args: &[String], lang: Lang) -> Result<(), String> {
    let mut cmd = parse(sub, args).map_err(|arg| {
        format!(
            "{} {arg}\n{}",
            t(lang, "Invalid or missing:", "参数无效或缺失："),
            usage(sub, lang)
        )
    })?;
    if let CollabAction::Send { attachments, .. } = &mut cmd.action {
        *attachments = super::file_attachment::resolve(&cmd.files, lang)?;
    }
    if cmd.stdin {
        let (CollabAction::Send { message, .. } | CollabAction::Spawn { task: message, .. }) =
            &mut cmd.action
        else {
            unreachable!()
        };
        *message = super::read_stdin_message(lang);
        if message.trim().is_empty() {
            return Err(usage(sub, lang));
        }
    }
    if let CollabAction::Spawn { cwd: Some(cwd), .. } = &mut cmd.action {
        *cwd = std::path::absolute(&*cwd)
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .into_owned();
    }
    let request = CollabRequest {
        caller: caller(false),
        action: cmd.action,
    };
    let result = block_on(crate::client::collab_request(request, RESPONSE_TIMEOUT))?;
    if cmd.json {
        super::print_line(&result.to_string());
        if result["ok"] == false {
            std::process::exit(1);
        }
    } else if result["ok"] == false {
        return Err(render(&result, lang));
    } else {
        super::print_line(&render(&result, lang));
    }
    Ok(())
}

fn field<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or_default()
}

fn session_line(row: &Value) -> String {
    let mut line = format!(
        "{}:{}  {}",
        field(row, "kind"),
        field(row, "sessionId"),
        field(row, "quiescence")
    );
    if row["isSelf"] == true {
        line.push_str("  (self)");
    }
    for text in [
        row["title"].as_str(),
        row["currentTool"]["name"]
            .as_str()
            .or_else(|| row["currentTool"].as_str()),
        row["currentTool"]["object"].as_str(),
    ] {
        if let Some(text) = text.filter(|s| !s.is_empty()) {
            line.push_str("  ");
            line.push_str(text);
        }
    }
    line
}

fn tree_lines(rows: &[Value]) -> String {
    let parent = |row: &Value| {
        let sid = row["supervisorSessionId"].as_str()?;
        rows.iter()
            .position(|r| r["sessionId"] == sid && r["kind"] == row["supervisorKind"])
    };
    let parents: Vec<_> = rows.iter().map(parent).collect();
    let mut lines = Vec::new();
    let mut stack: Vec<_> = parents
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, p)| p.is_none())
        .map(|(i, _)| (i, String::new(), true))
        .collect();
    while let Some((i, prefix, last)) = stack.pop() {
        let row = &rows[i];
        let nested = parents[i].is_some();
        let mut line = prefix.clone();
        if nested {
            line.push_str(if last { "`-- " } else { "|-- " });
        }
        line.push_str(&session_line(row));
        for (key, name) in [
            ("spawnLabel", "label"),
            ("parentSessionId", "from"),
            ("supervisorSessionId", "supervisor"),
            ("placementLabel", "placement"),
        ] {
            if let Some(value) = row[key].as_str() {
                line.push_str(&format!("  [{name}={value}]"));
            }
        }
        lines.push(line);
        let mut child_prefix = prefix;
        if nested {
            child_prefix.push_str(if last { "    " } else { "|   " });
        }
        for (n, (j, _)) in parents
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, p)| **p == Some(i))
            .enumerate()
        {
            stack.push((j, child_prefix.clone(), n == 0));
        }
    }
    lines.join("\n")
}

fn render(result: &Value, lang: Lang) -> String {
    if let Some(rows) = result["sessions"].as_array() {
        if rows.is_empty() {
            return t(lang, "No sessions.", "暂无会话。");
        }
        if rows[0].get("depth").is_some() {
            return tree_lines(rows);
        }
        return rows.iter().map(session_line).collect::<Vec<_>>().join("\n");
    }
    if result["ok"] == true && result["agent"].is_string() {
        let outcome = if result["status"] == "started" {
            t(lang, "Started", "已启动")
        } else {
            t(lang, "Launched, awaiting session", "已启动，等待会话注册")
        };
        let id = result["sessionId"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("launchId={}", field(result, "launchId")));
        return format!(
            "{outcome}  {}  {id}  {}",
            field(result, "agent"),
            field(result, "placementLabel")
        );
    }
    if let Some(entries) = result["entries"].as_array() {
        if entries.is_empty() {
            return t(lang, "No deliveries.", "暂无投递记录。");
        }
        return entries
            .iter()
            .map(|row| {
                let time = row["at"]
                    .as_i64()
                    .and_then(chrono::DateTime::from_timestamp_millis)
                    .map(|at| {
                        at.with_timezone(&chrono::Local)
                            .format("%Y-%m-%d %H:%M:%S")
                            .to_string()
                    })
                    .unwrap_or_default();
                format!(
                    "{time}  {} -> {}:{}  [{}] {}",
                    field(row, "fromLabel"),
                    field(row, "toKind"),
                    field(row, "toSessionId"),
                    field(row, "outcome"),
                    field(row, "summary")
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    let mut lines = Vec::new();
    if result["timedOut"] == true {
        lines.push(t(lang, "Wait timed out.", "等待超时。"));
        if result["session"].is_null() {
            return lines.join("\n");
        }
    }
    let snapshot = result.get("session").unwrap_or(result);
    if snapshot["status"].is_object() {
        let status = &snapshot["status"];
        lines.push(session_line(status));
        if let Some(cwd) = status["cwd"].as_str() {
            lines.push(cwd.to_owned());
        }
        if let Some(elapsed) = status["activeElapsedSecs"].as_u64() {
            lines.push(format!("{elapsed}s"));
        }
        if let Some(outcome) = status["lastTurnResult"]["outcome"].as_str() {
            lines.push(format!("{} {outcome}", t(lang, "Last turn:", "上一轮：")));
        }
        if let Some(activity) = snapshot["activity"].as_array() {
            for item in activity {
                lines.push(
                    format!(
                        "  [{}] {} {} {}",
                        field(item, "status"),
                        field(item, "name"),
                        field(item, "target"),
                        field(item, "brief")
                    )
                    .trim_end()
                    .to_string(),
                );
            }
        }
        if let Some(error) = snapshot["transcriptError"].as_str() {
            lines.push(error.to_owned());
        }
        if let Some(messages) = snapshot["messages"].as_array() {
            lines.push(format!(
                "{} {}/{}",
                t(lang, "Messages:", "消息："),
                messages.len(),
                snapshot["totalMessages"]
            ));
            for item in messages {
                let clipped = if item["clipped"] == true {
                    " [clipped]"
                } else {
                    ""
                };
                lines.push(format!(
                    "{}{}: {}",
                    field(item, "role"),
                    clipped,
                    field(item, "text")
                ));
            }
        }
        return lines.join("\n");
    }
    if let Some(fields) = result.as_object() {
        for (key, value) in fields {
            if key == "delivery" {
                lines.push(
                    format!(
                        "{} {} {}",
                        field(value, "status"),
                        field(value, "tier"),
                        field(value, "transport")
                    )
                    .trim_end()
                    .to_owned(),
                );
            } else if key == "candidates" {
                if let Some(candidates) = value.as_array() {
                    lines.extend(
                        candidates
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string),
                    );
                }
            } else if key != "ok" && !value.is_null() {
                lines.push(match value.as_str() {
                    Some(text) => format!("{key}: {text}"),
                    None => format!("{key}: {value}"),
                });
            }
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(sub: &str, args: &[&str]) -> Command {
        parse(sub, &args.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn spawn_parses_task_and_rejects_invalid_options() {
        let cmd = command(
            "spawn",
            &[
                "pi",
                "--json",
                "--cwd",
                "/tmp",
                "--permission",
                "read-only",
                "--placement",
                "tab",
                "--keep-open",
                "--detached",
                "--",
                "-task",
            ],
        );
        assert!(
            cmd.json
                && matches!(cmd.action,CollabAction::Spawn{agent:AgentKind::Pi,permission:SpawnPermission::ReadOnly,placement:Some(crate::config::RexPlacementMode::Tab),keep_open:true,detached:true,task,..} if task=="-task")
        );
        assert!(command("spawn", &["pi", "--stdin"]).stdin);
        for args in [
            &["pi"][..],
            &["pi", "--stdin", "task"],
            &["pi", "--permission", "bad", "task"],
            &["pi", "--placement", "bad", "task"],
            &["unknown", "task"],
        ] {
            assert!(!valid_usage(
                "spawn",
                &args.iter().map(|s| s.to_string()).collect::<Vec<_>>()
            ));
        }
    }

    #[test]
    fn list_read_and_wait_keep_explicit_bounds() {
        let cmd = command(
            "list",
            &[
                "--tree", "--all", "--title", "search", "--limit", "9", "--json",
            ],
        );
        assert!(cmd.json);
        assert_eq!(
            cmd.action,
            CollabAction::List {
                all: true,
                tree: true,
                title: Some("search".into()),
                limit: Some(9)
            }
        );
        assert_eq!(
            command(
                "read",
                &["codex:abc", "--limit", "2", "--max-chars", "500", "--full"]
            )
            .action,
            CollabAction::Read {
                target: "codex:abc".into(),
                limit: Some(2),
                max_chars: Some(500),
                full: true
            }
        );
        assert_eq!(
            command("wait", &["--any", "--timeout", "300"]).action,
            CollabAction::Wait {
                target: None,
                any: true,
                timeout_secs: Some(300)
            }
        );
        assert_eq!(
            command("wait", &["abc"]).action,
            CollabAction::Wait {
                target: Some("abc".into()),
                any: false,
                timeout_secs: None
            }
        );
    }

    #[test]
    fn send_distinguishes_message_flags_stdin_and_history() {
        let cmd = command(
            "send",
            &[
                "abc",
                "-f",
                "one",
                "-f",
                "two",
                "--idle-only",
                "--dry-run",
                "--",
                "--history",
            ],
        );
        assert_eq!(cmd.files, ["one", "two"]);
        assert!(
            matches!(cmd.action,CollabAction::Send{message,idle_only:true,dry_run:true,..} if message=="--history")
        );
        assert!(command("send", &["abc", "--no-wake", "--stdin"]).stdin);
        let alias = command(
            "send",
            &["--history", "--session", "abc", "--limit", "3", "--json"],
        );
        assert!(alias.json);
        assert_eq!(
            alias.action,
            command("history", &["--session", "abc", "--limit", "3"]).action
        );
    }

    #[test]
    fn invalid_shapes_fail_before_io() {
        for line in [
            "list --limit -2",
            "read",
            "read a --max-chars 0",
            "wait",
            "wait a --any",
            "wait --timeout 301 a",
            "send a",
            "send a --stdin text",
            "send a -f",
            "send a --idle-only --no-wake x",
            "send --history --stdin",
            "history --session",
            "read a --json --json",
        ] {
            let mut words = line.split_whitespace();
            let sub = words.next().unwrap();
            assert!(
                !valid_usage(sub, &words.map(str::to_owned).collect::<Vec<_>>()),
                "{line}"
            );
        }
    }

    #[test]
    fn tree_groups_children_even_when_they_are_newer_than_the_parent() {
        let rows = serde_json::json!([
            {"kind":"pi","sessionId":"child","depth":1,"supervisorKind":"codex","supervisorSessionId":"root","parentSessionId":"root","spawnLabel":"review","quiescence":"working"},
            {"kind":"codex","sessionId":"root","depth":0,"quiescence":"working"}
        ]);
        assert_eq!(tree_lines(rows.as_array().unwrap()),"codex:root  working\n`-- pi:child  working  [label=review]  [from=root]  [supervisor=root]");
    }

    #[test]
    fn renders_session_progress_and_delivery_rows() {
        use serde_json::json;
        let status =
            json!({"kind":"pi","sessionId":"abc","quiescence":"idle","depth":1,"title":"Review"});
        assert_eq!(
            render(&json!({"sessions":[status]}), Lang::En),
            "pi:abc  idle  Review"
        );
        let snapshot = json!({"status":status,"messages":[{"role":"assistant","text":"draft","clipped":true}],"totalMessages":3});
        let text = render(&json!({"timedOut":true,"session":snapshot}), Lang::En);
        for part in [
            "Wait timed out",
            "pi:abc",
            "1/3",
            "assistant [clipped]: draft",
        ] {
            assert!(text.contains(part), "{text}");
        }
        let history = json!({"entries":[{"fromLabel":"pi:abc","toKind":"codex","toSessionId":"def","outcome":"accepted","summary":"ready"}]});
        assert!(render(&history, Lang::En).contains("pi:abc -> codex:def  [accepted] ready"));
    }

    #[test]
    fn attachments_reject_missing_files_and_directories() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("example.txt");
        let resolve =
            || crate::cli::file_attachment::resolve(&[path.display().to_string()], Lang::En);
        assert!(resolve().is_err());
        std::fs::write(&path, "test").unwrap();
        let file = resolve().unwrap().pop().unwrap();
        assert_eq!(file.path, path.canonicalize().unwrap().to_string_lossy());
        assert_eq!(file.size, 4);
        assert!(crate::cli::file_attachment::resolve(
            &[dir.path().display().to_string()],
            Lang::En
        )
        .is_err());
    }
}
