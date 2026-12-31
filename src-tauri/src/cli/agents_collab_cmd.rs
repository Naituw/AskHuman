//! Agent collaboration commands. The daemon owns identity checks and delivery decisions.
use super::cfgio::{block_on, t};
use crate::agents::collab::{
    CollabAction, CollabCaller, CollabRequest, ReplyQuestionAnswer, SpawnPermission,
};
use crate::agents::{detect, AgentKind};
use crate::i18n::Lang;
use serde_json::Value;
use std::time::Duration;

pub(crate) const RESPONSE_TIMEOUT: Duration = Duration::from_secs(360);

pub(super) fn disabled_message(lang: Lang) -> String {
    t(
        lang,
        "Agent collaboration is disabled. Enable it in Settings → Agents → Behavior.",
        "Agent 协作未开启，请在「设置 → Agents → 行为」中启用。",
    )
}

pub(super) fn usage(sub: &str, lang: Lang) -> String {
    let (syntax, en, zh) = match sub {
        "list" => ("[--all] [--tree] [--title <substr>] [--limit N] [--json]", "List sessions and their current activity.", "列出会话及当前活动。"),
        "read" => ("<target> [--limit N] [--max-chars M] [--full] [--json]", "Read status, activity and recent messages.", "查看状态、活动和最近消息。"),
        "wait" => ("(<target> | --any) [--timeout SEC] [--json]", "Wait for a session to settle or hit a new human approval (default 60s, maximum 300s). Already-seen human approvals do not busy-spin.", "等待会话静默或遇到新的待人类审批卡（默认 60 秒，最长 300 秒）；同一已见审批卡不会重复空转唤醒。"),
        "send" => ("<target> [--no-wake | --idle-only] [--dry-run] [-f <path>]... [--json] (--stdin | [--] <message>)\n       AskHuman agents send --history [--session <id>] [--limit N] [--json]", "Send a message. Idle or resumable ended sessions may wake unless you specify --no-wake.", "发送消息。默认可唤醒空闲或可恢复的已结束会话，--no-wake 禁止唤醒。"),
        "spawn" => ("<agent> [--cwd <dir>] [--title <t>] [--label <l>] [--model <m>] [--effort <e>] [--permission <default|yolo|read-only>] [--placement <auto|split|float|tab>] [--keep-open] [--detached] [--json] (--stdin | [--] <task>)", "Start a child session in the parent directory. Omit --permission to inherit parent YOLO when allowed by policy. Otherwise the Agent uses its defaults. --permission default skips inheritance. Agents need allowYoloSpawn for YOLO. Read-only is a prompt instruction. --detached skips supervision.", "默认在父会话工作目录创建子会话。省略 --permission 时，策略允许则继承父会话的 YOLO，否则遵循 Agent 默认权限。显式 default 跳过继承。Agent 请求或继承 YOLO 均需开启 allowYoloSpawn。只读要求通过提示词传达。--detached 跳过托管。"),
        "inbox" => ("[--req <req_id>] [--full] [--json]", "Read pending requests, mark notices read, and view read-only pending human approvals (never reply to those). Use --full for clipped messages.", "查看待答请求、将通知标为已读，并查看只读的待人类审批项（勿对其调用 reply）。用 --full 查看完整正文。"),
        "reply" => ("<req_id> [-o <option>]... [-a <q:opt1,opt2|text>]... [--answers-json <json>] [-f <path>]... [--approve-end] [--escalate <reason>] [--json] [--stdin | [--] <message>]",
            "Choose by number (from 1), full option text, or unambiguous bare label. For multiple questions (required for multi-question native prompts) use -a '1:1,2|notes' -a '2:1' or --answers-json '[{\"question\":1,\"options\":[\"1\"],\"text\":\"notes\"}]'. For whats_next approve with --approve-end or send new instructions. Use --escalate alone to ask a human. Permission/collab/trust confirmations are human-only (permissionApprovalHumanOnly).",
            "按序号（从 1 开始）、选项原文或无歧义的裸标签选择。多题（原生多题提问必传结构化回答）用 -a '1:1,2|说明' -a '2:1' 或 --answers-json '[{\"question\":1,\"options\":[\"1\"],\"text\":\"说明\"}]'。whats_next 用 --approve-end 批准结束，或发送返工指令。单独用 --escalate 转交人类。权限/协作/信任确认仅归人类审批（permissionApprovalHumanOnly）。"),
        "adopt" => ("<target> [--json]", "Supervise a session. May require human confirmation.", "接管会话监督，可能需要人类确认。"),
        "detach" => ("<target> [--json]", "Release supervision and return pending requests to the human. Does not close the child process or free the parent's child-quota slot, and cancels scheduled auto-close (approvedEnd); use close to shut down a finished spawned child.", "仅解除监督并将待答请求转交人类。不会关闭子进程或释放父会话的子会话配额，且会取消已排期的自动关闭（approvedEnd）；关闭已完成的协作子会话请用 close。"),
        "close" => ("<target> [--force] [--json]", "Close a spawned child session. Use --force only after confirmation.", "关闭协作创建的子会话。请仅在确认后使用 --force。"),
        "history" => ("[--session <id>] [--limit N] [--json]", "Review message delivery history.", "查看消息投递记录。"),
        "dock" => ("[--json]", "Reopen the child-session dock in this Rex tab.", "在当前 Rex 标签页中重新打开子会话列表。"),
        _ => unreachable!(),
    };
    let mut help = format!(
        "{} AskHuman agents {sub} {syntax}\n{}",
        t(lang, "Usage:", "用法："),
        t(lang, en, zh)
    );
    if matches!(sub, "list" | "read") {
        help.push_str(&t(
            lang,
            " An ended session may still wake. Check canWake, then use send --dry-run to verify delivery and permissions.",
            " 已结束的会话仍可能唤醒。查看 canWake，再用 send --dry-run 检查投递通道和权限。",
        ));
    }
    if syntax.contains("<target>") || sub == "history" {
        help.push_str(&t(
            lang,
            " Target: kind:session_id, unique prefix (optionally kind:prefix), askhuman://agent/<kind>:<id>, or a full [label](askhuman://agent/<kind>:<id>) link.",
            " 目标：kind:session_id、唯一前缀（可带 kind:）、askhuman://agent/<kind>:<id> 或完整链接 [标签](askhuman://agent/<kind>:<id>)。",
        ));
    }
    if matches!(sub, "list" | "read" | "spawn" | "inbox") {
        help.push_str(&t(
            lang,
            " Paste the returned `ref` link verbatim when mentioning a session to a human.",
            " 向人类提及会话时，请原样粘贴返回的 `ref` 链接。",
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

fn parse_answer(raw: &str) -> Option<ReplyQuestionAnswer> {
    let (number, rest) = raw.split_once(':')?;
    let question = number.trim().parse::<usize>().ok().filter(|n| *n > 0)?;
    let (choices, text) = rest.split_once('|').unwrap_or((rest, ""));
    let text = (!text.trim().is_empty()).then(|| text.trim().to_owned());
    let options: Vec<_> = if choices.trim().is_empty() {
        text.as_ref()?;
        Vec::new()
    } else {
        choices.split(',').map(|s| s.trim().to_owned()).collect()
    };
    if options.iter().any(String::is_empty) {
        return None;
    }
    Some(ReplyQuestionAnswer {
        question,
        options,
        text,
    })
}

fn parse_answers_json(raw: &str) -> Option<Vec<ReplyQuestionAnswer>> {
    let mut answers: Value = serde_json::from_str(raw).ok()?;
    // CLI JSON accepts numeric indices as well as option labels.
    for answer in answers.as_array_mut()? {
        if let Some(options) = answer.get_mut("options").and_then(Value::as_array_mut) {
            for option in options {
                if let Some(index) = option.as_u64() {
                    *option = Value::String(index.to_string());
                }
            }
        }
    }
    let answers: Vec<ReplyQuestionAnswer> = serde_json::from_value(answers).ok()?;
    (!answers.is_empty() && answers.iter().all(|a| a.question > 0)).then_some(answers)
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
    let (mut request_id, mut escalate) = (None, None);
    let mut options = Vec::new();
    let mut answers = Vec::new();
    let mut permission = None;
    while let Some(arg) = args.next() {
        if !arg.starts_with('-') {
            positional.push(arg);
            continue;
        }
        if sub == "close" && positional.is_empty() {
            return Err(arg);
        }
        if !matches!(arg, "-f" | "-o" | "-a") && flags.contains(&arg) {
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
            | ("close", "--force")
            | ("list", "--all" | "--tree")
            | ("read" | "inbox", "--full")
            | ("reply", "--stdin" | "--approve-end")
            | ("wait", "--any")
            | ("send", "--stdin" | "--dry-run" | "--idle-only" | "--no-wake") => {}
            ("spawn", "--stdin" | "--keep-open" | "--detached") => {}
            ("spawn", "--cwd") => cwd = Some(value()?.to_owned()),
            ("spawn", "--label") => label = Some(value()?.to_owned()),
            ("spawn", "--model") => model = Some(value()?.to_owned()),
            ("spawn", "--effort") => effort = Some(value()?.to_owned()),
            ("spawn", "--permission") => {
                permission = Some(SpawnPermission::parse(value()?).ok_or(arg)?)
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
            ("inbox", "--req") => request_id = Some(value()?.to_owned()),
            ("reply", "--escalate") => escalate = Some(value()?.to_owned()),
            ("reply", "-o") => options.push(value()?.to_owned()),
            ("reply", "-a") if !flags.contains(&"--answers-json") => {
                answers.push(parse_answer(value()?).ok_or(arg)?)
            }
            ("reply", "--answers-json") if answers.is_empty() => {
                answers = parse_answers_json(value()?).ok_or(arg)?
            }
            ("send" | "reply", "-f") => files.push(value()?.to_owned()),
            ("send" | "spawn" | "reply", "--")
                if positional.len() == 1 && !flags.contains(&"--stdin") =>
            {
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
        ("dock", []) => CollabAction::Dock,
        ("list", []) => CollabAction::List {
            all: has("--all"),
            tree: has("--tree"),
            title,
            limit,
        },
        ("inbox", []) => CollabAction::Inbox {
            request_id,
            full: has("--full"),
        },
        ("adopt", [target]) => CollabAction::Adopt {
            target: target.to_string(),
        },
        ("detach", [target]) => CollabAction::Detach {
            target: target.to_string(),
        },
        ("close", [target]) => CollabAction::Close {
            target: target.to_string(),
            force: has("--force"),
        },
        ("reply", [id, rest @ ..]) if rest.len() <= usize::from(!stdin) => {
            let approve_end = has("--approve-end");
            if escalate.is_some() && (approve_end || !options.is_empty() || !answers.is_empty()) {
                return Err("--escalate");
            }
            if !stdin
                && rest.is_empty()
                && files.is_empty()
                && options.is_empty()
                && answers.is_empty()
                && !approve_end
                && escalate.is_none()
            {
                return Err("reply");
            }
            CollabAction::Reply {
                request_id: id.to_string(),
                options,
                answers,
                message: rest.first().map(|s| s.to_string()),
                attachments: Vec::new(),
                approve_end,
                escalate,
            }
        }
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
            permission: permission.unwrap_or_default(),
            permission_omitted: permission.is_none(),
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
    (sub == "dock" && matches!(args, [arg] if matches!(arg.as_str(), "-h" | "--help")))
        || parse(sub, args).is_ok()
}

pub(super) fn run(sub: &str, args: &[String], lang: Lang) -> Result<(), String> {
    super::guard_silent("cli_agents", sub);
    let mut cmd = parse(sub, args).map_err(|arg| {
        format!(
            "{} {arg}\n{}",
            t(lang, "Invalid or missing:", "参数无效或缺失："),
            usage(sub, lang)
        )
    })?;
    if let CollabAction::Send { attachments, .. } | CollabAction::Reply { attachments, .. } =
        &mut cmd.action
    {
        *attachments = super::file_attachment::resolve(&cmd.files, lang)?;
    }
    if cmd.stdin {
        let input = super::read_stdin_message(lang);
        if input.trim().is_empty() {
            return Err(usage(sub, lang));
        }
        match &mut cmd.action {
            CollabAction::Send { message, .. } | CollabAction::Spawn { task: message, .. } => {
                *message = input
            }
            CollabAction::Reply { message, .. } => *message = Some(input),
            _ => unreachable!(),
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
        if matches!(sub, "close" | "dock") {
            return Err(render_receipt(sub, &result));
        }
        return Err(render(&result, lang));
    } else if matches!(sub, "reply" | "adopt" | "detach" | "close" | "dock") {
        super::print_line(&render_receipt(sub, &result));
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
    if row["quiescence"] == "ended" {
        if let Some(wake) = row["canWake"].as_bool() {
            line.push_str(&format!("  canWake={wake}"));
        }
    }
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
    let pending = &row["pendingRequest"];
    if let Some(summary) = pending["summary"].as_str() {
        line.push_str(&format!("  [{}] {summary}", request_id(pending)));
    }
    let approval = &row["pendingApproval"];
    if let Some(req_id) = approval["reqId"].as_str() {
        let kind = field(approval, "kind");
        let tool = approval["tool"].as_str().filter(|s| !s.is_empty());
        let tag = match tool {
            Some(tool) => format!("{kind}/{tool}"),
            None => kind.to_string(),
        };
        let detail = approval["summary"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| approval["title"].as_str())
            .unwrap_or_default();
        line.push_str(&format!("  [humanApproval:{tag} {req_id}] {detail}"));
    }
    if let Some(reference) = row["ref"].as_str().filter(|s| !s.is_empty()) {
        line.push_str(&format!("  Ref: {reference}"));
    }
    line
}

fn tree_lines(rows: &[Value]) -> String {
    let parents = crate::agents::collab::tree_parents(rows);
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

fn request_id(item: &Value) -> &str {
    item["reqId"]
        .as_str()
        .unwrap_or_else(|| field(item, "requestId"))
}

fn child_label(item: &Value) -> String {
    let short: String = field(item, "childSessionId").chars().take(8).collect();
    let mut label = format!("{}:{short}", field(item, "childKind"));
    if let Some(title) = item["childTitle"].as_str().filter(|s| !s.is_empty()) {
        label.push_str(&format!(" ({title})"));
    }
    label
}

fn render_request(item: &Value, lang: Lang) -> String {
    let id = request_id(item);
    let kind = match field(item, "kind") {
        "whatsNext" => "whats_next",
        other => other,
    };
    let mut header = format!("{id}  {}  {kind}", child_label(item));
    if kind == "whats_next" {
        if let Some(round) = item["reworkRound"].as_u64() {
            header.push_str(&format!(" ({} {round})", t(lang, "round", "轮次")));
        }
    }
    for key in ["single", "selectOnly"] {
        if item[key] == true {
            header.push_str(&format!("  [{key}]"));
        }
    }
    let mut lines = vec![header];
    if let Some(reference) = item["ref"].as_str().filter(|s| !s.is_empty()) {
        lines.push(format!("Ref: {reference}"));
    }
    if let Some(files) = item["files"].as_array() {
        for file in files {
            lines.push(format!(
                "  - {}",
                file.as_str().unwrap_or_else(|| field(file, "path"))
            ));
        }
    }
    if let Some(message) = item["message"].as_str().filter(|s| !s.is_empty()) {
        lines.push(message.to_owned());
    }
    if item["clipped"] == true {
        lines.push(format!("[clipped] AskHuman agents inbox --req {id} --full"));
    }
    if let Some(questions) = item["questions"].as_array() {
        for (i, question) in questions.iter().enumerate() {
            let prompt = question["question"]
                .as_str()
                .unwrap_or_else(|| field(question, "message"));
            lines.push(format!("{}. {prompt}", i + 1));
            if let Some(options) = question["options"].as_array() {
                for (j, option) in options.iter().enumerate() {
                    let recommended = if option["recommended"] == true {
                        "[Recommended] "
                    } else {
                        ""
                    };
                    let label = option["label"]
                        .as_str()
                        .unwrap_or_else(|| field(option, "text"));
                    lines.push(format!("   ({}) {recommended}{label}", j + 1));
                }
            }
        }
    }
    if let Some(example) = item["replyExample"].as_str() {
        lines.push(example.to_owned());
    }
    lines.join("\n")
}

fn render_receipt(sub: &str, result: &Value) -> String {
    if sub == "dock" && result["ok"] == true {
        let detail = if result["detailOpen"] == true {
            "open"
        } else {
            "closed"
        };
        return format!(
            "dock  ok  children={}  detail={detail}",
            result["liveChildren"]
        );
    }
    let outcome = if result["ok"] == false {
        "failed"
    } else {
        "ok"
    };
    let mut receipt = format!("{sub}  {outcome}");
    if let Some(fields) = result.as_object() {
        for (key, value) in fields {
            if sub == "close"
                && !matches!(
                    key.as_str(),
                    "processClosed" | "paneClosed" | "stage" | "code" | "reason" | "confirmReason"
                )
            {
                continue;
            }
            if key != "ok" && !value.is_null() {
                match value.as_str() {
                    Some(text) => receipt.push_str(&format!("  {key}={text}")),
                    None => receipt.push_str(&format!("  {key}={value}")),
                }
            }
        }
    }
    receipt
}

fn render(result: &Value, lang: Lang) -> String {
    if result["code"] == "agentCollaborationDisabled" {
        return disabled_message(lang);
    }
    if result["code"] == "policyDenied" {
        let reason = field(result, "reason");
        return if reason.is_empty() {
            t(
                lang,
                "Denied by collaboration policy (policyDenied).",
                "协作策略已拒绝（policyDenied）。",
            )
        } else {
            format!(
                "{}{reason}",
                t(
                    lang,
                    "Denied by human (policyDenied). Reason: ",
                    "人类已拒绝本次协作（policyDenied）。原因：",
                )
            )
        };
    }
    if result["code"] == "permissionApprovalHumanOnly" {
        return t(
            lang,
            "Permission, collaboration, and workspace-trust confirmations are human-only and cannot be answered via `agents reply` (permissionApprovalHumanOnly).",
            "权限、协作及工作区信任确认仅可由人类决定，不能通过 `agents reply` 回复（permissionApprovalHumanOnly）。",
        );
    }
    if result["code"] == "requestClosed" {
        let reason = field(result, "reason");
        let detail = match reason {
            "childExited" => t(lang, "Child exited.", "子会话已退出。"),
            "callerDisconnected" => t(lang, "Caller disconnected.", "调用方已断开。"),
            "answeredByHuman" => t(lang, "A human already answered.", "人类已答复。"),
            "detached" => t(lang, "Supervision ended.", "已解除监督。"),
            "escalated" => t(lang, "Referred to a human.", "已转交人类。"),
            "replied" => t(lang, "Already answered.", "已答复。"),
            _ => t(
                lang,
                "Refresh with AskHuman agents inbox.",
                "请运行 AskHuman agents inbox 刷新。",
            ),
        };
        return format!("requestClosed ({reason}) {} {detail}", request_id(result));
    }
    if let Some(items) = result["items"]
        .as_array()
        .or_else(|| result["requests"].as_array())
    {
        let mut blocks: Vec<_> = items
            .iter()
            .map(|item| render_request(item, lang))
            .collect();
        if let Some(notices) = result["notices"].as_array() {
            for notice in notices {
                let mut line = format!(
                    "[{}] {}  {}",
                    field(notice, "kind"),
                    child_label(notice),
                    field(notice, "summary")
                );
                if let Some(reference) = notice["ref"].as_str().filter(|s| !s.is_empty()) {
                    line.push_str(&format!("  Ref: {reference}"));
                }
                blocks.push(line);
            }
        }
        if let Some(approvals) = result["pendingHumanApprovals"]
            .as_array()
            .filter(|list| !list.is_empty())
        {
            let mut section = vec![t(
                lang,
                "Pending human approvals (read-only; human-only — do not call `agents reply`):",
                "等待人类审批（只读；仅人类可决定，勿调用 `agents reply`）：",
            )];
            for item in approvals {
                let kind = field(item, "kind");
                let tool = item["tool"].as_str().filter(|s| !s.is_empty());
                let tag = match tool {
                    Some(tool) => format!("{kind}/{tool}"),
                    None => kind.to_string(),
                };
                let mut line = format!(
                    "- {}  {}  [{tag}]  {}",
                    request_id(item),
                    child_label(item),
                    field(item, "title")
                );
                let summary = field(item, "summary");
                if !summary.is_empty() && summary != field(item, "title") {
                    line.push_str(&format!(" — {summary}"));
                }
                if let Some(reference) = item["childRef"].as_str().filter(|s| !s.is_empty()) {
                    line.push_str(&format!("  Ref: {reference}"));
                }
                section.push(line);
            }
            blocks.push(section.join("\n"));
        }
        return if blocks.is_empty() {
            t(lang, "Inbox empty.", "收件箱为空。")
        } else {
            blocks.join("\n\n")
        };
    }
    if let Some(rows) = result["sessions"].as_array() {
        let body = if rows.is_empty() {
            t(lang, "No sessions.", "暂无会话。")
        } else if rows[0].get("depth").is_some() {
            tree_lines(rows)
        } else {
            rows.iter().map(session_line).collect::<Vec<_>>().join("\n")
        };
        if let Some(n) = result["pendingInboxCount"].as_u64().filter(|n| *n > 0) {
            return format!(
                "{} {n}  (AskHuman agents inbox)\n{body}",
                t(lang, "Pending requests:", "待答请求：")
            );
        }
        return body;
    }
    if result["ok"] == true && result["agent"].is_string() {
        let outcome = match result["status"].as_str() {
            Some("started") => t(lang, "Started", "已启动"),
            Some("waitingTrust") => t(lang, "Waiting for workspace trust", "等待工作区信任确认"),
            _ => t(lang, "Launched, awaiting session", "已启动，等待会话注册"),
        };
        let id = result["sessionId"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("launchId={}", field(result, "launchId")));
        let mut rendered = format!(
            "{outcome}  {}  {id}  {}",
            field(result, "agent"),
            field(result, "placementLabel")
        );
        if let Some(reference) = result["ref"].as_str().filter(|s| !s.is_empty()) {
            rendered.push_str(&format!("\nRef: {reference}"));
        }
        if let Some(notice) = result["notice"].as_str().filter(|s| !s.trim().is_empty()) {
            rendered.push('\n');
            rendered.push_str(notice);
        }
        return rendered;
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
                let mut line = format!(
                    "{time}  {} -> {}:{}  [{}] {}",
                    field(row, "fromLabel"),
                    field(row, "toKind"),
                    field(row, "toSessionId"),
                    field(row, "outcome"),
                    field(row, "summary")
                );
                let reason = field(row, "reason");
                if !reason.is_empty() {
                    line.push_str(&format!("  [{}{reason}]", t(lang, "reason: ", "原因：")));
                }
                if row["consumedAt"].as_i64().is_some()
                    || !field(row, "consumedHookEvent").is_empty()
                    || !field(row, "consumedThreadId").is_empty()
                {
                    let mut details = Vec::new();
                    let hook = field(row, "consumedHookEvent");
                    if !hook.is_empty() {
                        details.push(hook.to_owned());
                    }
                    let thread = field(row, "consumedThreadId");
                    if !thread.is_empty() {
                        details.push(format!("thread={thread}"));
                    }
                    if let Some(consumed_time) = row["consumedAt"]
                        .as_i64()
                        .and_then(chrono::DateTime::from_timestamp_millis)
                        .map(|at| {
                            at.with_timezone(&chrono::Local)
                                .format("%H:%M:%S")
                                .to_string()
                        })
                    {
                        details.push(consumed_time);
                    }
                    line.push_str(&format!(
                        "  [{}{}]",
                        t(lang, "consumed: ", "已消费："),
                        details.join(" ")
                    ));
                }
                line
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
        if status["ref"].as_str().is_none() {
            if let Some(reference) = snapshot["ref"].as_str().filter(|s| !s.is_empty()) {
                lines.push(format!("Ref: {reference}"));
            }
        }
        if snapshot["pendingRequest"].is_object() {
            lines.push(render_request(&snapshot["pendingRequest"], lang));
        }
        let approval = if result["pendingApproval"].is_object() {
            Some(&result["pendingApproval"])
        } else if snapshot["pendingApproval"].is_object() {
            Some(&snapshot["pendingApproval"])
        } else {
            None
        };
        if let Some(approval) = approval {
            let kind = field(approval, "kind");
            let tool = approval["tool"].as_str().filter(|s| !s.is_empty());
            let tag = match tool {
                Some(tool) => format!("{kind}/{tool}"),
                None => kind.to_string(),
            };
            lines.push(t(
                lang,
                "[Waiting for human approval (read-only; human-only — do not call `agents reply`)]",
                "[等待人类审批（只读；仅人类可决定，勿调用 `agents reply`）]",
            ));
            let mut detail = format!(
                "{}  [{tag}]  {}",
                request_id(approval),
                field(approval, "title")
            );
            let summary = field(approval, "summary");
            if !summary.is_empty() && summary != field(approval, "title") {
                detail.push_str(&format!(" — {summary}"));
            }
            lines.push(detail);
        }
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
    fn help_distinguishes_detach_from_close() {
        let en = usage("detach", Lang::En);
        assert!(en.contains("Does not close the child process"));
        assert!(en.contains("or free the parent's child-quota slot"));
        assert!(en.contains("cancels scheduled auto-close (approvedEnd)"));
        assert!(en.contains("use close to shut down"));
        assert!(usage("close", Lang::En).contains("Close a spawned child session"));

        let zh = usage("detach", Lang::Zh);
        assert!(zh.contains("不会关闭子进程或释放父会话的子会话配额"));
        assert!(zh.contains("取消已排期的自动关闭（approvedEnd）"));
        assert!(zh.contains("关闭已完成的协作子会话请用 close"));
        assert!(usage("close", Lang::Zh).contains("关闭协作创建的子会话"));
    }

    #[test]
    fn issue45_read_and_list_explain_wake_preflight() {
        for sub in ["read", "list"] {
            for lang in [Lang::En, Lang::Zh] {
                let text = usage(sub, lang);
                assert!(
                    text.contains("canWake") && text.contains("send --dry-run"),
                    "{text}"
                );
            }
        }
    }

    #[test]
    fn issue45_ended_session_line_shows_wake_capability() {
        for value in [true, false] {
            let line = session_line(
                &serde_json::json!({"kind":"codex","sessionId":"thread","quiescence":"ended","canWake":value}),
            );
            assert!(line.contains(&format!("canWake={value}")), "{line}");
        }
    }

    #[test]
    fn waiting_trust_shows_localized_status_and_notice() {
        for (lang, label, notice) in [
            (
                Lang::En,
                "Waiting for workspace trust",
                "Confirm trust in the terminal.",
            ),
            (Lang::Zh, "等待工作区信任确认", "请在终端确认信任。"),
        ] {
            let result = serde_json::json!({"ok":true,"agent":"claude","status":"waitingTrust","launchId":"launch","notice":notice});
            let output = render(&result, lang);
            assert!(output.starts_with(label));
            assert!(output.ends_with(&format!("\n{notice}")));
        }
    }

    #[test]
    fn spawn_distinguishes_omission_from_explicit_default() {
        for (args, omitted) in [
            (&["codex", "task"][..], true),
            (&["codex", "--permission", "default", "task"], false),
        ] {
            assert!(
                matches!(command("spawn", args).action, CollabAction::Spawn {
                permission: SpawnPermission::AgentDefault, permission_omitted, ..
            } if permission_omitted == omitted)
            );
        }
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
    fn supervision_commands_accept_optional_messages() {
        let inbox = command("inbox", &["--req", "r", "--full", "--json"]);
        assert!(inbox.json);
        assert_eq!(
            inbox.action,
            CollabAction::Inbox {
                request_id: Some("r".into()),
                full: true
            }
        );
        assert_eq!(
            command("adopt", &["pi:a"]).action,
            CollabAction::Adopt {
                target: "pi:a".into()
            }
        );
        assert_eq!(
            command("detach", &["pi:a", "--json"]).action,
            CollabAction::Detach {
                target: "pi:a".into()
            }
        );
        let reply = command(
            "reply",
            &[
                "r", "-o", "1", "-o", "Other", "-f", "one", "-f", "two", "--", "-notes",
            ],
        );
        assert_eq!(reply.files, ["one", "two"]);
        assert!(
            matches!(reply.action,CollabAction::Reply{options,message:Some(m),..} if options == ["1","Other"] && m=="-notes")
        );
        assert!(command("reply", &["r", "--stdin"]).stdin);
        assert!(matches!(
            command("reply", &["r", "--approve-end"]).action,
            CollabAction::Reply {
                approve_end: true,
                message: None,
                ..
            }
        ));
        assert!(
            matches!(command("reply",&["r","--escalate","review"]).action,CollabAction::Reply{escalate:Some(s),..} if s=="review")
        );
    }

    #[test]
    fn close_requires_one_target_and_defaults_to_no_force() {
        for (flags, force, json) in [
            (&[][..], false, false),
            (&["--force"], true, false),
            (&["--json"], false, true),
            (&["--force", "--json"], true, true),
        ] {
            let mut args = vec!["pi:abc"];
            args.extend_from_slice(flags);
            let cmd = command("close", &args);
            assert_eq!(cmd.json, json);
            assert_eq!(
                cmd.action,
                CollabAction::Close {
                    target: "pi:abc".into(),
                    force,
                }
            );
        }
    }

    #[test]
    fn dock_takes_only_json_or_help() {
        for args in [&[][..], &["--json"]] {
            let cmd = command("dock", args);
            assert_eq!(cmd.action, CollabAction::Dock);
            assert_eq!(cmd.json, !args.is_empty());
        }
        for flag in ["-h", "--help"] {
            assert!(valid_usage("dock", &[flag.into()]));
        }
        assert!(!valid_usage("dock", &["other-tab".into()]));
        assert!(!valid_usage("dock", &["--json".into(), "--json".into()]));
        assert_eq!(
            render_receipt(
                "dock",
                &serde_json::json!({"ok":true, "liveChildren":3, "detailOpen":true})
            ),
            "dock  ok  children=3  detail=open"
        );
    }

    #[test]
    fn close_receipts_show_partial_results_and_failure_codes() {
        use serde_json::json;
        let result = json!({"ok":true,"action":"close","processClosed":true,"paneClosed":false,"stage":"exit"});
        let receipt = render_receipt("close", &result);
        assert!(receipt.starts_with("close  ok"));
        for detail in ["processClosed=true", "paneClosed=false", "stage=exit"] {
            assert!(receipt.contains(detail), "{receipt}");
        }
        for code in [
            "confirmationRequired",
            "sessionBusy",
            "notSpawnedByCollab",
            "sharedHostProtected",
            "unsupportedByDaemon",
            "sessionChanged",
            "deliveryInProgress",
        ] {
            let failure = json!({"ok":false,"code":code,"reason":"detail","processClosed":false});
            let receipt = render_receipt("close", &failure);
            assert!(receipt.starts_with("close  failed"));
            assert!(receipt.contains(&format!("code={code}")), "{receipt}");
            assert!(receipt.contains("reason=detail") && receipt.contains("processClosed=false"));
        }
    }

    #[test]
    fn shorthand_and_json_produce_the_same_answers() {
        let shorthand = command("reply", &["r", "-a", "1:1, 2|detail: a|b", "-a", "2:|text"]);
        let json = command(
            "reply",
            &[
                "r",
                "--answers-json",
                r#"[{"question":1,"options":[1,"2"],"text":"detail: a|b"},{"question":2,"text":"text"}]"#,
            ],
        );
        assert_eq!(shorthand.action, json.action);
        assert!(
            matches!(json.action,CollabAction::Reply{answers,..} if answers[0].options == ["1","2"] && answers[1].text.as_deref()==Some("text"))
        );
    }

    #[test]
    fn supervisor_views_show_the_request_and_choices() {
        use serde_json::json;
        let request = json!({"reqId":"req_a","kind":"ask","childKind":"pi","childSessionId":"abcdefgh123","childTitle":"Review","message":"Choose","files":["/tmp/example"],"questions":[{"question":"Which?","options":[{"label":"A","recommended":true}]}]});
        let status = json!({"kind":"pi","sessionId":"abcdefgh123","quiescence":"waitingSupervisor","pendingRequest":{"reqId":"req_a","summary":"Choose"}});
        let list = render(
            &json!({"pendingInboxCount":1,"sessions":[status]}),
            Lang::En,
        );
        assert!(
            list.contains("Pending requests: 1")
                && list.contains("waitingSupervisor  [req_a] Choose")
        );
        let snapshot = json!({"status":status,"pendingRequest":request});
        let inbox = json!({"items":[request,{"reqId":"req_b","kind":"whats_next","reworkRound":1,"childKind":"pi","childSessionId":"child"}],"notices":[{"kind":"turnEnd","childKind":"pi","childSessionId":"child","summary":"done"}]});
        for view in [&inbox, &snapshot, &json!({"session":snapshot})] {
            let text = render(view, Lang::En);
            for expected in [
                "req_a",
                "pi:abcdefgh (Review)",
                "ask",
                "/tmp/example",
                "Choose",
                "1. Which?",
                "(1) [Recommended] A",
            ] {
                assert!(text.contains(expected), "{text}");
            }
        }
        let text = render(&inbox, Lang::En);
        assert!(text.contains("whats_next (round 1)") && text.contains("[turnEnd] pi:child  done"));
        assert_eq!(
            render_receipt(
                "reply",
                &json!({"ok":true,"reqId":"req_a","status":"replied"})
            ),
            "reply  ok  reqId=req_a  status=replied"
        );
        let closed = render(
            &json!({"ok":false,"code":"requestClosed","reason":"answeredByHuman"}),
            Lang::En,
        );
        assert!(closed.contains("requestClosed") && closed.contains("answeredByHuman"));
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
            "inbox --req",
            "inbox extra",
            "adopt",
            "detach a b",
            "close",
            "close --force",
            "close a b",
            "close a --unknown",
            "close a --force=false",
            "close a --force --force",
            "reply",
            "reply r",
            "reply r --stdin message",
            "reply r -a 0:1",
            "reply r -a 1:",
            "reply r -a 1:1,,2",
            "reply r -a 1",
            "reply r --answers-json garbage",
            "reply r --answers-json []",
            "reply r --escalate why --approve-end",
            "reply r --escalate why -o 1",
            "reply r --escalate why -a 1:1",
            r#"reply r --escalate why --answers-json [{"question":1,"options":["1"]}]"#,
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
    fn tree_keeps_silent_children_and_does_not_drop_cyclic_rows() {
        let rows = serde_json::json!([
            {"kind":"pi","sessionId":"leaf","silent":true,"parentSessionId":"root"},
            {"kind":"codex","sessionId":"root"},
            {"kind":"pi","sessionId":"loop","supervisorKind":"pi","supervisorSessionId":"loop"}
        ]);
        let tree = tree_lines(rows.as_array().unwrap());
        let labels: Vec<_> = tree
            .lines()
            .map(|line| line.split("  ").next().unwrap())
            .collect();
        assert_eq!(labels, ["codex:root", "`-- pi:leaf", "pi:loop"]);
    }

    #[test]
    fn tree_mounts_only_ended_collab_children_under_their_birth_parent() {
        let rows = serde_json::json!([
            {"kind":"pi","sessionId":"ended","state":"ended","spawnedByCollab":true,"parentSessionId":"root","parentKind":"codex","supervisorSessionId":null},
            {"kind":"pi","sessionId":"detached","state":"idle","spawnedByCollab":true,"parentSessionId":"root"},
            {"kind":"pi","sessionId":"other","state":"ended","spawnedByCollab":false,"parentSessionId":"root"},
            {"kind":"pi","sessionId":"orphan","state":"ended","spawnedByCollab":true,"parentSessionId":"absent"},
            {"kind":"codex","sessionId":"root"},
            {"kind":"pi","sessionId":"adopted","state":"working","spawnedByCollab":true,"parentSessionId":"root","supervisorKind":"codex","supervisorSessionId":"lead"},
            {"kind":"codex","sessionId":"lead"}
        ]);
        let tree = tree_lines(rows.as_array().unwrap());
        assert_eq!(
            tree.lines()
                .map(|line| line.split("  ").next().unwrap())
                .collect::<Vec<_>>(),
            [
                "pi:detached",
                "pi:other",
                "pi:orphan",
                "codex:root",
                "`-- pi:ended",
                "codex:lead",
                "`-- pi:adopted"
            ]
        );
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
        let history = json!({"entries":[
            {"fromLabel":"pi:abc","toKind":"codex","toSessionId":"def","outcome":"accepted","summary":"ready","consumedAt":1700000000000_i64,"consumedHookEvent":"PostToolUse","consumedThreadId":"def"},
            {"fromLabel":"pi:abc","toKind":"codex","toSessionId":"def","outcome":"denied","summary":"wake","reason":"finish current turn first"}
        ]});
        let rendered_history = render(&history, Lang::En);
        assert!(rendered_history.contains("pi:abc -> codex:def  [accepted] ready"));
        assert!(rendered_history.contains("[consumed: PostToolUse thread=def "));
        assert!(rendered_history.contains("[reason: finish current turn first]"));
        assert!(render(
            &json!({"ok":false,"code":"policyDenied","reason":"do it in this session"}),
            Lang::En
        )
        .contains("Reason: do it in this session"));
        assert!(render(
            &json!({"ok":false,"code":"policyDenied","reason":"在当前会话直接改"}),
            Lang::Zh
        )
        .contains("原因：在当前会话直接改"));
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

    #[test]
    fn cli_renders_agent_ref_links_and_accepts_them_as_targets() {
        use serde_json::json;
        let reference = "[Fix login](askhuman://agent/codex:0195a1b2-3c4d-7e8f)";
        for sub in ["read", "wait", "send", "adopt", "detach", "close"] {
            let args: Vec<&str> = if sub == "send" {
                vec![reference, "hello"]
            } else {
                vec![reference]
            };
            assert!(valid_usage(
                sub,
                &args.iter().map(|s| s.to_string()).collect::<Vec<_>>()
            ));
        }
        assert!(valid_usage(
            "history",
            &["--session".into(), reference.into()]
        ));

        let list = render(
            &json!({"sessions":[{"kind":"codex","sessionId":"0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b","quiescence":"working","title":"Fix login","ref":reference}]}),
            Lang::En,
        );
        assert!(list.contains(&format!("Ref: {reference}")), "{list}");

        let spawned = render(
            &json!({"ok":true,"status":"started","agent":"codex","sessionId":"0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b","placementLabel":"Rex","ref":reference}),
            Lang::En,
        );
        assert!(
            spawned.contains(&format!("\nRef: {reference}")),
            "{spawned}"
        );

        let inbox = render(
            &json!({"items":[{"reqId":"r1","kind":"ask","childKind":"codex","childSessionId":"0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b","ref":reference,"message":"Done?"}],"notices":[{"kind":"turnEnd","childKind":"codex","childSessionId":"0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b","summary":"ok","ref":reference}]}),
            Lang::En,
        );
        assert_eq!(inbox.matches(&format!("Ref: {reference}")).count(), 2);

        for lang in [Lang::En, Lang::Zh] {
            assert!(usage("read", lang).contains("askhuman://agent/<kind>:<id>"));
            assert!(usage("list", lang).contains("`ref`"));
        }
    }

    #[test]
    fn cli_renders_read_only_human_approvals_and_permission_refusal() {
        use serde_json::json;
        let approval = json!({
            "reqId": "confirm-1",
            "kind": "permission",
            "tool": "Bash",
            "title": "Allow Bash command?",
            "summary": "Run cargo test",
            "createdAt": 100
        });
        let list_out = render(
            &json!({"sessions":[{"kind":"claude","sessionId":"child-1","quiescence":"waitingHuman","pendingApproval":approval}]}),
            Lang::En,
        );
        assert!(
            list_out.contains("[humanApproval:permission/Bash confirm-1] Run cargo test"),
            "{list_out}"
        );

        let read_out = render(
            &json!({
                "ok": true,
                "status": {"kind":"claude","sessionId":"child-1","quiescence":"waitingHuman"},
                "pendingApproval": approval,
                "activity": [],
                "messages": [],
                "totalMessages": 0
            }),
            Lang::En,
        );
        assert!(
            read_out.contains("do not call `agents reply`"),
            "{read_out}"
        );
        assert!(
            read_out.contains("confirm-1  [permission/Bash]"),
            "{read_out}"
        );

        let inbox_json = json!({
            "ok": true,
            "items": [],
            "notices": [],
            "pendingHumanApprovals": [{
                "reqId": "confirm-1",
                "kind": "permission",
                "tool": "Bash",
                "title": "Allow Bash command?",
                "summary": "Run cargo test",
                "childKind": "claude",
                "childSessionId": "child-12345678",
                "childTitle": "Worker",
                "childRef": "[Worker](askhuman://agent/claude:child-12)",
                "createdAt": 100
            }]
        });
        let inbox_en = render(&inbox_json, Lang::En);
        assert!(inbox_en.contains("Pending human approvals"), "{inbox_en}");
        assert!(
            inbox_en.contains("do not call `agents reply`"),
            "{inbox_en}"
        );
        assert!(inbox_en.contains("confirm-1"), "{inbox_en}");
        assert!(
            inbox_en.contains("Ref: [Worker](askhuman://agent/claude:child-12)"),
            "{inbox_en}"
        );
        assert!(!inbox_en.contains("Inbox empty."), "{inbox_en}");

        let inbox_zh = render(&inbox_json, Lang::Zh);
        assert!(inbox_zh.contains("等待人类审批"), "{inbox_zh}");
        assert!(inbox_zh.contains("勿调用 `agents reply`"), "{inbox_zh}");

        let err_en = render(
            &json!({"ok": false, "code": "permissionApprovalHumanOnly"}),
            Lang::En,
        );
        assert!(err_en.contains("permissionApprovalHumanOnly"), "{err_en}");
        assert!(err_en.contains("human-only"), "{err_en}");

        let err_zh = render(
            &json!({"ok": false, "code": "permissionApprovalHumanOnly"}),
            Lang::Zh,
        );
        assert!(err_zh.contains("permissionApprovalHumanOnly"), "{err_zh}");
        assert!(err_zh.contains("人类"), "{err_zh}");

        // Concurrent double confirmations on one child: `wait` places the newly triggering confirm
        // (c2) at top-level `pendingApproval` while `session.pendingApproval` holds the earlier
        // still-open confirm (c1). CLI must render c2 rather than stale c1.
        let c1 = json!({
            "reqId": "confirm-1",
            "kind": "permission",
            "tool": "Bash",
            "title": "Allow old command?",
            "summary": "Old summary",
            "createdAt": 100
        });
        let c2 = json!({
            "reqId": "confirm-2",
            "kind": "permission",
            "tool": "Write",
            "title": "Allow new write?",
            "summary": "New summary",
            "createdAt": 200
        });
        let wait_out = render(
            &json!({
                "ok": true,
                "timedOut": false,
                "status": "waitingHuman",
                "waitingReason": "humanApproval",
                "pendingApproval": c2,
                "session": {
                    "ok": true,
                    "status": {"kind": "claude", "sessionId": "child-1", "quiescence": "waitingHuman"},
                    "pendingApproval": c1,
                    "activity": [],
                    "messages": [],
                    "totalMessages": 0
                }
            }),
            Lang::En,
        );
        assert!(
            wait_out.contains("confirm-2  [permission/Write]  Allow new write? — New summary"),
            "{wait_out}"
        );
        assert!(!wait_out.contains("confirm-1"), "{wait_out}");
    }
}
