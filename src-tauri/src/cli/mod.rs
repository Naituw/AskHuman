pub mod agents_cmd;
pub(crate) mod agents_collab_cmd;
mod antigravity_sidecars;
pub mod args;
pub mod away_cmd;
pub mod cfgio;
pub mod channel_cmd;
pub mod config_cmd;
mod cursor_cmd;
pub mod debug_cmd;
pub mod dev_cmd;
pub mod doctor;
pub mod file_attachment;
pub mod help;
pub mod html_guide;
pub mod image_writer;
pub mod install_check;
pub mod ios_cmd;
pub mod ios_guide;
pub mod output;
pub mod popup_cmd;
pub mod setup_cmd;
mod title_history_cmd;
pub mod todo_cmd;
pub mod todo_sync_cmd;
pub mod update_cmd;

use crate::i18n::{self, Lang};
use std::collections::HashMap;
use std::process::exit;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CallerHint {
    Antigravity,
    Unidentified,
}

static CALLER_AGENT_HINT: std::sync::OnceLock<CallerHint> = std::sync::OnceLock::new();

pub(super) fn caller_agent_hint() -> Option<crate::agents::AgentKind> {
    match CALLER_AGENT_HINT.get() {
        Some(CallerHint::Antigravity) => Some(crate::agents::AgentKind::Antigravity),
        _ => None,
    }
}

fn guard_silent(component: &'static str, tool: &str) {
    if let Some(reason) = crate::agents::silent::env_silent_reason() {
        let agent = caller_agent_hint()
            .or_else(crate::agents::detect::detect_invoking_agent)
            .map(|k| k.as_str());
        crate::agents::silent::log_suppressed(component, agent, None, Some(tool), reason);
        eprintln!("{}", crate::agents::silent::SILENT_MESSAGE);
        exit(2);
    }
}

pub(super) fn is_caller_unidentified() -> bool {
    CALLER_AGENT_HINT.get() == Some(&CallerHint::Unidentified)
}

pub(crate) const FROM_MCP_ENV: &str = "ASKHUMAN_FROM_MCP";
pub(crate) const MCP_INSTANCE_ID_ENV: &str = "ASKHUMAN_MCP_INSTANCE_ID";
pub(crate) const MCP_AGENT_KIND_ENV: &str = "ASKHUMAN_MCP_AGENT_KIND";
pub(crate) const MCP_AGENT_SESSION_ID_ENV: &str = "ASKHUMAN_MCP_AGENT_SESSION_ID";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CallerContext {
    pub agent_kind: Option<String>,
    pub agent_session_id: Option<String>,
    /// Antigravity only: the conversation the process environment names. Unlike
    /// `agent_session_id` it is not authority; the daemon checks it against its registry.
    pub agent_session_candidate: Option<String>,
    pub mcp_instance_id: Option<String>,
    pub from_mcp: bool,
}

/// 向 stdout 输出一行文本，并把 BrokenPipe（读端提前关闭，如 `AskHuman --agent-help | head`）
/// 视为正常结束：写失败一律静默忽略，退出码由调用方决定（纯输出命令随后 exit(0)，错误分支 exit(1)）。
///
/// 背景：Rust 运行时默认把 SIGPIPE 设为忽略，写已关闭管道返回 EPIPE 而非被信号终止；若用
/// `println!`，写失败会 panic，而 release 为 `panic = "abort"`，最终以退出码 134 退出。改用本函数规避。
pub(crate) fn print_line(text: &str) {
    use std::io::Write;
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{text}").and_then(|_| out.flush());
}

/// The options that start an ask when they come first. Anything else starting with `-` is an
/// unknown option. Keep this list in sync with the ask parser.
const ASK_LEADING_FLAGS: &[&str] = &[
    "-m",
    "--message",
    "-q",
    "--question",
    "-o",
    "--option",
    "-o!",
    "--option!",
    "-f",
    "--file",
    "--stdin",
    "--select-only",
    "--single",
    "--output",
    "--whats-next",
    "--no-reply",
    // The old name of `--no-reply`; still understood, no longer shown anywhere.
    "--async",
    "--escalate",
];

/// Whether the Agent-notes switch is on (`experimental.agentNotes`, docs/specs/agent-notes.md D24).
/// Read when asked, so a help text or an error always reflects the switch as it is now.
fn notes_on() -> bool {
    crate::config::AppConfig::agent_notes_enabled()
}

/// Whether Agent collaboration is enabled (`agentCollaboration.enabled`).
fn collab_on() -> bool {
    crate::config::AppConfig::agent_collaboration_enabled()
}

/// The flags that send a note (`--async` is the old name of `--no-reply`).
const NOTE_FLAGS: &[&str] = &["--no-reply", "--async"];

fn is_ask_leading_flag(flag: &str) -> bool {
    ASK_LEADING_FLAGS.contains(&flag) || flag.starts_with("--escalate=")
}

fn is_bare_status(args: &[String], from_mcp: impl FnOnce() -> bool) -> bool {
    matches!(args, [word] if word.eq_ignore_ascii_case("status")) && !from_mcp()
}

#[derive(Debug, PartialEq, Eq)]
enum ShowLastArgs {
    Help,
    Recover { count: usize, full: bool },
    RecoverNote { note_id: String, full: bool },
}

pub(crate) fn is_show_last_recovery(args: &[String]) -> bool {
    let notes = cfg!(test) || notes_on();
    matches!(
        parse_show_last(args, notes),
        Ok(ShowLastArgs::Recover { .. } | ShowLastArgs::RecoverNote { .. })
    )
}

fn parse_show_last(args: &[String], notes: bool) -> Result<ShowLastArgs, String> {
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        return Ok(ShowLastArgs::Help);
    }
    let mut count = None;
    let mut note_id = None;
    let mut full = false;
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match arg {
            "--full" if !full => full = true,
            raw if notes && (raw == "--note" || raw.starts_with("--note=")) => {
                if note_id.is_some() {
                    return Err("duplicate --note".into());
                }
                let id = raw
                    .strip_prefix("--note=")
                    .or_else(|| args.next().filter(|id| !id.starts_with('-')))
                    .filter(|id| !id.is_empty())
                    .ok_or("--note requires a note ID")?;
                note_id = Some(id);
            }
            raw if !raw.starts_with('-') && count.is_none() => count = Some(raw),
            _ => return Err(format!("unexpected argument: {arg}")),
        }
    }
    if let Some(raw) = note_id {
        if count.is_some() {
            return Err("--note cannot be combined with a count".into());
        }
        let note_id = crate::show_last::validate_note_id(raw).map_err(|err| err.to_string())?;
        return Ok(ShowLastArgs::RecoverNote { note_id, full });
    }
    Ok(ShowLastArgs::Recover {
        count: crate::show_last::parse_count(count).map_err(|err| err.to_string())?,
        full,
    })
}

/// The pages of the settings window and the sub-pages that some of them have: `place` or
/// `place/child` is where `AskHuman --settings <place>` opens it. Keep in step with
/// `src/views/settings/nav.ts` (a test there reads this file to check it).
const SETTINGS_PAGES: &[&str] = &[
    "overview", "general", "popup", "away", "agents", "remote", "about",
];
const SETTINGS_AGENT_PAGES: &[&str] = &[
    "behavior",
    "cursor",
    "claude",
    "codex",
    "grok",
    "antigravity",
    "pi",
    "dsh",
];
const SETTINGS_REMOTE_PAGES: &[&str] = &["ios", "feishu", "telegram", "dingding", "slack", "tasks"];
/// What the window used to be divided into; it still takes these names (and finds them a new place).
const SETTINGS_OLD_TABS: &[&str] = &[
    "integration",
    "channel",
    "advanced",
    "experimental",
    "labs",
    "development",
];

/// Whether `arg` names somewhere in the settings window: a page (`remote`), a sub-page
/// (`agents/claude`), either with the element to show after a `#` (`remote/ios#channel-ios`, and
/// after another `#` what to do there), or one of the old tab names.
fn is_settings_place(arg: &str) -> bool {
    let mut parts = arg.split('#');
    let place = parts.next().unwrap_or_default();
    let is_name = |text: &str| {
        !text.is_empty()
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    if !parts.all(is_name) {
        return false;
    }
    match place.split_once('/') {
        None => SETTINGS_PAGES.contains(&place) || SETTINGS_OLD_TABS.contains(&place),
        Some(("agents", child)) => SETTINGS_AGENT_PAGES.contains(&child),
        Some(("remote", child)) => SETTINGS_REMOTE_PAGES.contains(&child),
        Some(("general", "preference-sync" | "todo-sync")) => true,
        Some(_) => false,
    }
}

/// Prints what `AskHuman help …` asks for and exits with success. Nothing here reaches the daemon or
/// opens a window.
fn run_help_request(request: help::HelpRequest, lang: Lang) -> ! {
    use help::{HelpRequest, HelpTopic};
    match request {
        HelpRequest::Asking => print_line(&help::agent_help_text(lang, notes_on(), collab_on())),
        HelpRequest::HtmlGuide => print_line(html_guide::text(lang)),
        HelpRequest::Topic { topic, rest } => {
            // Run the subcommand as if `<subcommand> help [more…]` had been typed, so what it
            // prints is exactly what it prints for that.
            let args: Vec<String> = std::iter::once("help".to_string()).chain(rest).collect();
            match topic {
                HelpTopic::Agents => agents_cmd::dispatch(&args, lang),
                HelpTopic::Away => away_cmd::dispatch(&args, lang),
                HelpTopic::Channel => channel_cmd::dispatch(&args, lang),
                HelpTopic::Config => config_cmd::dispatch(&args, lang),
                HelpTopic::Cursor => print_line(cursor_cmd::usage()),
                HelpTopic::Daemon => crate::daemon::dispatch(&args),
                HelpTopic::Dev => dev_cmd::dispatch(&args, lang),
                HelpTopic::Doctor => doctor::dispatch(&args, lang),
                HelpTopic::Popup => popup_cmd::dispatch(&args, lang),
                HelpTopic::Setup => setup_cmd::dispatch(&args, lang),
                HelpTopic::Todo => todo_cmd::dispatch(&args, lang),
                HelpTopic::TodoSync => todo_sync_cmd::dispatch(&args, lang),
                HelpTopic::Update => exit(update_cmd::dispatch(&args)),
            }
        }
    }
    exit(0);
}

/// 入口分发：在创建任何窗口前按 argv 分流。
pub fn dispatch() {
    // First of all, before any early branch below: a retired instance variable in the environment
    // must stop the command before anything resolves a data directory.
    crate::development::retired_env::refuse_or_continue();
    let mut early_args = std::env::args_os().skip(1);
    if let Some(first) = early_args.next() {
        if first == std::ffi::OsStr::new("cursor") {
            match cursor_cmd::run(early_args.collect()) {
                Ok(code) => exit(code),
                Err(error) => {
                    eprintln!("AskHuman: {error:#}");
                    exit(1);
                }
            }
        }
        if first == std::ffi::OsStr::new("__bg") {
            let second = early_args.next();
            match second.as_deref().and_then(std::ffi::OsStr::to_str) {
                Some("__shim") => {
                    // `__shim` receives all pre-resolved paths on argv and immediately spawns the
                    // user's command; skip `routing::prepare` so AskHuman never injects
                    // `TARGET_ENV` into `std::env`.
                    let shim_args: Vec<String> = std::env::args().skip(3).collect();
                    exit(crate::cursor_bg::run_shim(&shim_args));
                }
                Some("handback")
                    if early_args.next().as_deref() == Some(std::ffi::OsStr::new("await")) =>
                {
                    // The waiter of a rewritten foreground command starts on every such call and
                    // needs nothing but what its argv names, so it skips target resolution too.
                    let await_args: Vec<String> = std::env::args().skip(4).collect();
                    exit(crate::cursor_bg::run_handback_await(&await_args));
                }
                _ => {}
            }
        }
    }
    let raw_argv = match crate::development::routing::prepare(std::env::args().collect()) {
        Ok(argv) => argv,
        Err(error) => {
            eprintln!("AskHuman: {error}");
            exit(1);
        }
    };
    if raw_argv.get(1).is_some_and(|arg| arg == "--capabilities") {
        print_line(&capabilities().to_string());
        exit(0);
    }
    if raw_argv
        .get(1)
        .is_some_and(|arg| arg == "--recovery-capabilities")
    {
        print_line(&crate::daemon::recovery::capabilities().to_string());
        exit(0);
    }
    if raw_argv.get(1).is_some_and(|s| {
        matches!(
            s.as_str(),
            "__dev-capabilities" | "--development-capabilities"
        )
    }) {
        print_line(&crate::development::capabilities().to_string());
        exit(0);
    }
    if let Err(error) = crate::development::session::active() {
        eprintln!("AskHuman: {error}");
        exit(1);
    }
    // The hint is a prefix flag and its conflict check is the only reader of the environment here,
    // so every other invocation (hooks, daemon, GUI) skips the snapshot entirely.
    let hint_env = if raw_argv.get(1).map(String::as_str) == Some("--caller-agent") {
        crate::agents::detect::env_snapshot()
    } else {
        HashMap::new()
    };
    let (argv, hint) = match parse_caller_hint(&raw_argv, &hint_env) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("AskHuman: {error}");
            exit(1);
        }
    };
    if let Some(hint) = hint {
        if hint == CallerHint::Unidentified {
            eprintln!(
                "AskHuman: conflicting caller markers; continuing without caller session binding"
            );
        }
        let _ = CALLER_AGENT_HINT.set(hint);
    }
    let lang = Lang::current();

    // 完全无参数：报错 + 通用 Help（让用户直接 `AskHuman` 即可看到全部用法，而非仅提问说明）。
    // 注意：有参数但解析失败 / 未知选项的情况，仍展示提问导向的 agent-help（见下方分支）。
    if argv.len() < 2 {
        eprintln!(
            "{}{}",
            i18n::err_prefix(lang),
            i18n::tr(lang, "cli.missingContent")
        );
        eprintln!(
            "{}\n",
            i18n::tr(lang, "cli.seeAgentHelp").replace("{prog}", &help::program_name())
        );
        print_line(&help::help_text(lang, notes_on(), collab_on()));
        // A person at a terminal who has not connected any Agent yet gets one line pointing to
        // `setup`; an Agent's call (no terminal) never sees it. The exit code stays 1.
        setup_cmd::print_welcome_if_due(lang);
        exit(1);
    }

    // `AskHuman help [subcommand]` is what an Agent types when it does not know the options. It is
    // no question for the human, so it is answered here, before anything below can put the word
    // "help" to them (docs/specs/ask-call-shapes.md D19). Like `AskHuman -q todo`, `AskHuman -q help`
    // asks a question that really is that word.
    if let Some(request) = help::help_request(&argv[1..], || caller_context().from_mcp) {
        run_help_request(request, lang);
    }
    if is_bare_status(&argv[1..], || caller_context().from_mcp) {
        eprintln!("{}", i18n::tr(lang, "cli.bareStatus"));
        exit(1);
    }

    match argv[1].as_str() {
        "--inbox" => {
            if !crate::config::AppConfig::load_without_secrets()
                .general
                .new_window_design
            {
                crate::app::run_settings(crate::config::AppConfig::load_without_secrets());
            }
            let focus_id = argv.get(2).map(String::as_str).unwrap_or("");
            if let Err(err) =
                tauri::async_runtime::block_on(crate::client::open_inbox_target(focus_id))
            {
                eprintln!("AskHuman: {err}");
                exit(1);
            }
            exit(0);
        }
        "__dev-window" => {
            if let Err(error) = crate::development::workbench::run_window(
                argv.get(2).map(String::as_str).unwrap_or("settings"),
            ) {
                eprintln!("AskHuman: {error}");
                exit(1);
            }
            exit(0);
        }
        "__dev-channel-identities" => {
            if !crate::development::routing::inherited()
                .ok()
                .flatten()
                .is_some_and(|target| {
                    target.kind == crate::development::routing::TargetKind::System
                })
            {
                exit(1);
            }
            println!(
                "{}",
                serde_json::to_string(&crate::development::channel_safety::identities(
                    &crate::config::AppConfig::load_readonly()
                ))
                .unwrap()
            );
            exit(0);
        }
        "__dev-interrupt" => {
            let result = match (argv.get(2), argv.get(3)) {
                (Some(root), Some(id)) => {
                    crate::development::verification::interrupted(std::path::Path::new(root), id)
                }
                _ => Err("interrupt requires worktree and verification ID".into()),
            };
            if let Err(error) = result {
                eprintln!("{error}");
                exit(1);
            }
            exit(0);
        }
        "__dev-relay-preflight" => {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            if let Err(error) = runtime.block_on(crate::development::relay::check_peer()) {
                eprintln!("{error}");
                exit(1);
            }
            exit(0);
        }
        "__dev-relay" => {
            let result = match (argv.get(2), argv.get(3)) {
                (Some(root), Some(id)) => {
                    crate::development::relay::run_cli(std::path::Path::new(root), id)
                }
                _ => Err("development relay requires a worktree and verification ID".into()),
            };
            if let Err(error) = result {
                eprintln!("AskHuman: {error}");
                exit(1);
            }
            exit(0);
        }
        "__session-info" => {
            if let Some(kind) = argv.get(2).and_then(|s| crate::agents::AgentKind::parse(s)) {
                crate::agents::session_info::report_cli(kind);
            }
        }
        "--help" | "-h" => {
            print_line(&help::help_text(lang, notes_on(), collab_on()));
            exit(0);
        }
        "--version" | "-v" => {
            print_line(&help::version_text());
            exit(0);
        }
        "--agent-help" => {
            print_line(&help::agent_help_text(lang, notes_on(), collab_on()));
            exit(0);
        }
        "--show-last" => {
            let notes = notes_on();
            let request = match parse_show_last(&argv[2..], notes) {
                Ok(ShowLastArgs::Help) => {
                    print_line(&help::show_last_usage(lang, notes));
                    exit(0);
                }
                Ok(request) => request,
                Err(error) => {
                    eprintln!(
                        "{}{error}\n{}",
                        i18n::err_prefix(lang),
                        help::show_last_usage(lang, notes)
                    );
                    exit(1);
                }
            };
            guard_silent("cli_show_last", "show_last");
            if let Some(reason) = crate::agents::external_host::env_delegated_reason() {
                let agent = caller_agent_hint()
                    .or_else(crate::agents::detect::detect_invoking_agent)
                    .map(|k| k.as_str());
                crate::agents::external_host::log_suppressed(
                    "cli_show_last",
                    agent,
                    None,
                    Some("show_last"),
                    reason,
                );
                eprintln!("{}", crate::agents::external_host::DELEGATED_MESSAGE);
                exit(2);
            }
            if CALLER_AGENT_HINT.get() == Some(&CallerHint::Unidentified) {
                eprintln!("AskHuman: conflicting caller markers; refusing history recovery without a trustworthy caller");
                exit(1);
            }
            let mut context = caller_context();
            if context.agent_kind.is_none()
                && !context.from_mcp
                && crate::agents::detect::detect_invoking_agent()
                    == Some(crate::agents::AgentKind::Antigravity)
            {
                context.agent_kind = Some("antigravity".into());
            }
            let (scope, transcript) =
                match show_last_target(context, crate::project::detect(), || {
                    cfgio::block_on(crate::client::agents_snapshot_if_running())
                }) {
                    Ok(target) => target,
                    Err(error) => {
                        eprintln!("{}{error}", i18n::err_prefix(lang));
                        exit(1);
                    }
                };
            let result = match request {
                ShowLastArgs::Help => unreachable!(),
                ShowLastArgs::Recover { count, full } => crate::show_last::recover(
                    &scope,
                    count,
                    crate::show_last::Surface::Cli,
                    transcript.as_ref(),
                    full,
                ),
                ShowLastArgs::RecoverNote { note_id, full } => {
                    crate::show_last::recover_note(&scope, &note_id, full)
                }
            };
            match result {
                Ok(output) => {
                    print_line(&output);
                    exit(0);
                }
                Err(error) => {
                    eprintln!("{}{error}", i18n::err_prefix(lang));
                    exit(1);
                }
            }
        }
        "--scripting-help" => {
            print_line(&help::scripting_help_text(lang));
            exit(0);
        }
        // 设置/历史窗口只需 general(主题)；密钥的「已保存」判定由前端 `get_settings` 单独读取。
        // 故用 load_without_secrets()，避免打开这两个窗口时无谓读钥匙串。
        // Route every desktop platform through the unified GUI Host (global single windows).
        // 失败（极端：宿主起不来）兜底本进程直接建窗，保证窗口至少能打开。
        "--settings" => {
            let tab = argv.get(2).filter(|tab| is_settings_place(tab)).cloned();
            if crate::gui_host::host_open(
                crate::gui_host::WindowKind::Settings,
                false,
                tab,
                None,
                None,
            )
            .is_ok()
            {
                exit(0);
            }
            crate::app::run_settings(crate::config::AppConfig::load_without_secrets());
        }
        // 独立历史窗口：默认当前项目（向上找 .git 根、回退 cwd）；`--all` 默认展示全部项目。
        "--history" => {
            let all = argv[2..].iter().any(|a| a == "--all");
            // 项目过滤随请求经宿主 IPC 传递（宿主自身 cwd 无意义）。
            let project = crate::project::detect();
            if crate::gui_host::host_open(
                crate::gui_host::WindowKind::History,
                all,
                Some(project),
                None,
                None,
            )
            .is_ok()
            {
                exit(0);
            }
            crate::app::run_history(
                crate::project::detect(),
                all,
                crate::config::AppConfig::load_without_secrets(),
            );
        }
        // 独立待办窗口：预选当前项目（与 `--history` 同探测规则）；窗内仍可切换项目。
        "--todos" => {
            let project = crate::project::detect();
            if crate::gui_host::host_open(
                crate::gui_host::WindowKind::Todos,
                false,
                Some(project.clone()),
                None,
                None,
            )
            .is_ok()
            {
                exit(0);
            }
            crate::app::run_todos(project, crate::config::AppConfig::load_without_secrets());
        }
        // 隐藏的统一 GUI 宿主角色（spec D2）：单实例托盘 + 设置/历史/Agent 窗口宿主。
        // 由 CLI 路由 / daemon 按需 spawn；抢宿主单实例锁失败即直接退出（已有宿主在跑）。
        "--gui-host" => {
            crate::app::run_gui_host(crate::config::AppConfig::load_without_secrets());
        }
        "--popup-host" => {
            let token = argv
                .windows(2)
                .find(|args| args[0] == "--token")
                .map(|args| args[1].clone())
                .unwrap_or_default();
            let handoff_id = argv
                .windows(2)
                .find(|args| args[0] == "--reload-handoff")
                .map(|args| args[1].clone());
            crate::app::run_popup_host(token, handoff_id);
        }
        // 隐藏的 GUI Helper 角色：由 Daemon spawn（`--popup --endpoint <sock> --token <tok>`）。
        "--popup" => {
            let mut endpoint = String::new();
            let mut token = String::new();
            // 方案6：预热模式由 daemon 以 `--popup --warm` 拉起（无 token），先建窗挂载、隐藏待命，
            // 入 daemon「热池」，来请求时由 daemon 喂 Show 领用上屏。
            let mut warm = false;
            let mut i = 2;
            while i < argv.len() {
                match argv[i].as_str() {
                    "--endpoint" if i + 1 < argv.len() => {
                        endpoint = argv[i + 1].clone();
                        i += 2;
                    }
                    "--token" if i + 1 < argv.len() => {
                        token = argv[i + 1].clone();
                        i += 2;
                    }
                    "--warm" => {
                        warm = true;
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
            crate::app::run_gui_helper(endpoint, token, warm);
        }
        // Dev Instance：enable/disable/status/preset（多 WorkTree 并行开发隔离）。
        "dev" => {
            dev_cmd::dispatch(&argv[2..], lang);
        }
        // 常驻 Daemon 管理子命令：AskHuman daemon <run|start|stop|restart|status|logs>。
        // 极端歧义（问题正好是 "daemon"）可用 `AskHuman -q daemon` 规避。
        "daemon" => {
            crate::daemon::dispatch(&argv[2..]);
        }
        "popup" => {
            popup_cmd::dispatch(&argv[2..], lang);
        }
        // Manual Windows update preparation: gracefully drain the daemon and close the GUI Host
        // so the user can replace the running executable from their terminal.
        "update" => {
            exit(update_cmd::dispatch(&argv[2..]));
        }
        // MCP server role: exposes ask (with its whats_next handoff parameter) / show_last / todo over STDIO for MCP clients such as Codex / Claude Code / Cursor.
        // 每次工具调用都 spawn 一个 `AskHuman --output json …` 子进程复用既有 ask 流程（见 mcp 模块）。
        // 极端歧义（问题正好是 "mcp"）可用 `AskHuman -q mcp` 规避。
        "mcp" => {
            crate::mcp::run();
        }
        // 隐藏的生命周期上报器：由三家 Agent 的用户级 hook 调用
        // （`AskHuman __agent-hook <agent> <event>`，spec D20）。即发即走、静默退出。
        "__agent-hook" => {
            crate::agents::report::run(&argv[2..]);
            exit(0);
        }
        "__agent-control" => {
            crate::agents::control::run();
            exit(0);
        }
        // Hidden context-compaction/session-binding hook. It is mode-owned and separate from the
        // optional lifecycle capability inside the same automatic integration.
        "__context-recovery-hook" => {
            crate::agents::context_recovery::run(&argv[2..]);
            exit(0);
        }
        // Hidden SubagentStart context hook for Claude Code and Codex.
        "__subagent-hook" => {
            if let Some(output) = crate::integrations::agent_subagent_guard::hook_output(
                argv.get(2).map(String::as_str),
            ) {
                print_line(&output);
            }
            exit(0);
        }
        // Hidden one-time bridge used only by a newly opened platform terminal.
        "__agent-launch" => {
            if let Err(error) = crate::integrations::agent_launch::run_helper(&argv[2..]) {
                eprintln!("AskHuman: {error:#}");
                exit(1);
            }
            exit(0);
        }
        // Hidden transactional Windows self-update worker.
        "__update-worker" => {
            if let Err(error) = crate::update::direct::run_windows_worker(&argv[2..]) {
                eprintln!("AskHuman update worker: {error:#}");
                exit(1);
            }
            exit(0);
        }
        // Hidden Windows npm updater copied outside the package being replaced.
        "__npm-update-worker" => {
            if let Err(error) = crate::update::npm::run_windows_worker(&argv[2..]) {
                eprintln!("AskHuman npm update worker: {error:#}");
                exit(1);
            }
            exit(0);
        }
        // Hidden Stop confirmation hook. Failures emit `{}` so the agent can stop normally.
        "__failure-hook" => {
            crate::agents::report::run(&argv[2..]);
            exit(0);
        }
        "__stop-hook" => {
            crate::agents::stop::run(&argv[2..]);
            exit(0);
        }
        "__bg" => {
            exit(crate::cursor_bg::run(&argv[2..]));
        }
        // Hidden PermissionRequest adapter. All infrastructure and validation failures produce no
        // stdout so the agent falls back to its native approval prompt.
        "__permission-hook" => {
            if let Some(output) = crate::permissions::run(argv.get(2).map(String::as_str)) {
                print_line(&output);
            }
            exit(0);
        }
        // Hidden PreToolUse adapter for Claude's built-in AskUserQuestion: the questions are
        // answered through AskHuman instead of Claude's own picker.
        "__codex-desktop" => {
            use std::io::Read;
            let mut input = String::new();
            if std::io::stdin()
                .take(1024 * 1024)
                .read_to_string(&mut input)
                .is_err()
            {
                exit(1);
            }
            let result = serde_json::from_str::<crate::codex_desktop::Operation>(&input)
                .map_err(|e| e.to_string())
                .and_then(|op| {
                    tokio::runtime::Runtime::new()
                        .map_err(|e| e.to_string())?
                        .block_on(crate::client::codex_desktop(op))
                });
            print_line(&serde_json::to_string(&result).unwrap_or_default());
            exit(if result.is_ok() { 0 } else { 1 });
        }
        // Hidden: one Cursor Desktop operation as JSON on stdin; the daemon's answer on stdout.
        // It is how a creation is tried without the GUI (`dryRun` checks the whole path and
        // sends nothing).
        "__cursor-desktop" => {
            use std::io::Read;
            let mut input = String::new();
            if std::io::stdin()
                .take(1024 * 1024)
                .read_to_string(&mut input)
                .is_err()
            {
                exit(1);
            }
            let result = serde_json::from_str::<crate::cursor_desktop::Operation>(&input)
                .map_err(|e| e.to_string())
                .and_then(|op| {
                    tokio::runtime::Runtime::new()
                        .map_err(|e| e.to_string())?
                        .block_on(crate::client::cursor_desktop(op))
                });
            print_line(&serde_json::to_string(&result).unwrap_or_default());
            exit(if result.is_ok() { 0 } else { 1 });
        }
        // Hidden: one Antigravity sidecar operation as JSON on stdin; the daemon's answer on stdout.
        "__antigravity-desktop" => {
            use std::io::Read;
            let mut input = String::new();
            if std::io::stdin()
                .take(1024 * 1024)
                .read_to_string(&mut input)
                .is_err()
            {
                exit(1);
            }
            let result = serde_json::from_str::<crate::antigravity_desktop::Operation>(&input)
                .map_err(|e| e.to_string())
                .and_then(|op| {
                    tokio::runtime::Runtime::new()
                        .map_err(|e| e.to_string())?
                        .block_on(crate::client::antigravity_desktop(op))
                });
            print_line(&serde_json::to_string(&result).unwrap_or_default());
            exit(if result.is_ok() { 0 } else { 1 });
        }
        // Hidden: the process the Antigravity App starts for each sidecar AskHuman made. It never
        // starts the daemon.
        "__antigravity-sidecar" => {
            exit(crate::antigravity_desktop::sidecar_main(&argv[2..]));
        }
        // Hidden: the resident child of a DeepSeek Harness host, started by AskHuman's plugin
        // inside it. It never starts the daemon either.
        "__dsh-host" => {
            exit(crate::dsh_host::bridge_main(&argv[2..]));
        }
        "__pi-host" => exit(crate::pi_host::bridge_main(&argv[2..])),
        "__rex-child-dock" => exit(crate::integrations::rex_dock::tui::run(&argv[2..])),
        "__ask-question-hook" => {
            crate::ask_question::run(argv.get(2).map(String::as_str));
            exit(0);
        }
        // Hidden short-lived file snapshot worker used only by the local permission popup.
        "__permission-diff-worker" => {
            if let Some(output) = crate::permission_diff::worker::run_stdio() {
                print_line(&output);
            }
            exit(0);
        }
        // Hidden short-lived shell policy analysis worker (codex-permission-remember D27).
        "__permission-shell-worker" => {
            if let Some(output) = crate::permission_shell::run_stdio() {
                print_line(&output);
            }
            exit(0);
        }
        // Agent 状态 + 集成子命令组（spec：cli-config）：monitor / show / install / uninstall / update。
        "agents" => {
            agents_cmd::dispatch(&argv[2..], lang);
        }
        // Away mode (spec special-replies D40): on / off / status.
        "away" => {
            away_cmd::dispatch(&argv[2..], lang);
        }
        // IM 渠道配置（headless / 无 GUI）：list / set / enable / disable / test / detect。
        "channel" => {
            channel_cmd::dispatch(&argv[2..], lang);
        }
        // 通用键值兜底：show / get / set / unset / path。
        "config" => {
            config_cmd::dispatch(&argv[2..], lang);
        }
        // 安装后的引导设置（spec onboarding）：接入 Agent、可选远程回答；自己 exit。
        "setup" => {
            setup_cmd::dispatch(&argv[2..], lang);
        }
        // 一屏体检：daemon / 渠道 / 集成。
        "doctor" => {
            doctor::dispatch(&argv[2..], lang);
            exit(0);
        }
        // Project todo queue (spec todo-whats-next D6): add / list / show / done / attach / detach / rm / clear / help.
        // 极端歧义（问题正好是 "todo"）可用 `AskHuman -q todo` 规避。
        "todo" => {
            todo_cmd::dispatch(&argv[2..], lang);
        }
        // 隐藏：跨 Mac 待办同步的排障与 helper 触发入口（spec todo-sync §8）；不进 help。
        "todo-sync" => {
            todo_sync_cmd::dispatch(&argv[2..], lang);
        }
        // 隐藏调试子命令组（不进 help）：如钉钉 watch PoC 探针 `debug dd-watch-poc`。
        "debug" => {
            debug_cmd::dispatch(&argv[2..], lang);
            exit(0);
        }
        // 第一题既可用位置参数，也可用 `-q`/`--question`；提问相关 flag 一律进入提问分支，
        // 由 `parse_ask` 给出精确错误（如缺少问题内容、选项需在问题之后）。
        first if first.starts_with('-') && !is_ask_leading_flag(first) => {
            eprintln!(
                "{}{}\n",
                i18n::err_prefix(lang),
                i18n::tr(lang, "cli.unknownOption").replace("{opt}", first)
            );
            print_line(&help::agent_help_text(lang, notes_on(), collab_on()));
            exit(1);
        }
        _ => match parse_ask_with_stdin(&argv[1..], lang) {
            Ok(parsed) => {
                guard_silent(
                    "cli_ask",
                    if parsed.whats_next {
                        "whats_next"
                    } else {
                        "ask"
                    },
                );
                if let Some(reason) = crate::agents::external_host::env_delegated_reason() {
                    let agent = caller_agent_hint()
                        .or_else(crate::agents::detect::detect_invoking_agent)
                        .map(|k| k.as_str());
                    let tool = if parsed.whats_next {
                        "whats_next"
                    } else {
                        "ask"
                    };
                    crate::agents::external_host::log_suppressed(
                        "cli_ask",
                        agent,
                        None,
                        Some(tool),
                        reason,
                    );
                    eprintln!("{}", crate::agents::external_host::DELEGATED_MESSAGE);
                    exit(2);
                }
                // Post-end wakeup guard for Cursor must run before file resolution so a
                // background-completion wakeup never consumes a whats-next card.
                let context = caller_context();
                if context.agent_kind.as_deref() == Some("cursor") {
                    if let Some(sid) = context
                        .agent_session_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        if crate::config::AppConfig::load_without_secrets()
                            .cursor_desktop
                            .suppress_background_completion_follow_up
                        {
                            let tp = crate::agents::title::transcript_path(
                                crate::agents::AgentKind::Cursor,
                                sid,
                            );
                            let decision =
                                crate::cursor_bg::post_end_wakeup_decision(sid, tp.as_deref());
                            crate::cursor_bg::PostEndAudit {
                                component: "cli_ask",
                                block_action: "suppressed",
                                tool: Some(if parsed.whats_next {
                                    "whats_next"
                                } else {
                                    "ask"
                                }),
                                session_id: sid,
                                thread_id: None,
                                turn_id: None,
                            }
                            .log(&decision);
                            if decision.block {
                                let receipt = crate::cursor_bg::post_end_askhuman_silent_receipt();
                                if parsed.output_format == crate::models::OutputFormat::Json {
                                    print_line(&output::auto_reply_json(
                                        "cursor_post_end",
                                        &receipt,
                                    ));
                                } else {
                                    print_line(&receipt);
                                }
                                exit(0);
                            }
                        }
                    }
                }
                // 解析 Message 的展示附件（-f 始终归 Message）。
                let files = match file_attachment::resolve(&parsed.message_files, lang) {
                    Ok(files) => files,
                    Err(e) => {
                        eprintln!("{}{}", i18n::err_prefix(lang), e);
                        exit(1);
                    }
                };
                for warning in file_attachment::oversized_ios_warnings(&files, lang) {
                    eprintln!("{warning}");
                }
                let message = crate::models::MessagePrompt::new(parsed.message_text, files);
                // 项目 key（git 根，回退 cwd）：whats-next 取待办 + TaskRequest 归属共用。
                let project = crate::project::detect();
                // Cross-Mac todo sync (spec todo-sync §6.3): before the todo options are built, run the
                // local phase plus a pull-if-stale (at most 1.5 s, never blocks or fails). One stat when off.
                if parsed.whats_next {
                    crate::todo_sync::service::before_whats_next(&project);
                }
                // whats-next (spec D2): fixed question + suggestions + todo chips + optional
                // "Approve & Hand Off" + final end option. The human always decides what runs next.
                let questions: Vec<crate::models::Question> = if parsed.whats_next {
                    vec![whats_next_question_with_handoff(
                        &project,
                        &parsed.whats_next_options,
                        parsed.whats_next_handoff.is_some(),
                        lang,
                    )]
                } else if parsed.is_async {
                    vec![crate::models::Question::note_acknowledgement(lang)]
                } else {
                    parsed
                        .questions
                        .into_iter()
                        .map(|q| {
                            let options = q
                                .options
                                .into_iter()
                                .map(|o| crate::models::OptionItem::new(o.text, o.recommended))
                                .collect();
                            crate::models::Question::new(q.message, options)
                        })
                        .collect()
                };
                // Thin client through the shared daemon + GUI Helper on every desktop platform.
                // 性能埋点（spec popup-launch-performance §7）：仅 `ASKHUMAN_PERF` 开启时铸 id，
                // 经 TaskRequest 透传到 daemon/helper/前端串联整条时间线；关闭则恒空、零开销。
                let perf_id = if crate::perf::enabled() {
                    format!("{}-{}", std::process::id(), crate::perf::now_ms())
                } else {
                    String::new()
                };
                crate::perf::mark_at(&perf_id, "cli.start", crate::perf::start_ms());
                // harness 注入的 spawn 时刻（含进程创建 / 加载，main 之前不可见的开销）。
                crate::perf::mark_spawn(&perf_id);
                // Caller agent identity was already resolved above from env only (zero ps).
                crate::perf::mark(&perf_id, "cli.detect_done");
                // 来源名解析：未定制 `ASKHUMAN_ENV_SOURCE_NAME` 时，用探测到的 Agent 名
                // （Claude Code / Codex / Cursor）替代默认 "the Loop"；供渠道消息头 + 历史共用
                // （弹窗标题另由前端按胶囊内联渲染）。MCP 模式 env 判不出家族 → 回退 "the Loop"。
                let resolved_agent_kind = context
                    .agent_kind
                    .as_deref()
                    .and_then(crate::agents::AgentKind::parse);
                let mut task = crate::ipc::TaskRequest {
                    caller_cwd: std::env::current_dir()
                        .ok()
                        .map(|p| p.to_string_lossy().into_owned()),
                    native_request_id: None,
                    message,
                    questions,
                    // Markdown 渲染恒开（`--no-markdown` 已移除）；弹窗内可临时切换为源码视图。
                    is_markdown: true,
                    source: crate::models::source_name_for_agent(resolved_agent_kind),
                    lang: lang.code().to_string(),
                    project,
                    select_only: parsed.select_only || parsed.is_async,
                    single: parsed.single || parsed.is_async,
                    output_format: parsed.output_format,
                    record_history: true,
                    stop_confirmation: false,
                    stop_interject: false,
                    agent_kind: context.agent_kind,
                    agent_session_id: context.agent_session_id,
                    agent_session_candidate: context.agent_session_candidate,
                    mcp_instance_id: context.mcp_instance_id,
                    agent_pid: None,
                    // A rejected hint must not be reconstructed by daemon process-tree fallback.
                    caller_pid: if CALLER_AGENT_HINT.get() == Some(&CallerHint::Unidentified) {
                        0
                    } else {
                        std::process::id()
                    },
                    from_mcp: context.from_mcp,
                    perf_id,
                    perf_autodismiss: crate::perf::autodismiss(),
                    whats_next: parsed.whats_next,
                    whats_next_handoff: parsed.whats_next_handoff,
                    rex_block: std::env::var("REX_BLOCK")
                        .ok()
                        .and_then(|raw| {
                            crate::integrations::terminal_focus::validate_rex_arg(
                                &raw,
                                "REX_BLOCK",
                            )
                            .ok()
                            .map(str::to_owned)
                        }),
                    rex_server: std::env::var("REX_SERVER")
                        .ok()
                        .and_then(|raw| {
                            crate::integrations::terminal_focus::validate_rex_arg(
                                &raw,
                                "REX_SERVER",
                            )
                            .ok()
                            .map(str::to_owned)
                        }),
                    r#async: parsed.is_async,
                    note_id: None,
                    ask_user_question: false,
                    escalate: parsed.escalate,
                    escalation_reason: parsed.escalation_reason,
                };
                if let Err(error) = crate::development::verification::decorate_task(&mut task) {
                    eprintln!("AskHuman: {error}");
                    exit(1);
                }
                crate::client::run_ask(task);
            }
            Err(e) => {
                eprintln!("{}{}\n", i18n::err_prefix(lang), e);
                print_line(&help::agent_help_text(lang, notes_on(), collab_on()));
                exit(1);
            }
        },
    }
}

/// Total whats-next option limit, including suggestions, todos, and the final end option.
const WHATS_NEXT_MAX_OPTIONS: usize = 10;

/// Normalize agent suggestion text for end-option detection (see [`crate::textnorm`]).
fn normalize_whats_next_option_key(text: &str) -> String {
    crate::textnorm::normalize_key(text)
}

/// Agent-supplied end-ish labels (normalized keys). Built-in i18n end strings are always
/// checked separately for both languages. Whole-key equality only — longer real tasks
/// that merely contain these words (e.g. "结束本轮的文档") are kept.
const SPURIOUS_WHATS_NEXT_END_KEYS: &[&str] = &[
    // Chinese
    "结束本轮",
    "结束对话",
    "结束会话",
    "结束",
    "收工",
    "没有更多",
    "没有更多任务",
    "没有更多工作",
    "无事可做",
    "没事了",
    "没有了",
    "先这样",
    "不用了",
    "就到这里",
    "可以结束了",
    // English
    "endthisturn",
    "endtheturn",
    "endturn",
    "endthissession",
    "endsession",
    "endconversation",
    "endthisconversation",
    "nomore",
    "nomorework",
    "nomoretasks",
    "nomoretodos",
    "nothingelse",
    "nothingtodo",
    "alldone",
    "weredone",
    "wearedone",
    "nofurtherwork",
    "nofurthertasks",
    "stop",
    "done",
    "finish",
    "finished",
    "approveandhandoff",
    "批准并交接",
];

/// True when a caller `-o` / MCP option is a mistaken "end this turn" or "Approve & Hand Off"
/// stand-in and must be dropped so only AskHuman's built-in terminal option(s) remain.
fn is_spurious_whats_next_end_option(text: &str) -> bool {
    let key = normalize_whats_next_option_key(text);
    if key.is_empty() {
        return false;
    }
    if SPURIOUS_WHATS_NEXT_END_KEYS.contains(&key.as_str()) {
        return true;
    }
    // Built-in labels in both UI languages (agent lang may disagree with current UI lang).
    for lang in [Lang::Zh, Lang::En] {
        for key_name in ["whatsNext.endOption", "whatsNext.handoffOption"] {
            if key == normalize_whats_next_option_key(i18n::tr(lang, key_name)) {
                return true;
            }
        }
    }
    false
}

/// Build the fixed whats-next question (spec todo-whats-next D2): `-o`/`-o!` suggestions first,
/// project todo chips next, optional "Approve & Hand Off" choice, and the end option last.
/// Suggestions consume the available task capacity first and are silently truncated; todos fill
/// the remainder in FIFO order.
///
/// Caller suggestions that look like an end/stop/handoff/no-more-work choice are dropped: the
/// protocol forbids agents from supplying those; AskHuman always appends the built-in choice(s).
#[cfg(test)]
fn whats_next_question(
    project: &str,
    suggestions: &[args::OptArg],
    lang: Lang,
) -> crate::models::Question {
    whats_next_question_with_handoff(project, suggestions, false, lang)
}

fn whats_next_question_with_handoff(
    project: &str,
    suggestions: &[args::OptArg],
    include_handoff: bool,
    lang: Lang,
) -> crate::models::Question {
    whats_next_question_from_entries_with_handoff(
        suggestions,
        crate::todos::list(project),
        include_handoff,
        lang,
    )
}

pub(crate) fn whats_next_question_from_entries(
    suggestions: &[args::OptArg],
    entries: Vec<crate::todos::TodoEntry>,
    lang: Lang,
) -> crate::models::Question {
    whats_next_question_from_entries_with_handoff(suggestions, entries, false, lang)
}

pub(crate) fn whats_next_question_from_entries_with_handoff(
    suggestions: &[args::OptArg],
    entries: Vec<crate::todos::TodoEntry>,
    include_handoff: bool,
    lang: Lang,
) -> crate::models::Question {
    let total = entries.len();
    let terminal_slots = if include_handoff { 2 } else { 1 };
    let task_slots = WHATS_NEXT_MAX_OPTIONS - terminal_slots;
    let mut options: Vec<crate::models::OptionItem> = suggestions
        .iter()
        .filter(|option| !is_spurious_whats_next_end_option(&option.text))
        .take(task_slots)
        .map(|option| crate::models::OptionItem::new(&option.text, option.recommended))
        .collect();
    let todo_slots = task_slots - options.len();
    let shown_todos = total.min(todo_slots);
    options.extend(entries.into_iter().take(todo_slots).map(|entry| {
        crate::models::OptionItem::with_todo_entry(crate::todos::option_label(lang, &entry), &entry)
    }));
    if include_handoff {
        options.push(crate::models::OptionItem::handoff(i18n::tr(
            lang,
            "whatsNext.handoffOption",
        )));
    }
    options.push(crate::models::OptionItem::new(
        i18n::tr(lang, "whatsNext.endOption"),
        false,
    ));
    let message = i18n::tr(lang, "whatsNext.question").to_string();
    // When suggestions consume every task slot, omit overflow noise as explicitly requested.
    let omitted_todos = if todo_slots > 0 {
        total.saturating_sub(shown_todos)
    } else {
        0
    };
    crate::models::Question::new(message, options).with_omitted_todos(omitted_todos)
}

/// Resolve the calling Agent with environment-only work so it is safe on the ask hot path and
/// available to daemon-backed Unix and Windows builds.
pub(crate) fn caller_context() -> CallerContext {
    caller_context_with_hint(
        &crate::agents::detect::env_snapshot(),
        CALLER_AGENT_HINT.get().copied(),
    )
}

fn caller_context_with_hint(
    env: &HashMap<String, String>,
    hint: Option<CallerHint>,
) -> CallerContext {
    let mut context = caller_context_from_env(env);
    match hint {
        Some(CallerHint::Antigravity) => {
            // The hint names the family only. A session stays bound when the call came through
            // the AskHuman MCP server, which takes it from the host's per-call `_meta`.
            let bound = context.from_mcp && context.agent_kind.as_deref() == Some("antigravity");
            context.agent_kind = Some("antigravity".into());
            if !bound {
                context.agent_session_id = None;
                context.agent_session_candidate = (!context.from_mcp)
                    .then(|| crate::agents::detect::antigravity_session_candidate(env))
                    .flatten();
            }
            context.mcp_instance_id = None;
        }
        Some(CallerHint::Unidentified) => {
            context.agent_kind = None;
            context.agent_session_id = None;
            context.agent_session_candidate = None;
            context.mcp_instance_id = None;
        }
        None => {}
    }
    context
}

fn caller_context_from_env(env: &HashMap<String, String>) -> CallerContext {
    let nonempty = |name: &str| {
        env.get(name)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    let from_mcp = nonempty(FROM_MCP_ENV).is_some_and(|value| value != "0");
    if from_mcp {
        let kind = nonempty(MCP_AGENT_KIND_ENV)
            .filter(|value| crate::agents::AgentKind::parse(value).is_some());
        let session_id = nonempty(MCP_AGENT_SESSION_ID_ENV);
        if kind.as_deref() == Some("antigravity") {
            // Antigravity has no per-process session environment to trust: the MCP server only
            // sets a session when the host's `_meta` named one, and never a partition id.
            return CallerContext {
                agent_kind: kind,
                agent_session_id: session_id,
                agent_session_candidate: None,
                mcp_instance_id: None,
                from_mcp: true,
            };
        }
        let (agent_kind, agent_session_id) = match (kind, session_id) {
            (Some(kind), Some(session_id)) => (Some(kind), Some(session_id)),
            _ => (None, None),
        };
        return CallerContext {
            agent_kind,
            agent_session_id,
            agent_session_candidate: None,
            mcp_instance_id: nonempty(MCP_INSTANCE_ID_ENV),
            from_mcp: true,
        };
    }
    let kind = crate::agents::detect::detect_running_agent_from(env);
    CallerContext {
        agent_kind: kind.map(|kind| kind.as_str().to_string()),
        agent_session_id: kind
            .and_then(|kind| crate::agents::detect::session_id_from_env_map(kind, env)),
        agent_session_candidate: (kind == Some(crate::agents::AgentKind::Antigravity))
            .then(|| crate::agents::detect::antigravity_session_candidate(env))
            .flatten(),
        mcp_instance_id: None,
        from_mcp: false,
    }
}

/// A bound session is authoritative. An environment candidate needs a live registry match.
fn resolve_active_session_id(
    kind: crate::agents::AgentKind,
    context: &CallerContext,
    snapshot: impl FnOnce() -> Option<serde_json::Value>,
) -> Option<String> {
    context.agent_session_id.clone().or_else(|| {
        let candidate = context.agent_session_candidate.as_deref()?;
        let active = snapshot()?.as_array()?.iter().any(|record| {
            record["kind"] == kind.as_str()
                && record["sessionId"] == candidate
                && matches!(record["state"].as_str(), Some("working" | "idle"))
        });
        active.then(|| candidate.to_owned())
    })
}

fn show_last_target(
    context: CallerContext,
    project: String,
    snapshot: impl FnOnce() -> Option<serde_json::Value>,
) -> Result<
    (
        crate::show_last::Scope,
        Option<crate::show_last::TranscriptHint>,
    ),
    &'static str,
> {
    use crate::show_last::{Scope, TranscriptHint};
    let session_id = match context
        .agent_kind
        .as_deref()
        .and_then(crate::agents::AgentKind::parse)
    {
        Some(kind) => resolve_active_session_id(kind, &context, snapshot),
        None => context.agent_session_id,
    };
    let scope = show_last_cli_scope(context.agent_kind, session_id, project)?;
    let transcript = match &scope {
        Scope::AgentSession {
            agent_kind,
            session_id,
        } => Some(TranscriptHint {
            agent_kind: agent_kind.clone(),
            session_id: session_id.clone(),
        }),
        _ => None,
    };
    Ok((scope, transcript))
}

fn show_last_cli_scope(
    agent_kind: Option<String>,
    agent_session_id: Option<String>,
    project: String,
) -> Result<crate::show_last::Scope, &'static str> {
    match (agent_kind, agent_session_id) {
        (Some(agent_kind), Some(session_id)) => Ok(crate::show_last::Scope::AgentSession {
            agent_kind,
            session_id,
        }),
        (None, None) => Ok(crate::show_last::Scope::Project(project)),
        _ => Err(
            "AskHuman detected an Agent caller but no trustworthy session id; refusing an unsafe project-wide fallback",
        ),
    }
}

fn parse_ask_with_stdin(args: &[String], lang: Lang) -> Result<args::AskArgs, String> {
    // The switch only matters to a command line that carries a note flag; the others never read it.
    let notes = !args.iter().any(|a| NOTE_FLAGS.contains(&a.as_str())) || notes_on();
    args::parse_ask_with_input(args, lang, || read_stdin_message(lang), notes)
}

/// 读取标准输入作为 Message 文本（`--stdin`）。
///
/// - stdin 为终端（无管道输入）时不阻塞等待，直接报错退出，避免挂起；
/// - 读取失败时报错退出；
/// - 去除结尾的一个换行（`\n` 或 `\r\n`，即 heredoc 末尾的固有换行），
///   其余（含前导/内部空白）原样保留。
fn read_stdin_message(lang: Lang) -> String {
    use std::io::{IsTerminal, Read};
    let mut stdin = std::io::stdin();
    if stdin.is_terminal() {
        eprintln!(
            "{}{}",
            i18n::err_prefix(lang),
            i18n::tr(lang, "cli.stdinIsTty")
        );
        exit(1);
    }
    let mut buf = String::new();
    if let Err(e) = stdin.read_to_string(&mut buf) {
        eprintln!("{}{}", i18n::err_prefix(lang), e);
        exit(1);
    }
    if let Some(stripped) = buf.strip_suffix('\n') {
        buf.truncate(stripped.len());
        if let Some(stripped) = buf.strip_suffix('\r') {
            buf.truncate(stripped.len());
        }
    }
    buf
}

pub(crate) fn capabilities() -> serde_json::Value {
    serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "features": {
            "silentSession": {
                "env": crate::agents::silent::SILENT_ENV,
                "parentSessionIdEnv": crate::agents::silent::PARENT_SESSION_ID_ENV,
                "subLabelEnv": crate::agents::silent::SUB_LABEL_ENV,
                "retainsLifecycle": true,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_places_cover_pages_sub_pages_and_the_old_tab_names() {
        for place in [
            "overview",
            "general",
            "popup",
            "away",
            "agents",
            "remote",
            "labs",
            "about",
            "agents/behavior",
            "agents/claude",
            "agents/antigravity",
            "general/preference-sync",
            "general/todo-sync",
            "remote/ios",
            "remote/tasks",
            "remote/telegram#channel-telegram",
            "remote/ios#channel-ios#start",
            "popup#quick-replies",
            "channel",
            "integration",
            "experimental",
            "advanced",
        ] {
            assert!(is_settings_place(place), "{place}");
        }
        for place in [
            "",
            "settings",
            "agents/",
            "agents/other",
            "remote/claude",
            "popup/ios",
            "general/x",
            "remote#",
            "remote##start",
            "remote#two words",
            "../remote",
            "--history",
        ] {
            assert!(!is_settings_place(place), "{place}");
        }
    }

    fn suggestion(text: &str, recommended: bool) -> args::OptArg {
        args::OptArg {
            text: text.to_string(),
            recommended,
        }
    }

    fn todo(index: usize) -> crate::todos::TodoEntry {
        crate::todos::TodoEntry {
            id: format!("todo-{index}"),
            text: format!("todo {index}"),
            created_at_ms: index as u64,
            agent_kind: None,
            attachments: Vec::new(),
            ..Default::default()
        }
    }

    #[test]
    fn async_uses_a_localized_acknowledgement() {
        for (lang, expected) in [(Lang::En, "Received"), (Lang::Zh, "已收到")] {
            let question = crate::models::Question::note_acknowledgement(lang);
            assert!(question.message.is_empty());
            assert_eq!(
                question.predefined_options,
                [crate::models::OptionItem::new(expected, false)]
            );
        }
    }

    /// The entry point rejects an unlisted leading option before `parse_ask` sees it, so a flag the
    /// parser knows but this list lacks is unusable as the first argument (it hid `--escalate`).
    #[test]
    fn every_leading_ask_flag_is_accepted_by_the_parser() {
        let lang = Lang::En;
        for flag in ASK_LEADING_FLAGS {
            let error = args::parse_ask(
                &[
                    flag.to_string(),
                    "value".to_string(),
                    "-q".to_string(),
                    "Q".to_string(),
                ],
                lang,
                Some("stdin".to_string()),
                true,
            )
            .err()
            .unwrap_or_default();
            assert!(
                !error.contains("unknown option"),
                "`{flag}` is listed but the parser rejects it: {error}"
            );
        }
        // Flags that are not asks' own stay rejected.
        assert!(!ASK_LEADING_FLAGS.contains(&"--bogus"));
        assert!(ASK_LEADING_FLAGS.contains(&"--escalate"));
        for flag in ["-m", "--message", "--no-reply", "--async"] {
            assert!(is_ask_leading_flag(flag), "{flag}");
        }
    }

    #[test]
    fn only_bare_status_outside_mcp_gets_command_guidance() {
        for word in ["status", "STATUS", "Status"] {
            assert!(is_bare_status(&[word.into()], || false));
            assert!(!is_bare_status(&[word.into()], || true));
        }
        for args in [
            vec!["-q", "status"],
            vec!["status", "-q", "Continue?"],
            vec!["statuses"],
        ] {
            let args: Vec<_> = args.into_iter().map(String::from).collect();
            assert!(!is_bare_status(&args, || panic!(
                "unexpected caller lookup"
            )));
        }
        for lang in [Lang::En, Lang::Zh] {
            let hint = i18n::tr(lang, "cli.bareStatus");
            for cmd in [
                "daemon status",
                "doctor",
                "away status",
                "dev status",
                "-q status",
            ] {
                assert!(hint.contains(&format!("AskHuman {cmd}")));
            }
        }
    }

    #[test]
    fn show_last_accepts_one_count_and_full_in_either_order_and_help_anywhere() {
        let parse = |args: &[&str]| {
            parse_show_last(
                &args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>(),
                true,
            )
        };
        let parse_off = |args: &[&str]| {
            parse_show_last(
                &args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>(),
                false,
            )
        };
        for (args, count, full) in [
            (vec![], 1, false),
            (vec!["10"], 10, false),
            (vec!["--full"], 1, true),
            (vec!["3", "--full"], 3, true),
            (vec!["--full", "3"], 3, true),
        ] {
            assert_eq!(parse(&args), Ok(ShowLastArgs::Recover { count, full }));
            assert_eq!(parse_off(&args), Ok(ShowLastArgs::Recover { count, full }));
        }
        let id = "note-8632f77c";
        assert!(parse_off(&["--note", id]).is_err());
        assert!(parse_off(&["--note=note-8632f77c"]).is_err());
        for (args, full) in [
            (vec!["--note", id], false),
            (vec!["--note=NOTE-8632F77C", "--full"], true),
            (vec!["--full", "--note", id], true),
        ] {
            assert_eq!(
                parse(&args),
                Ok(ShowLastArgs::RecoverNote {
                    note_id: id.into(),
                    full
                })
            );
        }
        assert_eq!(parse(&["--note", "--help"]), Ok(ShowLastArgs::Help));
        for args in [
            vec!["--note"],
            vec!["--note", "--full"],
            vec!["--note=bad"],
            vec!["--note", id, "--note", id],
            vec!["1", "--note", id],
            vec!["--note", id, "1"],
        ] {
            assert!(parse(&args).is_err(), "{args:?}");
        }
        for flag in ["--help", "-h"] {
            assert_eq!(parse(&["bad", flag, "--full"]), Ok(ShowLastArgs::Help));
        }
        for args in [
            vec!["0"],
            vec!["11"],
            vec!["bad"],
            vec!["--other"],
            vec!["1", "--full", "2"],
            vec!["--full", "--full"],
        ] {
            assert!(parse(&args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn show_last_requires_a_live_session_for_an_antigravity_candidate() {
        let id = "ab123456-1234-4321-8123-123456789012";
        let context = caller_context_from_env(&HashMap::from([(
            "ANTIGRAVITY_CONVERSATION_ID".into(),
            id.into(),
        )]));
        let target = |state: Option<&str>| {
            show_last_target(context.clone(), "/project".into(), || {
                state.map(|state| serde_json::json!([{"kind":"antigravity","sessionId":id,"state":state}]))
            })
        };
        for state in ["working", "idle"] {
            let (scope, transcript) = target(Some(state)).unwrap();
            assert!(
                matches!(scope, crate::show_last::Scope::AgentSession { session_id, .. } if session_id == id)
            );
            let transcript = transcript.unwrap();
            assert_eq!(transcript.agent_kind, "antigravity");
            assert_eq!(transcript.session_id, id);
        }
        assert!(target(Some("ended")).is_err());
        assert!(target(None).is_err());
    }

    #[test]
    fn show_last_project_fallback_requires_a_non_agent_caller() {
        assert!(matches!(
            show_last_cli_scope(None, None, "/project".into()).unwrap(),
            crate::show_last::Scope::Project(project) if project == "/project"
        ));
        assert!(show_last_cli_scope(Some("codex".into()), None, "/project".into()).is_err());
        assert!(show_last_cli_scope(None, Some("session".into()), "/project".into()).is_err());
        assert!(matches!(
            show_last_cli_scope(
                Some("codex".into()),
                Some("session".into()),
                "/project".into()
            )
            .unwrap(),
            crate::show_last::Scope::AgentSession { agent_kind, session_id }
                if agent_kind == "codex" && session_id == "session"
        ));
    }

    #[test]
    fn caller_context_prefers_trusted_mcp_binding_and_ignores_stale_native_env() {
        let env = HashMap::from([
            (FROM_MCP_ENV.into(), "1".into()),
            (MCP_INSTANCE_ID_ENV.into(), "  instance  ".into()),
            (MCP_AGENT_KIND_ENV.into(), "cursor".into()),
            (MCP_AGENT_SESSION_ID_ENV.into(), " conversation ".into()),
            ("CODEX_THREAD_ID".into(), "stale-codex".into()),
        ]);
        assert_eq!(
            caller_context_from_env(&env),
            CallerContext {
                agent_kind: Some("cursor".into()),
                agent_session_id: Some("conversation".into()),
                agent_session_candidate: None,
                mcp_instance_id: Some("instance".into()),
                from_mcp: true,
            }
        );

        for env in [
            HashMap::from([
                (FROM_MCP_ENV.into(), "1".into()),
                (MCP_AGENT_KIND_ENV.into(), "unknown".into()),
                (MCP_AGENT_SESSION_ID_ENV.into(), "session".into()),
            ]),
            HashMap::from([
                (FROM_MCP_ENV.into(), "true".into()),
                (MCP_AGENT_KIND_ENV.into(), "codex".into()),
            ]),
        ] {
            let context = caller_context_from_env(&env);
            assert!(context.from_mcp);
            assert!(context.agent_kind.is_none());
            assert!(context.agent_session_id.is_none());
        }
    }

    #[test]
    fn caller_context_detects_direct_agent_and_never_assigns_mcp_partition() {
        let env = HashMap::from([
            ("CURSOR_AGENT".into(), "1".into()),
            ("CURSOR_CONVERSATION_ID".into(), " conversation ".into()),
            (FROM_MCP_ENV.into(), "0".into()),
            (MCP_INSTANCE_ID_ENV.into(), "ignored".into()),
        ]);
        assert_eq!(
            caller_context_from_env(&env),
            CallerContext {
                agent_kind: Some("cursor".into()),
                agent_session_id: Some("conversation".into()),
                agent_session_candidate: None,
                mcp_instance_id: None,
                from_mcp: false,
            }
        );
        assert_eq!(
            caller_context_from_env(&HashMap::new()),
            CallerContext::default()
        );
    }

    #[test]
    fn whats_next_orders_suggestions_todos_then_end_with_ten_total() {
        let question = whats_next_question_from_entries(
            &[
                suggestion("Write docs", false),
                suggestion("Add tests", true),
            ],
            (1..=10).map(todo).collect(),
            Lang::En,
        );

        assert_eq!(question.predefined_options.len(), WHATS_NEXT_MAX_OPTIONS);
        assert_eq!(question.predefined_options[0].text, "Write docs");
        assert!(!question.predefined_options[0].recommended);
        assert_eq!(question.predefined_options[1].text, "Add tests");
        assert!(question.predefined_options[1].recommended);
        assert_eq!(
            question.predefined_options[2].todo_id.as_deref(),
            Some("todo-1")
        );
        assert_eq!(
            question.predefined_options.last().unwrap().text,
            "End this turn"
        );
        assert_eq!(question.message, "What should we do next?");
        assert_eq!(question.omitted_todos, 3);
    }

    #[test]
    fn whats_next_silently_keeps_first_nine_suggestions() {
        let suggestions: Vec<_> = (1..=12)
            .map(|index| suggestion(&format!("suggestion {index}"), false))
            .collect();
        let question = whats_next_question_from_entries(&suggestions, vec![todo(1)], Lang::En);

        assert_eq!(question.predefined_options.len(), WHATS_NEXT_MAX_OPTIONS);
        assert_eq!(question.predefined_options[8].text, "suggestion 9");
        assert!(question.predefined_options[..9]
            .iter()
            .all(|option| option.todo_id.is_none()));
        assert_eq!(
            question.predefined_options.last().unwrap().text,
            "End this turn"
        );
        assert_eq!(question.message, "What should we do next?");
        assert_eq!(question.omitted_todos, 0);
    }

    #[test]
    fn normalize_strips_whitespace_and_punctuation() {
        assert_eq!(
            normalize_whats_next_option_key("End this turn!"),
            "endthisturn"
        );
        assert_eq!(normalize_whats_next_option_key("  结束本轮。 "), "结束本轮");
        assert_eq!(normalize_whats_next_option_key("We're done"), "weredone");
        assert_eq!(
            normalize_whats_next_option_key("No more tasks"),
            "nomoretasks"
        );
    }

    #[test]
    fn spurious_end_detector_matches_table_and_builtin() {
        assert!(is_spurious_whats_next_end_option("End this turn"));
        assert!(is_spurious_whats_next_end_option("结束本轮"));
        assert!(is_spurious_whats_next_end_option("  结束本轮。"));
        assert!(is_spurious_whats_next_end_option("no more tasks!"));
        assert!(is_spurious_whats_next_end_option("Stop"));
        assert!(is_spurious_whats_next_end_option("先这样"));
        assert!(is_spurious_whats_next_end_option("We're done"));
        // Real tasks that only contain end-ish words stay.
        assert!(!is_spurious_whats_next_end_option("结束本轮的文档撰写"));
        assert!(!is_spurious_whats_next_end_option(
            "Stop the flaky e2e suite"
        ));
        assert!(!is_spurious_whats_next_end_option("Write docs"));
    }

    #[test]
    fn whats_next_drops_spurious_end_suggestions_and_keeps_one_builtin() {
        let question = whats_next_question_from_entries(
            &[
                suggestion("Write docs", false),
                suggestion("结束本轮", false),
                suggestion("End this turn", true),
                suggestion("no more work", false),
                suggestion("Add tests", true),
            ],
            (1..=10).map(todo).collect(),
            Lang::Zh,
        );

        let labels: Vec<&str> = question
            .predefined_options
            .iter()
            .map(|o| o.text.as_str())
            .collect();
        assert!(labels.contains(&"Write docs"));
        assert!(labels.contains(&"Add tests"));
        // Only the final built-in end option (Chinese UI); agent end-ish labels dropped.
        assert_eq!(labels.last().copied(), Some("结束本轮"));
        assert_eq!(
            labels.iter().filter(|t| **t == "结束本轮").count(),
            1,
            "{labels:?}"
        );
        assert!(
            labels[..labels.len() - 1]
                .iter()
                .all(|t| !is_spurious_whats_next_end_option(t)),
            "{labels:?}"
        );
        // Dropped end-ish suggestions free slots for more todos.
        assert!(
            question
                .predefined_options
                .iter()
                .filter(|o| o.todo_id.is_some())
                .count()
                >= 2
        );
    }

    #[test]
    fn whats_next_all_spurious_suggestions_leave_only_end_when_no_todos() {
        let question = whats_next_question_from_entries(
            &[
                suggestion("End this turn", false),
                suggestion("收工", false),
                suggestion("done", false),
            ],
            vec![],
            Lang::En,
        );
        assert_eq!(question.predefined_options.len(), 1);
        assert_eq!(question.predefined_options[0].text, "End this turn");
    }

    #[test]
    fn whats_next_with_handoff_reserves_two_terminal_slots_and_filters_duplicates() {
        let question = whats_next_question_from_entries_with_handoff(
            &[
                suggestion("Write docs", false),
                suggestion("Approve & Hand Off", true),
                suggestion("批准并交接新会话", false),
            ],
            (1..=10).map(todo).collect(),
            true,
            Lang::En,
        );
        assert_eq!(question.predefined_options.len(), WHATS_NEXT_MAX_OPTIONS);
        assert_eq!(question.predefined_options[0].text, "Write docs");
        let handoff = &question.predefined_options[WHATS_NEXT_MAX_OPTIONS - 2];
        assert_eq!(handoff.text, "Approve & Hand Off");
        assert!(handoff.handoff);
        let end = question.predefined_options.last().unwrap();
        assert_eq!(end.text, "End this turn");
        assert!(!end.handoff);
        assert_eq!(
            question
                .predefined_options
                .iter()
                .filter(|o| o.handoff)
                .count(),
            1
        );
        assert_eq!(question.omitted_todos, 3);
    }
}

/// Strip only the reserved global hint before dispatch; it never supplies session authority.
fn parse_caller_hint(
    argv: &[String],
    env: &HashMap<String, String>,
) -> Result<(Vec<String>, Option<CallerHint>), String> {
    let mut clean = argv.first().cloned().into_iter().collect::<Vec<_>>();
    let mut hint = None;
    let mut i = 1;
    // Global hints are a prefix. Command payloads must never be parsed as identity flags.
    while argv.get(i).is_some_and(|s| s == "--caller-agent") {
        if hint.is_some() {
            return Err("duplicate --caller-agent hint".into());
        }
        i += 1;
        let value = argv.get(i).ok_or("missing --caller-agent value")?;
        let kind = crate::agents::AgentKind::parse(value).ok_or("unknown caller agent")?;
        if kind != crate::agents::AgentKind::Antigravity {
            return Err("--caller-agent currently supports antigravity only".into());
        }
        hint = Some(CallerHint::Antigravity);
        i += 1;
    }
    clean.extend_from_slice(&argv[i.min(argv.len())..]);
    // An inherited Antigravity marker must not disable delegated Agents' native entry points.
    // Only an explicit hint needs conflict handling; it carries no session authority.
    if hint.is_some() {
        // Configuration and workspace variables do not identify an active caller session.
        let has_session_marker = [
            "CODEX_THREAD_ID",
            "CLAUDECODE",
            "CLAUDE_CODE_SESSION_ID",
            "CURSOR_CONVERSATION_ID",
            "GROK_SESSION_ID",
            "PI_SESSION_ID",
            "PI_SESSION_FILE",
        ]
        .iter()
        .any(|key| env.get(*key).is_some_and(|value| !value.trim().is_empty()));
        if has_session_marker
            || env
                .get(MCP_AGENT_KIND_ENV)
                .is_some_and(|s| s != "antigravity" && !s.trim().is_empty())
        {
            hint = Some(CallerHint::Unidentified);
        }
    }
    Ok((clean, hint))
}

#[cfg(test)]
mod antigravity_caller_tests {
    use super::*;
    #[test]
    fn explicit_conflicts_continue_without_inherited_session_binding() {
        let args = vec![
            "AskHuman".into(),
            "--caller-agent".into(),
            "antigravity".into(),
            "--agent-help".into(),
        ];
        for (marker, value) in [
            ("CODEX_THREAD_ID", "foreign-thread"),
            ("CLAUDECODE", "1"),
            ("CLAUDE_CODE_SESSION_ID", "foreign-session"),
            ("CURSOR_CONVERSATION_ID", "foreign-session"),
            ("GROK_SESSION_ID", "foreign-session"),
            ("PI_SESSION_ID", "foreign-session"),
            ("PI_SESSION_FILE", "/tmp/foreign-session.jsonl"),
            (MCP_AGENT_KIND_ENV, "codex"),
        ] {
            let env = HashMap::from([
                ("ANTIGRAVITY_CONVERSATION_ID".into(), "untrusted".into()),
                (marker.into(), value.into()),
                (MCP_AGENT_SESSION_ID_ENV.into(), "foreign-session".into()),
                (MCP_INSTANCE_ID_ENV.into(), "foreign-instance".into()),
            ]);
            let (clean, hint) = parse_caller_hint(&args, &env).unwrap();
            assert_eq!(clean, vec!["AskHuman", "--agent-help"]);
            assert_eq!(hint, Some(CallerHint::Unidentified));
            let context = caller_context_with_hint(&env, hint);
            assert_eq!(context, CallerContext::default());
        }
        let env = HashMap::from([
            (FROM_MCP_ENV.into(), "1".into()),
            (MCP_AGENT_KIND_ENV.into(), "codex".into()),
            (MCP_AGENT_SESSION_ID_ENV.into(), "foreign-session".into()),
            (MCP_INSTANCE_ID_ENV.into(), "foreign-instance".into()),
        ]);
        let (_, hint) = parse_caller_hint(&args, &env).unwrap();
        let context = caller_context_with_hint(&env, hint);
        assert!(context.from_mcp);
        assert!(context.agent_kind.is_none());
        assert!(context.agent_session_id.is_none());
        assert!(context.mcp_instance_id.is_none());
    }

    #[test]
    fn configuration_markers_do_not_conflict_with_an_explicit_hint() {
        let args = vec![
            "AskHuman".into(),
            "--caller-agent".into(),
            "antigravity".into(),
            "--show-last".into(),
        ];
        for (key, value) in [
            ("CODEX_HOME", "/tmp/codex"),
            ("CODEX_CONFIG", "/tmp/config"),
            ("CURSOR_PROJECT_DIR", "/tmp/project"),
            ("GROK_WORKSPACE_ROOT", "/tmp/project"),
            ("CODEX_THREAD_ID", " "),
        ] {
            let env = HashMap::from([(key.into(), value.into())]);
            let (_, hint) = parse_caller_hint(&args, &env).unwrap();
            assert_eq!(hint, Some(CallerHint::Antigravity), "{key}");
            let context = caller_context_with_hint(&env, hint);
            assert_eq!(context.agent_kind.as_deref(), Some("antigravity"));
            assert!(context.agent_session_id.is_none());
            assert!(show_last_cli_scope(context.agent_kind, None, "project".into()).is_err());
        }
    }

    #[test]
    fn inherited_antigravity_marker_preserves_delegated_agent_bindings() {
        let args = vec!["AskHuman".into(), "mcp".into()];
        for (marker, session_marker, kind) in [
            ("CODEX_THREAD_ID", "CODEX_THREAD_ID", "codex"),
            ("CLAUDECODE", "CLAUDE_CODE_SESSION_ID", "claude"),
        ] {
            let env = HashMap::from([
                ("ANTIGRAVITY_CONVERSATION_ID".into(), "untrusted".into()),
                (marker.into(), "1".into()),
                (session_marker.into(), "delegated-session".into()),
            ]);
            let (clean, hint) = parse_caller_hint(&args, &env).unwrap();
            assert_eq!(clean, args);
            assert_eq!(hint, None);
            let context = caller_context_with_hint(&env, hint);
            assert_eq!(context.agent_kind.as_deref(), Some(kind));
            assert_eq!(
                context.agent_session_id.as_deref(),
                Some("delegated-session")
            );
        }
        let env = HashMap::from([
            ("ANTIGRAVITY_CONVERSATION_ID".into(), "untrusted".into()),
            (FROM_MCP_ENV.into(), "1".into()),
            (MCP_AGENT_KIND_ENV.into(), "cursor".into()),
            (MCP_AGENT_SESSION_ID_ENV.into(), "trusted".into()),
            (MCP_INSTANCE_ID_ENV.into(), "instance".into()),
        ]);
        let (_, hint) = parse_caller_hint(&args, &env).unwrap();
        let context = caller_context_with_hint(&env, hint);
        assert_eq!(context.agent_kind.as_deref(), Some("cursor"));
        assert_eq!(context.agent_session_id.as_deref(), Some("trusted"));
        assert_eq!(context.mcp_instance_id.as_deref(), Some("instance"));
    }

    #[test]
    fn hint_validation_and_unbound_identity() {
        let args = vec![
            "AskHuman".into(),
            "--caller-agent".into(),
            "antigravity".into(),
            "--show-last".into(),
        ];
        let (clean, hint) = parse_caller_hint(&args, &HashMap::new()).unwrap();
        assert_eq!(clean, vec!["AskHuman", "--show-last"]);
        assert_eq!(hint, Some(CallerHint::Antigravity));
        let env = HashMap::from([("CODEX_THREAD_ID".into(), "foreign".into())]);
        let (_, hint) = parse_caller_hint(&args, &env).unwrap();
        assert_eq!(hint, Some(CallerHint::Unidentified));
        let context = caller_context_with_hint(&env, hint);
        assert_eq!(context, CallerContext::default());
        let mut duplicate = args[..3].to_vec();
        duplicate.extend([
            "--caller-agent".into(),
            "antigravity".into(),
            "--show-last".into(),
        ]);
        assert!(parse_caller_hint(&duplicate, &HashMap::new()).is_err());
        let unknown = vec!["AskHuman".into(), "--caller-agent".into(), "gemini".into()];
        assert!(parse_caller_hint(&unknown, &HashMap::new()).is_err());
        let payload = vec!["AskHuman".into(), "-m".into(), "--caller-agent".into()];
        assert_eq!(
            parse_caller_hint(&payload, &HashMap::new()).unwrap().0,
            payload
        );
        let native = HashMap::from([(
            "ANTIGRAVITY_CONVERSATION_ID".into(),
            "untrusted-uuid".into(),
        )]);
        let context = caller_context_from_env(&native);
        assert_eq!(context.agent_kind.as_deref(), Some("antigravity"));
        assert_eq!(context.agent_session_id, None);
        assert!(show_last_cli_scope(context.agent_kind, None, "project".into()).is_err());
    }
}

#[cfg(test)]
mod antigravity_identity_tests {
    use super::*;

    const CONVERSATION: &str = "3f1c2a9e-8d4b-4a7e-9c1d-5b6e7f8a9b0c";

    fn antigravity_args(rest: &[&str]) -> Vec<String> {
        ["AskHuman", "--caller-agent", "antigravity"]
            .into_iter()
            .chain(rest.iter().copied())
            .map(String::from)
            .collect()
    }

    #[test]
    fn an_environment_conversation_is_a_candidate_and_never_a_session() {
        let env = HashMap::from([("ANTIGRAVITY_CONVERSATION_ID".into(), CONVERSATION.into())]);
        let context = caller_context_from_env(&env);
        assert_eq!(context.agent_kind.as_deref(), Some("antigravity"));
        assert_eq!(context.agent_session_id, None);
        assert_eq!(
            context.agent_session_candidate.as_deref(),
            Some(CONVERSATION)
        );
        assert!(!context.from_mcp);

        // Only a well-formed conversation id is worth asking the daemon about.
        let junk = HashMap::from([("ANTIGRAVITY_CONVERSATION_ID".into(), "not-a-uuid".into())]);
        assert_eq!(caller_context_from_env(&junk).agent_session_candidate, None);

        // Exported Codex configuration variables must not shadow Antigravity or drop its candidate.
        let with_codex_home = HashMap::from([
            ("CODEX_HOME".into(), "/tmp/codex".into()),
            ("ANTIGRAVITY_AGENT".into(), "1".into()),
            ("ANTIGRAVITY_CONVERSATION_ID".into(), CONVERSATION.into()),
        ]);
        let context = caller_context_from_env(&with_codex_home);
        assert_eq!(context.agent_kind.as_deref(), Some("antigravity"));
        assert_eq!(context.agent_session_id, None);
        assert_eq!(
            context.agent_session_candidate.as_deref(),
            Some(CONVERSATION)
        );
    }

    #[test]
    fn the_explicit_hint_keeps_the_candidate_unless_markers_conflict() {
        let args = antigravity_args(&["--agent-help"]);
        let env = HashMap::from([("ANTIGRAVITY_CONVERSATION_ID".into(), CONVERSATION.into())]);
        let (_, hint) = parse_caller_hint(&args, &env).unwrap();
        assert_eq!(hint, Some(CallerHint::Antigravity));
        let context = caller_context_with_hint(&env, hint);
        assert_eq!(context.agent_kind.as_deref(), Some("antigravity"));
        assert_eq!(context.agent_session_id, None);
        assert_eq!(
            context.agent_session_candidate.as_deref(),
            Some(CONVERSATION)
        );

        // A foreign session marker means the environment is inherited: nothing is claimed.
        let mut conflicting = env.clone();
        conflicting.insert("CODEX_THREAD_ID".into(), "foreign-thread".into());
        let (_, hint) = parse_caller_hint(&args, &conflicting).unwrap();
        assert_eq!(hint, Some(CallerHint::Unidentified));
        assert_eq!(
            caller_context_with_hint(&conflicting, hint),
            CallerContext::default()
        );

        // Without the marker the hint still names the family and claims no conversation.
        let (_, hint) = parse_caller_hint(&args, &HashMap::new()).unwrap();
        let context = caller_context_with_hint(&HashMap::new(), hint);
        assert_eq!(context.agent_kind.as_deref(), Some("antigravity"));
        assert_eq!(context.agent_session_candidate, None);
    }

    #[test]
    fn the_mcp_server_vouches_for_the_conversation_it_took_from_the_host() {
        let env = HashMap::from([
            (FROM_MCP_ENV.into(), "1".into()),
            (MCP_INSTANCE_ID_ENV.into(), "instance".into()),
            (MCP_AGENT_KIND_ENV.into(), "antigravity".into()),
            (MCP_AGENT_SESSION_ID_ENV.into(), format!(" {CONVERSATION} ")),
            // The long-lived server inherited another conversation's variable; it is not used.
            (
                "ANTIGRAVITY_CONVERSATION_ID".into(),
                "9a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d".into(),
            ),
        ]);
        let context = caller_context_from_env(&env);
        assert_eq!(
            context,
            CallerContext {
                agent_kind: Some("antigravity".into()),
                agent_session_id: Some(CONVERSATION.into()),
                agent_session_candidate: None,
                mcp_instance_id: None,
                from_mcp: true,
            }
        );
        // The prefix hint declares the family; it must not discard what the host injected.
        let context = caller_context_with_hint(&env, Some(CallerHint::Antigravity));
        assert_eq!(context.agent_session_id.as_deref(), Some(CONVERSATION));

        // A call whose host sent no conversation stays bound to the family alone.
        let unbound = HashMap::from([
            (FROM_MCP_ENV.into(), "1".into()),
            (MCP_AGENT_KIND_ENV.into(), "antigravity".into()),
        ]);
        let context = caller_context_from_env(&unbound);
        assert_eq!(context.agent_kind.as_deref(), Some("antigravity"));
        assert_eq!(context.agent_session_id, None);
        assert_eq!(context.agent_session_candidate, None);
    }

    #[test]
    fn capabilities_declares_silent_session_contract_and_help_lists_it() {
        let caps = capabilities();
        assert_eq!(caps["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(
            caps["features"]["silentSession"],
            serde_json::json!({
                "env": "ASKHUMAN_SILENT",
                "parentSessionIdEnv": "ASKHUMAN_PARENT_SESSION_ID",
                "subLabelEnv": "ASKHUMAN_SUB_LABEL",
                "retainsLifecycle": true,
            })
        );
        for lang in [Lang::En, Lang::Zh] {
            assert!(help::help_text(lang, false, false).contains("--capabilities"));
        }
    }
}
