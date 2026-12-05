# 需求：从桌面 GUI 创建 Agent 任务（新建任务窗口）

> 2026-10-04 扩展：macOS Codex 按设置中的运行偏好自动选择目标（默认优先 Desktop App，可改为优先 CLI）；表单不再增加目标选择步骤。其就绪、原生执行和“首条任务 accepted 后待办出队”语义见 [Codex App 接入](codex-desktop-session-integration.md)。本文以下 Terminal / LaunchRecord 约定适用于终端目标。

> 状态：已实现（2026-07-21）。
> 关联计划：`docs/plans/gui-agent-task-launch.md`
> 依赖 / 复用：`docs/specs/im-agent-task-launch.md`（LaunchRecord + 原生终端启动链路、
> Agent readiness 判定、workspace 索引）、`docs/specs/todo-whats-next.md`（项目待办）、
> `docs/specs/menu-bar-tray.md`（GUI Host 统一窗口）。Todo 附件随任务启动的后续扩展见
> `docs/specs/todo-attachments.md`。
> 平台：macOS（Terminal.app）与 Windows（Windows Terminal `wt.exe`）；Linux 仍后置。

## 1. 背景与目标

IM `/new` 已支持从四种 IM 选择 workspace / Agent / 权限并在 macOS 或 Windows 上启动真实交互式 Agent 会话。
本需求把同一能力搬到本地 GUI：

1. 新增一个**通用的「新建 Agent 任务」独立窗口**（GUI Host 承载，全局唯一），单页表单完成
   选项目 → 选任务来源（手动输入 / 项目待办）→ 选 Agent → 选权限 → 启动；
2. 待办窗口每条待办提供「创建任务」按钮：带该项目 + 该待办打开同一窗口（即预选了项目与待办的
   同一面板），不做单独流程；
3. 托盘菜单提供「新建 Agent 任务」入口（无预选打开）；
4. Agent 可用性判定与 IM `/new` **完全一致**；启动复用 IM 的 LaunchRecord + 平台原生终端链路。

## 2. 已确认决策（用户经 AskHuman 定案）

| 编号 | 决策项 | 结论 |
|---|---|---|
| G1 | 功能门控 | **不要求**开启 `agentTasks.enabled` 实验功能；要求 macOS 的 Terminal.app 或 Windows Terminal `wt.exe` 可用。不满足时入口隐藏或给出可恢复的安装提示。 |
| G2 | 流程形态 | 通用流程 + **独立窗口**（便于复用未来更多入口）；**单页表单**，不做分步向导 |
| G3 | 面板统一 | 待办入口与菜单入口共用同一面板；待办入口＝预选了项目与该条待办；菜单入口可自由选待办或直接输入 |
| G4 | Agent 判定 | 与 IM `/new` 相同：login shell 可解析 CLI 二进制 + lifecycle installed/current + AskHuman 集成 CLI/MCP 通道产物可用（`agent_launch::readiness`，一字不改地复用） |
| G5 | Agent 展示 | 只列出可启动的 family（Antigravity 自 2026-11-16 起可启动：App 路线经全局 sidecar、终端路线用 `agy`，设计见 `antigravity-deep-integration.md` §12；Fork 仍不支持）；就绪可选；未就绪灰显并标注原因（binary / lifecycle / integration），原因可点：binary→官方安装文档、lifecycle→设置「Agents」tab 对应卡内 capability、integration→同一 Agent 卡，并滚动定位 + 短暂高亮对应行。Pi 额外要求版本 >=0.82.0。手机 `task.options` 与 IM `/new` 同样只枚举可启动 family（Antigravity 就绪判定见 `antigravity-deep-integration.md` §12.1）。设置与 doctor 仍使用全量 readiness，以便配置不支持启动的 family |
| G6 | 权限 | 跟随全局 `agentTasks.permissionPrompt`：`ask` 时表单内显示「Agent 默认 / YOLO（危险）」单选，按 Agent 分别记住上次点击启动时的选择（首次未选过保持未选，取消不更新，固定模式不覆盖记忆；2026-12-05 用户确认）；`agent-default` / `yolo` 时不显示选择，仅以元数据展示最终模式。Pi 没有内置权限模式，选中后隐藏选择、说明安全边界并固定 `AgentDefault` |
| G7 | 待办语义 | 与 IM D29–D31 一致：待办原文只读展示 + 可选补充输入；最终任务 = 原文 + 空行 + 补充；**Terminal 成功打开后**才按快照 best-effort 出队（`todos::take`），失败保留 |
| G8 | 项目预选 | 待办入口预选该项目但**仍可改**；改选其它项目时清除待办预选，任务来源回到「直接输入」 |
| G9 | 待办数量 | 窗口内全部列出、可滚动（GUI 无 IM 渠道的 10 条限制） |
| G10 | 启动成功后 | 自动关闭窗口（Terminal 已打开，注意力已转移） |
| G11 | 活跃槽 | 启动成功后 best-effort 把 IM 活跃槽切到 `popup`（对应 IM D20 的 GUI 语义：人在电脑旁，新 Agent 的提问默认弹窗）。daemon 在运行经 IPC 切（含反激活回执 / auto-end-watch 语义）；未运行则直接写 `auto-channel.json` |
| G12 | 入口范围 | 本次实现：待办窗口行内按钮 + 托盘菜单项；窗口本身支持无预选打开，后续入口直接复用 |
| G13 | 自动 watch | GUI 入口**不**注册 PendingLaunchWatch（无来源 IM 渠道；用户就在电脑旁）。lifecycle 追踪照常经 hook 生效 |

## 3. 用户流程

### 3.1 从待办行进入

```text
待办窗口某行 hover → 「创建任务」按钮
  → 打开（或聚焦）「新建任务」窗口：
       项目：<该待办所属项目>（可改）
       任务来源：(●) 该条待办（原文只读） + [可选补充输入]
                 ( ) 直接输入新任务
                 ( ) 其它待办 …
       Agent：Claude Code ✓ / Codex ✓ / Cursor ✗(原因) / Grok ✗(原因)
       权限：Agent 默认 / YOLO（仅 permissionPrompt=ask 时显示单选）
       [启动任务]
  → 新 Terminal.app 窗口或独占 Windows Terminal 窗口启动 Agent TUI 并执行任务
  → 该待办出队进执行历史；窗口自动关闭
```

### 3.2 从托盘菜单进入

同一窗口，无预选：项目默认取候选列表首项，任务来源默认「直接输入新任务」；选中的项目有待办时
待办作为单选项列出（含 ⚡ 自动标记），选中某条待办后输入框变为可选补充。

### 3.3 校验与失败

- 「启动任务」在以下条件全部满足前禁用：已选项目、已选**就绪** Agent、权限已定
  （ask 模式下已选）、任务有效（直接输入非空；选待办时补充可空）、组合任务 ≤3000 字符；
- 启动按钮点击后进入 busy 态；失败（Terminal 拒绝 / workspace 失效 / Agent 不再就绪等）在
  窗口内显示错误并保留表单，待办**不**出队；
- 与 IM 相同，task 不进入 shell：仍走一次性 LaunchRecord（0600、5 分钟 TTL、原子 claim）+
  `AskHuman __agent-launch <uuid>`。

## 4. 项目候选与待办来源

- 项目下拉候选 = 最近 workspace 索引（`agents/workspaces.rs`，过滤 hidden 与不存在路径）
  ∪ 有待办的项目（`todos.json` 的 git 根 key）∪ 预选项目（不在前两者时兜底追加）；
  按路径字符串去重。排序：置顶 workspace → 其余 workspace 按 last_used 倒序 → 仅存在于
  待办存储的项目。
- 窗口打开先用本地索引即时填充，后台执行一次有界五家冷扫描合并（与 IM `/new` 的
  `workspaces::refresh()` 同源），完成后无感刷新下拉。
- 待办单选项 = 所选项目（即下拉所选路径的 git 根 project key）的全部待办，含 ⚡ 自动待办；
  待办文本快照在选中时固定，启动按快照执行（与 IM D31 一致，并发删除不阻止启动）。
- 注意：下拉所选是 workspace 路径（canonical cwd，可能是 git 子目录 / worktree，D13 语义
  不变），待办按其 git 根 project key 读取（与 IM `start_task_input` 的
  `project::detect_from` 口径一致）。

## 5. 非目标

- 不新增第二套 readiness / 启动实现；`agent_launch.rs` 的判定与链路原样复用；
- 不做 GUI 侧的自动 watch、任务队列、进程管理（同 IM 非目标）；
- 不支持 Linux（入口隐藏）；Windows Server/RDS 多会话 broker 后置；
- 不在本窗口内管理 workspace（pin/hide/添加仍在设置「高级 → 允许从手机 / IM 创建 Agent 任务」面板）；
- 不改变 IM `/new` 的任何行为。

## 6. 验收标准

1. macOS 且 Terminal.app 存在，或 Windows 且 `wt.exe` 可解析时，待办行 hover 出现「创建任务」按钮、
   托盘菜单出现「新建 Agent 任务」；Linux 隐藏。Windows Terminal 缺失时不拼接 shell 字符串，
   只给出明确安装提示。
2. 未开启 `agentTasks.enabled` 时功能完整可用。
3. 待办行进入：项目与该待办已预选；改选其它项目后待办预选清除。
4. Agent 列表只列出可启动的 family（含 Antigravity）；就绪状态与同机 IM `/new` 的可选集一致；未就绪原因可点且跳转定位正确。
5. permissionPrompt 三态表现正确：ask 显示单选且不预选；另两态直接以元数据显示。
6. 启动成功：新 Terminal 窗口内 Agent TUI 运行、cwd 正确、YOLO flag 映射与 IM 相同；
   所选待办进入执行历史；窗口关闭；活跃槽变为 popup（daemon 在跑时含旧渠道反激活回执）。
7. 启动失败：错误显示在窗口内、待办保留、LaunchRecord 按 TTL 过期，不产生半启动状态。
8. 组合任务（待办原文 + 空行 + 补充）超 3000 字符时禁止提交。
9. 窗口全局唯一：重复入口聚焦既有窗口并更新预选。
10. 自动化测试不启动真实 Agent（沿用 IM D27）。
11. Windows 启动的任务把 launch UUID 关联到 AgentRegistry；状态窗口、Popup badge 与托盘均只按该
    已登记 identity 精确聚焦原窗口。目标窗口已关闭、HWND 被复用或 owner identity 变化时返回失败，
    不创建替代窗口；其他 tab 当前处于活动状态不是失败，聚焦会定向切回固定的 Agent tab 0。

## 7. 反馈记录

- **2026-07-21**：初版定案（G1–G13）：不要求实验功能开关；通用流程做成独立单页表单窗口；
  待办入口＝同一面板预选项目与待办；四家 Agent 全列灰显可跳转；启动成功自动关窗并把活跃槽
  切到 popup；顺带添加托盘入口。
- **2026-08-19**：Lifecycle readiness 修复入口改到「Agents」Tab 对应 Agent 卡内的 lifecycle 行；
  自动集成首次启用默认开启 lifecycle，用户显式关闭后仍会保持 readiness 不通过。
- **2026-11-08**：G4 的 Agent 判定在后端收成全局唯一的「能不能启动」（`integrations/agent_start.rs`，手机、IM、向导、设置页共用）：
  Codex 看桌面 App / 终端、Cursor 看 Agents 窗口 / 终端（偏好只决定谁优先，另一条可用就改用另一条）、其余 Agent 仍是 `agent_launch::readiness`。
  本表单本来就按 Codex / Cursor 的启动状态判断可选，所以行为不变，只是与别处的结论现在必然一致。


## 8. 桌面新建任务设置与 iOS 对齐（2026-11-06）

用户确认在主工作树实施，并按 iOS 的启动设置补齐待办 ▶、托盘新建任务与控制台「＋」三个入口。
实现记录见 [gui-task-settings](../plans/gui-task-settings.md)。三个入口仍共用 `NewTaskForm.vue`。

### 模型与强度

- 所有可启动 Agent 都能选择模型；清单与强度沿用 [iOS 规则](ios-task-model.md)，Cursor 的档位仍折在模型 ID 里。
- 模型清单超过 12 项时提供名称 / ID 搜索。默认项展示 Agent 自己的设置，清单不可用时回默认。
- 模型与强度按 Agent 存在桌面本机的 localStorage，各项目和桌面入口共用，与手机偏好独立。
  点击开始时保存，失败也保存，取消不保存。切换 Agent 恢复其上次提交的偏好。
- 已保存模型暂时不可用时临时回默认且保留原偏好；手动改选并提交才替换。模型仍在而强度失效时只清强度。
- 刷新目录不覆盖未提交的有效选择；切换模型时保留仍支持的强度，否则回默认。

### Fast 与 Max

- Codex Fast 沿用 [速度规则](ios-task-speed.md)：每个任务默认关且不记忆；有速度能力时关闭明确传 `standard`。
  只允许明确支持 Fast 的具体模型开启，不能根据默认模型的显示标签推断；换到不支持的模型或能力消失时关闭并提示。
  换 Agent 或开始新任务时复位；同一任务重试保留选择。
- Cursor Max 沿用 [Max 规则](cursor-max-control.md)：每个任务默认不允许，不记忆；需要 Max 时禁止启动并提示。
  新计划或沿用 Cursor 策略下隐藏 Max 控件与标记，模型选择仍然存在。目录缺失时仍展示已知的默认模型 Max 判定。

### 后端与重试

- `new_task_options(kind)` 从当前启动路线获取目录、默认模型与能力，复用 `model_catalog::source`、30 分钟缓存和
  `resolve_choice`。Codex App 与终端使用各自的可执行文件和数据目录；无需开启远程 `agentTasks` 功能。
- `new_task_launch` 接受所有 Agent 的 `model / effort`，以及 Codex 的 `speed` 和 Cursor 的 `allowMax`。
  启动前按实际目标重新校验；Fast / 标准速度还读取当前工作区配置并检查最新速度目录。
  无效选择在创建记录、交付附件、打开终端和待办出队之前拒绝；不静默换模型或速度。
- 校验后的 `ModelChoice` 传入已有 LaunchRecord 或 Codex Desktop `Operation::Create`，沿用已有首轮、幂等与待办出队语义。
  模型、强度、速度、Max 选择都参与桌面请求重试身份；失败不清除草稿或请求 ID，新选择生成新身份。
  升级前未完成的 Codex 创建请求按原回执和原速度继承语义重试，表单明确提示；自动新增的标准速度不能触发重复创建。
  另一个 Agent 的任务成功不清除尚未确认结果的请求回执。
- 只有 Tauri 命令参数变化；已有 IPC / iOS 消息类型不变，不抬协议号。

### 验证边界

目录投影、能力、偏好、复位、搜索、参数提交、拒绝与重试用合成数据验证；不发送真实模型任务。
修改后安装到主环境并用新安装的 AskHuman 进行验收；真实计费任务另由用户明确授权或手动执行。
