# 会话标记与用户标题（Session Marks & User Titles）

- 状态：**已定稿并已实现**（2026-12-14，七轮 AskHuman 对话对齐；视觉方向在原型中定稿；P1–P3 见 §7）
- 分支：`feat/session-marks`（独立 Dev Worktree `../HumanInLoop-marks`）· 关联项目待办「支持给会话增加标记，在头像角落显示字母、符号等」
- 范围：给本机会话加「角标 + 颜色 + 短标签」；让你在弹窗里直接改会话标题，并把它同步到终端与 Agent 原生界面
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
| D5 | 作用域 | 仅本机会话。跨设备（iOS / 其他 Mac）另立待办 |
| D6 | fork | 不继承。新会话是新的标记起点 |
| D7 | 留存 | 不过期，上限 1000 条，满了淘汰最久未动的 |
| D8 | 角标外观 | 头像右下角的圆角方块，边长 0.56 × 头像，1.5px 同底色描边；Console 的状态点移到右上角 |
| D9 | 显示面 | 弹窗（侧栏行、小窗行、顶栏会话 chip、会话卡）+ Console（侧栏行、详情头）+ History 行。到达提示、小窗消息 toast、插话窗、fork 窗、待办认领徽章不做 |
| D10 | 标签位置 | 侧栏：并入类型标签行（第三行，带标签的提问行 80→103px）；顶栏：标题之后，`.workspace-heading` 窄于 480px 时让出（最先让出，早于时间 ≤ 320、文件夹 ≤ 300、箭头 ≤ 200）；Console：行内与详情头 |
| D11 | 图标库 | Material Symbols Rounded Fill（Apache-2.0）：4 个手绘形状（圆点 / 方块 / 三角 / 菱形）+ 20 个 Material 图标，内联 SVG，不依赖系统字体。许可证与 NOTICE 随仓库 |
| D12 | 常用标记 | 从已在用的标记按使用次数派生，不另存历史；新建标记自动选一个未用颜色 |
| D13 | 改标题 | 弹窗会话详情里可以改标题（与标记同一个编辑器）。你改的标题**钉住**：Agent 之后再命名会被拒绝并被告知停止命名 |
| D14 | 不提供「恢复自动命名」 | 钉住后 Agent 上下文里已有「停止命名」的指令，解除钉住会让 AskHuman 与终端失去同步。标题随时可再编辑；编辑器的「还原」只撤销未保存的修改 |
| D15 | 标题同步范围 | AskHuman → 终端（Rex / tmux / Zellij / OSC 2）→ Agent 原生界面（沿用 `native_title` 的各宿主能力）。Antigravity（语言服务器只认 Agent 自己的进程）与 Codex 桌面版线程（只有桌面版自己的工具能改打开中的线程）没有 Daemon 侧通道，不写；终端同步仅 macOS（Daemon 靠读取 Agent 进程的环境找到终端），Linux / Windows 上标记与改标题照常可用，只是不同步终端 |
| D16 | 新任务预填 | 新建任务表单「Agent」下方一行「标记（可选）」，复用编辑器的字符 + 颜色 + 标签 + 常用标记；不含标题。只有**终端任务**有 launch id 可以追踪到会话，所以目标是另一台 Mac、或任务走桌面版（Codex / Cursor / Antigravity 桌面版、DeepSeek Harness）时整行隐藏 |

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
- **右键菜单**（弹窗侧栏行、Console 侧栏行）：颜色色板、常用标记、「编辑标记与标题…」、「清除标记」。
- **编辑器**（弹窗会话卡 / Console 详情头的 ✎）：标题输入、字段（`SessionMarkFields`：字符输入含内置图标选择、颜色、标签、常用标记）；保存后显示逐层同步结果。编辑器打开后一直保持，直到你关闭（点外部不关闭，免得改到一半丢掉）；「还原」只撤销未保存的修改。
- **新建任务表单**（`NewTaskMark`）：收起时是一行（「添加标记…」，有标记时显示角标和标签 / 颜色名，旁边有「清除」），展开后就是编辑器的同一组字段；没动过的颜色跟随「还没有会话在用的第一个颜色」。标签超长时按钮置灰并说明原因；启动成功后清空并收起；启动失败保留，便于重试。
- 文案走 i18n（`en` / `zh`），不在组件里写死。

## 7. 实现阶段与验收

| 阶段 | 内容 |
|---|---|
| P1 | 标记存储、`SessionEdit::SetMark`、`session-marks-updated`、`useSessionMarks`、`SessionAvatar` 与全部显示面、右键菜单与编辑器（标记部分）、24 个内置图标与许可证 |
| P2 | 标题编辑与同步：`pinned` 标题、Agent 命名拒绝、Daemon 侧终端层、原生写入、逐层结果 |
| P3 | 新建任务表单预填、`SessionEdit::ArmLaunchMark`、Daemon 的待应用表；字段从编辑器拆成 `SessionMarkFields` 供两处共用 |

验收：`pnpm test`、`cargo test`、`cargo clippy -D warnings` 全绿；Dev Instance 下用假 Agent（伪造 `rex` / `tmux` / `zellij` 与 pty）验证标题同步的逐层结果；不在测试里碰真实会话或真实 home。真实会话的终端与原生标题同步由你挑一个会话改名再改回来验证。

## 8. 不做的事

- 到达提示、小窗消息 toast、插话窗、fork 窗、待办认领徽章上的标记。
- 跨设备同步（另立待办）。
- 桌面版任务（Codex / Cursor / Antigravity 桌面版、DeepSeek Harness）的新任务预填：它们用 `operation_id` 走四套不同的后端，没有 launch id，表单里该行隐藏。要支持，得先让各后端把会话 id 回给表单。
- Windows 上的终端标题同步。
- Codex 桌面版的实时改名：先出内部 IPC 的评估报告，批准后才实现。
