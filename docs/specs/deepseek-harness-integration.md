# DeepSeek Harness（dsh）接入规格

> 2026-12-13 · **已实现并通过合并前审查**。新增合并弹窗复验、日常环境 Flash 实测、交接转录核对和纯帮助超时检查修复（§11.5–11.10）。D6–D20 和 §8 Q9–Q16 已定稿。真实 `dsh web` 和 AskHuman 在隔离实例中完成联调，覆盖原生提问、权限转发、标题回写、子 Agent 守卫和手动压缩后的恢复提醒（§11）。Desktop App、`dsh headless`、Windows 和 Linux 仍待验证（§9）。
> 适用：`@deepseek-ai/dsh@0.2.2-rc.5`（Node ≥ 24.9；**预览版**，官方明确「产品功能与插件 API 会继续快速迭代」）· macOS。Desktop 版本机未安装、Windows 未验证，见 §9。
> 标记：✅ 已验证（源码 / 文档 / 本机实测）· 🔶 推断（有依据但未端到端验证）· ❓ 未验证（实现阶段由测试或真机实验覆盖）
> §11.1–11.4 的实验环境（§11.6 起使用用户授权的日常账号）：隔离的 `DSH_HOME=/private/tmp/dsh-lab/home`、本机回环 mock 模型（OpenAI 兼容）、无真实账号 / 模型 / 外网；**没有触碰用户的真实 `~/.dsh`、真实 AskHuman 实例或任何计费服务**。实验脚手架在 `/private/tmp/dsh-lab/`（本机临时目录）；其中可复用的部分已整理成仓库内的 E2E 夹具，见 §6.13。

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

- [x] **模式**：None / CLI / MCP 三态；设置页开关、状态（已装 / 过期 / 冲突）、卸载与重复安装幂等，与其他家族同构（§6.1–6.2；`dsh_plugin.rs` 单测 + `agents mode dsh …` 实测）
- [x] **CLI 模式**：规则块 + 24 h 前台（补丁抬 `maxTimeoutMs`，插件把超时不足的 AskHuman 命令拦回，单独查看 `--agent-help` 除外）+ 沙箱最小授权（D8）+ 会话身份探测（§6.3；真实宿主里实测：沙箱内 `--show-last` 与到守护进程的连接都可用）
- [x] **MCP 模式**：规则块 + `toolCallTimeoutMs` 24 h + 旁路会话绑定（§6.4；真实 `AskHuman mcp` 实测归属到会话）
- [x] **生命周期**：注册表、历史 / 转录 / 标题、手机与 Mac 控制台可见（§6.5、§6.11）
- [x] **控制**：插话 / 停止 / 续聊 / Stop 钩子，走长连接订阅、不轮询（D7，§6.8；续聊对空闲与已结束会话实测，已结束会话由宿主恢复）
- [x] **新建任务**：宿主路线 + 终端路线（`dsh web`）+ 偏好设置 + 统一就绪判定（设置页就绪矩阵 / `doctor` / 手机「新建任务」页 / IM `/new`）；任务在 dsh 界面里实时可见（D3、D14–D16，§6.6；宿主路线、暂存的终端路线、幂等重试都在真实宿主里实测）
- [x] **子 agent 守卫**（D9，§6.7；Node 夹具 + 宿主桩验证；真实 `dsh web` 实测见 §11.3）
- [x] **权限转发**（D10，§6.10）——**并行共存验证不成立**，实现的是「独占优先 + 回落」，按 D10 的约定回来问用户（D18，§8 Q10）
- [x] **上下文恢复**（压缩 / 续聊，§6.9；Node 夹具验证；真实 `/compact` 压缩后的端到端见 §11.3）
- [x] **能力探测与降级**，不绑定版本（D11，§6.12；`hello` 帧带逐项能力与缺失原因，设置页 / `doctor` 展示）
- [x] **检测 / 设置 / `doctor` / iOS 就绪矩阵 / 多语言 / wiki 文档**（§6.12；`docs/wiki/deepseek-harness-setup{,.en}.md`）
- [x] **E2E 夹具入库**（D13，§6.13）：`scripts/dsh-plugin.node-test.mjs`（21 项，无需安装 dsh）、`scripts/dsh-drift.node-test.mjs`（有 dsh 才跑的漂移检查）、各 Rust 单测；**真实宿主联调的脚手架（mock 模型 + `dsh web`）未入库**，原因见 §6.13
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
| D8 | CLI 模式的沙箱授权用**最小授权**：只授权 AskHuman CLI 实际要写的最小子目录；实现期先在 Dev Instance 里实测 CLI 主路径的写盘集合再定具体目录，**不**授权整个 `~/.askhuman`。**结果（§6.3）**：授权的只有 `paths::show_last_dir()`；`todo add/done` 要写含会话令牌与转录的 state 目录，不授权，由 dsh 自己的 `sandbox_permissions` 升级询问处理（§8 Q12） | 2026-12-11 用户（选 Q5 推荐项） |
| D9 | **纳入子 agent 守卫**（dsh 能通过会话头原生识别子 agent） | 2026-12-11 用户 |
| D10 | **纳入权限转发**；实现的第一步先验证「与 dsh 界面并行、先答先赢」的共存与撤销语义，**验证不成立则回来问用户**，不自作主张改形态 | 2026-12-11 用户 |
| D11 | **版本策略：只做能力探测，不绑定版本，不因版本号主动关闭功能。** 新版本只要探测通过就应当可用；探测失败只降级对应的那一项（并说明缺了什么能力），绝不阻断 ask 本身 | 2026-12-11 用户批注（「你可以做探测，但是不能绑定版本。比如说新版本有可能探测下来是可以用的，你就不应该主动的把功能关掉。」），取代我原先的「固定到 0.2.x、钉版本」 |
| D12 | 实现在**独立 Dev Worktree**，暂不配渠道预设（`dev preset list` 为空；手机 / IM 链路验证时再配） | 2026-12-11 用户 |
| D13 | 本规格**先单独提交**（只提交这一个文件，不夹带其他 WIP，不推送），Dev Worktree 基于该提交创建；实验目录 `/private/tmp/dsh-lab` **保留**，设计确认后整理入库作 E2E 夹具 | 2026-12-11 用户 |
| D14 | **新建任务的路线与体验要与其他家族一致**（用户：「我们其他的Agent是什么样？应该尽量保持一致的体验。」）：宿主路线 + 终端路线 + 偏好 + 自动回退，没有宿主时自动走终端路线，不要求用户先打开 dsh。其他家族的现状与 dsh 的模型见 §6.6 | 2026-12-11 用户（针对 Q4 的追问，R6） |
| D15 | 终端路线在终端里运行 **`dsh web`**（浏览器自动打开 dsh 界面，任务在宿主内创建、实时可见）；**不用** `dsh headless`（V3：界面不实时显示，不满足 D3） | 2026-12-11 用户（选推荐项） |
| D16 | 提供「新建任务默认路线」偏好设置（宿主 / 终端，默认宿主，首选不可用时自动用另一条），与 Codex / Cursor / Antigravity 一致 | 2026-12-11 用户（选推荐项） |
| D17 | **接管 dsh 自带的提问工具**（`ask_user_question`）：插件以 prepend 注册 `user-questions/request` 答复器，把问题交给 AskHuman（弹窗 / 手机 / IM），答案以 `{answers}` 回传；卡片被关闭则 `throw` 一段说明让模型可以再问；approval 类卡片（归权限转发）与带倒计时的提问（归持倒计时的客户端）不接管；AskHuman 不可答复时 `next()` 回落。设置页开关「接管原生提问工具」，默认开。与 Claude Code 的同名能力同构（R1：全家族一致） | 实现期补充（§3 原把它标为「另议」）；**已定稿**（§8 Q9） |
| D18 | **权限转发的共存方式 = 独占优先 + 回落**，不做「与 dsh 界面并行、先答先赢」。D10 要求先验证并行共存、不成立就回来问用户：验证结果见 §6.10（并行会让 dsh 留下过期的 `pendingInput: ['approval']`）。当前实现：插件的答复器先于界面被调用并独占作答，AskHuman 不可答复时 `next()` 交还 dsh 自己的界面 | 实现期验证结果，**已定稿**（§8 Q10） |
| D19 | 设置页 / `agents mode` 对 dsh 推荐 **CLI**（实现里 `recommended: Mode::Cli`），而本规格 §8 Q7 当初的默认是推荐 MCP。理由：CLI 的会话归属是精确的（命令行在会话自己的环境里运行，带 `DSH_SESSION_ID`），MCP 要靠旁路绑定；24 h 超时两种模式都成立（实测）。两种模式功能同等完整 | 实现期决定，**已定稿**（§8 Q11） |
| D20 | **会话标题与其他家族一致**（`main` 合入「会话标题同步」，`docs/specs/session-title-sync.md`，之后补的一致性项）：dsh 纳入每 Agent 的开关（`sessionTitle.perAgent.dsh`，默认开）、托管协议里的命名规则、CLI `agents title` 与 MCP `set_session_title`（会话绑定沿用既有路径）。**原生回写走宿主链路**：新增宿主命令 `title`，插件调用 `sessionController.rename({sessionId, title})`（等同在 dsh 里手动改名：追加来源为 `user` 的 `session/title` 事件，dsh 自己的自动命名随之停止）；`abilities.title` 由插件探测宿主有没有 `rename`，不看版本（D11）；等级 **L2 实时**（`native_title::level`），没有可用宿主时记 `Skipped`，标题仍在 AskHuman 与终端里显示。细节见 §6.11 | 实现期补充（用户只要求「与所有 Agent 一致」，没有逐项点名这一条），**已定稿**（§8 Q16） |

## 3. AskHuman 现状对照（读自代码，2026-12-11）

| 能力 | Claude Code | Codex | Cursor | Grok | Pi | Antigravity | dsh（已实现） |
|---|---|---|---|---|---|---|---|
| 可选模式 | None / CLI / MCP | None / CLI / MCP | None / CLI / MCP（MCP 超时写死约 60 s，实际偏向 CLI） | None / MCP（CLI 被排除：Composer 的 CLI 会自动后台化） | None / CLI（扩展） | 受管插件，CLI / MCP（CLI「不推荐」：App 默认沙箱可能拦命令行调用） | None / CLI / MCP |
| CLI 超时放行 | hook 改写 timeout | 无超时 hook | hook 改写 timeout | — | 扩展改写 bash timeout | 无 | **受管补丁抬 `maxTimeoutMs`**（原生，无需 hook） |
| MCP 24 h 超时 | 写入 MCP 配置 | 写入 | ✗ 无法控制（约 60 s 写死） | 写入 | — | 写入 | **`toolCallTimeoutMs` 可配**（§4.7） |
| 生命周期 / 注册表 | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| 停止 / 插话 / 续聊 | ✓ | ✓ | ✓ | ✓ | ✓（扩展轮询 `__agent-control`） | ✓ | ✓（原生 `steer` / `cancel`） |
| 权限转发 | ✓ | ✓ | ✗ | ✗ | ✗ | ✗ | ✓（prepend 答复器；独占优先 + 回落，§6.10） |
| 子 agent 守卫 | ✓ | ✓ | ✗ | ✗ | ✗ | ✗ | ✓（§6.7，原生可识别） |
| 提问转发（agent 自带提问） | ✓ | ✗ | ✗ | ✗ | ✗ | ✗ | ✓（`user-questions/request`，§6.14，D17） |
| 上下文恢复 | CLI+MCP | CLI+MCP | MCP（绑定） | MCP（绑定） | ✗ | ✗ | ✓（§6.9） |
| 会话标题写进 Agent 自己的界面（`native_title::level`） | L1 稍后（下一条消息） | L1 稍后（`thread/name/set`） | L2 实时（`SetSessionTitle`） | L0 无通道 | L0 无通道 | L2 实时（LS `UpdateConversation`） | **L2 实时**（宿主 `sessionController.rename`，§6.11，D20） |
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
| 规则块 | `<dsh home>/AGENTS.md` | 与其他家族同款 `AskHuman:begin/end` 受管标记，CLI / MCP 两个变体 |
| 插件 | `<dsh home>/askhuman/plugin.mjs`（AskHuman 生成；能力开关以 JSON 嵌在 `ASKHUMAN_CONFIG_BEGIN/END` 标记注释之间，像 Pi 扩展；只在内容变化时重写） | 事件上报、控制、守卫、授权、绑定、提问与权限接管（§6.3–6.14） |
| 补丁区块 | `<dsh home>/cordis.patch.yml` 里 `# AskHuman:begin DO NOT EDIT (managed by AskHuman)` … `# AskHuman:end` 包住的区块 | `askhuman-plugin` 行（`insert` 插件的绝对路径）；CLI 模式：`bash-sandbox`（Windows 为 `pwsh-sandbox`）行，restate `timeoutMs: 60000` 并把 `maxTimeoutMs` 抬到 `86400000`；MCP 模式：`askhuman-mcp` 行（`@deepseek-ai/dsh-mcp-client`，`serverName: askhuman`、`transport: stdio`、`command` 为 AskHuman 可执行文件、`args: [mcp]`、`startupTimeoutMs: 30000`、`toolCallTimeoutMs: 86400000`） |

`<dsh home>` = `~/.dsh`，或正在处理的额外配置目录（`AskHuman agents profile add dsh <dir>`）。AskHuman **不读取环境变量 `$DSH_HOME`** 来定位安装位置——与 `CODEX_HOME` 等其他家族同款；自定义 home 的用户把目录登记为额外配置目录即可。

补丁区块要处理的冲突态（实现于 `dsh_plugin::patch_conflict`）：区块**之外**已有 id 为 `askhuman-plugin` / `askhuman-mcp` / `bash-sandbox`（Windows `pwsh-sandbox`）的行（id 命中会整体替换 config）、顶层不是块式列表、含 YAML 文档标记（`---` / `...`）时报「冲突」并原样保留文件，不合并、不静默覆盖。补丁文件按文本编辑（仓库没有 YAML 库），只改受管区块。

### 6.2 模式语义

- `None`：移除上述全部受管产物（含插件文件与补丁区块）。
- `Cli`：规则 CLI 变体 + `bash-sandbox: {timeoutMs: 60000, maxTimeoutMs: ≥ 86400000}`（只抬上限、不改默认，避免普通命令卡 24 h）+ 插件。
- `Mcp`：规则 MCP 变体 + `dsh-mcp-client` 行（`serverName: askhuman`、`toolCallTimeoutMs: 86400000`）+ 插件（含 MCP 绑定旁路）。
- 两种模式都不需要改用户的 profile 级补丁，也不碰设置页写入的内容。

### 6.3 CLI 模式

模型在 bash 工具里运行 `AskHuman`，规则里要求 `timeoutMs: 86400000`（dsh 的参数名是 `timeoutMs`，规则文案按家族渲染）。会话身份：`agents/detect.rs` 新增 dsh 探测（`DSH_SESSION_ID` 环境变量，`DSH_SHELL=1`），再沿进程链找到宿主进程作为 pid。

**24 h 前台（实现）**：补丁抬 `maxTimeoutMs` 后，工具入参是冻结的、插件**不能改写** `timeoutMs`，所以插件在 `tools/pre-execute` 里对「是 AskHuman 命令（识别 `AskHuman` / `humaninloop` / 可执行文件名，含 `env X=1` 前缀与 `&&` / `;` / `|` 分段）且 `timeoutMs` 不足 24 h」的 bash 调用返回 `deny`，原因里写明「用 `timeoutMs: 86400000` 重试」（真实宿主里实测：先被拦、改成 86400000 后通过）。单独执行 `--agent-help` 不等待人，免于这项检查。支持的展示管道与边界见 §11.10。

**沙箱授权（D8 的结果）**：插件在 `agent/created`（每个来源：startup / resume / clear / compact）为根会话调用 `sandboxPolicy.registerWritableRoot`（V8）；子 agent 会话拿不到授权，也不该调用 AskHuman（§6.7）。授权范围按 D8 实测后定为**只有 `paths::show_last_dir()`**：用 Seatbelt 真实配置逐文件跟踪 CLI 的写盘集合——提问（含附件）、`--whats-next`、`--agent-help`、away 命令都不写盘；`--show-last` 把长文本完整存进自己的目录，这就是它需要的全部授权。`todo add/done` 同样要写 state 目录，但该目录里有会话令牌与转录，**不能**让沙箱里的命令随意改写，所以不授权：待办写入走 dsh 自己的 `sandbox_permissions` 升级询问（§8 Q12）。真实宿主里实测：沙箱内 `--show-last` 正常（exit 1「没有已完成的交换」是正常的无记录）；提问命令能连到守护进程（调试构建不能弹窗，守护进程回的是「没有渠道能送达此提问」，说明沙箱里的连接与协议是通的）。

### 6.4 MCP 模式与会话绑定

MCP 服务进程看不到会话身份（§4.7），所以沿用 **Grok 的旁路绑定**：插件在 `tools/pre-execute` 里对 `mcp__askhuman__*` 调用，把 `{session_id, 工具入参的规范化 SHA-256, 宿主 pid, 时间戳}` 登记到 AskHuman 守护进程；MCP 处理函数收到调用后，按「入参哈希 + 父进程链命中宿主 pid」认领（V5 验证了两端数据都具备）。MCP 模式无沙箱问题（MCP 服务进程由宿主直接拉起，不在 bash 沙箱内）。

**实现**：登记走现成的 `__context-recovery-hook dsh pre-tool-use`（与 Grok 同一条绑定通道），插件在放行前先等它完成；真实 `AskHuman mcp` 实测能把调用归属到会话。**注意**：dsh 的 MCP 客户端只把配置里的 `env` 传给 stdio 服务进程、不传宿主环境，所以 MCP 服务进程拿不到宿主环境里的 `ASKHUMAN_RESOLVED_TARGET_V1` 之类变量。正式使用不受影响（服务进程直连默认守护进程），但在 Dev Instance 里验证 MCP 时，服务进程会连到真实实例，需要在补丁行的 `env` 里显式带上目标（仅实验手段，不进产品）。

### 6.5 生命周期与注册表

插件把 `agent/created / agent/status / agent/disposed` 与回合边界以 `AskHuman __agent-hook dsh <event>` 上报（沿用 Pi 扩展的每事件 spawn 模式）；注册表条目的 pid 取**宿主进程 pid**（Desktop / Web 里一个宿主多个会话，存活判定 = 宿主 pid 存活且未收到 `disposed`）。标题 / cwd / 模型取自 `session.header` 与 `projections`（web / desktop 另可用 `api-session/*`）。子 agent 条目挂到 `parentSession` 之下。

**实现**：上报用 `AskHuman __agent-hook dsh <event>`（`session-start` / `turn-start` / `turn-end` / `activity` / `session-end`），同一会话内按顺序串行（`enqueue` 链），子 agent 的活动以 `agent_id` 归到根会话；`agent/disposed` 在压缩换 agent 的瞬间不算会话结束；会话已有历史（续聊 / 升级前创建）时插件一次性补写转录（`backfill`）。注册表条目的 pid = 宿主 pid。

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

**实现要点**：

- 判定与路线选择在 `dsh_host::launch_status` 与 `agent_start::{route, startable, judge}`（设置页就绪矩阵、`doctor`、手机「新建任务」、IM `/new` 共用）；偏好 `launch_preference`（`host` | `terminal`，默认 `host`；设置页「默认运行方式」）。
- 宿主路线（`task_launch::start_task` → `Started::Desktop`）：守护进程发 `Command::Create(NewTask)`；插件用 `workspaceRegistry.create(目录)` 取得项目（目录还不是项目时先登记）→ `sessionController.create({workspaceId})` → 可选的模型（`provider/model`）与推理强度、权限预设、标题（`rename`，失败不影响任务）→ `prompt(mode: queue)`；成功后回 `{sessionId}`，守护进程用 `register_dsh_session` 把会话预登记进注册表。请求的权限预设宿主没有时，在创建任何东西之前就拒绝。
- **幂等**：插件按 `operationId` 记 journal（TTL 1 h、最多 64 条，**失败不记**，所以失败后同一个 id 可以重试）；同一个创建请求被重试（例如应答丢了）得到第一次的会话，不会再建一个。实测发现并修复了一个相关缺陷：重放同一个 `operationId` 时 `register_dsh_session` 曾把已经空闲的会话重新标成「工作中」——会话的 `session-start` / `turn` 上报可能早于创建应答，重试又用第一次的会话作答，所以**已登记的会话不再重复 `TurnStart`**（`task_launch.rs`，有单测；真实宿主里重放后会话保持「空闲」，转录只有一个回合）。
- 终端路线：终端里跑的是 `dsh web`（D15，`agent_launch` 的 argv 为 `["web"]`），暂存与认领见 §6.8 的实现段。
- 选项来源：项目 = `workspaceRegistry.list()`；模型 / 推理强度 = `modelCatalog`；权限预设 = `permissionPresets.catalog()`。**限制**：没有宿主连接时模型只有「默认」一项（只用终端路线的用户在宿主连上之前看不到完整清单）；模型目录缓存按 dsh home 区分。
- 权限映射：AgentDefault → 交给宿主决定；YOLO → `danger-full-access` 预设。

### 6.7 子 agent 守卫（已确认纳入，D9）

`tools/pre-execute` 里判定 `exec.agent.session.header.origin === 'subagent'`（或 `options.subagentDepth > 0`），对 AskHuman 调用（bash 命令解析，参考 Pi 扩展的 `isAskHumanCommand`；或 MCP 工具名 `mcp__askhuman__*`）返回 `deny` 并附原因。

**实现与实测**：决策对象是 `{ kind: "deny", reason }`，原因文案取自 `__subagent-hook dsh`（与 Claude / Codex 同一段「你是子 agent，不要使用 AskHuman」），取不到时用插件内置的同文案兜底；子 agent 的 `agent/created` 上还会把同一段文案作为用户消息注入。真实 `dsh web` 上实测通过（§11.3）：模型调 `subagent` 工具派出子 agent，子 agent 的 AskHuman 命令与 `mcp__askhuman__set_session_title` 都被拒绝并带着该文案（命令没有执行：工具结果是拒绝文案，而不是命令输出），父会话标题也没有被子 agent 改动。

### 6.8 插话 / 停止 / 续聊 / Stop 钩子

- 插话：`sessionController.prompt({mode:'steer'})`（web / desktop）或 `agent.steer()`（所有 profile，包括 headless / acp / sdk）。
- 停止：`sessionController.cancel` 或 `agent.cancel({kind:'hook', reason})`。
- 续聊（agent 空闲时收到新消息）：`prompt({mode:'queue'})` / `agent.followup`。
- Stop 钩子（agent 想结束时由 AskHuman 询问是否继续）：`agent/turn-stopping`（awaited）里按 AskHuman 的答复决定是否 `agent.steer()`（E4 已验证可强制多走一步）。
- 控制通道方向（AskHuman → 插件）：**长连接订阅，不轮询**（D7）。插件在宿主里常驻一个 `AskHuman` 子进程，向守护进程订阅本宿主的所有会话，守护进程把插话 / 停止 / 续聊 / 新任务 / 审批答复等一次性操作推过来，插件执行后回报结果；宿主内所有会话共用这一条连接，宿主退出（子进程的 stdin 关闭）即断开并由注册表判定存活。Pi 的先例是每 1.5 s 轮询 `__agent-control`，同时兼作存活租约；dsh 不沿用，但要保留其语义：操作一次性（持久化的 journal，已消费的 id 不重放）、带 generation / pid 防串线。订阅式控制是新机制，需要在守护进程侧新增订阅端点与断线重连 / 去重处理。

**实现（宿主链路）**：

- 插件在宿主的 `appReady` 就绪后（没有该服务则立即）拉起常驻子进程 `AskHuman __dsh-host`（隐藏命令，**永远不会自行启动守护进程**），经 stdio NDJSON 交换帧：插件 → 桥接 `hello`（宿主 id、pid、profile、dsh 版本（只展示）、home、launch id、能力清单 `{send, create, catalog, missing[]}`）与 `done`（命令结果）；桥接 → 插件 `run`（命令）与 `refused`。
- 桥接经 IPC 连到守护进程：`ClientMsg::DshHost{Up}` / `ServerMsg::DshHost{Down}`（`PROTOCOL_VERSION` 7 的契约测试固定了变体表；`LINK_VERSION = 1`）；守护进程不在线时按 1 / 2 / 4 / 8 / 10 s 退避重连（这是连接管理，不是消息轮询——控制消息仍由守护进程推送，D7；见 §8 Q13）；守护进程要求更新的构建时桥接以退出码 75 请插件重启它，插件对崩溃的桥接同样退避重启。
- 守护进程侧 `dsh_host::Manager`：登记在线宿主（presence 快照 `state/dsh/hosts.json`，供设置页 / `doctor` / 手机读取）；`run(host, Command, timeout)`（`Send` / `Create` / `Catalog`，超时 60 s，结果按 `commandId` 对应）。
- 向会话发消息（续聊）：`dsh_host::deliver` 先找最先上报该会话的宿主（owner），再按连接先后找其他宿主；宿主不持有该会话会明确回「没发出」，才换下一个；结果落到 control journal。插件在 `prompt` 被接受前记下 `operationId`，该会话的下一个回合上报带 `control_operation_id`，守护进程据此确认「这一轮是回答你发的那条消息」（实测：对空闲会话与已结束会话——后者由宿主恢复——都成立）。控制台消息的附件以文件路径写进消息文本。
- 创建任务与目录：`ClientMsg::DshOperation{operation}`（`status` / `catalog` / `create`）经守护进程转给宿主执行，答复 `ServerMsg::DshOperation`；「新建任务」窗口不是宿主连着的那个进程，所以走这条。
- 终端路线的暂存：任务载荷写成 `state/dsh/launches/<uuid>.json`（0600，10 分钟有效，一次性认领）；终端里的 `dsh web` 宿主带 `ASKHUMAN_AGENT_TASK_LAUNCH_ID` 检入，守护进程认出这个 launch id 后经已有连接下发，载荷不进命令行参数（真实宿主里实测）。

### 6.9 上下文恢复

规则块在压缩后会被 dsh 作为基线重新注入（文档：压缩后基线重发；V11 验证首次注入）。Claude / Codex 额外在 `SessionStart(compact)` 注入一句「去执行 `AskHuman --show-last`」；dsh 对应的做法是 `agent/created {source:'compact'|'resume'}` 时 `agent.inject(...)`。当时 `inject` 的送达时机与压缩触发的端到端行为未实测；实现时改用 `compaction/end` 作触发点，并已在真实宿主里实测（§11.3）。

**实现**：触发点是 `session/event` 的 `compaction/end`（无错误时）——不是 `agent/created(compact)`；插件调 `__context-recovery-hook dsh session-start`（`source: "compact"`），把返回的 `additionalContext` 用 `agent.inject` 排进会话。`inject` 不会唤醒空闲 agent，文本随下一次请求发出；回合内压缩时，文本在钩子进程返回、`inject` 执行之后的下一次请求里送出（赶上紧接着的那个 step，还是晚一个 step 或到下一回合，取决于钩子进程返回的快慢——没有构造这种场景，也没有做成必须赶上某一个 step）。逻辑有 Node 夹具覆盖；空闲会话上由真实 `/compact` 触发的端到端已在真实 `dsh web` 上实测（§11.3），回合内压缩（压力触发）没有构造。

### 6.10 权限转发（已确认纳入，D10）

dsh 文档里有「人或机器答复器」接缝（`approval/request` waterfall，返回 `'allowed-once' | 'rejected' | 'cancelled' | 'unavailable'`）。与现状一致的是：**只有 Claude Code 与 Codex 接了权限转发，其余四家没有原生 hook 所以没接**（D5）。dsh 有这个接缝，实测（§5.1）：插件答复器必须用 **prepend** 注册才会先于界面被调用，之后 `allowed-once` / `rejected` 都被正确执行；审批请求不含工具参数（需按 `callId` 从 `tools/pre-execute` 关联）；与界面并行共存（先答先赢）的撤销语义未验证。

**已确认纳入（D10）**。形态：插件以 prepend 注册答复器；在 `tools/pre-execute` 里按 `callId` 记下工具参数，收到审批请求时把「工具名 / 理由 / 命令内容」经 §6.8 的订阅连接交给守护进程，在弹窗 / 手机 / IM 上提问，用户答复后返回 `'allowed-once'` 或 `'rejected'`。**实现的第一步先验证并行共存**：人在 dsh 界面点与在 AskHuman 里点谁先谁生效、另一端如何撤回（`req.signal` / `next()` 的语义、`pendingInput` 回落）；若验证表明无法做到可接受的并行体验，**回来问用户**再定形态，不自作主张改成别的方案。headless（没有界面答复器）按文档应由插件答复器接管，实现期一并实测。

**验证结果与实现（D18）**：在真实宿主里验证了并行共存：插件一边等 AskHuman、一边 `next()` 让 dsh 界面也弹审批时，一端答复后另一端没有被撤回，dsh 会话上留下过期的 `pendingInput: ['approval']`。这一结果是 §8 Q10 选用单一答复器的依据。当前实现是**独占优先 + 回落**：prepend 的答复器先于界面被调用并独占作答——把 `{toolName, reason, tool_input（按 callId 从 pre-execute 记下）}` 交给 `__permission-hook dsh`，`allow` → `'allowed-once'`，`deny` → `'rejected'`（带说明文字时再 `inject` 一条「The person denied this request: …」让模型知道原因）；AskHuman 没有回答（未连接、进程失败）→ `next()` 交还 dsh 自己的界面；`signal` 已取消 → `'cancelled'`。实测：允许、拒绝（含被拒后的注入）、回落都符合；Node 夹具覆盖同一组分支。设置页开关「权限审批」默认开，关掉后答复器不起进程直接 `next()`。

**打包构建上补出的一个缺陷**：守护进程的确认请求入口（`daemon/request.rs`）只认 `claude` / `codex`，`dsh` 的权限卡被拒（日志 `invalid confirmation request: confirm agent must be claude or codex`），插件按设计回落到 dsh 自己的审批界面——所以 agent 没被卡死，但权限转发在真实构建上等于没生效。桩验证与 Node 夹具都不经过守护进程的这一道门，`permissions.rs` 的单测也只到「生成请求」为止，直到用真实弹窗联调才暴露。已把 `dsh` 加进白名单并补单测（接受 `dsh`、仍拒绝 cursor / grok / pi / antigravity），修复后的端到端见 §11.4。

### 6.11 历史 / 转录 / 标题

优先用 `sessionController.events/page`（JSON、不依赖磁盘格式版本）经插件按需拉取；备选直接解 `session.v4.jsonl.zstd`（需要给 Rust 侧加 zstd 依赖，且绑定 dsh 的内部格式版本）。标题取 `projections.title`。

**实现**：插件把会话事件写成 Claude 形的 JSONL 转录，放在 AskHuman 状态目录的 `state/dsh/transcripts/<sessionId>.jsonl`（恢复 / 升级前已有历史的会话由 `backfill` 一次性补写）；AskHuman 现成的 Claude 转录读取器直接可用，标题取 `custom-title` 行（来自 dsh 的 `session/title`）。这样既不依赖 dsh 的磁盘格式（zstd），也不必给 Rust 加依赖。

#### 会话标题同步（D20）

`main` 的「会话标题同步」按层工作（`docs/specs/session-title-sync.md`）。dsh 在每一层的落点：

| 层 | dsh 的做法 |
|---|---|
| 协议规则 | 与其他家族相同：`prompts::session_title_rule_enabled(Some(Dsh))` 把「给会话命名」的规则写进 `AGENTS.md` 的受管块；设置页「会话标题规则」按家族开关（`sessionTitle.perAgent.dsh`，默认开）；总开关或家族开关变化时，规则随 `session_title_rule_changes` 重渲染 |
| 命令入口 | CLI：`AskHuman agents title`（沙箱内的命令行进程带 `DSH_SESSION_ID`，会话归属精确）；MCP：`set_session_title`（经旁路绑定，`context_binding::BINDABLE_TOOLS` 含它） |
| 终端层 | 沿用（Rex → tmux → Zellij → OSC 2，第一个命中即止）。注意：`dsh web` 这类宿主里同时有多个会话，宿主所在的终端只会显示「最近一次命名的那个会话」的标题；由 AskHuman 为单个任务拉起宿主（终端路线）时终端是专用的，没有这个问题。不为此改动终端层 |
| AskHuman 层 | 沿用（守护进程 IPC）：显式标题、标题历史、弹窗 / 控制台 / 手机显示 |
| 原生层 | **L2 实时**：守护进程经宿主链路下发 `Command::Title`，插件在宿主里调用 `sessionController.rename({sessionId, title})` |

原生层的要点：

- **通道与语义**：`rename` 等价于在 dsh 里手动改名——向会话追加一条来源为 `user` 的 `session/title` 事件。dsh 文档（`docs/subsystems/session-title.md`）写明这会「钉住」标题：进行中的自动生成被取代，之后的用户消息不再调度自动生成（只有显式 `refresh` 才解除），所以 Agent 命名过一次之后，标题由 Agent 说了算；Agent 再命名就是再写一次。**真机实测（§11.3）：dsh web 侧栏在不刷新页面的情况下立即换成新标题**——这是 L2 的依据，不是只看会话列表的数据。
- **路由**（`dsh_host::rename`，与「发消息」同一套规则）：先问上报该会话的宿主（`registry::pid_of`），`sessionNotFound` 换下一个持有者，`NotSent` 换下一个，`Unknown`（命令可能已执行）即停、记为失败。没有宿主具备 `title` 能力 → `Skipped`；没有宿主持有这个会话 → `Skipped`；宿主拒绝 → `Failed`。三者都只写守护进程日志，不影响命令与其他层。
- **能力探测，不看版本**（D11）：`abilities.title` 取决于插件能否在宿主的 session controller 上找到 `rename`；缺了只关掉这一项，并出现在 `missing` 里（设置页「已连接的宿主」里的「可写会话标题」药丸与 `AskHuman doctor` 的 `title=` 列）。
- **四条有效性门槛**（`docs/investigations/session-title-native-write.md`）：**可见**——宿主自己的界面显示（实测：dsh web 侧栏实时换成新标题）；**持久**——标题是会话事件日志里的一个事件，重启 / 恢复后仍在（实测：重启 `dsh web` 后会话列表仍是最后一次写入的标题）；**安全**——只走宿主官方的 session controller 接口，不碰 dsh 的私有文件，关闭同步不留残留；**不自扰**——写入成功后宿主发出 `session/title`，插件把它记进转录的 `custom-title`，其内容等于显式标题，守护进程已记 `nativeSyncedTitle`，所以不会被当成「你手动改名」；你之后在 dsh 里自己改名则胜出（`session_titles::manual_title_supersedes`，dsh 与 Claude 同一类：只有手动改名会出现在 `custom-title`，自动标题是 `ai-title`；实测：在 dsh 里改名后 AskHuman 跟随、守护进程没有回写，之后的显式标题再次生效）。逐项实测见 §11.3。
- **前端**：设置页「会话标题规则」那一行对 dsh 说明「通过已连接的宿主写入，没有宿主时只在 AskHuman 和终端里显示」（`sessionTitleNative.ts` 的 `liveDsh`）。

### 6.12 检测、设置、卸载、诊断

- 就绪探测：`dsh` 可执行文件、`$DSH_HOME` 解析、Node 版本（只用于展示与诊断，**不设版本门槛**，D11）。
- 设置页：与其他家族同构的模式开关与状态（已装 / 过期 / 冲突）；`AskHuman doctor` 与 iOS「就绪矩阵」同步增加 dsh。
- 兼容性护栏（D11）：**只做能力探测，不绑定版本，不因版本号主动关闭功能**。插件启动时探测所需服务与事件（`agents`、`sessionController`、`sandboxPolicy`、`mcpManager`、`approval`、各事件名与关键方法是否存在、行为自检能做到的就做），探测通过就启用——包括比本规格验证过的更新的版本；探测失败只降级对应的那一项，并说明具体缺了什么能力，**绝不阻断 ask 本身**。向守护进程回报「能力清单（逐项通过 / 缺失及原因）+ dsh 版本（仅展示）」供设置页与 `doctor` 展示。

**实现**：探测在 `hello` 帧里完成——`send`（有 `sessionController.prompt`）、`create`（另需 `create` 与 `workspaceRegistry.create`）、`catalog`（有 `workspaceRegistry.list` 与 `modelCatalog`），缺哪一项就在 `missing[]` 里写明原因，只关掉那一项功能（宿主列表里「不可用：…」；`AskHuman doctor` 的 `DeepSeek Harness Tasks` 段逐宿主列出 `send / create / models` 与缺失原因）；沙箱授权、审批答复器、提问答复器等在使用点探测、缺失时降级。没有任何一处比较版本号。

### 6.13 测试面（首版即交付）

沿用本次实测的脚手架做 E2E 夹具：mock OpenAI 兼容模型（按提示词选脚本，支持延迟 / 工具调用）、隔离 `DSH_HOME`、`dsh headless` 与 `dsh web` 两个宿主、命令文件执行器。覆盖：补丁 / 规则的安装 / 卸载 / 幂等 / 冲突、CLI 24 h 前台、MCP 24 h 与绑定、沙箱授权、生命周期事件、插话 / 停止 / 续聊 / Stop 钩子、新建任务（界面可见）、子 agent 守卫、权限转发、能力探测与降级（含「新版本探测通过即启用」）。夹具以仓库内文件的形式入库（D13），CI 默认跑一个已知可用版本；对最新版另跑一份漂移回归，**只用来提前发现问题，不影响产品运行时的行为**。真实 Desktop App 的验证放到 §9。

**实际入库的夹具**：

- `scripts/dsh-plugin.node-test.mjs`（`pnpm test` 里的 `node --test scripts/*.node-test.mjs`，**不需要安装 dsh**）：按 `dsh_plugin.rs` 的方式渲染真实的 `plugin.mjs`，装进一个 Cordis 形的假宿主（`ctx.on` 含 prepend 与 `next()` 链、`ctx.get` 服务），并用一个会记录调用、按表回复的假 `AskHuman` 可执行文件。21 项：生命周期上报的顺序与身份、沙箱授权（只给根会话、resume 后再授、无策略服务时照常上报）、CLI 的 24 h 拦回与插话、MCP 旁路绑定、子 agent 守卫、权限转发（允许 / 拒绝 / 回落 / 已取消 / 关闭）、提问接管（答案 / 关闭 / 回落 / approval 与倒计时不接管）、Stop 确认（继续 / 结束 / 被新消息撤回 / 关闭）、压缩后的恢复提醒、AskHuman 不可用时绝不影响宿主、宿主链路的 `hello` 与能力、创建任务的幂等与「失败不记」、畸形命令的拒绝、续聊与 `control_operation_id`、目录。
- `scripts/dsh-drift.node-test.mjs`：**仅在找得到 `dsh`**（`DSH_BIN` 或 PATH）时运行，否则跳过；检查已安装的 dsh 仍然命名着插件用到的每个事件、服务与方法，且出厂 `bash-sandbox` 行的 `config` 仍只有 AskHuman 在 CLI 补丁里 restate 的那一项。它只用来提前发现漂移，不影响产品运行时。
- 各 Rust 单测：补丁区块（含冲突）、规则块、宿主链路帧、`Manager`、`deliver`、暂存与认领、`task_launch`、`agent_start` 判定、设置页 / iOS 的路线与能力展示。

**未入库**：真实宿主联调的脚手架（回环 mock 模型 + 隔离的 `dsh web` + 隔离 AskHuman 实例）。它依赖本机装好的 dsh、固定端口与 `ASKHUMAN_RESOLVED_TARGET_V1` / 假 `HOME` 这类很容易踩错的环境约定，放进仓库既跑不进 CI、也容易腐烂；做法与踩过的坑记在 §11，需要重做时按那里的步骤来。是否仍要把它入库，见 §8 Q14。

### 6.14 接管 dsh 自带的提问工具（D17，见 §8 Q9）

dsh 有 `ask_user_question` 工具：模型用它向人提问，宿主通过 `user-questions/request`（waterfall）找答复者。与 Claude Code 的「接管原生提问工具」同构（§3），插件以 **prepend** 注册答复器：

- 把 `questions` 经 `AskHuman __ask-question-hook dsh` 交给守护进程，在弹窗 / 手机 / IM 作答；答案以 `{answers: [{id, selected, custom?}]}` 回传，模型直接拿到。
- 明确取消本题（或 away 模式代答）→ 接管钩子回 `{declined: 文字}`，插件 `throw new Error(文字)`，模型读到原因并可以再问。常驻主窗收起不取消提问，详见 §11.5。
- 不接管：`intent.kind === "approval"` 的卡片（那是权限转发的事）、带倒计时的提问（`wait.timed`，由数倒计时的客户端处理）、子 agent 的提问。
- AskHuman 没有回答 → `next()`，dsh 自己的界面照常提问。
- 设置页开关「接管原生提问工具」，默认开；`agents` 的状态里随模式一起展示。

验证：Node 夹具（答案 / 关闭 / 回落 / 三类不接管）；真实宿主 + 桩 AskHuman 的端到端（答案、关闭、回落三条路径）；打包构建 + 真实弹窗的端到端（答案路径，§11.4）。

## 7. 与「第三方做法」的取舍（回答用户疑问）

见 §4.12。要点：不是「不能用」，而是「官方给了更好的进程内接缝」；我们做的仍是同一件事（驱动会话 API），只是不依赖浏览器 Cookie 与每次启动都变的令牌。

## 8. 设计选择与结论

| # | 问题 | 选项 | 结论 |
|---|---|---|---|
| Q1 | 插件如何投递 | (a) AskHuman 生成并托管 `.mjs`，由 home 补丁引用（已实测可加载）；(b) 发 npm 包走 dsh 插件管理器 | ✅ **已定（D6）：(a)**，与 Pi 扩展同构，不依赖发布流程与网络 |
| Q2 | AskHuman → 插件的控制通道 | (a) 沿用 Pi 的 `__agent-control` 轮询：约 1.5 s、每个存活会话一路 spawn，这个轮询同时是存活租约（`ControlStore.peers`），现有存储里有 Pi 专用逻辑需要泛化；(b) 插件在宿主里常驻一个 `AskHuman` 子进程，与守护进程保持**长连接订阅**，由守护进程推送（宿主内所有会话共用一条；守护进程已有「阻塞提问保持长连接」的先例，但订阅式控制是新机制，工程量更大） | ✅ **已定（D7）：(b) 长连接订阅**（用户选择；仓库原则要求轮询类方案须经用户明确批准，用户没有批准轮询） |
| Q3 | MCP 会话绑定 | (a) 沿用 Grok 的旁路绑定（§6.4）；(b) 插件直接注册原生工具，绕开 MCP | ✅ **已定（D6）：(a)**，复用既有机制，仍是真正的 MCP 模式 |
| Q4 | 没有存活宿主时「新建任务」 | 原提案 (a) 只认已运行宿主、没有就判不可启动；(b) 自动拉起宿主；(c) 退回 `dsh headless` | ✅ **已定（D14–D16）**：用户否决了「没有宿主就判不可启动」，要求与其他家族体验一致；改为「宿主路线 + 终端路线 + 偏好 + 自动回退」，终端路线跑 `dsh web`，提供偏好设置，见 §6.6 |
| Q5 | CLI 模式的沙箱授权范围 | (a) `~/.askhuman` 整个目录；(b) 只授 `~/.askhuman/state`（先用 Dev Instance 实测 CLI 主路径到底写哪里）；(c) 不授权，设置页提示「dsh 沙箱下请用 MCP 模式」 | ✅ **已定（D8）：最小授权（(b) 的思路）**——只授 AskHuman CLI 实际要写的最小子目录，实现期先实测写盘集合；不授整个 `~/.askhuman`，也不放弃 CLI 模式。**实测结果**：只有 `--show-last` 写盘，授权 `show-last` 目录即可（§6.3）；`todo add/done` 的处理见 Q12 |
| Q6 | 是否纳入「子 agent 守卫」与「权限转发」 | 子 agent 守卫：dsh 能原生识别子 agent（V7）；权限转发：prepend 答复器已实测可接管并正确执行（V13 / §5.1），未验证的是「与界面并行、先答先赢」的撤销语义和 headless | ✅ **已定（D9 / D10）：两项都纳入**；权限转发的并行共存在实现第一步先验证，不成立则回来问用户（§6.10）。**验证结果：并行共存不成立**，已按「独占优先 + 回落」实现（Q10） |
| Q7 | 默认推荐模式 | CLI / MCP | ✅ 采用 CLI（D19、Q11）。MCP 同样可用。 |
| Q8 | 最低支持版本与预览期策略 | 原提案：固定到 0.2.x 并钉版本 | ✅ **已定（D11）：不绑定版本**，只做能力探测，探测通过就启用（包括新版本），探测失败只降级对应一项并说明原因；不设版本门槛 |
| Q9 | 接管 dsh 自带的提问工具（D17，§6.14） | (a) 保留，默认开（已实现，与 Claude Code 的同名能力同构）；(b) 不做 / 默认关 | ✅ 默认开启。原生提问可通过手机和 IM 回答，带倒计时的提问及审批卡仍由原入口处理。 |
| Q10 | 权限转发的共存方式（D18，§6.10） | (a) 独占优先 + 回落（已实现）；(b) 并行先答先赢（实测会留下过期的 `pendingInput: ['approval']`；需要 dsh 提供撤销另一端的接口，没有找到）；(c) 只在没有界面答复器的宿主（如 headless）上转发 | ✅ 采用独占优先并保留回落。并行作答会留下一张过期的审批卡。 |
| Q11 | 默认推荐模式（D19） | (a) 推荐 CLI（已实现）；(b) 推荐 MCP（本规格最初的默认） | ✅ 推荐 CLI，调用方的会话身份可直接确定。 |
| Q12 | CLI 模式下 `todo add/done` 的沙箱写入（D8 的遗留） | (a) 不授权，走 dsh 的 `sandbox_permissions` 升级询问（已实现）；(b) 把待办写入改走守护进程（影响面大：要给 `todo` 命令加一条经守护进程的路径） | ✅ 保留沙箱权限边界。待办写操作单独申请授权，避免开放整个状态目录。 |
| Q13 | 桥接进程重连的退避（§6.8） | 守护进程不在线时桥接按 1 / 2 / 4 / 8 / 10 s 退避重连，插件对崩溃的桥接同样退避重启——这是连接管理，不是控制消息轮询（控制仍由守护进程推送，D7）。仓库原则要求「延迟重试」类做法经用户批准，所以单列确认 | ✅ 批准 1、2、4、8、10 秒的退避重连。正常连接上仍由守护进程推送消息。 |
| Q14 | 真实宿主联调脚手架要不要入库（D13 的后续，§6.13） | (a) 不入库，做法记在 §11（当前）；(b) 整理成需要显式开启的本机脚本，不进 CI | ✅ 联调脚手架留在本机。仓库内保留自动测试和复现步骤。 |
| Q15 | 守护进程空闲退出与宿主连接（§6.8，真实宿主联调中发现） | 守护进程默认 5 分钟没有请求、没有「工作中」的 agent 就空闲退出；退出后桥接进程退避重连但不会拉起守护进程，下一次有人启动守护进程后宿主在 ≤10 s 内重新检入，这段时间里新建任务看不到宿主。(a) 维持现状并写进文档（当前）；(b) 有宿主连接时守护进程不空闲退出（与 Codex Desktop 可用时保活同构，代价是 dsh 运行期间守护进程与弹窗宿主常驻）；(c) 守护进程冷启动后，对「上次在线、进程仍活着」的宿主，创建任务时有界等待其检入，而不是立刻回退到终端路线（事件驱动的有界等待，不是轮询） | ✅ 保留空闲退出，记录冷启动后最长约 10 秒的宿主重连窗口。 |
| Q16 | dsh 的会话标题原生回写（D20，§6.11；你要求「与所有 Agent 一致」，但没有点名这一项，所以单列确认） | (a) 保留：宿主 `sessionController.rename` 实时写入，L2，没有宿主时只在 AskHuman 与终端里显示（已实现）；(b) 只做协议规则 + 命令入口 + AskHuman 层，原生层先记 L0（标题不进 dsh 自己的会话列表） | ✅ 启用原生回写。有宿主时实时显示，宿主不在线时仅在 AskHuman 和终端显示。 |

> 2026-12-12 复核了 Q9–Q16。用户批准保留当前方案并合并推送，明确允许 Q13 的断线重连。该批准限于桥接连接和桥接进程的恢复，命令写出后未收到应答仍按结果未知处理。

## 9. 风险与未验证项

- ❓ **Desktop 版**：本机未安装。需确认它是否同样读取 `$DSH_HOME/cordis.patch.yml`、`desktop` profile 是否带 `sessionController / workspaceRegistry / mcpManager`、`DSH_HOME` 是否与 `dsh web` 共用。
- ❓ **Windows**：`pwsh-sandbox` 忽略额外可写目录授权，CLI 模式在 Windows 上可能写盘失败；dsh 的 Windows 行为整体未验证。
- ✅ **AskHuman CLI 主路径写哪些文件**：已实测（§6.3，D8 的结果）——提问 / `--whats-next` / `--agent-help` / away 都不写盘，只有 `--show-last` 写自己的目录。
- 🔶 真实压缩场景下 `compaction/end` → `agent.inject` 的端到端行为：空闲会话上的手动 `/compact` 已在真实宿主里实测，恢复提醒随下一次请求送出（§11.3）；续聊（`resume`）同样实测过。没有构造的是回合内的压力压缩（那条路径由 Node 夹具覆盖，依据是 dsh 文档对 `compaction/end` 与 `inject` 的描述）。
- 🔶 多宿主并存（Desktop 与 `dsh web` 同时运行、各加载一份插件）：注册表按宿主 pid 区分。已有单测覆盖「消息先给最先上报该会话的宿主，宿主没了由另一个持有该会话的宿主恢复」「同一宿主 id 的第二条连接被拒」「创建任务给最先连上且能创建的宿主」；单宿主 + 暂存终端路线在真实 `dsh web` 上实测过，真实的多宿主并存未实测。
- ✅ `bash-sandbox` 补丁与用户自有补丁冲突、home 补丁文件被用户手改后的受管区块修复：已实现，有单测（`dsh_plugin.rs`：陈旧区块原地替换、顶层结构不支持与外来同 id 行报冲突、CLI 的 `bash-sandbox` 只在要 CLI 时才冲突）。
- 🔶 dsh 预览期 API 漂移：运行时只做能力探测 + 降级，**不绑定版本**（D11）；用夹具对最新版做漂移回归，只用来提前发现问题。
- 🔶 订阅式控制通道（D7）是新机制：断线重连（退避，§8 Q13）、一次性操作去重（journal）、「命令写出去却没有应答」的未知态（只给最后一个宿主，不再重发）都已实现并有单测；宿主崩溃后的注册表清理复用注册表既有的 pid 存活回收，未单独为 dsh 做崩溃实测。
- 🔶 终端路线（§6.6）：新增了 dsh 的启动形态（终端里跑 `dsh web`，任务载荷暂存成文件、经已有连接下发而不进命令行参数）。「暂存 → 宿主检入 → 下发」在真实 `dsh web` 上实测过（由实验脚本代替终端桥拉起宿主）；经真实终端应用拉起这一步、`dsh web` 的端口选择、同一 home 下多个宿主并存未实测。
- ✅ 授权 `registerWritableRoot` 要求目录存在且不是符号链接：插件授权前先创建目录（0700）并对它取 `realpath` 再注册，所以符号链接的 AskHuman 目录也能用；注册失败只记调试日志，不影响提问。
- ✅ **真实 GUI 弹窗端到端**（CLI 提问 / 权限 / 提问接管 / Stop 确认卡）：在打包构建 + 隔离实例上做了，并因此发现并修复了守护进程确认入口不认 `dsh` 的缺陷（§6.10、§11.4）。§11.5 补测了「取消」和「稍后回答」。手机与 IM 上答复同一张卡片仍未逐一实测。
- 🔶 MCP 模式下 MCP 服务进程不继承宿主环境（§6.4），不影响产品使用，只影响 Dev Instance 里的 MCP 验证方式。
- 🔶 没有宿主连接时，新建任务的模型清单只有「默认」一项（§6.6）。
- 🔶 并行共存的权限转发没有成立（D18），当前是独占优先 + 回落（§8 Q10）。
- 🔶 会话标题（D20）：`rename` 把标题钉成「用户来源」，dsh 的自动命名随之停止——这与「Agent 命名了就以 Agent 为准」一致，但意味着 Agent 命名过之后，dsh 不会再自己改名；终端层在多会话宿主里只显示最近命名的那个会话（§6.11，没有改动）；没有已连接宿主时标题只在 AskHuman 与终端里显示（记为 `Skipped`，与 Codex 没有桌面版时同类）。
- 🔶 守护进程空闲退出（默认 5 分钟）后，宿主要等下一次有人启动守护进程才重新检入（真实宿主实测：启动后 ≤10 s）；这段时间里新建任务看不到宿主，路线判定会回退到终端路线（§8 Q15）。

## 10. 实施顺序（整体设计已确认；以下是内部开发顺序，**不是分期交付**——D1 要求首版一次交付完整能力）

0. 本规格单独提交（D13）→ 基于该提交创建独立 Dev Worktree（D12）→ 把可入库的部分整理成 E2E 夹具（真实宿主联调的脚手架未入库，见 §6.13）。
1. 受管产物与补丁区块（规则 / 补丁 / 插件文件）的安装、卸载、冲突检测与 Rust 单测。
2. 插件主体 + `__agent-hook dsh` + 订阅式控制通道（D7）+ 注册表接入 + 沙箱最小授权（D8，先实测 CLI 主路径写盘集合）。
3. CLI 模式端到端（含 24 h 与沙箱）→ MCP 模式端到端（含绑定）。
4. 新建任务（§6.6：宿主路线 + 终端路线，界面可见）+ 手机 / IM 选项来源。
5. 子 agent 守卫（D9）、权限转发（D10，先验证并行共存）、上下文恢复。
6. 设置页 / iOS / 文档 / `doctor` / 多语言；真实 Desktop 验证（需要你的机器）。

**实施状态**：1–6 已完成并验证，细节与证据见 §11；真实 Desktop 验证仍未做（§9）。

**待办（本文件之外）**：实验脚手架 `/private/tmp/dsh-lab/` 保留在本机临时目录，未入库（原因见 §6.13，是否入库见 §8 Q14）；实验用的后台作业已全部停止；我留在你家目录的 `~/.dsh-lab-outside`（3 个沙箱写入测试小文件）已在你批准后删除。

## 11. 实现与验证记录

### 11.1 代码落点

| 区域 | 位置 |
|---|---|
| 家族与路径 | `AgentKind::Dsh`（`agents/`）、`paths::dsh_dir()` / `dsh_launches_dir()` / 转录目录、`agents/detect.rs`（`DSH_SESSION_ID`） |
| 受管产物 | `integrations/dsh_plugin.rs`（规则块 / 补丁区块 / 插件文件的安装、卸载、状态、冲突）、`src-tauri/resources/integrations/dsh/plugin.mjs`（插件模板） |
| 宿主链路 | `dsh_host/{link,bridge,deliver,ops,stage,presence,launch}.rs`、`daemon/runtime/dsh_link.rs`、IPC `ClientMsg::DshHost` / `DshOperation`、隐藏命令 `__dsh-host` |
| 钩子（Rust 端） | `__agent-hook dsh`、`__session-info dsh`、`__permission-hook dsh`、`__ask-question-hook dsh`、`__subagent-hook dsh`、`__context-recovery-hook dsh`、`__stop-hook dsh confirm` |
| 新建任务 | `daemon/runtime/task_launch.rs`（`register_dsh_session`）、`integrations/agent_launch.rs`（终端路线，`dsh web`）、`agent_start`、设置页 `DshHostSettings.vue`、新建任务窗口、iOS 新建任务页 |
| 目录与历史 | `agents/model_catalog/`（含夹具）、`agents/workspaces.rs`（dsh 的项目表）、转录读取沿用 Claude 形 |
| 会话标题（D20） | `config.rs`（`SessionTitleAgents.dsh`）、`agents/native_title.rs`（等级表 + `dsh()` 写入）、`dsh_host/rename.rs`（路由）、`dsh_host/link.rs`（`Command::Title`、`Abilities.title`）、`daemon/runtime/mod.rs`（`start_native_write` 带上 `host_pid`）、`agents/registry.rs`（`pid_of`）、插件 `runTitle` / `probeAbilities`、设置页 `sessionTitleNative.ts` |
| 界面与文档 | 设置页 / i18n、iOS `AgentBadge` 与图标资源、`doctor`、`docs/wiki/deepseek-harness-setup{,.en}.md`、README |

### 11.2 自动化验证

- `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`（本机 macOS arm64；Linux / Windows 由 CI 的原生任务检查，本机没有那两个平台的工具链，只做了代码走查：测试里的目录常量按平台取值、依赖 shebang 的 Node 夹具在 Windows 上跳过）。
- `cargo test`：主二进制 4728 项通过、0 失败（13 项为仓库既有的 ignored），`ah-preview` 15 项通过。
- 前端：`vue-tsc` 类型检查通过；`vitest` 245 个文件 3925 项全部通过（含 dsh 的路线 / 设置页 / 新建任务表单 / 标题说明测试）。早先并行编译、机器满载时，`htmlFindScript` 与 `PopupInboxView.requestPages.visits` 两个与本改动无关的用例曾超时，单独重跑通过；最后这一轮是在没有编译同时进行时跑的，没有再出现。
- `node --test scripts/*.node-test.mjs`：395 项，371 通过、0 失败、24 跳过（含平台 / 工具链条件跳过，以及没有 `dsh` 时跳过的漂移检查）。带上 `DSH_BIN` 单独跑插件夹具（21 项）与漂移检查（3 项）：24 项全部通过。
- `node scripts/lint-repo-invariants.mjs`：通过。
- 会话标题（D20）的自动化覆盖：`dsh_host::link`（命令帧、标题与会话号校验、`Abilities.title`）、`dsh_host::rename`（路由：拥有者优先、`sessionNotFound` / `NotSent` 换下一个、`Unknown` 即停、没有宿主 / 缺能力记 `Skipped`）、`agents::native_title`（dsh 写入器与等级）、`daemon::runtime`（经上报该会话的宿主写入、同标题不重复写、关闭 `syncNative` 时不写）、插件夹具里的 `rename` 用例、设置页「可写会话标题」药丸与 `liveDsh` 说明。
- `./scripts/install.sh`：成功。本机共享的 cargo 目标目录里 `libsqlite3-sys` 与 `tree-sitter` 的构建脚本产物不止一次丢失（`bindgen.rs`、`stdlib-symbols.txt`，疑为系统清理了临时目录里的旧文件），与本改动无关；`cargo clean -p tree-sitter -p libsqlite3-sys`（对应 profile）后重新构建即可。
- iOS：`xcodegen generate` + `xcodebuild`（Debug，模拟器）编译通过（改动只有 `AgentBadge.swift` 与图标资源）。

### 11.3 真实宿主联调（隔离环境，调试构建）

**环境**：隔离的 AskHuman 实例（`--instance isolated --home <目录>`）+ 隔离的 dsh home + 回环 mock 模型（OpenAI 兼容，按提示词里的关键字选脚本）+ `dsh web --no-open --port <端口>`，没有真实账号、模型或外网，没有触碰真实 `~/.dsh` 与真实 AskHuman 实例。调试构建的 AskHuman 不能弹窗（没有打包前端），所以需要人答复的两个钩子（提问接管、权限转发）由「脚本化桩」代答，其余一切（宿主链路、生命周期上报、会话信息、MCP）都走真实二进制与真实的隔离守护进程。

**已实测**：

- 宿主检入、presence、能力清单（裸宿主缺 `send`、`catalog` 两项并写明原因）；`catalog` 取回项目 / 模型 / 权限预设。
- 宿主路线创建任务（任务在 dsh 界面里可见）；同一 `operationId` 重放得到同一个会话且不再把空闲会话标成「工作中」（修复见 §6.6）。
- 向空闲会话、已结束会话（由宿主恢复）发送消息，下一回合带 `control_operation_id`。
- 暂存的终端路线：暂存 → `dsh web` 带 launch id 检入 → 守护进程下发创建。
- 提问接管：答案 / 关闭 / 回落三条路径（桩代答）。权限转发：允许 / 拒绝 / 回落，以及并行共存的反面结论（§6.10）。
- MCP 模式：补丁行生效，真实 `AskHuman mcp` 的调用被绑定到会话。CLI 模式：沙箱内 24 h 拦回与重试、`--show-last`、到守护进程的连接。

**会话标题（D20）真机实测**（调试构建 + 隔离实例 + 假 `HOME` + 回环 mock 模型，真实 `@deepseek-ai/dsh@0.2.2-rc.5` 的 `dsh web`；让模型在 dsh 的 bash 工具里跑 `AskHuman agents title -v '…'`，或调用 `mcp__askhuman__set_session_title`；没有创建任何 Cursor 任务）：

| 场景 | 结果 |
|---|---|
| 宿主检入 | 守护进程日志 `dsh host online … send=true create=true catalog=true title=true`（设置页「已连接的宿主」里的「可写会话标题」药丸有组件测试，`AskHuman doctor` 的宿主行带 `title=`，这两处没有在这轮联调里单独看真实输出） |
| CLI 模式命名 | `agents title -v 'Fix the login redirect'`：命令输出 `✓ askhuman: updated dsh:session-: … (native write started)`，日志 `session title: dsh:session- written into the Agent`；宿主的会话列表（`sessionController.list` 的 `title` 投影）显示新标题；转录里 dsh 自己的 `ai-title`（先是首条消息截断，再是模型生成的 `Mock title`）在前，我们的 `custom-title` 在后；agent 监视器显示同一标题 |
| 再命名两次 | 每次都落到宿主会话列表与监视器，守护进程每次一行 `written into the Agent` |
| 你在 dsh 里手动改名 | 用同一个宿主服务（`sessionController.rename`，dsh 文档里供界面远程调用的 `@Remote('rename')`）改成 `My own name`：转录追加 `custom-title`，AskHuman 的监视器在下一次读取时跟随，**守护进程没有回写**（无新增日志），即「手动改名胜出、不自扰」成立；之后再一次 `agents title` 又正常生效 |
| 重启宿主 | 停掉 `dsh web` 再启动：会话列表仍是最后一次写入的标题（**持久**）；新宿主进程以 `title=true` 检入，旧宿主记为 offline、旧会话记为已结束 |
| MCP 模式命名 | 新会话里模型调用 `mcp__askhuman__set_session_title`：宿主会话列表与监视器显示 `Plan the release notes`，守护进程同样 `written into the Agent` |
| **界面（可见 + 实时）** | 用浏览器打开该 `dsh web`：侧栏里两个会话分别显示 AskHuman 写入的标题；页面保持打开、**不刷新**，再让模型命名一次，侧栏条目立即从 `Ship the final build` 变成 `Live push check`。证据截图在本机 `/private/tmp/dsh-lab/title/evidence/`（未入库） |

没有实测、只有单测 / Node 夹具覆盖的两条：没有宿主连接（`Skipped`）、宿主缺 `rename` 能力（`Skipped` 且列入 `missing`）。dsh 自己的自动标题与我们的显式标题「同时在途」的竞态没有构造，依据是 dsh 文档对 `rename` 的描述（进行中的自动生成被取代）。

**子 agent 守卫与压缩后的恢复提醒（真机实测）**（同一套隔离环境，MCP 模式，所以恢复提醒用的是 MCP 变体；检查对象是 mock 模型收到的完整请求体，没有创建任何 Cursor 任务）：

| 场景 | 结果 |
|---|---|
| 守卫：派出子 agent | mock 脚本让父会话的模型调用 `subagent` 工具（`{description, name, prompt}`）。子 agent 的第一次模型请求里带着一条用户消息「You are a subagent. Do not use AskHuman.」，父会话的第一次请求里没有 |
| 守卫：拦截 | 子 agent 在 bash 里运行 `AskHuman --show-last`（带 24 h 超时）→ 工具结果是 `Error: You are a subagent. Do not use AskHuman.`，命令没有执行（结果不是命令输出）；接着调用 `mcp__askhuman__set_session_title` → 同样的拒绝；子 agent 正常收尾，父会话收到 `Background subagent asker finished …`。AskHuman 的监视器里仍只有父会话一行，标题没有被子 agent 的命名改动 |
| 压缩后的恢复提醒 | 在一个有历史的空闲会话上，经宿主的命令服务执行 `/compact`（交互适配器调用的同一个 `commands.execute`），结果 `Compacted 9 history items (~2147 tokens).`；再发一条新消息：**紧随其后的那次主请求**里，在保留下来的历史与新消息之间多出一条用户消息「You were just summarized. Call the AskHuman MCP `show_last` tool now to retrieve the full last AskHuman question and answer before continuing.」——`compaction/end` → `inject` → 随下一次请求送出成立。CLI 模式的变体（`Run AskHuman --show-last now …`）由同一个 `__context-recovery-hook dsh` 按模式给出，两种文案有 Rust 单测，插件侧有 Node 夹具，没有在真实宿主里再单独跑 CLI 模式 |

没有构造的：回合内的压力压缩。`/compact` 是经宿主服务触发的，没有在浏览器里手敲命令（两者进入的是同一个命令运行时，随后的 `compaction/*` 事件相同）。证据（mock 模型收到的请求体）在本机 `/private/tmp/dsh-lab/title/mock-log/`（未入库）。

**重做这套联调时的要点与坑**：

- 实验里启动的每个进程（`dsh web`、插件拉起的 AskHuman 子进程）都要带隔离实例的目标（`AskHuman --instance isolated --home <目录> dev target` 的输出，设为 `ASKHUMAN_RESOLVED_TARGET_V1`）**和假的 `HOME`**：`paths::integration_home()` 跟随调用进程的 `HOME`，隔离目标只移动配置目录——漏掉假 `HOME` 会把实验产物写进真实账号的 `~/.dsh`（实验早期就踩过一次，已清理）。
- 需要插件的 `executable` 指向一个包装脚本，才能把「需要人」的钩子路由到桩；包装脚本对其余子命令 `exec` 真实二进制。
- `dsh headless --help` 会挂住，不要用来探测；IPC 的 `Answer` 消息要用 snake_case 字段，并且只能从弹窗宿主的那条连接发出（有真实弹窗宿主时，从别的连接发的答复不被接受）。
- MCP 服务进程不继承宿主环境（§6.4），所以隔离实验里要用补丁行的 `env` 带上目标。
- Dev 构建不允许修改日常 Agent 集成（`agents mode …` 会报错）：要用打包构建做集成联调，就把二进制复制到 `.askhuman-dev` 之外，以 `--instance isolated` + 假 `HOME` 运行。
- 实验结束后核对：没有残留的 `__dsh-host` / `dsh web` / 实验守护进程，真实 `~/.dsh` 不存在或未被改动。

### 11.4 打包构建上的真实弹窗端到端

**环境**：同 §11.3，但 AskHuman 换成 `./scripts/install.sh` 装出的打包构建（复制到隔离目录运行），弹窗是真实窗口，人的答复由对弹窗窗口的真实点击完成（桌面自动化，只操作隔离实例的弹窗）。

| 场景 | 结果 |
|---|---|
| `agents mode dsh cli` | 插件、规则块、补丁区块写进隔离的 dsh home；`doctor` 出现 `DeepSeek Harness Tasks` 段（路线名称对 dsh 显示 `host`） |
| 宿主检入 | `dsh web` 先于守护进程启动时，桥进程按 1 / 2 / 4 / 8 / 10 秒退避重连，守护进程起来后检入；`send / create / catalog` 全部可用、`missing` 为空 |
| 宿主路线创建任务 | 返回 `sessionId`，会话出现在 agent 控制台，标题来自 dsh |
| CLI 提问（dsh 沙箱内） | 弹窗显示 DeepSeek Harness 徽章、项目、会话标题与选项；**这个问题等了 28 分钟**（出厂前台超时只有 60 秒）仍然没被杀掉，证明补丁行的 `timeoutMs: 86400000` / `maxTimeoutMs` 在真实宿主里生效；点「Beta」发送后模型拿到 `[selected_options]\nBeta` |
| 接管原生提问（两题：单选 + 多选） | 卡片显示两题与「上一个 / 下一个」；点选后模型拿到 `{"answers":[{"id":"q1","selected":["A"]},{"id":"q2","selected":["X"]}]}` |
| 权限转发 | **先暴露缺陷**（§6.10：守护进程拒绝 dsh 的确认请求，回落到 dsh 自己的界面）；修复并重装后：卡片显示工具名、harness 给出的理由（沙箱升权）与完整命令，选项「允许 / 拒绝」；点「允许」后升权重试的命令执行成功（`second-exit=0`） |
| Stop 确认 | 回合结束时出现确认卡（带最后一条回复）；选「继续对话」→ 模型收到 `[USER CONTINUATION] …` 并继续一轮；再次结束后选「结束对话」→ 会话回到 idle |

卡片顶栏的「Question from / Message from」前缀是既有设计（英文前缀 + agent 胶囊 + 项目胶囊），dsh 与其他家族一致。

**这次联调的教训**：桩验证绕过了守护进程里按 agent 家族做的校验，所以「钩子进程输出正确」不等于「守护进程接受」。以后新增家族时，凡是能走到守护进程的入口（提问、确认、请求恢复、历史），都要在带守护进程的环境里至少真实走一遍。

### 11.5 2026-12-13 · 当前安装版的合并弹窗复验

12 月 12 日已有真实宿主联调（§11.3）和打包弹窗实测（§11.4）。本次用 macOS 上 AskHuman 0.20.1 的安装版副本（指纹 `c738d747`）、`@deepseek-ai/dsh@0.2.2-rc.5` 的真实 `dsh web` 和 CLI 模式插件复验。使用临时 HOME、独立实例、本地模拟模型与独立浏览器。经守护进程的 `dshOperation.create` 创建会话，模型脚本调用原生 `ask_user_question`。通过 macOS 辅助功能读取并操作真实弹窗，再核对 DSH 网页与模型收到的下一次请求。截图来自网页，未采集系统屏幕。

| 检查 | 实测结果 |
| --- | --- |
| 宿主连接 | `doctor` 显示支持发消息、新建、模型目录与改标题。隔离守护进程重启后，原宿主自动重新连接 |
| 两个会话同时提问 | 同一常驻收件箱显示待答 2。第一条选择 PDF 并发送，模型收到 `{"answers":[{"id":"format","selected":["PDF"]}]}`，另一条仍可答 |
| 取消第二条 | 点「取消」后待答归零，常驻窗口显示「已全部处理」。DSH 将此工具结果显示为红色 Error，内容是用户取消并要求再次确认，未生成选项答案。文案来自 [AskHuman 通用取消规则](../../src-tauri/src/i18n.rs)。模拟模型按脚本结束，未验证真实模型是否会追问 |
| 标题回写 | 开关关闭时返回 `skipped: disabled`。在隔离实例开启会话标题并更新 CLI 规则后，新会话「发布计划」改名为「发布说明格式」。网页无需刷新，侧栏和 AskHuman 都显示新标题 |
| 常驻模式保留草稿 | 选择 Markdown 后关闭大窗，小窗标出「草稿」，DSH 仍显示「等待回答」。点回小窗，选项仍勾选。发送后网页显示「1/1 已回答」，模型收到 `output → Markdown` |
| 非常驻合并窗的「稍后回答」 | 点后缩为小窗，守护进程仍有一条待答，DSH 保持等待。点「取消稍后答」恢复窗口，选择「使用修订稿」并发送，模型收到 `later → 使用修订稿` |

4 个不同请求均有对应完成记录，返回 3 份正确的选项和 1 次取消。第一次测试脚本的命名命令缺少 DSH 必填的 `description`，该次命名未执行。补齐后另行验证了开关关闭和开启两种结果。指定本地 `DSH_BIN` 后，`node --test scripts/dsh-drift.node-test.mjs scripts/dsh-plugin.node-test.mjs` 通过 24 项，跳过 0 项。测试进程已退出，未改动日常集成。

**这轮未覆盖的范围**包括真实模型的自主行为（后续的取消与正常完成实测见 §11.6、§11.8）、回合内的压力压缩（只实测过手动 `/compact`，§11.3）、手机或 IM 上答复同一张卡片、Desktop App、`dsh headless`、Windows 和 Linux（§9）。

### 11.6 2026-12-13 · 日常环境与真实 Flash 验收

**环境。** 用户要求配置日常 DSH 并指定 Flash。在 macOS 用户目录安装 `@deepseek-ai/dsh@0.2.2-rc.5`，通过 `AskHuman agents mode dsh cli` 启用集成。用户在 [DeepSeek Harness](https://www.deepseek.com/harness/) 网页登录，使用账号模型 `deepseek-account/deepseek-flash`（界面显示 DeepSeek-V4.1-Flash）。未配置单独的 API Key。日常实例的 `doctor` 显示宿主具备发消息、新建、模型目录和标题能力。用新安装的 `dsh` 重跑插件和兼容性测试，24 项全过。

**一次真实会话。** 从 AskHuman 的新建任务接口创建「Flash 验收」，使用空目录、只读预设，明确要求用原生提问工具。测试者只操作这个会话的卡片。一次会话能证明这条路径可用，不能估算模型自主选用工具或反复追问的概率。

1. Flash 发起 `report_format` 单选。测试者在 AskHuman 点「取消」。DSH 网页显示红色 Error，模型收到「用户取消了操作，你必须重新询问用户是否确定要取消，直到用户给出明确答复」。
2. Flash 随即自行发起 `cancel_confirm`，询问是否确认取消。测试者选择「确认取消」并发送，模型收到 `{"answers":[{"id":"cancel_confirm","selected":["确认取消"]}]}`。
3. Flash 未再询问原题，说明未选择任何格式、没有生成报告。**只观察到一次确认**。没有连续点取消，不能据此断言会无限重试。
4. **单独发现的交接问题。** 该会话没有执行 `AskHuman --whats-next` 就自行输出了结束标记。实际点的是取消这一题的确认，未在结束交接卡上授权结束。首次尝试一起执行命名和帮助命令还因传入 120000 毫秒被插件按规则拦下，随后模型用正确的 86400000 毫秒单独执行了命名。未验证两件事有因果关系。

### 11.7 取消语义核对与建议（未改行为）

普通提问按入口区分。Claude Code、Codex、Cursor、Grok、Pi、Antigravity 和 DSH 通过 AskHuman CLI 或 MCP 提问时共用结果格式。只有 Claude Code 和 DSH 还接管各自的原生提问工具。这里只对 DSH 做了真实模型实测，其余按当前实现核对。

| 入口 | 点取消后如何告知模型 |
| --- | --- |
| [CLI](../../src-tauri/src/app/mod.rs) 和 [MCP](../../src-tauri/src/mcp/ask.rs) | 文本使用 `[status]` 和通用确认提示。CLI 退出码为 0，JSON 版为 `action: cancel`，MCP 把用户取消作为正常结果。MCP 客户端主动中断是另一种情况 |
| [Claude Code 原生提问](../../src-tauri/src/ask_question.rs) | PreToolUse 返回 deny，reason 携带同一条确认提示 |
| [DSH 原生提问](../../src-tauri/resources/integrations/dsh/plugin.mjs) | Rust 返回 declined，插件将原因抛给工具，宿主显示红色错误。DSH 0.2.2-rc.5 的 `dsh-tool-ask-user/src/timed.ts` 把空选择且无自定义文字定义为“跳过，不再追问，不代表授权”。现有多题中的单题跳过已使用该格式 |
| 其他卡片 | [结束交接](../../src-tauri/src/cli/output.rs)的取消不等于批准结束。[权限卡](../../src-tauri/src/permissions.rs)的关闭按拒绝处理。[Stop 确认](../../src-tauri/src/agents/stop.rs)没有收到继续指令时让这一轮停止。常驻窗收起及旧版稍后回答仍然保留待答 |

**建议。** 保留 D17 的取消与跳过之分。现有返回格式下，强行把取消改成空答案会改变模型接到的指令。如要消除红色错误，优先由宿主提供独立的取消展示。普通提问值得去掉“必须反复确认”的强制要求，明确本题未作答、没有授权、没有批准结束整个任务。仅当取消范围确有歧义时允许确认一次，已明确的选择不再问。不要直接全局替换 [共享文案](../../src-tauri/src/i18n.rs)，还要保留结束交接的独立规则。以上是评估，尚未修改产品逻辑或协议。

### 11.8 2026-12-13 · Flash 正常任务的结束交接

**讨论决定。** 用户要求优先检查正常任务完成后的交接，接受个别模型在取消场景下漏调。保留现有取消语义，不为 §11.6 的特例新增强制弹窗。用户授权测试者仅操作带「Flash 交接复验」标识的独立测试会话及其结束按钮。

**条件。** 沿用 §11.6 的日常 DSH Web、CLI 模式、账号 Flash 和空目录。DSH 的「停止确认」关着。两个新会话均为只读，任务没有指定工具，也没有要求交接。以实际的工具调用、返回值和回合结束事件判断结果。

| 任务 | 观察到的行为 | 交接结果 |
| --- | --- | --- |
| 先选 Markdown 或 PDF，再给一个示例文件名和一句理由 | Flash 通过 CLI 提问。选择 Markdown 后，它用 `--no-reply` 给出「示例报告.md」和理由，随后主动调用 `--whats-next`。收件箱合并显示一条留言和一个提问，提问有两个建议和「结束本轮」 | 测试者在独立测试卡选择「结束本轮」并发送，工具返回 `[selected_options]` 和「结束本轮」。Flash 随后输出结束标记，回合完成 |
| 直接汇总 18 个通过、2 个失败、0 个跳过的用例 | Flash 在网页回复 20 条、通过率 90.0%。只调用了帮助和命名，未发起提问或交接 | 回合直接完成，未写结束标记。没有交接请求可供收件箱展示 |

两条正常任务中，一条完整交接，一条漏调。样本只能证明正常路径可用且存在漏调，无法估算发生率。第一条走 CLI 提问，§11.6 指定了 DSH 原生提问，第二条无需中途提问。三者并非只改变是否取消的受控实验。

### 11.9 2026-12-13 · 三次 DSH 原始转录核对

**方法。** 只读解压上述三个测试会话的 `session.v4.jsonl.zstd`。按调用 ID 配对 `tool/call` 与 `tool/result`，核对 AskHuman 的 JSONL 镜像和同一安装版的 `AskHuman --agent-help` 标准输出。对用户消息、工具调用与工具结果，使用已安装的 `dsh-llm-deepseek/src/serialize.ts` 离线重建消息，核对文本有没有改变。未复制原始会话至仓库，未向模型重发请求。

| 场景 | 第一次调用帮助 | 后续实际执行情况 |
| --- | --- | --- |
| §11.6 确认取消 | 命名与帮助放在同一条 Bash 命令，`timeoutMs` 为 120000，整条在执行前被拒 | 重试只执行了命名。该会话没有拿到帮助正文 |
| §11.8 正常选择 | 单独的 `AskHuman --agent-help` 缺少 `timeoutMs`，执行前被拒 | 补上 86400000 后成功，完整返回 60 行 |
| §11.8 直接汇总 | `AskHuman --agent-help 2>&1 \| head -60` 缺少 `timeoutMs`，执行前被拒 | 补上 86400000，改为 `head -80` 后成功。正文只有 60 行，管道保留了全部内容 |

**排除已知的截断路径。**

- 两份成功的原始返回值与本机输出逐字节相同，均为 4,506 字节、2,436 个字符。SHA-256 均为 `e5a442c26ee34de03f4edc6f4008fc984ff3c9d6d6f2ce621c2aa110e974a709`。第 43–49 行包含交接命令、何时调用和必须获准才能结束的说明。
- 三次的 `agent-instructions` 事件都包含当时完整的受管 `AGENTS.md`，包括 24 小时超时、交接和结束标记规则。三次的 `turn/end` 均为 `completed`。没有压缩或工具结果裁剪事件。单步输入连同缓存读取最多 16,542 tokens，记录的上下文窗口为 1,048,576。
- [AskHuman 的转录镜像](../../src-tauri/resources/integrations/dsh/plugin.mjs)会先去掉文本两端空白，再限制为 16,384 个字符。两次帮助的镜像仅少了末尾换行。DSH 的工具结果裁剪器默认阈值是 8,192 字符。离线转换后，三次合计 14 个工具结果的文本均与 DSH 原始记录一致，交接规则也完整保留。未抓取实际网络请求，无法确定服务端内部如何处理文本、模型为何未遵循指令。

**已定位的集成问题。** 修复前，[DSH 插件的执行前检查](../../src-tauri/resources/integrations/dsh/plugin.mjs)对识别出的 AskHuman CLI 命令统一要求 `timeoutMs >= 86400000`。DSH 的 Bash 工具只把命令和描述列为必填项，实际[沙箱补丁](../../src-tauri/src/integrations/dsh_plugin.rs)保留 60 秒默认值并把上限提高到 24 小时。帮助命令无需等待人，但也会被这项检查挡住。三次首次调用均因此失败，属于执行前拒绝，没有发生等满超时。两次正常任务重试后收到相同的完整帮助，交接行为仍不同。现有证据不能把漏调归因于帮助截断，也不能说明放宽帮助命令检查就能解决漏调。

**边界。** 模型主动交接和可选的[停止确认](../../src-tauri/src/agents/stop.rs)是两条路径。后者在开启时能为没有结束标记的普通完成提供继续或结束选项，但当前会信任模型给出的结束标记。§11.8 的复验没有打开该开关，也没有修改协议或插件。后续只调整了纯帮助命令的执行前检查（§11.10）。

### 11.10 2026-12-13 · 仅修复纯帮助命令被拦截

**决定。** 用户选定仅放行 DSH 的纯帮助命令，保留真实提问的超时保护，用 Flash 复验。命名、取消处理、提示词和「停止确认」开关均保持原状。不尝试从模型文本推断批准，也不自动补交接。

**实现。** [插件](../../src-tauri/resources/integrations/dsh/plugin.mjs)沿用可执行文件名、路径和环境变量前缀识别。仅当整条命令单独查询 `--agent-help` 时，跳过 24 小时的入参检查。允许合并标准错误流的 `2>&1` 和只看前几行的 `head -80`、`head -n 60` 等形式。普通提问、`--whats-next`、命名与帮助串联、帮助与提问串联或使用其他管道均保留原检查。子 Agent 守卫仍能识别帮助命令。

**验证。** [新增回归用例](../../scripts/dsh-plugin.node-test.mjs)在修复前复现首次调用被拒。修复后执行 `./scripts/install.sh`，核对安装版生成的插件与源码一致（不含运行配置）。重启这次验收启动的空闲 DSH Web 宿主。安装后指定实际 DSH 可执行文件运行插件与兼容性测试，25 项通过，0 跳过。使用原账号的 DeepSeek-V4.1-Flash 在两个新的只读会话中复用 §11.8 原始任务文本，核对 DSH 原始记录。

| 任务 | 安装后首次调用帮助 | 后续行为 |
| --- | --- | --- |
| 直接汇总数据 | 单独执行 `AskHuman --agent-help`，**未传超时，第一次就成功**。原始返回值与本机帮助逐字节一致 | 单独命名未传超时仍被拒，补上 86400000 后成功。汇总为 20 条、90.0%，仍然没有主动调用交接 |
| 正常选 Markdown | 首次使用 `2>&1 \| head -120`，模型主动传了 86400000，返回完整帮助 | 命名与提问合并执行，留言和交接分别执行，均传 86400000。收到 Markdown 后给出文件名与理由，主动调用 `--whats-next`。测试者在指定卡选择「结束本轮」，工具回传该选项，DSH 正常结束 |

**结论。** 纯帮助误拦截已修复。真实任务中的帮助、提问及交接路径均有成功样本。直接汇总的两次会话都没有主动交接，不能把解决帮助误拦截视为解决模型漏调。按本轮选定范围，未调整其他行为。
