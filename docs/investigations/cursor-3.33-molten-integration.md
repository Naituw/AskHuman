# 调查报告：Cursor 3.33.23（Molten / `agent-host-daemon`）集成失效与 B 线防护调研

> 调查日期：2026-12-08
> 宿主环境：macOS (`darwin-arm64`) · Cursor `3.33.23`（commit `2e11a4762cfadb754c867325465bb36973a214ed`，buildDate `2026-12-04T06:34:24.000Z`）· AskHuman `v0.20.0`
> 调查方式：本机真实会话/日志取证 + Cursor 安装包只读静态分析（未执行任何 Cursor Agent 任务，未绕过任何安全机制）

> **2026-12-15 更新（Cursor 3.34.8，离线验证）**。下文 §3.3–3.6 关于无法阻止唤醒的结论需要区分消息来源。Cursor 界面没有全局开关，但 AskHuman 自己调用 Molten 的 `SendMessage` 时可以设置 §3.3 提到的 `turnOptions.singleTurn`。开启会话防护后，AskHuman 新建任务和追发消息都传 `true`，关闭时省略该字段。宿主在安排新回合前过滤后台 Shell 完成通知，保留子 Agent 通知和 Stop 钩子的继续消息，同时停用 `/goal` 自动续跑。在 Cursor 输入框直接发起下一轮时，界面会重新生成参数，原有命令接管和结束后拦截仍有必要。

> **手动发送的补充防护（2026-12-15）**。离线回放 Cursor 3.34.8、3.34.14 和 3.34.23 的宿主逻辑，确认正常结束回合时，宿主不会等待 Stop 钩子返回便开始下一轮。在兼容的本地宿主上，AskHuman 通过 `WatchSessions` 接收队列变化。只有非空队列发生变化且会话归属当前桌面客户端时，才调用 `ListQueuedTurns`。仅对所有条目均为 `SHELL` 和 `TASK_FINISHED` 的完成通知按 ID 调用 `CancelQueuedTurn`。用户消息、混合通知、进度和子 Agent 均保留。若会话空闲时才收到完成通知或撤销前已经开始执行，仍可能产生额外请求。实现和本地模拟服务测试见 [queue.rs](../../src-tauri/src/cursor_desktop/molten_rpc/queue.rs) 和 [tests.rs](../../src-tauri/src/cursor_desktop/molten_rpc/queue/tests.rs)。

> **回合结束时的静默停止（2026-12-15，离线验证）**。开启同一个防护开关时，只有 `GetDaemonInfo` 声明 `agent_host_abort_without_wakeup.v1` 的本地桌面宿主才启用这一步。`WatchTurns` 按桌面客户端标识订阅。必须在本次监听中收到同一会话、同一回合的开始和正常完成事件。AskHuman 根据 `SendMessage` 的回执跳过已设置 `singleTurn` 的回合。中途接入、失败、中断、已开始下一轮或会话归属不明时均跳过。
>
> 先读一次 `WatchSessionBackgroundWork` 快照。只有全部工作都是可停止的运行中 Shell，且都在本轮结束前已开始，才用 `ListSessions` 复核会话仍然空闲、正常结束、没有排队消息且不是子会话。此时仅调用一次 `AbortAllBackgroundWork`，限定当前会话、`SHELL`、`RUNNING` 和 `suppressWakeups=true`。**这会停止尚未完成的原生后台构建**。不影响 AskHuman 托管的 `__bg` 作业。接口不支持按回合原子判断，最后一次检查与停止之间仍有竞态，已经发出的模型请求无法撤回。能力缺失时保留队列监听并显示部分防护，不发送普通终止信号。旧窗口和终端 CLI 继续走各自的路径。实现和边界测试见 [quiet.rs](../../src-tauri/src/cursor_desktop/molten_rpc/queue/quiet.rs)。

---

## 1. 现象与时间线复盘

2026-12-08 当天本机两次 Cursor 会话的对照，精确锁定了故障分界点：

| 时间（UTC+8） | 会话 / 事件 | 观察到的事实 |
| --- | --- | --- |
| `09:42:02` | `c3b16238`（WecodeForXcode，升级前 Cursor `3.32.24`）开始 | `daemon.log` 首次记录 `Cursor Desktop attachment: Cursor does not allow temporary Inspector attachment`；此时旧版 `state.vscdb` 与 `~/.cursor/projects/` 仍正常写入，标题为 `Hello`，transcript 可读 |
| `11:01:12` | `c3b16238` 结束本轮 | 用户在 `whats_next` 选「结束本轮」，Agent 末行输出 `[user_confirmed_end_turn]`，Stop hook 正常识别并静默放行 |
| `11:02:21` | **`c3b16238` 被早先 7.1 秒命令残留的 `post_turn` 唤醒多扣一轮** | 核查 `terminals/287415.txt` 原件证实：10:46:45 启动的包装命令传了 `block_until_ms: 5000`，实际在 `10:46:52`（仅 `7.129s`）即退出，但因超出 `5.0s` 阈值 `2.1s`，在第 5 秒被 Cursor 自动 `adopt()` 转入 `backgroundShellManager`，7.1s 退出时同步在 `daemon.cjs:16552` 排入了一条 `post_turn` 唤醒轮次；该唤醒在队列中潜伏 15 分钟，待 11:01:22 主轮次一结束立即触发 `turns:added:1->2` 新轮次（注入 `Briefly inform the user about the task result...`）并再次调用 `AskHuman` |
| `11:03:15` | **Cursor 升级至 `3.33.23` 并启动 Molten** | `~/Library/Application Support/Cursor/molten/logs/molten.log` 首条日志；`11:03:18` 启动 `agent-host-daemon`（进程名 `grok-agents`），数据目录落在 `~/.grok/agent-host-daemon/` |
| `11:09:31` | `c9411bf6`（DemoLint，Molten 原生会话 `origin: "host-native"`）开始 | 之后全部 8 次 AskHuman 卡片标题均为 `null`（显示「未命名」）；`agents.json` 中无 `transcriptPath`；`session-info` 中 `model: null` |
| `13:27:55` | `c9411bf6` 离开汇报保存 | AskHuman 返回 `[cursor_away_report_saved]` 预授权回执，要求末行附 `[user_confirmed_end_turn]` 结束 |
| `13:28:02` | `c9411bf6` 结束回合，触发 `stop` hook | Agent 实际已输出末行 `[user_confirmed_end_turn]`（完整写入 `~/.grok/agent-host-daemon/projects/.../c9411bf6.jsonl` 第 61 行），但 Stop hook **未能读取最后一段回复** → 无法识别 `[user_confirmed_end_turn]` → 反而弹出「未能读取 Agent 的最后一段回复。」Stop 确认卡，一直等到 `13:52:37` 用户手动点「结束对话」 |

---

## 2. 线 A：Cursor 3.33.23（Molten）只读数据链路断裂分析

### 2.1 Cursor 存储架构变更

Cursor `3.33.23`（`grokBuildBrand = true`）将本地 IDE Agent 运行时从 VS Code 渲染进程 + `state.vscdb` 迁入独立守护进程 **`agent-host-daemon`**（进程名 `grok-agents`，由 `extensions/cursor-agent-host/dist/agent-host-daemon` 运行）。

在 `extensions/cursor-agent-host/dist/3815.js` 中，Cursor 按品牌定义了三个可能的守护进程数据根：

```js
const re = {
  grok: [".grok", "agent-host-daemon"],
  "molten-glass": [".molten-glass"],
  "cursor-agents": [".cursor-agents"],
};
```

本机生效根目录为 `~/.grok/agent-host-daemon/`，同时桌面壳数据落在 `~/Library/Application Support/Cursor/molten/`。新会话（`origin: "host-native"`）**不再写入** `state.vscdb` 的 `composerData:<sid>`，也**不再写入** `~/.cursor/projects/<slug>/agent-transcripts/`。

实际落盘结构（已实测验证）：

| 数据类型 | 旧路径（Legacy IDE / CLI） | 新路径（Cursor 3.33.23 Molten / `agent-host-daemon`） |
| --- | --- | --- |
| 会话元数据 & 官方标题 | `state.vscdb` `cursorDiskKV["composerData:<sid>"]` / `~/.cursor/chats/*/<sid>/meta.json` | `<daemon-root>/sessions/<sid>/meta.json`（含 `title`, `workspacePaths`, `createdAtMs`, `updatedAtMs`, `origin`, `latestRootBlobIdHex`）<br>以及 `~/Library/Application Support/Cursor/molten/molten-search-index.sqlite`（`sessions` 表） |
| 会话实时状态 & Blobs | `state.vscdb` `bubbleId:<sid>:<bid>` | `<daemon-root>/sessions/<sid>/session.sqlite`（`ItemTable`: `agentHost:listingProjection` / `agentHost:sessionManifest`；`cursorDiskKV`: `agentHost:prompt:*` / `agentKv:blob:*`） |
| 对话流水 JSONL | `~/.cursor/projects/<slug>/agent-transcripts/<sid>/<sid>.jsonl` | `<daemon-root>/projects/<slug>/agent-transcripts/<sid>/<sid>.jsonl`<br>（根会话的该文件**只在回合结算（`turnEnded`：回合结束 / `/goal` 结束 / @-mention）时由 `engine.cjs` 整体写出**，守护进程自己只 `mkdir` 目录；逐 checkpoint 增量落盘的只有子代理的 writer。因此长回合内它不存在或停在上一回合——AskHuman 协议下回合基本不结算，运行中的会话没有可读的 jsonl，实时内容见上一行的 `session.sqlite`） |
| 会话→项目目录索引 | `workspaceStorage/*/state.vscdb` | `<daemon-root>/data.sqlite` `ItemTable["agentHostDaemon:execConfig:<sid>"]`（含 `workspacePaths` 与精确 `projectDir`） |
| 最近工作区 | `state.vscdb` `ItemTable["glass.localAgentProjects.v1"]` | `~/Library/Application Support/Cursor/molten/sidebar-state.json`（`workspaces[].{path, lastUsedAtMs}`） |
| 回合失败日志 | `Cursor/logs/<launch>/window*/exthost/anysphere.cursor-always-local/Cursor Structured Logs*.log`<br>格式：`{"message":"agent.turn.outcome","metadata":{...}}` | `~/Library/Application Support/Cursor/molten/logs/molten.log`<br>格式：`<iso-ts> [engine] info [composer] agent.turn.outcome {"outcome":...,"conversation_id":...,"request_id":...}`（扁平 JSON，无 `message`/`metadata` 外壳） |

### 2.2 Cursor 上游 Hook Bug：`transcript_path` 恒为 `null`

静态核对 `extensions/cursor-agent-host/dist/1203.js` 与 `main.js`（module `68503`）：
- `agent-host-daemon` 把 transcript 写进了 `~/.grok/agent-host-daemon/projects/<slug>/agent-transcripts/<sid>/<sid>.jsonl`；
- 但 Cursor 的 hook 执行器 `findExistingTranscriptPath` 仍调用 `U.Rv(os.homedir(), this.workspacePath)`，而 `U.Rv` 硬编码拼接 `.cursor/projects/<slug>`；
- 结果：**Cursor `3.33.23` 传给所有 hook（`sessionStart` / `beforeSubmitPrompt` / `preToolUse` / `postToolUse` / `stop`）的 `transcript_path` 都是 `null`**。

### 2.3 AskHuman 侧全部受影响模块清单（线 A 修复范围）

1. **标题解析**（`src-tauri/src/agents/title.rs`）
   - `cursor_session_name`：补充读取 `<daemon-root>/sessions/<sid>/meta.json` 的 `title`（O(1) 文件读取，无 SQLite 锁竞争），并可回退到 `molten-search-index.sqlite` 的 `sessions.title`。
   - `transcript_path(AgentKind::Cursor, sid)`：除 `~/.cursor/projects` 与 `enabled_roots` 外，扫描各 `<daemon-root>/projects/*/agent-transcripts/<sid>/<sid>.jsonl`（同时可优先利用 `data.sqlite` 的 `execConfig` 或直接扫描项目目录）。
2. **Stop Hook 读取最后一段话 & `[user_confirmed_end_turn]` 识别**（`src-tauri/src/agents/stop.rs`）
   - `cursor_last_message` 目前只读 `input["transcript_path"]` 且强校验 `canonical_under(path, ~/.cursor)`。
   - 应改为（与 `antigravity_last_message` 同口径）：
     1. 若 `input["transcript_path"]` 非空，使用 `session_paths::validate_path(AgentKind::Cursor, &session_id, raw, None)` 做结构化校验（不再限制死在 `~/.cursor` 下，允许 `<daemon-root>/projects/.../agent-transcripts/<sid>/<sid>.jsonl`）；
     2. 若 `input["transcript_path"]` 缺失或为 `null`（命中 Cursor 3.33.23 上游 bug），按 `session_id` 回退到 `title::transcript_path(AgentKind::Cursor, &session_id)`；
     3. 若 jsonl 仍不可用，可最后只读回退 `molten-search-index.sqlite`（`sessions` + `messages` + `bodies` 末条）。
3. **活动帧 & 完整会话回放**（`src-tauri/src/agents/activity.rs`、`src-tauri/src/agents/transcript_full.rs`）
   - `transcript_path` 适配只能恢复**已结算回合**的内容：根会话的 jsonl 只在回合结算时写出（见 §2.1 表），而 AskHuman 协议下的会话回合基本不结算，所以仅靠回退 jsonl 时 Agents 窗口（Mac / iOS）与 IM 卡片都显示不出运行中会话的最近内容。
   - 实际修复（2026-12-11）：新增 `src-tauri/src/agents/cursor_molten.rs`，直接读 `<daemon-root>/sessions/<sid>/session.sqlite`（`cursorDiskKV` 的 `agentHost:prompt:<12 位序号>` → `agentKv:blob:<sha256>` 里的 AI SDK 消息 JSON：`user` / `assistant` / `tool` 三种角色，`text` / `reasoning` / `tool-call` / `tool-result` 四种 part），产出与 jsonl、`state.vscdb` 读取器相同的事件模型。数据源优先级为 Molten → `state.vscdb` → jsonl，接入活动帧（`activity::resolve_activity`）、完整回放（`transcript_full::load_events`）、最近用户提示（`last_timestamped_user_prompt`）和回放缓存键（`transcript_mtime`）四处，Mac / iOS / IM 共用同一份读取。
   - 需额外核实 Molten jsonl 中工具调用 / thinking / user 消息的格式与既有 Cursor jsonl 解析器是否完全一致。
4. **失败日志监听**（`src-tauri/src/agents/cursor_log.rs`）
   - 11:03 之后的 `Cursor/logs/20261208T110314/window2/exthost/` 中已不存在 `anysphere.cursor-always-local`。
   - `Tailer` 需同时跟踪 `~/Library/Application Support/Cursor/molten/logs/molten.log`（及轮转文件），`parse_line` 需兼容扁平格式 `agent.turn.outcome {"outcome":"error","conversation_id":...,"request_id":...}`。
5. **会话元信息 & 工作区索引**（`src-tauri/src/agents/session_info.rs`、`src-tauri/src/agents/workspaces.rs`）
   - `session_info`：当 `cursor_vscdb::session_metadata` 为 `None` 时，可从 `<daemon-root>/sessions/<sid>/meta.json` 补齐 `workspace`。
   - `workspaces::recent_workspaces`：合并 `~/Library/Application Support/Cursor/molten/sidebar-state.json` 的 `workspaces`。
6. **跨品牌共享守护进程识别隔离（二次复核新发现 · 已确认方案）**（`src-tauri/src/agents/detect.rs`）
   - 本机实测发现：Grok CLI 已升级为 `~/.grok/bin/grok -> agent-host-2.0.15-macos-aarch64`（同机亦存在 `Grok Bot.app`），与 Cursor `3.33.23`（`grokBuildBrand = true`）共用同一套 `agent-host` / `grok-agents` 守护进程底座；脱离到 PID 1 的守护进程名恒为 `grok-agents`（`DETACHED_PROCESS_TITLE = "grok-agents"`）。
   - 现有 `detect.rs` 中 `AgentKind::Grok` 按 `comm.contains("grok")` 匹配且在 `walk_any_agent` 中排在 `Cursor` 之前，会把 Cursor 的 `grok-agents` 守护进程误判为单会话 Grok CLI（导致无 `CURSOR_*` 环境变量的 STDIO MCP Server 等子进程串味）；反之若把 `grok-agents` 硬归给 `Cursor`，又会反向误伤走共享守护进程的真 Grok 会话。
   - **已确认修正规则（共享守护进程中立跳过）**：
     1. `walk_agent_pid` / `walk_any_agent` 遇到 `grok-agents` / `cursor-agents` / `molten-glass` / `agent-host-daemon` 统一比照 Codex `is_shared_app_server` 视为**跨品牌多会话共享守护进程，直接跳过（返回 `None`）**，绝不从共享守护 PID 猜测品牌或绑定单会话 PID；
     2. 真 Grok 与 Cursor 分别依靠各自高优先级环境变量（`GROK_HOOK_EVENT` / `GROK_SESSION_ID` / `GROK_WORKSPACE_ROOT` vs `CURSOR_AGENT` / `CURSOR_VERSION` / `CURSOR_CONVERSATION_ID` / `CURSOR_PROJECT_DIR`）、Grok CLI 入口 `argv0_base == "grok"`（及 `grok-1.*`）以及各自 Hook 的 `context_binding` 隐藏 token 精确区分，零串味。
   - **补充（2026-12-11，Cursor 3.34.8 + Grok 2.0.15 实测）**：`cursor-agent`、`agent`、`grok` 现在是同一个 TUI 程序 `~/.grok/downloads/agent-host-<版本>-<平台>` 的软链。界面标题是 `Grok Build`，`--version` 为 `grok 2.0.15 (f5c6f2a85b5a, public 1.0.106) [unified]`，与旧的 `grok 1.0.106 [stable]` 同一个 commit，屏幕版式一致。以 `cursor-agent` 启动的 TUI 在 AskHuman 里登记为 `grok`：Grok 的生命周期 hook 先到，`~/.cursor/hooks.json` 里的 Cursor hook（Grok 也会读它）被 `should_skip` 丢弃。
     - 仅凭 argv0 `cursor-agent` / `agent` 分不出它和 Node 版 Cursor CLI。旧匹配（可执行名或 argv0 含 `grok`）认不出这个进程，会话 pid 为空：无法探活（1 小时 TTL 后被登记为已结束，而 Grok 自己的 `~/.grok/active_sessions.json` 仍记着它存活），也无法定位到 Rex 终端发消息。
     - 现按可执行文件名 `agent-host-<版本>-…` 识别（`detect::is_unified_grok_file`），Rex 的 `Grok::owns` 共用同一判据；共享守护进程 `agent-host-daemon` 的名字后面没有版本号，不会被误认。屏幕样本在 `src-tauri/src/integrations/rex_terminal/fixtures/grok-2.0.15/`。
     - 未覆盖：Linux 的 `ps comm` 是链接名而不是文件名；`2.0.15` 上还没有跑过一次真实回合（Rex 发消息的整条链路只验证了到屏幕读取为止）。
7. **守护进程目录模式补全与其他只读调用点**
   - `daemon.cjs:3093` 的 `AGENT_PROJECTS_DIR_PATTERN` 除 `.grok/agent-host-daemon`、`.cursor-agents`、`.molten-glass` 外，还支持带后缀变体（`-*`）及可选 `backends/<backend>/projects/` 子层，路径扫描与 `session_paths::validate_path` 需一并兼容。
   - `src-tauri/src/daemon/runtime/failure_confirmation.rs`（line 761）、`src-tauri/src/agents/cursor_max/recheck.rs`（line 111）对 `cursor_vscdb::session_metadata` 的判断需评估 Molten 会话是否存在等价数据。
8. **顺带记录的本机环境告警（非代码缺陷）**
   - `AskHuman doctor` 提示 PATH 中存在两份不同指纹的 `AskHuman`（`v0.20.0` npm 版 `fp 75da9b49` 排 PATH #1，standalone `~/.local/bin/AskHuman` `fp d0e58b0d` 排 PATH #2）。

---

## 3. 线 B 深度调研：Cursor Desktop 防护（`suppressBackgroundCompletionFollowUp` / `session-protection`）

### 3.1 旧方案为什么彻底失效（三重封死）

原 `src-tauri/src/cursor_desktop/` 通过向 `Cursor.app` 主进程发 `SIGUSR1` 临时开启 Node Inspector（`127.0.0.1:9229`），向 Electron 主进程及渲染窗口注入桥接脚本（`bridge.js` + `renderer.js` / `retention.js` / `stall_renderer.js` / `message_renderer.js`）。

在当前 Cursor `3.33.23` 上，该路线在**三个层面同时失效**：

1. **Electron Fuse 已关闭 Inspector（连升级前的旧窗口也已失效）**
   - 实测 `/Applications/Cursor.app/Contents/Frameworks/Electron Framework.framework/Electron Framework` 的 Electron Fuse 字节：
     `version=1, count=9, values=['1', '0', '1', '0', '0', '0', '0', '0', '1']`
   - Index 3（`EnableNodeCliInspectArguments`）为 **`'0'`**。
   - `src-tauri/src/cursor_desktop/runtime.rs::scan_inspector_fuse` 检测到该位非 `'1'`，直接 fail-closed 返回 `Cursor does not allow temporary Inspector attachment`。
   - 这解释了为什么**今天 09:42（升级 3.33.23 之前）** `c3b16238` 的防护就已经失效，导致 11:02:21 后台 `swift test` 在 `[user_confirmed_end_turn]` 后把会话重新唤起。

2. **Molten 的新守护进程与 Worker 也显式禁用了 `SIGUSR1`**
   - `extensions/cursor-agent-host/dist/8432.js`：`const y = ["--disable-sigusr1"]`，启动 `agent-host-daemon`（`grok-agents`）和 `cursor-agent` workers 时全部显式传入 `--disable-sigusr1`。
   - 结论：**无论是 Cursor 主进程还是 `grok-agents` 守护进程，运行时 Inspector 挂载均已被上游显式禁用。**（且不得以任何方式绕过 Electron fuse 或二进制篡改。）

3. **Molten UI 架构迁移：旧渲染进程契约已不存在**
   - 静态扫描 `out/vs/workbench/workbench.anysphere-ui.js`（Molten 桌面壳）：
     - `_maybeDispatchBackgroundCompletions`: **不存在**
     - `backgroundWorkService`: **不存在**
     - `unloadBubbles`: **不存在**
     - `getStallDetectorTimeoutConfig`: **不存在**
   - 旧的 `workbench.desktop.main.js` / `workbench.glass.main.js` 仍保留这些符号（供传统 IDE 窗口使用），但 Molten 会话的核心执行已全部迁入 **`agent-host-daemon`**（`extensions/cursor-agent-host/dist/main.js`）。

### 3.2 `cursor_desktop` 涵盖的 4 项防护 + 桌面发消息在 3.33.23 的逐项现状

| 原 `cursor_desktop` 能力 | 3.33.23 现状与源码实证 | 是否仍需外部干预 |
| --- | --- | --- |
| **1. 后台任务完成自动唤起抑制**（`suppressBackgroundCompletionFollowUp`） | **已失效且痛点仍在（每次额外唤醒均会产生独立新轮次计费）**。注：上游仅修复了「用户主动点 UI Stop（`USER_STOP`）」场景（`main.js:1640185` 设置 `wakeupsHeldByStop = []`），但**所有自然结束回合**仍会被 `backgroundTaskCompletionAction` 自动拉起新轮次。见 §3.3 & §3.6 | **核心必解问题** |
| **2. 长回合防消息卸载**（`retention.js`） | 旧渲染器 `unloadBubbles` 在 Molten (`workbench.anysphere-ui.js`) 中已移除；Molten 改由 `agent-host-daemon` 直接持久化至 `sessions/<sid>/session.sqlite` | **上游已架构级根治** |
| **3. Stall 超时与休眠断流保护**（`stall_renderer.js`） | `main.js` 模块 `40004` 已原生具备：① `handlerTracker` + `setPaused(true)` 在本地工具/AskHuman 阻塞期间暂停 stall 计时（`c9411bf6` 单回合 138 分钟、等待人类 52 分钟零断流实证）；② `restartedAfterLoopGap` 检测进程/系统合盖休眠（`>=5s`）自动重置活动计时；③ HTTP/2 原生 `10s/20s` Ping | **上游已原生覆盖核心痛点** |
| **4. 并行 Agent HTTP/2 连接隔离**（`isolation_host.js`）& **Agents 窗口新建/发消息**（`create.rs` / `message_renderer.js`） | **连接隔离上游已原生内置**：`main.js:2559308` & `:2559661` 对 `Es.AGENT` 与 `Es.LOCAL_LOOP_INFERENCE` 默认启用 `usePooledConnections: true`（`class to` `Http2SessionPool` 默认 4 条独立 HTTP/2 连接轮询分配 + `class Xs` 系统休眠唤醒/网络切换自动丢弃陈旧空闲连接）。<br>**桌面窗口新建任务**因 Electron fuse `'0'` 不可用，新建任务平滑走默认 `terminal` CLI 路线 | 连接隔离**上游已原生接管**；仅 `Agents window` 启动路线需在 UI/`doctor` 诚实降级说明 |

### 3.3 Molten `agent-host-daemon` 后台任务唤醒的精确机制

静态分析 `extensions/cursor-agent-host/dist/main.js` 与 `4893.js` 确认：

1. **唤醒触发链路与「是否算新轮次」核实**：
   - 后台 shell 退出（`9741.js` `enqueueShellCompletion`）或后台 subagent 结束 → `backgroundWorkRegistry` 入队 → `di.queue(sessionId, completions)` → 构造 `backgroundTaskCompletionAction`。
   - `4893.js` `vZ()` 将其包装为一条合成用户消息：
     `isSimulatedMsg: true`, `simulatedMsgReason: BACKGROUND_TASK_COMPLETION`, 文本为 `Briefly inform the user about the task result and perform any follow-up actions (if needed).`（即 `c3b16238` transcript 第 208 行实证看到的原文）。
   - **是否算新轮次（已实证：是）**：
     - 源码实证：`4893.js` 的 `BackgroundTaskCompletionActionHandler (class xZ)` 在 `prepareFollowupTurn()` 后调用 `this.runTurnLoop(...)`，通过 `sendHostTurn` 分配全新的 `turnId` / `request_id`，并向服务端发起一次新的完整推理回合。
     - 本机日志实证：`c3b16238` 在 `11:01:22` 结束第 1 轮（`turn_number: "1"`, `request_id: 325481dc-...`）后，`11:01:39` 后台任务唤醒写入了 **`turns:added:1->2`**（`renderer.log:577`），生成了新 `turnId` `dbafe4aa-...`（见 `agents.json` `closedTurnIds`），导入后的 `molten-search-index.sqlite` 里 `c3b16238` 也是 **`turns count = 2`**（`turn 0` 与 `turn 1`）。
     - 仅有两处内部标记与普通用户轮次不同：客户端 `turnHookState.userTurnsStarted` 不自增（`_o(action)` 对 `backgroundTaskCompletionAction` 返回 `true`），且消息带 `isSimulatedMsg: true, simulatedMsgReason: BACKGROUND_TASK_COMPLETION`；**是否单独计费由 Cursor 服务端依据该字段决定，客户端代码无法确认服务端计费口径**，但在会话状态、请求流、上下文写入和模型推理上，它**确实是一个独立的新轮次**。
     - 注：`xZ` 内部虽有 `this.config.featureFlags?.disableBackgroundTaskFollowUp` 分支（命中时会直接 `skipped_disabled` 跳过推理），但该标志来自 Cursor 服务端下发/内置默认 `false`，本地无用户开关。
2. **Cursor 自身何时抑制唤醒**：
   - `surfaceOwnsBackgroundWakeups`: 仅在传统 IDE 扩展宿主创建 in-process host 时写死 `true`；Molten 守护进程为 `false`（由 daemon 自己唤醒）。
   - `wakeupsHeldByStop`: **仅在用户显式点 Stop（`USER_STOP`）时设置**；回合自然完成（含用户通过 AskHuman 确认 `[user_confirmed_end_turn]` 后正常结束）**不会**设置 `wakeupsHeldByStop`。
   - `Yo()` (`completionsThatWake`): 仅在 `turnOptions.singleTurn === true` 时过滤掉非 subagent 唤醒，且该字段无用户开关。
   - `molten/prefs.json` 仅有 `autoContinueInterruptedAgents`（本机已为 `false`），**无任何关闭后台完成唤醒的配置项或环境变量**。
3. **关键钩子差异（极其重要！）**：
   - Cursor `3.33.23` 支持的全部 20 个 hook 事件为：`beforeShellExecution`, `beforeMCPExecution`, `afterShellExecution`, `afterMCPExecution`, `beforeReadFile`, `afterFileEdit`, `beforeTabFileRead`, `afterTabFileEdit`, `stop`, `beforeSubmitPrompt`, `afterAgentResponse`, `afterAgentThought`, `sessionStart`, `sessionEnd`, `preCompact`, `subagentStart`, `subagentStop`, `preToolUse`, `postToolUse`, `postToolUseFailure`, `workspaceOpen`。
   - **关键发现（`main.js` `HOOKS_BLOCKED` 附近源码实证）**：
     ```js
     const u = "userMessageAction" === i.action.case ? i.action.value : void 0, c = u?.userMessage;
     if (!po(r, e) || void 0 === r.turnHooks || void 0 === u || void 0 === c) return;
     // 仅在此调用 n.beforeSubmitPrompt(...)
     ```
     - **人类发消息（`userMessageAction`）**：必定先触发 `beforeSubmitPrompt` hook（AskHuman 收到 `TurnStart`）！
     - **后台任务完成自动唤醒（`backgroundTaskCompletionAction`）**：**完全跳过 `beforeSubmitPrompt` hook**（AskHuman **不会**收到 `TurnStart`），直接跑模型回合，随后可能触发 `preToolUse`/`postToolUse`、调用 AskHuman CLI/MCP，最后触发 `stop` hook！
4. **关于 `daemon.sock` 的 `abortAllBackgroundWork(..., { suppressWakeups: true })`（已评估并排除）**：
   - `agent-host-daemon` 内部有未公开的 `daemon.sock` RPC `abortAllBackgroundWork`，但它同时会**强杀（abort）运行中的后台进程**，违背原功能「后台任务继续跑并保留结果，只是不自动唤起模型」的设计，且调用未公开宿主内部 RPC 存在兼容性与边界风险，**不建议采用**。

### 3.4 线 B 穷举路径核查表（为什么无法在不越界的前提下 100% 复刻「零模型唤醒」原体验）

为了确认是否存在能做到「后台任务继续运行、但不启动新模型回合」的合规路径，已对 Cursor `3.33.23` 全部表面做完穷举核查：

| 候选路径 | 核查结论 | 精确依据 |
| --- | --- | --- |
| 1. 旧路线：`SIGUSR1` 挂载 `Cursor.app` Inspector | **已封死** | `Electron Framework` fuse index 3 (`EnableNodeCliInspectArguments`) = `'0'`；且 Molten UI (`workbench.anysphere-ui.js`) 已移除 `_maybeDispatchBackgroundCompletions` / `backgroundWorkService` |
| 2. `SIGUSR1` 挂载 `grok-agents` (`agent-host-daemon`) | **已封死** | `extensions/cursor-agent-host/dist/8432.js` 显式传 `--disable-sigusr1` 启动守护进程与 worker |
| 3. Cursor 官方设置 / `molten/prefs.json` / 环境变量 | **不存在** | 遍查 `package.json` `contributes.configuration`、`molten/prefs.json`、`cursor-agent-host` 全部 176 个环境变量，无关闭后台完成唤醒的开关；`disableBackgroundTaskFollowUp`（默认 `false`）与 `turnOptions.singleTurn` 均无本地用户入口 |
| 4. Cursor 官方 Hook 在回合前拦截 | **不存在** | 20 个 hook 事件中仅 `beforeSubmitPrompt` 可阻断回合，但 `main.js` 明确只在 `userMessageAction` 时调用，`backgroundTaskCompletionAction` 直接跳过 |
| 5. 绕过 Electron fuse / `NODE_OPTIONS` 注入 / 改包 / 调未公开 `daemon.sock` RPC | **明确排除** | 越界破坏宿主安全控制；且 `daemon.sock` 内部 `abortAllBackgroundWork` 会**强杀**运行中的后台命令，本身也不符合「后台继续跑、保留结果」的原体验 |

结论：**在不越界绕过 Cursor 安全边界的前提下，AskHuman 无法阻止 Cursor `agent-host-daemon` 自身发起那 1 次 `backgroundTaskCompletionAction` 模型请求**；唯一合规且稳定的补偿方向是下方的 **方案 B1 + B2**。

### 3.5 线 B 的可行解决方案评估

在**不绕过 Electron fuse、不强杀用户后台进程、不探测/劫持未公开内部服务**的工程边界下，线 B 有以下两条互补的干净方案，可组合落地：

#### 方案 B1：AskHuman 生命周期 + 协议侧「结束后后台唤醒静默护栏」（解决核心痛点：不再打扰用户、不再陷入续跑循环）

利用上面发现的**精确结构信号**（人类发消息必走 `beforeSubmitPrompt` → `TurnStart`，而后台任务自动唤醒不走 `beforeSubmitPrompt`）：

1. **状态追踪（Daemon / Session 状态）**：
   - 当某个 Cursor 会话经用户明确结束（`whats_next` 用户点「结束本轮」、Stop 确认卡用户点「结束对话」、或离开汇报 `[cursor_away_report_saved]` 预授权结束）后，标记该会话为 `user_ended = true`（类似一个轻量「已结束锁」）。
   - 只有当该会话收到**新的 `beforeSubmitPrompt`（`TurnStart`）**时，才清除 `user_ended` 标记（代表人类真的发了新消息）。
2. **拦截与静默收口点**：
   - **当被后台唤醒的 Agent 调用 `AskHuman`（`ask` / `whats_next`）时**（需区分 CLI 和 MCP 均能匹配到 `session_id`）：
     - 若该会话仍处于 `user_ended` 状态（且可结合 transcript 末条 user 消息是否匹配 `BACKGROUND_TASK_COMPLETION` 做二次确认，避免误伤极少数无 `beforeSubmitPrompt` 的人工入口）：
     - **不弹窗、不推手机/IM**，直接返回静默结束回执（告知 Agent：本会话已由用户确认结束，此为后台任务完成的延迟通知，无需打扰用户也无需执行额外操作，直接简短总结并在末行输出 `[user_confirmed_end_turn]` 结束即可），同时在日志/历史中可选留痕。
   - **当被后台唤醒的 Agent 未调用 AskHuman、直接走到 `stop` hook 时**：
     - 若会话处于 `user_ended` 状态且未收到新 `beforeSubmitPrompt`，**`stop` hook 直接静默放行（不弹 Stop 确认卡）**，避免后台通知反而把 Stop 卡弹出来打扰用户。
   - **（可选增强）`preToolUse` 护栏**：
     - 如果在 `user_ended` 状态下，被后台唤醒的 Agent 试图执行修改类工具（如 `Shell` / `Write` / `Edit` / `Delete`），可选择是否通过 Cursor 原生 `preToolUse` deny 返回「用户已结束本会话，后台完成通知期间禁止继续执行操作，请直接结束」——这样甚至能**防止后台唤醒后的 Agent 在无人值守时擅自改动仓库或重跑命令**！
3. **诚实说明局限**：
   - 方案 B1 **无法阻止 Cursor `agent-host-daemon` 发出那一次唤醒的 LLM 请求本身**（会消耗 1 次极短的后台通知回复 Token）；
   - 但它能做到：**① 100% 不再弹窗/推手机打扰用户；② 100% 不再误弹 Stop 卡；③（若开启 `preToolUse` 护栏）阻止被唤醒的 Agent 擅自执行工具或改代码；④ 后台命令/子 Agent 本身完全不被强杀，继续保留结果；⑤ 用户一旦在 Cursor 里发新消息（触发 `beforeSubmitPrompt`），立即无缝恢复正常。**

#### 方案 B2：`cursor_desktop` 状态诊断与 UI 诚实降级（清理失效报错）

- 在 `src-tauri/src/cursor_desktop/runtime.rs` 及 `doctor` / 设置页中：
  - 当检测到 Electron `EnableNodeCliInspectArguments` fuse 为 `'0'` 时，给出清晰的中英文说明（Cursor 当前版本已禁用临时 Inspector 挂载且新架构迁入 Molten，旧版窗口注入式防护不可用），避免每拍重复报底层技术错误 `Cursor does not allow temporary Inspector attachment`；
  - 评估在设置了「Cursor 后台完成防护」开关时，自动启用方案 B1 作为无需注入的新一代跨版本防护，或将两者在 UI 上清晰衔接；
  - 同步在 `doctor` 中明确标注 `Agents window` 新建任务路线不可用的原因并默认平滑走 CLI 路线。

#### 方案 B3（长期观察 / 上游跟进）

- 持续跟踪 Cursor 后续版本是否：
  1. 修复 `1203.js` `findExistingTranscriptPath` 导致 `transcript_path: null` 的 bug；
  2. 为 `backgroundTaskCompletionAction` 提供原生设置或 hook（如允许 `beforeSubmitPrompt` 或独立事件拦截后台唤醒）。

---

### 3.6 二次深度复核：「源头防额外扣费方案（B0）」与异步并发性能权衡

围绕核心诉求**「不仅要防打扰，更要避免每次因后台完成唤醒白白多扣一次费，同时搞清楚是否会牺牲 Agent 异步并发性能」**，对未混淆的 `agent-host-daemon/dist/bin/daemon.cjs`（29,687 行）、`1203.js`、`4893.js` 及本机 `terminals/287415.txt` 做了二次穿透核查：

#### 3.6.1 为什么「进了 `backgroundWorkRegistry` 之后」就必然多扣一次费？
1. **本机 `287415.txt` 铁证**：`c3b16238` 第 165 行的 `(swift test > ... 2>&1) & sleep 2; echo started` 传了 `block_until_ms: 5000`，实际总共只跑了 **`7.129s`**（`10:46:45` → `10:46:52`，因后台子进程未关闭继承的管道 fd，外层 zsh 在 `2.1s` 退出后触发了 `daemon.cjs:5872` 的 `5.0s` fd 关闭等待并被 `killDetachedProcessGroup` 强杀）。只因 `7.129s > 5.0s`，命令在第 `5.0s` 被 Cursor 自动 `adopt()` 收编进 `backgroundShellManager`。
2. **同步排入新轮次机制**：`daemon.cjs:29496` 创建宿主时未开启 `coalesceBackgroundWakeups`（默认 `false`）。因此**任何已进入 `backgroundWorkRegistry` 的任务一旦退出**，`setOnCompletionEnqueued`（`daemon.cjs:16552`）会**当场同步调用 `this.startTurn(session, action, session.pendingTurns > 0 ? "post_turn" : "idle")`**。哪怕主轮次之后自己用前台命令跑完了测试，这颗在 `10:46:52` 埋下的 `post_turn` 炸弹仍会在 `11:01:22` 主轮次结束瞬间开出第 2 个独立计费轮次（按次套餐多扣 1 次 Request；按量套餐重发整段长会话全量上下文 Input/Cache Read + Thinking/Output Tokens）。
3. **推论**：在合规边界内，**唯一能做到「0 额外唤醒轮次 = 0 额外扣费」的路径，是在 `preToolUse` 阶段就不让任务掉进 Cursor 的 `backgroundWorkRegistry`**。

#### 3.6.2 全源码仅有的 3 个 `backgroundWorkRegistry.enqueue` 源头及官方 `preToolUse` 拦截能力
遍查 `daemon.cjs` 全文，只有 3 条路径会向 `backgroundWorkRegistry` 注册唤醒任务，且**全部在入队前经过官方 `preToolUse` Hook**：

| 序号 | 额外扣费源头 | `preToolUse` 载荷精确判据 | 合规且不牺牲挂死自愈的源头处理策略 |
| --- | --- | --- | --- |
| **源头 ①** | **前台 `Shell` 超时被自动 `adopt()` 转后台**（默认 **30s**，或模型填小了如 `5000ms`） | `tool_name == "Shell"` 且 **`tool_input.timeout` 存在（`> 0`）**（`1203.js:73500`） | **❌ 明确排除「对普通前台命令统一拉满 24h `timeout`」**：<br>• 统一拉满 24h 会让真正卡死/待交互的命令把 Agent 彻底冻死，丧失 30s 超时取回控制权自行 `kill` 恢复的能力（仅 `AskHuman` 命令保持 24h）。<br>**🔄 2026-12-11 更新：「`updated_input.command` 包壳改写」的排除已被取代，仅限 agent 声明 `timeout > 30s` 的无状态副作用「纯命令」**（规格：[`docs/specs/cursor-foreground-shell-handback.md`](../specs/cursor-foreground-shell-handback.md)，「B2 透明交还」）。原先排除它的两条顾虑经 `daemon.cjs` 源码与本机实测核实：<br>• 权限判定**不会被遮蔽**：`applyUpdatedInput` 先于 `LocalShellStreamExecutor.run` 的权限判定，判定对**改写后文本**递归解析整棵 AST，原命令的每个简单命令仍逐个参与判定；真实代价是非 Run Everything 模式下被接管的调用审批变多（已被接受，写入设置说明）。<br>• `ZshState` 状态继承**不被破坏**：原命令逐字放进 Cursor 自己 zsh 的子 shell（`( … ) &`）里执行，别名 / 函数 / 环境 / 选项 / cwd 全部继承；只接管无状态副作用的纯命令，开头的 `cd X &&` 留在原 shell。<br>**✅ 解法**：保持普通前台命令（`timeout ≤ 30s`）的原生短 `block_until_ms` 自愈能力**完全不动**；声明 `timeout > 30s` 的纯命令由 hook 改写，AskHuman 在声明时限 T 准点把仍在运行的作业**交还**给 `__bg` 登记表，调用本身从不进入 Cursor 后台登记表，因此不触发唤醒；其余意外超时被 `adopt()` 的残留唤醒仍由下方 **B1+ 兜底护栏**静默短路收口<br>**✅ 真机（2026-12-11，Cursor Desktop 3.34.8，Run Everything）**：A/B 对照实验里，改写组在 T 准点以退出码 0 返回、不进入后台登记表、作业跑完、**无唤醒回合**；对照组被收编并多出 1 个唤醒回合（见规格 §10 L6） |
| **源头 ②** | **依附于当前任务执行的后台 `Shell` 作业**（含显式 `is_background: true` / `block_until_ms: 0` 与前台未收口的 `&` 后台逃逸，如 `c3b16238` 的 `(swift test ...) & sleep 2`） | **双层精确判据（零正则猜测、0% 误伤同步命令）**：<br>1. **显式原生后台（100% 确定性）**：`tool_name == "Shell"` 且 `tool_input.timeout` 缺失（`daemon.cjs:25160-25180` 证实普通前台命令进 `preToolUse` 前均已填好 `timeout > 0`）；<br>2. **前台未收口后台逃逸（直接复用项目已内置 `src-tauri/src/shell_safety.rs` 的 `tree-sitter-bash = "=0.25.1"` 真实 AST 分析，`<0.2ms`、零新依赖）**：<br>   • AST 天然排除 `&&`、`2>&1`/`&>`、`;&`/`;;&`、算术位与 `$((a & b))`（`binary_expression`）、引号字符串/URL/heredoc/注释；<br>   • **同步语义保护**：若 `&` 之后同一脚本存在 `wait` 或 `kill`/`pkill`（如 `a & b & wait` 并行同步汇聚、或 `srv & pid=$!; curl ...; kill $pid` 同步自测），判定为**同步命令，100% 放行**；<br>   • **Fail-open 铁律**：凡 `tree.root_node().has_error()`（生僻 zsh 扩展语法）或位于 `$(...)` 命令替换内，一律保守放行，绝不把同步任务误导成异步 `__bg`；仅对「AST 无错 + 顶层未收口 `&` / `nohup` / `disown` + 后续无 `wait`/`kill`」精准 `deny` 并引导 `AskHuman __bg` | **✅ 最终推荐方案：「Rules 前置规范 + `preToolUse` AST 级精准兜底 + `AskHuman __bg` 仅管依附任务作业 + `Stop` 100% 自动清零」**：<br>1. **Rules + Hook 协同**：开启防护时 `~/.cursor/rules/askhuman.mdc` 写入简明规则（配合解决 `daemon.cjs:3325` `Do not suggest workarounds` 提示词干扰），`preToolUse` 用上述双层精确判据机械兜底；<br>2. **严守职责边界（只管依附任务的作业，不接管独立常驻进程）**：`AskHuman __bg` 不做 `--daemon` 常驻服务托管器；所有 `__bg` 作业在 `__stop-hook` 回合真正结束时 **100% 无条件整组清理**；若用户需要脱离任务长期驻留的独立 `dev server`，不走 `__bg` 接管（由 Rules 指引交用户在终端/`rex` 独立运行） |
| **源头 ③** | **后台子代理 `Task(run_in_background: true)`** | `tool_name == "Task"` 且 `tool_input.run_in_background == true`（`4893.js:1873093`） | **❌ 严禁在全局提示词中提及子代理**（零诱导，且与用户自身在 Cursor 规则中禁止 subagent 的配置 100% 正交无冲突），**同时不改写 `run_in_background: false`**（不牺牲允许子代理场景下的跨步主从异步能力）。<br>**✅ 最终定案**：`preToolUse` 不触碰 `Task`；若偶发有后台子代理在会话确认结束（`user_ended`）后迟到完成，统一由下方 **B1+ 首跳硬短路护栏**静默拦截收口 |

#### 3.6.3 关键权衡：源头拦截会导致 Agent 性能下降（异步退化为同步）吗？
将 Agent 的真实异步场景拆分为 **4 类**逐一核对源码后，结论并非「全都退化成串行」，而是**前 2 类零性能损失（甚至更快），后 2 类若一刀切改同步确实损失流水线重叠，但可通过精细化设计保留异步能力**：

| 异步场景 | 若启用源头防扣费的实际表现 | 性能是否下降？ | 如何做到「既保异步性能、又 0 额外扣费」？ |
| --- | --- | --- | --- |
| **1. 同一步并发派发多个子代理 / 多条工具**（如一条回复同时发 3 个 `Task` 调研） | Cursor 对同一条 assistant 消息内的多个前台 `Task(run_in_background: false)` 本身就是 **`Promise.all` 并行执行**，总耗时仍为 `max(T1, T2, T3)`，结果在**同一轮**一次性回填 | **不下降（0 损失）**，且省掉 1～3 次跨轮唤醒扣费与调度延迟 | 直接改 `run_in_background: false` 即可无损白赚 |
| **2. 普通短命令挂死自愈 vs 长命令被动转后台** | **不改普通前台命令 `timeout`**（仅 `AskHuman` 保持 24h）：普通命令意外卡死仍在 30s 取回控制权供 Agent 自行诊断 `kill`；不注水提示词、不包壳改命令 | **不下降，且 100% 保留任务卡死时 Agent 30s 自愈止损能力** | 彻底规避「无脑拉满 24h timeout 导致命令卡死时 Agent 冻死无能为力」的反模式 |
| **3. 跨步骤 Shell 异步流水线 + 常驻服务**（如：一边后台跑 5 分钟测试，一边改代码或调 `AskHuman` 等人类回复） | **无状态本地 CLI 封装 `AskHuman __bg` + `__stop-hook` / `sessionEnd` 100% 确定性整组回收**（0 常驻 Daemon 状态表、0 IPC 变更、0 自律依赖） | **0 性能损失 + 结构化可查可控 + 100% 确定性清零孤儿进程树 + 0 额外唤醒扣费** | 既省去常驻 Daemon 作业状态机/IPC 的负担，又无需依赖模型自律多调一次 `clean`；回合进行中（含 `AskHuman` 等待及 Stop 卡选「继续」）保持存活，回合真正结束（确认结束 / Stop 卡选结束 / `aborted` / `error` / `sessionEnd`）时由 Hook 本地按 `<session_id>` 目录直接 `killpg` 整组回收 |
| **4. 主从跨步骤异步子代理** | **全局提示词零提及子代理，且不改写 `Task(run_in_background: true)`** | **0 性能损失（100% 保留跨步主从异步重叠能力）** | 未结束会话中后台子代理完成唤醒本就是主从异步合流所需的正常轮次；会话确认结束后的迟到唤醒统一由 **B1+ 兜底护栏**首跳静默收口 |

#### 3.6.4 `AskHuman __bg` 接口规格（严格聚焦「依附任务执行的异步作业」，不接管常驻进程）
明确边界：**`AskHuman __bg` 只解决依附于当前任务执行的异步后台作业**（后台编译、单测、长脚本、回合内临时起停的验证进程），**不接管跨对话独立常驻进程**（无 `--daemon`、无 `--keep`、无看门狗状态机）。利用 `daemon.cjs:14010` 自动注入的 `CURSOR_CONVERSATION_ID=<session_id>` 无状态落盘 `<state>/bg/<session_id>/<job_id>/`（0 常驻 Daemon 状态表、0 IPC 协议变更；`__*` 前缀天然被 `transcript_full.rs` 忽略，`askhuman-timeout.sh` 排除 `__bg`）：

| 子命令 | 核心行为与成熟 Harness 借鉴点 |
| --- | --- |
| `AskHuman __bg start [--cwd <dir>] [--label <name>] -- <cmd>` | • `FD_CLOEXEC` 闭合 `fd >= 3`（根除 Cursor `ZshState` `fd 3/4` 管道继承导致的 5s 挂死与 `SIGKILL`），`stdin` 接 `/dev/null`；<br>• Unix `setsid` 独立进程组（Windows Job Object），外层轻量 shim 在退出时原子落盘 `exit_code` 与 `ended_at`，记录 `(pid, pgid, start_time_fingerprint)` 防 PID 复用误杀；<br>• `<15ms` 返回 `job_id`、`pid` 及 **`output_file` 路径** |
| `AskHuman __bg status [<job_id>] [--tail <N> \| --all]`（无 ID 时同 `list`） | • 非阻塞秒回：无参列出本会话全部作业；有参返回 `running \| exited \| stopped \| killed`、`exit_code`、`elapsed_ms`、`output_file`；<br>• **增量输出游标（借鉴 Claude Code / Codex）**：默认仅返回**上次查询后的新增输出**（维护 `read_offset` + 单次字节上限截断），防重复日志塞爆上下文 |
| `AskHuman __bg wait <job_id> [--timeout-ms ≤20000] [--until <regex>]` | • **有界等待硬上限 `≤20s`**（`< 30s` Cursor 自动 `adopt` 阈值），死锁绝不冻死 Agent；<br>• **就绪正则 `--until <regex>`（借鉴 Cursor `AwaitArgs.regex`）**：回合内临时起验证服务时一旦输出匹配就绪正则或提前报错退出，毫秒级立即返回 |
| `AskHuman __bg stop <job_id> [--grace-ms 3000]` | • **优雅停止进程树**：校验启动时间指纹后向 `-pgid` 发 `SIGTERM`（覆盖率刷盘、锁清理、端口释放），超时未退自动升级 `SIGKILL` |
| `AskHuman __bg kill <job_id>` | • **强制终止进程树**：校验指纹后立即向 `-pgid` 发 `SIGKILL` |
| `AskHuman __bg clean` | • 批量优雅停止并清理当前 `session_id` 下全部未结束的作业（供模型主动收尾，并由 **`__stop-hook` 在回合真正结束时 100% 无例外自动调用**，兜底清理 Agent 未管理好的残留任务） |

#### 3.6.5 对方案 B1 的强化升级（B1+：作为源头拦截的兜底安全网）
即便启用源头防扣费，若用户在 Cursor UI **手动点击「Move to background」**或**在命令运行中途主动发消息插话（Steer，500ms 后自动转后台）**，仍可能产生后台任务。此时由升级版 **B1+ 生命周期纵深护栏**兜底：
1. **直接复用已安装的无 matcher `preToolUse` 实现首跳全工具硬短路**：核查 `~/.cursor/hooks.json` 与 `src-tauri/src/agents/report.rs` 确认，AskHuman **已经安装**了覆盖全工具的 `preToolUse`（`AskHuman __agent-hook cursor activity`，无 `matcher`，覆盖全部内置工具与 `MCP:*`）、`beforeSubmitPrompt`（`turn-start`）、`sessionEnd`（`session-end`）与 `stop`（`__stop-hook`），无需新增任何 Cursor Hook 条目。一旦命中会话结束后的后台唤醒保护态，在**第 1 次任意工具调用**即按 `report.rs:241` 已验证的 Cursor 双字段契约（`{"permission": "deny", "user_message": ..., "agent_message": ...}`）硬短路拦截并指示模型直接收尾，0 工具副作用、将唤醒轮 Token 消耗压至理论最低；配合 AskHuman CLI/MCP 静默回执与 `__stop-hook` 静默放行组成三点闭环。
2. **补全 `4893.js:1616900-1620500` 全量合成唤醒指纹**：除 Shell 的 `Briefly inform the user about the task result...` 外，完整覆盖 Subagent 的 `Perform any necessary follow-up actions in response to the subagent completion above.` 及 worker/project 通知模板，确保精确区分后台完成唤醒与 Cursor `/goal`（`goalContinuationAction`）；且 `main.js:1556800` `po()` 保证运行中子代理拥有独立 child `conversation_id`、不触发顶层 `stop`，按顶层 `session_id` 建状态天然不会误拦子代理自身工具调用。
3. **原子磁盘状态直读**：比照 `delegated.rs` / `external_host.rs` 落盘 `~/.askhuman/state/`，Hook 本地微秒级直读，无 IPC 阻塞、Daemon 重启不丢、异常 fail-open。

---

## 4. 当前状态与待对齐决策

1. **线 A（已确认范围）**：按 §2.3 完整适配（标题 + `stop` hook 末条消息/`[user_confirmed_end_turn]` + 活动帧/回放 + `molten.log` 失败日志 + 工作区/元信息 + 守护目录 `backends/*` & `-*` 后缀兼容）。
2. **`detect.rs` 跨品牌共享守护进程识别隔离（已确认方案）**：`walk_agent_pid` / `walk_any_agent` 对 `grok-agents` / `cursor-agents` / `molten-glass` / `agent-host-daemon` 统一按多会话共享守护进程中立跳过（返回 `None`），真 Grok（含 `2.0.15` `agent-host` 架构）与 Cursor 分别靠各自环境变量、`argv0 == "grok"` 与 Hook 绑定精确区分。
3. **线 B（推荐定稿方案）**：
   - **Rules + `preToolUse` AST 级精准双保险（既拦前台裸 `&` 逃逸，又 0% 误伤同步命令）**：
     1. 开启防护时 `~/.cursor/rules/askhuman.mdc` 动态注入后台作业规则（只字不提 subagent）；
     2. `preToolUse` 同时拦截 ① 显式原生后台（`tool_input.timeout` 缺失，100% 精确）与 ② 前台未收口后台逃逸——直接复用项目已内置的 **`tree-sitter-bash`（`src-tauri/src/shell_safety.rs`）** 做真实 AST 判定：排除 `&&`/`2>&1`/`$((a&b))`/字符串，**放行含后续 `wait` 或 `kill` 的同步并行/自测命令（如 `a & b & wait`、`srv & pid=$!; curl ...; kill $pid`）**，遇到 `has_error()` 语法不确定一律 **fail-open 放行**，确保绝不把原意同步的任务变异步，同时 100% 精准拦住 `(swift test ...) & sleep 2` 这类必踩 Cursor 5s `fd` 强杀与多扣费坑的野生后台逃逸；
   - **职责边界纯粹化（只管依附任务的作业，不接管独立常驻进程）**：`AskHuman __bg` 提供 `start / status / wait / stop / kill / clean`（无 `--daemon`/`--keep` 常驻托管逻辑），回合真正结束时由 **`__stop-hook` 100% 无条件整组清理**；独立跨对话常驻服务不接管（交用户终端/`rex`）；
   - **B1+ 兜底护栏 + B2 UI 诚实降级**：`user_ended` 原子落盘 + 结束后唤醒轮首跳全工具 `preToolUse` `deny` 短路 + AskHuman 静默回执 + `__stop-hook` 静默放行，清理 `cursor_desktop` Fuse `'0'` 重复报错。
4. **开发 Worktree（待定）**：主 worktree 或独立 Dev Worktree。

---

## 5. 代码审查与真机端到端实测补充记录（2026-12-09 · Connect-RPC 与 Hook 真实契约实证）

在 `58f9bd2c` 与 `2b883b83` 完成线 A + 线 B + Molten `daemon.sock` HTTP/2 Connect-RPC 集成后，结合对 `daemon.cjs` / `engine.cjs` 的二次逐行审计及本机 Cursor Desktop（`3.33.23`，`grok-4.7`）真机全链路端到端实测，固化以下关键底层协议事实与防踩坑不变量：

### 5.1 `daemon.sock` Connect-RPC Unary JSON 真实协议契约

1. **`PushAgentHostSessionPermissions` 内存态沙盒状态机（`canApplyPermissionsPush` & `resolveMode`）**
   - `agent-host-daemon` 的 `SessionPermissionsStore` **纯驻内存**（`grok-agents` 重启即清空），每个会话初始为 `denyAllPermissions()`（`userConfiguredPolicy.type = "workspace_readonly"`, `deny = ["Shell(*)", "Mcp(*:*)"]`）。若新建会话或守护进程重启后追发消息前未补推权限，所有 Shell、写文件与 MCP 工具会在 `PRE_PUSH_DENY` 阶段静默秒拒。
   - `canApplyPermissionsPush` 强制校验：凡将 `approvalMode` 提升至 `UNRESTRICTED` 或 `ALLOWLIST` 的请求，**必须同时显式携带非只读 `userConfiguredPolicy.type`**（`TYPE_INSECURE_NONE` 或 `TYPE_WORKSPACE_READWRITE`），否则返回 `accepted: false`。
   - 对齐 `engine.cjs` 沙盒策略映射：
     - **网络边界**：仅 `run-modes.json` 中 `sandboxNetworkDefault == "allow_all"` 时才可下发 `networkAccess: true`（`defaultAction: "DEFAULT_ACTION_ALLOW"`）；默认的 `"user_config_with_defaults"` 与 `"user_config_only"` 必须保持 `networkAccess: false` + `networkPolicy.defaultAction = "DEFAULT_ACTION_DENY"`；
     - **模式与管理员锁**：macOS 下 `"smart_auto"` 升级为 `"smart_auto_with_sandbox"`（`TYPE_WORKSPACE_READWRITE`）；任何未知未来模式或被 `team-admin-settings.json` 禁用的模式统一 **fail-closed** 到 `AGENT_EXEC_APPROVAL_MODE_ASK_EVERY_TIME` + `TYPE_WORKSPACE_READWRITE`。

2. **`SendMessage` 响应中 `deliveredAs` 的真实语义（真机实证）**
   - Protobuf 枚举 `AgentHostSendDelivery` 定义为：`0 = UNSPECIFIED`、`1 = QUEUE`、`2 = NOW`、`3 = STEERED`、`4 = INTERRUPTED`。
   - **关键实证结论**：**`NOW` 仅作为请求侧入参标志**（`request.delivery === AgentHostSendDelivery.NOW`，用于打断或 Steer 正在运行的轮次）；`daemon.cjs` 的 `host.sendMessage` 在普通回合提交路径上（**哪怕目标会话 100% 处于 `IDLE` 且新轮次当场立即启动执行**）**恒固定返回 `{"turnId": "<uuid>", "deliveredAs": "AGENT_HOST_SEND_DELIVERY_QUEUE"}`**。
   - 因此客户端**绝不能**把出参 `deliveredAs == "AGENT_HOST_SEND_DELIVERY_QUEUE"` 当作「会话正忙被排入等待队列」而报错 `Unknown`；防忙碌入队必须在调用 `SendMessage` **之前**通过 `ListSessions`（支持字段 `1000: session_id` 精确点查）校验 `status == "AGENT_HOST_SESSION_STATUS_IDLE"` 且 `runningTurnId`、`queuedTurnIds` 均为空（不满足时直接返回 `Rejected("stateChanged")`）。

3. **`SendMessage` 漏传模型导致会话模型被抹除，以及 `<daemon-root>/data.sqlite` 二进制模型存储**
   - **隐式重置陷阱**：`daemon.cjs` 处理 `SendMessage` 时，若请求既无 `requestedModel` 又无 `modelId`，会**主动调用 `deleteSessionRequestedModel(sessionId)` 永久删掉该会话已保存的模型并回退到 `default`（`Auto`）**。
   - **真实模型落盘位置**：实测 Cursor `3.33.23` 的 `<daemon-root>/sessions/<sid>/meta.json` **不包含任何模型字段**；每个会话选定的模型与 Max 开关以二进制 Protobuf（`AgentHostRequestedModel`: `1 model_id (string) | 2 max_mode (bool) | 3 parameters (repeated {1 id, 2 value})`）保存在 **`<daemon-root>/data.sqlite` 的 `cursorDiskKV["agentHostDaemon:requestedModel:<sid>"]`** 中。
   - **追发与新建模型恢复链**：追发消息前依次从 `ListSessions.requestedModel` → `<daemon-root>/data.sqlite` `agentHostDaemon:requestedModel:<sid>` → `Cursor/molten/prefs.json`（`/newChatModels/local` 或 `/lastUsedModels/local`）解析并回传 `modelId` + `requestedModel`，同时固定携带 `turnOptions: { hostFiresTurnHooks: true, enableAgentRetries: true }`。

### 5.2 工具级 Hook 的 `"headless"` 模型占位符陷阱（真机实证）

- 在 `daemon.cjs` 中，回合级钩子（`beforeSubmitPrompt` / `stop`）通过 `toBaseHookModelFields` 下发真实的 `model_id`（如 `"grok-4.7"`）与 `model_params`（如 `[{"id": "context", "value": "256k"}, {"id": "reasoning_effort", "value": "high"}, {"id": "fast", "value": "true"}]`）。
- **但对于工具级钩子（`preToolUse` / `postToolUse`）**，当该会话未挂载在当前活跃的前端渲染窗口中时（`!surfaceHook.windowRunsHooks()`，例如通过后台 RPC 新建/追发或当前未在窗口打开的会话），`daemon.cjs`（`surfaceHook` 上下文构造器）会硬编码返回占位符：
  ```js
  if (!surfaceHook.windowRunsHooks()) {
    return {
      conversation_id: sessionId,
      generation_id: options.context.args.rootSessionId,
      model: "headless",
      model_id: "headless",
      model_params: [],
    };
  }
  ```
- **防护不变量**：`session_info.rs` 在 `capture_hook` 与 `merge_runtime_report` 中**必须忽略大小写过滤 `"headless"` 哨兵值**，否则第 1 次工具调用就会把 `beforeSubmitPrompt` 和 `data.sqlite` 中的真实模型（如 `"grok-4.7"`）覆盖成 `"headless"`。

### 5.3 `session.sqlite` 同步落盘、后台守护与安全门禁加固要点

1. **`session.sqlite` 早于 `.jsonl` 的同步落盘保证**：`transcriptWriter` 写 `.jsonl` 为异步增量刷盘，`stop` hook 触发瞬间 `.jsonl` 末尾可能尚未包含刚结束的 assistant 文本；而 `<daemon-root>/sessions/<sid>/session.sqlite` 的 `cursorDiskKV`（`agentHost:prompt:<12位零填充序号>` 存 32 字节 SHA-256 摘要 → `agentKv:blob:<64位hex>` 存 JSON 消息体，支持 `text` 与 `input_text` 块）在 `stop` hook 之前已同步提交。`stop.rs`、`title.rs` 与 `cursor_bg.rs` 的 `molten_prompt_key_at_end` 均以 `session.sqlite` 作为兜底权威源。
2. **`AskHuman __bg` 多参数 `DirectArgv` 与 `inspect_job_state` TOCTOU 消除**：
   - 多参数调用（`AskHuman __bg start -- prog arg1 ...`）外层 Shell 已完成分词与去引号，必须经 `__shim --argv` 直接以 `Command::new` 执行（仅单字符串参数才进平台 Shell `-c`），严禁 `join(" ")` 二次喂给 Shell；
   - `inspect_job_state` 先读 `exit.json`，若未命中再调 `ps` 探活；当观察到 shim 进程已退出时，**必须二次复读 `exit.json`**（shim 在 `_exit` 前已完成 `exit.json` 原子重命名，根据 happens-before 关系可彻底消除 ~15ms `ps` 探活窗口内短任务结束被误报为 `state: killed` 的 TOCTOU 竞态）。
3. **AST 探活屏障与跨品牌共享守护进程安全门禁**：
   - `shell_safety.rs` 排除 `kill -0` / `-s 0` / `-n 0` / `-l` 等非终止信号清除未等待后台标记，并对 `trap <action> EXIT` 的 action 字符串递归做 AST 终止命令校验；
   - `detect.rs` 严格区分两类查询：单会话生命周期 PID 绑定跳过 `grok-agents` / `codex app-server` / `agy acp` 共享守护进程以防跨会话串味，而 `AskHuman away off` 安全门禁调用 `has_any_agent_ancestor_from_self()` 将上述共享守护进程全部纳入 Agent 祖先判定，防止 `env -i AskHuman away off` 绕过「Agent 内禁止关闭离开模式」不变量。
