# 会话标题：同步与历史（Session Title Sync & History）

- 状态：**已定稿**（2026-12-11，三轮 AskHuman 对话对齐 D1–D10）；实现进度：P1a、P1b、P1c、P2 已合入 main，P3 已实现（见 §9 各阶段的「实现状态」和[Cursor 真机验证](../investigations/session-title-native-write.md#1-cursor-desktopagent-host)）
- **现行默认与位置说明（2026-12-31，合入 `82fd7126`）**：总开关 `sessionTitle.enabled` 已调整为**默认开启**（磁盘缺省时跟随版本默认值 `true`，`AskHuman config unset sessionTitle.enabled` 恢复跟随默认），设置入口位于 **设置 → Agents → 行为 → 会话标题**（[`AgentBehaviorPage.vue`](../../src/views/settings/pages/AgentBehaviorPage.vue)）。下文 D5 / §4 / §9 保留 2026-12-11 原始定稿记录。
- 分支：`feat/session-title-sync`（独立 Dev Worktree `../HumanInLoop-title-sync`）· 关联项目待办 #4
- 范围：把 dotfiles 的 `agent-title` 产品化为 AskHuman 的配套功能；新增「会话标题历史」
- 阅读顺序：§0 决策表 → §3 架构 → §6 标题历史 → §7 UI → §9 阶段与验收；其余按需

## 0. 已对齐的决策

| # | 主题 | 结论 |
|---|---|---|
| D1 | 阶段顺序 | P1 标题历史 → P2 命令搬迁与容器同步 → P3 逐宿主原生回写 |
| D2 | 命令入口 | `AskHuman agents title` 是唯一入口；dotfiles 的 `agent-title` **直接删除，不留 shim**（只有两台电脑在用，升级后同一步清理，见 §10） |
| D3 | 功能归属 | Rex / tmux / Zellij / OSC 2 容器同步、Antigravity 原生标题全部**搬进 AskHuman**；这是面向所有用户的产品功能，不再有「每人一个 Agent Title 封装」 |
| D4 | 策略归属 | AskHuman 托管协议里加「会话标题」一节（覆盖 Cursor / Claude / Codex / Grok / Pi / Antigravity / DeepSeek Harness，含 MCP 变体），取代 my-skills 的 `auto-session-title` |
| D5 | 默认状态 | 「允许 Agent 更新会话标题」暂时默认关闭。新装和缺少总开关的旧配置跟随版本默认值，已保存的开关继续有效。 |
| D6 | 设置结构 | 总开关 + 每个 Agent 一行能力行 + 两个同步范围子开关（终端标题 / Agent 原生界面）+ 独立的「记录会话标题历史」开关 |
| D7 | 原生回写 | 每个宿主 spike 通过 §5.2 的 4 条「有效性门槛」即落地，不再逐宿主二次确认；L1 也算有效；**不得为实测创建 Cursor 任务** |
| D8 | 历史范围 | 记录所有「有效展示标题」的变化（Agent 显式 / 你手动改名 / 宿主自动生成；不记首条提示词占位）；永久保留，全局 5 万事件上限；清空历史时一并清除；首次启动回填 |
| D9 | 入口 | 弹窗（方案 A：标题旁小按钮 + Agent 徽章卡片）、History 搜索（方案 A：精确到标题生效时段）、CLI、Agents Console、iOS；**IM 卡片不做** |
| D10 | 协议措辞 | 采用 §4.4 草案；长度提示保持「约 8–24 字」（理由见 §4.4） |

## 1. 目标与非目标

目标

1. Agent 调一条命令，当前会话的标题在所有能到达的地方一起更新：AskHuman 自己的界面、Agent 宿主的原生界面、外层终端容器。
2. AskHuman 记住每个会话**标题的变化轨迹**，让你能回答「那件事是在哪个会话里做的」。
3. 任何用户开箱即用，不需要自己写封装；不需要的用户一键关闭。

非目标

- 双向同步（在宿主里改名 → 回写终端标题）。你手动改名只影响 AskHuman 的显示与历史。
- 给 subagent 改名；给无法识别身份的调用者写 AskHuman 层（容器层仍可用）。
- IM 卡片里的标题历史；Console 侧栏的搜索。
- 其他 Mac 的会话（互联互通）的标题时间线：只显示对方快照标题。

## 2. 现状与证据

已有（不重做）

- `agent-title`（python）→ `AskHuman agents title`（`cli/agents_cmd.rs::title_cmd`）→ daemon `AgentEvent{event:"set-title"}`（`daemon/runtime/mod.rs::handle_set_session_title`）→ 显式标题库 `~/.askhuman/state/session-titles.json`（`agents/session_titles.rs`：30 天 / 200 条 / 单条 ≤200 字）+ 注册表 `AgentRecord.explicit_title` → `notify_session_title_changed` 推送到已打开的弹窗，另有 Agents Console / 托盘 / IM / iOS 刷新。
- 宿主里手动改名自动胜出：`baseline_native_title` + `manual_title_supersedes`。
- 容器层与 Antigravity：只在 dotfiles 脚本里（Rex `window rename` > tmux > Zellij > OSC 2 到最外层 TTY；Antigravity LS `UpdateConversation`，需要 `ANTIGRAVITY_LS_ADDRESS` / `ANTIGRAVITY_CSRF_TOKEN` / `ANTIGRAVITY_CONVERSATION_ID`）。

缺口

1. Cursor / Codex / Claude / Grok / Pi 的原生界面标题不会变；
2. 没有标题历史：只有请求历史里的「当时标题」快照（`history.jsonl` 的 `sessionTitle`）与 30 天 / 200 条的当前显式标题；
3. 「何时改名」的策略在用户私有规则里，Cursor 与 Pi 未覆盖。

证据（本机 `history.jsonl`，2026-12-07 → 12-11）：42 个会话中 17 个出现 ≥3 个不同标题；Antigravity · my-skills · `7ddd0667` 一个会话 33 个请求、**14 个标题**（12-08 19:41 → 12-10 09:04）。全部 124 个不同标题的长度：中位 22、p90 33 字。事件量约 30 条 / 天，一年 1–2 MB。

## 3. 总体架构

```text
Agent:  AskHuman agents title "<标题>"
          |
          |-- CLI 进程（有 env / TTY）
          |     (1) 容器层   Rex / tmux / Zellij / OSC 2            <- 从 dotfiles 搬进 Rust（P2）
          |     (2) Antigravity LS GetConversation → 按需 UpdateConversation（CLI / MCP 进程）
          |
          '-- IPC set-title --> daemon（有身份 / 注册表 / 各宿主 socket）
                (3) AskHuman 层  显式标题库 -> 弹窗/Console/托盘/IM/iOS 实时刷新        [已有]
                (4) 宿主原生层   Cursor / Codex / Pi / Claude / Grok ...（按能力分级）  [P3]
                (5) 标题事件漏斗 -> 标题历史库                                          [P1]
```

### 3.1 三个「标题域」与优先级

1. **宿主原生标题**：各 Agent 自己 UI / 存储里的名字。
2. **AskHuman 显式标题**：`agents title` 写入，AskHuman 各界面优先展示；宿主里**之后**发生的手动改名会胜出（last-writer-wins，`baseline_native_title`）。
3. **外层容器标题**：Rex 窗口 / tmux window / Zellij tab / 终端 tab。

AskHuman 界面的展示优先级不变：显式（或被手动改名取代）> 宿主已保存名 > 缓存 > 首条提示词占位。

### 3.2 命令行为

- `AskHuman agents title [--clear] [-v] [--] <标题>`。标题统一 sanitize：去控制字符（含 ESC / BEL）、去 bidi 控制符、合并空白、超过 64 个显示字符以「…」截断（`-v` 提示被截断）——这是真正的长度保险，提示词里的字数只是软提示。
- 总开关关闭：整个命令对所有调用者直接 `skipped: disabled`（不动任何层），避免残留的旧规则 / 旧会话继续改名。
- **CLI 进程**执行 (1)(2)，**daemon** 执行 (3)(4)(5)；各层并行、各自超时；**任何一层失败都不让命令失败（退出码恒 0，只有用法错误或读取配置遇权限/沙箱阻塞例外）**；`-v` 逐层打印 ✓ / – / ✗。
- 时延预算：总时限约 3 秒（容器层 3 秒、IPC 500 ms，Claude 设置标题时另留 1 秒核对手动名、原生层每个适配器 1.5 秒；超时者放弃并记日志，不重试）。
- `--clear` 只清 AskHuman 层显式标题（回落到宿主自己的标题），不还原已写进终端 / 宿主的标题。
- 无法识别调用者身份：(3)(4)(5) 跳过，(1)(2) 仍执行。
- 子代理 / delegated 调用沿用现有 `external_host::env_delegated_reason()` 跳过逻辑。

### 3.3 写回后的 baseline 一致性（必须）

宿主原生标题被我们写成新值后，它的原生标题 ≠ 旧 baseline，会被「手动改名胜出」逻辑误判成「你手动改名」，把显式标题自己清掉并把历史来源记成 manual。规则：

- 每次原生写回成功后，在显式标题条目里记录 `nativeSyncedTitle`（增量字段，`#[serde(default)]`，`VERSION` 仍为 1），并把 `baseline_native_title` 推进到我们刚写入的值；
- `manual_title_supersedes` 把「原生标题 == 显式标题」视为已同步，不是手动改名；
- 同一标题不重复写回（以 `nativeSyncedTitle` 判重）。

## 4. 开关、设置与协议（P2）

### 4.1 配置（`~/.askhuman/config.json`）

```json
"sessionTitle": {
  "enabled": true,
  "perAgent": { "cursor": true, "claude": true, "codex": true, "grok": true, "pi": true, "antigravity": true, "dsh": true },
  "syncTerminal": true,
  "syncNative": true,
  "recordHistory": true
}
```

- 上例是手动开启后的配置。缺少 `enabled` 时，使用当前版本的默认值（关闭）。保存其他偏好时保留缺省状态。显式设置 `true` 或 `false` 后，即使版本默认值变化也继续沿用，执行 `AskHuman config unset sessionTitle.enabled` 可恢复跟随默认值。关闭时生成的协议不含命名规则，MCP 新连接不提供命名工具，旧连接与 CLI 调用返回 `skipped: disabled`。
- `perAgent` 只控制该 Agent 的协议里是否带这一节（命令本身是否生效仍由 `enabled` 决定）。
- `syncTerminal` 控制 (1)；`syncNative` 控制 (2)(4)；(3) 永远随 `enabled`。
- `recordHistory` 只控制标题历史的**记录**（见 §6.5）；不影响命令。
- 通过 `AskHuman config set` / Settings 修改时，沿用 `cursor_desktop.suppress_background_completion_follow_up` 的做法：变化即重渲染受影响 Agent 的托管协议（Codex 的协议由 SessionStart hook 动态交付，下个会话生效；其余写文件的 Agent 立即重写其托管区块）。

### 4.2 设置页（沿用现有「能力行」样式）

- Settings → Agents 顶部：总开关「允许 Agent 更新会话标题」+ 两个子开关「同步到终端标题」「同步到 Agent 原生界面」+「记录会话标题历史」。
- 每个 Agent 卡片里一行 `AgentCapabilityRow`：开关、状态胶囊（已配置 / 未配置）、协议过期时出现「更新」；原生能力等级以说明文字如实标注（L2「原生：实时」/ L1「重开 / 下一条消息后可见」/ L0「不支持，仍同步 AskHuman 与终端标题」），等级以 P3 spike 结果为准。
- `AgentModeStatus`（Tauri → 前端）新增 `title: {supported, enabled, configured, outdated, nativeLevel}`。

### 4.3 MCP 工具

Grok 只能走 MCP（其 skill 禁止回退到 CLI），所以 `mcp/ask.rs` 新增工具 `set_session_title { title, clear?, codexResult? }`，通过现有 context binding 解析会话身份，内部等价于 `agents title`；delegated 调用中与其他工具一样隐藏。CLI 与 MCP 两种协议变体都渲染 §4.4。

### 4.4 协议段落草案（位置：`<mandatory_interaction_protocol>` 之外，与 todo 条目同级）

```text
- When the first concrete task of this conversation becomes clear, and again whenever I give you a new, independent task in the same conversation (including one returned by `AskHuman --whats-next`), name the conversation by running `AskHuman agents title "<title>"`. Do not rename for follow-ups, confirmations or tweaks of the current task. The title is a short, plain label of the task (about 8-24 characters, or 3-7 words) in the language I use, without paths, secrets, quotation marks or trailing punctuation. Never wait on it, retry it, or mention it in your replies; ignore any failure.
```

MCP 变体把命令换成调用 AskHuman MCP 的 `set_session_title` 工具。子代理跳过由协议开头已有的「subagent 不使用 AskHuman」覆盖。

关于「8–24 字要不要调」：**不需要**。本机 124 个标题中位 22、p90 33（≈36% 超过 24，最长的 58–81 字全是「首条提示词」占位而非 Agent 设置的标题），说明模型只是松散遵循；它也数不准字数。真正的保险是代码里的 64 字硬截断。保留「8–24」的价值在于 Rex / tmux 标签宽度有限，宁短勿长。

## 5. 容器层与宿主原生层

### 5.1 容器层（P2，CLI 进程，Rust 移植）

检测优先级与 dotfiles 版一致，**只命中第一个**：

1. Rex：`REX_BLOCK` 存在 → `rex --autostart=false window rename <标题>`（复用 `integrations::rex::resolve_binary()`，3 秒超时）；
2. tmux：`TMUX` + `TMUX_PANE` → `tmux rename-window -t <pane>`；
3. Zellij：`ZELLIJ` → `zellij action rename-tab`；
4. 其余：沿父进程链（≤16 层，`ps -o ppid=,tty=`）找最外层 TTY，写 OSC 2（`ESC ] 2 ; <标题> BEL`）。Windows 仅此一项、尽力而为。

风险：Claude / Codex 的 TUI 自己也会刷终端标题，OSC 2 可能被覆盖；Rex / tmux 改的是容器，不受影响（spike 验证，见 §5.3）。

Antigravity 在 CLI 或 MCP 进程中先用 `GetConversation` 读取当前名字（在解析出的全部回环地址间按需回退，兼容 IPv4-only 监听）。AskHuman 首次确认写入前，将 `annotations.title` 视为宿主初始自动标题并允许替换；一旦确认写入过，后续若读到与上次写入值不同的标题（或已标记手动保护），则保留该名称并停止自动命名；同名跳过写入。读写共用 2.5 秒。仅需要更新时 POST `/product.v1.ConversationService/UpdateConversation`，body `{"conversationId":…, "annotations":{"title":…}}`，头 `Connect-Protocol-Version: 1`、`x-antigravity-csrf-token`。

### 5.2 宿主原生层（P3，daemon）与有效性门槛

通道（P3 开工前先对各宿主 spike；通道本身不是承诺）：

| 宿主 | 通道 | 预期等级 | spike 要回答的问题 |
|---|---|---|---|
| Cursor Desktop 3.33+（Molten） | daemon.sock 的 `SetSessionTitle` RPC（`cursor_desktop::molten_rpc::call_json`，仓库已有同套 RPC） | L2? | 侧栏是否实时刷新；会不会被 Cursor 自动标题覆盖 |
| Cursor 旧版 / cursor-agent | 标题在私有 `state.vscdb` / `store.db` | L0 | 是否存在安全通道（默认放弃） |
| Codex | Desktop 内置 `set_thread_title`，CLI 和缺少工具时走独立 `thread/name/set` | Desktop L2，回退 L1 | 窗口实测与回传规则见[调查报告](../investigations/session-title-native-write.md#2-codex) |
| Claude Code | hook 输出 `sessionTitle`（二进制内确认存在字段与 `Hook sessionTitle applied` 日志；等效 `/rename`）；需启用 AskHuman 的 Claude 生命周期 hook；另一候选：向 transcript 追加 `custom-title` | L1（下一条提示词提交时生效） | 哪些 hook 事件接受该字段；追加 `custom-title` 的并发安全 |
| Grok CLI 统一版 | 所属进程的 `SetSessionTitle` | Unix L2 | 自动名可更新，手动名受保护，重启保持，见原生写入调查 §4 |
| Pi | 托管扩展通过已有的 `__agent-control` 通道接收标题，再调用 `pi.setSessionName()` | L2 | 实测窗口、底栏和恢复，保留 `/name` 设置的名字，见原生写入调查 §5 |
| Antigravity | LS `GetConversation` → 按需 `UpdateConversation` | L2 | 见原生写入调查 §6 |
| DeepSeek Harness（后加入的第 7 个家族） | 宿主链路下发 `title`，插件在宿主里调用 `sessionController.rename`（`docs/specs/deepseek-harness-integration.md` §6.11，D20） | L2 | 会话列表是否显示、重启后是否保留、是否被我们自己的「手动改名胜出」误判 |

各宿主 spike 的结论（门槛逐条、证据强度、没有验证的部分）写在 [`docs/investigations/session-title-native-write.md`](../investigations/session-title-native-write.md)；上表「预期等级」是开工前的假设，以那份结论为准。

**有效性门槛（D7）**：每个宿主 spike 满足以下 4 条即落地（放在 `syncNative` 之下），任何一条不满足就降级为 L0（仅 AskHuman + 终端标题）：

1. **可见**：宿主自己的界面（侧栏 / 会话列表 / TUI 提示框）确实显示新标题，并记录等级：L2 实时；L1 重开 / resume / 下一条消息后可见；
2. **持久**：宿主重启或 resume 后标题仍在；
3. **安全**：只走官方 / 协议级接口，或在宿主自己的格式里做原子追加，并在真实数据上实测并发写入不损坏；关闭同步后不留残留；
4. **不自扰**：不被我们自己的「手动改名胜出」逻辑误判（§3.3）；若被宿主自动标题覆盖，要测出来并写进文档。

### 5.3 spike 与测试的硬约束

- **不得为实测创建 Cursor 任务 / 会话**（`cursor-agent`、Cursor SDK、Desktop 新会话均不可）。Cursor 适配器的自动化测试一律对**假的 Molten daemon socket**；真机验证只对**一个已存在的会话**做 `SetSessionTitle`，且在当时向你确认选哪个会话。
- Codex / Claude / Grok / Pi 的 spike 同样只对已存在的会话操作，并记录改动前后的原值，验证后还原。
- 每个宿主的 spike 产出一页结论（可见 / 持久 / 安全 / 不自扰 + 等级），写进 `docs/investigations/`。

## 6. 标题历史（P1）

### 6.1 事件模型

`{ t: 毫秒, k: AgentKind, s: sessionId, title, src, p?: 项目路径 }`

- `src`：`agent`（显式设置）/ `manual`（用户在宿主里改名）/ `auto`（宿主自动生成）/ `backfill`（回填自 `history.jsonl`）。
- 只记「有效展示标题」的**变化**；**不记**首条提示词占位。
- 写入时丢弃与上一条完全相同的标题；读取 / 展示时把「同来源、间隔 ≤120 秒」的连续改写折叠为最后一次（防 Agent 抖动，也保证「时段」起点是最终标题的时间）。
- Codex 的首个原生名字默认记为自动。Codex、Claude Code 和 Grok 在展示时折叠开头相隔不超过 120 秒的自动名与 Agent 名，沿用自动名的开始时间、Agent 的名称与来源。保留原始记录，已确认的手动命名不参与折叠。旧版数据和来源修正见[调查报告](../investigations/session-title-native-write.md#2-codex)。
- 一个事件的「时段」= 从 `t` 到同会话下一个事件的 `t`（最后一个到现在）。

### 6.2 来源分类需要的小重构

`agents/title.rs::resolve_popup_title` 现在只返回字符串。新增 `resolve_popup_title_tiered`（原函数改为薄包装），额外返回命中的层级：

`ExplicitAgent` → `src=agent`；`ManualNative`（显式被手动改名取代 / 宿主已保存名 == `manual_native_title`）→ `manual`；`NativeSaved`（其余宿主已保存名）→ `auto`；`Cached` → 不新增事件；`FirstPrompt` / `Dev` → **不记**。

### 6.3 采集漏斗

新模块 `agents/title_history.rs`，唯一入口 `observe(kind, sid, title, src, project)`，对同一会话幂等；各调用点只负责传入，不各自判断重复：

- `registry.rs`：`set_explicit_title`（含 clear）、`reconcile_explicit_titles_with`（手动改名胜出）、`refresh_titles_with`（宿主标题刷新）、`annotate_desktop_manual`（Codex Desktop 流）、`load()`（启动时对已有记录做一次 observe）；
- 弹窗标题解析（GUI 宿主进程，`commands.rs::popup_agent_info` 一带）与 `history::snapshot_session_title`：作为补充观察点（覆盖不在注册表里的会话）。

`recordHistory=false` 时 `observe` 为空操作。

### 6.4 存储

`~/.askhuman/state/session-title-history.jsonl`：append-only，每行一个事件，首行写 `{"header":{"version":1}}`。读取容忍坏行。写入与压缩持 `crate::file_lock::FileLock::exclusive(...)`（与 `history.rs` 同一约定）；任何进程可追加（daemon 与 GUI 宿主进程）。

- 读：GUI / CLI 直接读文件，带 `FileStamp` stat 缓存（同 `session_titles::current_stamp`），无需新增 IPC，**不 bump `PROTOCOL_VERSION`**。
- 压缩：文件 >4 MB 或事件 >6 万时原子重写：全局上限 5 万事件，淘汰「最久未活动」的会话；每会话最多 200 条（保留第一条 + 最新 199 条）。
- 清除：`history::clear_all()` 同步清标题历史；设置里提供单独「清除标题历史」。逐条删除请求历史**不**影响标题历史。
- 权限与位置同 `session-titles.json`（`0600`，`state_dir()`）。

### 6.5 回填

首次启动（文件不存在）扫描 `history.jsonl`：按会话取 `sessionTitle` 的相邻变化，以条目时间为 `t`、`src=backfill`；再叠加当前显式标题库里仍有效的条目。回填幂等（版本头里记 `backfilledAt`）。

### 6.6 读取接口

- Rust：`title_history::{timeline(kind,sid), periods(kind,sid), periods_for(sessions), find(query, limit)}`；
- Tauri：`session_title_timeline(agentKind, sessionId)`（弹窗 / Console）、`resolve_history_title_timelines(requests)`（History，请求形状同 `resolve_history_session_titles`，一批最多同样的条数，没有记录的会话不出现在结果里）。不再另设结果缓存：标题历史文件按 mtime / 长度 / inode 戳缓存解析结果，文件没变就不重新解析，也就没有失效策略可言；
- CLI：直接读文件；
- iOS：`history.session` 响应增加可选 `titleHistory`（§7.5）。

## 7. UI 与入口

视觉规范：**不使用 emoji**，所有图标用项目现有的 SVG 线性风格（16px 视口、1.4–1.5 描边、圆角端点）；弹出层用现有 `--surface-overlay` / `--border` 变量与 `source-info-card` 的阴影与圆角。已定稿的静态视觉稿见 [`session-title-sync-ui-mock.html`](session-title-sync-ui-mock.html)（①弹窗下拉与徽章卡片 ②History 搜索 ③Agents Console 与 iOS ④设置；其中设置一节属 P2）。

### 7.1 共用组件 `SessionTitleTimeline.vue`

一行 = 圆点（当前高亮、竖线连接）+ 标题 + 次行「开始时间 · 来源标签（Agent / 你改的 / 自动）· 该时段请求数」；悬浮出现两个动作：复制标题、「在 History 中查看该时段的请求」。默认列最近 6 条，底部「查看全部 N 个标题」。弹窗、徽章卡片、Console 共用。

### 7.2 弹窗（方案 A）

- macOS 标题条：标题右侧一个小按钮「历史图标 + N + 下箭头」（仅 N ≥ 2 时出现）；**只有按钮不可拖动**，标题条其余仍是拖动区域（`PopupNavbar.vue` 的 `.session-strip` 目前是 `pointer-events:none` 纯展示，需要为按钮单独放开）。
- 所有平台：`SourcePopover.vue` 的 Agent 徽章悬浮卡片在会话 ID 与模型之间加「标题历史 · N 个」一节（Windows / Linux 的唯一入口，因为原生标题栏放不了下拉）。常驻窗口里这张卡就是点开顶部会话 chip 看到的会话详情，chip 本身不画历史按钮。标题历史与卡片里的会话事实（模型、上下文）各自读取、各自显示：事实读不到（请求已不在、Agent 读不出）或读得慢，都不影响历史出现。
- 数据：`session_title_timeline`；卡片已有的「2 秒内不重复拉取」策略沿用。

### 7.3 History 窗口（搜索方案 A：精确到标题生效时段）

- `haystackOf(entry)` 增加「该条目时间点生效的标题」（由时间线按 `entry.timestamp` 取得），现有的快照标题与当前标题照旧；因此没有快照的老条目也能按当时标题命中。
- 命中**仅来自非当前标题**时，条目第二行显示「曾用名」徽标 + 命中的那个标题。
- 每个因曾用名命中的会话，在结果末尾给一行：「该会话另有 N 个请求属于其他标题时段（当前标题：…）· 查看整个会话」（点击把范围设为该会话）。
- 只有标题事件、没有任何请求的会话（例如从没问过 AskHuman 的会话），以「会话行」出现在结果底部：Agent · 项目 · 短 ID · 命中的曾用名 · 最近活动。
- 深链「查看该时段的请求」= 把范围设为该会话并带上 `(fromMs, toMs)`，显示一个可移除的「时段」条件标签（复用现有附件筛选 chips 的呈现）。
- 范围菜单里的会话行 tooltip 追加「曾用名 N 个」。
- 其他 Mac 的条目（互联互通）只有快照标题，不参与时间线匹配。

### 7.4 Agents Console

会话详情头部（`AgentsView.vue` 的 `dt-title-row`）标题旁放同样的「历史图标 + N + 下箭头」按钮，点开 `SessionTitleTimeline`。侧栏会话行不变，不加搜索。

### 7.5 iOS（P1c，最后一刀）

- 线协议：`history.session` 响应增加可选 `titleHistory: [{t, title, src}]`（上限 50 条 / 每条 ≤120 字；旧手机忽略、旧 Mac 不发），`ios/Fixtures/wire-v1/messages.json` 同步；
- 手机端：`SessionInfoSheet` 增加「标题历史」一节；手机 History 搜索对**已缓存过时间线的会话**匹配曾用名（手机并不持有全部 Mac 历史，所以只覆盖打开过的会话）；
- 需要一次 TestFlight 发版（走 `ios-testflight` 流程）。

### 7.6 CLI

- `AskHuman agents title --history`：当前会话的时间线（需要能识别身份）；
- `AskHuman agents find <关键词…>`：跨会话搜索所有历史标题，输出 Agent / 短 ID / 项目 / 最近活动 / 命中的标题（含起始时间与请求数）/ 现在的标题 / 恢复命令（仅对已验证语法的宿主：`claude --resume <id>`、`codex resume <id>`、`grok --resume <id>`；其余只显示 ID）；
- 两者都支持 `--json`；读文件，不依赖 daemon。

## 8. 提示词、帮助文本与文档

- `prompts.rs`：新增 `session_title_rule(agent, variant, program)`，经 `cli_reference_for` / `mcp_reference_for` 注入（与 `cursor_bg_protocol_rule` 同构）；`enabled=false` 或该 Agent 关闭时返回空串。
- `--agent-help` / `agents help` 写明命令、开关与 `skipped: disabled`。
- 新增 i18n 文案（`src/i18n/{en,zh}.ts` 及 `.popup` / `.secondary` 分文件）；发版时补 release note。
- 用户文档：P2 更新 `docs/wiki/settings.md` / `settings.en.md`（新开关与同步范围）；P1c 更新 `ios-usage` 双语页（标题历史）。
- 本规格落地后迁入 `docs/specs/session-title-sync.md`。

## 9. 阶段与验收

### P1a 存储 + 漏斗 + 回填 + CLI（先落地，数据立刻开始积累）

- `agents/title_history.rs`、`resolve_popup_title_tiered`、`registry.rs` 采集点、回填、压缩、`history::clear_all` 联动、`recordHistory` 开关；
- Tauri：`session_title_timeline`、`resolve_history_title_timelines`（+ 前端 `ipc.ts` / `types.ts`，过 Tauri command parity 检查）；
- CLI：`agents title --history`、`agents find`。
- 验收：本机 `history.jsonl` 回填后，`agents find hopper` 能列出 `7ddd0667` 会话并给出「落地 mcpx 托管 Hopper…（12-08 23:51 起，2 个请求）」；连续两次设置同一标题只产生一条事件；手动改名 / 清除 / 宿主刷新各产生正确 `src`；首条提示词占位不入库；压缩后事件数与保留规则符合 §6.4。

### P1b 桌面 UI

- `SessionTitleTimeline.vue`、`PopupNavbar.vue`（按钮）、`SourcePopover.vue`（卡片一节）、`AgentsView.vue`（详情头部）、`HistoryView.vue` + 纯函数模块 `history/titleMatch.ts`（时段匹配、曾用名徽标、会话行、时段 chip）。
- 验收：Dev Instance 里对真实数据走一遍：弹窗下拉 / 卡片 / Console / History 搜索 hopper 命中 2 个请求且带「曾用名」徽标、底部提示另有 31 个请求；Windows / Linux 走卡片路径；`pnpm test` 通过；macOS 标题条按钮不影响拖动窗口。
- 实现状态：已完成。额外新增两个 Tauri 命令：`search_session_titles`（History 的「会话行」，查询词在全部历史标题里找会话）与 `open_history_session`（带 `fromMs / toMs` 的时段深链，对应 `HistoryOpenTarget::Agent` 的两个可选字段）。视觉验证用 `src/prototype/title-history.html` + `scripts/development/title-history-shots.mjs`（mockIPC + 无头 Chrome，明暗 × 中英）。

### P1c iOS

- 线协议可选字段 + Mac 侧填充 + Swift 解码 / 展示 / 搜索 + 夹具；验收：旧手机连新 Mac、新手机连旧 Mac 均不报错；`SessionInfoSheet` 显示时间线。
- 实现状态：已完成。没有加 Caps 位：响应里的 `titleHistory` 本身就是协商（旧手机的解码器忽略未知字段，旧 Mac 不发），所以两个方向都不报错。手机只想要标题时用游标 `beforeMs: 1`（低于任何一次问答）请求一页空问答，这一页照样带 `titleHistory`；标题不受「回复历史」开关影响。Mac 端 `ios/history_view.rs::title_changes` 只在会话有至少两个标题时发，旧到新，最近 50 个，每个截到 120 字（与请求上的会话标题同一套清理）。手机把每个会话的时间线存进 `title-timelines.json`（最多 300 个会话、90 天，随「清除历史」和解除配对清掉），`SessionInfoSheet` 的「标题历史」一节与手机 History 搜索（「曾用名：…」）都读这份缓存。线协议夹具 `ios/Fixtures/wire-v1/messages.json` 增加 titles-only 请求与带标题的响应。

### P2 命令搬迁与容器同步

- `agents title` 编排器（§3.2）、容器层与 Antigravity 的 Rust 移植、配置 / 设置 UI / `AgentModeStatus`、协议段落与 MCP 工具、`skipped: disabled` 语义、`--agent-help`、cutover（§10）。
- 验收：在 Rex / tmux / Zellij / 普通终端 / Antigravity 里各跑一次，标题同步；总开关关闭后命令 `skipped: disabled` 且协议里无该节；切换开关后各 Agent 协议被正确重渲染；Windows 仅 OSC 2 不报错。
- 实现状态：已完成，与上文有以下落差（均不改变已定决策）：
  - 编排器与各层在 `agents/title_sync.rs`，CLI 与 MCP 共用：终端层（Rex → tmux → Zellij → OSC 2，首个命中即止，命中后失败也不再落到下一个）、Antigravity 层（只连回环地址，token 不出本机；MCP 调用必须绑定到环境里的那个会话才走这一层）、AskHuman 层（daemon IPC，MCP 里放进 `spawn_blocking`）；终端与会话命名并发。Antigravity 核对原生结果后才向 daemon 发布。Rex / tmux / Zellij 的命令都带 `--`，以 `-` 开头的标题仍是标题。标题进入任何一层之前统一清洗并截到 64 字，去掉控制字符与双向标记。
  - 命令增加 `--dry-run`（只打印每层会做什么，永不动真实终端与宿主；沿用 `agent-title` 的同名选项）与 `-v`（每层一行 `✓ / – / ✗`）；除用法错误外退出码恒为 0。`--clear` 只触达 AskHuman 层。
  - MCP 工具 `set_session_title { title, clear?, codexResult? }` 已加入工具目录、Grok 侧信道绑定、Claude / Cursor 的 hook 绑定与权限白名单；总开关关闭时 MCP 服务把该工具撤掉。Codex / Claude 的权限白名单同时放行 `agents title`（`--history` / `--clear` / `--dry-run` / `-v` 与 `--` 之后的字面标题），否则每次命名都会弹权限确认。
  - 设置：`AppConfig.sessionTitle`（总开关、`perAgent`、`syncTerminal`、`syncNative`、`recordHistory`，总开关默认关闭，其余偏好默认开启）；Agents 页新增「会话标题」一组（含「清除标题历史」），各 Agent 页在已接入时多一行「会话标题规则」。保存走 `save_session_title_settings`，只重渲染规则真正变化的 Agent，并返回逐 Agent 的结果（失败可重试）；`AskHuman config set/unset sessionTitle.*` 同样重渲染。没有新增 `AgentModeStatus.title`：行状态由配置 + 现有 `ruleNeedsUpdate` 得出，原生等级标注（L0 / L1 / L2）随 P3 各宿主结论一起加，见下文 `AgentModeStatus.titleNative`。
  - 升级不会静默改写 Agent 规则文件。在设置中手动切换总开关时刷新已接入的 Agent。升级前的旧规则可通过「更新」或 `AskHuman agents update` 刷新。

### P3 逐宿主原生回写

- 每个宿主：spike（§5.2 / §5.3）→ 结论文档 → 适配器 + 对假服务的自动化测试 → 设置里标注 L1 / L2；`nativeSyncedTitle` + baseline 推进（§3.3）。
- 验收：通过门槛的宿主在真实会话上可见、持久、不自扰；未通过的宿主明确降级 L0 且设置里如实标注。
- 实现状态：已完成，与上文有以下落差（均不改变已定决策）：
  - 等级表是 `agents/native_title.rs::level`。Cursor / Antigravity / Codex Desktop / DeepSeek Harness / Grok CLI 统一版（Unix） / Pi（已启用扩展控制通道）为 L2，Codex CLI / Claude 为 L1。Cursor 与 Grok 使用各自的宿主，找不到会话所属宿主时跳过。
  - 触发在 daemon：`handle_set_session_title` 存好显式标题后，如果总开关与「在 Agent 自身界面里显示标题」开启、该 Agent 有 daemon 可用的通道、`nativeSyncedTitle` 还不是这个标题，就在回复之外起一个任务调用 `Writer`（生产是 `SystemWriter`，测试是 `Recording`，所以 daemon 测试从不碰真实宿主）；命令不等待，回复多一个后缀「(native write started)」。Antigravity 的原生写入仍在命令进程里（令牌只在 Agent 的环境里）。
  - 写入完成时，只有 `Written` 才记 `nativeSyncedTitle` 并把登记表的基线推进到该标题。`Queued`（Claude 的 outbox）、`Skipped`、`Failed` 只写 daemon 日志。Claude 后续命名时可以从转录确认上次已生效的标题，并在新标题排队期间保留这份依据。§3.3 的 `manual_title_supersedes` 增加一条：宿主里的名字等于显式标题就是已同步，不是你手动改名。
  - Cursor：对持有该会话的 agent host 调 `SetSessionTitle`（1.5 秒）；持有者按「`sessions/<id>/meta.json` 在哪个 host 的目录里」确定，不向猜测的 host 写。Codex Desktop 先交给当前 Agent 的内置工具，核对结果后才发布。CLI 和缺少工具时使用独立 `codex app-server` 的 `thread/name/set`（12 秒预算，进程在 stdin 关闭后退出）。Claude：标题先入 outbox（`~/.askhuman/state/native-title-outbox/`，24 小时过期），由生命周期 hook 在下一次 `UserPromptSubmit` 或 `SessionStart` 时输出 `hookSpecificOutput.sessionTitle`（实测只有这两个事件应用该字段，`PreToolUse` / `PostToolUse` / `Stop` 不应用，所以一个不结束的长回合里 Claude 自己的界面不会实时变）；入队前检查 `custom-title`。若与上次显式标题和已确认写入的标题都不符，保留手动名，撤掉等待中的标题并让 Agent 停止命名。取出时若已经同名、队列项已失效、你手动改过名或开关已关，则丢弃。`--clear` 撤回等待中的标题。
  - 设置：`AgentModeStatus.titleNative`（`live | later | none`）；各 Agent 页「会话标题规则」一行下面按等级写明何时显示，Claude 在没装生命周期追踪时提示标题只在 AskHuman 和终端里显示。
  - `agents title --dry-run` 的终端层现在打印与真实运行完全相同的命令行（含 `--autostart=false` 与 `--`，按 shell 规则引号）。

## 10. 两台 Mac 的旧规则和脚本清理

2026-12-12 已完成。Mac mini 和 Mac Studio 都从源码安装了含 P2 的 AskHuman，沿用各自的集成模式。本次没有发布新正式版。源码构建仍显示 `v0.20.1`，单看版本号无法判断是否支持新命令。

1. 两台都先更新已接入的 Agent。用 `AskHuman agents mode <agent>` 核对模式和更新状态，在隔离会话实测 `AskHuman agents title -v -- "<标题>"`。核对 CLI 规则中的 `agents title`、MCP 规则中的 `set_session_title` 和 Codex 的 SessionStart 输出。已有会话可能保留启动时的旧指令。
2. 从 my-skills 删除 `rules/global/auto-session-title.md`（`ce5edcb`）。两台分别运行 `skills-sync link --global`，确认 Codex 全局规则、Claude Code 和 Antigravity 规则里已没有旧命令。省略 `--global` 只会处理当前项目。
3. 从 dotfiles 删除 `private_dot_local/private_bin/executable_agent-title` 和 README 的「跨环境会话标题工具」条目（`b0af10b`）。只删源文件再运行 `chezmoi apply` 会留下已安装的副本。两台都将 `~/.local/bin/agent-title` 与删除前的原件逐字节比对，一致后移除。确认 `command -v agent-title` 无结果，`skills-sync link --global --dry-run` 无待处理变更。

未接入 AskHuman 的 Agent 不再从全局规则获得自动命名。Mac mini 的 Claude Code 和两台的 Pi 都保持未集成。

## 11. 测试与验证

- 逻辑改动后 `./scripts/install.sh`，用新安装的二进制验证；直接 `cargo test` / `cargo clippy` / `xcodebuild` 前先跑 `node scripts/machine-health.mjs`，退出码 2 要报告给你。
- 重新执行测试二进制并改 `HOME` 的测试，必须把 `ASKHUMAN_RESOLVED_TARGET_V1` 设为隔离 target（`development::testkit::isolated_target_json`）；会删除 home 内容的测试先调 `onboarding::testutil::throwaway_home()`。
- 单测：sanitize（ESC / BEL / bidi / 截断）、观察幂等与折叠、来源分类、压缩保留规则、回填、`FileStamp` 缓存失效、`manual_title_supersedes` 在 `nativeSyncedTitle` 下的行为、协议渲染（开 / 关 / 每 Agent / CLI / MCP）、MCP 工具。
- 容器层：PATH 里放假的 `rex` / `tmux` / `zellij` 可执行文件，断言参数；OSC 2 对伪 TTY。
- 原生层：假的 Molten socket、假的 codex app-server（沿用 `codex_desktop` 现有 trace 夹具）、假的 Antigravity LS HTTP 服务；**不创建任何 Cursor 任务**。
- 前端：vitest（时间线组件、标题条按钮不吞拖动、卡片一节、`titleMatch.ts`）；iOS：包测试 + 夹具。
- UI 验收走 Dev Instance（`AskHuman dev --help`、`node scripts/dev.mjs --help`）。

## 12. 风险与缓解

| 风险 | 缓解 |
|---|---|
| Agent 反复改名造成历史噪音 | 提示词只在任务切换时改名；写入去重；展示折叠 ≤120 秒的连续改写 |
| 宿主自动标题覆盖我们写入的标题 | spike 必测；覆盖后 AskHuman 层仍以显式标题为准；文档如实标注 |
| TUI 刷新终端标题覆盖 OSC 2 | Rex / tmux / Zellij 优先；OSC 2 视为尽力而为 |
| 终端转义注入 | 统一 sanitize 后再写任何 TTY |
| 写回被误判为手动改名 | §3.3 的 baseline 推进 + `nativeSyncedTitle` |
| 老版本已把默认开启写进配置 | 已写入的值与用户主动选择无法区分，升级时保留。用户可以手动关闭或重置。 |
| 多进程并发追加 / 压缩 | `FileLock` + 原子重写；读取容忍坏行；重复事件在读取时折叠 |
| 标题历史含敏感信息 | 仅本机，`0600`；`recordHistory` 可关；清空历史联动；iOS 只传有限条数 |
| 第一次升级后协议刷新失败 | 沿用现有「更新」按钮与状态胶囊；失败不影响命令本身 |

## 13. 仍然开放（实现时再定，不阻塞开工）

- History「时段」chip 与深链的具体参数形态；
- `agents find` 的排序与分页、`--since`；
- Pi / Cursor / Antigravity 的恢复命令语法在验证后再加入（Grok 与 Claude 一样用 `--resume <id>`，与 `integrations/agent_launch.rs` 一致）；
- Console 是否将来需要会话搜索（当前不做）。
