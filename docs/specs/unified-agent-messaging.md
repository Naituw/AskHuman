# 设计规格：统一 Agent 消息投递与插话机制（Unified Agent Messaging）

> 状态：**已定稿（2026-12-21） · Phase 1–4 已在独立 Dev Worktree `feat/unified-agent-messaging` 完成实现**
> 关联待办：`3ad3e39c-4d12-4cc9-ac76-23ba4eba823f`（全面优化插话机制，封装为统一接口，（除 Cursor 外）优先以用户可见的方式发消息，优先原生 steer，考虑做成 rex adaptor）
> 衍生后续待办：`0521a4d3-fae1-47b5-8f58-7a2d8e06ac15`（统一插话底座上线后，设计并开放 AskHuman CLI 允许 Agent 显式带身份向其他 Agent 发消息）
> 关联既有文档：[`docs/architecture-invariants.md`](../architecture-invariants.md)、[`docs/specs/rex-multi-agent-orchestration.md`](rex-multi-agent-orchestration.md)、[`docs/specs/deepseek-harness-integration.md`](deepseek-harness-integration.md)、[`docs/investigations/cursor-3.33-molten-integration.md`](../investigations/cursor-3.33-molten-integration.md)

---

## 1. 背景与现状痛点

当前 AskHuman 向 Agent 发送消息存在**双轨割裂**、**多端路由漂移**与**工具调用浪费**：

1. **双轨机制割裂**：
   - **Working 态插话（`InterjectStore` + Hook 轮询）**：绝大多数 Agent 走 `PreToolUse` deny/block，废掉当次正常工具调用、在 Agent 侧呈现为「工具拒绝报错」而非用户消息、延迟至少半轮；Grok working 完全被一刀切屏蔽；Antigravity `parked`（等后台任务）时 Hook 队列无法唤醒。
   - **Idle / Ended 态唤醒（`ControlStore` + `agent_control::send`）**：各家零散拼装（`NativeChat` 仅覆盖 Cursor / Antigravity App / DSH；外加 Codex Desktop IPC/queue、Pi 1.5s 轮询 `sendUserMessage`、`rex_terminal` 仅覆盖 `agy`/`claude`/`grok` 且三处闸门硬拒 `working`）。
2. **四端路由重复分叉**：
   - `daemon/runtime/ios_agents.rs`（iOS）、`daemon/runtime/inbound.rs`（IM `/msg`）、`daemon/runtime/subs.rs` + `InteractSlot.vue` + `InterjectView.vue`（桌面控制台 & 独立插话窗）、`daemon/runtime/notes.rs`（回复 Agent Note）各自判断 `idle / parked / codex_desktop / interject queue`，已出现状态不一致（如阻塞等待 AskHuman 提问时 iOS/IM 误判 idle 报 `stateChanged`）。
3. **送达确认模型过时**：
   - 旧 `ControlStore` 强依赖 5–15 秒内出现新 `TurnStart`，但所有原生 Mid-Turn Steer 均在当前回合内吸收，不产生新 `TurnStart`。
4. **独立插话窗 Hold 刹车复杂度高**：
   - `composer_opened` 维护独立长连接（`client/composer.rs`）并挂起 `PreToolUse` Hook，与实时原生 steer 语义冲突。

---

## 2. 已确认目标与核心原则（不可遗忘）

| 编号 | 决策项 | 已确认结论 |
| --- | --- | --- |
| **G1** | 统一收口边界 | 将 **working 插话**与 **idle / ended 发消息唤醒**彻底收口到一套统一接口 `AgentMessenger` 与单一路由表；所有入口（桌面控制台、独立插话窗、iOS、IM `/msg`、托盘「立即问我」、Agent Note 回复、未来 Agent 间发消息 CLI）一律经此入口，消除 `InterjectStore` 与 `ControlStore` 双轨分叉。 |
| **G2** | 投递优先级梯队（除 Cursor working 外） | 1. **Tier 1 · 原生协议 Steer / 发消息（用户可见，不依赖终端）** —— 最优先；<br>2. **Tier 2 · Rex 终端 TUI Adapter（用户可见）** —— 仅作兜底，无可用原生 steer 时启用；<br>3. **Tier 3 · 无损 Hook 注入（0 工具浪费）** —— 如 `Pre/PostToolUse.additionalContext`、`PreInvocation.injectSteps`、`Stop` 同回合续跑；<br>4. **Tier 4 · `PreToolUse` deny 兜底** —— 仅无 Tier 1–3 时使用。 |
| **G3** | Cursor 例外策略 | **Cursor working 态保持走 Tier 4 `preToolUse` deny**（避免额外计费回合/后台唤醒副作用）；`WaitingHuman` 时随 AskHuman 回答搭便车；idle/ended 沿用 Molten RPC / 旧 Desktop 桥，并加固 `ListSessions` 缺失/失败时 fail-closed。 |
| **G4** | Rex Adapter 定位 | 作为 AskHuman 内部统一投递层的通用 Tier 2 Adapter（升级 `integrations/rex_terminal` 支持 working TUI steer 并补齐 Codex 等屏读适配器），与各家原生协议 Adapter、Hook Adapter 平级编排。 |
| **G5** | 发送者身份与正文包装（含未来 Agent-to-Agent CLI） | 统一接口从第一天起内置 `Sender` 身份模型：<br>- **人类主动发送**（控制台、插话窗、iOS、IM `/msg`、托盘「立即问我」、Note 回复）：走用户可见通道（Tier 1/2）时**不加 `[USER INTERJECTION]` 协议壳**，保持像人类亲手输入一样干净（Note 回复保留引用上下文与批注）；降级到 Hook 层（Tier 3/4）时保留必要的语境包裹。<br>- **系统内部通知**（如 `UNMUTE_NOTICE`）：**仅走 Hook 队列**，绝不进入用户可见对话记录、绝不混入 AskHuman 回答、绝不唤醒空闲/已结束回合。<br>- **Agent 主动向其他 Agent 发消息（后续待办 `0521a4d3`）**：复用同一统一投递接口，但**必须显式列明发送方 Agent 身份，严禁伪装成人类用户**（DSH 可用原生非人类 `source`，Pi 可用 `custom_message` 独立渲染，其余通道加明确非伪装身份头）。 |
| **G6** | 彻底移除 Hold 刹车 | 彻底移除独立插话窗（`InterjectView`）的 `composer_opened` Hook Hold 刹车机制，使独立插话窗与桌面控制台/iOS/IM 行为完全一致。**严格保留并独立拆分 Antigravity 的 `StopGate` 子代理聚合等待通道**（同时修复 `client/mod.rs` 对第二帧 `Skip` 的解码缺陷）。 |
| **G7** | 降级与防重复不变量 | - 高优先级通道返回**明确未送达（`NotSent`）**（不在 Rex、原生连接不可达、Rex 检测到用户草稿或菜单、turn 已结束等）时，**自动顺延降级**到下一梯队，并在回执中如实报告实际投递方式。<br>- 通道返回**不确定是否已送达（`Unknown` / `terminalLeftover`）**时，**严禁降级或重发**，杜绝重复消息。 |
| **G8** | 附件透传原则 | 统一接口透传结构化 `FileAttachment` 列表：支持原生图片/文件块的通道走原生能力（DSH / Pi / Codex），纯文本通道（Rex TUI / Hook）按既定格式拼入本地文件路径。 |
| **G9** | Claude Code 非 Rex 零侵入原则 | Claude Code 主线走 **Tier 2 Rex TUI working steer → Tier 3 `Pre/PostToolUse.additionalContext`**；暂不引入需要 `--channels` / `--messaging-socket-path` 等特殊启动参数的通道，保持对用户启动习惯零侵入。 |

---

## 3. 全 7 家实证结果总览（静态源码 + 4 路隔离真机实测 + Codex Desktop 穷尽审计）

> 全部隔离真机实测均在独立 scratch 工作区、独立临时 Rex 会话与 `AskHuman --instance isolated` 沙箱下完成，未触碰任何真实会话、未修改仓库文件，严格零触碰 Cursor，测试结束后所有临时进程与会话均已回收验证。

### 3.1 隔离真机实测核心数据

| 验证项 | 实测版本 | 实测结论（100% 实证） |
| --- | --- | --- |
| **Antigravity `SendUserCascadeMessage`** | `agy 1.6.1` | **三态全通过（均返回 HTTP 200 `{}`）**：<br>1. **Working (`NEXT_INVOCATION`)**：同一执行内吸收，回复 `STEER_WORKING_OK`；<br>2. **Parked 等 45s 后台任务 (`NEXT_INVOCATION`)**：**267 ms 内立即唤醒**，比后台 sleep 结束**提前 30.547 秒**回复 `WAKE_PARKED_OK`（彻底解决后台等待期插话不生效痛点）；<br>3. **Idle (`WHEN_IDLE`)**：唤醒新回合回复 `OK`。<br>三态在 live TUI 均正常渲染为 `>` 用户消息，轨迹均精确回显 `CORTEX_STEP_TYPE_USER_INPUT`、`CORTEX_STEP_SOURCE_USER_EXPLICIT` 与提交的 `userInput.clientMessageId`。同时采齐 80×24 working / parked / queued `.vt` 样本。 |
| **Codex CLI `app-server-control.sock`** | `codex-cli 0.177.3` | **全项通过**：共享 socket 自动建立；**working `turn/steer`** 在 live TUI 立刻呈正常 `›` 用户消息，20s 后台 sleep 零打断（19,880 ms exit 0），同回合回复 `STEER_CODEX_OK`；过期 `expectedTurnId` 原子拒收 `-32600`；`thread/resume` 观测到带匹配 `clientId` 的 `item/started`；**idle `thread/queue/add`** 3 ms 内自动触发新回合且 TUI 可见。同时采齐 4 份 80×24 `.vt` 样本（`idle-empty`, `draft-single`, `working-empty`, `working-draft`）。 |
| **Unified Grok `SendAction.injectContextAction`** | `grok 2.0.25` | **全项通过**：HTTP/2 200 返回原 `turnId` + `AGENT_HOST_SEND_DELIVERY_STEERED`；`AttachSession` 精确观测 `queued` → 25s shell 零打断完成 → `userMessageAppended(turnSteer=true)` → `delivered`，live TUI 可见渲染 `❯ ...` 并回复 `STEER_GROK_OK`；**idle `SendMessage`** 原样回传 `ListSessions.requestedModel`（无需推权限）可见唤醒回复 `IDLE_GROK_OK`；**Rex working** 证实 `Enter` 显 `Queued 1` 且 `Ctrl+S` 草稿**自动恢复**（修正原 `restores: false` 假设），已采齐 80×24 `.vt` 样本。 |
| **Claude Code Rex Working & Tier 3 Hooks** | `claude 2.1.341` | **全项通过**：Rex working 下 `Enter`（与 `Ctrl+X Enter` 一致）显 `Queued · ctrl+enter to send now`，25s Bash 零打断完成；`Ctrl+S` 暂存草稿并在提交后 **271 ms 内自动恢复**；TUI 原生可见并同回合回复 `STEER_CLAUDE_OK`；`UserPromptSubmit` 每次 steer 精确触发一次；**`PreToolUse`（省略 `permissionDecision`）与 `PostToolUse` 的 `additionalContext` 均独立实测通过**（0 工具浪费）。已采齐 4 份 80×24 `.vt` 样本。 |
| **Codex Desktop 穷尽逆向审计** | Desktop `26.1215.41732` + 内置 CLI `0.179.0-alpha.5.1` | 穷尽核查 `app.asar`（806 成员 / 17 处 `createServer` / 18 处 `ipcMain`）、`webview.asar`（9,656 JS）、`queue_1.sqlite`、`ext/queue` 与 Rust 源码：<br>1. **默认 stdio Desktop 无静默后台外部 `turn/steer` 接口**：旧 `thread-follower-*` IPC 已移除；`queue_1.sqlite` watcher 明确跳过 `Running` 线程；单独设置 `CODEX_APP_SERVER_USE_LOCAL_DAEMON=1` **亦无效**（local 启动固定返回 1 项插件 override，在 daemon 探测前即拦下 `!overrides?.length`）；`CODEX_APP_SERVER_WS_URL` 仅对显式改写启动架构的新进程有效。<br>2. **存在但放弃的前台 UI 路径**：`codex://threads/<id>?hostId=local&prompt=...` + macOS 辅助功能 `composer.steer`，因需抢前台焦点、可能覆盖用户草稿（无 `prefillPromptOnlyIfEmpty`）、无原子 `expectedTurnId` 校验且强依赖辅助功能权限，不采用。<br>3. **后台最佳实证组合**：working 态走 **`PostToolUse.additionalContext`（工具完成即介入、0 工具浪费） + `Stop` hook `{"decision":"block","reason":...}`（模型准备收尾时自动兜底消费并在 Desktop 中渲染为可见的 `Hook feedback` 用户样式气泡、延续同一回合！）**；idle/ended 保持 `thread/queue/add`。 |

### 3.2 最终 7 家 Agent 路由与能力总表

| Agent | **Working 态选路顺序** | **Parked（等后台任务）** | **WaitingHuman（阻塞在 AskHuman 提问）** | **Idle / Ended 态选路顺序** |
| --- | --- | --- | --- | --- |
| **DeepSeek Harness (`dsh`)** | **Tier 1**：`__dsh-host` `steer`（web/desktop `sessionController.prompt(mode: "steer")`；headless `agent.steer`）→ **Tier 4** 兜底 | 走 Tier 1 `steer` | 写入 `HookQueue`（随 AskHuman 回答搭便车） | **Tier 1**：`__dsh-host` `send`（`sessionController.prompt(mode: "queue")`，支持冷恢复） |
| **Pi (`pi`)** | **Tier 1**：`__pi-host` 推式桥 `pi.sendUserMessage(content, { deliverAs: "steer" })` → **Tier 4** 兜底（外部 RPC 会话按既有规则排除） | 走 Tier 1 `steer` | 写入 `HookQueue`（搭便车） | **Tier 1**：同一 `__pi-host` 推式桥 `pi.sendUserMessage(content)` |
| **Antigravity (`agy` CLI / App)** | **Tier 1**：LS discovery + `SendUserCascadeMessage(NEXT_INVOCATION)` → **Tier 2**（仅 CLI）：Rex TUI working（按 `queuedMessages` 选 `Enter`/`Alt+M`）→ **Tier 3**：`PreInvocation.injectSteps`（修正历史查看器过滤 `SYSTEM_SDK`） | **Tier 1**：`SendUserCascadeMessage(NEXT_INVOCATION)`（实证 267ms 唤醒！）→ **Tier 2**：Rex TUI → **Tier 3**：`PreInvocation.injectSteps` | 写入 `HookQueue`（搭便车） | **Tier 1**：`SendUserCascadeMessage(WHEN_IDLE)` → 降级：App 走现有 sidecar `send-message`；CLI 走 **Tier 2** Rex TUI |
| **OpenAI Codex (CLI / Desktop)** | **CLI**：**Tier 1** `app-server-control.sock` `turn/steer` → **Tier 2** Rex TUI working（非 daemon 会话）→ **Tier 3** `PostToolUse.additionalContext` + `Stop` hook 可见续跑<br>**Desktop**：若旧 legacy IPC 仍连或共享 daemon 可达走 **Tier 1** → 否则 **Tier 3** `PostToolUse.additionalContext` + `Stop` hook（同回合 `Hook feedback` 可见气泡收口） | 同 Working | 写入 `HookQueue`（搭便车） | **CLI**：**Tier 1** `app-server-control.sock` `thread/queue/add` → **Tier 2** Rex TUI<br>**Desktop**：**Tier 1** 现有 `thread/queue/add`（或旧 IPC） |
| **Grok (2.0 unified / 1.0)** | **Unified 2.0**：**Tier 1** `agent-host` lease socket `SendAction.injectContextAction` → **Tier 2** Rex TUI working（`Enter`，绝不重试 Enter）→ **Tier 3** `Pre/PostToolUse.additionalContext`<br>**Stable 1.0**：**Tier 2** Rex TUI working → **Tier 3** `Pre/PostToolUse.additionalContext` | 同 Working | 写入 `HookQueue`（搭便车） | **Unified 2.0**：**Tier 1** `SendMessage`（回传 `requestedModel`，不推权限）→ **Tier 2** Rex TUI<br>**Stable 1.0**：**Tier 2** Rex TUI |
| **Claude Code** | **Tier 2**：Rex TUI working（`Enter` 入队、`Ctrl+S` 草稿自动恢复、`UserPromptSubmit` 确认）→ **Tier 3**：`PreToolUse`（无 `permissionDecision`）/ `PostToolUse` `additionalContext` | 同 Working | 写入 `HookQueue`（搭便车） | **Tier 2**：Rex TUI |
| **Cursor** | **Tier 4（例外）**：固定走 `preToolUse` deny（双写 `user_message`/`agent_message`；严守 `cursor_bg` 护栏 > 插话 > handback 优先级） | 同 Working | 写入 `HookQueue`（随 AskHuman 回答搭便车，0 额外计费回合） | **Tier 1**：Molten `SendMessage`（加固 `ListSessions` 缺失/失败 fail-closed）/ 旧 Desktop 桥 |

---

## 4. 统一架构详细设计（`AgentMessenger`）

### 4.1 核心领域模型（建议新模块 `src-tauri/src/agents/messenger/`）

```rust
/// 消息发送方身份（从第一天起内建，支撑人类消息、系统内部通知与后续 Agent 间发消息 CLI）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Sender {
    /// 人类用户主动发送（控制台、插话窗、iOS、IM /msg、托盘「立即问我」、Note 回复）
    Human {
        /// 幂等命名空间与回执归属，例如 "console" / "interject" / "ios:<phone>" / "im:<ch>" / "popup"
        surface: String,
        /// 仅降级到 HookQueue 且需异步已读回执时登记（如 IM / iOS）
        #[serde(default, skip_serializing_if = "Option::is_none")]
        receipt_channel: Option<String>,
    },
    /// 未来 CLI（待办 0521a4d3）：Agent 主动向另一 Agent 发送，严禁伪装成人类
    Agent {
        from_kind: AgentKind,
        from_session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_title: Option<String>,
    },
    /// 系统内部通知（如 UNMUTE_NOTICE）：严格 Hook-only，绝不走用户可见通道、绝不唤醒、绝不混入 AskHuman 回答
    SystemNotice {
        code: String,
    },
}

/// 归一化后的会话有效状态（单一真相来源，由 AgentMessenger 统一计算）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectiveState {
    Working,
    /// Antigravity 根会话已停在后台任务上等待唤醒
    Parked,
    /// 正在阻塞等待一个未决的 AskHuman 提问或权限审批（优先搭便车，禁止误触发 idle 唤醒）
    WaitingHuman,
    Idle,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryTier {
    /// Tier 1：原生协议 Steer / 原生消息通道（用户可见、非终端）
    NativeProtocol,
    /// Tier 2：Rex 终端 TUI 输入框（用户可见兜底）
    RexTerminal,
    /// Tier 3：无损 Hook 上下文注入（Pre/PostToolUse.additionalContext、PreInvocation.injectSteps、Stop 续跑）
    LosslessHook,
    /// Tier 4：PreToolUse deny/block 兜底（及 Cursor working 固定路径）
    HookDeny,
}

/// 统一投递请求
pub struct MessageRequest {
    /// 稳定幂等键（调用方传入，重放同一操作直接返回首判）
    pub operation_id: String,
    pub kind: AgentKind,
    pub session_id: String,
    pub sender: Sender,
    pub text: String,
    pub attachments: Vec<FileAttachment>,
    /// Agent Note 回复上下文（存在时保留引用与批注）
    pub reply_context: Option<InterjectReply>,
    /// 失败续跑卡片的预期 result_id 校验
    pub expected_result_id: Option<String>,
    pub continuation_instruction: Option<String>,
    /// 仅当落入 HookQueue 时决定追加还是覆盖普通条目（独立插话窗编辑既有待消费队列时使用）
    pub queue_mode: QueueMode,
}

/// 统一投递结果（诚实区分「已确认送达」「宿主已受理排队」「AskHuman Hook 队列待消费」「明确拒收」「不确定」）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum DeliveryOutcome {
    /// 已确认送达并进入会话（含原生事件确认或新回合启动确认）
    Delivered {
        tier: DeliveryTier,
        transport: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        started_control: Option<StartedControl>,
    },
    /// 宿主原生通道已受理并排入宿主侧队列（不可在 AskHuman 侧撤回/编辑）
    NativeQueued {
        tier: DeliveryTier,
        transport: String,
    },
    /// 已排入 AskHuman HookQueue，等待下一 Hook 或 AskHuman 回答搭便车（可在消费前编辑/撤回）
    HookQueued {
        tier: DeliveryTier,
        pending: usize,
    },
    /// 明确未送达（可安全重试或供路由引擎顺延降级）
    Rejected {
        reason: String,
    },
    /// 已跨出发送边界但未拿到终态确认 —— 严禁降级或重发！
    Unknown {
        tier: DeliveryTier,
        transport: String,
    },
}
```

### 4.2 统一 Adapter Trait 与路由编排（单一真相来源）

```rust
/// 单个传输层实现（原生协议 / Rex 终端 / Hook 队列）的统一契约
#[allow(async_fn_in_trait)]
pub trait DeliveryAdapter: Send + Sync {
    fn tier(&self) -> DeliveryTier;
    fn name(&self) -> &'static str;

    /// 快速、无副作用的能力判定：决定是否纳入候选路由及前端 canMessage/canInterject
    fn supports(&self, target: &ResolvedTarget, sender: &Sender) -> AdapterEligibility;

    /// 尝试执行投递：
    /// - 返回 NotSent(reason) → 路由器继续顺延尝试下一个更低 Tier 的 Adapter
    /// - 返回 Delivered / NativeQueued / HookQueued / Unknown → 路由器立即终止并返回（绝不重复投递！）
    async fn deliver(&self, ctx: &DeliveryContext<'_>, req: &MessageRequest) -> AdapterResult;
}
```

**路由决策唯一入口（`AgentMessenger::plan` 与 `AgentMessenger::send` 共用）**：
1. 先将目标会话状态归一为 `EffectiveState`（检查 `registry.waiting_for_session(sid)` → `WaitingHuman`；检查 `antigravity_trees.parked_on_tasks(sid)` → `Parked`；其余对应 `Working / Idle / Ended`）。
2. 检查 `Sender`:
   - `Sender::SystemNotice` → **仅允许 `HookQueueAdapter`**（且仅在 `Working / Parked / WaitingHuman` 有效，绝不唤醒 `Idle / Ended`）。
   - `Sender::Human` / `Sender::Agent` → 按目标 `AgentKind` 与 `EffectiveState` 生成有序候选链：
     - `WaitingHuman`：优先进入 `HookQueueAdapter`（确保由当前阻塞的 AskHuman 提问回答搭便车带走；若此时恰好转为普通工作则被下一个无损 Hook 消费）。
     - `Cursor` + `Working`：**固定仅 `HookDenyAdapter`**（G3 例外，永不尝试原生 steer / Rex）。
     - 其他 Agent + `Working / Parked`：`Tier 1 NativeProtocol` → `Tier 2 RexTerminal` → `Tier 3 LosslessHook` → `Tier 4 HookDeny`（每家仅注册自身真实支持的适配器）。
     - `Idle / Ended`：`Tier 1 NativeProtocol` → `Tier 2 RexTerminal`（仅仍在运行的 `Idle` 终端；`Ended` 绝不尝试 Rex）。
3. **正文渲染按 `(Sender, DeliveryTier)` 精确解耦**（消除散落在各处的拼装逻辑）：
   - `Sender::Human` + `Tier 1/2`（用户可见）：**纯干净正文**（无 `[USER INTERJECTION]` 壳；若带 `reply_context` 则保留精简引用/批注块；若通道不支持原生附件则附加本地路径列表）。
   - `Sender::Human` + `Tier 3/4`（Hook 注入）：沿用/精简 Hook 语境说明（Tier 3 无损注入注明是用户追加消息，无需「工具被拒」措辞；Tier 4 deny 保留现行 `interject_deny_reason`）。
   - `Sender::Agent` + 任意 Tier：**强制显式身份头**（DSH 用非人类 `source` + 文本头；Pi 用 `custom_message` + 文本头；其余通道强制前缀 `[Message from Agent <kind>:<short_id> (<title>)]`，绝不伪装人类）。
   - `Sender::SystemNotice` + Hook：仅原样入 Hook 队列，标记 `system_notice = true`（`SessionInterjections::for_task` 自动跳过）。

### 4.3 持久层收敛（对外统一，对内职责清晰）

对外只暴露 `AgentMessenger`（隐藏内部存储细节），对内清晰保留两类不同生命周期的存储：

1. **`OperationJournal`（演进自 `agents/control.rs::ControlStore`）**：
   - 负责所有 Tier 1 / Tier 2 立即投递的幂等记录（`operation_id` 冲突校验、`Unknown` 防重、重放原结果）。
   - **升级确认机制**：不再把「新 `TurnStart`」作为唯一终态证明，支持两类确认：
     - `TurnStarted { turn_id }`（用于 `Idle / Ended` 唤醒回合）
     - `MidTurnAccepted { correlation_id }`（用于 `Working / Parked` 原生 steer：DSH `user/message`、Pi `message_end`/`input`、Antigravity `clientMessageId` 轨迹步、Codex `turn/steer` + `item/started`/`UserPromptSubmit`、Grok `AttachSession` `delivered`、Claude/Rex `UserPromptSubmit`）
   - 取消竞争保护：`cancel_unsubmitted` 仅取消尚未跨出提交边界（`queued`）的 `Idle` 唤醒操作，不误伤已发出的 `Working` mid-turn steer。
2. **`HookQueue`（瘦身自 `agents/interject.rs::InterjectStore`）**：
   - **彻底删除**：`Entry.composers`、`Entry.waiters`、`composer_opened`、`composer_closed`、`PollOutcome::Hold`、`try_deliver`、`InterjectDelivery::has_note_reply`。
   - **新增字段**：每条 `QueueEntry` 携带 `sender: Sender`（向后兼容旧 `interject.json`，缺省反序列化为 `Sender::Human`），明确区分普通人类条目、Note 回复条目、以及 `SystemNotice`（系统通知不暴露给编辑预填、不并入 `SessionInterjections::for_task`）。
   - **并发原子认领**：`SessionInterjections::for_task` 在 AskHuman 回答渲染期间对选中条目 ID 加 `in_flight` 认领标记，防止同一毫秒内并发的 Hook poll 与 AskHuman 回答重复消费同一条消息；渲染失败时释放认领。

### 4.4 移除 `composer_opened` Hold 刹车与拆分 Antigravity `StopGate`

1. **删除与瘦身清单**：
   - 退休整模块 `src-tauri/src/client/composer.rs`；
   - `daemon/runtime/mod.rs` & `subs.rs`：移除 `Control::InterjectComposer` 的 Hold 登记逻辑；为保持 `ipc/mod.rs::protocol_v7_wire_contract_is_frozen` 兼容，`ClientMsg::InterjectComposer` 仅保留无 Hold 的轻量兼容处理（若老客户端连入，正常响应 Query/Submit/Clear，绝不阻塞任何 Hook）；
   - `commands.rs` / `app/mod.rs`：移除插话窗连接注册表与销毁清理；`interject_init` 改为单次查询设置 + 可编辑待消费队列快照，`interject_submit` 统一调用 `AgentMessenger::send` 并返回真实 `DeliveryOutcome`；
   - `InterjectView.vue` & `src/i18n/{en,zh}.secondary.ts`：移除「输入期间暂停 Agent」文案，提交后诚实展示回执/错误（保留失败时不清空草稿）；
   - 更新/替换 23 个旧 Hold 专项测试，新增「打开插话窗绝不阻塞任何 Hook」回归测试。
2. **Antigravity `StopGate` 彻底独立**：
   - 将 `antigravity_tree.rs` 的 `Trees::gate` 从 `subs::handle_interject_hold` / `agents::interject::WaitOutcome` 拆分为独立的 `StopGateOutcome { Card, Skip }` 与 `subs::handle_stop_gate_hold`；
   - 顺手修复 `client/mod.rs:1528` 对第二帧 `InterjectAction::Skip` 被误解码为 `Unanswered` 的 bug，并补全回归测试。

### 4.5 各家 Adapter 关键实现规格

1. **DSH Adapter（`src-tauri/src/dsh_host/` + `resources/integrations/dsh/plugin.mjs`）**：
   - 遵循 `docs/architecture-invariants.md` DSH 契约，同步新增：`Command::Steer` + `Command::check`、`Abilities.steer`（探测 `sessionController.prompt` 或 `ctx.agents`）、`HostRow` 列（Settings & `doctor`）、Node fixture 测试；
   - `plugin.mjs` 的 `runSteer`：若存在 `sessionController.prompt` 则调 `prompt({ requestId: operationId, sessionId, mode: "steer", content }, AbortSignal.timeout(30000))`（人类消息支持原生 base64 `image` 与 `fileUploads` staged `file`）；headless 或 `Sender::Agent` 时走 `ctx.agents.get(sessionId)?.steer(message)`（Agent 发送方携带非人类 `source` 与身份头，并更新 `plugin.mjs` 的 `recordEvent` 写入 transcript）；
   - 确认机制：监听 `session/event` 的 `user/message`（按 `source.rpcId === operationId` 或 `data.id === messageId` 精确匹配），回传确认帧而非等新 `turn/start`。
2. **Pi Adapter（`src-tauri/src/pi_host/` + `resources/integrations/pi/index.ts`）**：
   - 参照 `__dsh-host` 架构，为 Pi 引入常驻推式桥接 `AskHuman __pi-host`（stdin/stdout JSONL，含 `hello` / `run` / `done` / `event`），彻底取代 1.5s 轮询 `__agent-control`（同时兼容旧版扩展在用户未点 Update 前继续工作）；
   - `send` / `steer` 统一调用 `pi.sendUserMessage(content, isIdle ? undefined : { deliverAs: "steer" })`（支持原生 base64 `ImageContent` + 文本路径）；`Sender::Agent` 走 `pi.sendMessage({ customType: "askhuman-agent-message", content, display: true, details }, { triggerTurn: true, deliverAs: "steer" })` 并同步更新 `transcript_full.rs` 读取 `custom_message`；
   - 在 `session_start` 启动桥、`session_shutdown` 停止桥、保留 `isExternallyControlled()` 护栏；通过 `input` / `message_end` / `agent_start` 精确回报送达状态，修复原有过早清空 `pendingControlId` bug；标题同步继续复用同一推式桥且不干扰消息投递。
3. **Antigravity Adapter（`src-tauri/src/antigravity_desktop/ls_rpc.rs`）**：
   - 新增 loopback Connect JSON 客户端（复用 `title_sync.rs` 的仅 loopback、禁代理、禁重定向安全不变量）：
     - 发现层：扫描 `0600` discovery 文件（CLI：`~/.gemini/antigravity-cli/daemon/{cli_*.json,cli-server.json}`；App：`~/.gemini/antigravity/daemon/hub_*.json`），校验 PID 存活后通过 `GetConversationMetadata({ conversationId })` 确认该实例确实持有目标 `cascadeId`；
     - 投递层：调用 `POST /exa.language_server_pb.LanguageServerService/SendUserCascadeMessage`（`cascadeId`, `items: [{ text }]`, `deliveryStrategy: NEXT_INVOCATION`（working / parked）或 `WHEN_IDLE`（idle）, `clientMessageId: operation_id`）；同时携带 `x-antigravity-csrf-token` / `x-codeium-csrf-token`；
     - 确认层：通过 `GetCascadeTrajectorySteps`（增量 offset）或 `StreamAgentStateUpdates` 校验 `userInput.clientMessageId == operation_id` 与 `USER_INPUT / USER_EXPLICIT`；
     - 降级层：discovery 找不到或认证/归属校验明确拒收（`NotSent`）时，CLI 自动降级至 `RexTerminal` → `PreInvocation.injectSteps`，App idle 降级至现有 sidecar `send-message`、App working 降级至 `PreInvocation.injectSteps`；
   - 同步修复 `src-tauri/src/agents/transcript_full.rs:683–699`，允许展示 `SYSTEM_SDK` 来源的 `USER_INPUT`（避免 AskHuman 控制台隐藏已渲染的注入消息）。
4. **Codex Adapter（`src-tauri/src/agents/codex_cli.rs` 扩展 + `codex_desktop/` + Hook）**：
   - 新增独立写客户端 `codex_cli::Sender`（保持现有只读 `Observer` 隔离）：连接 `$CODEX_HOME/app-server-control/app-server-control.sock`（`ws://localhost/rpc`），`initialize(experimentalApi: true)` + `initialized`：
     - **Working**：`thread/read` + `thread/turns/list` 取得 `inProgress` `activeTurnId` → 调用 `turn/steer { threadId, expectedTurnId, clientUserMessageId: operation_id, input }`（支持 `localImage` + 文本路径）；`-32600`（如无活动回合/不匹配/review/compact）按 `NotSent` 返回触发顺延降级或重判状态；
     - **Idle**：调用 `thread/queue/add { threadId, clientUserMessageId: operation_id, input }`（实测 3ms 内自动起新回合）；
   - **Codex Desktop（默认 stdio）**：working 走 `Tier 3 PostToolUse.additionalContext`（`report.rs` 新增 PostToolUse 轮询与 `additionalContext` 输出）+ **`Stop` hook 兜底**：当 `agents/stop.rs` 处理 Codex `Stop` 时，若 `HookQueue` 中仍有未消费消息，原子出队并以 `{"decision":"block","reason":...}` 在同回合内呈现为可见 `Hook feedback` 气泡继续执行（无需弹 Stop 确认卡，也不浪费消息）；idle/ended 保持现有 `thread/queue/add`。
5. **Grok Adapter（`src-tauri/src/agents/grok_rpc.rs` + Hook）**：
   - 复用 `agents/grok_title.rs` 经验证的 lease 发现（`agent-host/session-leases/<sid>.lock` → `daemon-<pid>.sock`）与 `molten_rpc` HTTP/2 Unix socket 传输（**严格不复用 Cursor 的权限重推与模型覆盖逻辑**）：
     - **Working（Unified 2.0）**：`ListSessions` 查 `runningTurnId` → 并行建立 `AttachSession` 观察 + 调用 `SendAction { sessionId, action: { injectContextAction: { injectionId: operation_id, expectedRunId: runningTurnId, userContext: { userMessage: { text, messageId: operation_id } } } } }`（不传 `delivery: NOW`）；确认 `AGENT_HOST_SEND_DELIVERY_STEERED` 与 `contextInjectionState.delivered` / `userMessageAppended(turnSteer=true)`；
     - **Idle（Unified 2.0）**：`ListSessions` 确认 `IDLE` 并取 `requestedModel` 原样回传调 `SendMessage`；
   - **Hook Tier 3（1.0 & 2.0 通用）**：移除 `report.rs` 与 `ios_agents.rs` 中对 Grok 的一刀切屏蔽！在 `PreToolUse` / `PostToolUse` 输出 `hookSpecificOutput.additionalContext`（截断/限制在 10,000 字符内，exit 0）。
6. **Claude Code & `rex_terminal` Working Steer 扩展**：
   - **Hook Tier 3（Claude / Codex / Grok 共用）**：
     - Claude & Grok：优先在 `PreToolUse` 输出 `{"hookSpecificOutput":{"hookEventName":"PreToolUse","additionalContext":"..."}}`（**省略 `permissionDecision`，0 工具浪费且早半步生效**），`PostToolUse` 同样作为补位消费点；
     - Codex：使用 `PostToolUse` `hookSpecificOutput.additionalContext`（已验证 0.177.3 / 0.179 schema 严格匹配）+ `Stop` hook 兜底。
   - **`rex_terminal` 升级（Tier 2 兜底）**：
     - `deliver` 接受 `DeliveryMode::Idle | Parked | WorkingSteer`；
     - 在 `WorkingSteer` 模式下：`veto` 允许 `working`（仍严拒 `blocked`）；`Adapter` 新增 `read_working(&self, screen)` 正向匹配工作态输入框（仍严格拒绝菜单、弹窗、确认框、不可读布局）；
     - 提交键交由各 Adapter 指定：`Claude` 用 `enter`（`restores: true`，271ms 自动恢复已实证）；`Grok` 用 `enter`（修正 `restores: true` 已实证，**严禁重试 Enter**）；`Agy` 读取 `~/.gemini/antigravity-cli/settings.json` 的 `queuedMessages`（默认 `queue` 下按 `alt+m` 立即 steer，或可配置的 `enter` 排队）；新增 `Codex` 适配器（匹配 `›`/`»`，`Drafts::Refuse`，拒绝 `/ @ ! $`，支持非 daemon CLI 兜底）；
     - 将本轮实采并脱敏后的 80×24 `.vt` fixtures 纳入 `src-tauri/src/integrations/rex_terminal/fixtures/{claude-2.1.341,grok-2.0.25,agy-1.6.1,codex-0.177.3}/`（满足 `docs/architecture-invariants.md` 真实帧锁定约束）；
     - 确认信号：Claude & Codex working Rex 通过 `UserPromptSubmit` 关联 `(session_id, prompt_sha256)` 确认而不伪造新 `TurnStart`。
7. **全端入口与 UI 收敛**：
   - `daemon/runtime/{ios_agents,inbound,subs,notes,mod}.rs` 全部改为调用 `AgentMessenger::send` 与 `AgentMessenger::can_send`；
   - `AgentsState` / `TrayState` 增加 `pendingInterjectCount` / 队列 revision（解决 `AgentsView.vue` 仅监听布尔值时二次追加预览不刷新的旧隐患）；
   - `InteractSlot.vue` 与 `InterjectView.vue` 统一展示真实投递状态（如「已原生发送」「已通过终端发送」「已加入待送达队列，等待下一钩子」），仅当处于 `HookQueued` 时显示「撤回/待送达」条。

---

## 5. 分阶段实施与验证路线图

### Phase 1：统一底座、Hold 移除、Tier 3 无损基线与 Cursor 加固
- 建立 `agents/messenger/` 核心抽象（`AgentMessenger`, `Sender`, `DeliveryTier`, `DeliveryOutcome`, `EffectiveState`）与单一能力/路由表；
- 瘦身 `InterjectStore` → `HookQueue`（移除 `composers`/`waiters`/`Hold`，增加 `Sender` 标记与 `SessionInterjections` 原子认领），退休 `client/composer.rs`，拆分保留 Antigravity `StopGate` 并修第二帧 `Skip`；
- 收口桌面控制台、`InterjectView`、iOS、IM `/msg`、Note 回复、托盘「立即问我」与 Mac Multiplex 到 `AgentMessenger`；
- 上线 Claude / Grok `Pre/PostToolUse.additionalContext` 与 Codex `PostToolUse.additionalContext` + `Stop` 队列兜底，解除 Grok 屏蔽，加固 Cursor idle `ListSessions` fail-closed；
- 验收：`cargo test`、`cargo clippy`、`pnpm run typecheck && pnpm test`。

### Phase 2：4 大 Tier 1 原生协议 Adapter 并行落地
- **2A · DSH**：`__dsh-host` `steer` 命令 + `Abilities.steer` + 原生附件 + `user/message` 确认 + Node fixture 测试；
- **2B · Pi**：`__pi-host` 常驻推式桥 + `sendUserMessage(steer)` + 原生图片 + 修复 `pendingControlId` + Node fixture 测试；
- **2C · Antigravity**：LS discovery + `SendUserCascadeMessage(NEXT_INVOCATION / WHEN_IDLE)` + `clientMessageId` 确认 + 修复 `transcript_full.rs` `SYSTEM_SDK` 过滤 + fake HTTP/Connect 测试 + App `hub_*.json` 最小隔离冒烟；
- **2D · Codex CLI & Unified Grok 2.0**：Codex `app-server-control.sock` `turn/steer` + idle `thread/queue/add`；Grok 2.0 `SendAction.injectContextAction` + `AttachSession` 确认 + idle `SendMessage` + fake socket 单元测试。

### Phase 3：Rex Terminal Tier 2 Working Steer 扩展
- 导入本轮实采并脱敏的 80×24 `.vt` fixtures（Claude 2.1.341、Grok 2.0.25、Agy 1.6.1、Codex 0.177.3）；
- 扩展 `rex_terminal` 支持 `DeliveryMode::WorkingSteer`、`read_working`、Codex 适配器、修正 Grok `restores: true`、接入 `UserPromptSubmit` working 确认；
- 全量模拟器单测 + 真实脱敏 `.vt` 回归测试。

### Phase 4：全端回执润色、文档同步与实机端到端验收
- 更新桌面/iOS/IM 回执文案与 `docs/architecture-invariants.md`；
- 执行 `node scripts/machine-health.mjs`、`pnpm run typecheck && pnpm test`、`cargo test`、`cargo clippy`、`cd ios/Packages/AskHumanKit && swift test`、`./scripts/install.sh`（或 Dev 实例验证）；
- 用安装后的产物对非 Cursor Agent 做端到端冒烟验证（严格不创建 Cursor 任务）。

---

## 6. 后续演进接口预留（待办 `0521a4d3-fae1-47b5-8f58-7a2d8e06ac15`）

待本规格 Phase 1–4 稳定上线后，在 `AgentMessenger` 之上开放 CLI 命令（草案如 `AskHuman agents send <target> --message ...`）：
- 自动从调用进程环境/注册表识别发送方 `(from_kind, from_session_id, from_title)` 构造 `Sender::Agent`，拒绝伪造 `Sender::Human`；
- 统一复用 7 家 Agent 的 Tier 1–4 投递通道与防重复日志；
- 独立设计防循环熔断、权限白名单与用户审计可见性规则。
