# 调查报告：把会话标题写进 Agent 自己的界面（P3 逐宿主结论）

> 调查日期：2026-12-11，Codex Desktop 与 Cursor 复核于 2026-12-12
> 对应规格：[`docs/specs/session-title-sync.md`](../specs/session-title-sync.md) §5.2 / §5.3
> 实现：`src-tauri/src/agents/native_title.rs`（等级表与适配器）、`daemon/runtime/mod.rs`（`handle_set_session_title` 触发）
> 调查方式：查阅代码与本机文件、对隔离环境（临时 `CODEX_HOME`、临时 Claude 配置目录、假的 Molten socket、隔离的 AskHuman 实例和回环模型下的真实 `dsh web`）的协议级实测。没有创建任何 Cursor 任务或会话。复核时经用户同意，在当前 Codex 会话用内置工具重写同一个已保存的标题，核对窗口变化。 另经授权对一个已结束的 Cursor 会话临时改名并还原（§1）。

## 0. 结论一览

四条有效性门槛：**可见**（宿主自己的界面显示新标题，并记等级）、**持久**（重启 / resume 后仍在）、**安全**（只走官方协议或在宿主格式内原子追加；关闭同步不留残留）、**不自扰**（不被「手动改名胜出」逻辑误判，也不被宿主自动标题覆盖）。

| 宿主 | 通道 | 等级 | 可见 | 持久 | 安全 | 不自扰 | 证据强度 |
|---|---|---|---|---|---|---|---|
| Cursor Desktop 3.33+（Molten） | agent host 的 `SetSessionTitle` RPC | **L2 实时** | 打开的搜索结果立即刷新 | `meta.json` 与宿主列表同步更新，未重启宿主 | 宿主原生改名接口 | 首轮自动标题只在会话没有标题时写入 | 假宿主自动测试与 3.34.8 真机验证（§1） |
| Codex Desktop | 会话里的 `set_thread_title` | **L2 实时** | 已打开的窗口立即更新 | 回传成功后核对 `threads.name` | 宿主保护手动命名 | 见 §2 | 本机窗口对照及隔离协议测试 |
| Codex CLI / 缺少内置工具 | 独立 `codex app-server` 的 `thread/name/set` | **L1 稍后** | 协议级实测：写入后 `thread/read` 即得新名；已持有该线程的另一个 server **不收推送** | 实测：写入 `threads.name` 与 `session_index.jsonl` | 官方协议；对未持久化线程返回错误而不是创建 | 见 §2 | 隔离环境实测（Codex 自带运行时） |
| Claude Code | `UserPromptSubmit` / `SessionStart` hook 输出 `hookSpecificOutput.sessionTitle` | **L1 稍后**（下一条消息，或下次启动 / 恢复） | 实测：效果等同 `/rename`，转录文件追加 `custom-title` 与 `agent-name` | 落在转录文件里，与 `/rename` 的落盘形式相同（未单独实测 resume） | 官方 hook 协议；不写 Claude 的私有文件 | 见 §3 | 隔离配置目录实测（真实二进制，未调用模型） |
| Antigravity | 命令进程先读 `GetConversation`，必要时调用 `UpdateConversation` | **L2 实时** | 沿用既有通道 | 以原生回复为准 | 只连回环地址 | 保留无法确认来源的自定义名 | CLI 内置接口说明及隔离回环测试（§6） |
| DeepSeek Harness（`dsh`，预览版） | 宿主的 `sessionController.rename`（AskHuman 插件在宿主里，守护进程经宿主长连接下发） | **L2 实时**（需要有已连接的宿主） | 真机实测：`dsh web` 侧栏不刷新页面就换成新标题 | 真机实测：重启 `dsh web` 后会话列表仍是该标题 | 宿主的公开服务（dsh 文档里供界面远程调用的 `rename`），不碰 dsh 的私有文件 | 真机实测：在 dsh 里手动改名后 AskHuman 跟随、守护进程不回写，之后的显式标题再次生效 | 真实 `@deepseek-ai/dsh@0.2.2-rc.5` + 隔离实例 + mock 模型，CLI 与 MCP 两种模式，见 §8 |
| Grok CLI（统一版，Unix） | 会话所属进程的 `SetSessionTitle` | **L2 实时** | 当前窗口、状态栏、恢复列表 | 重启后保留 | 只用该会话所属的本地接口 | 保留手动名 | 2.0.15 隔离实测，见 §4 |
| Pi | 托管扩展调用 `pi.setSessionName()` | **L2 实时** | 窗口标题和底栏 | 重启后保留 | 已有控制通道 | 保护手动名，不发送消息 | 1.10.0 隔离实测，见 §5 |
| Cursor 旧版 / cursor-agent | 标题在私有 `state.vscdb` / `store.db` | **L0** | — | — | 无安全通道 | — | 放弃 |

等级以 `native_title::level` 为唯一来源；设置页（Agents → 各 Agent →「会话标题规则」）从后端读取同一张表并如实标注。

## 1. Cursor Desktop（agent host）

**通道。** Cursor 3.33+ 把本地 Agent 运行时放进 `agent-host-daemon`（数据根 `~/.grok/agent-host-daemon/`，套接字 `daemon.sock`）。它的 `agent.v1.AgentHostService/SetSessionTitle` 是一元 Connect RPC，请求 `{sessionId, title}`。AskHuman 已经用同一套 h2c Connect-JSON 调 `ListSessions` / `CreateSession` / `SendMessage`，并且在新建 Cursor 任务时本来就调用 `SetSessionTitle` 给新会话设标题（`CreateSession → SetSessionTitle → …`，`cursor_desktop::molten_rpc`）；请求体 `{sessionId, title}` 已在真实 host 上用过。新增的 `set_session_title` 是对**已存在**会话的同一个调用。

**静态证据（`extensions/cursor-agent-host/dist/agent-host-daemon/dist/bin/daemon.cjs`）。**

- 服务端实现：先 `requireKnownSession`（未知会话报错，不会创建），再更新内存中的 `sessionTitles` / 活动会话的 `title`，经 `sessionCatalog.setTitle` → `registry.noteTitleChanged` 落盘，最后 `emitSessionCatalogFieldsUpdated(sessionId)` 向订阅者推送。所以侧栏应在写入时实时刷新（L2）。
- 自动标题（`FirstTurnTitles.write`）的条件是会话**没有标题**（`hasTitle(titleOf(host, sessionId))` 为假）才写入，所以显式标题不会被首轮自动标题覆盖。
- host 自己的 fork 流程也用同一个 `setSessionTitle` 给分叉出的会话命名，属于产品内的正式用法。

**自动化测试。** 对假 Molten socket：请求体 `{sessionId, title}`、`Written` / 未知会话（`NotHosted`）/ 错误的区分、多个 host 时只问拥有该会话的那个（`cursor_desktop::molten_rpc::session_title_tests`）。

**真机复核（2026-12-12，3.34.8）**。经授权选定一个已结束且没有排队消息的会话。通过宿主的 `SetSessionTitle` 设置临时标题，再恢复原标题。两次写入后，保持打开的搜索结果都立即更新，`ListSessions` 与 `meta.json` 读到的标题一致。会话始终空闲，没有创建任务或发送消息。该会话未在侧栏常驻列表中显示，未重启宿主。

**与「手动改名胜出」的关系。** 写入成功后 daemon 记录 `nativeSyncedTitle`，并把基线推进到该标题，所以 AskHuman 读到 Cursor 自己的标题等于显式标题时视为「已同步」，不会误判为你手动改名（`session_titles::manual_title_supersedes`）。

## 2. Codex

**Desktop 实时通道。** 在 26.1209.22210（运行时 0.177.1）上，独立进程改名后，列表接口、索引和数据库都能读到新名，用户看到的窗口仍保留旧名。在同一窗口用内置工具写入相同的新名后，用户确认立即更新。临时目录内的两个 app-server 也复现了区别，只有执行改名的进程收到 `thread/name/updated`。

总开关和原生同步开启时，daemon 认出 Desktop 线程就返回调用说明，暂不发布候选名。当前 Agent 通过 `mcp__codex_app__set_thread_title` 命名当前线程，再按说明报告一次结果。

升级 AskHuman 后，已打开的会话可能仍在使用旧 MCP 进程。旧进程会丢弃不认识的 `codexResult` 字段，把成功回报当作新的改名请求，导致历史只留下疑似手动改名的记录。daemon 根据本次 `set-title` 请求选择回报方式。带有 `mcp_codex_result: true` 的 MCP 使用 `set_session_title` 的 `codexResult`，其余调用方使用已安装的 `AskHuman agents title --codex-<结果> -- "<标题>"`。

- `applied` 带回工具返回的标题。核对原生名字相同后再更新 AskHuman、历史和同步基线，不再另起进程写一次。
- `protected` 表示 Desktop 明确拒绝修改用户手动选择的名字。撤下显式标题，保留原生名，告诉 Agent 停止在这个线程自动命名。保护标记沿用显式标题库的期限和容量，不参与历史回填。
- `unavailable` 仅限找不到工具。和 CLI 一样走下述独立进程。拒绝与调用失败均不走这条回退通道。

**延后通道。** `codex app-server --listen stdio://`（独立进程，`CODEX_HOME` 指向真实数据目录）的 `thread/name/set { threadId, name }`。AskHuman 在新建线程命名时本就用这条协议；这里复用同一个运行时发现与启动代码（`codex_desktop::runtime::rename_thread`），一次调用后关闭 stdin 让进程退出。

**实测（临时 `CODEX_HOME`、Codex 自带运行时）。**

- 对已持久化的线程，**不需要先 resume** 即可改名；结果写入 `threads.name`，并向 `session_index.jsonl` 追加一行 `{id, thread_name, updated_at}`。
- 对不存在的线程返回 `-32600`（映射为 `UnknownThread`，不是失败也不会创建线程）。
- 另一个 server 已 `thread/resume` 持有该线程时：改名成功，**持有者收不到任何通知**（通知列表为空），但它随后的 `thread/read` 读到的就是新名。结论：Desktop 窗口 / TUI 要在下次读取该线程（重开会话、刷新列表）时才显示 → **L1**。
- 所以不能为了「实时」去连 Desktop 内部的 IPC；那是私有接口，需要你批准才会考虑。
- **已知限制：** 运行时来自 Codex 桌面版自带的 `codex`（`codex_desktop::runtime::inspect`，仅 macOS）；只装了 CLI、或在 Windows / Linux 上，没有可用的运行时，写入记为 `Skipped`。让 CLI 用户也能用需要另找一个已验证的 `codex` 入口，不在本次范围。

**标题来源。** Codex 自动起名和手动改名都写入 `threads.name`。首次观察到的名字默认标为自动。若桌面端先发布了标题，工具稍后确认来源，历史在原时刻追加来源修正。起始自动标题和 120 秒内的首个 Agent 标题合并显示，沿用最早时间并保留原始事件。旧版错标为手动的第一条，仅在 UUIDv7 表明它发生于会话创建后 120 秒内、没有工具确认且紧接着符合上述条件的 Agent 标题时参与合并。

## 3. Claude Code

**通道。** hook 输出里的 `hookSpecificOutput.sessionTitle`（二进制内可见字段名与 `Hook sessionTitle applied` 日志）。它没有「立刻改名」的外部入口，所以标题先放进 outbox（`~/.askhuman/state/native-title-outbox/claude-<会话>.json`，原子写入、24 小时过期），AskHuman 已安装的生命周期 hook（`AskHuman __agent-hook claude turn-start` 即 `UserPromptSubmit`，与 `session-start` 即 `SessionStart`）在你下一次提交消息、或下一次启动 / 恢复会话时把它作为 JSON 输出。

**实测（真实 Claude 二进制，隔离配置目录，没有调用模型）。**

- `UserPromptSubmit` 输出 `{"hookSpecificOutput":{"hookEventName":"UserPromptSubmit","sessionTitle":"…"}}` 后，转录文件追加 `custom-title` 与 `agent-name` 两行，效果等同 `/rename`。
- 同一个 JSON 带 `continue:false` 时标题**不会**应用（先被停止了）；所以输出只含这一个字段。
- **哪些事件接受该字段**（用一个本机假的 Anthropic API 端点驱动真实二进制，让它发出一次 Bash 工具调用，不调用任何真实模型；对照组 `UserPromptSubmit` 在同一套环境里应用成功）：`UserPromptSubmit` 与 `SessionStart` 应用；`PreToolUse`、`PostToolUse`、`Stop` 的 `hook_success` 照常记录，但标题**不应用**。
- 因此在 AskHuman 常见的「回合不结束、靠 AskHuman 往返」的会话里，回合中间改的名在 Claude 自己的界面上要等到你下一次在 Claude 里发消息、或下次启动 / 恢复该会话才出现；Rex / tmux / OSC 2 的容器标题与 AskHuman 自己的界面不受影响，仍然即时。这是官方 hook 的能力边界，不是实现缺陷；绕过它（直接追加转录文件）会碰 Claude 的私有格式，也无法在不创建真实会话的前提下验证界面是否刷新，所以不做。
- `UserPromptSubmit` 的非 JSON 标准输出会被当作上下文注入对话，所以 hook 在没有待写标题时什么都不打印，有时只打印恰好一个 JSON 文档。

**手动名称保护。** 旧版即使在排队前读到你取的名字，也会把它当成可以替换的基线。现在 daemon 先查转录里的 `custom-title`。只有与上次显式标题或已确认生效的 Agent 标题相同，才允许继续更新。其他自定义名按手动名保留，撤回待写标题，在 AskHuman 中显示手动名并通知 Agent 停止命名。

hook 取出标题时核对当前显式标题和转录中的自定义名，忽略旧版队列中的 `baseline`。如果期间换了任务、清除了标题、手动改了名、已经同名，或总开关、原生同步已关闭，hook 不输出标题。

**长会话。** 手动改名后继续发送消息，`custom-title` 可能离文件末尾超过 1 MiB。仅在发起命名和 hook 准备应用排队标题时分块向前找，每次最多查 1 秒。先找字段标记，只解析命中的行，找到最近的自定义名便停止。超时或读取失败则放弃本次写入。列表和弹窗仍按原有上限读取，普通消息没有待写标题时不触发这次查找。

**前提。** 需要 Claude 的生命周期追踪已安装（hook 是它的唯一入口）；没装时不入队（`Skipped`），设置页对 Claude 行如实提示「开启会话追踪之前，标题只在 AskHuman 和终端里显示」。

## 4. Grok CLI

2026-12-12 在 macOS 上用 Grok CLI 2.0.15（统一版）、临时 HOME 和本地模拟模型验证。接口和 Cursor Desktop 相同，但所属进程不同。AskHuman 从 `agent-host/session-leases/<id>.lock` 读取所属进程和套接字，核对它位于该 Grok 配置目录下的 `agent-host/daemon-<pid>.sock`，再向它发送 `SetSessionTitle`。没有对应的运行中宿主时跳过，不改写会话文件。

- 直接调用改名，约 50 毫秒内窗口标题、输入框边框及状态栏更新。恢复列表、`ListSessions`、`agent-host/sessions/<id>/meta.json` 的标题一致。下一轮消息和退出后重新打开都保留了新名。
- 这个版本新建的会话没有 `summary.json`。自动名只写入 `meta.json`。`/rename` 和接口改名都会额外写入 `grok-manual-title`，`/rename --auto` 移除它。旧版 `summary.json` 的 `title_is_manual` 仍只读。
- 因为接口本身能覆盖手动名，接收请求和实际写入前都要核对手动名。仅上次确认由 AskHuman 写入的名字可以替换。手动名不同则保留并提示 Agent 停止命名。当前显示名已经相同时不再调用改名接口。

## 5. Pi

2026-12-12 在 macOS 上用 Pi 1.10.0、临时 HOME、离线会话和测试扩展验证了[官方扩展接口](https://docs.pi.dev/latest/extensions#pisetsessionnamename)。已有用户消息的测试会话在调用 `pi.setSessionName()` 后，窗口标题与底栏立即更新，Pi 自己追加 `session_info`，重新打开仍显示新名。通过已有控制通道投递，三次测试从请求到显示用时约 0.2 到 1.5 秒。

用安装后的 AskHuman 在临时目录通过 `agents mode pi cli` 生成正式扩展，在 Pi 本身的终端命令中触发改名。三次更新用时约 0.75 到 1.2 秒，同名未重复写入。排队后立即用 `/name` 手动命名，Pi 和 AskHuman 都保留了手动名。

开启会话追踪或结束确认后，扩展会主动联系 AskHuman。复用原来的 `__agent-control` 通道，不增加定时器。普通的控制请求可以同时接收消息和标题，标题回执不会取走排队中的消息。外部 RPC 宿主和未更新的旧扩展不会接收改名请求。

`/name` 和扩展改名使用同一字段。请求时最多用一秒向前查找最近的名字。只有上次已确认写入的自定义名可以被替换。应用时再检查 `pi.getSessionName()`，用户已改名则保留。仅在 Pi 确认新名且请求仍有效时记录成功。关闭同步、清空、过期和已被替换的请求不再应用。

## 6. Antigravity 与容器层

`agy 1.5.30` 真机复核发现两处与内置接口说明不同的实际行为：

1. `ANTIGRAVITY_LS_ADDRESS` 为 `localhost:<port>`，macOS 默认先解析到 `[::1]`，但 LS 只监听 IPv4 `127.0.0.1`；现在 `title_sync` 解析并保留全部回环地址，连接失败时在回环地址间回退（token 仍不出本机）。
2. 新会话创建后 1–5 秒内，`agy` 会把自动生成的英文标题直接写入 `annotations.title`（`annotations/<id>.pbtxt`），而 `state.summary` 保存的是首条用户提问原文，且接口与 `.pbtxt` 均无作者字段。若将 AskHuman 首次同步前已存在的 `annotations.title` 一律视为手动改名，会导致所有新会话被误判为受保护。

因此现在每次改名先读当前会话：已被标记为手动保护的会话始终保留原名；AskHuman 尚未确认写入过该会话（`nativeSyncedTitle` 为空）时，将已有 `annotations.title` 视为初始自动标题并允许首次更新；一旦 AskHuman 确认写入过，后续若读到与最近确认写入值不同的 `annotations.title`，即判定为用户手动改名，保留原名并通知 Agent 停止命名。若同名，只读一次；自动摘要同名也不写入。

更新响应必须确认同一会话和提议的名字。读取失败、更新失败或返回内容不符时不发布新名，下一次调用重新读取。原生请求共用 2.5 秒预算。此外，沙箱阻止读取 `~/.askhuman/config.json`（`PermissionDenied`）时，不再静默回落成 `skipped: disabled`，而是明确报权限/沙箱错误以便沙箱内 Agent 触发绕过沙箱重试。

Antigravity 的 LS `UpdateConversation` 从 dotfiles 的 `agent-title` 搬进 AskHuman（P2），由命令进程自己调用（令牌只在 Agent 的进程环境里，且只连回环地址），所以不由 daemon 调用（`native_title::daemon_writes`）。终端容器（Rex / tmux / Zellij / OSC 2）属于容器层，不在本文范围。

## 7. 触发与状态机（daemon）

除 §2 的 Desktop 内置工具通道外，`handle_set_session_title` 写完显式标题后，如果同时满足「总开关与『在 Agent 自身界面里显示标题』开启」「该 Agent 有 daemon 可用的通道」「`nativeSyncedTitle` 还不等于这个标题」，就在回复之外起一个任务调用适配器，命令不等待它：

| 适配器结果 | 动作 |
|---|---|
| `Written` | 记 `nativeSyncedTitle`，基线推进到该标题，登记表同步；日志一行 |
| `Queued`（Claude） | 不记已同步（Agent 还没显示），下次同标题再触发会再入队（覆盖旧条目）；日志一行 |
| `Skipped` | 没有可写入的对象（应用没开、不是该 Agent 的会话、没装 hook）；日志一行 |
| `Failed` | 日志一行；不重试，也不影响命令与其他层 |

`--clear` 清除显式标题时撤回 outbox 中等待的标题，避免清除之后又冒出来。

## 8. DeepSeek Harness（`dsh`）

**通道。** dsh 的会话标题是会话事件日志里的 `session/title` 事件，由宿主的 `ctx.sessionTitle` 折叠；对外的公开接口是 session controller 的 `rename({sessionId, title})`（dsh 文档 `docs/subsystems/session.md` 里的 `@Remote('rename')`，供界面远程调用；它等价于 `ctx.sessionTitle.rename`：追加一条来源为 `user` 的事件）。AskHuman 的 dsh 插件运行在宿主进程里，守护进程经宿主长连接（`Command::Title`）把「会话 + 标题」交给它，由它调用 `rename`；路由与「发消息」同一套：先问上报该会话的宿主（`registry::pid_of`），`sessionNotFound` 换下一个持有者，`NotSent` 换下一个，`Unknown`（命令可能已执行）即停、记为失败。没有已连接的宿主、或宿主缺 `rename`（能力探测，不看版本）→ `Skipped`。

**文档依据。** dsh 的 `docs/subsystems/session-title.md`：`rename` 是「显式用户重命名」，会**钉住**标题——进行中的自动生成被取代，之后的用户消息不再调度自动生成（只有显式 `refresh` 才解除）。所以不会出现「我们写完、dsh 的自动标题又盖掉」。

**实测（真实 `@deepseek-ai/dsh@0.2.2-rc.5` 的 `dsh web`；隔离 AskHuman 实例 + 假 `HOME` + 回环 mock 模型；没有真实账号 / 模型 / 外网，没有创建任何 Cursor 任务）。**

- 宿主检入：守护进程日志 `dsh host online … title=true`。
- **可见（L2 实时）**：让模型在 dsh 的 bash 工具里执行 `AskHuman agents title -v '…'`（CLI 模式），或调用 `mcp__askhuman__set_session_title`（MCP 模式）；宿主的会话列表（`sessionController.list` 的 `title` 投影）与 AskHuman 的 agent 监视器都显示新标题，守护进程日志 `session title: … written into the Agent`。用浏览器打开该 `dsh web`，保持页面打开、**不刷新**，再命名一次，侧栏条目立即从 `Ship the final build` 换成 `Live push check`。
- **持久**：停掉 `dsh web` 再启动，会话列表仍是最后一次写入的标题；新宿主进程以 `title=true` 检入。
- **不自扰**：转录里 dsh 自己的 `ai-title`（先是首条消息的截断，再是模型生成的标题）在前，我们的 `custom-title` 在后。用同一个宿主服务在 dsh 里手动改名：转录追加 `custom-title`，AskHuman 在下一次读取时显示你的名字，守护进程**没有回写**；之后再命名一次，又正常写入。依据是 `session_titles::manual_title_supersedes` 对 dsh 的归类——与 Claude 同一类（`custom-title` 是手动改名，`ai-title` 是自动标题），而我们写入成功后基线已推进到该标题，所以我们自己的写入不会被当成手动改名。
- **安全**：只调用宿主的公开服务，不碰 dsh 的私有文件；关闭「在 Agent 自身界面里显示标题」后守护进程不再下发，不留待办状态（已写入的标题当然保留，与 Cursor / Codex 一样）。

**没有实测、只有单测 / Node 夹具覆盖：** 没有宿主连接（`Skipped`）、宿主缺 `rename`（`Skipped`，`missing` 里写明 `title: …`）、「自动标题与显式标题同时在途」的竞态（依据是上面的文档）。

**已知限制。** 终端层在 `dsh web` 这类多会话宿主里只显示最近命名的那个会话的标题（沿用终端层，不改动）；`rename` 钉住标题后 dsh 不再自己改名，这与「Agent 命名了就以 Agent 为准」一致；证据截图留在本机 `/private/tmp/dsh-lab/title/evidence/`，未入库。完整的联调记录见 `docs/specs/deepseek-harness-integration.md` §11.3。
