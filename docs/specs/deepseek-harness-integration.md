# DeepSeek Harness（dsh）接入规格

> 状态：**调研与实测完成；整体设计与「新建任务路线」细节均已由用户确认（D6–D16）；尚未开始实现** · 日期：2026-12-11
> 适用：`@deepseek-ai/dsh@0.2.2-rc.5`（Node ≥ 24.9；**预览版**，官方明确「产品功能与插件 API 会继续快速迭代」）· macOS。Desktop 版本机未安装、Windows 未验证，见 §9。
> 标记：✅ 已验证（源码 / 文档 / 本机实测）· 🔶 推断（有依据但未端到端验证）· ❓ 未验证（实现阶段由测试或真机实验覆盖）
> 实验环境：隔离的 `DSH_HOME=/private/tmp/dsh-lab/home`、本机回环 mock 模型（OpenAI 兼容）、无真实账号 / 模型 / 外网；**没有触碰用户的真实 `~/.dsh`、真实 AskHuman 实例或任何计费服务**。实验脚手架在 `/private/tmp/dsh-lab/`（临时目录，见 §10 的处置待决项）。

## 0. 一句话

把 dsh 做成 AskHuman 的第 7 个 Agent 家族，**CLI / MCP 两种模式都做，首版完整、与其他家族一致**：用 `$DSH_HOME/AGENTS.md` 里的受管规则块教模型用 AskHuman；用一个由 AskHuman 生成并托管的 **Cordis 插件**（经 `$DSH_HOME/cordis.patch.yml` 的受管区块加载，所有 profile 生效）承担生命周期上报、插话 / 停止 / 续聊、新建任务、沙箱授权与（MCP 模式的）会话绑定（子 agent 守卫、权限转发这类「有原生接缝才做」的项见 §8 Q6）；用同一个补丁文件放行超时（`bash-sandbox.maxTimeoutMs` / MCP `toolCallTimeoutMs`）。AskHuman 创建的任务由宿主进程内的 `sessionController` 创建，**在 dsh 界面里实时可见**。

## 1. 需求（用户原话）与早期结论的撤回

| # | 用户原话（2026-12-11） | 落实 |
|---|---|---|
| R1 | 「首版就需要做完整的，我们对所有Agent的支持都是一致的，不能发一个半的版本出去。」 | 不分期；§6 的所有能力首版全部交付（D1） |
| R2 | 「当然要都做了，我们所有的都是都做的。我记得Cursor也是，应该是MCP没法完全控制时间吧？你需要先了解我们的现状，而不是在这里随便给一些奇怪的建议。」 | CLI 与 MCP 都做（D2）；§3 已按代码核对现状 |
| R3 | 「你有必要开实测，我们讨论的内容就是跟决策相关的，或者你觉得重要的、需要记录的内容，都在文档里先记着，避免以后遗忘。」 | 本文档；实测见 §5 |
| R4 | 「我需要我们创建的任务在用户的界面上是可见的，就像其他Agent一样。」 | 任务必须出现在 dsh 界面（D3）；§5 V2/V3 给出实测证据 |
| R5 | 「你可以做探测，但是不能绑定版本。比如说新版本有可能探测下来是可以用的，你就不应该主动的把功能关掉。」 | 只做能力探测，不设版本门槛（D11，§6.12） |
| R6 | 「我们其他的Agent是什么样？应该尽量保持一致的体验。」（针对「没有存活宿主时怎么新建任务」） | 新建任务的路线与体验与其他家族一致：宿主路线 + 终端路线 + 偏好 + 自动回退（D14–D16，§6.6） |

### 1.1 首版完整性验收清单（R1 的落地：对照 §3 里其他家族都有的能力，首版必须全部满足）

- [ ] **模式**：None / CLI / MCP 三态；设置页开关、状态（已装 / 过期 / 冲突）、卸载与重复安装幂等，与其他家族同构（§6.1–6.2）
- [ ] **CLI 模式**：规则块 + 24 h 前台（补丁抬 `maxTimeoutMs`）+ 沙箱最小授权（D8）+ 会话身份探测（§6.3）
- [ ] **MCP 模式**：规则块 + `toolCallTimeoutMs` 24 h + 旁路会话绑定（§6.4）
- [ ] **生命周期**：注册表、历史 / 转录 / 标题、手机与 Mac 控制台可见（§6.5、§6.11）
- [ ] **控制**：插话 / 停止 / 续聊 / Stop 钩子，走长连接订阅、不轮询（D7，§6.8）
- [ ] **新建任务**：宿主路线 + 终端路线（`dsh web`）+ 偏好设置 + 统一就绪判定（设置页就绪矩阵 / `doctor` / 手机「新建任务」页 / IM `/new`）；任务在 dsh 界面里实时可见（D3、D14–D16，§6.6）
- [ ] **子 agent 守卫**（D9，§6.7）
- [ ] **权限转发**（D10，§6.10；先验证并行共存，不成立回来问用户）
- [ ] **上下文恢复**（压缩 / 续聊，§6.9）
- [ ] **能力探测与降级**，不绑定版本（D11，§6.12）
- [ ] **检测 / 设置 / `doctor` / iOS 就绪矩阵 / 多语言 / wiki 文档**（§6.12）
- [ ] **E2E 夹具入库**并覆盖以上各项（D13，§6.13）
- [ ] **真实 Desktop App 验证**（需要用户的机器，§9）

**已撤回的早期结论**（首轮分析里我说错了，不要再引用）：

1. 「分四期 M1–M4 逐步交付」——违反 R1，撤回。
2. 「只做 MCP、CLI 不支持」——错。CLI 模式在 dsh 里可行：超时上限可由受管补丁抬到 24 h（§5 V10 实测）；唯一硬约束是沙箱（§4.8），有原生授权接口（§5 V8）。
3. 「bash 超时改不了：默认 120 秒、上限 600 秒」——不准确。出厂 `bash-sandbox.timeoutMs` 是 **60 s**，上限 `maxTimeoutMs` 默认 600 s，**两者都可通过补丁改**；超时后命令**不会被杀**，而是转成后台作业并在完成时唤醒 agent（§4.6、§5 V9）。
4. 「第三方读桌面 App 的 Cookie 库那种做法不能用」——说得过于绝对。准确说法见 §4.12：那类做法脆弱（取决于浏览器 Cookie 存储与每次启动的令牌），而 dsh **官方提供了进程内插件接缝**，插件能直接拿到同一套 `sessionController` 能力，不需要任何凭据，所以我们不走外部抓 Cookie 的路。

## 2. 决策记录

| # | 决策 | 日期 / 来源 |
|---|---|---|
| D1 | 首版完整，与其他 Agent 家族一致，不分期 | 2026-12-11 用户（R1） |
| D2 | CLI 与 MCP 两种模式都支持 | 2026-12-11 用户（R2） |
| D3 | AskHuman 创建的任务必须在 dsh 的用户界面里可见 | 2026-12-11 用户（R4） |
| D4 | 先实测、决策与重要发现先写文档，实现之前先对齐设计 | 2026-12-11 用户（R3）+ 项目协作风格 |
| D5 | 「一致」指**接入深度一致**，不是每个家族都有同一组 hook：权限转发、子 agent 守卫、提问转发目前只在**该 agent 有原生接口**的家族提供（现状见 §3：权限转发与子 agent 守卫仅 Claude Code + Codex，提问转发仅 Claude Code）。dsh 对应项的取舍见 D9 / D10 | 本规格（对用户疑问「现在所有 Agent 的外壳都没办法接权限转发，是吗？」的回答） |
| D6 | **整体设计确认，按 §6 推进**；其中「插件由 AskHuman 生成 `.mjs` 并经 home 补丁引用」「MCP 会话用 Grok 式旁路绑定」两项是我给的建议默认，用户未异议，一并确认 | 2026-12-11 用户（对确认题回答「确认，按此设计推进」） |
| D7 | AskHuman → 插件的控制通道用**长连接订阅**：插件在宿主里常驻一个子进程订阅守护进程，由守护进程推送，宿主内所有会话共用一条；**不轮询** | 2026-12-11 用户（选 Q2 推荐项） |
| D8 | CLI 模式的沙箱授权用**最小授权**：只授权 AskHuman CLI 实际要写的最小子目录；实现期先在 Dev Instance 里实测 CLI 主路径的写盘集合再定具体目录，**不**授权整个 `~/.askhuman` | 2026-12-11 用户（选 Q5 推荐项） |
| D9 | **纳入子 agent 守卫**（dsh 能通过会话头原生识别子 agent） | 2026-12-11 用户 |
| D10 | **纳入权限转发**；实现的第一步先验证「与 dsh 界面并行、先答先赢」的共存与撤销语义，**验证不成立则回来问用户**，不自作主张改形态 | 2026-12-11 用户 |
| D11 | **版本策略：只做能力探测，不绑定版本，不因版本号主动关闭功能。** 新版本只要探测通过就应当可用；探测失败只降级对应的那一项（并说明缺了什么能力），绝不阻断 ask 本身 | 2026-12-11 用户批注（「你可以做探测，但是不能绑定版本。比如说新版本有可能探测下来是可以用的，你就不应该主动的把功能关掉。」），取代我原先的「固定到 0.2.x、钉版本」 |
| D12 | 实现在**独立 Dev Worktree**，暂不配渠道预设（`dev preset list` 为空；手机 / IM 链路验证时再配） | 2026-12-11 用户 |
| D13 | 本规格**先单独提交**（只提交这一个文件，不夹带其他 WIP，不推送），Dev Worktree 基于该提交创建；实验目录 `/private/tmp/dsh-lab` **保留**，设计确认后整理入库作 E2E 夹具 | 2026-12-11 用户 |
| D14 | **新建任务的路线与体验要与其他家族一致**（用户：「我们其他的Agent是什么样？应该尽量保持一致的体验。」）：宿主路线 + 终端路线 + 偏好 + 自动回退，没有宿主时自动走终端路线，不要求用户先打开 dsh。其他家族的现状与 dsh 的模型见 §6.6 | 2026-12-11 用户（针对 Q4 的追问，R6） |
| D15 | 终端路线在终端里运行 **`dsh web`**（浏览器自动打开 dsh 界面，任务在宿主内创建、实时可见）；**不用** `dsh headless`（V3：界面不实时显示，不满足 D3） | 2026-12-11 用户（选推荐项） |
| D16 | 提供「新建任务默认路线」偏好设置（宿主 / 终端，默认宿主，首选不可用时自动用另一条），与 Codex / Cursor / Antigravity 一致 | 2026-12-11 用户（选推荐项） |

## 3. AskHuman 现状对照（读自代码，2026-12-11）

| 能力 | Claude Code | Codex | Cursor | Grok | Pi | Antigravity | dsh（目标） |
|---|---|---|---|---|---|---|---|
| 可选模式 | None / CLI / MCP | None / CLI / MCP | None / CLI / MCP（MCP 超时写死约 60 s，实际偏向 CLI） | None / MCP（CLI 被排除：Composer 的 CLI 会自动后台化） | None / CLI（扩展） | 受管插件，CLI / MCP（CLI「不推荐」：App 默认沙箱可能拦命令行调用） | None / CLI / MCP |
| CLI 超时放行 | hook 改写 timeout | 无超时 hook | hook 改写 timeout | — | 扩展改写 bash timeout | 无 | **受管补丁抬 `maxTimeoutMs`**（原生，无需 hook） |
| MCP 24 h 超时 | 写入 MCP 配置 | 写入 | ✗ 无法控制（约 60 s 写死） | 写入 | — | 写入 | **`toolCallTimeoutMs` 可配**（§4.7） |
| 生命周期 / 注册表 | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| 停止 / 插话 / 续聊 | ✓ | ✓ | ✓ | ✓ | ✓（扩展轮询 `__agent-control`） | ✓ | ✓（原生 `steer` / `cancel`） |
| 权限转发 | ✓ | ✓ | ✗ | ✗ | ✗ | ✗ | 可做（prepend 答复器已实测；与界面并行共存待设计，§5.1 / §8 Q6） |
| 子 agent 守卫 | ✓ | ✓ | ✗ | ✗ | ✗ | ✗ | 可做（§6.7，原生可识别） |
| 提问转发（agent 自带提问） | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | 🔶 dsh 有 `ask_user_question` 工具，另议 |
| 上下文恢复 | CLI+MCP | CLI+MCP | MCP（绑定） | MCP（绑定） | ✗ | ✗ | 见 §6.9 |
| 新建任务路线 | CLI（终端） | 桌面 App + CLI | 桌面 Agents 窗口 + CLI | CLI（终端） | CLI（终端） | App（sidecar）+ CLI | **宿主路线（已运行的 Desktop / `dsh web`，插件在宿主内创建）+ 终端路线（终端里跑 `dsh web`）**，有偏好与自动回退（§6.6） |

依据：`agent_mode.rs::set_single_unlocked_with_env`、`agent_permission::supported`（仅 Claude+Codex）、`agent_subagent_guard::supported`（仅 Claude+Codex）、`agent_ask_question::supported`（仅 Claude）、`agent_context_recovery::desired/all_specs`、`agent_start.rs` 模块注释、`agent_launch.rs`（IM / 手机新建任务经 Terminal 启动 CLI）、`mcp_config::supported`（Pi 除外）。接入一个新家族的量级参考 Pi（v0.13.0）：约 55 个 Rust 文件、35 个前端文件、10 个 iOS 文件。

## 4. dsh 事实（均来自 `@deepseek-ai/dsh@0.2.2-rc.5` 安装包的文档 / 源码，除非标注实测）

### 4.1 形态 ✅

profile：`web`（`dsh web`，HTTP + 浏览器 UI）、`headless`（`dsh headless "task"`，**一进程一任务、无 UI**）、`acp`、`sdk`、`desktop`（桌面 App，本机未安装）。没有终端 TUI。

### 4.2 配置层 ✅

加载顺序：bundles → profile 的 `cordis.patch.yml` → **home 级 `$DSH_HOME/cordis.patch.yml`（压过 profile）** → `--patch`。`$DSH_HOME` 缺省 `~/.dsh`。设置页写的是 **profile 级**补丁（`$DSH_HOME/profiles/<profile>/cordis.patch.yml`），home 级文件是「各 profile 共享的机器本地偏好」，**设置页不会改它**，所以 AskHuman 的受管区块放 home 级文件，不会和 dsh 设置页互相覆盖。

补丁语法要点（实测）：按 `id` 命中的行，其 `config` **整体替换**（要保留的字段必须重写）；`- insert:` 新增行；插件路径必须**绝对路径**；命中不存在的 id 只在 stderr 报警告；补丁文件为空或只有注释会让启动失败（需写 `[]`）。

### 4.3 插件形态 ✅

一个导出 `name` / `inject` / `apply(ctx, config)` 的模块即可（TS 或纯 `.mjs` 均可）。`ctx.on(event, handler)`、`ctx.effect`、`ctx.agents`、`ctx.get('<service>')`。**不会热加载**，改插件要重启宿主。注意：`inject` 对象形式 `{svc: {required: false}}` 在缺该服务的 profile 里插件会一直 pending（headless 实测报 `1 entry did not activate`）；所以插件只声明 `agents`，其余服务在使用点用 `ctx.get` 惰性获取。包内 `@deepseek-ai/*` 的裸导入从 `$DSH_HOME` 下解析不到，插件只用 Node 内置模块与手写字面量。

### 4.4 事件与可拦截点 ✅

- `agent/created {agent, source: startup|resume|clear|compact}`：新建会话为 `startup`；UI 打开已有会话时为 `resume`（实测）。`agent/disposed`、`agent/status`（`running` / `idle`）、`agent/turn-stopping`（awaited；此时 `agent.steer()` 会强制多走一步，E4 实测）。
- `tools/pre-execute`：只能 `allow / deny / cancel / ask`，**不能改写工具入参**。`exec` 字段：`token, callId, rootCallId, name, signal, agent, toolSet, deferContext, concludeTurn, arguments`（`arguments` 是已解析的对象；原生工具与 MCP 工具一视同仁）。`tools/execute`（环绕，只能换 `exec.signal`）、`tools/post-execute`（可替换结果 / 追加上下文）。
- `approval/request`（waterfall）：返回 `'allowed-once' | 'rejected' | 'cancelled' | 'unavailable'` 或 `next()` 委托；dsh 官方文档把它定位为「人或机器答复器」的接缝。
- `api-session/added|removed|status|activity|error`（仅 web / desktop）：会话列表级事件，`added` 带完整摘要（标题、cwd、模型、权限、token 用量…），`status(sessionId, running)`、`activity(sessionId, updatedAt)`。实测均会触发。
- agent 对象：`id`（根 agent = 会话 id `session-<uuid>`；**子 agent = 裸 UUID**）、`options`（含 `subagentDepth`）、`session.header`（`version, id, createdAt, cwd, parentSession?, origin?: 'subagent', delegationDepth?, agentPreset`）、方法 `steer / followup / inject / cancel({kind}) / whenIdle`。

### 4.5 会话控制（Session Remote，web / desktop 才有）✅

`ctx.get('sessionController')`：`list / search / create / prompt / cancel / rename / fork / state / wait / events / page / follow / modelCatalog / updateQueue / observeState / observeProjections …`。

- `create({workspaceId} | {cwd}, sessionId?, agentPreset?)`：**`workspaceId` 与 `cwd` 互斥**。用 `workspaceId` 创建的会话进入该项目分组；只给 `cwd` 创建的会话在界面里落在「未分组」（实测 V2）。
- `prompt(request, signal)`：`request = {requestId, sessionId, mode: 'queue'|'steer', content:[{type:'text',text}…]}`；**第二个参数必须是 `AbortSignal`**，否则抛 `throwIfAborted` 的 TypeError（实测踩坑）。
- `cancel({sessionId})`：取消当前回合（用户中止）。
- `state({sessionId})`：`{cursor, active, running, queue, pendingInput: ('approval'|'question'|'other')[]}`；`wait(...)` 返回 `reason: 'idle' | 'input-required' | 'timeout'` 加助手输出。
- 工作区注册表 `ctx.get('workspaceRegistry')`：`list()`（项目的 `id / path / title / sessionIds`）、`create(path)`、`resolveByPath` 等。界面按「项目 → 会话」分组；首次启动会按历史会话的 cwd 自动建项目。
- 会话摘要 `SessionSummary`：`sessionId, updatedAt, agentAvailable, running, blank, parentSessionId?, origin?: 'subagent', cwd, projections{title, tokenUsage, modelSelection, permissions, subagentCatalog, plan, …}`。**空白会话（未发过 prompt）不显示在列表**。

### 4.6 bash 工具与超时 ✅

- 每次调用一个全新的 `bash -c`；环境里有 `DSH_SESSION_ID`、`DSH_PROFILE`、`DSH_HOME`、`DSH_SHELL=1`（E4 实测，可直接用来识别「我在 dsh 里」）。
- 参数 `timeoutMs`（不是 `timeout`）；执行器应用 `timeoutMs`（出厂 `bash-sandbox` 行：**60000**）与上限 `maxTimeoutMs`（默认 **600000**），**超出上限的请求值被静默钳制**。
- **超时不杀进程**：命令转为后台作业，工具结果是 `[still running after <ms>ms; moved to background job <id>]`；模型可用 `job_output(job_id, wait?, timeout_ms?)`（单次 wait 上限 600 s）、`job_list`、`job_kill`。
- **作业完成会唤醒 agent**：即使模型已经结束回合，作业完成通知会作为新一轮用户消息注入并自动开新回合（V9 实测）。所以「AskHuman 命令被转后台」不会丢答案，只是不在同一回合里返回。
- `run_in_background: true` 立即返回作业号，无超时。
- 另有 `sandbox_permissions` + `justification`：沙箱拒绝后的一次性升级重试，**会弹审批**（走 `approval/request`），不适合无人值守。
- 工具调用级超时策略（`tool-call-timeout-policy`）只对自带限额的工具生效，`bash / read / write / edit` 不受影响（文档明确）。

### 4.7 MCP 客户端 ✅

- 行：`@deepseek-ai/dsh-mcp-client`（`serverName / transport stdio|streamable-http / command / args / env / cwd / toolCallTimeoutMs（默认 60000）/ startupTimeoutMs`），工具名 `mcp__<server>__<tool>`。web / desktop 另有 `mcp-manager`（设置页管理；插件可用 `ctx.mcpManager.register(name, entry)` 运行时注册，生命周期随插件）。**每个宿主进程一个连接，所有会话共用**。
- 超时：到点客户端报 `Request timed out` 并给服务端发 `notifications/cancelled`（实测 E2：60 s 准点取消；`toolCallTimeoutMs: 120000` 的行在 75 s 正常返回）。可配到 24 h 以上（实测 `mcpManager.register` 与 home 补丁 `insert` 的 `dsh-mcp-client` 行在 web profile 都能用，各自 `toolCallTimeoutMs: 3600000`）。
- **MCP 服务进程拿不到会话身份**：`tools/call` 的参数只有 `{name, arguments}`，没有 `_meta`；子进程环境被清洗（`DSH_*` 与名字含 KEY / PASSWORD / SECRET / TOKEN 的变量全部丢弃）；cwd 是宿主进程的 cwd 而不是会话的 cwd。能用的只有：**父进程 = dsh 宿主进程**（实测 `ppid` 等于插件里的 `process.pid`）。
- 首次连接 SDK 会先起一个探测进程（`server/discover`）再起服务进程。

### 4.8 沙箱 ✅

macOS Seatbelt，**只限制文件写**：工作区、`$TMPDIR`、`/private/tmp` 可写；`~` 下其他位置写入报 `Operation not permitted`；unix socket 与 TCP 回环连接不受限（E3 实测）。因此：

- AskHuman 命令里**只读 / 纯 IPC 的路径能跑**（`AskHuman away status` 正常，能连到 `~/.askhuman/daemon.sock`）；
- **要写 `~/.askhuman/state` 的路径会失败**（`AskHuman --show-last`：`Failed to prepare the recovered AskHuman exchange: Operation not permitted`，E3 实测）。
- 原生授权接口 `ctx.sandboxPolicy.registerWritableRoot(session, dir)`：给**某个存活会话**追加一个可写目录；目录必须已存在、不能是符号链接；**不传给子 agent 会话**；不随历史保存，resume / fork 后要重新注册；已启动的进程保持原权限（V8 实测：无授权写入失败，授权后 `exit=0` 且文件落盘）。
- Windows 的 `pwsh-sandbox` 忽略这类额外授权（文档），见 §9。

### 4.9 指令（规则）链 ✅

`$DSH_HOME/AGENTS.md` → `$DSH_AGENTS_HOME|~/.agents/AGENTS.md` → 项目 `AGENTS.md` / `CLAUDE.md`，单文件上限 `maxBytes` 65536。**实测（V11）**：`$DSH_HOME/AGENTS.md` 的内容（含 `<!-- AskHuman:begin … -->` 标记）作为 `<system-reminder>` 用户消息送进模型，来源标注 `Instructions from: $DSH_HOME/AGENTS.md`；压缩后基线会重新注入。

### 4.10 持久化与历史 ✅

会话持久化 v4：`session.v4.jsonl.zstd`（+ `session.lock`），Node 24 的 `zlib.zstdDecompressSync` 或 `zstd` CLI 可解；投影缓存在 `storages/session_projcache`。会话事件也可通过 `sessionController.events/page` 以 JSON 取得（V4 / V9 实测，含 `turn/start`、`user/message`、`tool/call`、`tool/result`、`session/title`、`approval/*`、`job/*`）。标题由 dsh 自己用 LLM 生成（`session/title` 事件，`headless` 不生成，显示「未命名」）。

### 4.11 其他宿主事实 ✅

- 技能从真实的 `~/.claude/skills` 读取（模型请求里能看到用户现有技能列表）。
- 遥测可用 `DSH_TELEMETRY_MODE=DISABLED` 关闭。
- `approval.policy`：`ask`（默认，无答复器则 fail-closed 为 `unavailable`）/ `never`。

### 4.12 Web 鉴权与「第三方做法」✅

`dsh web` 每次启动生成一个令牌，打印在 `dsh web: http://127.0.0.1:<port>/?token=…`，首次访问后换成签名 Cookie；令牌不出现在 `DSH_WEB_URL`，也不进模型上下文。外部程序想驱动同一套会话 API，要么抓浏览器 Cookie 库、要么截取启动输出，两者都依赖易变的外部细节。**进程内插件**则直接持有 `sessionController` / `connection`（`connection.authenticatedUrl(base)` 可生成带令牌的链接），无需任何凭据，并且能拿到外部拿不到的事件（`tools/pre-execute`、`agent/turn-stopping`、`approval/request`）。结论：我们要做的事和第三方本质相同（驱动会话 API），但从**信任边界内侧**做，不走抓 Cookie。

## 5. 实测记录（均为本机、mock 模型、隔离 `DSH_HOME`）

> V = 本轮（2026-12-11 下午）新增实测；E = 之前轮次的实测，结论并入此表。

| ID | 问题 | 方法 | 结果 | 结论 |
|---|---|---|---|---|
| E1 | bash 超时语义 | `timeoutMs` 小于命令耗时；覆盖 `bash-sandbox`（8000 / 20000）观察 | 超时 → 转后台作业，不杀；请求值超过 `maxTimeoutMs` 被静默钳制（20000 ms 准点转后台） | ✅ §4.6 |
| E2 | MCP 超时 | 两个 stdio 桩，`toolCallTimeoutMs` 默认 vs 120000，`slow_ask(75s)` | 默认 60 s 准点 `Request timed out` + `notifications/cancelled`；120000 的在 75 s 正常返回 | ✅ §4.7 |
| E3 | 沙箱对 AskHuman CLI 的影响 | bash 内写 `~`、`$TMPDIR`、`/private/tmp`、连 unix socket / TCP、跑 `AskHuman` | 写 `~` 被拒；`$TMPDIR`、`/private/tmp` 可写；socket / TCP 通；`AskHuman away status` 正常；`AskHuman --show-last` 因写 state 失败 | ✅ §4.8 |
| E4 | 事件面、身份环境、续步 | headless + 插件：`agent/turn-stopping` 里 `steer` | `DSH_SESSION_ID/PROFILE/HOME/SHELL` 可见；`steer` 让回合多走一步（`second final after steer`） | ✅ §4.4 |
| V1 | 插件加载 | home 补丁 `insert` 绝对路径 `.mjs` | headless 与 web 都加载；改插件需重启 | ✅ §4.2–4.3 |
| V2 | 任务在 dsh 界面是否可见 | web profile 插件内 `sessionController.create` + `prompt`，浏览器读侧栏 DOM + 截图 | `workspaceId` 创建：**实时**出现在项目分组、带「进行中」转圈、自动生成标题、结束变「已完成」（无需刷新）；仅 `cwd` 创建：落在「未分组」；空白会话不显示 | ✅ **满足 D3**，但必须用 `workspaceId` |
| V3 | `dsh headless` 起的任务是否可见 | 界面打开时另起 `dsh headless`（同 `DSH_HOME`） | 已打开的界面**不会实时出现**；刷新后出现在「未分组」，标题「未命名」 | ✅ headless 达不到 D3，不作为新建任务路线（§6.6） |
| V4 | 插话与停止 | 运行中 `prompt(mode:'steer')`，再 `cancel` | 插话进入 `next-step` 队列（`placement: steering`），在下一个 step 边界送达（不打断进行中的模型请求）；`cancel` → `turn/end {aborted, user}`，未送达的插话留在队列里 | ✅ 与 AskHuman「插话 / 停止」语义吻合 |
| V5 | MCP 服务进程能拿到什么 | 桩记录 `tools/call` 与启动信息；插件 `tools/pre-execute` 同时记录 | 无 `_meta`；`DSH_*` 被清洗；`ppid` = 宿主进程；`pre-execute` 能看到同一调用的已解析 `arguments` 与会话 id | ✅ 旁路绑定可行（§6.4） |
| V6 | MCP 注入方式 | `mcpManager.register(..., {toolCallTimeoutMs: 3600000})`；home 补丁 `insert` 一个 `dsh-mcp-client` 行 | 两种都 `connected`，调用成功（`stubrow answered after 2s`） | ✅ 补丁行可覆盖所有 profile |
| V7 | 子 agent 如何识别 | 模型调用 `subagent` 工具，插件记录子 agent 的 `agent/created` 与其 `bash` 的 `pre-execute` | 子 agent id 是裸 UUID，`header = {origin:'subagent', parentSession:'session-…', delegationDepth:1}`，`options.subagentDepth:1`；根会话无 `origin` | ✅ 守卫可做（§6.7） |
| V8 | 受管授权是否可行 | 两个会话各跑「写 `~/.dsh-lab-outside`」：一个不授权，一个 `registerWritableRoot(agent.session, dir)` | 无授权：`Operation not permitted`；有授权：`exit=0`、文件落盘 | ✅ §4.8 |
| V9 | 作业转后台后是否唤醒 | `timeoutMs:3000` + `sleep 8`；模型在转后台后直接结束回合 | 3 s 转后台、回合结束；8 s 作业完成 → `job/settled` → 通知消息入队 → **自动开新回合**，输出（即 AskHuman 的答案）送达 | ✅ 默认配置下也不会丢答案 |
| V10 | 24 h 前台是否成立 | home 补丁 `bash-sandbox {timeoutMs:60000, maxTimeoutMs:90000000}`；`timeoutMs:86400000` + `sleep 75` | 75 s 前台返回 `long-done`，没有转后台（超过出厂 60 s 仍在前台） | ✅ CLI 模式的核心前提成立 |
| V11 | 规则链 | `$DSH_HOME/AGENTS.md` 写入带标记的文本，新会话看模型请求 | 以 `<system-reminder>` 用户消息注入，标记完整保留 | ✅ §4.9 |
| V12 | 控制面事件 | 记录 `api-session/*`、`agent/*` | `added / status(true→false) / activity` 与 `agent/created(startup|resume)`、`agent/status(running|idle)` 都按预期触发 | ✅ 生命周期上报的数据源 |
| V13 | 插件能否充当审批答复器 | 插件注册 `approval/request` 答复器，分 allow / reject / delegate 模式；用 `sandbox_permissions:'danger-full-access'` 的升级重试触发审批。先**不带** prepend，再改成 `ctx.on('approval/request', fn, true)`（**带 prepend**）各跑一轮 | **不带 prepend**：监听一次都没被调用，会话停在 `approval/asked`、`pendingInput=['approval']`、`running:true`（界面答复器先接住并一直挂起）。**带 prepend**：先于界面被调用，拿到 `{agent, toolName, callId, reason, displayReason(8 种语言), signal}`（**不含工具参数**）；返回 `'allowed-once'` → `approval/decided allowed-once`，被升级的命令真执行（`second-exit=0`），回合正常结束；返回 `'rejected'` → `approval/decided rejected`，工具收到 `SandboxEscalationError`（「用户拒绝升级…」），回合正常结束；`pendingInput` 回到空 | ✅ 接管可行（§5.1）；🔶 与界面并行、先答先赢的共存方式待设计 |

### 5.1 审批答复器实测（V13）补记

- **外部可观测**：`sessionController.state().pendingInput` 能区分 `approval | question | other`，这是 dsh 原生的「在等人」信号，可直接用于 AskHuman 的状态展示 / 提醒，不需要猜。
- **外部可答复**：必须用 **prepend** 注册，否则界面自带的答复器先接住请求、插件监听没有机会介入（实测）。prepend 之后插件答复器先于界面被调用，返回 `'allowed-once'` / `'rejected'` 都被 dsh 正确执行（实测，含 `approval/asked → approval/decided` 审计事件与被拒后的 `SandboxEscalationError`）。
- **不含工具参数**：审批请求只带 `toolName / callId / reason`，要在 AskHuman 里展示「要批准的命令」，插件需要在 `tools/pre-execute`（或 `tool/call` 事件）按 `callId` 记下参数，再关联展示（文档明确这是设计如此）。
- **未验证**：(1) 与界面并行（人在 dsh 界面点或在手机点，先答先赢）的撤销语义——prepend 监听若自己 `await` AskHuman，则不会调 `next()`，界面就不会弹审批；若同时调 `next()`，需要设计「另一端答复后如何撤回对端」；(2) headless（没有界面答复器）的行为，按文档应由插件答复器接管，未实测；(3) `never` 策略下请求在服务内被确定性拒绝，答复器不会被调用（文档）。
- 因此权限转发在 dsh 上是 **可做、关键接缝已实测**；已确认纳入（D10），形态见 §6.10。

## 6. 设计（已由用户确认：整体见 D6，新建任务路线见 D14–D16）

### 6.1 受管产物

| 产物 | 位置 | 内容 |
|---|---|---|
| 规则块 | `$DSH_HOME/AGENTS.md`（缺省 `~/.dsh/AGENTS.md`） | 与其他家族同款 `AskHuman:begin/end` 受管标记，CLI / MCP 两个变体 |
| 插件 | AskHuman 自己的目录（如 `~/.askhuman/integrations/dsh/`）下生成的 `.mjs` | 事件上报、控制、守卫、授权、绑定（§6.3–6.9） |
| 补丁区块 | `$DSH_HOME/cordis.patch.yml` 里 `# AskHuman:begin/end` 包住的区块 | `insert` 插件行；CLI 模式：`bash-sandbox` 覆盖；MCP 模式：`dsh-mcp-client` 行 |

补丁区块要处理的冲突态：用户自己已有针对 `bash-sandbox` 的补丁行（id 命中会整体替换 config，必须检测并报「冲突」，沿用 Antigravity 规则的 `Conflict / NeedsRepair` 语义，而不是静默覆盖）。

### 6.2 模式语义

- `None`：移除上述全部受管产物（含插件文件与补丁区块）。
- `Cli`：规则 CLI 变体 + `bash-sandbox: {timeoutMs: 60000, maxTimeoutMs: ≥ 86400000}`（只抬上限、不改默认，避免普通命令卡 24 h）+ 插件。
- `Mcp`：规则 MCP 变体 + `dsh-mcp-client` 行（`serverName: askhuman`、`toolCallTimeoutMs: 86400000`）+ 插件（含 MCP 绑定旁路）。
- 两种模式都不需要改用户的 profile 级补丁，也不碰设置页写入的内容。

### 6.3 CLI 模式

模型在 bash 工具里运行 `AskHuman`，规则里要求 `timeoutMs: 86400000`（dsh 的参数名是 `timeoutMs`，规则文案按家族渲染）。会话身份：`agents/detect.rs` 新增 dsh 探测（`DSH_SHELL=1` 且有 `DSH_SESSION_ID`），再沿进程链找到宿主进程作为 pid。**沙箱**：插件在 `agent/created`（每个来源：startup / resume / clear / compact）为根会话注册 AskHuman 状态目录的可写授权（V8）；子 agent 会话按设计拿不到授权，也不应该调用 AskHuman（§6.7）。授权范围：**最小授权**（D8）——实现期先在 Dev Instance 里实测 CLI 主路径到底写哪些文件，只授这些最小子目录；授权对象是模型执行的任意命令都能写的目录，所以不授整个 `~/.askhuman`。

### 6.4 MCP 模式与会话绑定

MCP 服务进程看不到会话身份（§4.7），所以沿用 **Grok 的旁路绑定**：插件在 `tools/pre-execute` 里对 `mcp__askhuman__*` 调用，把 `{session_id, 工具入参的规范化 SHA-256, 宿主 pid, 时间戳}` 登记到 AskHuman 守护进程；MCP 处理函数收到调用后，按「入参哈希 + 父进程链命中宿主 pid」认领（V5 验证了两端数据都具备）。MCP 模式无沙箱问题（MCP 服务进程由宿主直接拉起，不在 bash 沙箱内）。

### 6.5 生命周期与注册表

插件把 `agent/created / agent/status / agent/disposed` 与回合边界以 `AskHuman __agent-hook dsh <event>` 上报（沿用 Pi 扩展的每事件 spawn 模式）；注册表条目的 pid 取**宿主进程 pid**（Desktop / Web 里一个宿主多个会话，存活判定 = 宿主 pid 存活且未收到 `disposed`）。标题 / cwd / 模型取自 `session.header` 与 `projections`（web / desktop 另可用 `api-session/*`）。子 agent 条目挂到 `parentSession` 之下。

### 6.6 新建任务（界面可见，D3；路线与体验要与其他家族一致，D14）

**其他家族现状（读自 `agent_start.rs` / `agent_launch.rs` / 各 `*_desktop/launch.rs`）**：

| 家族 | 路线 | 「桌面路线」何时可用 | 「终端路线」何时可用 |
|---|---|---|---|
| Claude Code / Grok / Pi | 只有 CLI（终端） | —（没有） | CLI 可执行文件已检测到 + 集成就绪 |
| Codex | Desktop App / CLI | App 已安装且可控（**不要求已运行**；按 App 版本走 IPC 或 queue 传输） | CLI 已装 + 集成 + 生命周期追踪就绪 + 终端可用 |
| Cursor | Agents 窗口 / CLI | **要求 Cursor 已在运行**（恰好一个进程，且 Inspector 或 Molten 守护进程可用；否则「App 未运行」等原因） | 同上 |
| Antigravity | App（sidecar）/ CLI | App 已安装且允许 sidecar（没有 sidecar 连接时守护进程会自己拉起控制 sidecar 与 App） | 同上 |

共同规则：

- **同一条判定**：`agent_start::startable / route` 是设置页就绪矩阵、`AskHuman doctor`、手机「新建任务」页、IM `/new` 共用的唯一规则，任何一处都不会一边说「不可启动」一边另一处能启动。
- **两条路线的家族**（Codex / Cursor / Antigravity）各有 `launch_preference`（`Desktop` | `Terminal`，默认 Desktop）；`select_target`：首选可用就用首选，否则自动用另一条，两条都不可用才是「不可启动」。Cursor 没开 App 时就自动落到终端路线，用户不需要先去打开什么。
- **终端路线**走「安全终端桥」：手机 / IM 的任务数据写入一次性私有记录，AppleScript 与登录 shell 只拿到 AskHuman 可执行文件的绝对路径和一个不透明 token，helper 认领记录后拼出 Agent 命令行；用户看到的是一个真实终端窗口里的 Agent。

**dsh 沿用同一模型（D14，细节已由用户确认：终端路线跑 `dsh web` 见 D15，提供偏好设置见 D16）**：

- 两条路线：
  - **宿主路线**：已运行并已向 AskHuman 注册的宿主（Desktop App，或用户自己起的 `dsh web`）。任务在该宿主内由插件创建，实时出现在 dsh 界面（V2）。
  - **终端路线**：`dsh` CLI 已装且集成就绪。经安全终端桥开一个终端窗口运行 `dsh web`（浏览器自动打开 dsh 界面）；宿主起来后插件向 AskHuman 注册，**任务载荷经 §6.8 的订阅连接下发、不进命令行参数**，在新宿主内创建并显示。关掉这个终端窗口，宿主与其中的会话一并结束——与关掉其他家族的 CLI 终端一致。
- 判定：宿主路线可用 = 存在至少一个存活宿主且带 `sessionController`（与 Cursor「App 必须已在运行」同构）；终端路线可用 = `dsh` 可执行文件已检测到 + 集成已配置 + 终端可用（与 Claude / Grok / Pi 的 CLI 判定同构）。任一可用即「可启动」。**没有宿主时自动走终端路线**，所以只要装了 `dsh` 并启用了集成，手机 / IM / Mac 控制台都能启动 dsh 任务，不要求用户先打开 dsh。
- 偏好：与另三家一致提供 `launch_preference`（宿主 / 终端，默认宿主），首选不可用自动用另一条。
- `dsh headless` **不作为终端路线**：实测（V3）它的任务不会实时出现在界面里，达不到 D3。
- ❓ Desktop App 本机未安装、未验证：不假设 AskHuman 能拉起 Desktop。若实测 Desktop 可被拉起并自动注册为宿主（像 Codex / Antigravity 的 App 路线「已安装即可用」），再提议把宿主路线扩展为「已安装即可用」，由用户确认。

宿主内创建的具体做法：

- 路线：**宿主内创建**——插件收到 AskHuman 的「新任务」指令后，`workspaceRegistry` 解析 / 创建项目 → `sessionController.create({workspaceId})` → `prompt`（V2：实时出现在界面、带标题与进行中状态）。**必须用 `workspaceId`**，只给 `cwd` 会落进「未分组」。
- 手机 / IM「新建任务」页的选项来源：项目 = `workspaceRegistry.list()`；模型 / 推理强度 = `modelCatalog`；技能 = dsh 技能列表；权限（AgentDefault / Yolo）映射到会话的沙箱模式（`workspace-write` / `danger-full-access`）❓ 待实现时核对设置接口。
- 就绪判定见上（宿主路线 / 终端路线，任一可用即可启动）。

### 6.7 子 agent 守卫（已确认纳入，D9）

`tools/pre-execute` 里判定 `exec.agent.session.header.origin === 'subagent'`（或 `options.subagentDepth > 0`），对 AskHuman 调用（bash 命令解析，参考 Pi 扩展的 `isAskHumanCommand`；或 MCP 工具名 `mcp__askhuman__*`）返回 `deny` 并附原因。❓ `deny` 决策对象的精确形状（`PreToolDecision`）在实现阶段读 `dsh-tools/src/contracts.ts` 定稿。

### 6.8 插话 / 停止 / 续聊 / Stop 钩子

- 插话：`sessionController.prompt({mode:'steer'})`（web / desktop）或 `agent.steer()`（所有 profile，包括 headless / acp / sdk）。
- 停止：`sessionController.cancel` 或 `agent.cancel({kind:'hook', reason})`。
- 续聊（agent 空闲时收到新消息）：`prompt({mode:'queue'})` / `agent.followup`。
- Stop 钩子（agent 想结束时由 AskHuman 询问是否继续）：`agent/turn-stopping`（awaited）里按 AskHuman 的答复决定是否 `agent.steer()`（E4 已验证可强制多走一步）。
- 控制通道方向（AskHuman → 插件）：**长连接订阅，不轮询**（D7）。插件在宿主里常驻一个 `AskHuman` 子进程，向守护进程订阅本宿主的所有会话，守护进程把插话 / 停止 / 续聊 / 新任务 / 审批答复等一次性操作推过来，插件执行后回报结果；宿主内所有会话共用这一条连接，宿主退出（子进程的 stdin 关闭）即断开并由注册表判定存活。Pi 的先例是每 1.5 s 轮询 `__agent-control`，同时兼作存活租约；dsh 不沿用，但要保留其语义：操作一次性（持久化的 journal，已消费的 id 不重放）、带 generation / pid 防串线。订阅式控制是新机制，需要在守护进程侧新增订阅端点与断线重连 / 去重处理。

### 6.9 上下文恢复

规则块在压缩后会被 dsh 作为基线重新注入（文档：压缩后基线重发；V11 验证首次注入）。Claude / Codex 额外在 `SessionStart(compact)` 注入一句「去执行 `AskHuman --show-last`」；dsh 对应的做法是 `agent/created {source:'compact'|'resume'}` 时 `agent.inject(...)`。❓ `inject` 的送达时机与压缩触发的端到端行为未实测（需要构造压缩场景），实现阶段补测。

### 6.10 权限转发（已确认纳入，D10）

dsh 文档里有「人或机器答复器」接缝（`approval/request` waterfall，返回 `'allowed-once' | 'rejected' | 'cancelled' | 'unavailable'`）。与现状一致的是：**只有 Claude Code 与 Codex 接了权限转发，其余四家没有原生 hook 所以没接**（D5）。dsh 有这个接缝，实测（§5.1）：插件答复器必须用 **prepend** 注册才会先于界面被调用，之后 `allowed-once` / `rejected` 都被正确执行；审批请求不含工具参数（需按 `callId` 从 `tools/pre-execute` 关联）；与界面并行共存（先答先赢）的撤销语义未验证。

**已确认纳入（D10）**。形态：插件以 prepend 注册答复器；在 `tools/pre-execute` 里按 `callId` 记下工具参数，收到审批请求时把「工具名 / 理由 / 命令内容」经 §6.8 的订阅连接交给守护进程，在弹窗 / 手机 / IM 上提问，用户答复后返回 `'allowed-once'` 或 `'rejected'`。**实现的第一步先验证并行共存**：人在 dsh 界面点与在 AskHuman 里点谁先谁生效、另一端如何撤回（`req.signal` / `next()` 的语义、`pendingInput` 回落）；若验证表明无法做到可接受的并行体验，**回来问用户**再定形态，不自作主张改成别的方案。headless（没有界面答复器）按文档应由插件答复器接管，实现期一并实测。

### 6.11 历史 / 转录 / 标题

优先用 `sessionController.events/page`（JSON、不依赖磁盘格式版本）经插件按需拉取；备选直接解 `session.v4.jsonl.zstd`（需要给 Rust 侧加 zstd 依赖，且绑定 dsh 的内部格式版本）。标题取 `projections.title`。

### 6.12 检测、设置、卸载、诊断

- 就绪探测：`dsh` 可执行文件、`$DSH_HOME` 解析、Node 版本（只用于展示与诊断，**不设版本门槛**，D11）。
- 设置页：与其他家族同构的模式开关与状态（已装 / 过期 / 冲突）；`AskHuman doctor` 与 iOS「就绪矩阵」同步增加 dsh。
- 兼容性护栏（D11）：**只做能力探测，不绑定版本，不因版本号主动关闭功能**。插件启动时探测所需服务与事件（`agents`、`sessionController`、`sandboxPolicy`、`mcpManager`、`approval`、各事件名与关键方法是否存在、行为自检能做到的就做），探测通过就启用——包括比本规格验证过的更新的版本；探测失败只降级对应的那一项，并说明具体缺了什么能力，**绝不阻断 ask 本身**。向守护进程回报「能力清单（逐项通过 / 缺失及原因）+ dsh 版本（仅展示）」供设置页与 `doctor` 展示。

### 6.13 测试面（首版即交付）

沿用本次实测的脚手架做 E2E 夹具：mock OpenAI 兼容模型（按提示词选脚本，支持延迟 / 工具调用）、隔离 `DSH_HOME`、`dsh headless` 与 `dsh web` 两个宿主、命令文件执行器。覆盖：补丁 / 规则的安装 / 卸载 / 幂等 / 冲突、CLI 24 h 前台、MCP 24 h 与绑定、沙箱授权、生命周期事件、插话 / 停止 / 续聊 / Stop 钩子、新建任务（界面可见）、子 agent 守卫、权限转发、能力探测与降级（含「新版本探测通过即启用」）。夹具以仓库内文件的形式入库（D13），CI 默认跑一个已知可用版本；对最新版另跑一份漂移回归，**只用来提前发现问题，不影响产品运行时的行为**。真实 Desktop App 的验证放到 §9。

## 7. 与「第三方做法」的取舍（回答用户疑问）

见 §4.12。要点：不是「不能用」，而是「官方给了更好的进程内接缝」；我们做的仍是同一件事（驱动会话 API），只是不依赖浏览器 Cookie 与每次启动都变的令牌。

## 8. 待决问题与结论

| # | 问题 | 选项 | 结论 |
|---|---|---|---|
| Q1 | 插件如何投递 | (a) AskHuman 生成并托管 `.mjs`，由 home 补丁引用（已实测可加载）；(b) 发 npm 包走 dsh 插件管理器 | ✅ **已定（D6）：(a)**，与 Pi 扩展同构，不依赖发布流程与网络 |
| Q2 | AskHuman → 插件的控制通道 | (a) 沿用 Pi 的 `__agent-control` 轮询：约 1.5 s、每个存活会话一路 spawn，这个轮询同时是存活租约（`ControlStore.peers`），现有存储里有 Pi 专用逻辑需要泛化；(b) 插件在宿主里常驻一个 `AskHuman` 子进程，与守护进程保持**长连接订阅**，由守护进程推送（宿主内所有会话共用一条；守护进程已有「阻塞提问保持长连接」的先例，但订阅式控制是新机制，工程量更大） | ✅ **已定（D7）：(b) 长连接订阅**（用户选择；仓库原则要求轮询类方案须经用户明确批准，用户没有批准轮询） |
| Q3 | MCP 会话绑定 | (a) 沿用 Grok 的旁路绑定（§6.4）；(b) 插件直接注册原生工具，绕开 MCP | ✅ **已定（D6）：(a)**，复用既有机制，仍是真正的 MCP 模式 |
| Q4 | 没有存活宿主时「新建任务」 | 原提案 (a) 只认已运行宿主、没有就判不可启动；(b) 自动拉起宿主；(c) 退回 `dsh headless` | ✅ **已定（D14–D16）**：用户否决了「没有宿主就判不可启动」，要求与其他家族体验一致；改为「宿主路线 + 终端路线 + 偏好 + 自动回退」，终端路线跑 `dsh web`，提供偏好设置，见 §6.6 |
| Q5 | CLI 模式的沙箱授权范围 | (a) `~/.askhuman` 整个目录；(b) 只授 `~/.askhuman/state`（先用 Dev Instance 实测 CLI 主路径到底写哪里）；(c) 不授权，设置页提示「dsh 沙箱下请用 MCP 模式」 | ✅ **已定（D8）：最小授权（(b) 的思路）**——只授 AskHuman CLI 实际要写的最小子目录，实现期先实测写盘集合；不授整个 `~/.askhuman`，也不放弃 CLI 模式 |
| Q6 | 是否纳入「子 agent 守卫」与「权限转发」 | 子 agent 守卫：dsh 能原生识别子 agent（V7）；权限转发：prepend 答复器已实测可接管并正确执行（V13 / §5.1），未验证的是「与界面并行、先答先赢」的撤销语义和 headless | ✅ **已定（D9 / D10）：两项都纳入**；权限转发的并行共存在实现第一步先验证，不成立则回来问用户（§6.10） |
| Q7 | 默认推荐模式 | CLI / MCP | 🔶 我给的默认：设置页文案推荐 MCP（无沙箱问题、超时可配），CLI 同样完整提供；用户在确认整体设计时未异议（D6），实现时按其他家族设置页的惯例落地 |
| Q8 | 最低支持版本与预览期策略 | 原提案：固定到 0.2.x 并钉版本 | ✅ **已定（D11）：不绑定版本**，只做能力探测，探测通过就启用（包括新版本），探测失败只降级对应一项并说明原因；不设版本门槛 |

## 9. 风险与未验证项

- ❓ **Desktop 版**：本机未安装。需确认它是否同样读取 `$DSH_HOME/cordis.patch.yml`、`desktop` profile 是否带 `sessionController / workspaceRegistry / mcpManager`、`DSH_HOME` 是否与 `dsh web` 共用。
- ❓ **Windows**：`pwsh-sandbox` 忽略额外可写目录授权，CLI 模式在 Windows 上可能写盘失败；dsh 的 Windows 行为整体未验证。
- ❓ **AskHuman CLI 主路径写哪些文件**：E3 只证明了 `--show-last` 写 state 会失败；`ask` 主路径的写盘集合需用 Dev Instance 实测（决定 D8 的具体授权目录）。
- ❓ 压缩 / 续聊场景下 `agent/created(compact|resume)` + `agent.inject` 的端到端行为。
- 🔶 多宿主并存（Desktop 与 `dsh web` 同时运行、各加载一份插件）：注册表按宿主 pid 区分，需要在实现期测。
- 🔶 `bash-sandbox` 补丁与用户自有补丁冲突、home 补丁文件被用户手改后的受管区块修复。
- 🔶 dsh 预览期 API 漂移：运行时只做能力探测 + 降级，**不绑定版本**（D11）；用夹具对最新版做漂移回归，只用来提前发现问题。
- 🔶 订阅式控制通道（D7）是新机制：断线重连、一次性操作去重（journal）、宿主崩溃后的注册表清理，都要设计与测试。
- 🔶 终端路线（§6.6）要在安全终端桥里新增 dsh 的启动形态（终端里跑 `dsh web`，任务载荷经订阅连接下发而不进命令行参数）；`dsh web` 的端口选择、同一 `DSH_HOME` 下多个宿主并存也要实测。
- 🔶 授权 `registerWritableRoot` 要求目录存在且不是符号链接：`~/.askhuman` 若被用户做成符号链接需要降级提示。

## 10. 实施顺序（整体设计已确认；以下是内部开发顺序，**不是分期交付**——D1 要求首版一次交付完整能力）

0. 本规格单独提交（D13）→ 基于该提交创建独立 Dev Worktree（D12）→ 把实验脚手架整理入库为 E2E 夹具。
1. 受管产物与补丁区块（规则 / 补丁 / 插件文件）的安装、卸载、冲突检测与 Rust 单测。
2. 插件主体 + `__agent-hook dsh` + 订阅式控制通道（D7）+ 注册表接入 + 沙箱最小授权（D8，先实测 CLI 主路径写盘集合）。
3. CLI 模式端到端（含 24 h 与沙箱）→ MCP 模式端到端（含绑定）。
4. 新建任务（§6.6：宿主路线 + 终端路线，界面可见）+ 手机 / IM 选项来源。
5. 子 agent 守卫（D9）、权限转发（D10，先验证并行共存）、上下文恢复。
6. 设置页 / iOS / 文档 / `doctor` / 多语言；真实 Desktop 验证（需要你的机器）。

**待办（本文件之外）**：实验脚手架 `/private/tmp/dsh-lab/` 保留，设计确认后整理入库（D13）；实验用的后台作业已全部停止；我留在你家目录的 `~/.dsh-lab-outside`（3 个沙箱写入测试小文件）因自动审查拦了递归删除，等你批准后再删。
