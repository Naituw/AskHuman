# AskHuman 静默会话与父子树挂载使用指南

简体中文 | [English](./silent-sessions.en.md)

适用于任何外部编排器、自动化脚本或 Agent（`codex app-server`、Claude Code、Cursor、Grok、Pi、DeepSeek Harness、Antigravity），用于**彻底避免非交互子会话弹窗打扰人类**，同时可选将子会话缩进挂载到 AskHuman 桌面端与 iOS 控制台的父会话下方实时观测进度。

---

## 1. 对外接口（环境变量）

| 环境变量 | 取值 | 必填 | 作用 |
| --- | --- | --- | --- |
| `ASKHUMAN_SILENT` | `1` / `true` / `yes` / `on`（不区分大小写，忽略首尾空白） | 静默必填 | 显式静默当前会话的所有人类交互表面，同时保留生命周期上报 |
| `ASKHUMAN_PARENT_SESSION_ID` | 父会话在 AskHuman 中的 `session_id`（≤ 128 字符，无控制字符） | 可选 | 与 `ASKHUMAN_SILENT=1` 搭配，将当前会话作为只读子节点缩进挂载到指定父会话下 |
| `ASKHUMAN_SUB_LABEL` | 短标签文本（如 `worker`、`review`，自动清洗并截断至 64 字符） | 可选 | 显示在桌面端侧边栏标签与 iOS 会话行 Chip 上 |

> 这三个变量名均不含 `KEY` / `SECRET` / `TOKEN`，不会被 Codex 默认的 `shell_environment_policy` 裁剪。

---

## 2. 开启 `ASKHUMAN_SILENT=1` 后的各表面行为

| 表面 | 行为 |
| --- | --- |
| **协议注入（`SessionStart` hook）** | 不注入 AskHuman 强制交互协议与压缩恢复提示（Pi 扩展在压缩后仍会追加其自身的压缩恢复提醒）；同时在 `state/silent-sessions/` 写入按 `(agent, session_id)` 索引的静默 marker（14 天 TTL） |
| **MCP Server（`AskHuman mcp`）** | 若进程环境带 `ASKHUMAN_SILENT=1`，启动时 `tools/list` 为空（0 token）；若宿主裁剪了 MCP 子进程 env，调用期在可解析到会话绑定（Codex `_meta` 会话 ID 或 hook 绑定）时查 `state/silent-sessions/` marker 拦截并返回明确的禁止重试错误 |
| **CLI（`AskHuman`）** | `ask`、`--whats-next`、`--no-reply`、`--show-last`、`todo`（`help` 以外的所有子命令）、协作类 `agents list/read/wait/send/spawn/inbox/reply/adopt/detach/close/history/dock` 均直接拒绝（stderr 提示禁止重试，**exit 2**；关闭 Agent 留言开关时，`--no-reply` 会在到达静默守卫前因参数校验返回 **exit 1**）；`agents title` 静默跳过（exit 0） |
| **`Stop` 确认卡** | 不弹确认卡、不触发插话续轮（非 Antigravity 宿主输出 `{}`，Antigravity 输出空 stdout），但**保留 `TurnEnd` 上报**，让侧边栏状态正常从 `working` 切回 `idle` |
| **`PermissionRequest` / `AskUserQuestion` / 失败确认卡** | 全部静默跳过，不弹任何审批或失败卡片，交还宿主或父 Agent 处理 |
| **生命周期上报（`__agent-hook`）** | **保留上报**（不轮询插话、不做 Cursor 命令改写/handback、不改标题），使子会话在桌面端 / iOS 可观测 |

### 优先级与安全边界

- **优先级最高**：不受用户设置的 `AskHuman agents delegated codex on` 影响，也不依赖 `agentCollaboration.enabled` 开关。
- **只读挂树，绝不越权**：通过 `ASKHUMAN_PARENT_SESSION_ID` 挂载只写 `parentSessionId` + `silent=true`，**不会**自动设置 `supervisorSessionId`——不走监督收件箱、不阻塞父会话 `Stop`、父会话退出时也绝不会升级弹人，且拒绝被 `adopt`。
- **交互式恢复**：如果事后人类在普通 TUI（未设 `ASKHUMAN_SILENT`）里 `resume` 了某个持久化线程，非 `compact` 的 `SessionStart` 会自动清除静默 marker，恢复正常 AskHuman 交互。

---

## 3. 外部使用配方

### 配方 A：`codex app-server` 子会话 + 父子树实时观测（推荐混合模式）

保留 Codex hooks 让子会话挂进父会话下方展示实时状态与活动轨，同时关闭 AskHuman MCP（不拉起 MCP 进程、0 token、避免双控制面冲突）：

```bash
ASKHUMAN_SILENT=1 \
ASKHUMAN_PARENT_SESSION_ID="<parent-session-id>" \
ASKHUMAN_SUB_LABEL="worker" \
codex app-server --stdio \
  -c 'mcp_servers.askhuman={command="false",enabled=false}'
```

配套 JSON-RPC（`thread/start`）建议：

```json
{
  "id": 1,
  "method": "thread/start",
  "params": {
    "cwd": "/path/to/repo",
    "approvalPolicy": "never",
    "ephemeral": true,
    "developerInstructions": "You are a non-interactive child session managed by a parent agent. Do not invoke AskHuman; return questions or results directly to the parent."
  }
}
```

- **关于 `mcp_servers.askhuman={command="false",enabled=false}`**：不要只传 `-c mcp_servers.askhuman.enabled=false`——在未配置 `[mcp_servers.askhuman]` 的机器（如 CLI 模式）上会触发 Codex 报 `invalid transport in mcp_servers.askhuman` 导致启动失败；带上占位 `command="false"` 在已配/未配两种环境都可正常启动，且保留用户的其他 MCP server。
- **关于 `ephemeral`**：
  - `true`：仅看侧边栏实时状态与活动轨，不在 `~/.codex/sessions` 留历史文件；
  - `false`：持久化线程，在侧边栏点开子会话后可查看控制台读取器加载的近期对话记录（上限 2 MiB / 2,000 条事件）并支持 `thread/resume`。

### 配方 B：`codex app-server` 完全隐身（连侧边栏也不显示）

在配方 A 的启动参数里额外加上 `--disable hooks`（无需传 `ASKHUMAN_PARENT_SESSION_ID`）：

```bash
ASKHUMAN_SILENT=1 \
codex app-server --stdio \
  --disable hooks \
  -c 'mcp_servers.askhuman={command="false",enabled=false}'
```

### 配方 C：其他 Agent CLI / 自动化脚本静默运行

```bash
# 仅静默（不挂父节点）
ASKHUMAN_SILENT=1 <agent-command> ...

# 静默并挂到指定父会话下观测
ASKHUMAN_SILENT=1 \
ASKHUMAN_PARENT_SESSION_ID="<parent-session-id>" \
ASKHUMAN_SUB_LABEL="review" \
<agent-command> ...
```

---

## 4. 版本与能力探测（`AskHuman --capabilities`）

外部编排器或 Wrapper 在启动子代理前，可通过轻量级只读命令 `AskHuman --capabilities` 探测当前安装的 AskHuman 是否支持静默会话（纯内存返回 JSON，不连 Daemon、不读 Keychain、耗时毫秒级、不受 `ASKHUMAN_SILENT=1` 拦截）：

```bash
AskHuman --capabilities
```

支持时返回 `exit 0` 及 JSON：

```json
{
  "version": "0.23.1",
  "features": {
    "silentSession": {
      "env": "ASKHUMAN_SILENT",
      "parentSessionIdEnv": "ASKHUMAN_PARENT_SESSION_ID",
      "subLabelEnv": "ASKHUMAN_SUB_LABEL",
      "retainsLifecycle": true
    }
  }
}
```

> 必须使用带 `--` 前缀的 `--capabilities`：所有老版本 AskHuman 遇到未知 `--flag` 会立刻报错并 `exit 1`，**100% 不会弹窗或连接 Daemon**。

### 推荐的外部自动降级判断

1. `AskHuman` 不在 `PATH`：未安装 AskHuman，无需特殊处理。
2. 执行 `AskHuman --capabilities`，若 `exit 0` 且 JSON 中 `features.silentSession` 为真：使用**配方 A（混合观测模式）**——保留 hooks + 设 `ASKHUMAN_SILENT=1` + 可选 `ASKHUMAN_PARENT_SESSION_ID` / `ASKHUMAN_SUB_LABEL` + 禁用 AskHuman MCP。
3. 否则（不支持静默模式的老版本 AskHuman）：自动降级为**配方 B（纯隐身模式）**——额外传 `--disable hooks` + 禁用 AskHuman MCP，可避免 hooks 与 MCP 触发弹窗（但老版本 CLI 尚无静默守卫，无法拦截子会话通过 Shell 直接调用 `AskHuman` 命令，仍需配合提示词约束）。

---

## 5. 常见边界说明

- **父 ID 找不到 / 成环**：Daemon 会忽略挂树（或桌面侧边栏退化到顶层展示），不影响 `ASKHUMAN_SILENT=1` 的静默效果。同一宿主上的跨项目子会话仍可挂在父会话下方，并显示子会话自身的工作目录。
- **单传 `ASKHUMAN_PARENT_SESSION_ID` 而不设 `ASKHUMAN_SILENT=1`**：不会触发静默挂树（避免干扰 `agents spawn` 的 `PendingSpawn` 监督血缘绑定，也防止绕过协作授权）。
- **如何获取父会话 ID**：父会话自身若为 Codex 可读 `CODEX_THREAD_ID`、Claude 可读 `CLAUDE_CODE_SESSION_ID` 等，或由外部编排器在启动父会话时记录 / 通过 `AskHuman agents list --json` 获取。
