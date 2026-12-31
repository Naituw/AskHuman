# 设计规格：Agent 协作、创建与动态托管接口（Agent Collaboration API）

> 状态：**Phase 1–4 已完成实现（2026-12-21 · D1–D13 全部落盘，原分支 `feat/agent-collaboration`）**
> **现行状态补充（2026-12-31，合入 `82fd7126` / `6c910068` / `90a272a9`）**：Agent 协作已从退役的「实验室」（原 `LabsPage.vue` 已删除）转正迁至 **设置 → Agents → 行为**（`agents/behavior`，[`AgentCollaborationCard.vue`](../../src/views/settings/AgentCollaborationCard.vue)），且 `agentCollaboration.enabled` 已改为**默认开启**（磁盘缺省时跟随版本默认值 `true`，执行 `AskHuman config unset agentCollaboration.enabled` 恢复跟随默认）。下文 D10、§2.4 示例与 §3 Phase 1 保留原始设计与落地阶段的历史记录。
> Rev 2.2：**子会话自动关闭与显式关闭设计已确认**（见 §2.2、§2.4、§2.8）。
> 关联待办：`0521a4d3-fae1-47b5-8f58-7a2d8e06ac15`（统一插话底座上线后，设计并开放 AskHuman CLI 允许 Agent 显式带身份向其他 Agent 发消息；经多轮对齐已扩展为完整的 Agent 间通信、子 Agent 创建、终端就地放置、进度观测与动态监督托管底座）
> 关联既有文档：[`docs/specs/unified-agent-messaging.md`](unified-agent-messaging.md)、[`docs/specs/rex-multi-agent-orchestration.md`](rex-multi-agent-orchestration.md)、[`docs/specs/todo-collaboration.md`](todo-collaboration.md)、[`docs/architecture-invariants.md`](../architecture-invariants.md)

---

## 0. 已对齐决策总表（D1–D13）

| 编号 | 决策主题 | 状态 | 最终结论 |
| --- | --- | --- | --- |
| **D1** | 双入口同源 | ✅ 已定 | **CLI（`AskHuman agents ...`）+ 单个极轻 MCP 聚合工具 `agents`**（借鉴 `todo` 单工具聚合模式，共用 100% 同一套 Daemon 引擎，彻底解决 Codex `:workspace` 沙箱 `EPERM`、Antigravity App 沙箱与 Grok 2.0 身份缺口） |
| **D2** | 不可伪造的调用方身份 | ✅ 已定 | Agent 进程内调用强制由 Daemon 从环境变量 + Antigravity 候选 + PID 树 / MCP `context_binding` 绑定真实 `Sender::Agent`（绝不允许伪装人类或伪造他人 ID，未识别活跃身份则 fail-closed 拒绝）；仅确认完全不在任何 Agent 进程树内时允许人类本地脚本调用 |
| **D3** | 血缘与动态监督解耦 | ✅ 已定 | 分离 **`parentSessionId`**（不可变出生血缘，用于树形折叠与深度/并发护栏）与 **`supervisorSessionId`**（可热插拔的动态托管指针，作为 `Coordinator` 的一等回答面）：`spawn` 默认挂载父级为 Supervisor；`detach` 或 Supervisor 结束**瞬间无缝交还人类（连在途提问也零丢失、零改 Prompt）**；`adopt` 支持后起监督 Agent 热接管已有会话；同时保留 `agents send` 非阻塞直连消息（详见 §2.1） |
| **D4** | 直连消息（`send`）运行规则 | ✅ 已定 | 目标支持 `working / parked / idle` 及具备可用原生通道的 `ended`（禁 `self`、`WaitingHuman` 及无原生通道的 `ended`）；默认允许唤醒空闲/可恢复已结束会话（提供 `--no-wake` / `--idle-only` / `--dry-run`）；支持附件 `-f`；Daemon 防乒乓熔断（单对会话 5 分钟上限 6 条、单发送方每分钟上限 10 条，超限返 `rateLimited` 要求找人类裁决） |
| **D5** | 人类审计可见性 | ✅ 已定 | 轻量透明：目标会话自带显式身份头（`[Message from Agent ...]` / Pi `custom_message` / DSH 非人类 `source`）+ Daemon 持久化审计日志（`agents history` / `agents send --history`）+ 桌面控制台轻量事件指示，不弹打断式系统通知 |
| **D6** | 统一 7 家策略，零特判 | ✅ 已定 | **全部 7 家 Agent（含 Cursor）走 100% 统一授权规则与统一默认值 `ask`，代码与默认配置均零特判**；`ask` 首次弹唯一 1 张 AskHuman 语义授权卡（绝无意外计费），用户可一键记忆为 `allow` 或 `deny`（含 `A→B` 配对规则或按目标规则）；对已 `working` 回合内发消息不触发创建/唤醒门禁 |
| **D7** | 嵌套深度、并发与权限防越权 | ✅ 已定 | 参照 Orca（默认深度 4）/ T3 Code / Claude Code（5 层）：**最大嵌套深度默认 `4` 层**（可配，防环硬上限 `16`）、**单父同时活跃子会话上限默认 `24` 个**（可配）；省略权限时按 `defaultSpawnPermission` 解析，Agent 请求或继承 YOLO 都须开启 `allowYoloSpawn`，支持显式降权（§2.5）；默认继承父 `cwd`（允许 `--cwd`，本期暂不自动建 git worktree） |
| **D8** | Orca / T3 Code 风格进度观测（`list` / `read` / `wait`） | ✅ 已定 | 参考 Orca（`worker-show` / `worker-read`、`--full --json`、`clipped`）与 T3 Code（`t3_thread_list` / `t3_thread_read`、`limit`、`maxCharsPerItem`、`quiescence` 静默判定），实现三段式高信噪比进度抽象（真实静默态 + Daemon 内存实时活动轨 + 有界 Tail 消息），并同步反哺 Agents 控制台面板（详见 §2.3） |
| **D9** | 零二次审批的语义授权门禁 | ✅ 已定 | 宿主侧对 `AskHuman agents ...` 统一免批（`SELF_CALL_*` + Codex MCP `default_tools_approval_mode = "approve"`），**Daemon 作为唯一语义授权门禁**（绝不出现二次弹窗），按 `pairs["from->to"]` → `targets[to]` → `defaultPolicy`（统一默认 `ask`）三层匹配；命中 `ask` 时弹唯一 1 张 AskHuman 语义确认卡（`仅本次` / `总是允许 A→B` / `总是允许所有→B` / `拒绝` / `总是拒绝 A→B`）；`adopt` 默认 `ask` 防静默劫持（详见 §2.4） |
| **D10** | 托管提示词与实验室总开关克制原则 | ✅ 已定 | 暂不写入所有会话的常驻 `<mandatory_interaction_protocol>` 系统提示词；整个 Agent 协作功能默认在 **「设置 → 实验室」** 以单一总开关 `agentCollaboration.enabled`（**默认 `false`**）收口。关闭时对 AI 与人类隐藏全部 12 个协作子命令（`--agent-help`、`--help`、`agents help` 均不提及）、从 MCP `tools/list` 完全移除 `agents`（0 token）、拒绝全部 `Op::Collab` 与控制台 `adoptSession` RPC，并隐藏控制台「托管给主 Agent」入口；被动数据驱动 UI（侧栏嵌套树、标签、iOS 芯片、`ActivityRail`）不做多余开关判断 |
| **D11** | 上下文感知的子终端就地放置 | ✅ 已定 | 按父 Agent 所在终端上下文原生就地打开子 Agent（**零焦点抢夺、零 UI 脚本模拟按键**）：**Rex** 单 Tab 主从列表-详情（1 个右 46% 分屏主占左 54%；第 2+ 个起右上展开内置交互子会话列表 `AskHuman __rex-child-dock` + 右下唯一详情槽，采用 `28%` 基准 + 最小 `12` 行自适应高度并尊重手动拖拽，维持至多 1 个最小化隐藏浮层中转池，其余子会话同 Session 后台 `detached` 运行、零可见浮层遮挡，切换走原子 `session.swap_blocks` 零重排闪动，嵌套孙子会话与 `--detached` 均收入同 Tab 列表；行单击/双击严格幂等只展开切换绝不收起，由标题栏 `收起 ▴` / `展开 ▾`、`Esc` 或 `Space`/`Enter` 显式收起并加宽主窗格至 72%；意外关闭列表窗格时 Daemon 立即将隐藏子会话转为右对齐 `[0.54,0,0.46,1]` 原生最小化浮层兜底，经控制台聚焦 / `agents dock` / 下次 spawn 自动恢复收编；共享 Tab 内子会话改名仅执行 `rex block rename`，支持 `--placement` 覆盖）；**Terminal.app** 原生 `do script in new tab "" next to <parentTab>`；**iTerm2** 同窗 Tab/分屏；**tmux** `new-window -a -d`；终端父会话优先就地 CLI 放置，正常退出自动关子窗格、异常保留现场（支持 `--keep-open`）（详见 §2.6） |
| **D12** | 主 Agent 接收与回复子 `AskHuman` 形态 | ✅ 已定 | **收件箱为唯一真源（`agents inbox`，复用 `ServerState.requests` + `prune_inbox`）+ 轻量摘要指针通知**：子 `ask` / `--whats-next` / `TurnEnd` 只通过 `AgentMessenger` 投递 2–4 行可合并摘要指针，主 Agent 按需调 `agents inbox` 读完整实时请求并经 `agents reply <reqId>` 答复/批准结束/打回/升级；`agents list` / `read` / `wait` 全链路透出 `waitingSupervisor` 与 `pendingRequest`；子进程退出/断连/解绑/人类抢答时与弹窗一致自动清空收件箱并撤回队列中的过时指针；子侧返回保持 100% 标准格式并顶部标注 `[answered_by: supervisor <kind>:<short_id>]`（详见 §2.7） |
| **D13** | 控制台嵌套呈现与零 Emoji 视觉铁律 | ✅ 已定 | **侧边栏嵌套树**：① 正常派生子会话按实线导轨缩进挂在父级下（最多缩进 3 级收口，支持折叠显示子计数）；② **解绑（`detach`）后提升为顶层会话**并保留轻量「来自父树」溯源标记；③ **收编（`adopt`）的独立会话以虚线导轨挂在监督者下**并标「托管」；④ 橙色铃铛严格只留给等待**人类**，等待主 Agent 使用靛蓝气泡；⑤ **全端 UI 严禁使用任何 Emoji / 廉价符号**，Desktop 与 iOS 一律使用单色精细矢量 SVG / SF Symbols 图标对齐 AskHuman 原生质感 |

---

## 1. 关键调研与实证摘要

1. **MCP 模式下调纯 IPC CLI（7 家实况）**：
   - **Codex**：实测 `codex sandbox -P :workspace` 内连任意 Unix domain socket 直接报 `PermissionError: [Errno 1] Operation not permitted`；YOLO 下 CLI/MCP 均 0 审批；非 YOLO 下 Codex MCP 已由 `mcp_config.rs:960` 配置 `default_tools_approval_mode = "approve"` 且运行在沙箱外，0 审批直通。
   - **Antigravity App**：默认终端沙箱同时拦 `ps` 与 `~/.askhuman/daemon.sock`；MCP server 在沙箱外且拿宿主 `_meta` 精准会话绑定（`agy` CLI 无此沙箱）。
   - **Grok (`2.0`)**：仅 MCP；Unified 2.0 共享 `agent-host` daemon，Shell 下可能拿不到发送方身份，MCP 有 `context_binding`。
   - **DSH / Claude Code / Pi**：纯 IPC CLI 直接通。
2. **Orca / T3 Code / Claude Code 编排抽象对比**：
   - **实体**：采用 **T3 Code** 式的「Session 一等持久实体 + 轻量树状血缘」，直接复用 AskHuman 既有的 `AgentRecord`、`task_launch::start_task`（全 7 家启动路由）与刚上线的 4 级统一 `AgentMessenger`，不做 Orca 式重型 DAG 任务引擎。
   - **嵌套与扇出**：Orca 默认深度 `4`、T3 Code 多级树传播、Claude Code 支持 `5` 层 → AskHuman 设为默认深度 `4`、单父并发 `24`（均可配）。
   - **进度观测**：吸收 Orca `worker-show` / `worker-read`（`--full`、`clipped`）与 T3 Code `t3_thread_read`（`limit`、`maxCharsPerItem`、`quiescence` 真实静默判定），建立 Daemon 内存实时活动轨解决「面板看不出当前进度」痛点。

---

## 2. 核心架构设计

### 2.1 双正交概念：出生血缘（`Lineage`）vs 动态监督（`Supervision`）

为什么**不采用**「在子会话启动 Prompt 里写死禁用 AskHuman」的做法？
因为子会话运行在真实的 Rex 终端或 Desktop 窗口中，用户随时可能：
- 在控制台点击**「解绑 / Detach」**把某个子 Agent 提升为独立会话亲自接管；
- 在父 Agent 结束后继续跟未完成的子 Agent 交互；
- 先启动一个普通工作 Agent，事后再起一个**监督 Agent** 来**「接管 / Adopt」**替人类回答它的 `AskHuman` 问题。

若在 Prompt 里写死禁用 AskHuman，解绑后子 Agent 仍受上下文惯性束缚不会再问人类；反之，把控制边界放在 **AskHuman Daemon 的 `Coordinator` 路由层**，所有会话保持 100% 正常的 AskHuman 协议，即可实现**零重启、零改 Prompt、连在途提问都不断线的无缝切换**！

#### 状态模型（持久化于 `AgentRecord`，全部 `#[serde(default)]` 向后兼容）
```rust
pub struct AgentRecord {
    // ... 既有字段 ...
    /// Immutable birth parent when created via `agents spawn`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_kind: Option<AgentKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawn_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawn_depth: Option<u8>,

    /// Dynamic, hot-swappable AskHuman answer surface (`Some(S)` = S supervises this session).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervisor_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervisor_kind: Option<AgentKind>,
}
```

#### 运行时路由状态机
1. **被监督会话调用 `AskHuman`（`ask`、`--whats-next`，或受支持的宿主原生提问工具：Claude `AskUserQuestion`、DeepSeek Harness `ask_user_question`、Codex Desktop `requestUserInput`）且 `supervisor = Some(S)`（且 S 仍存活未 `ended`）**：
   - 正常进入 `Coordinator` 登记为待答请求，标记 `supervised_by = Some((S.kind, S.session_id))`；原生提问工具（`ask_user_question: true`）与普通 `ask` 一样先由活跃监督者托管，而其余 daemon 自持的人类卡片（`note/...`、`cursor-away-report/...`、`failure:...`、`failure-control:...`、`todo-question/...`、`cursor-max:...`、`setup-probe:...`、`dev-relay:...`，无论 `ask_user_question` 取值）严禁路由给监督者；
   - 即使本机开启全局暂停（`mute_all`），被监督 Claude / DSH 子会话的原生提问仍优先路由至活跃监督者；仅对未被监督的静音会话透传返回，静默回退至宿主原生 TUI 选择器而不拒绝工具调用；
   - **不向人类弹窗 / 不推手机 / 不推 IM**（彻底消除子 Agent 审批噪音），但在 Agents 控制台对应节点清晰显示「等待 `<S>` 回复（点此可由你直接答复或解绑）」；
   - Daemon 立即通过 **`AgentMessenger`**（Tier 1–4 统一投递）向 Supervisor `S` 发送一条结构化待答信封：含 `reqId`、来源会话 `<kind>:<short_id>`、标题、问题/选项/附件路径（若是 `whats_next` 注明是完工交卷），并提示调用 `agents reply <reqId>`（答复/打回/批准结束/升级给人类）；
   - Supervisor `S` 调 **`agents reply <reqId>`** 后，`Coordinator` 单点收敛写回历史并唤醒被监督会话的调用：普通 `AskHuman` 调用原样返回标准 `[selected_options]` / `[user_input]`（或 `[user_confirmed_end_turn]`），原生提问工具则保持原生答案负载纯净（绝不向选项字符串注入 `[answered_by: ...]` 标注）；
   - **单点收敛兜底**：如果人类主动在控制台点开该待答请求先答了、在 Codex Desktop App 内直接答复了原生提问，或点了「解绑」，`Coordinator` 只接受第一个终态答案并通知另一侧取消，绝不重复答复。
2. **无缝解绑与父死兜底（Zero-Loss Failover）**：
   - 触发条件：① 用户在控制台点「解绑」或调 `agents detach <target>`；② Supervisor `S` 上报 `SessionEnd`（或进程已亡）；③ Supervisor 主动调 `agents reply <reqId> --escalate "<理由>"`；④ 触发防死循环熔断（同一会话的 `whats_next` 与 `ask` 分别计数，连续 `5` 次重复提交之间均无非 AskHuman 工具进展时，前 `5` 条由监督者托管，第 `6` 条升级人类，均不设总次数上限）；
   - 动作：清除 `supervisor`（仅第 ③/④ 项针对单次请求升级，保留后续监督或附带升级上下文），**立刻把在途的 `Coordinator` 请求呈现到人类弹窗 / iOS / IM**（标明原监督方与历史打回摘要）——被监督 Agent 毫无感知、零中断！
3. **动态收编 / 监督接管（`adopt`）**：
   - 用户在控制台将任意独立会话 B 拖/指定交给监督 Agent S，或由 S 调 `agents adopt <B>`（需经用户语义授权确认卡同意）；
   - Daemon 置 `B.supervisor = Some(S)`（同步检查防环：绝不允许 `A 监督 B` 且 `B 监督 A`）；若 B 此刻正有一条等待人类的请求，可选立即转交给 S 处理；之后 B 的一切 `AskHuman` 提问无缝切给 S！
4. **子会话完工（`TurnEnd`）与父级等待门禁**：
   - 被监督会话的普通 `Stop` 确认卡默认静默（不弹人类）；每当其自然 `TurnEnd`（或失败 `Failed`）而未调 `AskHuman` 时，Daemon 通过 `AgentMessenger` 向 Supervisor `S` 推送一条简洁完成/失败通知（附最新摘要）；
   - 当开启 `Stop` 确认的 Supervisor `S` 名下仍有 `working` 状态的被监督子会话时，`S` 自己的 `Stop` 确认卡默认静默抑制：若抵达 `Stop` 时收件箱已有未决项则零等待续轮；若收件箱为空且 `S` 具备可用空闲唤醒通道（Tier 1/2：`antigravityLs` / `antigravityApp` / `codexCli` / `codexDesktop` / `piControl` / `dshHost` / `cursorDesktop` / `rexTerminal`），或属于 `Antigravity` 宿主（其同步 `Stop` hook 会阻塞 TUI 与 LS RPC），则立即放行 `Stop` 回到干净 `idle`（`quiescence` 仍保持 `waitingChildren`，不阻塞人类 `steer`/续聊），待子会话上报或完工时由 `AgentMessenger` 异步唤醒；仅当其他宿主确实没有任何可用空闲唤醒通道时，才兜底挂起 `Stop` hook 等待（且人类插话抵达时会立即打断续轮消费）。（Grok 不走 `stop_confirmation` 流程，其 `Stop` 生命周期直接结束回合，后续由 `grokRpc` / `rexTerminal` 异步唤醒。）
5. **OS 权限红线与只读审批可见性**：
   - 被监督会话触发的所有人工确认卡（`ConfirmEntry`：宿主原生 `PermissionRequest`、Codex Desktop `requestApproval`、子会话发起的协作授权/工作区信任确认）**始终严格归人类审批**，绝不附带 `supervised_by`、不混入桌面 `gui_read_supervisor_inbox`、不唤醒空闲监督者，也不向收件箱推送 `ChildNotice` / 指针；
   - 监督者对这类阻塞确认拥有**实时只读可见性**（从 `RequestRegistry.confirm_by_id` 实时派发，排除 Mac 配对与 Dev relay，确认一旦放行/拒绝/超时/断连即自动消失，零陈旧通知）：
     - `agents list`（对调用者可见的被监督子会话）与 `agents read` 在子会话阻塞于可见确认卡时返回只读 `pendingApproval: { reqId, kind: "permission" | "collab" | "workspaceTrust", tool?, title, summary, createdAt }`；
     - `agents inbox` 额外返回只读数组 `pendingHumanApprovals`（与可回复 `items` 和 `notices` 独立分栏，含 `childKind`/`childSessionId`/`childTitle`/`childRef`），CLI 与 MCP 均明示只读、勿调 `agents reply`；
     - `agents wait <target>` / `agents wait --any` 保持冻结 IPC v7 与既有 `quiescence: "waitingHuman"`，按每监督者内存已见 `confirm_id` 集合执行**边沿触发唤醒**：首次遇到未见确认卡立即返回 `status: "waitingHuman"`、`waitingReason: "humanApproval"` 与 `pendingApproval`；再次等待同一未决确认卡时不空转，持续阻塞直至确认解除后子会话静默、出现新的未见确认卡或超时；`wait --any` 将 `waitingHuman` 子会话纳入追踪集合（不会误报 `noActiveSessions`），并在高于未见确认卡的优先级先检查可回复 `supervised_requests_for`；
     - 若监督者误对存活的确认卡调用 `agents reply <reqId>`，明确 fail-closed 返回错误码 `permissionApprovalHumanOnly`（而非含糊的 `requestNotFound`）。

### 2.2 命令与 MCP 工具全景（CLI 与 MCP 100% 同源）

#### CLI（`AskHuman agents ...`）
```text
AskHuman agents list [--all] [--tree] [--title <substr>] [--limit N] [--json]
AskHuman agents inbox [--req <req_id>] [--full] [--json]
AskHuman agents read <target> [--limit N] [--max-chars M] [--full] [--json]
AskHuman agents wait (<target> | --any) [--timeout SEC] [--json]
AskHuman agents send <target> [--no-wake | --idle-only] [--dry-run] [-f <path>...] [--json] (--stdin | [--] <message>)
AskHuman agents spawn <agent> [--cwd <dir>] [--title <t>] [--label <l>] [--model <m>] [--effort <e>] [--permission <default|yolo|read-only>] [--placement <auto|split|float|tab>] [--keep-open] [--detached] [--json] (--stdin | [--] <task>)
AskHuman agents reply <req_id> [-o <option>...] [-a <q:opt|text>...] [--answers-json <json>] [-f <path>...] [--approve-end] [--escalate <reason>] [--json] (--stdin | [--] <message>)
AskHuman agents adopt <target> [--json]
AskHuman agents detach <target> [--json]
AskHuman agents history [--session <id>] [--limit N] [--json]
AskHuman agents close <target> [--force] [--json]
AskHuman agents dock [--json]
```
> 兼容别名：`AskHuman agents send --history` 等价于 `AskHuman agents history`。目标 `<target>` 支持 `<kind>:<session_id>`、`<kind>:<short_prefix>` 或唯一短前缀，歧义时 fail-closed 报错并列出候选。

#### MCP（单个极轻聚合工具 `agents`）
参照 `mcp/todo.rs` 设计，只新增 **1 个**工具 `agents`：
- 参数：`action: "list" | "inbox" | "read" | "wait" | "send" | "spawn" | "reply" | "adopt" | "detach" | "history" | "close" | "dock"` + 对应可选扁平字段；
- `action: "help"` 按需披露子动作参数详情，使 `tools/list` 增量控制在 ~300 token 以内；
- 当 `agentCollaboration.enabled` 为 `false` 时不注册到 `tools/list`（0 token 占用）。
- `dock` 在当前 Rex 标签页恢复子会话列表。控制台聚焦隐藏子会话走本机 `PrepareRexFocus`，拒绝跨设备转发。

#### 显式关闭（Rev 2.2）
- 第 11 个协作动作 `close`：CLI 与 MCP `action="close"`（`target`、可选 `force`）共用 `Op::Collab`。显式关闭无需等自动关闭宽限期届满；`detach` 只解除监督。
- Agents 控制台单独走 `session_edit::Op::CloseSession`，严格校验本机 IPC 对端的 OS 身份，拒绝 `OnMac` 转发。两条入口发送关闭请求前均须确认 `HelloAck.supports_collab_close` 为真，旧 Daemon 未声明支持时不发送。

### 2.3 Orca / T3 Code 风格进度抽象（`agents list` / `agents read` / Agents 控制台升级）

`agents list --tree` 按可见父子关系保留完整路径，`depth` 表示实际显示深度。子会话使用另一 Git worktree 时仍挂在同一设备的父会话下，并显示自己的工作目录。

1. **Daemon 内存实时活动轨（`ActivityTimeline`，每个活跃会话环形保留最近 20 条高信噪比事件）**：
   - 在现有 `AgentEvent`（`PreToolUse` / `PostToolUse` / `TurnStart` / `TurnEnd`）抵达 Daemon 时顺手记录：`{ seq, at, kind: "tool" | "turn" | "message" | "ask" | "error", name, target, status: "running" | "ok" | "error", durationMs, brief }`；
   - 自动折叠连续对同一文件的重复只读探测，突出「改了哪些文件、跑了什么命令/测试、是否报错、卡在哪个工具」；
   - **即使宿主尚未 flush JSONL 到磁盘，也能零延迟看到本回合实时进展**。
2. **真实静默态（Quiescence，对齐 T3 Code）**：
   - `agents list` 与 `agents read` 输出精确的 `quiescence` 字段：`working` | `parkedOnBackground` | `waitingChildren` | `waitingSupervisor` | `waitingHuman` | `idle` | `failed` | `ended`；绝不把仍有后台任务或活跃子会话的会话误报成 `idle`。
   - `list`、`read` 和 `wait` 的只读字段 `canWake` 表示当前投递计划能否唤醒目标。`ended` 会话仍可能通过原生通道续跑。用 `send --dry-run` 检查实时通道和授权策略。
3. **`agents read <target>` 三段式有界响应（对齐 Orca `worker-show/read` + T3 `t3_thread_read`）**：
   - `status`：真实静默态、已运行耗时、当前工具、后台任务数、活跃子会话数、挂起中的待答请求（`pendingRequest`）、`lastTurnResult`；
   - `activity`：来自 `ActivityTimeline` 的最近动作轨（默认最近 10 条，实时可见）；
   - `messages`：来自 `transcript_full.rs` 的最近 `limit` 条（默认 `6`）用户/助手核心消息，每条按 `maxCharsPerItem`（默认 `1200`，`--full` 放宽至 `20000`）裁切并显式返回 `clipped: bool` 与 `totalMessages`；
   - **同步反哺 Agents 控制台面板**：将 `ActivityTimeline` 挂到 `AgentDetail` 推送帧中，在控制台会话详情顶部展示紧凑可展开的「当前回合进度轨」（正在执行 + 最近 3–5 步关键动作），直接解决面板看不出进度的问题！
4. **`agents wait <target> [--timeout SEC]` / `agents wait --any [--timeout SEC]`（对齐 T3 `t3_thread_wait`）**：
   - 事件驱动等待（`tokio::sync::Notify`，0 轮询），上限默认 60s（最大 300s），一旦目标进入静默（`idle` / `failed` / `ended`）、发起需要当前调用者处理的 `waitingSupervisor` 请求，或被监督子会话首次阻塞于未见人类确认卡（`status: "waitingHuman"`、`waitingReason: "humanApproval"`、`pendingApproval`，已见同一 `reqId` 不重复空转唤醒）即刻返回最新 `read` 快照。

### 2.4 统一 7 家、零二次审批的语义授权门禁

1. **配置模型（`~/.askhuman/config.json`，全部 7 家平等统一、默认值统一 `ask`，零特判）**：
   ```json
   "agentCollaboration": {
     "enabled": false,
     "defaultPolicy": "ask",
     "targets": {
       // 缺省继承 defaultPolicy ("ask")；用户按需覆盖为 "allow" | "ask" | "deny"
     },
     "pairs": {
       // 示例: "antigravity->codex": "allow", "antigravity->cursor": "deny"
     },
     "adoptPolicy": "ask",
     "maxDepth": 4,
     "maxChildrenPerParent": 24,
     "autoCloseGraceSecs": 600,
     "inheritWorktreeTrust": true,
     "allowYoloSpawn": false,
     "defaultSpawnPermission": "inherit"
   }
   ```
   > 全部 7 家开箱默认都是 `"ask"`：既没有任何意外计费风险，也无需对 Cursor 做任何特殊判断；用户首次遇到时点一次「总是允许」或「总是拒绝」即可按自己习惯持久化。
   - `allowYoloSpawn` 默认关闭。开启后可在**设置 → Agents → 行为 → Agent 协作 → 高级选项**（原「设置 → 实验室」）选择子会话默认权限。旧配置缺少 `defaultSpawnPermission` 时使用 `inherit`，选择 `agent-default` 可恢复原有的省略行为。
   - `inheritWorktreeTrust` 默认开启。目标 Agent 已信任主检出目录或对应子目录时，关联 worktree 可继承信任（与下述 YOLO 干净目录自动信任相互独立）。显式不信任优先，其他 Agent 的信任记录不参与判断。
   - `maxChildrenPerParent`：缺省 `24`，限幅 `1..=64`；磁盘已显式保存的 `16` 仍为 `16`。
   - `autoCloseGraceSecs`：在**设置 → Agents → 行为 → Agent 协作 → 高级选项**（原「设置 → 实验室」）中调整自动关闭宽限期，默认 `600` 秒（10 分钟），限幅 `0..=86400`；`0` 表示禁用自动关闭，仍可显式 `close`。
2. **零二次审批保障**：
   - 宿主侧权限白名单（`permission_memory.rs` 的 `SELF_CALL_*` + Codex MCP `default_tools_approval_mode = "approve"`）自动放行合法格式的 `AskHuman agents ...` 调用，宿主不再弹无意义的 Shell 命令审批框；
   - Daemon 在执行 `spawn`、唤醒 `idle`/`ended` 会话（当目标策略为 `deny`/`ask` 时）或 `adopt` 前，按 **`pairs["from->to"]` → `targets[to]` → `defaultPolicy`** 顺序判定：
     - `allow` → 免去协作审批；
     - `deny` → 0 弹窗拒收；
     - `ask` → 通过 AskHuman 现有弹窗/iOS/IM 弹出 **唯一 1 张语义确认卡**（展示来源 Agent、目标 Agent、动作、目录、权限预设与任务摘要），按动作提供以下选项：
       1. `仅本次允许`
       2. `总是允许 <来源> → <目标>`（写入 `pairs`）
       3. `总是允许所有 Agent 创建 <目标>`（或「永久放行所有非当前受限 Agent」，写入 `targets`）
       4. `拒绝`（可选「总是拒绝 `<来源> → <目标>`」）
   - 每次创建最多显示一张确认卡。协作授权本身不自动授予工作区信任；仅当终端启动的实际解析权限为 YOLO 且目标目录为干净目录（未显式标为不信任、非 `$HOME`/其祖先或文件系统根目录，且 `cwd` 及 `$HOME` 以下未信任祖先均无 Agent 项目配置/Hook/MCP/扩展入口）时免询问自动授予信任。其余未信任终端工作区在 `ask` 时将信任选择合入创建卡（可授权并信任，也可仅本次启动、在终端手动确认），协作策略已放行时只询问工作区信任，仍可取消启动。授予 Pi 信任后，启动时传入 `--approve`。

### 2.5 全 7 家 `spawn` 启动与血缘绑定（零盲区）
复用现有 `task_launch::start_task` 与 `agent_start::route`：
- **Desktop / Host 同步返回 `sessionId`**（Codex App、Antigravity App、DSH Host、开启后的 Cursor Desktop）：创建成功立即落盘 `parentSessionId` 与适用的 `supervisorSessionId`，返回 `status: "started"`。
- **终端启动路径**（Claude Code、Codex CLI、Antigravity CLI `agy`、Grok CLI、Pi、终端 DSH）：沿用 `ASKHUMAN_LAUNCH_ID` 并额外注入 `ASKHUMAN_PARENT_SESSION_ID` + `ASKHUMAN_SUB_LABEL`；Daemon 登记 30 分钟 `PendingSpawn`，子会话首个 Hook 到达即原子绑定落盘；`spawn` 事件驱动短窗等待（~8s）收到 `sessionId` 后返回 `started`。未注册时，若在对应 Rex 窗格识别到信任提示，返回 `status: "waitingTrust"`、`waitingTrust: true`、`trustReason` 和 `notice`，由用户在原窗格确认，保留原启动记录，勿重复创建。其余未注册情况返回 `{ status: "launched", launchId, sessionId: null }`。
- **权限不越级**。CLI 省略 `--permission` 或 MCP 省略 `permission` 时，仅当 `defaultSpawnPermission = "inherit"`、`allowYoloSpawn = true`、父会话可确认为 YOLO 且目标支持权限预设时，子会话才继承 YOLO。其他情况均遵循子 Agent 默认权限，包括人工脚本、状态未知的父会话及无权限预设的 Pi。与 `agentTasks.permissionPrompt` 和 AskHuman 的会话免批规则相互独立。
  - 显式 `default` 跳过继承，`read-only` 保留只读提示及可用的宿主限制。Agent 显式 `yolo` 在开关关闭时返回 `yoloNotAllowed`。非 Agent 人工脚本显式 `yolo` 保留原有例外。配对授权规则不变，审批卡与历史使用实际权限并区分继承和显式请求。
  - 守护进程验证调用者后，优先使用当前进程主会话 Hook 报告的模式（Claude / Grok 的 `bypassPermissions` 或 DSH 的 `danger-full-access`），其次使用本次协作启动绑定的预设。两者仅保存在内存，进程换代即失效。没有记录时，只识别唯一绑定的活 CLI 进程精确参数，例如 `agy` / Claude 的 `--dangerously-skip-permissions`、Codex 的 `--dangerously-bypass-approvals-and-sandbox`、Cursor 的 `--yolo`、Grok 的 `--always-approve`。共享宿主参数、提示词和选项值均不作依据。宿主未报告运行中切换时，只能确认启动模式。
  - IPC v7 保留 `permission` 的原有值。新客户端仅在省略时附加 `permissionOmitted: true` 和 `permission: "agent-default"`。旧守护进程忽略新字段，新守护进程将旧请求视为显式值。
- **防失控护栏**：防环检测（`MAX_GRAPH_DEPTH = 16`）；嵌套深度上限 `maxDepth`（默认 `4`）；单父活跃子会话上限 `maxChildrenPerParent`（默认 `24`，达到上限时的回收规则见 §2.8）。

### 2.6 上下文感知的子终端就地放置（D11 · 已定）

当父 Agent 调用 `agents spawn` 创建子 Agent 时，Daemon 自动通过既有进程链与环境探测（`agents/detect.rs`、`integrations/terminal_focus.rs`）识别父 Agent 所在的宿主终端与精确锚点，实现**原生、不抢焦点、无 UI 脚本模拟按键**的就地放置：

| 父 Agent 所在宿主 | 锚点定位方式 | 子 Agent 就地放置行为 | 退化兜底 |
| --- | --- | --- | --- |
| **Superlogical Rex** | 父 PID 环境变量 `REX_BLOCK` + 可选 `REX_SERVER` → `rex block inspect` 获取精确 `session_id` + `window_id`（若当前处于后台 `detached`，则沿 `AgentRegistry` 血缘上溯至根窗口与根主窗格）+ 校验本地 `host_id` | **单 Tab 主从列表-详情（`--focus=false`）**：<br>• **自适应模式（推荐默认）**：1 个子会话时 `左父 54% + 右子 46%` 分屏；≥2 个子会话（含嵌套 `G→P→C` 孙子与 `--detached`）时在右栏顶部插入内置交互式子会话列表（`AskHuman __rex-child-dock`）+ 下方唯一详情槽，高度按 `max(28%, 最小 12 行)`（限幅 `[12%, 45%]`）自适应并随外窗高度同步（用户手动拖分割线后优先尊重手动高度）；同 Tab 维持至多 1 个最小化隐藏浮层做中转池、其余子会话同 Session `detached` 后台运行（**零可见浮层遮挡**），切换通过 `session.swap_blocks` 原子原地换块避免宽/高重排闪动；行单击/双击严格幂等只展开/切换不误收起，标题栏提供专用 `收起 ▴` / `展开 ▾` 按钮（同时支持 `Esc` 与 `Space`/`Enter`）收起详情并加宽父窗格至 72%；剩余 ≤1 个子会话时自动解散列表回退分屏/满宽（零浮层）；意外关闭列表窗格或 Daemon 退出时立即将隐藏子会话转为右对齐 `[0.54, 0, 0.46, 1]` 原生最小化浮层防失联，经控制台聚焦、`AskHuman agents dock` 或下次 `spawn` 自动重开列表收编；共享 Tab 内子会话改名走 `rex block rename` 不覆写父 Tab 标题<br>• 支持 `--placement auto\|split\|float\|tab` 单次覆盖与 `agentCollaboration.rexPlacement` 全局默认（显式 `float` 亦采用右对齐 `[0.54, 0, 0.46, 1]` 不遮挡父窗格） | 若块上限/缩放/远端主机导致失败，依次降级右对齐 `float` → 同 session 新 Tab（`window new`）→ 默认配置终端 |
| **macOS Terminal.app** | 父 PID 控制 TTY（`ps -o tty= -p <pid>`）→ AppleScript 精确匹配父 `tab` | 原生命令 `do script in new tab "" next to <parentTab>` 在**主 Tab 紧邻右侧**新建子 Tab（零 System Events / 零辅助功能权限），并保持原主 Tab 选中态不抢焦点 | 老版本 macOS 若无 `do script in new tab` 自动降级既有 `do script ""` 新窗口 |
| **iTerm2** | 父 PID 控制 TTY → AppleScript 精确匹配父 `window` / `tab` / `session` | 默认同窗新建 Tab（`tell parentWindow to create tab with default profile`，恢复父 Tab 选中态）；`--placement split` 支持 `split vertically with default profile` 同 Tab 分屏 | 降级默认配置终端 |
| **tmux** | 父 PID 环境变量 `TMUX` + `TMUX_PANE` | 默认 `tmux new-window -a -d -t <pane> -c <cwd> -n <label>` 在**主窗口紧邻右侧后台打开**；`--placement split` 支持 `tmux split-window -h -d -t <pane>` | 降级默认配置终端 |
| **其他终端（Ghostty / VS Code 终端等）或 Desktop App 父会话** | — | 沿用现有 `agent_tasks.terminal`（Rex 新 Tab / Terminal.app）或目标 Agent 的 Desktop/Host 路由 | — |

#### 已定协同策略
1. **双路由 Agent（Codex / Antigravity / Cursor / DSH）在终端父会话下的路由优先级**：
   - 当**父会话本身在终端（Rex / Terminal.app / iTerm2 / tmux）**且目标 Agent 的 CLI 路由就绪时，`agents spawn` 优先走 CLI 路由就地放进父终端；若父会话在 Desktop App、或目标仅 Desktop 路由可用，则走 Desktop App 路由。
2. **Rex 子窗格退出行为**：
   - 借助既有 `__agent-launch` 包装进程，子 Agent **正常退出（exit 0）时自动关闭子窗格**（让主窗格自动恢复满屏），**非零异常退出时打印错误摘要并停留在交互 Shell 保留现场**供排查；同时提供 `--keep-open` 覆盖强制保留。

### 2.7 主 Agent 收件箱、轻量通知指针与回复协议（D12 · 已定）

#### 1）为什么采用「收件箱（SSOT）+ 轻量摘要指针」（对齐 Orca Pointer Delivery + T3 状态拉取，规避全文直灌缺陷）
- **零上下文轰炸 & 防刷屏合并**：多个子 Agent 并发提问或汇报时，插话/唤醒仅投递 2–4 行极简摘要指针；若前一条指针尚未被主 Agent 消费，新到达的子请求自动合并更新同一条指针（`1 → 3 pending requests`），不打碎主 Agent 当前工作流；
- **全 7 家传输 100% 稳健**：无论走原生 steer、Hook、Grok（10KB 截断上限）、Cursor deny 还是 Rex 终端唤醒，2–4 行短指针绝不被截断或撑爆 PTY；
- **唯一真源（SSOT），零过时幻觉**：`agents inbox` 直接读取 `Coordinator` 实时未决请求——如果人类刚才已在控制台抢先答复或解绑，主 Agent 拉 `inbox` 时该条已自动消失；上下文压缩后随时重查 `inbox` 也绝不丢单。

#### 2）投递与指针格式（按主 Agent 当前状态自动分流，免二次授权）
- **主 `working`**：经 `AgentMessenger` 走原生 steer 或无损 Hook（`PostToolUse` / `PreInvocation`）投递指针；
- **主 `idle` / `Stop` 静默放行**：被监督子 Agent 上报自动豁免唤醒审批门禁；参与 `stop_confirmation` 的宿主在 `Stop` 抵达时若收件箱非空则零等待续轮，若收件箱为空且具备可用空闲唤醒通道则直接静默放行回 `idle` 并由 `AgentMessenger` 异步唤醒，仅在无空闲唤醒通道时兜底挂起 `Stop` 等待；不走 `stop_confirmation` 的宿主（如 Grok）直接回 `idle` 并由 `AgentMessenger` 异步唤醒；
- **主也在 `WaitingHuman`**：入队并在人类答完主 Agent 的返回末尾附 1 行 `[AskHuman Inbox: N pending — run agents inbox]`；
- **指针样例（仅 2–4 行）**：
  ```text
  [AskHuman Inbox] 2 pending items from supervised children (run `AskHuman agents inbox` or MCP `agents(action="inbox")`):
  - req_8f3a1c2d · codex:9c4e12a0 (Auth Fix) · ask · "旧 /v1/refresh 接口兼容策略？"
  - req_4b9e701a · claude:7d12ef01 (UI Polish) · whats_next (round 0) · "已完成侧边栏折叠树，请验收"
  ```

#### 3）收件箱查询与全链路状态透出
- **`agents inbox [--req <reqId>] [--full] [--json]`**（CLI & MCP `agents(action="inbox")`）：
  - 返回当前归调用者监督的全部未决请求完整内容（`reqId`、子会话、类型 `ask` / `whats_next`、`single` / `selectOnly`、正文、编号问题与选项列表、附件绝对路径、`reworkRound`、精准 `reply` 示例）以及未读的子完工/失败/进度通知（`TurnEnd` / `Failed` / `ChildNote`）；
  - **消费语义**：纯通知在读取后标为已读；**待答 `reqId` 保持挂起**，直到主 Agent 调 `reply` / `escalate` 或人类答复 / `detach` 才移出收件箱；
  - 超长正文默认按 6000 字符有界返回并标记 `clipped: true`（`--full` 或 `--req <id> --full` 返回完整内容）。
- **`agents list` / `agents read` / `agents wait` 全链路透出**：
  - `agents list` 为每个子会话返回 `quiescence: "waitingSupervisor"` + 紧凑 `pendingRequest: { reqId, kind, summary, createdAt }`，并在顶层汇总 `pendingInboxCount`；
  - `agents read <child>` 包含该子会话当前的完整 `pendingRequest`；
  - `agents wait <child>` / `agents wait --any` 一旦命中子会话进入 `waitingSupervisor` 或完工/失败立即返回，直接带回 `pendingRequest`（免多调一次 `inbox`）。

#### 4）主 Agent 回复方式（CLI & MCP 一一对应）
- **单题 `ask`**：
  - CLI：`AskHuman agents reply <reqId> [-o <序号或原文>...] [-f <附件>...] [--stdin | <文本>]`
  - MCP：`agents(action="reply", requestId="<reqId>", options=["1"], files=[...], message="...")`
- **多题 `ask`**：
  - CLI：`--answers-json '[{"question":1,"options":[1],"text":"..."},{"question":2,"options":[1]}]'`（同时提供快捷 `-a "1:1|说明" -a "2:1"`；若未传逐题结构仅传总文本且非 `select_only`，兜底作为自由说明回答）
  - MCP：`answers: [{ question: 1, options: ["1"], text: "..." }, ...]`
- **完工交卷 `--whats-next`**：
  - 批准结束：`--approve-end` / `approveEnd: true`（可附简短收尾评语）
  - 打回返工：直接传新指令正文（`rework_rounds + 1`，轮次仅供展示，升级时附最近 5 条返工指令）
- **升级转交人类**：`--escalate "<理由>"` / `escalate: "<理由>"`（原请求原地弹给人类并附主 Agent 升级理由，子 Agent 零感知持续等待）
- **参数校验 fail-closed**：`select_only=true` 时拒绝无选项纯文本；`single=true` 时拒绝单题多选；原生多题提问（`ask_user_question=true` 且 `questions.len() > 1`）拒绝无结构的纯文本回复（报 `invalidAnswerShape`），要求使用结构化 `answers` 覆盖每一题；选项支持按序号、完整原文或无歧义的裸标签前缀（去除 `" · "` / `" — "` 后的描述）匹配（多选项同名裸标签则 fail-closed 报 `invalidOption`）；对人类确认卡调用 `reply` 明确返回 `permissionApprovalHumanOnly`。所有校验失败均不消耗子 Agent 请求。

#### 5）子 Agent 收到的结果形态（✅ 已确认）
- **保持 100% 标准 `AskHuman` 输出格式**（`[selected_options]` / `[user_input]` / `[attached_files]` / `whats_next` 结束回执或新任务文本），零破坏子 Agent 既有协议；
- **诚实标注回答方**：普通 `AskHuman` 文本输出头部附一行 `[answered_by: supervisor <kind>:<short_id>]`（JSON 输出附顶层 `answered_by` 字段；解绑后由人类答复则恢复标准人类回执）；原生提问工具（Claude `AskUserQuestion`、DSH `ask_user_question`、Codex Desktop `requestUserInput`）仅将纯净选项标签与自由输入映射回宿主原生协议，不向选项文本注入标注。
- **空正文升级格式与卡死计数隔离**：原生提问等空正文请求升级给人类时直接以升级说明作为正文（不留尾随空行）；`AskUserQuestion`、`ask_user_question`、`request_user_input`、`requestUserInput` 均不计入非 AskHuman 工具进展，确保连续 5 次重复提问仍触发自动升级人类熔断。

#### 6）收件箱生命周期与自动清理不变式（与 AskHuman 弹窗 100% 对齐）
被监督子请求直接复用 Daemon 既有 `ServerState.requests` + `daemon/runtime/inbox.rs`（`prune_inbox`）的单一真源状态机，确保收件箱与桌面弹窗具备完全一致的实时清理语义：
1. **子 Agent 退出 / 断连 / PID 死亡**：子侧 `AskHuman` 连接断开（`caller_disconnected`）、子会话上报 `SessionEnd`、或 Daemon 周期 PID 巡检发现进程死亡时，`Coordinator::cancel_request` + `prune_inbox` **立即移除对应 `reqId`** 并清空该子会话的未读普通 `ChildNote`（正常经 `--approve-end` 退出的零残留；仅非预期崩溃/异常退出保留 1 条读后即清的 `childExited(error)` 通知，防止主 Agent 苦等）；
2. **人类抢答 / 取消 / 解绑（`detach`）**：人类在控制台替主答复、取消卡片或点「解绑」的瞬间，对应 `reqId` 立刻移出主 Agent 收件箱与 `list.pendingRequest`；
3. **过时队列指针自动撤回/重算**：当上述清理导致主 Agent 待投递队列中 `[AskHuman Inbox]` 指针对应的待办归 `0` 时，Daemon **自动撤回该未投递指针**（绝不为已清空的收件箱把主 Agent 吵醒或打断）；若仍有其他未决项，则原地重算指针仅保留存活项；
4. **已投递旧 `reqId` 的幂等防御**：若主 Agent 拿着较早收到的指针调 `agents reply <stale_req_id>`，Daemon 立即返回清晰结构化错误 `{ ok: false, code: "requestClosed", reason: "childExited" | "callerDisconnected" | "answeredByHuman" | "detached" | "escalated" }`，绝不悬空或报错含糊；
5. **Supervisor 自身退出**：主 Agent 上报 `SessionEnd` 或进程死亡时，清空其未消费收件箱指针，按 §2.8 选择性清理已获批完工的子会话，其余仍由它监督的子会话解绑，所有在途子请求按 D3 **立刻释放回人类弹窗 / iOS / IM**（零丢失）。

### 2.8 子会话自动关闭与回收（Rev 2.2 · 已定）

#### 1）何时开始计时
- **同一回合既获批又完工**：Supervisor 显式 `reply --approve-end` 后，Daemon 还须接受同一 `turn_gen` 的 `TurnEnd(Completed)`，才从完工起算宽限期（默认 10 分钟）。`ApprovedEndState` 统一记录批准、完工与到期时间。仅有批准、自然停下或失败均不触发自动关闭。
- **静态资格须全部满足**：由协作创建（`spawned_by_collab`）、未指定保留（`!keep_open`）、仍由创建方监督（`SupervisionSource::Spawn`）、非 DSH、包装进程控制套接字可用，且持有经核验的本地 `OwnedRexBlock`。事后 `adopt` 不授予自动关闭资格。
- **延期与取消**：到期用 `inspect_for_close` 检查 Rex；人类正聚焦该窗格或有活跃草稿时暂缓。新回合、`send`、`detach`、`adopt` 或打回返工均取消本轮批准与关闭计划。

#### 2）何时提前回收
- **创建压力**：`spawn` 依次通过无副作用校验、授权与启动预检后，才可提前回收满足上述条件的子会话。两种触发场景分别为单父活跃数将触发 `maxChildrenExceeded`（默认上限 24），以及 Rex `auto` 即将转入浮层（回收目标为 `floating == 0 && tiled <= 1`，给新分屏留位）。提前回收仍须保护焦点与草稿。
- **父级退出**：只尝试关闭已获批完工且符合资格的子会话。遇到焦点或草稿占用、监督权变更或关闭失败，回退到 `compare_and_detach`，仅在监督关系仍匹配时解绑，保留新接管者。工作中、未获批或失败的子会话继续运行，按 D12 将在途请求零丢失交还人类（§2.7）。

#### 3）如何关闭与保留历史
1. **先退出进程**：Daemon 通过已认证的短路径 Unix 控制套接字通知 `__agent-launch` 包装进程收尾，以退出码 `0` 退出，由 Rex 原生关闭窗格。
2. **再清理残留窗格**：仅对核验通过的本地 `OwnedRexBlock` 调用 `block.close`。与父会话共享窗口时（`split` / `float`，`!dedicated_window`），传入 `keep_last: true`，保留最后一个窗格以保护父窗口。子会话独占窗口时（`tab` / 回退到独立窗口，`dedicated_window: true`），传入 `keep_last: false`，使关闭唯一窗格时一并关闭子标签页。仅凭血缘、监督关系或终端定位信息均不得关窗。
3. **保留父子树**：只要仍有活跃祖先，`trim_ended` 按活跃祖先根分别保留最多 `MAX_ENDED_PER_ACTIVE_PARENT = 64` 条已结束记录，连同中间父节点成批保留。控制台仍把已结束的协作子会话挂在父节点下；父级结束且无其他活跃祖先后，普通历史回归全局 `MAX_ENDED = 10`。

---

## 3. 分阶段实施路线图（Phase 1 → 4）

为保证每期改动范围可控、每期均可独立跑通全量测试与真机验证，按 4 期渐进落地：

- **Phase 1 · 核心协作底座（策略门禁 + 活动轨 + `list / read / wait / send / history` + CLI & 单个 MCP `agents` 工具 + Settings 策略 UI）**：
  - 落地 `agents/collab/`（策略矩阵、零二次审批门禁、乒乓熔断、持久化 `PeerAuditLog`、`ActivityTimeline` 内存进度轨）；
  - 开放 CLI `AskHuman agents list | read | wait | send | history` 与单个 MCP 聚合工具 `agents`；
  - 扩充 `permission_memory.rs` 自调用白名单（消除非 YOLO 二次审批）；
  - Settings → 实验室（`LabsPage`）提供克制的「Agent 协作」总开关（默认关闭）+ 全局默认策略 + 折叠高级选项（接管监督权、子 Agent YOLO、macOS Rex 标签页布局优化开关）+ 按需展示的已记住配对规则管理弹窗；单 Agent 的调用授权策略归位到各 Agent 自己的设置页（仅在总开关开启时展示）；深度/并发上限作为后台护栏保留在 `config.json`、不污染设置界面；
  - Agents 控制台详情区接入 `ActivityTimeline` 实时进度轨（解决看不出进度的问题）。
- **Phase 2 · `spawn` 子 Agent 创建 + 上下文感知终端就地放置（D11）+ 全 7 家血缘树（`parentSessionId`）+ 控制台/iOS 树形视图**：
  - 复用 `task_launch::start_task` 实现 `agents spawn`（CLI & MCP），打通 Desktop/Host 同步绑定 + 终端 `PendingSpawn` 原子绑定，落实深度（4）、并发（24）、权限不越级护栏；
  - 落地 `integrations/terminal_placement`（Rex 同 Tab `split` / `session.new_layer` / `session.float_block` 自适应放置、macOS Terminal.app `do script in new tab ... next to`、iTerm2 同窗 Tab/分屏、tmux `new-window -a -d` / `split-window -h -d` 及 `__agent-launch` 正常退出自动关闭/异常保留）；
  - `AgentRecord` 持久化 `parentSessionId` / `spawnLabel` / `spawnDepth`；
  - Desktop `Sidebar.vue` 实现可折叠父子会话树与角标，iOS 同步展示血缘标签。
- **Phase 3 · 动态监督托管（`supervisorSessionId`）+ 收件箱指针与 `inbox / reply / detach / adopt` + 无缝切回人类**：
  - `Coordinator` 接入 `supervised_by` 动态回答面：被监督会话的 `AskHuman ask / --whats-next` 登记入监督收件箱，通过 `AgentMessenger` 向 Supervisor 发送可合并的轻量摘要指针；开放 `agents inbox` / `agents reply`（CLI & MCP）并在 `agents list / read / wait` 全链路透出 `waitingSupervisor` 与 `pendingRequest`；
  - 实现 `agents detach` / `agents adopt`（含控制台一键「解绑」与「交由监督 Agent 托管」按钮）、Supervisor 死亡自动无缝交还人类（含在途请求）、`TurnEnd` 自动汇报父级、Supervisor `Stop` 延后门禁与连续 5 次无进展自动升级人类熔断。
- **Phase 4 · 全量验证、架构文档同步与隔离多 Agent 真机冒烟**：
  - 更新 `docs/architecture-invariants.md` 与 `docs/specs/agent-collaboration-api.md`；
  - 执行 `pnpm run typecheck && pnpm test`、`cargo test`、`cargo clippy --all-targets -- -D warnings`、`swift test`、`./scripts/install.sh`；
  - 在隔离 Dev 实例运行端到端多 Agent 冒烟（`spawn` → `read` 实时进度轨 → 监督 `ask` → `reply` → `detach` 瞬间切回人类 → `adopt` → `send` → `history` 审计核对，零触碰正式版与 Cursor）。
