# 设计规格：Rex × AskHuman 多 Agent 编排架构（Multi-Agent Orchestration）

> 状态：**已定稿（2026-12-09，完成调研与全部设计决策对齐；短期暂不启动编码）**
> 分期与边界：**分层解耦、两期演进** —— **一期（Items 1–4）** 落于 `AskHuman` 本体（终端无关的父子会话树、父子问答路由接管、全 6 家 Agent 零浪费消息注入、标准 `OSC 7501` 状态同步）；**二期（Items 5–6）** 落于外层 `Rex` 编排 CLI + Lua 配置 + 异构编排 Skill（原生 TUI 单 Tab 自适应分屏/扑克牌浮动层、核心三强双向派单与自适应挑刺）。
> 明确排除（暂不包含）：自动 APFS 热克隆 Git Worktree 与合入清理（Items 7–8 暂不纳入）、AskHuman 内置代码 Diff 逐行批注或 A/B 并排 Diff 审阅 UI（保持纯粹的人机决策网关边界）。
> 覆盖端：AskHuman Daemon & CLI/MCP + Desktop（Agent 控制台 / 弹窗）+ iOS + 全部 6 大支持 Agent 集成（Claude Code / Codex / Antigravity / Pi / Cursor / Grok）+ Superlogical Rex（macOS / iOS / 远端 Server）。
> 关联既有：Agent 注册表（`src-tauri/src/agents/registry.rs`）、插话队列与 Hook 上报（`src-tauri/src/agents/interject.rs`、`report.rs`、`stop.rs`、`antigravity_hook.rs`、`resources/integrations/pi/index.ts`）、Antigravity 子会话折叠树（`src-tauri/src/daemon/runtime/antigravity_tree.rs`）、Rex 启动与聚焦桥（`src-tauri/src/integrations/rex.rs`、`terminal_focus.rs`）、控制台边栏（`src/views/AgentsView.vue`、`src/views/console/Sidebar.vue`、`model.ts`）、个人 Rex 配置与脚本（`~/.config/rex/{init.lua,projects.lua,commands.lua}`、`agent-fork`、`agent-title`、`codex-lead`/`codex-worker`）。

---

## 1. 背景、核心调研洞察与总体架构

### 1.1 行业现状与两条主流路线的得失（2026 调研沉淀）

当开发者从「单 Agent 对话」走向「3–10+ 并行 Agent 协同」时，市面工具分化为两条路线，各有明显短板：

1. **原生终端与复用器派（`Superlogical Rex`、`cmux`、`Herdr`、`Zellij`、`Agent Deck`）**
   - **优势**：`libghostty` / 原生 GPU 极速手感、不绑架终端自由度、后台 Server 跨机持久化（`Rex Server` / `herdr-core`），以及通过开放标准 **`OSC 7501`**（程序状态协议）与侧边栏优先级排序（如 Rex `Activity Mode`、`cmux` 四色光环 + `Cmd+Shift+U`）实现不抢焦点的拉式巡检。
   - **断档**：只有单行只读状态灯，点进阻塞窗格仍需肉眼爬滚屏；缺乏多 Agent 主从秩序（多个子进程越级打扰人类引发审批疲劳）；离开电脑用手机敲原始 CLI 终端体验极差，且无离席授权托管（Away Mode）。
2. **图形控制面与 Worktree ADE 派（`T3 Code`、`Orca`、`Conductor`、`Superset`、`Jean`）**
   - **优势**：结构化审批卡片、跨端/手机原生批复体验好。
   - **断档**：阉割或隐藏了真实终端操作感，重度终端用户深感束手束脚；Electron 多实例内存开销重；外部编排器（如 `Orca` Issue `#36685` / `#38539`）通过往 Master 终端 PTY 直接模拟打字按回车来唤醒主控，极易与人类正在输入框敲了一半的文字发生撞车。

### 1.2 一线验证有效的编排准则

- **摒弃同模型大规模群聊噱头**：二三十个同模型 Agent 自动开会抢看板（如 `Gas Town` / `claude-flow`）Token 消耗高达 $3\times\sim 7\times$，需求稍有模糊即集体跑偏堆积「理解债」。
- **真正高留存的协同骨架**：
  1. **主控唯一收口 + 子 Agent 干重活**（人类只对 1 个 Master 说话，子 Agent 严禁直接弹窗打扰人类，~80% 技术疑问由 Master 自查代码消解）；
  2. **异构双模型「一写一挑刺」**（主模型把控架构与实现，交卷前拉全新无锚定上下文的异构模型只读挑刺；严禁挑刺模型直接覆写原代码以防过度防御废代码，来回辩论严格封顶 3 轮）。
- **物理可读性红线**：原生 CLI TUI 至少需约 `70 列宽 × 18 行高`；单屏硬切 ≥4 个平铺窗格必然压成无法阅读的细条，必须借用分屏上限与叠层切换（`Zellij` Stacked Panes / `Rex` Floating Layers）。

### 1.3 分层解耦总体架构

```mermaid
flowchart TB
    Human["人类操作者<br/>(Rex 键盘流 / AskHuman 桌面弹窗·控制台 / iOS / IM / Away 离席托管)"]

    subgraph Phase2["二期：Rex 外层编排 CLI + Lua + 异构 Skill（终端侧独立演进）"]
        MasterTUI["Master 原生 CLI TUI<br/>(Claude / Agy / Codex · 主窗格)"]
        SubLayout["同 Tab 子窗格容器<br/>1~2 个：右 40% 分屏 ｜ ≥3 个：70%×80% 扑克牌浮动层"]
        SubTUI1["Sub 1 原生 TUI<br/>(打工 Worker · 受控工作区免框)"]
        SubTUI2["Sub 2 原生 TUI<br/>(异构只读挑刺 Reviewer)"]
        SubLayout --- SubTUI1
        SubLayout --- SubTUI2
    end

    subgraph Phase1["一期：AskHuman 本体通用底座（终端无关内核）"]
        Router["父子会话树 & AskHuman 路由拦截<br/>(ASKHUMAN_PARENT_SESSION_ID)"]
        ZeroWaste["全 6 家 Agent 零浪费注入 & Stop Gate 挂起唤醒<br/>(PostToolUse / PreInvocation / Pi / Cursor 兜底)"]
        Guard["双层防死循环熔断 & Away 策略继承<br/>(打回限 3 轮 · 连续 2 次请示无进展升级)"]
        OSC["标准 OSC 7501 状态序列输出<br/>(点亮 Rex Activity Mode 优先级列表)"]
    end

    Human <-->|"双入口对等创建 / 唯一审批对齐口"| MasterTUI
    Human <-->|"富卡片审批 / 树形折叠监控 / 穿透聚焦"| Router
    SubTUI1 & SubTUI2 -->|"调 ask(请示) / whats_next(交卷)<br/>不弹人类，全部被拦截"| Router
    Router --> Guard --> ZeroWaste -->|"无损附带注入 / 休眠唤醒"| MasterTUI
    MasterTUI -->|"回复请示 / 打回重改 / 批准结束(自动关子窗格)"| Router
    Router --> OSC
```

---

## 2. 已确认设计决策总表

| 编号 | 所属分期 | 决策项 | 已定结论 |
| --- | --- | --- | --- |
| **D1** | 全局前提 | 双入口完全对等 | 无论从 **Rex 终端**直接启动，还是从 **AskHuman（桌面 / iOS / IM）** 创建任务，均进入同一套父子会话树、Rex 布局与审批收敛体系 |
| **D2** | 全局前提 | 架构职责分层解耦 | **AskHuman 本体**只做终端无关的核心底座（一期 Items 1–4）；**Rex 窗格/浮动层调度 + 双向异构编排 Skill** 作为外层轻量 CLI + Lua 模块独立演进（二期 Items 5–6） |
| **D3** | 一期 (Item 1) | 父子会话树零适配挂载 | 子会话启动时注入单一环境变量 `ASKHUMAN_PARENT_SESSION_ID=<master_session_id>`；`AgentRecord` 新增 `parent_session_id: Option<String>`，桌面与移动端侧边栏将其折叠缩进挂载于父会话下，零各家抓屏适配逻辑 |
| **D4** | 一期 (Item 2) | Master 接管 Sub 的 `ask` 与 `whats_next` | 带 `parent_session_id` 的子会话调 `ask`（请示）与 `whats_next`（交卷）不弹人类，由 Daemon 路由给 Master 回复、打回返工（Sub 原地续跑）或批准结束；Master 已退出时自动降级弹给人类兜底 |
| **D5** | 一期 (Item 2) | 双层防死循环升级规则 | 不拍脑袋设单一小次数：① **`whats_next` 交卷连续打回上限 `3 轮`**（第 4 次未收敛带双方观点转交人类）；② **`ask` 途中请示查实质进展**（两次间有工具/代码进展则重置计数并设 12 轮总安全阀；**连续 `2 次` 无实质进展原地打转**或 Master 主动 Escalate 时立即转人类） |
| **D6** | 一期 (Item 2) | 离席 Away Mode 树级继承 | 由 **Master 唯一承接 Away 策略**：离席期间子会话请示及常规挑刺分歧均由 Master 按对齐原则自主做可逆裁决并记入交卷摘要，仅触及硬安全/范围红线时带 `escalate` 推手机 |
| **D7** | 一期 (Item 3) | 全 6 家 Agent 零浪费插话升级（人类 & Sub 共用） | 人类普通插话与 Sub 汇报统一升级为**不废当次 ToolCall 的无损优先通道**：Claude/Codex 走 `PostToolUse (additionalContext)`、Agy 走 `PreInvocation (injectSteps)`、Pi 走 `tool_result / sendUserMessage`、Cursor 因底层限制保留 `preToolUse + deny` 兜底、Grok 仅边界交互；空闲等活跃 Sub 时走 `Stop` Gate Hold 0 Token 唤醒 |
| **D8** | 一期 (Item 4) | `OSC 7501` 终端状态序列同步 | AskHuman 向会话关联终端 / `$REX_BLOCK` 补发标准 `OSC 7501` 状态：反映 Master 聚合子任务进度（如 `2/4 Subs`）与等待人类批复的 `blocked(question)` 状态；子窗格不抢顶层红灯。（真机实测 `agy` 1.5.28、Claude Code 2.1.341、Grok 1.0.106、Codex 0.176 在 Rex 里都已原生发出该协议，不需要为任何一家补亮 `working` / `done`。）|
| **D9** | 二期 (Item 5) | Rex 空间映射与原生 TUI 借用 | `1 Rex Session = 1 Project`，`1 Rex Tab = 1 任务大会话`；所有子 Agent 必须在**同一 Tab** 内直接运行**原生 CLI TUI**（零自研流式渲染器），人类平时只与主窗格对话 |
| **D10** | 二期 (Item 5) | 单 Tab 自适应混合排法 | **1~2 个子窗格**：`左 60% Master + 右 40% 分屏`（2 个时右列上下切分）；**≥3 个子窗格**：自动转入同 Tab 的 **Rex 扑克牌浮动层**（一卡一 Agent `70%×80%` `Floating Layer`，支持一键最小化隐藏与前后翻牌切换，开 5–10 个亦绝不压扁） |
| **D11** | 二期 (Item 5) | 子窗格受控权限与退场策略 | 启动 Sub 时赋予当前项目目录常规读写/测试权限 + 越界 Hook 拦截转结构化请示，防后台浮动卡死在无人看见的原生 `y/n`；Master 验收放行后**自动关闭子窗格**，异常报错或熔断时**保留现场窗格**排查 |
| **D12** | 二期 (Item 6) | 核心三强双向异构与自适应挑刺 | `Claude / Agy / Codex` 任意一方当 Master 均可互派 `Claude` 或 `Codex` Worker/Reviewer（严守不默认创建计费 Cursor 任务规则）；多文件或核心逻辑改完且测试跑绿后、调 `whats_next` 前**默认自动拉 1 个只读异构 Reviewer 初审一轮**（小修不跑，随时可手控开关） |
| **D13** | 排除 / 暂缓 | 明确不做与暂不纳入边界 | ① **砍掉** AskHuman 内置代码 Diff 行级批注 / A/B 并排 Diff UI；② **暂不包含**自动 APFS 热克隆 Git Worktree 与合入清理（Items 7–8） |

---

## 3. 一期规格：AskHuman 本体通用多 Agent 底座（Items 1–4）

### 3.1 Item 1：父子会话树挂载与折叠展示（`ASKHUMAN_PARENT_SESSION_ID`）

1. **环境变量契约**：
   - 新增标准环境变量 `ASKHUMAN_PARENT_SESSION_ID`（值为父会话在 AskHuman 中的 `session_id`，可选附带 `ASKHUMAN_SUB_ROLE=worker|reviewer` 与 `ASKHUMAN_SUB_LABEL=<短标签>`）。
   - 当子窗格内的原生 CLI（`claude`、`codex`、`agy`、`pi` 等）触发既有的 `SessionStart` / `TurnStart` / `Activity` / `Stop` Hook 或调用 `AskHuman` MCP/CLI 时，`report.rs` / `antigravity_hook.rs` / `pi` 采集该环境变量随 `ClientMsg::AgentEvent` 上报给 Daemon。
2. **注册表与树模型（`src-tauri/src/agents/registry.rs`）**：
   - `AgentRecord` 新增持久化字段：
     ```rust
     #[serde(default, skip_serializing_if = "Option::is_none")]
     pub parent_session_id: Option<String>,
     #[serde(default, skip_serializing_if = "Option::is_none")]
     pub sub_label: Option<String>,
     ```
   - 防环保护：沿 `parent_session_id` 向上回溯最多 `MAX_DEPTH = 16` 层（对齐现有 `daemon::runtime::antigravity_tree`），若检测到环或指向自身则忽略父指针按顶层会话处理。
   - 与现有 `antigravity_tree.rs` 的关系：Antigravity 原生进程内 `invoke_subagent` 继续由 `antigravity_tree` 从 transcript 自动折叠；跨进程 Rex 子窗格统一走显式 `ASKHUMAN_PARENT_SESSION_ID`，两者在 Daemon 聚合状态机中共享「存在未完结子节点时父回合未彻底终结」的门禁语义。
3. **Desktop 控制台与 iOS 端呈现（`Sidebar.vue` / `model.ts` / iOS `SessionPage`）**：
   - 顶层 `ProjectGroup.items` 默认仅平铺 `parent_session_id == None` 的主会话，主会话行附带紧凑聚合胶囊（例如 `↳ 2 运行中 · 1 已完成`），彻底避免 5 个子 Agent 刷屏污染项目列表。
   - 展开主会话即可查看缩进的子节点树（复用现成的 `StatusInd`、`currentTool` 步数与 Transcript 查看能力；在 macOS 上点击任一子节点直接复用 `focus_agent_terminal(sub.pid)` 穿透聚焦至对应的 Rex 分屏或唤起对应浮动层）。

---

### 3.2 Item 2：Master 接管 Sub 的 `ask` 与 `whats_next` 路由协议

当 Daemon 收到来自 `sub_session`（`parent_session_id = Some(master_id)`）的 `ask` 或 `whats_next` 请求时，不再直接向人类弹窗或推 IM/iOS，而是进入 **Daemon 父子信箱状态机（`SubMailbox`）**：

#### 1）请求拦截与路由分流
- **父会话存活检查**：若 `master_id` 在 `AgentRegistry` 中已处于 `Ended`（或找不到存活记录且超过宽限期），Daemon **立即优雅降级**，将该请求按普通顶层请求（标题注明 `[原主会话已结束 · 来自子任务 <label>]`）弹给人类处理，绝不悬空死锁。
- **途中请示（Sub 调用 `ask`）**：
  - Daemon 挂起 Sub 的 `ask` IPC 连接（Sub TUI 正常阻塞等待回复），构造一条结构化 `[SUB_AGENT_ASK]` 信封投递给 `master_id`，内含：`sub_id`、`sub_label`、问题正文、选项列表、附件路径，以及回复指令说明。
  - Master 通过轻量 CLI / MCP 动作（如 `AskHuman agents reply-sub <req_id> ...` 或结构化应答命令）提交答复后，Daemon 唤醒 Sub 的 `ask` 连接原样返回标准 `[selected_options]` / `[user_input]` 文本块。
- **完工交卷与多轮打回（Sub 调用 `whats_next`）**：
  - Sub 完成被委派任务后按既有协议调用 `whats_next(message="完成摘要...", files=[...])`。
  - Daemon 挂起 Sub 的 `whats_next` 连接，向 `master_id` 投递 `[SUB_AGENT_HANDOFF]` 信封。
  - Master 自行在本地运行 `git status` / `git diff` / 测试验证后，作出二选一裁决：
    1. **打回返工（Rework）**：向该 `req_id` 回复具体修改指令 $\rightarrow$ Sub 的 `whats_next` 收到新指令文本，**在同一个热上下文原生 TUI 中无缝开启下一轮修复**；
    2. **批准结束（Approve End）**：向该 `req_id` 发送批准结束信号 $\rightarrow$ Sub 的 `whats_next` 收到批准结束回执，输出 `[user_confirmed_end_turn]` 自然收尾退出（二期外层监听到正常退出后自动关闭子窗格）。

#### 2）双层防死循环熔断机制（Anti-Loop & Stall Escalation）
Daemon 在内存中为每个 `sub_session` 维护两个独立计数器：
1. **交卷打回计数器（`rework_rounds`）—— 硬上限 `3 轮`**：
   - 每次 Master 在 `whats_next` 处选择「打回返工」时 `+1`（若 Master 派发的是全新独立任务则显式重置）。
   - 当同一个子任务连续被打回满 **3 次** 后再次交卷或仍存在分歧（第 4 次交互）时，Daemon 拒绝继续内部打回，自动将**「主控历次打回意见 + 子 Agent 历次答复摘要」**打包升级为人类弹窗（标题标注 `[主从争议满 3 轮需裁决]`），由人类一锤定音后同时下发给主从双方。
2. **途中请示停滞检测器（`stall_asks`）—— 连续 `5 次` 无实质进展升级（不设总提问上限）**：
   - Daemon 记录上次 `ask` 时的会话进展水位（支持工具 Hook 的 Agent 使用内存 `ActivityTimeline` 序号，Antigravity 读取 `transcript_full.jsonl` 中的非 AskHuman `PLANNER_RESPONSE` 工具调用 `step_index`，遥测不可用时 fail-open 不误判）。
   - 若本次 `ask` 与上次 `ask` 之间**产生了实质工具进展**（或人类已介入答复、主 Agent `approve` 完工、通过 `adopt` 切换监督者），重置 `stall_asks = 0`（允许复杂大任务健康分步请示，不设总请示次数上限）。
   - 若**连续 `5 次` 重复 `ask` 之间均无任何实质工具动作**（即前 5 条由 Master 托管、第 6 条仍无工具进展，说明 Master 的回答未能帮 Sub 解锁阻塞），或 **Master 主动调用 `escalate-sub` 请求转交人类**，Daemon 立即将该 `ask` 原单（附 Master 补充背景）转交人类弹窗。

#### 3）离席托管（Away Mode）树级继承
- 子会话自身不独立配置 Away 开关，**统一查询根 `master_id` 的有效 Away 策略**（Global Away 或 Master Session Away）。
- 当 Master 处于 **Away** 状态时：
  - 子会话常规问题与挑刺意见一律由 Master 在内部按对齐协作原则做出可逆工程裁决，并将关键取舍记入最终交卷报告；
  - 即便触发上述「3 轮打回平局」熔断，若未触及不可逆高危操作、外部计费或明确范围红线，Daemon 亦向 Master 返回 Away 自主裁决指引，由 Master 拍板收敛；仅在 Master 严格自检确属不可逆边界阻塞时，才携带 `escalate` 理由穿透推送至手机。

---

### 3.3 Item 3：全 6 家支持 Agent 的「零 ToolCall 浪费」消息注入与休眠唤醒

将**「子 Agent 异步汇报投递」**与**「人类日常插话（Interject）」**统一升级为无损优先架构，彻底解决旧版一律走 `PreToolUse + deny` 导致「白白废掉当次正常工具调用 + 晚一整轮模型推理才收到消息」的问题。

#### 1）全 6 家 Agent 精确钩子与通道矩阵

| Agent 家族 | 回合进行中：**无损优先投递通道**（Sub 汇报 & 人类普通插话共用） | 人类打开输入框打字时（Composer Hold）或勾选「紧急刹停当前工具」 | Master 本地活干完、等待名下活跃 Sub 时（0 Token 休眠唤醒） |
| --- | --- | --- | --- |
| **1. Claude Code** | **`PostToolUse`** 退出码 `0` + stdout 输出 `{"hookSpecificOutput": {"hookEventName": "PostToolUse", "additionalContext": "<消息正文>"}}`（不设 `block`；当次工具 100% 正常执行不浪费，消息紧随工具输出进入下一步推理） | `PreToolUse` 保持 `composer_opened` Hold 刹车；打字提交后若为普通补充且当前工具安全则放行，在紧随的 `PostToolUse` 无损注入；仅显式「紧急刹停」返回 `permissionDecision: "deny"` | `Stop` Hook（`stop.rs`）：检测到名下仍有运行中 Sub 或未读 Sub 信箱时 Hold 挂起（不弹人类），Sub 来信即返回 `{"decision": "block", "reason": "<Sub消息>"}` 唤醒续轮 |
| **2. OpenAI Codex** | **`PostToolUse`** 退出码 `0` + `hookSpecificOutput.additionalContext`（与 Claude 同构，**0 工具浪费**；同时更新 `agent_lifecycle.rs` 赋予 `PostToolUse` 所需的超时与信任哈希） | 同上（`PreToolUse` 仅承担 Hold 刹车与显式紧急 `deny`） | `Stop` Hook Hold $\rightarrow$ 唤醒续轮（与 Claude 共用 `stop.rs` 通道） |
| **3. Antigravity (`agy`)** | **`PreInvocation`** 返回 `{"injectSteps": [{"userMessage": "..."}]}`（现有 `antigravity_hook.rs:316` 已在模型推理生成工具前注入，**天生 0 工具浪费**） | `PreInvocation` 原生支持 Hold 等待 `composer_opened` 后直接返回 `injectSteps` | 复用并扩展现有 `antigravity_tree.rs` 的 `StopGate` Hold 机制 |
| **4. Pi (`pi`)** | 升级受管扩展 `src-tauri/resources/integrations/pi/index.ts`：回合中优先在 `tool_result` 附加消息或使用 `pi.sendUserMessage` steering 送达，不再默认用 `tool_call` `{block: true}` 废除工具 | `tool_call` 承担 Hold 刹车；仅显式紧急打断时返回 `{block: true, reason}` | 既有 `agent_settled` (`__stop-hook`) + `startControlPolling` (`pi.sendUserMessage`) |
| **5. Cursor** | **保留 `preToolUse + deny`（`user_message` / `agent_message` 双写）兜底**：经查证 Cursor 的 `postToolUse` 对非 MCP 普通工具属 fire-and-forget，`additional_context` 仅写日志不进模型上下文，故 Cursor 单独维持 `preToolUse` 注入 | `preToolUse` Hold + `deny` | 既有 `stop` Hook Hold $\rightarrow$ `followup_message` |
| **6. Grok (`grok`)** | **无回合中注入能力**（维持 `report.rs:198` 既有边界：Grok Hook 不支持向模型上下文回注文本，仅在调用 `AskHuman` 工具或回合边界交互） | 不适用 | 仅在显式调用 `AskHuman` 处衔接 |

#### 2）防重复消费原子性不变式
- 同一会话的待投递队列（人类插话队列 + `SubMailbox` 待收队列）在 Daemon 内存中由同一把互斥锁保护：**任一消息仅被最先到达的消费点（`PostToolUse`、`PreInvocation` 或被唤醒的 `Stop` Gate）原子出队一次**；socket 写失败时原样推回队首（对齐现有 `InterjectStore::requeue_front`）。

---

### 3.4 Item 4：标准 `OSC 7501` 终端状态序列同步

利用 Mitchell Hashimoto 制定的开放终端状态标准 **`OSC 7501`**（Rex、Ghostty、Herdr、Zellij 等原生支持），打通 AskHuman 状态机与终端侧边栏优先级视图（Rex `Activity Mode`）：

1. **输出格式与编码约束**：
   ```text
   ESC ] 7501 ; state=<idle|working|blocked|done|error>[:kind=<permission|question|auth>][:progress=<0..100>][:app=<name>][:msg=<base64_utf8>] ESC \
   ```
   - `msg` 与 `title` 严格剥离一切控制字符（`\n`、`\r`、`\t`、`0x00..0x1F`、`0x7F..0x9F`）后做单行 UTF-8 Base64 编码，总序列长度控制在 `<= 4096` 字节以内，确保不被 Rex 协议解析器丢弃。
2. **发送策略与防冲突分工**：
   - **补齐无原生支持宿主**：针对不原生发射 `OSC 7501` 的 Agent，由 AskHuman Hook / Daemon 通过其外层关联控制 TTY（或当运行在 Rex 内时关联的 `$REX_BLOCK`）在 `TurnStart`/`Activity` 写 `state=working`，在 `TurnEnd` 写 `state=done`（失败时 `state=error`）。真机实测 `agy`、Claude Code、Grok、Codex 都原生发射，所以目前没有需要补齐的宿主，这条留给日后确认不发射的 Agent。
   - **AskHuman 等待态精准点亮**：当顶层主会话进入阻塞式 `AskHuman ask` 或需人工确认的 `whats_next`（且未被 Away 模式自动消化）时，写入 `state=blocked:kind=question:msg=<问题首行摘要Base64>`；一旦人类在 Mac 弹窗、iOS 或 IM 任一端完成作答，立即覆盖回 `state=working`。
   - **父子聚合与子窗格降噪**：当 Master 名下有活跃子会话时，Master 的 `msg` / `progress` 可展示聚合状态（如 `working` + `msg="2/4 Sub-agents running"`）；带 `ASKHUMAN_PARENT_SESSION_ID` 的子会话在等待 Master 回复期间**不向终端发射顶层 `state=blocked`**，防止子窗格假阳性挤占 Rex `Activity Mode (By Priority)` 榜首干扰人类视线。

---

## 4. 二期规格：Rex 外层编排 CLI、单 Tab 自适应布局与异构 Skill（Items 5–6）

> [!NOTE]
> 二期完全构建在一期 `AskHuman` 暴露的通用环境变量（`ASKHUMAN_PARENT_SESSION_ID`）与父子问答路由底座之上，代码归属于外层轻量编排 CLI（如 `rex-sub` / 演进后的脚本）+ `~/.config/rex/` Lua 模块 + 通用编排 Skill，不向 `AskHuman` Rust 内核耦合特定终端的布局几何策略。

### 4.1 Item 5：原生 TUI 子窗格调度 CLI 与单 Tab 自适应布局

1. **空间铁律**：
   - `1 Rex Session = 1 Project`（与 `projects.lua` 保持一致）；
   - `1 Rex Tab (Window) = 1 任务大会话`；某次大会话派出的全部子 Agent 窗格**严格限定在 Master 所在的同一个 `window_id` 内**，绝不新建顶层 Tab。
2. **原生 CLI TUI 启动与受控免框防卡死**：
   - 子窗格直接启动原生交互式 CLI（`claude`、`codex`、`agy`），传入初始自包含任务提示词，并自动注入：
     - `ASKHUMAN_PARENT_SESSION_ID=<master_session_id>`
     - `ASKHUMAN_SUB_LABEL=<任务短标签>`
   - **底层权限防后台静默死锁**：
     - 写模式 Worker 默认开启受控工作区写与常规测试权限（如 Codex 传入当前工作区写沙箱配置、Claude 传入项目范围受控 `--allowedTools` + `PermissionRequest` Hook 转发越界请求）；
     - 只读挑刺 Reviewer 默认以只读沙箱 / 只读工具白名单启动；
     - 严禁裸开无边界全局高危跳过，越界操作由 Hook 拦住转为被一期接管的结构化 `ask` 请示，确保最小化在后台的窗格绝不会卡死在无人看见的终端原生 `[y/n]` 提示上。
3. **单 Tab 自适应混合布局状态机**：
   - **当活跃子窗格数 `N ∈ {1, 2}` 时（主从伴飞分屏态）**：
     - Master 固定占据左侧 **60%** 宽度（`--focus=false` 创建右侧 **40%** 分屏，绝不抢走人类在 Master 的输入焦点）；
     - `N = 1`（如单 Worker 或「一写一挑刺」）时左右双栏对开；`N = 2` 时仅在右侧 40% 列内做垂直上下平分（`--split=below`），左侧 Master 宽度纹丝不动；随时可用 `rex zoom` 一键临时放大某格。
   - **当活跃子窗格数升至 `N >= 3` 时（扑克牌叠层浮动态，防「面条化」挤压）**：
     - 自动将现有右侧子窗格迁入（`session.float_block`）并在同 `window_id` 内创建叠放的 **Rex 浮动层（`session.new_layer`，统一 `bounds: [0.26, 0.08, 0.72, 0.84]`）**——**每个子 Agent 各自独占一张宽敞大尺寸浮动卡**，即使并发 5–10 个子 Agent，每一张卡片的列宽与行高也始终保持近乎全屏的原生 TUI 可读性。
     - 配套 `~/.config/rex/` Lua 快捷动作（并注册进 `Cmd+.` Quick Menu）：
       - **呼出 / 最小化收起全部子卡片**：调用 `session.set_layer_state` 在 `minimized`（后台全速跑，Master 恢复 100% 满屏无遮挡）与 `normal` 之间一键切换；
       - **上一张 / 下一张翻牌**：调用 `session.raise_layer` 在活跃子卡片 `1..N` 之间循环翻页并同步卡片标题 `[Card k/N · <label>]`。
4. **子窗格自动退场策略**：
   - 当 Master 在一期 `whats_next` 验收处返回**批准结束**且子 CLI 正常退出（exit `0`）时，调度器自动调用 `rex block close` 销毁该分屏/浮动层（全部子任务结束后 Master 自动回归 100% 满屏）。
   - 若子进程**非零异常退出、超时或触发 3 轮争议熔断**，保留该窗格不自动关闭（若在最小化浮动层中则标记异常提示），供人工现场查看终端上下文；正常关闭的子会话完整对话仍随时可在 AskHuman 树形子节点中回看。

---

### 4.2 Item 6：核心三强双向异构编排与自适应挑刺 Skill

将现有单向、纯暗箱进程的 `codex-lead` / `codex-worker` 演进为统一的双向原生 TUI 编排 Skill（同时安装供 `Claude Code`、`Antigravity`、`OpenAI Codex` 加载）：

1. **双向异构分工准则**：
   - 支持 **`Claude Code` $\leftrightarrow$ `Codex` $\leftrightarrow$ `Antigravity (agy)`** 任意一方担任当前大会话的 Master（人类随手开哪家 CLI 都能直接发号施令），严守全局「默认严禁自动创建计费 Cursor Agent 任务」红线。
   - 推荐异构配对倾向：
     - **当 `Claude / Agy` 担任 Master 时**：架构对齐、UI/UX、文档文案与最终 `git commit` 留在 Master；将重度后端/核心实现、独立模块并行改写或对抗性边界挑刺派给 **`Codex`** 子窗格。
     - **当 `Codex` 担任 Master 时**：底层系统实现与严谨验证留在 Master；可将前端界面打磨、产品文案/文档撰写或跳出局部思维的架构交叉评审派给 **`Claude`** 子窗格。
2. **派单铁律（继承 `codex-lead` 已验证经验）**：
   - **绝不委托「理解」**：子窗格看不到 Master 与人类的聊天历史；Master 必须编写自包含 Brief（明确目标、涉及文件路径、架构不变量、并发同目录编辑时的文件边界提醒，以及验证命令）。
   - **单回合并发扇出**：互不依赖的多个子任务在同一回合一次性并发拉起，不串行排队；30 秒能顺手改完的关键路径胶水代码/共享类型先由 Master 本地落盘，再扇出并行 Worker。
3. **交卷前「自适应异构一写一挑刺」流程**：
   - **触发条件（自适应默认 + 随时可手控）**：
     - 单文件几行微调、纯调研问答或用户显式声明「跳过挑刺」时：**不自动触发**，直接交卷；
     - 跨多文件改动、核心状态机/协议/安全边界修改，在本地编译与单测跑绿之后、Master 调用 `AskHuman whats_next` 找人类之前：**默认自动在同 Tab 右侧分屏拉起 1 个全新无锚定上下文的异构只读 Reviewer 子窗格**对着当前 `git diff` 挑刺一轮（用户亦可在任意时刻手动触发挑刺）。
   - **过滤与收敛纪律**：
     - 挑刺 Reviewer **严格只读**，严禁直接动手覆写代码；
     - Master 必须独立甄别 Reviewer 意见（尤其过滤掉过度防御性的静默 `try?`/吞错兜底或纯臆测的假想分支），只采纳有真实输入/状态支撑的缺陷修复，并在同一 Reviewer 子会话内确认；
     - 辩论严格受一期 `3 轮` 熔断约束，未达成一致立即总结双方证据交人类拍板。

---

## 5. 明确排除与暂不纳入项（Non-Goals & Deferred）

为保持系统克制、边界清晰，以下内容**明确排除或暂不纳入一期/二期计划**：

1. **不做 AskHuman 内置代码 Diff 逐行批注器与 A/B 并排 Diff 对比 UI（明确砍除）**
   - AskHuman 的核心定位是**轻量人机对齐与多渠道决策网关**，不是重造一个替代编辑器 / `lazygit` / GitHub PR 的图形 IDE。代码变更已在交卷前经过本地测试门禁与二期异构 Reviewer 分屏初审；常规文档/图片附件如需批注直接复用既有的 [`attachment-annotations.md`](attachment-annotations.md) 能力即可。
2. **暂不包含自动 APFS 热克隆 Git Worktree 编排与一键合入清理（Items 7–8 暂缓）**
   - 讨论中曾评估过借鉴 `Worktrunk (wt)` 利用 macOS APFS `cp -cR` 写时复制秒克隆 `node_modules` / `target/` 暖缓存、同步 `.env`、升级 `agent-fork` 做隔离代码赛马及收尾自动合入删树。
   - 鉴于其与「单任务大会话内的多 Agent 主从编排」正交，且自动合并/冲突处理容易引入额外状态复杂度，**现阶段暂不包含**；日常子 Agent 默认在当前工作树内按明确文件边界轻量并行，未来确有高频同仓多分支赛马痛点时再独立评估。

---

## 6. 未来重启实施时的建议切入顺序

由于当前计划短期先不推进编码，未来拾起本规格时建议按以下最小闭环顺序分步落地验证：

1. **Step 1（一期 · 零浪费注入先行）**：先在 `AskHuman` 落地 **3.3 全 6 家 Agent 零浪费插话升级**（`PostToolUse.additionalContext` + Pi 无损投递），哪怕不跑多 Agent，日常单会话的人类 Interject 也能立刻获得「不废当前工具、响应快一轮」的收益。
2. **Step 2（一期 · 父子树与路由接管）**：在 `AgentRegistry` 与 Daemon 落地 `ASKHUMAN_PARENT_SESSION_ID` 树挂载（**3.1**）、`SubMailbox` `ask`/`whats_next` 拦截与双层熔断 + Away 继承（**3.2**），以及 `OSC 7501` 状态同步（**3.4**），跑通 `./scripts/install.sh` 端到端验证。
3. **Step 3（二期 · Rex 单 Tab 布局与双向 Skill）**：编写外层子窗格启动 CLI 与 `~/.config/rex/` 扑克牌浮动层翻牌/收起 Lua 动作（**4.1**），最后更新跨三强双向编排与自适应挑刺 Skill（**4.2**）替换旧版暗箱 `codex-worker`。
