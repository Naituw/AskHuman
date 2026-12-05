# Codex App 会话接入

> 2026-10-04 定案：首版本机 macOS；在当前 worktree 实施。
> Windows、Linux、SSH、手机 Web、账号/API 管理不在本次范围。

## 配置与入口

Codex 卡沿用整体提问集成（CLI / MCP / 未集成）、权限与生命周期选项；macOS 在原有选项
最后增加一行「默认运行方式」：**优先 Desktop App（默认） / 优先 CLI**。下方显示检测结果
「新任务将使用 Desktop App / CLI」。实际目标与偏好不一致时，括号说明具体原因（缺少 App/CLI、
追踪未开启、配置需更新等），右侧显示「刷新」按钮；两边不可用时说明双方原因，也可刷新。
刷新期间按钮禁用并显示「检测中…」，重新检测成功后更新结果；恢复首选目标时原因和刷新按钮
一起消失。切换任一运行偏好时，结果行立即显示「检测中…」，只在本次检测结束后显示结果；
不沿用上一次偏好的结果冒充当前检测。检测失败会结束等待并显示错误。检测不改变偏好、不启动 App。没有独立连接开关、连接状态面板、聊天列表或路径表单。

CLI/MCP 表示调用 AskHuman 的方式；运行偏好表示新任务的执行位置。两类会话共存：优先项
不可用时选择另一项，两者不可用才阻止启动。App 可用性依赖本地安装、已启用 Codex 集成，
以及当前安装的 App 支持以下两种控制传输之一（不依赖 PATH 中的 codex 或终端生命周期 Hook，
检测不启动 App）：
- **旧版 IPC（`legacyIpc`）**：`ipc/ipc.sock` 存在活跃监听者，或 `Contents/Info.plist`
  版本 `< 26.1117.31558`（未运行仍按可用处理）；保留完整实时流、运行中 `steer`、停止按钮与原生审批桥接。
- **队列交接（`queue`）**：对已移除 `IpcRouterManager` 的新版 `ChatGPT.app`（`>= 26.1117.31558`，
  见 `openai/codex#64378`），当 App 包内置的 `codex` 版本 `>= 0.148.0`（支持 `thread/queue/add`
  与 `thread/settings/update`）时，仍判 `desktopAvailable: true`（`createTransport: "queue"`），
  不改写 `CODEX_CLI_PATH` 或 `app.asar`。内置 CLI 不满足门槛时返回 `appIpcUnavailable` 并自动回退 CLI。
`Operation::Open`（「打开原会话」深链）只依赖静态安装发现，不受此限制。
关闭整体 Codex 集成同时停止桌面接入；切换运行偏好不关闭已有连接或迁移已有会话。

设置页、新建表单、IM `/new` 与实际启动共用后端判定。配置事件、页面重新聚焦和集成模式变化
会重新读取偏好与结果；旧检测响应不能覆盖后续保存。新建流程只选 Codex，显示实际启动位置，
不再增加 App/CLI 选择步骤。全局偏好提供长期回退；不另设单次目标菜单。App 未运行时仅在用户
启动任务或打开原会话时唤起，后台检测不会打开 App。

控制台复用既有输入、附件和快捷键，空闲桌面会话也可继续；「打开原会话」使用标题栏动作，
停止只在运行时出现。错误在对应操作旁显示，保留输入和附件。GUI 新建、待办启动、IM `/new`
共用 daemon 创建编排；IM `/msg` 对桌面会话直接提交。现有终端 Fork 不能套用于桌面会话。
iOS Agent 详情页也复用 `Operation::Send`，支持运行中补充、空闲继续与附件；Desktop 断开时不可发送，不走 Hook 队列。
原生操作 ID 按手机与客户端消息 ID 稳定生成，iOS 去重日志先落回执再发送；App 接受不代表模型阅读。手机侧不明结果的保留与人工解除见 `ios-channel.md` §6.7。
空闲发送的新回合证明按同一会话的精确操作 ID 关联：原生快照将提交 UUID 保存在 `turn.params.clientUserMessageId` 与 `userMessage.clientId`，消息自身的 `id` 是另一个服务端 UUID，不能把两者混用。匹配到运行中或已完成的原生回合后才确认已开始；不靠文字相同或会话转为工作中推断。
一旦创建产生操作台账，后续重试仍指向原执行器，即使偏好改变也不把结果未知的操作转到终端重跑。

## 实现与不变量

- `src-tauri/src/codex_desktop/`：`runtime` 检测安装、只读 SQLite 会话发现、短期创建进程；
  `launch` 共用运行偏好、可用性与回退原因判定；`protocol` 处理版本化 IPC、帧和状态增量；
  `requests` 适配实时原生问题和审批；模块根负责
  owner、连接、控制操作与结果台账。原生连接只由 daemon 持有，GUI/CLI 均走 AskHuman IPC。
- 本机端点是 Codex 数据目录下的 `ipc/ipc.sock`。协议为 4 字节小端长度 + JSON。
  `thread-stream-state-changed` 按 host、会话、owner、状态结构和 revision 校验，广播版本号
  不参与接收判定。patch 失配废弃控制资格并重新订阅，不猜测增量或自动切换执行器。
- SQLite 只发现最近 24 条未归档桌面会话，排除 CLI 和子 agent；历史文件不产生待审批。
  Hook 与桌面状态按真实 session ID 合并；Watch 文本可取原生最新回复，回复出现不等于完成。
  Codex heartbeat 结果由共用解析器转换为可读正文／message；DONT_NOTIFY 不触发结束确认或手机完成提醒。
  同轮通知决策沿已有结果链传递，不做额外来源核验或改变原生调度，见 [heartbeat 输出适配](codex-heartbeat-output.md)。
- 原生 `requestUserInput` 和异步问题进入现有 AskHuman 提问协调器；原生请求 ID 参与去重，
  避免相同题面重放上一轮答案。回答前重新验证 owner 和请求内容，请求消失即撤销等待。
- 命令、文件和权限申请支持单次批准 / 拒绝；权限申请限定本 turn。沿用 Codex 权限开关；
  已安装 AskHuman 权限 Hook 时由 Hook 独占审批，以保持记忆规则并避免双卡。
  Secret 问题、MCP elicitation、计划执行确认及其它未适配请求仍在 App 中处理。
- 发送 / 停止 / 新建均有 UUID，在 `state/codex-desktop-actions/` 持久化私有台账。
  相同 ID 不接受不同内容；已接受操作重试只回执，结果未知不自动重发。GUI 保留失败草稿，
  新建待提交 ID 保存在本地；控制台需明确检查原聊天后才能编辑新的发送。
  新建的明确拒绝记录为 `rejected`，用户再次提交同一 UUID 时可重试；立即落盘线程 ID 和
  `created` 后，读取、辅助进程退出及 App 接管失败均复用原线程续接。首次任务提交前
  写 `unknown`，收到接受回执后才写 `accepted`。解析错误仅 -32600/-32602 证明未执行
  thread/start；其它错误保守处理。台账保留失败阶段、RPC method/code 和已知 ID；ID 落盘
  失败仍为 unknown，已知 ID 仅作诊断。历史 unknown 不自动降级或清理。

## 新建链路与权限

```text
验证目录、任务、权限、附件及操作 UUID（含控制面 IPC 兼容性检查）
  → 新建且尚无线程 ID 时先做有界 IPC 预检（未连接则先无深链唤起 App 并等待 initialize 握手；失败直接报错，不建空线程）
  → App 内置 codex app-server --listen stdio://
  → initialize / initialized → config/read(cwd) → 按需 model/list
  → thread/start(ephemeral=false，显式模型与思考强度)
  → 立即记录 thread ID / 模型设置 / created → thread/read(includeTurns=false)
  → 关闭 stdin，等待辅助进程退出
  → codex://threads/<id> 打开 App → 等待 owner 接管（超时时若 IPC 未连接则明确报 IPC 不可用，不误报切换页面）
  → 原生 start-turn 提交首条任务（普通会话类型）→ 记录 accepted → 待办出队
  → Codex App 异步生成原生标题 → 桌面状态与后续提问读取原生名称
```

辅助进程不执行 turn/start。空线程准备只读取线程元数据，不要求当前 CLI 的完整历史读取能力；
线程 ID 和模型快照仍先落盘，读取失败后沿用同一操作和线程续接。
目录可以不是 App 已保存项目；不创建 worktree。默认权限继承目标
目录配置，省略 approvalPolicy 和 sandbox；YOLO 明确设置 approvalPolicy=never、
sandbox=danger-full-access。App 接管空线程可能按默认权限恢复，因此 YOLO 创建的首轮
私有 start-turn 还须显式携带 approvalPolicy=never、sandboxPolicy.type=dangerFullAccess；
此覆盖作用于本轮及后续轮次。默认创建的权限和后续普通发送继承 App 当前线程设置。
若创建在提交首条任务前发现线程已有活动轮次，保留已创建 ID 并提示检查，不将任务
作为 steer 发送进未知模型或权限的轮次。thread/start 使用 SandboxMode；turn/start.sandboxPolicy
的 SandboxPolicy 类型使用 camelCase，不能全局替换拼写。
App 打开失败保留已创建 ID；传输结果未知保留任务和附件，提示检查原聊天，不回退终端。
深链接可能切换桌面当前聊天。发送中附件以绝对路径引用，图片同时使用 localImage 输入。

## 队列交接链路（`ChatGPT.app >= 26.1117.31558`，2026-12-05）

新版 `ChatGPT.app` 移除 `ipc.sock` 后，新建任务与桌面空闲续聊改走 Codex 官方持久队列（`~/.codex/queue_1.sqlite`）+ 可见 UI 深链 `codex://threads/<id>`（不走无头 `threads/wake`，后者无渲染窗会导致审批失败）：

```text
新建任务（transport = queue）：
  进程 1（创建者）：内置 codex app-server --listen stdio://
    → initialize(experimentalApi=true) → config/read / model/list
    → thread/start(ephemeral=false, cwd, model, effort, serviceTier?, YOLO?)
    → 仅首次创建时调 thread/name/set(首行裁剪 80 字，纯附件取文件名) 强制落盘空线程（重试绝不覆盖用户改名）
    → thread/settings/update(model, effort, serviceTier?, collaborationMode, YOLO?)
    → 关闭 stdin 并等待进程 1 完全退出释放线程
  进程 2（独立入队者，线程处于未加载状态，避免在临时进程内自发开跑）：
    → 落盘台账 stage=enqueueing（跨过此边界同一操作 UUID 绝不重复 thread/queue/add）
    → thread/queue/add(threadId, clientUserMessageId=操作 UUID, input 含文本/skills/localImage 快照)
    → 关闭 stdin 并等待退出 → 落盘 status=queued 与 queuedSubmissionId
  导航与回执：
    → 在 Daemon 串行导航锁下执行 open -a <app> codex://threads/<id>（防冷启动单导航槽互相覆盖）
    → 最多等待 3 秒轮询 rollout 的 UserMessage.client_id 关联：匹配则返回 accepted，否则如实返回 queued(opened=true)
    → 不提前把会话标为断连的桌面 working 态；由 ~/.codex/hooks.json 生命周期 Hook 上报真实工作/空闲/完成态
```

- **空闲续聊**：对 `state_*.sqlite` 确认为桌面/AskHuman 来源的未归档线程（排除 `codex_cli_rs` 终端线程），沿用同一套防重发台账经独立进程 `thread/queue/add` 入队。通过非阻塞探查 `~/.codex/thread-writer-locks/<id>.lock` 判定线程是否已被桌面加载：已持锁时不调用 `open`（不抢窗口焦点，由桌面 10 秒轮询自动拾取）；未持锁时调用 `open codex://threads/<id>` 立即拉起并执行。
- **运行中插话与停止按钮**：队列不提供运行中 `steer`，也无 `interrupt` 通道。当旧 `ipc.sock` 未连接时，控制台、IM `/msg` 与 iOS 对运行中会话放通至现有 `PreToolUse` Hook 插话队列（不再拦为 `desktopDisconnected`）；控制台「停止」按钮仅在每会话 `desktop.canInterrupt` 为真（旧 IPC 连通）时显示。权限审批由 `~/.codex/hooks.json` 的 `PermissionRequest` Hook 与桌面原生窗口承接。

## 原生自动标题（2026-11-01）

所有由 AskHuman 创建的 Codex Desktop 新任务共用此行为，覆盖手机、电脑与 IM。
描述前 80 字只作 AskHuman 内存中的临时展示；创建辅助进程及续接过程均不调用
`thread/name/set`，避免把临时描述写成正式名称，或在重试时覆盖用户手动改名。

创建首轮的 native `turnStart.context` 带 `threadStartKind="default"`。当前 App 的 owner
直接启动路径在「没有正式标题 + 带会话类型」时发出 `initial-title-requested`，由 App 现有
标题生成器决定模型与生成策略。标题生成异步进行，不延迟原任务；普通补充消息和继续会话
不额外设置此字段。已有正式名称仍由原生门槛保护。AskHuman 不实现独立的标题生成调用。

通过 owner／revision 验证的原生状态中的 `title` 更新 `SessionMeta`，再由已有 2 秒桌面观察
循环同步 Agent 列表；后续提问读取原生名称。数据库扫描不覆盖仍有效的最新流状态标题。
生成暂未完成时保留临时描述；历史会话不批量回填。

本机内置 `codex-cli 0.164.0-alpha.11.1` 的 App 代码已核对；
`scripts/codex-native-title.node-test.mjs` 只提取并执行已安装 App 的标题事件门槛，替换其生成
回调做契约检查，不运行模型，也不把 App 专有实现复制进仓库。未安装 Codex Desktop 的主机
跳过该检查。Rust 回归覆盖辅助进程无命名写入、首轮上下文、手动名称保护及标题状态同步。
本轮已通过 56 项 Rust 桌面回归、本机 App 事件门槛契约、Clippy（all targets／`-D warnings`）、
格式检查与 `./scripts/install.sh`。

2026-11-24 复核已装的 ChatGPT.app 26.1111.21308（Codex Desktop 现在的包名，bundle id 仍是
`com.openai.codex`，内置 `codex-cli 0.169.0-alpha.11.1`）：App 包的布局变了——渲染进程没有
`app-initial-*.js` 了，门槛在 `webview/assets/async/*.js` 的分块里（主进程包里还有一份），成了
启动函数返回对象的 `didStart` 方法，依赖改由一个解构参数传入。契约没变：只有 owner、直接启动、
没有正式标题且带会话类型时才发 `initial-title-requested`；新增的临时标题分支只与侧会话有关，
AskHuman 不经过。契约测试因此改为按内容在 App 包里找门槛（两份都执行），按解构的键名而不是
压缩后的变量名绑定它的依赖；故意改坏门槛的对照实验确认测试会失败。只做了静态执行，没有运行
App 或模型。

2026-11-30 复核已装的 ChatGPT.app 26.1120.50957（内置 `codex-cli 0.171.0-alpha.13.2`）：门槛里「是不是 owner」
改成问 `manager.hasLocalHistorySubscription(conversationId)`（App 自己在别处把它读作 `isOwner`），不再问
`getStreamRole`；其余条件没变（直接启动、没有正式标题且带会话类型；另有侧会话与 `threadSource="aeon"` 的分支，
AskHuman 不经过）。契约没变。契约测试的桩 `manager` 因此同时提供两种问法（owner 对应有订阅），六个场景全过；
把桩改成「一律有订阅」的对照实验会让 follower 那一条失败。只做了静态执行，没有运行 App 或模型。

2026-11-01 经用户批准，以 `gpt-6-luna`／低推理运行一次真实验收。首次准备空线程时，当前 CLI
对 `thread/read(includeTurns=true)` 返回 `list_turns is not supported yet`，此时没有提交任务；改为
元数据读取后沿用同一操作与线程续接，成功提交一轮任务。观察到名称由空变为原生生成的「回复收到」
（从续接操作开始约 7.4 秒，单样本），数据库、桌面接入元数据和 Agent 注册表三处一致。
验收线程已停止并归档，工作目录保持为空。当前旧会话另按用户确认的明确名称，通过原生改名工具补正，
并核对数据库与注册表一致；其他旧会话保持原名。

## 新建模型与思考强度

iOS 新任务另支持独立速度覆盖，`ModelSettings` 快照增加可选速度，线程创建与首轮接管使用同一档位；
缺省保持原继承行为，详见 [iOS Fast 规格](ios-task-speed.md)。

2026-10-25 确认：新任务跟随目标目录下 Codex 的有效默认配置，不增加模型选择 UI，也不固定模型或强度。
由创建辅助进程调用 `config/read`（`cwd` 为任务目录、`includeLayers=false`），使用返回的
`config.model` 与 `config.model_reasoning_effort`。配置层叠与项目信任由 Codex 解析，
AskHuman 不自行读写 TOML。配置未指定模型时从 `model/list` 选择 `isDefault`，未指定强度时取
所选模型的 `defaultReasoningEffort`；目录分页读取，找不到所选模型或无法解析默认值时明确报错，
不静默换模型。两项都已配置时不读取模型目录。

`thread/start` 显式传 `model` 和 `config.model_reasoning_effort`；成功取得线程 ID 后，将模型与
强度的快照作为 `modelSettings` 和 ID 一起落台账。已有 ID 的失败重试复用此快照；尚未创建线程
的明确失败可在重试时重新解析配置。旧版已创建、尚未提交首轮且没有快照的记录，在首次续接时
解析并保存当前有效配置，仍复用原线程。accepted / unknown 的既有幂等规则不变。

App 接管空线程可能建立 `reasoning_effort=null` 的协作模式，单靠 `inheritThreadSettings=true`
不能保留用户配置的强度。因此创建首轮同时显式传 `model` / `effort` 和
`collaborationMode={mode:"default",settings:{model,reasoning_effort,developer_instructions:null}}`。
协作模式优先于顶层模型 / 强度，必须保持两处一致；`developer_instructions:null` 使用 Codex
该模式的内置指令。后续普通发送不带这些覆盖，继续沿用用户在现有聊天里的设置。

## 验证与参考

2026-10-31 iOS 后续消息接入：主分支独立快照的 Rust iOS 255 项、手机会话路由 16 项、Desktop 49 项与 Swift 相关 52 项通过，开发目录的 iOS App 编译成功；
`scripts/install.sh` 安装后用户确认手机出现输入栏并发送成功，本开发聊天实际收到该测试消息。空闲续聊、附件与异常回执由自动测试覆盖，未逐项真机验收；手机新增的不明结果提示与人工解除尚待后续 App 分发。

实测机器：ChatGPT.app `26.930.31730`，内置 Codex `0.160.0`；运行时路径为
`Contents/Resources/codex-cli/bin/codex`。已验证私有 IPC v11、canonical turnHistory、
独立目录的空聊天创建、持久化、owner 接管、首条回复及原生中断。
运行偏好改版已通过 Rust 1196 项（2 项忽略）、Vitest 192 项、Node 5 项及 Clippy；覆盖选择矩阵、原因分类、无 socket 的安装检测、配置往返、焦点同步、异步竞态、刷新恢复和 App-only 表单。
适配器测试覆盖帧、不同广播版本的快照与增量、owner / revision 校验、canonical 顺序、请求答案映射、权限范围、
只读发现和台账；安装版已验证原生新建、继续回复、运行中补充进入同一 turn、停止、相同 UUID 去重和未知结果
禁止重发。测试聊天停止后已归档。运行中补充确认的是 App
接收记录，不将它表述为模型已执行。原生提问 / 审批通过协议与映射测试，尚未逐类做真人 IM
实机验收；原生 GUI 自动化工具无法绑定独立 AskHuman 二进制；设置卡已用真实 Vue 组件和原有样式在浏览器中核对布局、切换显示，浏览器后端为测试桩，不冒充实机 IPC 验证。

参考 [Codex Mobile Bridge](https://github.com/try2love/codex-mobile-bridge/tree/9059cbaa077f55ab4b5ea30333b7b70dee5f509e)
固定提交 `9059cbaa` 的 `bridge/ipc.py`、`service.py`、`create.py`、`model.py`。
该协议是 App 私有实现，不能视为稳定公开 API；不兼容时只显示原因，不发送降级命令。
第三方署名与 MIT 许可保存在 `src-tauri/src/codex_desktop/NOTICE.md`。

设置交互已获用户验收：卡片末尾的偏好与结果、回退原因及右侧刷新按钮、双向切换的即时检测反馈。

2026-10-07 创建契约修复已安装并经用户真实 IM 验收，安全重试通过故障注入和安装版 accepted
回执复验。随后证实新 App 接管空线程时重新应用 :workspace，导致仅靠
`inheritThreadSettings=true` 的首轮没有保持 YOLO。已将首轮改为显式传递 YOLO，安装后
独立测试线程的 turn_context 为 never / danger-full-access，permission_profile=disabled；
默认路径仍受限，同 UUID 返回原回执且未重复发送。证据见
`docs/plans/codex-task-launch-contract-fix.md` §7。

2026-10-25 模型 / 思考强度继承修复通过 Codex Desktop 相关 Rust 测试 32 项、全目标 Clippy
和 `scripts/install.sh`。本机 ChatGPT.app `26.1021.31345`、内置 Codex
`0.164.0-alpha.11.1` 的 `config/read` 在另一个工作项目目录和 HumanInLoop 目录均返回
`gpt-6-astra` / `max`，来源为用户配置；`model/list` 中该模型的内置强度为 `medium`。
安装版真实创建验证线程 `01a170e3-2bdb-7731-83a8-a6094aeba534` 的首轮 `turn_context` 为
`model=gpt-6-astra`、`effort=max`、`collaboration_mode.settings.reasoning_effort=max`，
YOLO 仍为 `never` / `danger-full-access`。同操作 UUID 重提返回原 ID 与模型快照；验证线程已
停止并归档。默认权限创建、未配置时的模型目录回退、跨页解析、旧台账补齐和失败续接由自动测试覆盖。
