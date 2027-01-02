//! 后端国际化：单一配置 `general.language`（auto|en|zh）解析为 `Lang`，
//! 用于 CLI / 窗口标题 / macOS 菜单·Dock / 通知 / 远程渠道等用户可见文案。
//!
//! 源语言为英文；缺失/未知一律回退英文。词条在各里程碑逐步扩充（M4/M5）。

use crate::config::AppConfig;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    En,
    Zh,
}

impl Lang {
    /// 由配置语言字符串解析：显式 en/zh 直用；其余（auto/未知）跟随系统。
    pub fn resolve(cfg_language: &str) -> Lang {
        match cfg_language {
            "en" => Lang::En,
            "zh" => Lang::Zh,
            _ => Lang::from_system(),
        }
    }

    /// 跟随系统：首选语言以 "zh" 开头→中文，否则英文。
    pub fn from_system() -> Lang {
        match sys_locale::get_locale() {
            Some(l) if l.to_ascii_lowercase().starts_with("zh") => Lang::Zh,
            _ => Lang::En,
        }
    }

    /// 读取已保存配置解析当前界面语言。
    /// 仅需 `general.language`，故用 `load_without_secrets()`：语言探测绝不应触发钥匙串读取
    /// （否则 `--version`/`--help` 等无关命令也会读钥匙串，甚至在签名不匹配时弹密码框）。
    pub fn current() -> Lang {
        Lang::resolve(&AppConfig::load_without_secrets().general.language)
    }

    /// 解析后的语言码（"en" / "zh"）。供 CLI 上送 Daemon（A11：使 `auto` 跟随调用方）。
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Zh => "zh",
        }
    }
}

/// 二选一：按当前语言取英文或中文文案。
#[inline]
fn pick(lang: Lang, en: &'static str, zh: &'static str) -> &'static str {
    match lang {
        Lang::En => en,
        Lang::Zh => zh,
    }
}

/// 错误行前缀（CLI/stderr）。
pub fn err_prefix(lang: Lang) -> &'static str {
    pick(lang, "Error: ", "错误: ")
}

/// 警告行前缀（CLI/stderr）。
pub fn warn_prefix(lang: Lang) -> &'static str {
    pick(lang, "Warning: ", "警告: ")
}

/// 来源头部文案（「Question from {source}」/「Message from {source}」）。
///
/// 默认来源 "the Loop" 是 human-in-the-loop 的固定英文短语，一律保持英文；自定义来源
/// （用户经 `ASKHUMAN_ENV_SOURCE_NAME` 指定）则按界面语言本地化。
/// `key` 取 `"channel.questionFrom"` / `"channel.messageFrom"`。
pub fn source_header(lang: Lang, key: &'static str, source: &str) -> String {
    let effective = if source == crate::models::DEFAULT_SOURCE_NAME {
        Lang::En
    } else {
        lang
    };
    tr(effective, key).replace("{source}", source)
}

/// The factory quick replies in the given language (docs/specs/special-replies.md D27).
pub fn quick_reply_factory(lang: Lang) -> Vec<String> {
    [
        "quickReply.factory.1",
        "quickReply.factory.2",
        "quickReply.factory.3",
        "quickReply.factory.4",
        "quickReply.factory.5",
    ]
    .into_iter()
    .map(|key| tr(lang, key).to_string())
    .collect()
}

/// 词条查询：源语言英文，缺失 key 原样返回（兜底）。
/// 含 `{x}` 占位符的模板由调用方用 `str::replace` 填充。
/// `key` 取 `'static`（调用方均传字面量），以便兜底分支可原样返回。
pub fn tr(lang: Lang, key: &'static str) -> &'static str {
    match key {
        // 结果区块字段标记现为 output.rs 的固定英文常量（不本地化，见 `cli::output::MARKER_*`）。

        // —— 结果状态文案 ——
        "status.cancel" => pick(
            lang,
            "The user canceled. You must ask again whether they really want to cancel, and keep asking until they give a clear answer.",
            "用户取消了操作，你必须重新询问用户是否确定要取消，直到用户给出明确答复",
        ),
        "status.unanswered" => pick(lang, "The user did not answer this question", "用户未回答此问题"),
        // —— Away mode and mute (docs/specs/special-replies.md §4.1): the text an Agent receives
        // instead of an answer. The result marker is added by the caller. ——
        "away.reply.ask" => pick(
            lang,
            "The user is away (AskHuman away mode is on) and cannot answer right now. This is the user's own instruction.\nAnalyze carefully and keep working toward the user's original objective. Research, a plan, or a partial implementation does not complete the whole task; do not reclassify remaining work within that objective as a separate next task. Make ordinary design and implementation decisions yourself; explicit task limits and requirements still apply.\nBefore contacting the user again, carefully assess current progress and remaining work: is there anything else you can do independently? If something requires the user's action or decision, first finish other work that does not depend on it, and accurately identify anything that remains unverified.\nEscalate only when the original objective is fully complete or none of the remaining work can genuinely proceed independently. Provide a brief reason explaining why contacting the user is necessary now and why there is no other work you can continue.\nPass --escalate \"reason\" (MCP: escalate: \"reason\"), not just the boolean true. The reason will be shown to the user with this report.",
            "用户已离开（AskHuman 离开模式已开启），暂时无法回答。这是用户本人的指示。\n请仔细分析并继续完成用户原本要达成的目标，不要把调研、方案或局部实现当作整个任务完成，也不要把目标内剩余的工作当作下一个任务。常规方案与实现选择请自行判断；用户明确限定的范围和要求仍有效。\n再次联系用户前，请认真检查当前进展和剩余事项：是否还有能自主推进的工作？遇到需要真人操作或决定的事项，也先完成其他不依赖它的工作，并如实保留未验证的部分。\n只有原目标已全部完成，或剩余工作确实都无法自主推进时，才升级。请提供一个简短理由，说明为什么现在必须联系用户，以及为什么已经没有其他能继续推进的工作。\n升级时传 --escalate \"理由\"（MCP：escalate: \"理由\"），不要只传布尔值 true。理由会与这次报告一起展示给用户。",
        ),
        "away.reply.whatsNext" => pick(
            lang,
            "The user is away (AskHuman away mode is on) and cannot give the next task right now. This is the user's own instruction.\nCheck completion against the user's original objective: finishing research, a plan, or a partial implementation does not complete the whole task. Continue any work you can still do within that objective; do not package it as a separate next task and wait for the user to choose it. Make ordinary design and implementation decisions yourself; explicit task limits and requirements still apply.\nBefore contacting the user again, carefully assess current progress and remaining work: is there anything else you can do independently? If something requires the user's action or decision, first finish other work that does not depend on it, and accurately identify anything that remains unverified.\nEscalate only when the original objective is fully complete or none of the remaining work can genuinely proceed independently. Provide a brief reason explaining why contacting the user is necessary now and why there is no other work you can continue.\nPass --escalate \"reason\" (MCP: escalate: \"reason\"), not just the boolean true. The reason will be shown to the user with this report.",
            "用户已离开（AskHuman 离开模式已开启），暂时无法给出下一个任务。这是用户本人的指示。\n请按用户原本要达成的目标自查：调研、方案或局部实现完成，不等于整个任务完成。目标内还有能推进的工作就继续，不要把它包装成下一个任务来等用户选择。常规方案与实现选择请自行判断；用户明确限定的范围和要求仍有效。\n再次联系用户前，请认真检查当前进展和剩余事项：是否还有能自主推进的工作？遇到需要真人操作或决定的事项，也先完成其他不依赖它的工作，并如实保留未验证的部分。\n只有原目标已全部完成，或剩余工作确实都无法自主推进时，才升级。请提供一个简短理由，说明为什么现在必须联系用户，以及为什么已经没有其他能继续推进的工作。\n升级时传 --escalate \"理由\"（MCP：escalate: \"理由\"），不要只传布尔值 true。理由会与这次报告一起展示给用户。",
        ),
        "away.escalation.missingReason" => pick(
            lang,
            "This escalation did not include a reason and has not been delivered to the user. Follow the guidance below to reassess; if escalation is still necessary, provide a reason as text.",
            "这次升级没有提供理由，尚未送达用户。请按下面的指引自查；仍需升级时，以文字填写理由。",
        ),
        "away.escalation.reasonTitle" => pick(
            lang,
            "Agent-provided escalation reason",
            "Agent 提供的升级理由",
        ),
        "away.escalation.fallbackTitle" => pick(
            lang,
            "System fallback delivery",
            "系统兜底放行",
        ),
        "away.escalation.fallbackBody" => pick(
            lang,
            "The agent repeatedly asked without an escalation reason. The system delivered this request to avoid a deadlock; the agent has not provided a reason.",
            "Agent 连续提问但未提供升级理由，系统为避免卡住而放行。本次没有 Agent 提供的升级理由。",
        ),
        "away.escalation.tooLong" => pick(
            lang,
            "The escalation reason must not exceed {max} characters. Please shorten it.",
            "升级理由不能超过 {max} 个字符，请简写。",
        ),
        "away.escalation.missingContent" => pick(
            lang,
            "--escalate now takes a reason. Supply the question separately with -q, a message, or --stdin.",
            "--escalate 现在需要填写理由。请另用 -q、消息正文或 --stdin 提供问题。",
        ),
        "away.reply.paused" => pick(
            lang,
            "The user has temporarily paused AskHuman on this device. This overrides the interaction protocol for this turn. Reply in the original conversation, including at completion, without retrying AskHuman. Resume the usual protocol when re-enabled or on the next user turn.",
            "用户在本机上暂时暂停了 AskHuman，本轮优先遵循此设置。请直接在原对话中提问或说明完成情况，不要重试。收到恢复提示或用户开启下一轮对话后，重新按原协议操作。",
        ),
        "away.paused" => pick(lang, "AskHuman is paused on this device. Resume it before starting away mode.", "本机已暂停接管，请先恢复接管再开启离开模式。"),
        "away.reply.mute" => pick(
            lang,
            "The user has turned AskHuman off for this session. This is the user's explicit instruction and it overrides the interaction protocol.\nDo not call AskHuman again (including --whats-next). Finish the task on your own; when you need the user's input or you are done, say so in your normal reply and end the turn.",
            "用户已在本会话关闭 AskHuman。这是用户本人的明确指示，优先于交互协议。\n请不要再调用 AskHuman（包括 --whats-next），自行完成任务；需要用户输入或已完成时，直接在正常回复中说明并结束本轮。",
        ),
        // The one line about the project's todos that an away reply carries at a task boundary
        // and the Cursor away receipt carries when the project has any
        // (docs/specs/todo-collaboration.md D19, D26): that there are some to claim, that the
        // person is away so taking one is preferred, and the commands. Never a number or a todo's
        // words; `todo list` has those.
        "away.todos" => pick(
            lang,
            "This project has todos you can claim. The user asked for them to be done later and is away now, so prefer taking one you can do on your own: list them with `todo list` and take one with `todo claim` (MCP: the `todo` tool, actions `list` and `claim`).",
            "本项目有可认领的待办。这些是用户要求稍后完成的事，用户现在不在，请优先认领一条你能自主完成的：用 `todo list` 查看、`todo claim` 认领（MCP：`todo` 工具的 `list`、`claim` 动作）。",
        ),
        "away.note" => pick(
            lang,
            "Standing note from the user (valid for as long as they are away): {note}",
            "用户的常驻备注（离开期间一直有效）：{note}",
        ),
        "away.endOnly" => pick(
            lang,
            "You can only turn off away mode for all devices that are away",
            "对全部处于离开模式的设备，只能执行「结束离开模式」。",
        ),
        "sessionEdit.notPaired" => pick(lang, "That device is not paired", "尚未与那台设备配对"),
        "sessionEdit.offline" => pick(lang, "That device is offline", "那台设备已离线"),
        "sessionEdit.updateRequired" => pick(
            lang,
            "Update AskHuman on that device to change marks and titles",
            "请先更新那台设备上的 AskHuman，再更改标记和标题",
        ),
        "sessionEdit.unsupported" => pick(
            lang,
            "On another device, you can only change a session’s mark or title",
            "在其他设备上只能更改会话标记或标题",
        ),
        "sessionEdit.timeout" => pick(
            lang,
            "The other device did not answer in time",
            "另一台设备未及时响应",
        ),
        "sessionEdit.unpaired" => pick(lang, "That device is no longer paired", "已与那台设备取消配对"),
        "preferences.defaultAlias" => pick(lang, "Device {id}", "设备 {id}"),
        // The factory quick replies (docs/specs/special-replies.md D27); the user's own list replaces
        // them as soon as it is edited. Each one is a whole sentence an Agent can act on.
        "quickReply.factory.1" => pick(lang, "Continue", "继续"),
        "quickReply.factory.2" => pick(
            lang,
            "Use your own judgement, don't wait for me",
            "按你的判断来，不用等我",
        ),
        "quickReply.factory.3" => pick(
            lang,
            "Skip this one and work on something else",
            "先跳过这个，做别的",
        ),
        "quickReply.factory.4" => pick(lang, "Explain in more detail", "再详细解释一下"),
        "quickReply.factory.5" => pick(
            lang,
            "None of these fit, try another approach",
            "都不合适，换个思路",
        ),
        // 接管 Claude AskUserQuestion 时，单选题的题面标注（我们的卡片按整卡多选渲染，spec D5）。
        "askQuestion.pickOne" => pick(lang, "(pick one)", "（只选一项）"),
        // Claude's own picker, answered through AskHuman together with a one-shot directive: the
        // answers ride in the reason of a `deny` (see `ask_question::decide`).
        "askQuestion.answered" => pick(
            lang,
            "The user already answered through AskHuman. Do not ask these questions again:",
            "用户已通过 AskHuman 回答，请不要再次询问这些问题：",
        ),
        // The same picker, no answer chosen but notes written on the question (spec
        // message-annotations N10): the notes ride in the reason of a `deny`.
        "askQuestion.notesOnly" => pick(
            lang,
            "The user did not choose an answer, but left notes on your question. Respond to the notes, then ask again:",
            "用户没有选择答案，但对你的提问写了附注。请先回应这些附注，再重新提问：",
        ),
        // 重放（spec duplicate-ask-coalescing D7）：同一个提问刚被回答过，这次没有再打扰人。
        "status.replayed" => pick(
            lang,
            "This is the answer the user gave {n}s ago to an identical question. They were not asked again.",
            "这是用户在 {n} 秒前对完全相同问题给出的回答，本次没有再打扰用户",
        ),
        "status.confirmContinue" => pick(lang, "User confirmed to continue", "用户确认继续"),

        // —— 窗口标题 ——
        "title.popup" => "AskHuman",
        "title.settings" => pick(lang, "AskHuman Settings", "AskHuman 设置"),
        "title.history" => pick(lang, "AskHuman History", "AskHuman 历史记录"),
        "title.agents" => pick(lang, "AskHuman Agents", "AskHuman Agent 状态"),
        "title.interject" => pick(lang, "Message to Agent", "给 Agent 发消息"),
        "title.todos" => pick(lang, "AskHuman Todos", "AskHuman 待办"),
        "title.forkTask" => pick(lang, "Fork Agent Session", "Fork Agent 会话"),
        "title.setup" => pick(lang, "AskHuman Setup", "AskHuman 设置向导"),

        // —— macOS 附件右键菜单 ——
        "menu.download" => pick(lang, "Download", "下载"),
        "menu.saveAs" => pick(lang, "Save As…", "存储为…"),
        "menu.open" => pick(lang, "Open", "打开"),
        "menu.openBrowser" => pick(lang, "Open in browser", "浏览器打开"),
        "menu.openOriginal" => pick(lang, "Open original file", "打开原文件"),
        "menu.openWith" => pick(lang, "Open With", "打开方式"),
        "menu.other" => pick(lang, "Other…", "其他…"),
        "menu.quickLook" => pick(lang, "Quick Look “{name}”", "快速查看「{name}」"),
        "menu.revealInFinder" => pick(lang, "Show in Finder", "在访达中显示"),
        "menu.copyFile" => pick(lang, "Copy “{name}”", "拷贝「{name}」"),
        "menu.copyPath" => pick(lang, "Copy Path", "拷贝路径"),
        "menu.appFallback" => pick(lang, "App", "应用"),

        // —— CLI 解析/分发错误 ——
        "cli.missingContent" => pick(lang, "missing question content", "缺少提问内容"),
        "cli.bareStatus" => pick(
            lang,
            "Use AskHuman daemon status, AskHuman doctor, AskHuman away status, or AskHuman dev status. To ask \"status\" literally, use AskHuman -q status.",
            "请使用 AskHuman daemon status、AskHuman doctor、AskHuman away status 或 AskHuman dev status。如要提问“status”，请用 AskHuman -q status。",
        ),
        "cli.seeAgentHelp" => pick(
            lang,
            "Run `{prog} --agent-help` to see the full asking usage.",
            "运行 `{prog} --agent-help` 查看完整的提问用法说明。",
        ),
        "cli.setupWelcome" => pick(
            lang,
            "New here? Run `{prog} setup` to connect your Agents and, optionally, remote answering (about 2 minutes).",
            "第一次使用？运行 `{prog} setup`，约 2 分钟接入 Agent（以及可选的远程回答）。",
        ),
        "cli.unknownOption" => pick(lang, "unknown option {opt}", "未知选项 {opt}"),
        "cli.unknownOptionColon" => pick(lang, "unknown option: {opt}", "未知选项: {opt}"),
        "cli.optionMissingValue" => pick(lang, "{opt} option is missing a value", "{opt} 选项缺少参数值"),
        "cli.optionBeforeQuestion" => pick(
            lang,
            "{opt} cannot appear before the first question (-q)",
            "{opt} 不能出现在第一个问题(-q)之前",
        ),
        "cli.positionalOnlyMessage" => pick(
            lang,
            "unexpected argument '{arg}': only the Message may be positional, and it must precede all options. If a value contains spaces or special characters, pass it as a single shell argument, quoting or escaping it as required.",
            "意外的参数 '{arg}'：仅 Message 可作为位置参数，且须位于所有选项之前。若某个值含空格或特殊字符，请将其作为单个 shell 参数传入，并按需正确引用或转义。",
        ),
        "cli.messageConflict" => pick(
            lang,
            "Supply the message only once using a positional <Message>, -m/--message, or --stdin",
            "位置参数 <Message>、-m/--message 和 --stdin 只能选一种，且只能指定一次",
        ),
        "cli.stdinIsTty" => pick(
            lang,
            "--stdin was given but stdin is a terminal (no piped input)",
            "指定了 --stdin，但 stdin 是终端（没有管道输入）",
        ),
        "cli.unsupportedOutputFormat" => pick(
            lang,
            "unsupported output format: {value} (use text or json)",
            "不支持的输出格式: {value}（可用 text 或 json）",
        ),
        "cli.selectOnlyNeedsOptions" => pick(
            lang,
            "--select-only requires every question to have options (-o)",
            "--select-only 要求每个问题都有选项(-o)",
        ),
        "cli.whatsNextConflict" => pick(
            lang,
            "--whats-next cannot be combined with {opt}",
            "--whats-next 不能与 {opt} 同时使用",
        ),
        "cli.handoffRequiresWhatsNext" => pick(
            lang,
            "{opt} can only be used with --whats-next",
            "{opt} 只能与 --whats-next 同时使用",
        ),
        "cli.handoffEmptyValue" => pick(
            lang,
            "{opt} must not be empty",
            "{opt} 不能为空",
        ),
        "cli.noReplyDisabled" => pick(
            lang,
            "--no-reply is disabled in settings; omit --no-reply or send a normal question",
            "--no-reply 未在设置中启用；请去掉 --no-reply 或改发普通提问",
        ),
        "note.saveReplyFailed" => pick(
            lang,
            "Cannot save note reply: {error}",
            "无法保存留言回复：{error}",
        ),
        // The key keeps the field's internal name (`async`); the option is `--no-reply`
        // (docs/specs/ask-call-shapes.md D12).
        "cli.asyncConflict" => pick(
            lang,
            "--no-reply cannot be combined with {opt}",
            "--no-reply 不能与 {opt} 同时使用",
        ),

        // —— whats-next 固定提问（spec todo-whats-next D2）——
        "whatsNext.question" => pick(lang, "What should we do next?", "接下来做什么？"),
        "whatsNext.handoffOption" => pick(lang, "Approve & Hand Off", "批准并交接新会话"),
        "whatsNext.endOption" => pick(lang, "End this turn", "结束本轮"),
        "whatsNext.handoffLaunched" => pick(
            lang,
            "Approved and handed off: a fresh session has been started in Rex ({target}). End this turn cleanly now without starting more work.",
            "已批准并交接：已在 Rex（{target}）拉起新会话。现在请干净结束本轮，不要再继续执行新工作。",
        ),
        "whatsNext.handoffFailed" => pick(
            lang,
            "Approved handoff could not launch the fresh session ({error}). Report this launch failure to the human before ending.",
            "已选择批准并交接，但拉起新会话失败（{error}）。结束前请先向用户说明失败原因。",
        ),
        // 待办选项的展示前缀（whats-next / Stop 卡共用）；发给 agent 的任务文本会剥掉它
        // （`output::strip_todo_prefix`，两种语言都尝试）。
        "whatsNext.todoPrefix" => pick(lang, "Run todo: ", "执行待办："),
        "todo.attachmentBadge" => pick(lang, "【{n} attachments】", "【{n} 个附件】"),
        "todo.mergeLine" => pick(lang, "Please work on {text}.", "请处理 {text}。"),
        // 选项类展示点超过 MAX_OPTION_TODOS 时的溢出提示（附正文尾部，第 14 轮定案）。
        "todo.moreNote" => pick(
            lang,
            "…{n} more todo(s) not listed (view or reorder in the Todos window or /todo).",
            "……还有 {n} 条待办未列出（可在待办窗口或 /todo 查看调序）。",
        ),

        // —— CLI todo 子命令（spec todo-whats-next D6）——
        "todo.added" => pick(lang, "Added todo #{n} (id: {id}): {text}", "已添加待办 #{n} (id: {id}): {text}"),
        // Auto-run todos were retired; `todo add --auto` is still accepted so old prompts keep working.
        "todo.autoRetired" => pick(
            lang,
            "Note: --auto is no longer supported (auto-run todos were removed); the todo was added as an ordinary one.",
            "提示：--auto 已不再支持（自动执行待办已下线），该待办已作为普通待办添加。",
        ),
        "todo.empty" => pick(lang, "No pending todos for this project", "本项目暂无待办"),
        "todo.listHeader" => pick(lang, "Pending todos ({project}):", "待办列表（{project}）:"),
        "todo.completed" => pick(lang, "Completed todo #{n}: {text}", "已完成待办 #{n}: {text}"),
        "todo.alreadyCompleted" => pick(lang, "Todo {id} is already completed.", "待办 {id} 已完成。"),
        "todo.completedHeader" => pick(lang, "Completed todo (id: {id})", "已完成待办（id: {id}）"),
        "todo.completedAt" => pick(lang, "Completed at {time}", "完成时间：{time}"),
        "todo.completedBy" => pick(lang, "Completed by {who}", "完成人：{who}"),
        "todo.notedCompleted" => pick(lang, "Wrote a note on completed todo {id}: {text}", "已在已完成待办 {id} 上留言：{text}"),
        "todo.notPending" => pick(
            lang,
            "todo #{n} is no longer pending (already completed or removed); run `{prog} todo list` to refresh",
            "待办 #{n} 已不在待办队列中（可能已被完成或删除）；运行 `{prog} todo list` 刷新",
        ),
        "todo.doneOneAtATime" => pick(
            lang,
            "todo done takes exactly one todo (its number or id; run it once per todo; numbers shift after each completion)",
            "todo done 一次只接受一个待办（编号或 id；每条待办单独运行一次；完成一条后编号会前移）",
        ),
        "todo.removed" => pick(lang, "Removed todo #{n}: {text}", "已删除待办 #{n}: {text}"),
        "todo.invalidIndex" => pick(
            lang,
            "invalid todo number: {n} (run `{prog} todo list` to see numbers)",
            "无效的待办编号: {n}（运行 `{prog} todo list` 查看编号）",
        ),
        "todo.cleared" => pick(lang, "Cleared {n} todo(s)", "已清空 {n} 条待办"),
        "todo.clearConfirm" => pick(
            lang,
            "Clear all {n} todo(s) of this project? [y/N] ",
            "确认清空本项目全部 {n} 条待办？[y/N] ",
        ),
        "todo.clearAborted" => pick(lang, "Aborted; nothing was cleared", "已取消，未清空"),
        "todo.missingText" => pick(lang, "todo add is missing the todo text", "todo add 缺少待办内容"),
        "todo.persistFailed" => pick(
            lang,
            "failed to save todo (could not write ~/.askhuman/state/todos.json — check permissions or Agent sandbox write access)",
            "保存待办失败（无法写入 ~/.askhuman/state/todos.json — 请检查权限或 Agent 沙箱写权限）",
        ),
        "todo.unknownSubcommand" => pick(
            lang,
            "unknown todo subcommand: {cmd} (use add / list / show / claim / release / done / note / ask-later / attach / detach / rm / clear / help)",
            "未知的 todo 子命令: {cmd}（可用 add / list / show / claim / release / done / note / ask-later / attach / detach / rm / clear / help）",
        ),
        "todo.notFound" => pick(
            lang,
            "no pending todo matches {ref} (run `{prog} todo list --ids` to see ids)",
            "没有匹配 {ref} 的待办（运行 `{prog} todo list --ids` 查看 id）",
        ),
        "todo.ambiguous" => pick(
            lang,
            "{ref} matches {n} todos ({ids}); use more characters of the id",
            "{ref} 匹配到 {n} 条待办（{ids}）；请多写几位 id",
        ),
        "todo.invalidAttachment" => pick(
            lang,
            "invalid attachment number: {n}",
            "无效的附件编号: {n}",
        ),
        "todo.attachmentNotYours" => pick(
            lang,
            "refused: {name} was not added by an agent; only the human can remove it",
            "已拒绝：{name} 不是 Agent 添加的附件，只能由人来移除",
        ),
        "todo.showOneAtATime" => pick(
            lang,
            "todo show takes exactly one todo (its number, id, or the start of its id)",
            "todo show 一次只接受一条待办（编号、id 或 id 的开头几位）",
        ),
        "todo.showHeader" => pick(lang, "Todo #{n} (id: {id})", "待办 #{n}（id: {id}）"),
        "todo.showOrigin" => pick(lang, "Origin: {agent}", "来源：{agent}"),
        "todo.showAdded" => pick(lang, "Added: {time}", "添加时间：{time}"),
        // The link an Agent pastes to mention the todo to the person (spec todo-collaboration §6).
        "todo.showRef" => pick(lang, "Ref: {ref}", "引用：{ref}"),
        "todo.showAttachments" => pick(lang, "Attachments:", "附件："),
        "todo.showNoAttachments" => pick(lang, "Attachments: none", "附件：无"),
        // Where an attachment is, so that whoever took the todo can read it (spec todo-collaboration I11).
        "todo.attachmentPath" => pick(lang, "path: {path}", "路径：{path}"),
        // Left on a todo's thread when the files sent with a question's answer could not be attached.
        "todo.answerFilesNotKept" => pick(
            lang,
            "📎 Could not attach {names}: {reason}",
            "📎 未能附上 {names}：{reason}",
        ),
        // The reasons that go in its {reason}. In English they are what Agents and logs are told; the
        // Chinese one for an unexpected failure leaves the raw English detail to the daemon log.
        "todo.attachmentTooMany" => pick(
            lang,
            "a todo can have at most {limit} attachments",
            "每条待办最多 {limit} 个附件",
        ),
        "todo.attachmentUnreadable" => pick(
            lang,
            "attachment does not exist or is not a readable regular file: {path}",
            "文件不存在，或不是可读的普通文件：{path}",
        ),
        "todo.attachmentOther" => pick(
            lang,
            "{details}",
            "处理文件时出错，详情见 AskHuman daemon logs",
        ),
        // Claims (spec todo-collaboration D3): which Agent is working on a todo.
        "todo.tagReminder" => pick(lang, "reminder for the human", "仅提醒本人"),
        "todo.tagClaimedByYou" => pick(lang, "in progress: you", "进行中：你"),
        "todo.tagClaimed" => pick(lang, "in progress: {who}", "进行中：{who}"),
        "todo.statusPending" => pick(
            lang,
            "Status: pending (nobody is working on it)",
            "状态：待办（无人在做）",
        ),
        "todo.statusReminder" => pick(
            lang,
            "Status: reminder for the human (agents may not claim or complete it)",
            "状态：仅提醒本人（Agent 不能认领或完成）",
        ),
        "todo.statusClaimedByYou" => pick(
            lang,
            "Status: in progress, claimed by you since {since} (lease until {until})",
            "状态：进行中，由你认领（{since} 起，租约至 {until}）",
        ),
        "todo.statusClaimed" => pick(
            lang,
            "Status: in progress, claimed by {who} since {since} (lease until {until})",
            "状态：进行中，由 {who} 认领（{since} 起，租约至 {until}）",
        ),
        "todo.claimed" => pick(
            lang,
            "Claimed todo #{n}: {text} (lease until {until}; it renews whenever you update the todo or call AskHuman)",
            "已认领待办 #{n}: {text}（租约至 {until}；你更新这条待办或调用 AskHuman 时会续期）",
        ),
        "todo.claimRenewed" => pick(
            lang,
            "Todo #{n} is already yours: {text} (lease now until {until})",
            "待办 #{n} 本就由你认领: {text}（租约已续至 {until}）",
        ),
        "todo.released" => pick(
            lang,
            "Released todo #{n}: {text} (back in the queue)",
            "已释放待办 #{n}: {text}（已回到队列）",
        ),
        "todo.releaseNothing" => pick(
            lang,
            "Todo #{n} was not claimed, so there was nothing to release: {text}",
            "待办 #{n} 当前无人认领，无需释放: {text}",
        ),
        "todo.claimOneAtATime" => pick(
            lang,
            "todo claim takes exactly one todo (its number, id, or the start of its id)",
            "todo claim 一次只接受一条待办（编号、id 或 id 的开头几位）",
        ),
        "todo.releaseOneAtATime" => pick(
            lang,
            "todo release takes exactly one todo (its number, id, or the start of its id)",
            "todo release 一次只接受一条待办（编号、id 或 id 的开头几位）",
        ),
        // Threads (spec todo-collaboration D4, D5, D17): notes, questions left for the person.
        "todo.tagWaiting" => pick(lang, "waiting for a reply", "等待人类回复"),
        // Only a pending todo the person wrote back on after an Agent's last note, and only to an Agent.
        "todo.tagReplied" => pick(
            lang,
            "the human replied after the last Agent note: `todo show` reads the thread",
            "人类在上一条 Agent 留言之后回复了：用 `todo show` 查看讨论",
        ),
        "todo.statusWaiting" => pick(
            lang,
            "Status: waiting for the human's reply since {since} to \"{question}\" (it cannot be worked on until they answer)",
            "状态：等待人类回复（{since} 起，问题：「{question}」；回答之前不能继续）",
        ),
        "todo.showThread" => pick(lang, "Thread ({n} item(s)):", "讨论（{n} 条）："),
        "todo.noted" => pick(
            lang,
            "Wrote a note on todo #{n}: {text}",
            "已在待办 #{n} 的讨论里留言: {text}",
        ),
        "todo.asked" => pick(
            lang,
            "Left your question on todo #{n}: {text} (it now waits for the human's reply; carry on with other work)",
            "已在待办 #{n} 上留下问题: {text}（这条待办现在等人回复；你先去做别的）",
        ),
        "todo.noteUsage" => pick(
            lang,
            "usage: todo note <todo> [-f <file>]... <text>",
            "用法：todo note <待办> [-f <文件>]... <文字>",
        ),
        "todo.askLaterUsage" => pick(
            lang,
            "usage: todo ask-later <todo> -q <question> [-o <option>]... [-o! <recommended option>]...",
            "用法：todo ask-later <待办> -q <问题> [-o <选项>]... [-o! <推荐选项>]...",
        ),

        // —— 文件附件解析错误 ——
        "cli.fileNotFound" => pick(lang, "file not found or inaccessible: {path}", "文件不存在或无法访问: {path}"),
        "cli.notAFile" => pick(lang, "not a file: {path}", "不是文件: {path}"),
        "cli.oversizedIosAttachment" => pick(
            lang,
            "Warning: {name} ({size} MiB) exceeds the mobile app limit of {limit} MiB and can only be viewed on desktop.",
            "警告：{name}（{size} MiB）超过手机 App 的 {limit} MiB 限制，仅可在桌面端查看。",
        ),

        // —— 图片落盘错误 ——
        "cli.createImageDirFailed" => pick(lang, "failed to create image directory: {path}", "创建图片目录失败: {path}"),
        "cli.writeImageFailed" => pick(lang, "failed to write image: {path}", "写入图片失败: {path}"),
        "cli.imageDecodeFailed" => pick(lang, "failed to decode image base64", "图片 base64 解码失败"),

        // —— 运行/渠道可用性（stderr，含自带前缀的整行）——
        "app.popupUnavailableFellBack" => pick(
            lang,
            "Local popup unavailable: {reason}; using messaging channel instead",
            "本地弹窗不可用：{reason}；已改用消息渠道",
        ),
        "app.popupUnavailableNoChannel" => pick(
            lang,
            "Local popup unavailable: {reason}, and no messaging channel is configured",
            "本地弹窗不可用：{reason}，且未配置可用的消息渠道",
        ),
        "app.popupDisabledNoChannel" => pick(
            lang,
            "Local popup is disabled, and no messaging channel is configured",
            "本地弹窗已禁用，且未配置可用的消息渠道",
        ),
        "app.noChannel" => pick(lang, "no available channel — {reason}", "无可用的通信 Channel — {reason}"),
        "app.popupStartFailedFellBack" => pick(
            lang,
            "Local popup failed to start: {e}; using messaging channel instead",
            "本地弹窗启动失败：{e}；已改用消息渠道",
        ),
        "app.popupStartFailedNoChannel" => pick(
            lang,
            "Local popup failed to start: {e}, and no messaging channel is configured",
            "本地弹窗启动失败：{e}，且未配置可用的消息渠道",
        ),
        "app.runtimeCreateFailed" => pick(lang, "failed to create runtime: {e}", "无法创建运行时: {e}"),
        "app.telegramInvalid" => pick(lang, "invalid Telegram config: {e}", "Telegram 配置无效: {e}"),
        "app.dingtalkInvalid" => pick(lang, "invalid DingTalk config: {e}", "钉钉配置无效: {e}"),
        "app.feishuInvalid" => pick(lang, "invalid Feishu config: {e}", "飞书配置无效: {e}"),
        "app.slackInvalid" => pick(lang, "invalid Slack config: {e}", "Slack 配置无效: {e}"),
        "app.sessionEndedNoResult" => pick(
            lang,
            "messaging session ended without a result",
            "消息渠道会话结束但未获得结果",
        ),
        "app.settingsLaunchFailed" => pick(lang, "failed to launch settings: {e}", "无法启动设置界面: {e}"),
        "app.historyLaunchFailed" => pick(lang, "failed to launch history window: {e}", "无法启动历史窗口: {e}"),
        "app.todosLaunchFailed" => pick(lang, "failed to launch todos window: {e}", "无法启动待办窗口: {e}"),
        "app.agentsLaunchFailed" => pick(lang, "failed to launch agents window: {e}", "无法启动 Agent 状态窗口: {e}"),
        // —— 远程渠道（Telegram / 钉钉）发给用户的文案 ——
        // 来源头部：默认来源 "the Loop"（human-in-the-loop 固定短语）经 source_header() 强制英文；
        // 自定义来源按界面语言本地化（故此处中文照常给出译文）。
        "channel.questionFrom" => pick(lang, "Question from {source}", "来自 {source} 的提问"),
        "channel.messageFrom" => pick(lang, "Message from {source}", "来自 {source} 的消息"),
        "channel.noteCaption" => pick(lang, "Note · no reply needed", "留言 · 无需回复"),
        "channel.messageTitle" => pick(lang, "Message", "消息"),
        "channel.questionTitle" => pick(lang, "Question", "提问"),
        "channel.questionIndexed" => pick(lang, "Question {i}/{n}", "问题 {i}/{n}"),
        // 推荐选项的显示文本前缀（尾随空格即与原文的分隔；提交值不含前缀）。
        "channel.recommendedPrefix" => pick(lang, "[👍Recommended] ", "【👍推荐】 "),
        // Slack 原生选项 description 推荐文案（控件内展示，无括号）。
        "channel.slackRecommended" => pick(lang, "👍 Recommended", "👍 推荐"),
        // 飞书选项 checker 的推荐前缀：lark_md 绿色含括号（checker text 用 lark_md）。
        "channel.feishuRecommendedPrefix" => pick(
            lang,
            "<font color='green'>[👍Recommended]</font> ",
            "<font color='green'>【👍推荐】</font> ",
        ),
        // Todo markers replace the legacy text prefix only in rich-text-capable channels.
        "channel.feishuTodoPrefix" => pick(
            lang,
            "<font color='orange'>【TODO】</font> ",
            "<font color='orange'>【TODO】</font> ",
        ),
        // 钉钉选项 md 的推荐徽标文案（card.rs 用 h5 字号 + 绿色 font 包裹，含括号）。
        "channel.dingtalkRecommended" => pick(lang, "[👍Recommended]", "【👍推荐】"),
        "channel.dingtalkTodo" => pick(lang, "【TODO】", "【TODO】"),
        "channel.tgSendButton" => pick(lang, "↑ Submit", "↑ 提交"),
        // 抢答收尾：赢家端名称 + 卡片终态状态行。
        "channel.sourcePopup" => pick(lang, "Desktop popup", "桌面弹窗"),
        "channel.sourceTelegram" => pick(lang, "Telegram", "Telegram"),
        "channel.sourceDingTalk" => pick(lang, "DingTalk", "钉钉"),
        "channel.sourceFeishu" => pick(lang, "Feishu", "飞书"),
        "channel.sourceSlack" => pick(lang, "Slack", "Slack"),
        "channel.sourceIos" => pick(lang, "Mobile App (iOS / Android)", "手机 App（iOS / Android）"),
        // Cancel source: the caller (CLI/terminal cancelled the request).
        "channel.sourceCaller" => pick(lang, "Caller", "调用方"),
        // Every delivery surface went away before anyone answered (popup helper died, IM
        // connection closed / question undeliverable). Not a cancel: the CLI exits 3 with this.
        "channel.noSurfaceLeft" => pick(
            lang,
            "no channel can deliver this question anymore ({reason}); nobody answered it. Check `AskHuman doctor`, then ask again.",
            "已没有任何渠道能送达此提问（{reason}），尚无人作答。请检查 `AskHuman doctor` 后重新提问。",
        ),
        "channel.tgReplied" => pick(lang, "✅ Replied", "✅ 已回复"),
        "channel.tgAnsweredVia" => pick(lang, "✅ Answered via {source}", "✅ 已在{source}回答"),
        // Telegram cancelled terminal state (uses an emoji prefix like other tg states).
        "channel.tgCancelled" => pick(lang, "🚫 Cancelled", "🚫 已取消"),
        "channel.tgCancelledBy" => pick(lang, "🚫 Cancelled by {source}", "🚫 已被{source}取消"),
        // 钉钉卡片终态文案（绑定模板变量 submit_status）。卡片自带样式，文案不加 emoji 前缀。
        "channel.ddSubmitted" => pick(lang, "Submitted", "已提交"),
        "channel.ddAnsweredVia" => pick(lang, "Answered via {source}", "已在{source}回答"),
        // Cancelled terminal state (card carries its own style, no emoji prefix).
        "channel.ddCancelled" => pick(lang, "Cancelled", "已取消"),
        "channel.ddCancelledBy" => pick(lang, "Cancelled by {source}", "已被{source}取消"),
        "channel.tgActionHint" => pick(
            lang,
            "💬 To add more, just send text messages here. Anything you send after this card (before tapping Submit) will be included.",
            "💬 需要补充可直接在这里发文字消息。本卡片发出后、点击「提交」前你发送的文字都会一并提交。",
        ),
        // Strict (select-only) hints: free text is ignored, only the buttons count.
        "channel.tgActionHintSelectSingle" => pick(
            lang,
            "👇 Pick one option, then tap Submit.",
            "👇 请选择一个选项后点击「提交」。",
        ),
        "channel.tgActionHintSelectMulti" => pick(
            lang,
            "👇 Pick one or more options, then tap Submit.",
            "👇 请选择一个或多个选项后点击「提交」。",
        ),
        "channel.tgSelectRequired" => pick(
            lang,
            "Please pick an option first.",
            "请先选择一个选项。",
        ),
        "channel.fileSendFailed" => pick(lang, "⚠️ Failed to send file: {name}", "⚠️ 文件发送失败：{name}"),
        // Telegram question title (fallback when there's no source header), consistent with DingTalk/Feishu.
        "channel.tgTitleFallback" => pick(lang, "Question", "提问"),
        "channel.ddTitleFallback" => pick(lang, "Question", "提问"),
        "channel.ddHintFree" => pick(
            lang,
            "👉 Just reply with text; you can also send images / files",
            "👉 直接回复文字即可；也可发送图片 / 文件",
        ),
        "channel.ddHintOptions" => pick(
            lang,
            "👉 Reply with the option number(s) (comma-separated for multiple, e.g. 1,3), or just type your reply; you can also send images / files",
            "👉 回复编号选择（多选用逗号，如 1,3），或直接输入文字；也可发送图片 / 文件",
        ),
        "channel.cardSendButton" => pick(lang, "Send", "发送"),

        // —— 渠道本地诊断（stderr，含 warn/err 前缀由调用方拼接）——
        "channel.tgConfigInvalidSkip" => pick(
            lang,
            "invalid Telegram config, skipping this channel: {e}",
            "Telegram 配置无效，已跳过该 Channel: {e}",
        ),
        "channel.tgQuestionSendFailed" => pick(
            lang,
            "failed to send Telegram question (HTML and plain text both rejected); dropping this channel for the request",
            "Telegram 提问发送失败（HTML 与纯文本均被拒绝），本次提问不再使用该渠道",
        ),
        "channel.ddConfigInvalidSkip" => pick(
            lang,
            "invalid DingTalk config, skipping this channel: {e}",
            "钉钉配置无效，已跳过该 Channel: {e}",
        ),
        "channel.fileSendFailedLog" => pick(lang, "failed to send file: {path}: {e}", "文件发送失败: {path}: {e}"),
        "channel.ddMessageSendFailed" => pick(lang, "failed to send DingTalk Message: {e}", "钉钉 Message 发送失败: {e}"),
        "channel.ddFileSendFailedLog" => pick(lang, "failed to send DingTalk file: {path}: {e}", "钉钉文件发送失败: {path}: {e}"),
        "channel.ddQuestionSendFailed" => pick(lang, "failed to send DingTalk question: {e}", "钉钉提问发送失败: {e}"),
        "channel.ddCardDeliverFailed" => pick(lang, "failed to deliver DingTalk card, falling back to text: {e}", "钉钉互动卡片投放失败，回退纯文本: {e}"),
        "channel.ddImageDownloadFailed" => pick(lang, "failed to download DingTalk image: {e}", "钉钉图片下载失败: {e}"),
        "channel.ddFileDownloadFailed" => pick(lang, "failed to download DingTalk file: {e}", "钉钉文件下载失败: {e}"),

        // —— 飞书渠道：发给用户的文案 + 本地诊断 ——
        // 卡片终态文案（PATCH 卡片 / toast）。卡片自带样式，文案不加 emoji 前缀。
        "channel.fsSubmitted" => pick(lang, "Submitted", "已提交"),
        "channel.fsAnsweredVia" => pick(lang, "Answered via {source}", "已在{source}回答"),
        // Cancelled terminal state (card carries its own style, no emoji prefix).
        "channel.fsCancelled" => pick(lang, "Cancelled", "已取消"),
        "channel.fsCancelledBy" => pick(lang, "Cancelled by {source}", "已被{source}取消"),
        "channel.fsTitleFallback" => pick(lang, "Question", "提问"),
        // 卡片表单：输入框占位 + 提交按钮文案。
        "channel.fsInputPlaceholder" => pick(lang, "Add a note (optional)", "补充说明（可选）"),
        // 终态卡上补充文字的小标题（引用块之上）。
        "channel.fsNoteLabel" => pick(lang, "My note:", "我的补充："),
        "channel.fsSubmitButton" => pick(lang, "Submit", "提交"),
        "channel.fsConfigInvalidSkip" => pick(
            lang,
            "invalid Feishu config, skipping this channel: {e}",
            "飞书配置无效，已跳过该 Channel: {e}",
        ),
        "channel.fsMessageSendFailed" => pick(lang, "failed to send Feishu Message: {e}", "飞书 Message 发送失败: {e}"),
        "channel.fsFileSendFailedLog" => pick(lang, "failed to send Feishu file: {path}: {e}", "飞书文件发送失败: {path}: {e}"),
        "channel.fsQuestionSendFailed" => pick(lang, "failed to send Feishu question: {e}", "飞书提问发送失败: {e}"),
        "channel.fsCardDeliverFailed" => pick(lang, "failed to deliver Feishu card, falling back to text: {e}", "飞书互动卡片投放失败，回退纯文本: {e}"),
        "channel.fsImageDownloadFailed" => pick(lang, "failed to download Feishu image: {e}", "飞书图片下载失败: {e}"),
        "channel.fsFileDownloadFailed" => pick(lang, "failed to download Feishu file: {e}", "飞书文件下载失败: {e}"),

        // —— IM 会话期自动激活：入站回执 / 命令 / 状态文本 ——
        // 激活确认（发 here、或普通消息触发切换时回执；用语中性，无论是否真的切换都贴切）。
        "autoChannel.activated" => pick(
            lang,
            "Questions will now be sent to this channel.",
            "后续提问将发送到此渠道。",
        ),
        // 补推在途后缀（仅当补推了 N(>0) 条在途未答问题时追加到激活回执后）。
        "autoChannel.pending" => pick(lang, " ({n} pending question(s) delivered)", "（已补推 {n} 条待答问题）"),
        // /away、/back receipts ({back} = the channel's own spelling of the /back command).
        "autoChannel.awayOn" => pick(
            lang,
            "☾ Away mode is on. Agent questions now get an automatic \"the user is away\" reply, and an Agent that is truly stuck can still reach you. Send {back} to end it.",
            "☾ 离开模式已开启。Agent 的提问会收到「用户已离开」的自动回复；确实卡住的 Agent 仍然可以联系到你。发送 {back} 结束。",
        ),
        "autoChannel.awayNote" => pick(lang, "\nNote for the Agents: {note}", "\n给 Agent 的备注：{note}"),
        "autoChannel.awayOff" => pick(
            lang,
            "Away mode is off. Agents ask you as usual again.",
            "离开模式已关闭，Agent 将照常向你提问。",
        ),
        "autoChannel.awayWasOff" => pick(
            lang,
            "Away mode was not on.",
            "离开模式本来就没有开启。",
        ),
        // 反激活提示（活跃槽切到别处时发给旧渠道；{target} = 新渠道展示名，如「弹窗」「钉钉」）。
        "autoChannel.deactivated" => pick(
            lang,
            "Questions have moved to {target} and will no longer be sent here. Send any message to switch back.",
            "后续提问已切换到「{target}」，将不在此发送。发送任何消息即可切回此渠道。",
        ),
        // /status 文本分组标题。
        "autoChannel.statusWorking" => pick(lang, "Working", "工作中"),
        "autoChannel.statusIdle" => pick(lang, "Idle", "空闲"),
        // /status 单行占位（标题 / 项目缺失时）。
        "autoChannel.noTitle" => pick(lang, "(untitled)", "（未命名）"),
        "autoChannel.noProject" => pick(lang, "unknown project", "未知项目"),
        // /status empty state points to lifecycle on the Agent's own settings page.
        "autoChannel.statusEmpty" => pick(
            lang,
            "No working or idle Agents right now.\n(Agent status relies on Lifecycle Tracking; check the relevant Agent's page under Settings → Agents.)",
            "当前没有工作中或空闲的 Agent。\n（Agent 状态依赖生命周期追踪；请在「设置 → Agents」中对应的 Agent 页面检查。）",
        ),
        // /status <编号> 详情：未找到该编号。`{p}` 为渠道命令前缀（Slack 用 `!`，其余 `/`）。
        "autoChannel.statusDetailNotFound" => pick(
            lang,
            "No Agent numbered {id}. Send {p}status to see the list.",
            "没有编号 {id} 的 Agent。发送 {p}status 查看列表。",
        ),
        // /status <编号> 详情：解析不到当前活动。
        "autoChannel.statusNoActivity" => pick(lang, "(no activity yet)", "（暂无可解析的活动）"),
        "autoChannel.activityHeading" => pick(lang, "Latest activity", "最近动态"),
        // /status <编号> 详情头部的状态词（单行用，区别于分组标题）。
        "autoChannel.stateWorking" => pick(lang, "working", "工作中"),
        "autoChannel.stateIdle" => pick(lang, "idle", "空闲"),
        "autoChannel.stateEnded" => pick(lang, "ended", "已结束"),
        // 当前活动里的工具类别词（仅归一化常见工具：读/写/运行命令）。
        "autoChannel.activityRun" => pick(lang, "Run", "运行命令"),
        "autoChannel.activityRead" => pick(lang, "Read", "读取文件"),
        "autoChannel.activityWrite" => pick(lang, "Edit", "写入文件"),

        // —— /msg messaging (stable seq from /status). ——
        // Usage hint when the target number is omitted or invalid.
        "autoChannel.msgUsage" => pick(
            lang,
            "Usage: {p}msg <n> <text> — send a message to Agent n (delivered directly when supported, otherwise queued for its next tool call); {p}msg <n> — show pending; {p}msg-clear <n> — revoke.",
            "用法：{p}msg <编号> <内容> — 给该 Agent 发消息（支持直连时直接送达或唤醒，否则排队到下次工具调用）；{p}msg <编号> — 查看待送达；{p}msg-clear <编号> — 撤回。",
        ),
        // 追加成功回执（{n} = 当前待送达条数）。
        "autoChannel.msgQueued" => pick(
            lang,
            "Queued — {n} message(s) pending delivery to this Agent.",
            "已排队，该 Agent 共 {n} 条待送达。",
        ),
        "autoChannel.msgTerminalSent" => pick(
            lang,
            "Sent to the agent via terminal.",
            "已通过终端发送给 Agent。",
        ),
        "autoChannel.msgNativeQueued" => pick(
            lang,
            "The message is queued by the agent.",
            "消息已加入 Agent 的队列。",
        ),
        "autoChannel.msgDeliveredNow" => pick(
            lang,
            "Delivered to the Agent.",
            "已送达给 Agent。",
        ),
        // /msg <编号> 回显头（{n} = 条数；正文换行接在后面）。
        "autoChannel.msgEchoHeader" => pick(
            lang,
            "Pending for this Agent ({n}):",
            "该 Agent 待送达插话（{n} 条）：",
        ),
        // 无待送达（回显 / 撤回时）。
        "autoChannel.msgNone" => pick(
            lang,
            "No pending message for this Agent.",
            "该 Agent 暂无待送达插话。",
        ),
        // 撤回成功。
        "autoChannel.msgCleared" => pick(
            lang,
            "Pending message revoked.",
            "已撤回待送达插话。",
        ),
        // 排队插话被 agent 真正消费（下一次工具调用）后回推来源渠道的「已阅读」回执（{id}=编号）。
        "autoChannel.msgReadReceipt" => pick(
            lang,
            "✅ Your message to [{id}] was read by the Agent.",
            "✅ 你发给 [{id}] 的插话已被 Agent 阅读。",
        ),
        // —— `/msg` 一次性消息输入卡（spec im-msg-compose-card）。——
        "msgCard.title" => pick(
            lang,
            "Message [{id}] {agent}",
            "给 [{id}] {agent} 发送消息",
        ),
        "msgCard.recoveredTitle" => pick(lang, "Send message", "发送消息"),
        "msgCard.target" => pick(lang, "Target", "目标"),
        "msgCard.pendingNone" => pick(lang, "No message is pending.", "暂无待送达消息。"),
        "msgCard.pendingCount" => pick(
            lang,
            "{n} message(s) pending:",
            "待送达 {n} 条：",
        ),
        "msgCard.previewOmitted" => pick(
            lang,
            "… {n} character(s) not shown …",
            "… 还有 {n} 字未显示 …",
        ),
        "msgCard.inputLabel" => pick(lang, "Message", "消息"),
        "msgCard.inputPlaceholder" => pick(
            lang,
            "Enter the message to send to the Agent (up to 3000 characters)",
            "输入要发送给 Agent 的消息（最多 3000 字）",
        ),
        "msgCard.send" => pick(lang, "Send", "发送"),
        "msgCard.inputRequired" => pick(lang, "Enter a message before sending.", "请输入消息后再发送。"),
        "msgCard.inputTooLong" => pick(
            lang,
            "The message is too long (maximum {n} characters).",
            "消息过长（最多 {n} 字）。",
        ),
        "msgCard.expired" => pick(
            lang,
            "This message card has expired; nothing was sent. Send {p}msg again.",
            "消息卡已过期，未发送。请重新发送 {p}msg。",
        ),
        "msgCard.openFailed" => pick(
            lang,
            "Could not open the message card. Use {p}msg {id} <text> instead.",
            "无法打开消息卡，请改用 {p}msg {id} <内容>。",
        ),

        // —— Dynamic guidance / /help (spec im-help-rich-text). ——
        // Content strings are markup-free. Channel renderers own lists, code, emphasis, and color.
        "autoChannel.helpTitle" => pick(
            lang,
            "AskHuman is running",
            "AskHuman 正在运行",
        ),
        "autoChannel.helpIntro" => pick(
            lang,
            "Use a command below, or send the phrase at the end of an item.",
            "可使用下列命令，或直接发送每项末尾的短语。",
        ),
        "autoChannel.helpGroupAgent" => pick(lang, "Agent management", "Agent 管理"),
        "autoChannel.helpGroupCode" => pick(lang, "Code and records", "代码与记录"),
        "autoChannel.helpGroupTodo" => pick(lang, "Project todos", "项目待办"),
        "autoChannel.helpGroupChannel" => pick(lang, "Channel and help", "渠道与帮助"),
        "autoChannel.helpDescStatus" => pick(
            lang,
            "List Agents; add a number to view current activity",
            "列出 Agent；指定编号查看当前活动",
        ),
        "autoChannel.helpDescNew" => pick(
            lang,
            "Create a new Agent task on your device",
            "在设备上创建新的 Agent 任务",
        ),
        "autoChannel.helpDescFork" => pick(
            lang,
            "Fork a working or idle Agent session",
            "从工作中或空闲的 Agent 会话分叉",
        ),
        "autoChannel.helpPhraseFork" => pick(lang, "fork", "分叉会话"),
        "autoChannel.helpDescWatch" => pick(
            lang,
            "Follow an Agent with a live status card",
            "关注 Agent 的实时状态",
        ),
        "autoChannel.helpDescUnwatch" => pick(
            lang,
            "Stop following one or all Agents",
            "取消一个或全部关注",
        ),
        "autoChannel.helpDescMsg" => pick(
            lang,
            "Send a message to an Agent (or queue for its next tool call)",
            "给 Agent 发消息（支持直连或唤醒，否则排队插话）",
        ),
        "autoChannel.helpDescMsgClear" => pick(
            lang,
            "Discard the Agent's queued message",
            "撤回该 Agent 待送达的插话",
        ),
        "autoChannel.helpDescYolo" => pick(
            lang,
            "View or turn off Codex YOLO sessions",
            "查看或关闭 Codex YOLO 会话",
        ),
        "autoChannel.helpDescAway" => pick(
            lang,
            "Turn on away mode: Agent questions get an automatic reply",
            "开启离开模式：Agent 的提问会收到自动回复",
        ),
        "autoChannel.helpDescBack" => pick(
            lang,
            "Turn away mode off; Agents ask you again",
            "关闭离开模式，Agent 恢复向你提问",
        ),
        "autoChannel.helpDescDiff" => pick(
            lang,
            "Export unstaged changes as an attachment",
            "导出未暂存变更（附件）",
        ),
        "autoChannel.helpDescStage" => pick(
            lang,
            "Confirm, then stage unstaged changes",
            "确认后暂存未暂存改动",
        ),
        "autoChannel.helpDescTranscript" => pick(
            lang,
            "Export the full session transcript",
            "导出完整会话记录（附件）",
        ),
        "autoChannel.helpDescTodo" => pick(
            lang,
            "Choose a project to view or add todos",
            "选择项目查看待办或新增一条",
        ),
        "autoChannel.helpDescTodoRm" => pick(
            lang,
            "Choose a project and delete todos",
            "选择项目并删除待办",
        ),
        "autoChannel.helpDescHere" => pick(
            lang,
            "Route future questions to this channel",
            "将后续提问切换到此渠道",
        ),
        "autoChannel.helpDescHelp" => pick(lang, "Show this help", "显示这份帮助"),
        "autoChannel.helpPhraseStatus" => pick(lang, "status", "状态"),
        "autoChannel.helpPhraseNew" => pick(lang, "new", "新任务"),
        "autoChannel.helpPhraseWatch" => pick(lang, "watch", "关注"),
        "autoChannel.helpPhraseUnwatch" => pick(lang, "unwatch", "取消关注"),
        "autoChannel.helpPhraseMsg" => pick(lang, "message", "插话"),
        "autoChannel.helpPhraseYolo" => pick(lang, "yolo", "YOLO"),
        "autoChannel.helpPhraseDiff" => pick(lang, "diff", "查看变更"),
        "autoChannel.helpPhraseStage" => pick(lang, "stage", "暂存"),
        "autoChannel.helpPhraseTranscript" => pick(lang, "transcript", "导出会话"),
        "autoChannel.helpPhraseTodo" => pick(lang, "todo", "待办"),
        "autoChannel.helpPhraseTodoRm" => pick(lang, "delete todo", "删待办"),
        "autoChannel.helpPhraseHere" => pick(lang, "here", "这里"),
        "autoChannel.helpPhraseHelp" => pick(lang, "help", "帮助"),
        "autoChannel.helpPhraseHint" => pick(
            lang,
            "Say 「{phrase}」",
            "直接说「{phrase}」",
        ),
        // 有在途提问时的作答指引。
        "autoChannel.helpAnswering" => pick(
            lang,
            "There is a question waiting: choose options or type in the card, then tap Submit. You can also send images/files to attach them to your answer.",
            "当前有待回答的提问：在卡片中选择或输入后点击「提交」；也可直接发送图片/文件补充到你的回答。",
        ),
        // 无在途提问时。
        "autoChannel.helpNoQuestion" => pick(lang, "No question is in progress right now.", "当前暂无进行中的提问。"),
        // 自动激活开时的切槽提示。
        "autoChannel.helpSwitchHint" => pick(
            lang,
            "Tip: send any text to route questions to this channel.",
            "提示：发送任意文字即可将提问切换到此渠道接收。",
        ),

        // —— 作答内容被接受的即时确认（spec R2）：仅内容确实被接受进答案时由渠道会话发送。 ——
        "autoChannel.ackImageCard" => pick(
            lang,
            "✅ Got it — this image will be attached to your answer. Tap Submit on the card to finish.",
            "✅ 已收到，将把该图片加入你的回答；请在卡片上点击「提交」完成。",
        ),
        "autoChannel.ackFileCard" => pick(
            lang,
            "✅ Got it — this file will be attached to your answer. Tap Submit on the card to finish.",
            "✅ 已收到，将把该文件加入你的回答；请在卡片上点击「提交」完成。",
        ),
        "autoChannel.ackTextCard" => pick(
            lang,
            "✅ Got it — this text will be added to your answer. Tap Submit on the card to finish.",
            "✅ 已收到，将把该内容加入你的回答；请在卡片上点击「提交」完成。",
        ),
        "autoChannel.ackImageFallback" => pick(
            lang,
            "✅ Got it — this image will be used as your answer.",
            "✅ 已收到，将把该图片作为你的回答。",
        ),
        "autoChannel.ackFileFallback" => pick(
            lang,
            "✅ Got it — this file will be used as your answer.",
            "✅ 已收到，将把该文件作为你的回答。",
        ),
        "autoChannel.ackTextFallback" => pick(
            lang,
            "✅ Got it — recorded as your answer.",
            "✅ 已收到，将作为你的回答。",
        ),

        // —— 自动识别 ID 成功回执（spec R5）：只报字段名、不回显 ID。{field} 由调用方填本地化字段名。 ——
        "autoChannel.detectAck" => pick(
            lang,
            "✅ Detected — {field} has been filled in automatically.",
            "✅ 识别成功，已自动填入{field}。",
        ),
        "autoChannel.detectFieldUserId" => pick(lang, "User ID", "用户 ID"),
        "autoChannel.detectFieldOpenId" => pick(lang, "OpenID", "用户 OpenID"),

        // —— /watch 实时关注（spec docs/specs/im-watch.md；四渠道全支持）——
        // 渠道门控：理论上已无渠道触发（四渠道全支持），保留兜底未来新渠道。
        "watch.unsupported" => pick(
            lang,
            "Live watch is available on Feishu, Telegram, Slack and DingTalk.",
            "「实时关注」支持飞书、Telegram、Slack、钉钉渠道。",
        ),
        // 关注上限。`{p}` 为渠道命令前缀（Slack 用 `!`，其余 `/`）。
        "watch.limit" => pick(
            lang,
            "Watch limit reached ({n}). Send {p}unwatch <n> to stop one first.",
            "关注数已达上限（{n} 个）。请先 {p}unwatch <编号> 取消部分关注。",
        ),
        // /watch 无参：agent 列表（同 /status）+ 选择提示 + 已关注段标题。
        "watch.pickHint" => pick(
            lang,
            "Send {p}watch <n> to follow one with a live status card.",
            "发送 {p}watch <编号> 即可用一张实时状态卡关注该 Agent。",
        ),
        "watch.pickHintWorkingOnly" => pick(
            lang,
            "Send {p}watch <n> to follow a working Agent with a live status card.",
            "发送 {p}watch <编号> 可关注一个工作中的 Agent，获取实时状态卡片。",
        ),
        "watch.listTitle" => pick(lang, "Watching:", "正在关注："),
        // /unwatch：确认与提示。
        "watch.unwatchDone" => pick(lang, "Stopped watching [{id}].", "已取消关注 [{id}]。"),
        "watch.unwatchAllDone" => pick(lang, "Stopped watching all ({n}).", "已取消全部关注（{n} 个）。"),
        "watch.unwatchNone" => pick(lang, "Not watching any Agent.", "当前没有关注任何 Agent。"),
        "watch.unwatchWhich" => pick(
            lang,
            "Watching more than one Agent — send {p}unwatch <n> to pick one, or {p}unwatch all:",
            "正在关注多个 Agent，请用 {p}unwatch <编号> 指定，或 {p}unwatch all 全部取消：",
        ),
        "watch.notWatching" => pick(
            lang,
            "Not watching Agent [{id}]. Send {p}watch to list current watches.",
            "没有关注编号为 {id} 的 Agent。发送 {p}watch 查看当前关注。",
        ),
        // 发卡失败（飞书配置/网络问题）。
        "watch.sendFailed" => pick(lang, "Failed to send the watch card: {e}", "发送关注卡片失败：{e}"),
        // 卡片：样式化头部（{id} 编号、{agent} 家族名、{project} 项目名）。
        "watch.cardHeader" => pick(lang, "Watching [{id}] {agent} — {project}", "实时关注 [{id}] {agent} — {project}"),
        // Cumulative active time across turns; true Idle intervals are excluded.
        "watch.statsActiveElapsed" => pick(lang, "worked {t} total", "累计工作 {t}"),
        // TODO 摘要（`/status` 尾行 / watch 卡折叠面板标题；agent 未用 todo 功能不显示）。
        // 「TODO」不翻译（用户定案）。
        "watch.todoSummary" => pick(
            lang,
            "📋 TODO {done}/{total} · now: {current}",
            "📋 TODO {done}/{total} · 当前：{current}",
        ),
        "watch.todoSummaryBare" => pick(lang, "📋 TODO {done}/{total}", "📋 TODO {done}/{total}"),
        // 足迹时间线「省略 N 步」标注（文字与展示的 ≤3 步之间还有更早调用时）。
        "watch.stepsOmitted" => pick(lang, "… {n} earlier steps omitted", "… 已省略 {n} 步"),
        // 卡片状态行（emoji 编码四态；waiting 覆盖 working）。
        "watch.stateWorking" => pick(lang, "🟢 Working", "🟢 工作中"),
        "watch.stateIdle" => pick(lang, "⚪ Idle", "⚪ 空闲"),
        "watch.stateWaiting" => pick(lang, "🙋 Waiting for your answer", "🙋 正在等待你的回答"),
        "watch.stateEnded" => pick(lang, "⏹ Ended", "⏹ 已结束"),
        // 卡片底部更新时刻（{time} 本地绝对时刻）。
        "watch.updatedAt" => pick(lang, "Updated {time}", "最后更新 {time}"),
        // 卡片按钮。
        "watch.btnUnwatch" => pick(lang, "Unwatch", "取消关注"),
        "watch.btnRefresh" => pick(lang, "Refresh", "立即刷新"),
        "watch.forkedFrom" => pick(lang, "forked from {id}", "从 {id} 分叉"),
        // 终态按钮（禁用）。
        "watch.btnEnded" => pick(lang, "Ended · auto-unwatched", "已结束 · 已自动取消关注"),
        "watch.btnCancelled" => pick(lang, "Unwatched", "已取消关注"),
        "watch.btnReplaced" => pick(lang, "Replaced by a newer card", "已由新卡片接替"),
        "watch.btnMoved" => pick(lang, "Moved to the latest card ⬇", "已移至最新卡片 ⬇"),
        "watch.btnIdle" => pick(lang, "Idle · auto-unwatched", "已空闲 · 已自动取消关注"),
        "watch.btnAutoStopped" => {
            pick(lang, "Auto-stopped (switched to {to})", "已切换到 {to} · 自动结束关注")
        }
        // 可重新关注（可点击，非 disabled）。
        "watch.btnRewatch" => {
            pick(lang, "Switched to {to} · Click to re-watch", "已切换到 {to} · 点击重新关注")
        }
        "watch.btnRewatchCancelled" => {
            pick(lang, "Unwatched · Click to re-watch", "已取消关注 · 点击重新关注")
        }
        // 已完成重新关注（disabled）。
        "watch.btnRewatched" => pick(lang, "⬇ Re-watched in new card", "⬇ 已在新卡片重新关注"),

        // —— 通用「单选卡」（spec docs/specs/im-select-card.md）——
        // 卡片标题（按命令种类）。
        "select.titleWatch" => pick(
            lang,
            "Pick an Agent to watch (one tap starts):",
            "选择要实时关注的 Agent（点击即开始）：",
        ),
        "select.titleStatus" => pick(lang, "Pick an Agent to view:", "选择要查看的 Agent："),
        "select.titleUnwatch" => pick(lang, "Pick an Agent to unwatch:", "选择要取消关注的 Agent："),
        // `/msg` 无编号选择卡标题（发送插话；仅列工作中·非 grok）。
        "select.titleMsg" => pick(
            lang,
            "Pick an Agent to message:",
            "选择要发送消息的 Agent：",
        ),
        // 每行触发按钮文案（按动作种类）。
        "select.btnWatch" => pick(lang, "Watch", "关注"),
        "select.btnFork" => pick(lang, "Fork", "分叉"),
        "select.titleFork" => pick(lang, "Choose a session to fork", "选择要分叉的会话"),
        "select.btnStatus" => pick(lang, "View", "查看"),
        "select.btnUnwatch" => pick(lang, "Unwatch", "取消"),
        "select.btnMsg" => pick(lang, "Send", "发送"),
        "select.btnDiff" => pick(lang, "Diff", "差异"),
        "select.btnStage" => pick(lang, "Stage", "暂存"),
        "select.btnTranscript" => pick(lang, "Transcript", "会话"),
        "select.btnChoose" => pick(lang, "Choose", "选择"),
        "select.btnTodo" => pick(lang, "Todos", "待办"),
        "select.btnTodoRmEntry" => pick(lang, "Delete", "删除"),
        "select.titleDiff" => pick(
            lang,
            "Pick an Agent for unstaged diff:",
            "选择要查看未暂存 diff 的 Agent：",
        ),
        "select.titleStage" => pick(
            lang,
            "Pick an Agent to stage changes:",
            "选择要暂存改动的 Agent：",
        ),
        "select.titleTranscript" => pick(
            lang,
            "Pick an Agent for full transcript:",
            "选择要导出完整会话的 Agent：",
        ),
        // —— /todo · /todo-rm（spec todo-whats-next D8）——
        "select.titleTodo" => pick(
            lang,
            "Pick a project to open its todos:",
            "选择要查看待办的项目：",
        ),
        "select.titleTodoRm" => pick(
            lang,
            "Pick a project to delete its todos:",
            "选择要删除待办的项目：",
        ),
        "select.titleTodoRmEntries" => pick(
            lang,
            "Todos of \"{project}\" (tap Delete to remove):",
            "「{project}」的待办（点击「删除」即移除）：",
        ),
        "select.todoRmAllDoneCard" => pick(
            lang,
            "All todos in this project are gone.",
            "本项目待办已全部删除/清空。",
        ),
        "select.todoRmDeleted" => pick(lang, "Deleted: {text}", "已删除：{text}"),
        // —— /yolo（spec codex-permission-remember D53）——
        "select.titleYolo" => pick(
            lang,
            "Sessions with YOLO mode on (tap to end YOLO mode):",
            "开启 YOLO 模式的会话（点击「关闭」即结束 YOLO）：",
        ),
        "select.btnYoloOff" => pick(lang, "Turn off", "关闭"),
        "select.yoloNone" => pick(
            lang,
            "No session has YOLO mode on.",
            "当前没有开启 YOLO 模式的会话。",
        ),
        "select.yoloOffDone" => pick(
            lang,
            "YOLO mode turned off: {name}",
            "已关闭 YOLO 模式：{name}",
        ),
        "select.yoloOffGone" => pick(
            lang,
            "YOLO mode was already off for this session.",
            "该会话的 YOLO 模式已不在开启状态。",
        ),
        "select.yoloOffHint" => pick(
            lang,
            "Send {p}yolo off [n] to turn it off anytime.",
            "发送 {p}yolo off [编号] 可随时关闭。",
        ),
        // 管理卡 / 直达追加的文本回执。
        "todoIm.added" => pick(
            lang,
            "Added to \"{project}\" todos ({n} pending).",
            "已加入「{project}」待办（现有 {n} 条）。",
        ),
        "todoIm.listTitle" => pick(lang, "Todos of \"{project}\"", "「{project}」的待办"),
        "todoIm.empty" => pick(lang, "(no pending todos)", "（暂无待办）"),
        // What is said beside a todo besides its text: the same words as the desktop window's row tags.
        "todoIm.statusWrap" => pick(lang, " ({tags})", "（{tags}）"),
        "todoIm.statusReminder" => pick(lang, "Reminder only", "仅提醒我"),
        "todoIm.statusClaimed" => pick(lang, "In progress · {agent}", "进行中 · {agent}"),
        "todoIm.statusWaiting" => pick(lang, "Waiting for you", "等你回复"),
        "todoIm.addHint" => pick(
            lang,
            "Add: send {p}todo <text> and choose this project; delete: {p}todo-rm.",
            "新增：发送 {p}todo <内容> 后选择本项目；删除：发送 {p}todo-rm。",
        ),
        // 卡片自带输入框（飞书/钉钉）时正文只提示删除入口。
        "todoIm.rmHint" => pick(
            lang,
            "Delete: send {p}todo-rm and choose this project.",
            "删除：发送 {p}todo-rm 后选择本项目。",
        ),
        "todoIm.cardInputPlaceholder" => pick(
            lang,
            "Type a new todo and submit to add",
            "输入新待办，提交即新增",
        ),
        "todoIm.cardAddButton" => pick(lang, "Add todo", "新增待办"),
        "todoIm.noAgents" => pick(
            lang,
            "No live Agent sessions; cannot locate a project. Todos can still be managed via the popup, tray window, or `AskHuman todo`.",
            "当前没有存活的 Agent 会话，无法定位项目。仍可在弹窗、托盘待办窗口或 `AskHuman todo` 命令中管理待办。",
        ),
        "todoIm.noProjects" => pick(
            lang,
            "No projects are available from live Agents, recent workspaces, or saved todos.",
            "没有可选项目（活跃 Agent、最近工作目录和已有待办中均未找到）。",
        ),
        "todoIm.projectPickerFailed" => pick(
            lang,
            "Failed to send the project picker. Please try again.",
            "项目选择卡发送失败，请重试。",
        ),
        "todoIm.projectTodoBadge" => pick(lang, "· {n} todo(s)", "· {n} 条待办"),
        "todoIm.projectPicked" => pick(
            lang,
            "Selected project: {project}",
            "已选择项目：{project}",
        ),
        "todoIm.addFailed" => pick(lang, "Failed to add the todo.", "新增待办失败。"),
        "todoIm.notFound" => pick(
            lang,
            "No Agent with number {n}. Send {p}status to list.",
            "没有编号为 {n} 的 Agent。发送 {p}status 查看列表。",
        ),
        "todoIm.noProject" => pick(
            lang,
            "That Agent has no working directory; cannot locate its project.",
            "该 Agent 没有工作目录，无法定位项目。",
        ),
        "todoIm.rmEmpty" => pick(
            lang,
            "No pending todos in \"{project}\".",
            "「{project}」当前没有待办。",
        ),
        "todoIm.usage" => pick(
            lang,
            "Usage: {p}todo [text] — choose a project to open its todo card, or add the supplied text after choosing.",
            "用法：{p}todo [内容]——选择项目打开待办卡；带内容时选择后直接新增。",
        ),
        "select.diffDoneCard" => pick(lang, "Diff sent for [{id}]", "已发送 [{id}] 的 diff"),
        "select.stageOpenedCard" => pick(
            lang,
            "Confirm card opened for [{id}]",
            "已为 [{id}] 打开暂存确认",
        ),
        "select.transcriptDoneCard" => pick(
            lang,
            "Transcript sent for [{id}]",
            "已发送 [{id}] 的会话记录",
        ),
        // 选项徽标：已在本渠道关注中（`/watch` 卡；点它＝换新卡）。前后空格由渲染器按需拼接。
        "select.watchingBadge" => pick(lang, "· watching", "· 关注中"),
        // —— Confirm 卡（/stage）——
        "confirm.stageTitle" => pick(lang, "Stage changes · {project}", "暂存改动 · {project}"),
        "confirm.stageIntro" => pick(
            lang,
            "About to `git add -A` **{n}** path(s):",
            "即将对 **{n}** 个路径执行 `git add -A`：",
        ),
        "confirm.stageMore" => pick(lang, "…and {n} more", "…另有 {n} 个"),
        "confirm.btnConfirm" => pick(lang, "Confirm stage", "确认暂存"),
        "confirm.btnCancel" => pick(lang, "Cancel", "取消"),
        "confirm.stageDone" => pick(lang, "Staged {n} path(s).", "已暂存 {n} 个路径。"),
        "confirm.stageCancelled" => pick(lang, "Staging cancelled.", "已取消暂存。"),
        "confirm.stageChanged" => pick(
            lang,
            "Working tree changed since the confirm card — run /stage again.",
            "工作区已变化，请重新发送 /stage。",
        ),
        "confirm.stageFailed" => pick(lang, "git add failed: {err}", "git add 失败：{err}"),
        // —— /diff · /stage · /transcript 文本 ——
        "export.notFound" => pick(
            lang,
            "No Agent with number {n}. Send {p}status to list.",
            "没有编号为 {n} 的 Agent。发送 {p}status 查看列表。",
        ),
        "export.noCwd" => pick(lang, "This Agent has no working directory.", "该 Agent 没有工作目录。"),
        "export.notGit" => pick(
            lang,
            "Not a git repository (no .git above {path}).",
            "不是 git 仓库（{path} 之上没有 .git）。",
        ),
        "export.noUnstaged" => pick(lang, "No unstaged changes.", "没有未暂存的改动。"),
        "export.diffSummary" => pick(
            lang,
            "[{n}] {kind} · {project} · unstaged diff · {files} file(s)",
            "[{n}] {kind} · {project} · 未暂存 diff · {files} 个文件",
        ),
        "export.transcriptSummary" => pick(
            lang,
            "[{n}] {kind} · {project} · transcript",
            "[{n}] {kind} · {project} · 会话记录",
        ),
        "export.noTranscript" => pick(
            lang,
            "Could not find transcript for this Agent session.",
            "找不到该 Agent 会话的会话记录文件。",
        ),
        "export.sendFailed" => pick(lang, "Failed to send file: {err}", "发送文件失败：{err}"),
        // 选项超上限截断说明（{n} = 实际展示数）。
        "select.truncated" => pick(lang, "(showing first {n})", "（仅列前 {n} 个）"),
        // graceful 关停时活动卡片的定格文案（第 15 轮定案：daemon 台账不持久化，
        // 退出前主动去掉按钮并留提示，避免重启后旧卡静默无响应）。
        "select.expiredCard" => pick(
            lang,
            "This card has expired (service restarted). Send the command again.",
            "卡片已失效（服务已重启），请重新发送命令。",
        ),
        // `/unwatch` 单选卡取到 0 个后定格文案。
        "select.unwatchAllDoneCard" => pick(lang, "All unwatched.", "已全部取消关注。"),
        // 钉钉 `/watch` 单选卡点选后定格文案（{id} = 所选 agent 展示编号）：钉钉不能就地变身，
        // 单选卡定格为「已选择 [n]」、另发一张新的实时 watch 卡。
        "select.pickedCard" => pick(lang, "Selected [{id}]", "已选择 [{id}]"),
        // `/msg` 选择卡点「发送」后定格（{id} = 展示编号；{note} = 送达/排队回执）。
        "select.msgSubmittingCard" => pick(lang, "Submitting to [{id}]…", "正在提交给 [{id}]…"),
        "select.msgSentCard" => pick(lang, "Sent to [{id}] · {note}", "已发送给 [{id}] · {note}"),
        // The message channel became unavailable before submission.
        "select.msgTargetGone" => pick(
            lang,
            "This session’s message channel is unavailable. Nothing was sent.",
            "该会话的消息通道当前不可用，未发送。",
        ),
        // IM submission and unavailable-target feedback.
        "autoChannel.msgSubmitting" => pick(lang, "Submitting message…", "正在提交消息…"),
        "select.msgNoWorking" => pick(
            lang,
            "No sessions with an available message channel right now.",
            "当前没有消息通道可用的会话。",
        ),
        // An explicitly selected session has no available message channel.
        "select.msgNoWorkingTarget" => pick(
            lang,
            "This session’s message channel is unavailable.",
            "该会话的消息通道当前不可用。",
        ),

        // —— Slack 渠道：发给用户的文案 + 本地诊断 ——
        // 静态终态卡片状态行（无 emoji 前缀，与飞书/钉钉一致）。
        "channel.slSubmitted" => pick(lang, "Submitted", "已提交"),
        "channel.slAnsweredVia" => pick(lang, "Answered via {source}", "已在{source}回答"),
        "channel.slCancelled" => pick(lang, "Cancelled", "已取消"),
        "channel.slCancelledBy" => pick(lang, "Cancelled by {source}", "已被{source}取消"),
        "channel.slTitleFallback" => pick(lang, "Question", "提问"),
        // 卡片表单标签 / 占位 / 按钮。
        "channel.slOptionsLabel" => pick(lang, "Options", "选项"),
        "channel.slInputLabel" => pick(lang, "Note", "补充说明"),
        "channel.slInputPlaceholder" => pick(lang, "Add a note (optional)", "补充说明（可选）"),
        "channel.slSubmitButton" => pick(lang, "Submit", "提交"),
        "channel.slConfigInvalidSkip" => pick(
            lang,
            "invalid Slack config, skipping this channel: {e}",
            "Slack 配置无效，已跳过该 Channel: {e}",
        ),
        "channel.slMessageSendFailed" => pick(lang, "failed to send Slack Message: {e}", "Slack Message 发送失败: {e}"),
        "channel.slFileSendFailedLog" => pick(lang, "failed to send Slack file: {path}: {e}", "Slack 文件发送失败: {path}: {e}"),
        "channel.slQuestionSendFailed" => pick(lang, "failed to send Slack question: {e}", "Slack 提问发送失败: {e}"),
        "channel.slCardDeliverFailed" => pick(lang, "failed to deliver Slack card, falling back to text: {e}", "Slack 互动卡片投放失败，回退纯文本: {e}"),
        "channel.slFileDownloadFailed" => pick(lang, "failed to download Slack file: {e}", "Slack 文件下载失败: {e}"),

        // —— 设置页「弹出测试窗口」示例内容 ——
        "test.message" => pick(
            lang,
            "Use these test questions to preview how the question window looks and moves.",
            "通过以下测试提问预览提问窗口的外观和动效。",
        ),
        "test.questionAppearance" => pick(lang, "How does the window look?", "窗口外观如何？"),
        "test.optionGood" => pick(lang, "Looks good", "很好"),
        "test.optionAdjust" => pick(lang, "Needs tweaks", "再调整"),
        "test.questionAnimation" => pick(lang, "Do the transitions feel smooth?", "窗口动效是否流畅？"),
        "test.optionSmooth" => pick(lang, "Smooth", "流畅"),
        "test.optionLaggy" => pick(lang, "A little laggy", "有些卡顿"),
        "test.questionSuggestions" => pick(lang, "Any other suggestions?", "还有其他建议吗？"),

        // —— IPC 命令直接返回的 GUI 文案（commands.rs）——
        "preview.diffLimit" => pick(lang, "This diff exceeds the preview limit (2 MiB, 20,000 lines, or 16 KiB per line). No content is displayed. Open the original attachment to review it.", "此 diff 超出预览限制（2 MiB、20,000 行或单行 16 KiB），未展示内容。请打开原始附件查看。"),
        "preview.diffEncoding" => pick(lang, "This attachment is not UTF-8 text or contains binary data. Open the original attachment to review it.", "此附件不是 UTF-8 文本或包含二进制数据，请打开原始附件查看。"),
        "preview.diffReadFailed" => pick(lang, "Could not read this attachment. Check whether the original file is still available.", "无法读取此附件，请检查原始文件是否仍然可用。"),
        "preview.diffPlain" => pick(lang, "Content without a supported, complete unified diff hunk is shown as plain text; no line numbers are inferred for it.", "不属于受支持的完整 unified diff 变更块的内容按原文展示，不推测行号。"),
        "cmd.invalidAttachmentIndex" => pick(lang, "Invalid attachment index", "无效的附件索引"),
        "cmd.readFileFailed" => pick(lang, "Failed to read file: {e}", "读取文件失败：{e}"),
        "cmd.fileIconUnsupported" => pick(
            lang,
            "Getting a file icon is not supported on this platform",
            "当前平台不支持获取文件图标",
        ),
        "cmd.openFailed" => pick(lang, "Failed to open: {e}", "打开失败：{e}"),
        "cmd.locateExeFailed" => pick(lang, "Failed to locate the program path: {e}", "无法定位程序路径：{e}"),
        "cmd.hookInstalled" => pick(lang, "Cursor Hook installed", "已安装 Cursor Hook"),
        "cmd.hookRemoved" => pick(lang, "Cursor Hook removed", "已移除 Cursor Hook"),
        "cmd.ruleInstalled" => pick(lang, "Rule written", "已写入规则文件"),
        "cmd.ruleRemoved" => pick(lang, "Rule removed", "已从规则文件移除"),
        "cmd.codexProtocolInstalled" => pick(
            lang,
            "Protocol installed (delivered by the Codex SessionStart hook)",
            "已安装协议（由 Codex SessionStart Hook 交付）",
        ),
        "cmd.codexProtocolUnsupported" => pick(
            lang,
            "This Codex version ({version}) does not support protocol injection; Codex {minimum} or newer is required",
            "该版本不支持协议注入（Codex {version}），需要 Codex {minimum} 或更高版本",
        ),
        "cmd.codexProtocolNotTrusted" => pick(
            lang,
            "Codex did not accept the AskHuman SessionStart hook, so nothing was changed",
            "Codex 未接受 AskHuman 的 SessionStart Hook，未做任何改动",
        ),
        "cmd.skillInstalled" => pick(lang, "Skill written", "已写入 skill 文件"),
        "cmd.skillRemoved" => pick(lang, "Skill removed", "已移除 skill 文件"),
        "cmd.unknownAgent" => pick(lang, "Unknown Agent", "未知的 Agent"),
        "cmd.unknownMode" => pick(lang, "Unknown mode", "未知的模式"),
        "cmd.unknownArtifact" => pick(lang, "Unknown artifact", "未知的产物"),
        "cmd.lifecycleInstalled" => pick(lang, "Lifecycle tracking enabled", "已开启生命周期追踪"),
        "cmd.lifecycleRemoved" => pick(lang, "Lifecycle tracking disabled", "已关闭生命周期追踪"),
        "cmd.mcpConfigInstalled" => pick(lang, "MCP config written", "已写入 MCP 配置"),
        "cmd.mcpConfigRemoved" => pick(lang, "MCP config removed", "已移除 MCP 配置"),

        // —— Telegram 测试连接（commands.telegram_test / test_connection）——
        "cmd.tgTestRemote" => pick(
            lang,
            "🤖 AskHuman test message\n\nThis is a test message — your Telegram Bot is configured correctly!",
            "🤖 AskHuman 测试消息\n\n这是一条测试消息，表示 Telegram Bot 配置成功！",
        ),
        "cmd.tgTestSent" => pick(
            lang,
            "Test message sent! Your Telegram Bot is configured correctly.",
            "测试消息发送成功！Telegram Bot 配置正确。",
        ),

        // —— iOS channel (commands.ios_*) ——
        "cmd.iosFillBroker" => pick(
            lang,
            "Fill in the broker host and username first",
            "请先填写 Broker 主机和用户名",
        ),
        "cmd.iosBadUser" => pick(
            lang,
            "The username may only contain letters and digits",
            "用户名只能包含字母和数字",
        ),
        "cmd.iosDirectNoApns" => pick(
            lang,
            "The relay answered in {ms} ms but has no APNs key for push notifications.",
            "中继在 {ms} ms 内响应，但未配置 APNs 密钥，无法发送推送。",
        ),
        "cmd.iosDirectRelayFailed" => pick(
            lang,
            "Push relay check failed ({error}).",
            "推送中继检查失败（{error}）。",
        ),
        "cmd.iosDirectInvalid" => pick(
            lang,
            "Enter a host name or IP without a scheme, port, path or spaces.",
            "请填写主机名或 IP，不含协议、端口、路径或空格。",
        ),
        "cmd.iosDirectFailed" => pick(
            lang,
            "Direct TCP bind failed ({error}).",
            "直连 TCP 端口绑定失败（{error}）。",
        ),
        "cmd.iosDirectNoHosts" => pick(
            lang,
            "No local address detected. Set a fixed host or connect to a LAN.",
            "未检测到本地地址，请设置固定主机或连接局域网。",
        ),
        "cmd.iosDirectOk" => pick(
            lang,
            "Direct TCP port {port} (requested {target}) · {hosts} · Bonjour {bonjour}.",
            "直连 TCP 端口 {port}（首选 {target}） · {hosts} · Bonjour {bonjour}。",
        ),
        "cmd.iosDirectAvailable" => pick(
            lang,
            "available",
            "可用",
        ),
        "cmd.iosDirectUnavailable" => pick(
            lang,
            "unavailable",
            "不可用",
        ),
        "cmd.iosTestOk" => pick(
            lang,
            "Connected via {via} ({ms} ms). The broker accepted the credentials and routed a test message.",
            "已通过 {via} 连通（{ms} ms）。Broker 已接受凭据并成功转发测试消息。",
        ),
        "cmd.iosWarningLabel" => pick(lang, "Warning:", "警告："),
        "cmd.iosProbeRejected" => pick(
            lang,
            "The broker rejected the credentials ({reason}).",
            "Broker 拒绝了凭据（{reason}）。",
        ),
        "cmd.iosProbeNoEcho" => pick(
            lang,
            "Connected via {via}, but a test message did not come back: check the broker's access rules for topics under ah/<username>/.",
            "已通过 {via} 连接，但未收到测试消息的回传：请检查 Broker 的访问规则是否放行 ah/<用户名>/ 下的话题。",
        ),
        "cmd.iosProbeTimedOut" => pick(
            lang,
            "Timed out waiting for the broker.",
            "等待 Broker 响应超时。",
        ),
        "cmd.iosProbeTimedOutWith" => pick(
            lang,
            "Timed out waiting for the broker ({error}).",
            "等待 Broker 响应超时（{error}）。",
        ),
        "cmd.iosProbeFailed" => pick(
            lang,
            "The test could not run: {reason}.",
            "测试未能进行：{reason}。",
        ),
        "cmd.iosIsolationLeak" => pick(
            lang,
            "The broker let this account publish to and read from a topic outside its own (ah/<username>/…). Anyone with an account on this broker could read or disturb other accounts' topics; message contents stay end-to-end encrypted. Limit each account to ah/<username>/# in the broker's access rules.",
            "Broker 允许该账号在其自有话题（ah/<用户名>/…）之外发布和订阅。该 Broker 上的任何账号都可能读取或干扰其他账号的话题；消息内容仍为端到端加密。请在 Broker 的访问规则中将每个账号限制在 ah/<用户名>/# 之内。",
        ),
        "cmd.iosRelayOk" => pick(
            lang,
            "The relay answered in {ms} ms and can send pushes.",
            "中继在 {ms} ms 内响应，可以发送推送。",
        ),
        "cmd.iosRelayNone" => pick(
            lang,
            "No relay is configured for APNs or FCM. Android background MQTT works without a relay.",
            "未配置 APNs 或 FCM 推送中继。Android 后台直连 MQTT 无需中继。",
        ),
        "cmd.iosRelayNoApns" => pick(
            lang,
            "The broker works. The relay answered in {ms} ms. APNs is not configured.",
            "Broker 正常。中继在 {ms} ms 内响应，未配置 APNs。",
        ),
        "cmd.iosRelayFailed" => pick(
            lang,
            "The broker works, but the relay check failed: {error}",
            "Broker 正常，但中继检查失败：{error}",
        ),

        // —— 钉钉测试连接 / 自动识别（commands.dingtalk_test / dingtalk_detect_*）——
        "cmd.fillUserId" => pick(
            lang,
            "Please fill in UserId first (use “Auto-detect” to get it)",
            "请先填写 UserId（可点击「自动识别」获取）",
        ),
        "cmd.ddTestRemote" => pick(
            lang,
            "✅ AskHuman DingTalk connection test succeeded",
            "✅ AskHuman 钉钉连接测试成功",
        ),
        "cmd.ddTestSent" => pick(
            lang,
            "A test message was sent to your direct chat — please check DingTalk",
            "已向你的单聊发送一条测试消息，请在钉钉查收",
        ),
        "cmd.fillClientIdSecret" => pick(
            lang,
            "Please fill in ClientId and ClientSecret first",
            "请先填写 ClientId 和 ClientSecret",
        ),
        "cmd.detectCodeInvalid" => pick(lang, "Invalid detect code, please retry", "识别码无效，请重试"),
        "cmd.detectTimeout" => pick(
            lang,
            "Timed out after 120s without a matching detect code, please retry",
            "等待超时（120 秒）未收到匹配的识别码，请重试",
        ),
        "cmd.streamDisconnected" => pick(lang, "Stream disconnected, please retry", "Stream 连接断开，请重试"),
        "cmd.detectCancelled" => pick(lang, "Auto-detect cancelled", "已取消自动识别"),

        // —— 飞书测试连接 / open_id 自动识别（commands.feishu_test / feishu_detect_*）——
        "cmd.fillOpenId" => pick(
            lang,
            "Please fill in Open ID first (use “Auto-detect” to get it)",
            "请先填写 Open ID（可点击「自动识别」获取）",
        ),
        "cmd.fsTestRemote" => pick(
            lang,
            "✅ AskHuman Feishu connection test succeeded",
            "✅ AskHuman 飞书连接测试成功",
        ),
        "cmd.fsTestSent" => pick(
            lang,
            "A test message was sent to your direct chat — please check Feishu",
            "已向你的单聊发送一条测试消息，请在飞书查收",
        ),
        "cmd.fillAppIdSecret" => pick(
            lang,
            "Please fill in AppId and AppSecret first",
            "请先填写 AppId 和 AppSecret",
        ),

        // —— Slack 测试连接 / userId 自动识别（commands.slack_test / slack_detect_*）——
        "cmd.slTestRemote" => pick(
            lang,
            "✅ AskHuman Slack connection test succeeded",
            "✅ AskHuman Slack 连接测试成功",
        ),
        "cmd.slTestSent" => pick(
            lang,
            "A test message was sent to your direct message — please check Slack",
            "已向你的单聊发送一条测试消息，请在 Slack 查收",
        ),
        "cmd.fillSlackTokens" => pick(
            lang,
            "Please fill in Bot Token and App Token first",
            "请先填写 Bot Token 和 App Token",
        ),

        // —— 菜单栏 / 托盘（GUI 宿主，spec D7）——
        // 状态区（只读）。
        "tray.running" => pick(lang, "Background service v{v} · Up {d}", "后台服务 v{v} · 已运行 {d}"),
        "tray.stopped" => pick(lang, "Background service stopped", "后台服务已停止"),
        "tray.draining" => pick(lang, "Finishing in-flight requests…", "正在完成在途请求…"),
        "tray.pendingQuestions" => pick(lang, "{n} pending question(s)", "{n} 个待答"),
        "tray.pendingUntitled" => pick(lang, "(no preview)", "（无预览）"),
        "tray.imConnections" => pick(lang, "Channels: {list}", "渠道：{list}"),
        // Channel fault warning row (R7): clickable; opens that channel's settings page.
        "tray.channelIssue" => pick(lang, "⚠ {ch} issue ({t})", "⚠ {ch}异常（{t}）"),
        "tray.integrationUpdateOne" => pick(
            lang,
            "💡 {agent} integration needs an update",
            "💡 {agent} 集成需更新",
        ),
        "tray.integrationUpdateMany" => pick(
            lang,
            "💡 {count} Agent integrations need updates",
            "💡 {count} 个 Agent 集成需更新",
        ),
        "tray.integrationUpdatesTooltip" => pick(
            lang,
            "Agent integrations need updates",
            "Agent 集成需更新",
        ),
        "tray.justNow" => pick(lang, "just now", "刚刚"),
        "tray.minutesAgo" => pick(lang, "{n} min ago", "{n} 分钟前"),
        "tray.hoursAgo" => pick(lang, "{n} h ago", "{n} 小时前"),
        "tray.updateTargetFallback" => pick(lang, "New version", "新版本"),
        "tray.updatePendingWaiting" => pick(
            lang,
            "↑ {v} installed — updating automatically, keeping {n} pending request(s)",
            "↑ {v} 已安装 — 将自动更新，保留 {n} 个待答问题",
        ),
        "tray.updatePendingRestarting" => pick(
            lang,
            "↑ {v} installed — restarting the background service…",
            "↑ {v} 已安装 — 后台服务正在重启…",
        ),
        "tray.updatePendingSwitching" => pick(
            lang,
            "↑ {v} installed — waiting for the background service to restart…",
            "↑ {v} 已安装 — 正在等待后台服务重启…",
        ),
        "tray.updatePendingNextStart" => pick(
            lang,
            "↑ {v} installed — the updated background service starts on next use",
            "↑ {v} 已安装 — 下次使用时启动新版后台服务",
        ),
        // 操作区。
        "tray.openSetup" => pick(lang, "Setup Guide…", "设置向导…"),
        "tray.openSettings" => pick(lang, "Settings", "设置"),
        "tray.openHistory" => pick(lang, "History", "历史记录"),
        "tray.openTodos" => pick(lang, "Todos", "待办"),
        "tray.newTask" => pick(lang, "New Agent Task", "新建 Agent 任务"),
        "tray.openAgents" => pick(lang, "Open Agent Status Window", "打开 Agent 状态窗口"),
        // Agent 子菜单（spec agent-interject D7）：标签即忙闲概览。
        "tray.agentOverview" => pick(
            lang,
            "{w} working · {i} idle",
            "工作中 {w} · 空闲 {i}",
        ),
        "tray.agentOpenConsole" => pick(lang, "View in Console", "在控制台查看"),
        "tray.agentFork" => pick(lang, "Fork session", "Fork 会话"),
        "tray.agentSendMessage" => pick(lang, "Send Message…", "发送消息…"),
        "tray.agentSendMessagePending" => pick(
            lang,
            "Send Message… (queued)",
            "发送消息…（有待送达）",
        ),
        "tray.agentNoLongerWorking" => pick(
            lang,
            "This Agent is no longer working or available. No message was sent.",
            "该 Agent 已不在工作中或暂时不可用，未发送消息。",
        ),
        "tray.agentCannotMessage" => pick(
            lang,
            "This session cannot accept messages right now. No message was sent.",
            "该会话当前无法发送消息，未发送。",
        ),
        "tray.agentFocusTerminal" => pick(lang, "Focus Terminal", "聚焦终端"),
        "tray.rexRemoteControlRequired" => pick(
            lang,
            "Could not switch to the exact Rex tab because Remote Control is off. Turn on Remote Control in Rex Settings -> General.",
            "无法切换到 Rex 的指定标签页：请在 Rex 设置 → General 中开启「Remote Control」。",
        ),
        // Agent 子菜单「添加待办」：打开待办窗口并预选该 agent 的项目、聚焦新增输入框。
        "tray.agentAddTodo" => pick(lang, "Add Todo…", "添加待办…"),
        "tray.agentAskNow" => pick(lang, "Ask Me Now", "要求提问"),
        // Global and paired Mac actions share a submenu. Session switches stay with their Agent.
        "tray.awayMode" => pick(lang, "Away & Pause", "离开与暂停"),
        "tray.localAway" => pick(lang, "Turn On Away Mode (Auto-Reply)", "开启离开模式（自动回复）"),
        "tray.pause" => pick(lang, "Pause AskHuman (Reply in Chat)", "暂停接管（在原对话中回复）"),
        "tray.paused" => pick(lang, "AskHuman Paused on This Device", "本机已暂停接管"),
        "tray.pauseStatus" => pick(lang, "Paused · {d}", "暂停接管 · {d}"),
        "tray.peerPaused" => pick(lang, "{name} · AskHuman paused", "{name} · 已暂停接管"),
        "tray.resume" => pick(lang, "Resume AskHuman on This Device", "恢复本机接管"),
        "tray.switchAway" => pick(lang, "Switch to Away Mode…", "改为离开模式…"),
        "tray.switchPause" => pick(lang, "Switch to Pause…", "改为暂停接管…"),
        "tray.confirmAway" => pick(lang, "Resume AskHuman on this device and automatically reply to ordinary questions?", "恢复本机接管并开启离开模式？普通提问将自动回复。"),
        "tray.confirmPause" => pick(lang, "End away mode on this device and answer new questions in the original chat?", "结束本机离开模式并暂停接管？新问题将留在原对话中。"),
        "tray.awayAvailable" => pick(lang, "Turn On Away Mode (Online, Excluding Paused)", "开启离开模式（未暂停的在线设备）"),
        "tray.awayActive" => pick(lang, "☾ Away Mode On", "☾ 离开模式已开启"),
        "tray.awayStart" => pick(lang, "Turn On Away Mode", "开启离开模式"),
        "tray.awayEnd" => pick(lang, "End Away Mode", "结束离开模式"),
        "tray.awayAllStart" => pick(
            lang,
            "Turn On Away Mode (All online devices)",
            "开启离开模式（全部在线设备）",
        ),
        // The way out names what it reaches once another Mac is away too, e.g. "(This Mac + Studio)".
        "tray.awayEndScoped" => pick(lang, "End Away Mode ({scope})", "结束离开模式（{scope}）"),
        "tray.awayThisMac" => pick(lang, "This device", "本机"),
        "tray.awayManyMacs" => pick(lang, "{n} devices", "{n} 台设备"),
        // Status rows of the other Macs that are away, and the dialog for the ones that were not reached.
        "tray.awayMacStatus" => pick(
            lang,
            "☾ {name} · away mode on · {d}",
            "☾ {name} · 离开模式开启中 · {d}",
        ),
        "tray.awayMacOffline" => pick(
            lang,
            "☾ {name} (offline) · away mode still on · {d}",
            "☾ {name}（离线）· 仍在离开模式 · {d}",
        ),
        "tray.awayUnreached" => pick(lang, "{name} (offline)", "{name}（离线）"),
        "tray.awayPartial" => pick(
            lang,
            "Could not change away mode on {list}",
            "无法更改 {list} 的离开模式",
        ),
        "tray.macsMenu" => pick(lang, "Linked devices ({online}/{total})", "关联设备（{online}/{total}）"),
        "tray.macOnline" => pick(lang, "● {name}", "● {name}"),
        "tray.macPaused" => pick(lang, "⏸ {name} (Paused)", "⏸ {name}（已暂停弹窗）"),
        "tray.macOffline" => pick(lang, "○ {name} (Offline)", "○ {name}（离线）"),
        "tray.macPauseReceiving" => pick(lang, "Pause Remote Popups", "暂停接收弹窗"),
        "tray.macResumeReceiving" => pick(lang, "Resume Remote Popups", "恢复接收弹窗"),
        "tray.macPauseAll" => pick(lang, "Pause Popups from All Devices", "暂停接收全部设备的弹窗"),
        "tray.macResumeAll" => pick(lang, "Resume Popups from All Devices", "恢复接收全部设备的弹窗"),
        "tray.awayStatus" => pick(lang, "☾ Away mode on · {d}", "☾ 离开模式开启中 · {d}"),
        "tray.awayTooltip" => pick(lang, "Away mode on", "离开模式开启中"),
        "tray.awayForNow" => pick(lang, "just now", "刚刚开启"),
        "tray.awayForM" => pick(lang, "for {m} min", "已 {m} 分"),
        "tray.awayForHM" => pick(lang, "for {h} h {m} min", "已 {h} 小时 {m} 分"),
        "tray.agentAway" => pick(lang, "Away Mode (This Session)", "离开模式（此会话）"),
        "tray.agentMute" => pick(
            lang,
            "Stop Using AskHuman (This Session)",
            "不再使用 AskHuman（此会话）",
        ),
        "tray.checkUpdate" => pick(lang, "Check for Updates", "检查更新"),
        "tray.checkingUpdate" => pick(lang, "Checking for updates…", "正在检查更新…"),
        "tray.updateCurrent" => pick(lang, "AskHuman is up to date", "AskHuman 已是最新版"),
        "tray.updateFound" => pick(lang, "Update found: v{v}", "已检查到新版本 v{v}"),
        "tray.checkUpdateFailed" => pick(
            lang,
            "⚠ Update check failed: {e}",
            "⚠ 检查更新失败：{e}",
        ),
        "tray.applyUpdate" => pick(
            lang,
            "Update to v{v} (keeps your answers)",
            "更新到 v{v}（保留当前作答）",
        ),
        "tray.prepareManualUpdate" => pick(
            lang,
            "Prepare manual update to v{v}…",
            "准备手动更新至 v{v}…",
        ),
        "tray.viewUpdate" => pick(lang, "View update v{v}…", "查看更新 v{v}…"),
        "tray.applyingUpdate" => pick(lang, "Updating AskHuman…", "正在更新 AskHuman…"),
        "tray.applyUpdateFailed" => pick(
            lang,
            "⚠ Update failed: {e}",
            "⚠ 更新失败：{e}",
        ),
        "tray.reloadPopup" => pick(
            lang,
            "Reload Popup Window (Keep Drafts)",
            "重新加载弹窗（保留草稿）",
        ),
        "tray.reloadPopupFailed" => pick(
            lang,
            "Could not reload the popup window: {e}",
            "无法重新加载弹窗：{e}",
        ),
        // 盘上二进制已换新但窗口开着（自动换新被挡）时的宿主重启项（B2）。
        "tray.restartHost" => pick(
            lang,
            "Restart Menu Bar App to Finish Update",
            "重启菜单栏应用以完成更新",
        ),
        "tray.restartHostFailed" => pick(
            lang,
            "⚠ Menu Bar App restart failed: {e}",
            "⚠ 菜单栏应用重启失败：{e}",
        ),
        "tray.startDaemon" => pick(lang, "Start Background Service", "启动后台服务"),
        "tray.restartDaemon" => pick(lang, "Restart Background Service", "重启后台服务"),
        "tray.restartDaemonDeferred" => pick(
            lang,
            "Background service update is deferred while legacy requests finish ({e}). New questions remain available.",
            "后台服务将在旧版请求完成后自动切换更新（{e}），期间新提问不受影响。",
        ),
        "tray.restartDaemonFailed" => pick(
            lang,
            "Could not restart the background service: {e}",
            "无法重启后台服务：{e}",
        ),
        "tray.stopDaemon" => pick(lang, "Stop Background Service", "停止后台服务"),
        // 有「工作中」agent 时隐藏「停止」项（停了也会被 hook/下次 ask 立即拉起），代以本行灰色说明。
        "tray.stopDaemonBlocked" => pick(
            lang,
            "An Agent is working — the background service stays active",
            "有 Agent 工作中，后台服务将保持运行",
        ),
        "tray.quit" => pick(lang, "Quit Menu Bar Icon", "退出菜单栏图标"),
        // tooltip 概要。
        "tray.tooltipRunning" => pick(lang, "AskHuman — running", "AskHuman — 运行中"),
        "tray.tooltipStopped" => pick(lang, "AskHuman — not running", "AskHuman — 未运行"),

        // —— macOS application menu (app/app_menu.rs): the menus along the top-left of the screen.
        // The wording of the system items follows what macOS itself uses in each language, and
        // `{app}` is the product name. ——
        "appMenu.about" => pick(lang, "About {app}", "关于 {app}"),
        "appMenu.checkUpdate" => pick(lang, "Check for Updates…", "检查更新…"),
        "appMenu.settings" => pick(lang, "Settings…", "设置…"),
        "appMenu.services" => pick(lang, "Services", "服务"),
        "appMenu.hide" => pick(lang, "Hide {app}", "隐藏 {app}"),
        "appMenu.hideOthers" => pick(lang, "Hide Others", "隐藏其他"),
        "appMenu.quit" => pick(lang, "Quit {app}", "退出 {app}"),
        "appMenu.file" => pick(lang, "File", "文件"),
        "appMenu.closeWindow" => pick(lang, "Close Window", "关闭窗口"),
        "appMenu.edit" => pick(lang, "Edit", "编辑"),
        "appMenu.undo" => pick(lang, "Undo", "撤销"),
        "appMenu.redo" => pick(lang, "Redo", "重做"),
        "appMenu.cut" => pick(lang, "Cut", "剪切"),
        "appMenu.copy" => pick(lang, "Copy", "拷贝"),
        "appMenu.paste" => pick(lang, "Paste", "粘贴"),
        "appMenu.selectAll" => pick(lang, "Select All", "全选"),
        "appMenu.view" => pick(lang, "View", "显示"),
        "appMenu.fullscreen" => pick(lang, "Enter Full Screen", "进入全屏幕"),
        "appMenu.window" => pick(lang, "Window", "窗口"),
        "appMenu.minimize" => pick(lang, "Minimize", "最小化"),
        "appMenu.zoom" => pick(lang, "Zoom", "缩放"),
        "appMenu.floatOnTop" => pick(lang, "Float on Top", "置顶显示"),
        "appMenu.openInbox" => pick(lang, "Open AskHuman", "打开 AskHuman"),
        "appMenu.history" => pick(lang, "History", "历史记录"),
        "appMenu.todos" => pick(lang, "Todos", "待办"),
        "appMenu.agents" => pick(lang, "Agents", "Agent"),
        "appMenu.help" => pick(lang, "Help", "帮助"),

        // —— 错误类型校验文案（Telegram/钉钉/飞书 Error::localized）——
        "err.tgEmptyToken" => pick(lang, "Bot Token must not be empty", "Bot Token 不能为空"),
        "err.tgEmptyChatId" => pick(lang, "Chat ID must not be empty", "Chat ID 不能为空"),
        "err.tgInvalidChatId" => pick(
            lang,
            "Invalid Chat ID format; enter a valid numeric ID",
            "Chat ID 格式无效，请输入有效的数字 ID",
        ),
        "err.ddEmptyConfig" => pick(lang, "{field} must not be empty", "{field} 不能为空"),
        "err.fsEmptyConfig" => pick(lang, "{field} must not be empty", "{field} 不能为空"),
        "err.slEmptyConfig" => pick(lang, "{field} must not be empty", "{field} 不能为空"),

        _ => key,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_overrides_system() {
        assert_eq!(Lang::resolve("en"), Lang::En);
        assert_eq!(Lang::resolve("zh"), Lang::Zh);
    }

    #[test]
    fn auto_or_unknown_follows_system() {
        // 仅验证不 panic 且落在二者之一。
        let a = Lang::resolve("auto");
        let b = Lang::resolve("nonsense");
        assert!(matches!(a, Lang::En | Lang::Zh));
        assert!(matches!(b, Lang::En | Lang::Zh));
    }
}
