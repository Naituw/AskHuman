# 会话标记与用户标题（Session Marks & User Titles）

- 状态：**已定稿并已实现**（2026-12-14，七轮 AskHuman 对话对齐；视觉方向在原型中定稿；P1–P3 见 §7）。**跨设备同步**（Mac 互联 + iOS 显示与编辑，P4–P6，§9）2026-12-15 补充实现
- 分支：`feat/session-marks`（独立 Dev Worktree `../HumanInLoop-marks`，已发布于 v0.21.1）；跨设备部分 `feat/session-marks-sync`（同一 Worktree）· 关联项目待办「支持给会话增加标记，在头像角落显示字母、符号等」「标记与标题的跨设备同步」
- 范围：给会话加「角标 + 颜色 + 短标签」；让你直接改会话标题，并把它同步到终端与 Agent 原生界面；已配对的其他 Mac 和 iPhone 能看到这些标记，也能请求会话所在的 Mac 修改标记和标题
- 前置阅读：[`session-title-sync.md`](session-title-sync.md)（标题流水线）、[`../architecture-invariants.md`](../architecture-invariants.md)「Session titles」

## 1. 要解决的问题

同时跑好几个 Agent、每个 Agent 又有好几个任务时，侧栏、顶栏、Console 里的头像都是同一个 Agent logo，一眼分不出谁是谁。标题要等 Agent 自己命名，也常常不是你想要的叫法。

## 2. 已对齐的决策

| # | 主题 | 结论 |
|---|---|---|
| D1 | 标记构成 | **一个字符的角标** + **颜色** + 可选**短标签**（≤ 8 字，如「前端」「iOS发版」）。绑定 `(agentKind, sessionId)`，持久保存 |
| D2 | 谁来设置 | 只有你：弹窗侧栏右键 / 顶栏会话卡 / Console；新建任务表单可预填。**Agent 不能改**（没有 CLI、没有 MCP 工具） |
| D3 | 角标字符 | 一个文字类字符（字母 / 数字 / 汉字 / 符号），或 24 个内置图标之一（`i:<name>`）。**不允许彩色 emoji**。只选颜色时默认 `i:circle` |
| D4 | 颜色 | 10 个等明度的颜色 id（红 / 橙 / 金 / 绿 / 青 / 蓝 / 靛 / 紫 / 粉 / 灰）；存颜色 id，不存色值 |
| D5 | 作用域 | 标记与标题**归属会话所在的那台 Mac，只有它写入**。其他已配对的 Mac 和 iPhone 持有同步来的副本，要改时向归属 Mac 发 `session.edit`（与 `follow.set`、`task.create` 同一种模式）。没有任何一台设备在本地改自己持有的副本（§9） |
| D6 | fork | 不继承。新会话是新的标记起点 |
| D7 | 留存 | 不过期，上限 1000 条，满了淘汰最久未动的 |
| D8 | 角标外观 | 头像右下角的圆角方块，边长 0.56 × 头像，1.5px 同底色描边；Console 的状态点移到右上角。Console 侧栏用的是矮图标（`BrandBadge` 的 `compact` 尺寸，宽 = 1.25 × 高）：那里角标边长 0.46 × 图标高、描边 1px，状态点 7px 实心——侧栏是扫一眼的地方，角标只要看得出大致形状；新增 Agent 不需要任何适配，形状只由图标的高决定 |
| D9 | 显示面 | 弹窗（侧栏行、小窗行、顶栏会话 chip、会话卡）+ Console（侧栏行、详情头）+ History 行。到达提示、小窗消息 toast、插话窗、fork 窗、待办认领徽章不做 |
| D10 | 标签位置 | 侧栏：并入类型标签行（第三行，带标签的提问行 80→103px）；顶栏：标题之后，`.workspace-heading` 窄于 480px 时让出（最先让出，早于时间 ≤ 320、文件夹 ≤ 300、箭头 ≤ 200）；Console：行内与详情头 |
| D11 | 图标库 | Material Symbols Rounded Fill（Apache-2.0）：4 个手绘形状（圆点 / 方块 / 三角 / 菱形）+ 20 个 Material 图标，内联 SVG，不依赖系统字体。许可证与 NOTICE 随仓库 |
| D12 | 常用标记 | 从已在用的标记按使用次数派生，不另存历史；新建标记自动选一个未用颜色 |
| D13 | 改标题 | 弹窗会话详情里可以改标题（与标记同一个编辑器）。你改的标题**钉住**：Agent 之后再命名会被拒绝并被告知停止命名 |
| D14 | 不提供「恢复自动命名」 | 钉住后 Agent 上下文里已有「停止命名」的指令，解除钉住会让 AskHuman 与终端失去同步。标题随时可再编辑；编辑器的「还原」只撤销未保存的修改 |
| D15 | 标题同步范围 | AskHuman → 终端（Rex / tmux / Zellij / OSC 2）→ Agent 原生界面（沿用 `native_title` 的各宿主能力）。Antigravity（语言服务器只认 Agent 自己的进程）与 Codex 桌面版线程（只有桌面版自己的工具能改打开中的线程）没有 Daemon 侧通道，不写；终端同步仅 macOS（Daemon 靠读取 Agent 进程的环境找到终端），Linux / Windows 上标记与改标题照常可用，只是不同步终端 |
| D16 | 新任务预填 | 新建任务表单「Agent」下方一行「标记（可选）」，复用编辑器的字符 + 颜色 + 标签 + 常用标记；不含标题。只有**终端任务**有 launch id 可以追踪到会话，所以任务走桌面版（Codex / Cursor / Antigravity 桌面版、DeepSeek Harness）时整行隐藏。目标是另一台 Mac、或在 iPhone 上新建任务时，标记随 `task.create` 的可选字段 `mark` 发给归属 Mac，由它走本机同一条「启动标记」路径；归属 Mac 在 `task.options` 里按 Agent 声明 `markPreset`（现在启动会走终端），表单据此决定显示不显示这一行，不认识这个字段的旧 Mac 也就不会显示（§9.2） |
| D17 | 同步范围 | 归属 Mac 自己的存储仍按 D7（不过期、上限 1000 条）。**发给其他设备的表**是两部分的并集：Agent 列表里还有的会话的标记（运行中、空闲，加最近结束的那几个，也就是手机 Agent 页看得到的那些），与**最近 15 天内写入过的标记**（按日取整：某天写入的，到第 15 天结束前都算近），硬上限 1000 条。表的大小因此跟着最近的使用走，不跟着使用年限一路涨；整表只对声明会解压的设备压缩发送。代价：15 天前设置、此后没再动过、也已不在 Agent 列表里的标记，在归属 Mac 上照常显示，但手机和其他 Mac 上这类会话（只剩历史行）不再画角标；会话重新出现在 Agent 列表里，或任何一端改过一次，它就回到表里。增量（`marks.delta`）与握手时「表没变就不重发」暂不做，跑 2–3 周看流量账再定 |

## 3. 数据模型

文件 `~/.askhuman/state/session-marks.json`，**Daemon 是唯一写入者**（临时文件 + rename 原子替换），GUI Host 按 stat 缓存读取：

```json
{
  "version": 1,
  "entries": {
    "claude:6f1d…": { "glyph": "F", "color": "blue", "label": "前端", "updatedAtMs": 1765700000000 },
    "codex:019a…":  { "glyph": "i:rocket", "color": "orange", "label": "", "updatedAtMs": 1765700100000 }
  }
}
```

- 键：`{agentKind}:{sessionId}`。
- `glyph`：恰好一个 Unicode 标量值（拒绝空白、控制字符、组合记号、变体选择符、ZWJ 和默认彩色呈现的 emoji），或内置图标 `i:<name>`。字母写入时规范成大写。
- `color`：十个颜色 id 之一。
- `label`：折叠空白后 ≤ 8 个字符，可空。
- 容量：1000 条，超出淘汰 `updatedAtMs` 最小的；没有过期时间。

用户标题仍存在 `session-titles.json`，条目新增 `pinned: true`（见 §5）。

## 4. 协议与跨进程更新

- 新增一对 GUI→Daemon 请求 / 回复 `ClientMsg::SessionEdit { op }` / `ServerMsg::SessionEdit { result }`（与 `AgentMessage`、`DshOperation` 同类）；`op` 为 `setMark` 或 `setTitle`。`protocol_v7_wire_contract_is_frozen` 的两张变体表同步更新。
- 读不走 Daemon：GUI Host 直接读 `session-marks.json`；每个 GUI Host 监视该文件，变化时发 Tauri 事件 `session-marks-updated`，各窗口重载（与 `todos-updated` 同一做法）。
- 新任务预填：`op` 还有 `armLaunchMark { agent, launchId, mark }`。终端任务在 `commands::new_task_launch` 里先创建私有 `LaunchRecord`（`record.id` 就是 helper 放进 Agent 环境的 launch id），**在打开终端之前**把标记交给 Daemon；Daemon 把它存在内存里的待应用表（≤ 30 分钟，因为 Agent 可能停在「信任此文件夹」很久，而原有的 launch watch 只有 60 秒；≤ 64 条，满了让最旧的；登记时顺手清掉过期的），Agent 以该 launch id 的首个事件上报会话时取出一次并写入标记（`apply_launch_mark`）。会话此时已经有标记（你抢先手动设了）则不覆盖。交给 Daemon 失败不阻止任务启动，只记一行日志。没有用 `RegisterLaunch`：它只服务 fork，新任务路径从不登记 launch watch；`armLaunchMark` 只是 `SessionEdit` 的 `op` 的一个新取值，不增减 `ClientMsg` / `ServerMsg` 的变体，也不升 `PROTOCOL_VERSION`；不认识它的旧 Daemon 会回错误，任务照常启动，只是没有标记。

## 5. 用户标题

`SessionEdit::SetTitle` 的处理（`daemon/runtime/session_edit.rs`）：

1. 规范化标题（`session_titles::sanitize`），为空则拒绝。
2. 读取 Agent 当前的原生手动标题作基线（与 Agent 命名同一条逻辑），把标题写成 `pinned` 显式标题：之后 Agent 的 `agents title` 与 `set_session_title` 一律回「正在保留手动标题，停止自动命名」，不再覆盖，也不能清除。拒绝发生在两处：CLI / MCP 进程在动终端与 Antigravity 之前先查一次（`Caller::pinned_report`，终端和 Antigravity 层由调用方进程写，不先拒绝就已经被改了），Daemon 在 `handle_set_session_title` 入口再拒一次。`pinned` 条目不受 30 天 TTL 约束，容量淘汰时排在最后。
3. 在历史里记为 `Manual` 来源，发布到各界面（`publish_session_title`）。
4. 并行写终端与 Agent 原生界面，**有界等待**后把逐层结果返回给编辑器：

| 层 | 通道 | 结果 |
|---|---|---|
| AskHuman | 显式标题库 | 总是成功 |
| 终端 | 由 Agent 进程的环境找到 Rex / tmux / Zellij，否则 OSC 2 写到最外层 TTY | 完成 / 跳过（Agent 没在运行、没有可识别的终端、设置里关闭）/ 失败 |
| Agent 原生界面 | `native_title::Writer`：Cursor 实时；Claude 下一条消息后；Grok / Pi / DeepSeek 实时；Codex 写入后重新打开会话可见 | 已写入 / 排队 / 跳过 / 失败 |

终端与原生写入沿用设置里的两个同步开关；总开关「允许 Agent 更新会话标题」只管 Agent 自己的命名，不管你手动改标题。

终端层原本在 CLI 进程里跑（继承 Agent 的环境）。Daemon 里没有那份环境，所以读取 Agent 进程的环境（macOS 用 `KERN_PROCARGS2`），把 `REX_*`、`TMUX`、`ZELLIJ*` 原样传给子进程，使 `rex` / `tmux` / `zellij` 指向与 Agent 同一个实例。

## 6. 界面

- **头像角标**：`SessionAvatar` 包装 `BrandBadge`，右下角叠一个角标；`MarkLabelPill` 是标签胶囊。
- **右键菜单**（弹窗侧栏行、Console 侧栏行）：颜色色板、常用标记、「编辑标记与标题…」、「清除标记」。常驻窗口的侧栏行在这组标记项之上还有会话的通用操作（Agent 窗口、历史记录、项目待办、访达、终端、复制会话 ID），见[常驻收件箱 D128](persistent-popup-inbox.md)。
- **编辑器**（弹窗会话卡的 ✎ / Console 详情头「⋯」菜单里的「编辑标记与标题…」）：标题输入、字段（`SessionMarkFields`：字符输入含内置图标选择、颜色、标签、常用标记）；保存后显示逐层同步结果。编辑器打开后一直保持，直到你关闭（点外部不关闭，免得改到一半丢掉）；「还原」只撤销未保存的修改。
- **新建任务表单**（`NewTaskMark`）：收起时是一行（「添加标记…」，有标记时显示角标和标签 / 颜色名，旁边有「清除」），展开后就是编辑器的同一组字段；没动过的颜色跟随「还没有会话在用的第一个颜色」。标签超长时按钮置灰并说明原因；启动成功后清空并收起；启动失败保留，便于重试。
- **其他 Mac 的会话**：弹窗侧栏、小窗行、顶栏 chip、会话卡，Console 侧栏与详情头，History 行都画同步来的副本；右键菜单和编辑器与本机会话是同一套，保存时发给归属 Mac，它的拒绝原因原样显示。归属 Mac 未配对 / 离线 / 版本较旧时菜单项置灰并写明原因（§9.3）。
- **不能带标记的行**（没有会话 ID 的终端行、不属于任何 Agent 会话的请求）：右键仍给出一个置灰的菜单项，说明为什么，不再什么都不发生。
- **iPhone**：见 §9.4。
- 文案走 i18n（`en` / `zh`），不在组件里写死。

## 7. 实现阶段与验收

| 阶段 | 内容 |
|---|---|
| P1 | 标记存储、`SessionEdit::SetMark`、`session-marks-updated`、`useSessionMarks`、`SessionAvatar` 与全部显示面、右键菜单与编辑器（标记部分）、24 个内置图标与许可证 |
| P2 | 标题编辑与同步：`pinned` 标题、Agent 命名拒绝、Daemon 侧终端层、原生写入、逐层结果 |
| P3 | 新建任务表单预填、`SessionEdit::ArmLaunchMark`、Daemon 的待应用表；字段从编辑器拆成 `SessionMarkFields` 供两处共用 |
| P4 | Mac 互联：`marks` 能力位、`marks.state` 流（范围按 D17 过滤、压缩、落后的设备下一个 tick 补发）、对端的 `session.edit`；接收端的镜像存储、`Op::OnMac`、远端会话的显示与编辑（§9.1–9.3）；不能带标记的行给出说明 |
| P5 | iPhone 显示：协议与词表（Swift）、引擎里的表与持久化、角标 / 标签胶囊 / 24 个图标资源、所有显示面（§9.4） |
| P6 | iPhone 编辑：`session.edit` 的发送、编辑器 sheet、长按菜单与 Agent 详情页入口（§9.4） |
| P7 | 新任务预填跨设备：`task.create.mark` 与 `task.options` 的 `markPreset`；iPhone 与 Mac 的新建任务表单（目标为另一台 Mac 时）都能预设标记（§9.2、§9.4） |

验收：`pnpm test`、`cargo test`、`cargo clippy -D warnings`、iOS 的 `swift test` 与 `AskHumanMarkUITests` 全绿；Dev Instance 下用假 Agent（伪造 `rex` / `tmux` / `zellij` 与 pty）验证标题同步的逐层结果；不在测试里碰真实会话或真实 home。真实会话的终端与原生标题同步由你挑一个会话改名再改回来验证。

## 8. 不做的事

- 到达提示、小窗消息 toast、插话窗、fork 窗、待办认领徽章上的标记。
- 其他设备本地修改自己持有的副本，或把它当成一份可离线编辑的数据：副本只读，改动一律发给归属 Mac（§9.1）。
- 手机上编辑 Agent 的名字、或在手机上给还没有会话 ID 的请求加标记。
- 桌面版任务（Codex / Cursor / Antigravity 桌面版、DeepSeek Harness）的新任务预填：它们用 `operation_id` 走四套不同的后端，没有 launch id，表单里该行隐藏（手机与另一台 Mac 的表单也一样，由 `markPreset` 决定）。要支持，得先让各后端把会话 id 回给表单。
- Windows 上的终端标题同步。
- Codex 桌面版的实时改名：先出内部 IPC 的评估报告，批准后才实现。
- `marks.state` 的增量（`marks.delta`）与握手时「表没变就不重发」：D17 的范围过滤加压缩已经把表压到几 KB；先看 2–3 周的流量账，数字不好看再做（做增量就要为它设计 `rev` 衔接、丢包后的 `resync` 与回放测试，复杂度不低）。

## 9. 跨设备：Mac 互联与 iPhone

### 9.1 原则

- **归属 Mac 是唯一写入者。** 标记和标题存在会话所在那台 Mac 上（§3 的文件和 `session-titles.json`）。别的 Mac、iPhone 持有的只是它发来的副本，只用来画；要改，发 `session.edit` 给归属 Mac，由它按本机同一条路径（词表校验、`SessionEdit`、标题的 `pinned` 与逐层同步）执行，再把结果和新的表发回去。
- 没有任何一端在本地先改再同步，所以不存在合并与冲突：两台设备几乎同时改同一个会话，后到的覆盖先到的，两端最终都看到归属 Mac 的那份。
- 词表和校验规则只有一份（`src/lib/sessionMarkVocab.json` / `sessionMarkCases.json`）。Rust、TypeScript、Swift 都读它；手机端的校验只用来提前提示，归属 Mac 才有最终决定权，它的拒绝原因原样显示给你。

### 9.2 协议（线上，v1 的增量字段，不升版本）

| 消息 | 方向 | 内容 |
|---|---|---|
| `hello.sessionMarks` | 手机 / 对端 Mac → 本机 | 「我会画标记、会发 `session.edit`」。为 false 时整个字段省略 |
| `caps.sessionMarks`（`hello.ack`） | 本机 → 对端 | 「我会发 `marks.state`、接受 `session.edit`」。为 false 时省略 |
| `marks.state` `{rev, marks[]}` | 本机 → 对端 | 流 `marks` 的整张表：`{key, glyph, color, label, updatedAtMs}`，范围见 D17（≤ 1000 条，`MAX_SYNCED_MARKS`，与归属 Mac 的存储上限、接收 Mac 的副本上限相同，有测试守着），按 key 排序；握手后**一定**发一次（空表也发，接收端据此清除旧副本），之后每次变化与 `resync` 时发；某台在线设备持有的表落后于当前的（例如本机的 broker 连接断过又回来，对端没看到离线）时，下一个 tick 补发，不必等下一次变化；`rev` 单调，`rev` 不大于已持有的（旧的与重复的）被丢弃，对端 Mac 要等副本落盘成功才记下这个 `rev`。属于可压缩的列表流：对端在 `hello` 里声明 `compression` 就收到压缩形式（≥ 512 字节才压），否则原样 |
| `session.edit` | 对端 → 本机 | `{clientMsgId, agentKey, op: setMark \| setTitle, mark?, title?}`；`setMark` 的 `mark` 缺省表示清除；`setTitle` 带 `title`（≤ 4096 字节，空白由归属 Mac 折叠）；`agentKey` ≤ 512 字节 |
| `session.edit.result` | 本机 → 对端 | `{clientMsgId, agentKey, op, ok, error?, mark?, title?}`：成功时 `mark` 是归属 Mac 实际保存的（大写规范化后），`title` 是 `{title, layers[]}`，`layers` 是 §5 的逐层同步结果；失败时 `error` 是一句话原因 |
| `task.options` 的 `agents[].markPreset` | 本机 → 对端 | `true` = 现在在这个 Agent 上启动任务会走终端，可以带标记；其它情况省略。判断与启动用同一条路由规则（`agent_start::route`），所以表单显示这一行时 Mac 一定能处理 |
| `task.create` 的 `mark` | 对端 → 本机 | `{glyph, color, label?}`，与 `marks.state` 里的字段同形。归属 Mac 先按词表校验（不合法则整个任务以 `markInvalid` 失败，什么都不会启动），再在打开终端**之前**登记为这次启动的标记，Agent 以该 launch id 上报会话时落盘（与桌面表单同一条 `LaunchMarks` 路径）。属于任务内容：同一个 `clientMsgId` 带不同的 `mark` 回 `conflict` |

- 幂等：`session.edit` 走与 `task.create`、`follow.set` 同一份网关日志（`clientMsgId` + 内容哈希）。重复消息回放原结果；同 ID 不同内容回 `conflict`；原请求仍在执行时不重复执行；日志里有记录却没有结果（Mac 重启过）回 `interrupted`。
- 不认识这些消息的旧 Mac / 旧 App 看不到能力位，什么也不会收到；新的一端对旧 Mac 的行为是置灰并说明「版本较旧」，不发送。
- 夹具在 `ios/Fixtures/wire-v1/messages.json`（hello / hello.ack、`marks.state` 空表与有表、`session.edit` 设置 / 清除标记与改标题、`session.edit.result` 各种结果、带 `markPreset` 的 `task.options` 与带 `mark` 的 `task.create`），Rust 与 Swift 都跑。

### 9.3 其他 Mac（接收端）

- 镜像存在同一个 `session-marks.json` 的 `remote[hostId][key]` 里，**仍然只有 Daemon 写**：每收到一张表就整表替换这台 Mac 的副本（最多 1000 条，与发送端的上限相同）；取消配对或配对表里不再有它时清除；没有 `remote` 段的旧文件照常读取。GUI 读取并合并到 `sessionMarks` 与 `remoteSessionMarks`，各窗口经同一个 `session-marks-updated` 事件刷新。
- 编辑远端会话走 `Op::OnMac { host_id, edit }`，由 Daemon 的对端客户端发 `session.edit`，等 `session.edit.result`。这是 `Op` 的一个新取值，不增减 `ClientMsg` / `ServerMsg` 变体，不升 IPC `PROTOCOL_VERSION`（仍为 7）。
- 前端用 `markBlockOf(host)` 判断能不能改：未配对（`notPaired`）、离线（`offline`）、对端版本不支持（`tooOld`）。三种情况菜单项都置灰并写明原因，不隐藏、不静默失败。

### 9.4 iPhone

- **显示**：手机把每台 Mac 最后发来的表（整表替换，按 `rev` 去重，握手时 `hello.ack` 重置并丢弃过期的表）留在该 Mac 的 `MacMeta` 里，下次启动在 Mac 回应前就能画。表的范围由 Mac 按 D17 决定，手机照单全画：历史行里太久没动的会话没有角标，不是手机丢了。显示面：收件箱行、Agent 列表行与详情头、请求页头、会话信息 sheet、历史行与历史详情头。角标几何与桌面一致（边长 0.56 × 头像、右下角、1.5pt 同底色描边、颜色渐变）；标签胶囊紧跟标题；Agent 列表行的状态点移到右上角腾出右下角。角标对 VoiceOver 隐藏，标签胶囊的文字会被读出。
- **内置图标**：`ios/AskHuman/Resources/Assets.xcassets/MarkIcons/` 里 24 个模板 SVG，由 `ios/Tools/mark-icons/make-mark-icons.mjs` 从桌面同一份 Material Symbols 路径生成（Apache-2.0，NOTICE 同目录）；`lint-repo-invariants` 的 `ios-mark-icons` 检查资源与生成脚本一致。手机不认识的图标（更新的 Mac 加的）显示圆点。
- **词表**：Swift 的颜色 / 图标 / 长度由 `scripts/gen-session-mark-vocab-swift.mjs` 从 `sessionMarkVocab.json` 生成（`--check` 在 `lint-repo-invariants` 里跑），`SessionMarkCases` 测试在 Swift 里跑 `sessionMarkCases.json` 的全部用例。
- **编辑**：长按任意一行（收件箱、Agent、历史、请求页头、历史详情头）→「编辑标记与标题…」「清除标记」；Agent 详情页不再放导航栏顶层按钮，改为点击头部 44pt 头像或标题旁已有的标签胶囊弹出同一个轻量原生菜单，长按头部卡片亦同；请求详情页与历史详情页保持整行点击进入 `SessionInfoSheet`，在 `SessionInfoSheet` 内点击顶部 40pt 头像或标签胶囊（弹轻量菜单）或底部「编辑标记与标题…」操作行（关闭半屏页后再弹出编辑器）均可编辑。编辑器是一个 sheet：预览行、标题、符号输入、24 个内置图标、10 个颜色、标签、常用标记（本机已在用的、按次数排序，不含当前这条）、清除；没有标记时建议一个本机还没人用的颜色。**保存只发改动的部分**：先标记、后标题；标题保存后 sheet 保持打开，展示 AskHuman / 终端 / Agent 原生三层的同步结果，点「完成」关闭；只改标记则直接关闭。失败时错误留在 sheet 里（归属 Mac 的拒绝原因原样显示），已经成功的那一半不会重发。
- 手机不能编辑时（Mac 离线、版本较旧、已取消配对），长按菜单、头像点击菜单以及 `SessionInfoSheet` 底部操作行均显示置灰说明，不隐藏、不静默失败。
- **新任务**：新建任务表单在「Agent」之后有一行「标记」，只在所选 Agent 的 `markPreset` 为 true 时出现；点进去是和编辑器共用的字段页（`SessionMarkFields`：符号、24 个图标、颜色、标签、常用标记、清除），改动即时写进表单（`TaskComposer.markInput`），行上显示结果。标记只属于这一个表单（和「允许 Max」一样，不会记到下一个任务）；符号或标签 Mac 不会接受时，行上提示「检查标记」并且不能开始。换 Agent 后标记留在表单里，只是对不能带标记的 Agent 不发送；换 Mac 清空。Mock 后端会在任务匹配到会话时把标记落到新会话上，供 UI 测试验证。
- 对应的 `RemoteBackend` 接口与 `MockBackend` 的 `marks` 场景（`-AHMock YES -AHScenario marks`，另有 `-AHFailSessionEdit <原因>` 让下一次编辑被拒绝）供预览与 UI 测试使用。
