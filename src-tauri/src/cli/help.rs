//! 帮助与版本文案（按界面语言本地化，源语言英文）。
//!
//! `--agent-help`（面向 AI 提问）与 `--scripting-help`（面向脚本/自动化）共用若干片段
//! （`ask_arg_lines` / `result_field_lines` / `script_flag_lines` / `exit_code_lines`），
//! 各自取所需拼装，避免重复维护。结果字段标记取自 `output::MARKER_*` 常量，确保文档与实际输出一致。

use super::output;
use crate::i18n::Lang;
use std::path::Path;

/// 用于帮助文案的程序名，取自 argv[0] 的 basename。
/// 为空或异常时回退到 "AskHuman"。这样任何包装器/软链/改名调用
/// 都会显示对应的名字，无需调用方额外配合。
pub fn program_name() -> String {
    program_name_from(std::env::args().next().as_deref())
}

fn program_name_from(arg0: Option<&str>) -> String {
    arg0.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            Path::new(s)
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_else(|| s.to_string())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "AskHuman".to_string())
}

pub(crate) fn has_help_flag(args: &[String]) -> bool {
    args.iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
}

pub(crate) fn subcommand_help_requested(args: &[String]) -> bool {
    args.first().is_some_and(|arg| arg == "help") || has_help_flag(args)
}

const SHOW_LAST: &str = "--show-last [N] [--full]";

fn show_last_description(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "Print recent exchanges for this Agent session (N=1–10, default 1). Use --full for complete messages inline.",
        Lang::Zh => "输出当前 Agent 会话最近 N 条问答（N=1–10，默认 1）。加 --full 直接显示消息全文。",
    }
}

pub(super) fn show_last_usage(lang: Lang, notes: bool) -> String {
    let prog = program_name();
    let mut usage = format!("{prog} {SHOW_LAST}\n{}", show_last_description(lang));
    if notes {
        let description = match lang {
            Lang::En => "Look up a non-blocking note and its reply by ID.",
            Lang::Zh => "按 ID 查看非阻塞留言及其回复。",
        };
        usage.push_str(&format!(
            "\n{prog} --show-last --note <note_id> [--full]\n{description}"
        ));
    }
    usage
}

/// How the `--no-reply` line of `--help` starts, in both languages: with notes off the line is left out.
const NO_REPLY_OPTION_LINE: &str = "  --no-reply ";

/// `--help`：完整功能，按「提问 / 管理 / 帮助」三块组织（spec §4.1）。
///
/// `notes` is the Agent-notes switch (`experimental.agentNotes`, docs/specs/agent-notes.md D24):
/// while it is off nothing here mentions `--no-reply`, which is what the text said before notes existed.
/// `collab` is the Agent Collaboration switch (`agentCollaboration.enabled`): while it is off,
/// neither `agents` nor `mcp` mentions Agent collaboration.
pub fn help_text(lang: Lang, notes: bool, collab: bool) -> String {
    let prog = program_name();
    match lang {
        Lang::En => [
            format!("{prog} - Human-in-the-loop interaction tool"),
            String::new(),
            "Usage:".to_string(),
            format!("  {prog} <message> [options]      Ask a human and collect their response"),
            String::new(),
            "Asking (agents: see --agent-help · scripts/automation: see --scripting-help):".to_string(),
            "  -m, --message <text>    Supply the shared message in place of <message> or --stdin".to_string(),
            "  -q, --question <text>   Ask a question; repeatable".to_string(),
            "  -o, --option <text>     Add a predefined answer option after a question".to_string(),
            "  -o!, --option! <text>   Same as -o, marks it as your recommended answer".to_string(),
            "  -f, --file <path>       Attach a file/image to the message; repeatable".to_string(),
            "  --stdin                 Read the message from stdin via a quoted heredoc (last on the command line)".to_string(),
            "  --single                Single choice (default: multiple choice)".to_string(),
            "  --select-only           Choice only: forbid free text/attachments (each question must have options)".to_string(),
            "  --output <text|json>    Output format (default: text)".to_string(),
            "  --whats-next            Ask \"what should we do next?\" with optional suggested tasks and project todos (see --agent-help)".to_string(),
            "  --no-reply              Send a message the user does not need to answer; returns at once (see --agent-help)".to_string(),
            "  --escalate <reason>      Escalate with a reason; use only as instructed by an away reply".to_string(),
            String::new(),
            "Management:".to_string(),
            "  setup [--text]          Guided setup after install: connect your Agents and, optionally, remote answering (terminal version when there is no graphical session)".to_string(),
            "  --settings [<page>]     Open the settings window (optional page, e.g. agents, remote/ios)".to_string(),
            "  --inbox [<request_id>]  Open the persistent inbox, optionally focusing a request (or Settings in classic mode)".to_string(),
            "  Inbox settings: general.newWindowDesign (default true), experimental.inboxMiniStyle (list/card/line),".to_string(),
            "                  experimental.inboxRaiseOnAsk, experimental.inboxSystemNotifications".to_string(),
            "  --history [--all]       Open the reply history window (current project; --all for every project)".to_string(),
            "  --caller-agent antigravity  Declare the caller family (prefix before command; no session authority)".to_string(),
            format!("  {SHOW_LAST}  {}", show_last_description(lang)),
            "  --todos                 Open the project todos window (preselects current project)".to_string(),
            "  daemon <sub>            Manage the background daemon: status/stop/restart/start/logs (stop/restart drain active requests; add --force to terminate now)".to_string(),
            "  popup reload [--force]  Reload the active Popup Host with a newer binary while preserving unsent drafts".to_string(),
            "  update prepare          Windows: drain background processes before a manual update".to_string(),
            "  agents mode codex mcp [--env NAME=VALUE]  Merge explicit MCP environment overrides (repeatable)".to_string(),
            if collab {
                "  mcp                     Run as an MCP server over STDIO, exposing ask, show_last, todo, agents and set_session_title when enabled"
            } else {
                "  mcp                     Run as an MCP server over STDIO, exposing ask, show_last, todo and set_session_title"
            }
            .to_string(),
            "  todo <sub>              Project todos: add [-f path] <text> / list [--ids] / show <todo> / claim <todo> / release <todo> / note <todo> / ask-later <todo> / done <todo> / attach / detach / rm / clear / help".to_string(),
            "  away <sub>              Away mode: on [note] [--session] / off [--session|--here] / status (only you can turn it off, on all devices by default or just this device with --here)".to_string(),
            "  channel <sub>           Configure IM and Multi-Device Interconnect without a GUI (see 'channel help' and 'channel mobile peer help')".to_string(),
            if collab {
                "  agents <sub>            Agent status, collaboration, session title & integrations (monitor/title/mode/show/update; see 'agents help')"
            } else {
                "  agents <sub>            Agent status, session title & integrations (monitor/title/mode/show/update; see 'agents help')"
            }
            .to_string(),
            "  cursor [-- <args>]      Launch Cursor CLI; the Node-based CLI gets experimental session protection (macOS)".to_string(),
            "  cursor shortcut <name> Create a terminal shortcut for AskHuman cursor (macOS)".to_string(),
            "  config <sub>            Generic config key/value fallback (show/get/set/unset/reset/path, see 'config help')".to_string(),
            "  doctor [--json]         One-screen health check (daemon, installed binaries, channels, integrations; 'doctor install' checks the installed binaries alone)".to_string(),
            String::new(),
            "Help:".to_string(),
            "  --agent-help            Concise usage tuned for AI agents (asking)".to_string(),
            "  --scripting-help        Usage for scripts/automation (choice-only, single, JSON output)".to_string(),
            "  --capabilities          Print machine-readable JSON of supported CLI features".to_string(),
            "  --help, -h              Show this help".to_string(),
            "  --version, -v           Show version".to_string(),
        ]
        .into_iter()
        .filter(|line| notes || !line.starts_with(NO_REPLY_OPTION_LINE))
        .collect::<Vec<_>>()
        .join("\n"),
        Lang::Zh => [
            format!("{prog} - Human-In-The-Loop 交互工具"),
            String::new(),
            "用法:".to_string(),
            format!("  {prog} <message> [选项]         向人类提问并收集回应"),
            String::new(),
            "提问（AI 见 --agent-help · 脚本/自动化见 --scripting-help）:".to_string(),
            "  -m, --message <text>    指定共享消息，与位置参数 <message>、--stdin 三选一".to_string(),
            "  -q, --question <text>   提出问题，可多次出现".to_string(),
            "  -o, --option <text>     跟随问题之后，添加预定义回答选项".to_string(),
            "  -o!, --option! <text>   同 -o，并标记为你的推荐答案".to_string(),
            "  -f, --file <path>       为消息附带文件/图片，可多次出现".to_string(),
            "  --stdin                 用带引号 heredoc 从标准输入读取消息（写在命令最后）".to_string(),
            "  --single                单选（默认多选）".to_string(),
            "  --select-only           严格选择：禁用自由文本/附件（每题必须有选项）".to_string(),
            "  --output <text|json>    输出格式（默认 text）".to_string(),
            "  --whats-next            提问「接下来做什么？」，可附建议任务，本项目待办也作为选项（见 --agent-help）".to_string(),
            "  --no-reply              发送无需回答的留言，立即返回（见 --agent-help）".to_string(),
            "  --escalate <理由>        带理由升级提问；仅按离开自动回复的指引使用".to_string(),
            String::new(),
            "管理:".to_string(),
            "  setup [--text]          安装后的引导设置：接入 Agent，并可选配置远程回答（没有图形会话时使用终端版）".to_string(),
            "  --settings [<页面>]     启动设置界面（可选直达页面，如 agents、remote/ios）".to_string(),
            "  --inbox [<request_id>]  打开常驻主窗口，可选定位到指定请求（经典模式下打开设置）".to_string(),
            "  主窗口设置：general.newWindowDesign（默认开启）、experimental.inboxMiniStyle（list/card/line）、".to_string(),
            "              experimental.inboxRaiseOnAsk、experimental.inboxSystemNotifications".to_string(),
            "  --history [--all]       启动回复历史窗口（默认当前项目；--all 查看全部项目）".to_string(),
            "  --caller-agent antigravity  声明调用家族（放在命令前，不提供会话身份）".to_string(),
            format!("  {SHOW_LAST}  {}", show_last_description(lang)),
            "  --todos                 启动项目待办窗口（预选当前项目）".to_string(),
            "  daemon <子命令>          管理后台 daemon：status/stop/restart/start/logs（stop/restart 默认等在途请求完结；--force 立即终止）".to_string(),
            "  popup reload [--force]  无损重新加载已更新版本的弹窗进程并保留当前未提交草稿".to_string(),
            "  update prepare          Windows：手动更新前排空并关闭后台进程".to_string(),
            "  agents mode codex mcp [--env NAME=VALUE]  合并显式 MCP 环境变量覆盖（可重复）".to_string(),
            if collab {
                "  mcp                     以 MCP server（STDIO）运行，按配置暴露 ask、show_last、todo、agents 与 set_session_title"
            } else {
                "  mcp                     以 MCP server（STDIO）运行，暴露 ask、show_last、todo 与 set_session_title"
            }
            .to_string(),
            "  todo <子命令>            项目待办：add [-f 路径] <文本> / list [--ids] / show <待办> / claim <待办> / release <待办> / note <待办> / ask-later <待办> / done <待办> / attach / detach / rm / clear / help".to_string(),
            "  away <子命令>            离开模式：on [备注] [--session] / off [--session|--here] / status（Agent 可以开启，只有你能关闭。off 默认关闭全部设备的离开模式，--here 只关闭本机）".to_string(),
            "  channel <子命令>         在命令行配置 IM 渠道与多设备互联（见 'channel help' 和 'channel mobile peer help'）".to_string(),
            if collab {
                "  agents <子命令>          Agent 状态、协作、会话标题与集成（monitor/title/mode/show/update；见 'agents help'）"
            } else {
                "  agents <子命令>          Agent 状态、会话标题与集成（monitor/title/mode/show/update；见 'agents help'）"
            }
            .to_string(),
            "  cursor [-- <参数>]     启动 Cursor CLI；基于 Node 的旧版 CLI 附带实验性会话防护（macOS）".to_string(),
            "  cursor shortcut <名称> 生成 AskHuman cursor 的终端快捷命令（macOS）".to_string(),
            "  config <子命令>          通用配置键值兜底（show/get/set/unset/reset/path，见 'config help'）".to_string(),
            "  doctor [--json]         一屏体检（daemon、已装二进制、渠道、集成；'doctor install' 只检查已装二进制）".to_string(),
            String::new(),
            "帮助:".to_string(),
            "  --agent-help            面向 AI 的精简提问用法".to_string(),
            "  --scripting-help        面向脚本/自动化的用法（严格选择、单选、JSON 输出）".to_string(),
            "  --capabilities          输出机器可读的 JSON 能力声明（供外部编排器探测特性）".to_string(),
            "  --help, -h              显示此帮助信息".to_string(),
            "  --version, -v           显示版本信息".to_string(),
        ]
        .into_iter()
        .filter(|line| notes || !line.starts_with(NO_REPLY_OPTION_LINE))
        .collect::<Vec<_>>()
        .join("\n"),
    }
}

/// 共享：提问参数说明（agent-help 用完整版；scripting-help 取其 `-q`/`-o` 等核心子集）。
fn ask_arg_lines(lang: Lang) -> Vec<String> {
    let prog = program_name();
    match lang {
        Lang::En => vec![
            format!("  <Message>             Shared description for all questions (optional; Markdown. ```html preview draws inline HTML: run `{prog} help html` before writing one)"),
            "  -m, --message <text>  Supply <Message> anywhere. Use only one of <Message>, -m, or --stdin.".to_string(),
            "  -f, --file <path>     Attach a file or image to the Message (absolute/relative/~; self-contained .html/.htm files render live in an offline sandbox); repeatable".to_string(),
            "  -q, --question <text> Ask a question; repeatable".to_string(),
            "  -o, --option <text>   Add a predefined answer option after a question".to_string(),
            "  -o!, --option! <text> Same as -o, and marks that option as your recommended answer".to_string(),
            "  --stdin               Read the <Message> from stdin via a quoted heredoc (write the heredoc last on the command line)".to_string(),
        ],
        Lang::Zh => vec![
            format!("  <Message>             所有问题的共享描述（可选；Markdown。```html preview 会内联绘制 HTML，写之前先运行 `{prog} help html`）"),
            "  -m, --message <text>  可在任意位置指定共享消息，与位置参数 <Message>、--stdin 三选一".to_string(),
            "  -f, --file <path>     为 Message 附带文件或图片（绝对/相对/~；自包含 .html/.htm 文件支持离线沙箱实时渲染预览），可多次出现".to_string(),
            "  -q, --question <text> 提出问题，可多次出现".to_string(),
            "  -o, --option <text>   跟随在问题后，添加预定义回答选项".to_string(),
            "  -o!, --option! <text> 同 -o，并把该选项标记为你的推荐答案".to_string(),
            "  --stdin               用带引号的 heredoc 从标准输入读取 <Message>（heredoc 写在命令最后）".to_string(),
        ],
    }
}

/// 共享：严格选择 / 单选 / 输出格式开关（scripting-help 用；与 `--help` 提问块一致）。
fn script_flag_lines(lang: Lang) -> Vec<String> {
    match lang {
        Lang::En => vec![
            "  --single              Single choice instead of the default multiple choice".to_string(),
            "  --select-only         Choice only: forbid free text/attachments (every question must have -o options)".to_string(),
            "  --output <text|json>  Output format (default: text); json is recommended for scripts".to_string(),
        ],
        Lang::Zh => vec![
            "  --single              单选（默认多选）".to_string(),
            "  --select-only         严格选择：禁用自由文本/附件（每题必须有 -o 选项）".to_string(),
            "  --output <text|json>  输出格式（默认 text）；脚本建议用 json".to_string(),
        ],
    }
}

/// 共享：文本结果字段标记（取自 `output::MARKER_*`，保证与实际输出一致）。
fn result_field_lines(lang: Lang) -> Vec<String> {
    let m_opts = output::MARKER_SELECTED_OPTIONS;
    let m_input = output::MARKER_USER_INPUT;
    let m_files = output::MARKER_FILES;
    let m_notes = output::MARKER_USER_ANNOTATIONS;
    let m_status = output::MARKER_STATUS;
    match lang {
        Lang::En => vec![
            format!("  {m_opts}  Predefined options the user checked"),
            format!("  {m_input}        Free-form text the user typed"),
            format!("  {m_files}             Local paths the user attached (images/files/dirs; tell type by extension)"),
            format!("  {m_notes}  The user's notes on passages of your message: a quoted passage (> …) followed by the note"),
            format!("  {m_status}            State of this request (cancelled, unanswered, replayed answer); follow its text"),
        ],
        Lang::Zh => vec![
            format!("  {m_opts}  用户勾选的预定义选项"),
            format!("  {m_input}        用户输入的自由文本"),
            format!("  {m_files}             用户附带的本地路径（图片/文件/目录，按后缀区分类型）"),
            format!("  {m_notes}  用户对你消息中某些段落写的附注：引用的原文（> …）后跟附注内容"),
            format!("  {m_status}            本次提问的状态（取消 / 未作答 / 重放的旧回答），按其中说明处理"),
        ],
    }
}

/// 共享：退出码（scripting-help 用）。
fn exit_code_lines(lang: Lang) -> Vec<String> {
    match lang {
        Lang::En => vec![
            "  0   Answered, cancelled, or auto-replied (see action/status in the output)".to_string(),
            "  1   Invalid arguments or a runtime error (details on stderr)".to_string(),
            "  2   Suppressed in a silent session (ASKHUMAN_SILENT) or delegated child session (details on stderr)".to_string(),
            "  3   No available channel, daemon unreachable / disconnected, or the request was interrupted (e.g. a supervised session ended; details on stderr)".to_string(),
        ],
        Lang::Zh => vec![
            "  0   用户已作答、已取消，或已自动回复（结果中的 action/status 区分）".to_string(),
            "  1   参数错误或运行时错误（详情见 stderr）".to_string(),
            "  2   当前会话处于静默（ASKHUMAN_SILENT）或被委派的子会话而被抑制（详情见 stderr）".to_string(),
            "  3   无可用渠道、daemon 无法连接／中途断开，或请求被中断（如托管会话结束；详情见 stderr）".to_string(),
        ],
    }
}

/// 面向 AI 的精简用法：调用方式、参数、文本结果区块与示例。
/// 结果标记取自 `output::MARKER_*`，确保「文档」与「实际输出」一致。
///
/// `notes` is the Agent-notes switch (docs/specs/agent-notes.md D24): the `--no-reply` section is
/// only written while it is on, so with it off this is the text from before notes existed.
/// `collab` is the Agent Collaboration switch (`agentCollaboration.enabled`): the collaboration
/// line is omitted while it is off.
pub fn agent_help_text(lang: Lang, notes: bool, collab: bool) -> String {
    let prog = program_name();
    let mut out: Vec<String> = Vec::new();
    match lang {
        Lang::En => {
            out.push(format!("{prog} — ask a human and collect their response."));
            out.push(String::new());
            out.push("Invocation:".to_string());
            out.push(format!(
                "  {prog} '<Message>' [-f '<file>' ...] [-q '<question>' [-o '<option>' ...] ...]"
            ));
            out.push(String::new());
            out.push("Arguments:".to_string());
            out.extend(ask_arg_lines(lang));
            out.push(String::new());
            out.push("User response (returned only when present):".to_string());
            out.extend(result_field_lines(lang));
            out.push(String::new());
            out.push("Multi-question output:".to_string());
            out.push(
                "  Each question is grouped under \"# Qn\", with questions separated by \"---\""
                    .to_string(),
            );
            out.push(String::new());
            out.push("Examples:".to_string());
            out.push("  Single-quote flag values ('...') to prevent shell expansion of backticks and $. For long Markdown or text with single quotes or backticks, use --stdin <<'EOF'.".to_string());
            out.push(format!(
                "  {prog} -q 'Proceed with deploy?' -o! 'Proceed' -o 'Stop'"
            ));
            out.push(format!("  {prog} 'Review this change?' -f ./diff.patch -q 'Continue?' -o 'Continue' -o 'Stop'"));
            out.push(format!("  {prog} 'A few things to confirm' -q 'Keep logs?' -o 'Keep' -o 'Clear' -q 'Enable cache?' -o 'On' -o 'Off'"));
            // Heredoc must be last on the command line (put -q/-o before --stdin).
            out.push(format!(
                "  {prog} -q 'Continue?' -o 'Continue' -o 'Stop' --stdin <<'EOF'"
            ));
            out.push(
                "# A long Markdown message with `backticks`, $vars and \"quotes\"".to_string(),
            );
            out.push("EOF".to_string());
            out.push(String::new());
            out.push("Project todos:".to_string());
            out.push("  Store a reminder for the user or a task they asked to do later; not your internal work plan.".to_string());
            out.push(
                "  Keep it to one actionable sentence, preferably no more than 100 characters."
                    .to_string(),
            );
            out.push(format!(
                "  Add when the user asks or defers a concrete task: {prog} todo add '<task>'"
            ));
            out.push(format!(
                "  Attach files only when explicitly requested: {prog} todo add -f <path> -- '<task>'; use todo attach/detach for existing entries."
            ));
            out.push(format!(
                "  Before you work on a todo, claim it so no other agent takes it: {prog} todo claim <todo> (its number in `{prog} todo list`, or its id from `{prog} todo list --ids`); {prog} todo release <todo> gives it back. Leave todos another agent has claimed alone."
            ));
            out.push(format!(
                "  Mark a todo you claimed complete with {prog} todo done <todo> once you finished the work; never claim or complete a reminder meant for the user."
            ));
            out.push(format!(
                "  Write progress or a result on a todo with {prog} todo note <todo> '<text>'. A question for the user that need not be answered now: {prog} todo ask-later <todo> -q '<question>' [-o '<option>']; the todo then waits for their reply and cannot be claimed until they answer, and the answer is in {prog} todo show <todo>."
            ));
            out.push(format!(
                "  To mention a todo in a message to the user, paste the `ref` that {prog} todo list --ids, show or claim prints, a link like [label](askhuman://todo/<id>): the user sees a chip that opens the todo. A link like that from the user points at a todo: read it with {prog} todo show <id from the link>."
            ));
            out.push(format!("  More: {prog} todo help"));

            if collab {
                out.push(format!(
                    "  Agent collaboration: {prog} agents list|read|wait|send|spawn|inbox|reply|adopt|detach|close|history|dock"
                ));
                out.push(format!(
                    "  To mention an Agent session in a message to the user, paste the `ref` that {prog} agents list, spawn, inbox or read prints, a link like [label](askhuman://agent/<kind>:<id>): the user sees a chip that opens the session. A link like that from the user can be passed directly as <target> to {prog} agents read/send/wait/adopt/detach/close/history."
                ));
            }
            out.push(String::new());
            out.push("End-of-task handoff (--whats-next):".to_string());
            out.push("  Explicit background-check exceptions in the applicable interaction protocol do not require this handoff.".to_string());
            out.push(format!(
                "  {prog} --whats-next ['<completion report>'] [-o[!] '<suggested task>' ...] [-f '<file>' ...] [--stdin]"
            ));
            out.push("  Run only after the current task is fully complete, to request a separate next task.".to_string());
            out.push(
                "  Use normal AskHuman questions for anything within the current task. The user"
                    .to_string(),
            );
            out.push(
                "  replies with the next task (start it immediately), or approves ending — only"
                    .to_string(),
            );
            out.push(
                "  then may you end it. -o/-o! work as above and give your suggested next"
                    .to_string(),
            );
            out.push(
                "  tasks; never add an end/stop option because ending is built in. Takes no"
                    .to_string(),
            );
            out.push("  -q (the question is fixed).".to_string());
            out.push(String::new());
            if notes {
                // docs/specs/agent-notes.md §4.4: says what the flag is for; the parser rejects the options
                // that cannot go with it, so they are not listed here.
                out.push("Non-blocking message (--no-reply):".to_string());
                out.push(format!(
                    "  {prog} --no-reply '<message>' [-f '<file>' ...] [--stdin]"
                ));
                out.push(
                    "  Tell the user something while you keep working: a finding, an interim result, an answer to an"
                        .to_string(),
                );
                out.push(
                    "  earlier question. Returns immediately; no reply is expected.".to_string(),
                );
                out.push(format!("  Each note returns a note_id. Look it up later with {prog} --show-last --note <note_id> [--full]."));
                out.push(String::new());
            }
            out.push("Away mode:".to_string());
            out.push(
                "  AskHuman's automatic reply explains how to continue and when to escalate."
                    .to_string(),
            );
            out.push(
                "  When instructed to escalate, pass --escalate \"reason\"; for MCP, use escalate: \"reason\"."
                    .to_string(),
            );
            out.push(String::new());
            out.push("Context-compaction recovery:".to_string());
            out.push(format!(
                "  Run {prog} --show-last after summarization, or whenever the exact last AskHuman question/answer is uncertain."
            ));
        }
        Lang::Zh => {
            out.push(format!("{prog} —— 向人类发起提问并收集回应。"));
            out.push(String::new());
            out.push("调用方式:".to_string());
            out.push(format!(
                "  {prog} '<Message>' [-f '<文件>' ...] [-q '<问题>' [-o '<选项>' ...] ...]"
            ));
            out.push(String::new());
            out.push("参数说明:".to_string());
            out.extend(ask_arg_lines(lang));
            out.push(String::new());
            out.push("用户回应（仅在有内容时返回）:".to_string());
            out.extend(result_field_lines(lang));
            out.push(String::new());
            out.push("多问题输出:".to_string());
            out.push("  每题以「# Qn」分组，题与题之间用「---」分隔".to_string());
            out.push(String::new());
            out.push("使用示例:".to_string());
            out.push("  参数值用单引号 '...' 包住，避免 shell 展开反引号和 $。长 Markdown 或含单引号、反引号的文本请用 --stdin <<'EOF'。".to_string());
            out.push(format!("  {prog} -q '要继续部署吗？' -o! '继续' -o '停止'"));
            out.push(format!(
                "  {prog} '看看这个改动？' -f ./diff.patch -q '要继续吗？' -o '继续' -o '停止'"
            ));
            out.push(format!("  {prog} '以下是几处待确认' -q '保留日志？' -o '保留' -o '清除' -q '开启缓存？' -o '开' -o '关'"));
            // heredoc 必须写在命令最后（先 -q/-o，再 --stdin）。
            out.push(format!(
                "  {prog} -q '要继续吗？' -o '继续' -o '停止' --stdin <<'EOF'"
            ));
            out.push("# 含 `反引号`、$VAR 与 \"引号\" 的长 Markdown 消息".to_string());
            out.push("EOF".to_string());
            out.push(String::new());
            out.push("项目待办:".to_string());
            out.push(
                "  用于提醒用户操作，或记录用户要求稍后执行的任务；不是 Agent 的内部工作计划。"
                    .to_string(),
            );
            out.push("  建议写成一个可执行的句子，尽量不超过 100 个字符。".to_string());
            out.push(format!(
                "  用户要求添加或明确延后具体任务时使用：{prog} todo add '<任务>'"
            ));
            out.push(format!(
                "  仅在用户明确要求时添加文件：{prog} todo add -f <路径> -- '<任务>'；已有条目用 todo attach/detach。"
            ));
            out.push(format!(
                "  开始处理某条待办前先认领，免得别的 Agent 重复去做：{prog} todo claim <待办>（待办可以是 `{prog} todo list` 里的编号，或 `{prog} todo list --ids` 里的 id）；不做了用 {prog} todo release <待办> 还回队列。别的 Agent 已认领的待办不要碰。"
            ));
            out.push(format!(
                "  你认领的待办做完后，用 {prog} todo done <待办> 标记完成；给用户本人的提醒类待办不要认领，也不要代为完成。"
            ));
            out.push(format!(
                "  在待办上写进度或结果：{prog} todo note <待办> '<文字>'。有问题要问用户、但不必当场等答案：{prog} todo ask-later <待办> -q '<问题>' [-o '<选项>']；这条待办随后进入「等待人类回复」，用户回答前不能认领，答案用 {prog} todo show <待办> 查看。"
            ));
            out.push(format!(
                "  在给用户的消息里提到某条待办时，把 {prog} todo list --ids / show / claim 打印的 `ref`（形如 [标签](askhuman://todo/<id>)）原样贴进去，用户会看到可点开的标签；用户发给你的这种链接指向一条待办，用 {prog} todo show <链接里的 id> 读取。"
            ));
            out.push(format!("  更多：{prog} todo help"));

            if collab {
                out.push(format!(
                    "  Agent 协作：{prog} agents list|read|wait|send|spawn|inbox|reply|adopt|detach|close|history|dock"
                ));
                out.push(format!(
                    "  在给用户的消息里提到某个 Agent 会话时，把 {prog} agents list / spawn / inbox / read 打印的 `ref`（形如 [标题](askhuman://agent/<kind>:<id>)）原样贴进去，用户会看到可点开的会话标签；用户发给你的这种链接可直接作为 <target> 传给 {prog} agents read/send/wait/adopt/detach/close/history。"
                ));
            }
            out.push(String::new());
            out.push("任务完成后的交接（--whats-next）:".to_string());
            out.push("  当前交互协议明确豁免的后台检查不需要这项交接。".to_string());
            out.push(format!(
                "  {prog} --whats-next ['<完成报告>'] [-o[!] '<建议任务>' ...] [-f '<文件>' ...] [--stdin]"
            ));
            out.push(
                "  仅在当前任务完全完成后运行，用于领取一个独立的下一任务。当前任务内的任何"
                    .to_string(),
            );
            out.push(
                "  问题都用普通 AskHuman 提问。用户会给出下一个任务（立即开始执行），或确认"
                    .to_string(),
            );
            out.push(
                "  结束——仅此时才可结束。-o/-o! 用法同上，给出你建议的下一任务；不要添加"
                    .to_string(),
            );
            out.push("  结束/停止选项，因为结束项已内置。不接受 -q（问题固定）。".to_string());
            out.push(String::new());
            if notes {
                out.push("非阻塞留言（--no-reply）:".to_string());
                out.push(format!(
                    "  {prog} --no-reply '<消息>' [-f '<文件>' ...] [--stdin]"
                ));
                out.push(
                    "  在继续工作的同时告诉用户一件事：发现、阶段性结果、对先前问题的回答。立即返回，不期待回复。"
                        .to_string(),
                );
                out.push(format!("  每条留言都会返回 note_id。稍后可用 {prog} --show-last --note <note_id> [--full] 查看。"));
                out.push(String::new());
            }
            out.push("离开模式:".to_string());
            out.push("  AskHuman 会在自动回复中说明如何继续，以及何时可以升级。".to_string());
            out.push(
                "  按该指引升级时传 --escalate \"理由\"；MCP 对应 escalate: \"理由\"。".to_string(),
            );
            out.push(String::new());
            out.push("上下文压缩恢复:".to_string());
            out.push(format!(
                "  被摘要后，或不确定上一次 AskHuman 问答的精确内容时，运行 {prog} --show-last。"
            ));
        }
    }
    out.join("\n")
}

/// 面向脚本/自动化的用法：强调严格选择、单选、JSON 输出与退出码。
/// 与 `agent_help_text` 共用 `ask_arg_lines`/`script_flag_lines`/`exit_code_lines` 片段。
pub fn scripting_help_text(lang: Lang) -> String {
    let prog = program_name();
    let mut out: Vec<String> = Vec::new();
    match lang {
        Lang::En => {
            out.push(format!(
                "{prog} — collect a structured choice from a human, for scripts/automation."
            ));
            out.push(String::new());
            out.push("Invocation:".to_string());
            out.push(format!("  {prog} \"<Message>\" -q \"<question>\" -o \"<option>\" ... [--single] [--select-only] [--output json]"));
            out.push(String::new());
            out.push("Asking arguments (same as --agent-help):".to_string());
            out.extend(ask_arg_lines(lang));
            out.push(String::new());
            out.push("Scripting options:".to_string());
            out.extend(script_flag_lines(lang));
            out.push(String::new());
            out.push("Exit codes:".to_string());
            out.extend(exit_code_lines(lang));
            out.push(String::new());
            out.push("JSON output (--output json):".to_string());
            out.push(
                "  action   \"answer\" when the user responded, \"cancel\" when they cancelled,"
                    .to_string(),
            );
            out.push(
                "           \"auto_reply\" when away mode answered instead (read status)"
                    .to_string(),
            );
            out.push(
                "  channel  Which channel the response came from (popup/slack/feishu/...)"
                    .to_string(),
            );
            out.push(
                "  answers  Present only for \"answer\"; one entry per ANSWERED question:"
                    .to_string(),
            );
            out.push("    question_index    0-based index of the question".to_string());
            out.push(
                "    selected_options  Option texts the user picked (single choice → exactly one)"
                    .to_string(),
            );
            out.push("    selected_indices  0-based indices of those options".to_string());
            out.push(
                "    user_input        Free text (omitted under --select-only or when empty)"
                    .to_string(),
            );
            out.push("    files             Local paths attached (omitted when none)".to_string());
            out.push("  Empty/omitted fields and unanswered questions are dropped to keep the JSON small.".to_string());
            out.push(String::new());
            out.push("Example:".to_string());
            out.push(format!("  {prog} -q \"Deploy target?\" -o \"staging\" -o! \"production\" --single --select-only --output json"));
        }
        Lang::Zh => {
            out.push(format!("{prog} —— 面向脚本/自动化，收集结构化的人类选择。"));
            out.push(String::new());
            out.push("调用方式:".to_string());
            out.push(format!("  {prog} \"<Message>\" -q \"<问题>\" -o \"<选项>\" ... [--single] [--select-only] [--output json]"));
            out.push(String::new());
            out.push("提问参数（同 --agent-help）:".to_string());
            out.extend(ask_arg_lines(lang));
            out.push(String::new());
            out.push("脚本选项:".to_string());
            out.extend(script_flag_lines(lang));
            out.push(String::new());
            out.push("退出码:".to_string());
            out.extend(exit_code_lines(lang));
            out.push(String::new());
            out.push("JSON 输出（--output json）:".to_string());
            out.push(
                "  action   用户作答为 \"answer\"，取消为 \"cancel\"，离开模式代为回复为 \"auto_reply\"（见 status）"
                    .to_string(),
            );
            out.push("  channel  回应来自哪个渠道（popup/slack/feishu/...）".to_string());
            out.push("  answers  仅 \"answer\" 时出现；每个「已作答」的问题一条:".to_string());
            out.push("    question_index    问题的 0 基下标".to_string());
            out.push("    selected_options  用户选择的选项原文（单选时恰好一个）".to_string());
            out.push("    selected_indices  这些选项的 0 基下标".to_string());
            out.push("    user_input        自由文本（--select-only 或为空时省略）".to_string());
            out.push("    files             附带的本地路径（无则省略）".to_string());
            out.push("  空字段与未作答的问题都会被省略，以减小 JSON 体积。".to_string());
            out.push(String::new());
            out.push("示例:".to_string());
            out.push(format!("  {prog} -q \"部署目标？\" -o \"staging\" -o! \"production\" --single --select-only --output json"));
        }
    }
    out.join("\n")
}

pub fn version_text() -> String {
    format!("AskHuman v{}", env!("CARGO_PKG_VERSION"))
}

/// `AskHuman help <subcommand>` shows `<subcommand> help` (docs/specs/ask-call-shapes.md D19).
/// For `cursor` it shows `cursor --help` because `cursor help` forwards to `cursor-agent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpTopic {
    Agents,
    Away,
    Channel,
    Config,
    Cursor,
    Daemon,
    Dev,
    Doctor,
    Popup,
    Setup,
    Todo,
    TodoSync,
    Update,
}

impl HelpTopic {
    fn parse(word: &str) -> Option<Self> {
        Some(match word.to_ascii_lowercase().as_str() {
            "agents" => Self::Agents,
            "away" => Self::Away,
            "channel" => Self::Channel,
            "config" => Self::Config,
            "cursor" => Self::Cursor,
            "daemon" => Self::Daemon,
            "dev" => Self::Dev,
            "doctor" => Self::Doctor,
            "popup" => Self::Popup,
            "setup" => Self::Setup,
            "todo" => Self::Todo,
            "todo-sync" => Self::TodoSync,
            "update" => Self::Update,
            _ => return None,
        })
    }
}

/// What a command line that starts with the word `help` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelpRequest {
    /// `AskHuman help`, and `AskHuman help <word>` for any word that names no subcommand with a help
    /// of its own: how to ask, which is what an Agent that types it is after (the text of
    /// `--agent-help`).
    Asking,
    /// `AskHuman help html`: how to write an HTML preview (`cli::html_guide`), the one message format
    /// whose rules an Agent cannot guess.
    HtmlGuide,
    /// `AskHuman help <subcommand> [more…]`: what `<subcommand> help [more…]` prints.
    Topic { topic: HelpTopic, rest: Vec<String> },
}

/// Reads `args` (the command line without the program name) as a request for help.
///
/// `help` is not an option, so as the first word it would be taken for the message of an ask and
/// put to the human, while the Agent that typed it waits for an answer that cannot help it
/// (docs/specs/ask-call-shapes.md D19). It is a request for help only while no option follows: with
/// one (`help -q …`, `help --whats-next`) the line keeps meaning an ask, and `-q help` is how a
/// question that really is the word "help" is written. `from_mcp` tells whether this is the child
/// process the MCP server starts for an ask: there the first word is the model's own message, and a
/// message that reads "help" is a question like any other. It is asked only of a line that otherwise
/// looks like a request for help, so every other command line skips what it costs.
pub fn help_request(args: &[String], from_mcp: impl FnOnce() -> bool) -> Option<HelpRequest> {
    let (first, rest) = args.split_first()?;
    if !first.eq_ignore_ascii_case("help") || rest.iter().any(|word| word.starts_with('-')) {
        return None;
    }
    if from_mcp() {
        return None;
    }
    let word = rest.first();
    Some(match word.and_then(|word| HelpTopic::parse(word)) {
        Some(topic) => HelpRequest::Topic {
            topic,
            rest: rest[1..].to_vec(),
        },
        None if word.is_some_and(|word| word.eq_ignore_ascii_case("html")) => {
            HelpRequest::HtmlGuide
        }
        None => HelpRequest::Asking,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_basename_from_path() {
        assert_eq!(
            program_name_from(Some("/usr/local/bin/AskHuman")),
            "AskHuman"
        );
        assert_eq!(program_name_from(Some("./AskHuman")), "AskHuman");
    }

    #[test]
    fn keeps_name_without_separator() {
        assert_eq!(program_name_from(Some("AskHuman")), "AskHuman");
        assert_eq!(program_name_from(Some("mycli ask")), "mycli ask");
    }

    #[test]
    fn falls_back_when_missing_or_empty() {
        assert_eq!(program_name_from(None), "AskHuman");
        assert_eq!(program_name_from(Some("")), "AskHuman");
        assert_eq!(program_name_from(Some("   ")), "AskHuman");
    }

    #[test]
    fn help_localized_by_lang() {
        let en = help_text(Lang::En, true, false);
        assert!(en.contains("<message>"));
        assert!(en.contains("Human-in-the-loop interaction tool"));
        let zh = help_text(Lang::Zh, true, false);
        assert!(zh.contains("用法:"));
    }

    #[test]
    fn agent_help_markers_match_output() {
        // agent-help 文档里的标记必须与 output.rs 实际输出常量一致（恒英文）。
        for lang in [Lang::En, Lang::Zh] {
            let h = agent_help_text(lang, true, false);
            assert!(h.contains(output::MARKER_SELECTED_OPTIONS));
            assert!(h.contains(output::MARKER_USER_INPUT));
            assert!(h.contains(output::MARKER_FILES));
            assert!(h.contains(output::MARKER_USER_ANNOTATIONS));
            assert!(h.contains(output::MARKER_STATUS));
        }
    }

    #[test]
    fn scripting_help_covers_script_flags_and_json() {
        for lang in [Lang::En, Lang::Zh] {
            let h = scripting_help_text(lang);
            assert!(h.contains("--select-only"));
            assert!(h.contains("--single"));
            assert!(h.contains("--output"));
            assert!(h.contains("question_index"));
            assert!(h.contains("selected_indices"));
        }
    }

    #[test]
    fn scripting_help_documents_exit_codes_in_both_languages() {
        for (lang, auto_reply, delegated, channel, interrupted) in [
            (
                Lang::En,
                "auto-replied",
                "delegated child session",
                "No available channel",
                "interrupted (e.g. a supervised session ended",
            ),
            (
                Lang::Zh,
                "已自动回复",
                "被委派的子会话",
                "无可用渠道",
                "请求被中断（如托管会话结束",
            ),
        ] {
            let help = scripting_help_text(lang);
            let exit = |prefix: &str| help.lines().find(|line| line.starts_with(prefix)).unwrap();
            let ok = exit("  0   ");
            assert!(ok.contains("action/status") && ok.contains(auto_reply));
            assert!(exit("  1   ").contains("stderr"));
            let suppressed = exit("  2   ");
            assert!(suppressed.contains("ASKHUMAN_SILENT") && suppressed.contains(delegated));
            assert!(!suppressed.contains("Codex"));
            let unavailable = exit("  3   ");
            assert!(
                unavailable.contains(channel)
                    && unavailable.contains("daemon")
                    && unavailable.contains(interrupted)
            );
        }
    }

    #[test]
    fn help_lists_mcp_overrides_and_optional_window_arguments() {
        for (lang, page) in [
            (Lang::En, "--settings [<page>]"),
            (Lang::Zh, "--settings [<页面>]"),
        ] {
            let help = help_text(lang, true, false);
            assert!(help.contains("agents mode codex mcp [--env NAME=VALUE]"));
            assert!(help.contains(page));
            assert!(help.contains("--inbox [<request_id>]"));
        }
    }

    #[test]
    fn help_has_three_sections() {
        let en = help_text(Lang::En, true, false);
        assert!(en.contains("Asking"));
        assert!(en.contains("Management:"));
        assert!(en.contains("--scripting-help"));
    }

    #[test]
    fn help_and_agent_help_cover_whats_next_and_todo() {
        // spec todo-whats-next D4/D6：--help 列出 --whats-next 与 todo 子命令；
        // --agent-help 只说用法与语义，不描述输出结构（第 19 轮定案：复用 Ask 标准区块）。
        for lang in [Lang::En, Lang::Zh] {
            let h = help_text(lang, true, false);
            assert!(h.contains("--whats-next"));
            assert!(h.contains("todo "));
            let ah = agent_help_text(lang, true, false);
            assert!(ah.contains("--whats-next"));
            assert!(ah.contains("todo add"));
            // 旧「固定英文结束句」已废除，不应再出现在 help 里。
            assert!(!ah.contains("no more tasks"));
        }
    }

    #[test]
    fn inbox_help_names_the_local_settings_in_both_languages() {
        for lang in [Lang::En, Lang::Zh] {
            let help = help_text(lang, false, false);
            for key in [
                "--inbox",
                "general.newWindowDesign",
                "experimental.inboxMiniStyle",
                "experimental.inboxRaiseOnAsk",
                "experimental.inboxSystemNotifications",
            ] {
                assert!(help.contains(key), "{key}");
            }
            assert!(!help.contains("experimental inbox"));
        }
    }

    #[test]
    fn help_lists_the_setup_subcommand_first_in_management() {
        for lang in [Lang::En, Lang::Zh] {
            let help = help_text(lang, true, false);
            let setup = help.find("setup [--text]").expect("setup is listed");
            let settings = help.find("--settings").expect("settings is listed");
            assert!(setup < settings, "{help}");
        }
    }

    #[test]
    fn help_lists_the_away_subcommand() {
        for lang in [Lang::En, Lang::Zh] {
            let help = help_text(lang, true, false);
            assert!(help.contains("away "));
            assert!(help.contains("--session"));
            assert!(help.contains("--here"));
        }
    }

    #[test]
    fn help_and_agent_help_cover_context_recovery_in_both_languages() {
        for lang in [Lang::En, Lang::Zh] {
            let help = help_text(lang, true, false);
            let agent = agent_help_text(lang, true, false);
            assert!(help.contains("--show-last [N] [--full]"));
            assert_eq!(
                show_last_usage(lang, false),
                format!(
                    "{} {SHOW_LAST}\n{}",
                    program_name(),
                    show_last_description(lang)
                )
            );
            assert!(show_last_usage(lang, true).contains("--show-last --note <note_id> [--full]"));
            assert!(help.contains("-m, --message <text>"));
            assert!(agent.contains("-m, --message <text>"));
            assert!(help.contains("show_last"));
            assert!(agent.contains("--show-last"));
        }
    }

    #[test]
    fn agent_help_distinguishes_project_todos_from_internal_plans() {
        let en = agent_help_text(Lang::En, true, false);
        assert!(en.contains("user asks or defers a concrete task"));
        assert!(en.contains("not your internal work plan"));
        assert!(en.contains("one actionable sentence"));
        assert!(en.contains("no more than 100 characters"));

        let zh = agent_help_text(Lang::Zh, true, false);
        assert!(zh.contains("用户要求添加或明确延后具体任务时使用"));
        assert!(zh.contains("不是 Agent 的内部工作计划"));
        assert!(zh.contains("一个可执行的句子"));
        assert!(zh.contains("不超过 100 个字符"));
    }

    #[test]
    fn agent_help_has_agents_claim_a_todo_before_working_on_it_and_leave_reminders_alone() {
        let en = agent_help_text(Lang::En, true, false);
        assert!(en.contains("todo claim <todo>"));
        assert!(en.contains("todo release <todo>"));
        assert!(en.contains("Leave todos another agent has claimed alone"));
        assert!(en.contains("todo done <todo>"));
        assert!(en.contains("a todo you claimed complete"));
        assert!(en.contains("never claim or complete a reminder meant for the user"));

        let zh = agent_help_text(Lang::Zh, true, false);
        assert!(zh.contains("todo claim <待办>"));
        assert!(zh.contains("todo release <待办>"));
        assert!(zh.contains("别的 Agent 已认领的待办不要碰"));
        assert!(zh.contains("todo done <待办>"));
        assert!(zh.contains("你认领的待办做完后"));
        assert!(zh.contains("提醒类待办不要认领，也不要代为完成"));
    }

    #[test]
    fn agent_help_quotes_shell_arguments_and_shows_the_heredoc() {
        for lang in [Lang::En, Lang::Zh] {
            let help = agent_help_text(lang, true, false);
            for fragment in [
                "'<Message>'",
                "-q '",
                "-o '",
                "-o! '",
                "--whats-next ['",
                "--no-reply '",
                "'...'",
            ] {
                assert!(help.contains(fragment), "missing {fragment}");
            }
            assert!(help.matches("--stdin <<'EOF'").count() >= 2);
            for flag in ["-q", "-o", "-o!", "--no-reply"] {
                assert!(!help.contains(&format!("{flag} \"")));
            }
        }
    }

    #[test]
    fn agent_help_teaches_notes_and_questions_that_need_no_answer_now() {
        let en = agent_help_text(Lang::En, true, false);
        assert!(en.contains("todo note <todo> '<text>'"));
        assert!(en.contains("todo ask-later <todo> -q '<question>'"));
        assert!(en.contains("cannot be claimed until they answer"));
        assert!(en.contains("the answer is in "));

        let zh = agent_help_text(Lang::Zh, true, false);
        assert!(zh.contains("todo note <待办> '<文字>'"));
        assert!(zh.contains("todo ask-later <待办> -q '<问题>'"));
        assert!(zh.contains("等待人类回复"));
        assert!(zh.contains("用户回答前不能认领"));
    }

    #[test]
    fn agent_help_teaches_how_to_mention_a_todo() {
        let en = agent_help_text(Lang::En, true, false);
        assert!(en.contains("[label](askhuman://todo/<id>)"));
        assert!(en.contains("todo show <id from the link>"));
        let zh = agent_help_text(Lang::Zh, true, false);
        assert!(zh.contains("[标签](askhuman://todo/<id>)"));
        assert!(zh.contains("todo show <链接里的 id>"));
    }

    #[test]
    fn help_lists_the_todo_subcommands_and_the_one_todo_tool() {
        for lang in [Lang::En, Lang::Zh] {
            let help = help_text(lang, true, false);
            assert!(help.contains(" / show "), "{help}");
            assert!(help.contains(" / claim "), "{help}");
            assert!(help.contains(" / release "), "{help}");
            assert!(help.contains(" / note "), "{help}");
            assert!(help.contains(" / ask-later "), "{help}");
            assert!(help.contains(" / done "), "{help}");
            assert!(help.contains(" / help"), "{help}");
            // One tool of the MCP server now, not four.
            assert!(!help.contains("todo_complete"), "{help}");
            assert!(!help.contains("todo_add"), "{help}");
        }
    }

    #[test]
    fn agent_help_frames_whats_next_as_end_of_task_handoff() {
        let en = agent_help_text(Lang::En, true, false);
        assert!(en.contains("End-of-task handoff (--whats-next)"));
        assert!(en.contains("only after the current task is fully complete"));
        assert!(en.contains("-o/-o! work as above and give your suggested next\n  tasks; never add an end/stop option because ending is built in"));
        assert!(!en.contains("Omit them when there are no"));

        let zh = agent_help_text(Lang::Zh, true, false);
        assert!(zh.contains("任务完成后的交接（--whats-next）"));
        assert!(zh.contains("仅在当前任务完全完成后运行"));
        assert!(zh.contains(
            "-o/-o! 用法同上，给出你建议的下一任务；不要添加\n  结束/停止选项，因为结束项已内置"
        ));
        assert!(!zh.contains("无建议时省略"));
    }

    #[test]
    fn agent_help_says_what_no_reply_messages_are_for() {
        // docs/specs/agent-notes.md §4.4: the section says what the flag is for and what it does. It lists
        // no prohibitions and no option limits: the parser rejects the options that cannot go with --no-reply.
        let en = agent_help_text(Lang::En, true, false);
        assert!(en.contains("Non-blocking message (--no-reply):"));
        assert!(en.contains("--no-reply '<message>' [-f '<file>' ...] [--stdin]"));
        assert!(en.contains("Tell the user something while you keep working"));
        assert!(en.contains("Returns immediately; no reply is expected."));
        assert!(!en.contains("Not for asking questions"));
        assert!(!en.contains("Takes no -q/-o/--select-only"));
        let handoff = en
            .find("End-of-task handoff (--whats-next):")
            .expect("handoff section");
        let note = en
            .find("Non-blocking message (--no-reply):")
            .expect("note section");
        let away = en.find("Away mode:").expect("away section");
        assert!(handoff < note && note < away, "{en}");

        let zh = agent_help_text(Lang::Zh, true, false);
        assert!(zh.contains("非阻塞留言（--no-reply）:"));
        assert!(zh.contains("--no-reply '<消息>' [-f '<文件>' ...] [--stdin]"));
        assert!(zh.contains("在继续工作的同时告诉用户一件事"));
        assert!(zh.contains("立即返回，不期待回复"));
        assert!(!zh.contains("不要用于提问"));
        assert!(!zh.contains("不接受 -q/-o/--select-only"));
        let handoff = zh
            .find("任务完成后的交接（--whats-next）:")
            .expect("handoff section");
        let note = zh.find("非阻塞留言（--no-reply）:").expect("note section");
        let away = zh.find("离开模式:").expect("away section");
        assert!(handoff < note && note < away, "{zh}");

        for lang in [Lang::En, Lang::Zh] {
            assert!(
                help_text(lang, true, false).contains("  --no-reply "),
                "--help lists the flag"
            );
        }
    }

    /// What the on-text adds for `--no-reply`, taken out again: the option's `--help` line and the whole
    /// `--agent-help` section with the blank line that closes it.
    fn without_no_reply(text: &str) -> String {
        let mut kept = Vec::new();
        let mut in_section = false;
        for line in text.lines() {
            if line.starts_with("Non-blocking message (--no-reply):")
                || line.starts_with("非阻塞留言（--no-reply）:")
            {
                in_section = true;
                continue;
            }
            if in_section {
                in_section = !line.is_empty();
                continue;
            }
            if !line.starts_with(NO_REPLY_OPTION_LINE) {
                kept.push(line);
            }
        }
        kept.join("\n")
    }

    #[test]
    fn with_notes_off_the_help_texts_say_nothing_about_no_reply() {
        // docs/specs/agent-notes.md D24: off is the text from before notes existed, so an Agent reads no
        // trace of the option, and switching it on only adds the option's own lines.
        for lang in [Lang::En, Lang::Zh] {
            let agent = (
                agent_help_text(lang, true, false),
                agent_help_text(lang, false, false),
            );
            let help = (help_text(lang, true, false), help_text(lang, false, false));
            for off in [&agent.1, &help.1] {
                assert!(!off.contains("--no-reply"), "{off}");
                assert!(!off.contains("--async"), "{off}");
                assert!(!off.contains("Non-blocking message"), "{off}");
                assert!(!off.contains("非阻塞留言"), "{off}");
            }
            assert!(agent.0.contains("--no-reply") && help.0.contains("--no-reply"));
            // The old name is still understood but is not shown anywhere (docs/specs/ask-call-shapes.md D13).
            assert!(!agent.0.contains("--async") && !help.0.contains("--async"));
            assert_eq!(without_no_reply(&agent.0), agent.1);
            assert_eq!(without_no_reply(&help.0), help.1);
        }
    }

    #[test]
    fn with_collab_off_the_help_texts_hide_agent_collaboration() {
        for lang in [Lang::En, Lang::Zh] {
            let agent_off = agent_help_text(lang, true, false);
            let agent_on = agent_help_text(lang, true, true);
            assert!(!agent_off.contains("agents list|read|wait|send|spawn"));
            assert!(!agent_off.contains("Agent collaboration:"));
            assert!(!agent_off.contains("Agent 协作："));
            assert!(agent_on.contains(
                "agents list|read|wait|send|spawn|inbox|reply|adopt|detach|close|history|dock"
            ));

            let help_off = help_text(lang, true, false);
            let help_on = help_text(lang, true, true);
            assert!(!help_off.contains("collaboration"));
            assert!(!help_off.contains("协作"));
            assert!(!help_off.contains("todo, agents"));
            assert!(!help_off.contains("todo、agents"));
            assert!(help_on.contains("todo, agents") || help_on.contains("todo、agents"));
        }
    }

    #[test]
    fn help_documents_escalate_for_away_mode() {
        // docs/specs/special-replies.md D4: --help lists the flag, --agent-help says when to use it
        // (only when an away reply asks for it) and the scripting help documents the new action.
        for lang in [Lang::En, Lang::Zh] {
            assert!(help_text(lang, true, false).contains("--escalate"));
            let agent = agent_help_text(lang, true, false);
            assert!(agent.contains("--escalate"));
            assert!(agent.contains("escalate: \""));
            let scripting = scripting_help_text(lang);
            assert!(scripting.contains("auto_reply"));
        }
    }

    fn request(words: &[&str]) -> Option<HelpRequest> {
        let args: Vec<String> = words.iter().map(ToString::to_string).collect();
        help_request(&args, || false)
    }

    #[test]
    fn subcommand_help_keeps_literal_arguments_and_notes_intact() {
        assert!(subcommand_help_requested(&["help".into()]));
        assert!(!subcommand_help_requested(&["on".into(), "help".into()]));
        for flag in ["-h", "--help"] {
            assert!(subcommand_help_requested(&[flag.into()]));
            assert!(subcommand_help_requested(&["enable".into(), flag.into()]));
            assert!(!has_help_flag(&["--".into(), flag.into()]));
        }
    }

    #[test]
    fn the_bare_word_help_asks_for_how_to_ask() {
        assert_eq!(request(&["help"]), Some(HelpRequest::Asking));
        // Agents capitalize it as readily as they type it small.
        assert_eq!(request(&["Help"]), Some(HelpRequest::Asking));
        assert_eq!(request(&["HELP"]), Some(HelpRequest::Asking));
    }

    #[test]
    fn help_with_a_subcommand_asks_for_that_subcommands_help() {
        for (word, topic) in [
            ("agents", HelpTopic::Agents),
            ("away", HelpTopic::Away),
            ("channel", HelpTopic::Channel),
            ("config", HelpTopic::Config),
            ("cursor", HelpTopic::Cursor),
            ("daemon", HelpTopic::Daemon),
            ("dev", HelpTopic::Dev),
            ("doctor", HelpTopic::Doctor),
            ("popup", HelpTopic::Popup),
            ("setup", HelpTopic::Setup),
            ("todo", HelpTopic::Todo),
            ("todo-sync", HelpTopic::TodoSync),
            ("update", HelpTopic::Update),
        ] {
            let expected = Some(HelpRequest::Topic {
                topic,
                rest: Vec::new(),
            });
            assert_eq!(request(&["help", word]), expected, "{word}");
            assert_eq!(request(&["help", &word.to_uppercase()]), expected, "{word}");
        }
        // What follows the subcommand reaches that subcommand's own help (`todo help add`).
        assert_eq!(
            request(&["help", "todo", "add"]),
            Some(HelpRequest::Topic {
                topic: HelpTopic::Todo,
                rest: vec!["add".into()],
            })
        );
    }

    #[test]
    fn help_with_any_other_word_asks_for_how_to_ask() {
        // Subcommands that have no help of their own, and words that are no subcommand at all.
        for word in ["mcp", "nonsense", "How do I ask?", ""] {
            assert_eq!(
                request(&["help", word]),
                Some(HelpRequest::Asking),
                "{word:?}"
            );
        }
        assert_eq!(
            request(&["help", "nonsense", "todo"]),
            Some(HelpRequest::Asking)
        );
    }

    #[test]
    fn help_html_asks_for_the_html_guide() {
        for word in ["html", "HTML", "Html"] {
            assert_eq!(
                request(&["help", word]),
                Some(HelpRequest::HtmlGuide),
                "{word}"
            );
        }
        // What follows the word changes nothing; the guide is one text.
        assert_eq!(
            request(&["help", "html", "preview"]),
            Some(HelpRequest::HtmlGuide)
        );
        // Only the word right after `help` counts, and `htm` or `html5` are other words.
        assert_eq!(
            request(&["help", "nonsense", "html"]),
            Some(HelpRequest::Asking)
        );
        assert_eq!(request(&["help", "html5"]), Some(HelpRequest::Asking));
        // The MCP server's child reads the word as the model's own message, as for every other help word.
        let args = vec!["help".to_string(), "html".to_string()];
        assert_eq!(help_request(&args, || true), None);
    }

    #[test]
    fn the_message_argument_points_at_the_html_guide_in_both_languages() {
        for lang in [Lang::En, Lang::Zh] {
            let line = ask_arg_lines(lang).remove(0);
            assert!(line.starts_with("  <Message>"), "{line}");
            assert!(line.contains("```html preview"), "{line}");
            assert!(line.contains(" help html"), "{line}");
            // The detail lives in the guide, not in the line every Agent reads.
            assert!(line.len() < 260, "{} bytes: {line}", line.len());
        }
    }

    #[test]
    fn an_option_after_help_keeps_the_line_an_ask() {
        // A line with an option after `help` is left to `parse_ask`, exactly as before.
        for words in [
            &["help", "-q", "Which one?"][..],
            &["help", "--whats-next"],
            &["help", "--stdin"],
            &["help", "-o", "a"],
            &["help", "--output", "json"],
            &["help", "todo", "--ids"],
            &["help", "-h"],
        ] {
            assert_eq!(request(words), None, "{words:?}");
        }
    }

    #[test]
    fn only_the_first_word_can_be_help() {
        assert_eq!(request(&[]), None);
        assert_eq!(request(&["-q", "help"]), None);
        assert_eq!(request(&["todo", "help"]), None);
        assert_eq!(request(&["helpful"]), None);
        assert_eq!(request(&["help me"]), None);
        assert_eq!(request(&[" help"]), None);
        assert_eq!(request(&["--help"]), None);
    }

    #[test]
    fn a_message_that_reads_help_is_a_question_when_the_mcp_server_passes_it() {
        let args = vec!["help".to_string()];
        assert_eq!(help_request(&args, || false), Some(HelpRequest::Asking));
        assert_eq!(help_request(&args, || true), None);
        let args = vec!["help".to_string(), "todo".to_string()];
        assert_eq!(help_request(&args, || true), None);
    }

    #[test]
    fn only_a_line_that_may_be_a_request_for_help_asks_where_it_came_from() {
        // The check reads the environment; the command lines that cannot be help never pay for it.
        let never = || -> bool { panic!("asked about a line that is no request for help") };
        for words in [
            &[][..],
            &["-q", "help"],
            &["Deploy now?"],
            &["help", "-q", "x"],
            &["todo", "list"],
        ] {
            let args: Vec<String> = words.iter().map(ToString::to_string).collect();
            assert_eq!(help_request(&args, never), None, "{words:?}");
        }
    }

    #[test]
    fn agent_help_mentions_agent_refs_only_when_collab_is_enabled() {
        for lang in [Lang::En, Lang::Zh] {
            let with_collab = agent_help_text(lang, true, true);
            assert!(
                with_collab.contains("askhuman://agent/<kind>:<id>"),
                "{lang:?}: {with_collab}"
            );
            let without_collab = agent_help_text(lang, true, false);
            assert!(
                !without_collab.contains("askhuman://agent/<kind>:<id>"),
                "{lang:?}: {without_collab}"
            );
        }
    }
}
