# Antigravity 集成

简体中文 | [English](./antigravity-setup.en.md)

AskHuman 可在 macOS、Linux 与 Windows 上集成 Antigravity：通过**一个 Antigravity 插件**提供交互规则与生命周期 hooks（Antigravity App 与 `agy` 命令行共用），并在 MCP 模式下把 `askhuman_mcp` server 写进全局 `~/.gemini/config/mcp_config.json`（避开 `agy` 冷启动时的插件策略门控，让首轮即具备 MCP 工具）。
打开 **设置 → Agents → Antigravity**，从三种互斥模式中选择一种：

| 模式 | 行为 |
| --- | --- |
| **MCP**（推荐） | 安装插件（规则与 hooks），并在全局 `~/.gemini/config/mcp_config.json` 注册 `askhuman_mcp` server。App 与 `agy` 都能用。 |
| **CLI** | 安装插件（让 Agent 调用 AskHuman 命令行的规则与 hooks），并移除全局 `askhuman_mcp` / 旧 `askhuman` 条目。Antigravity App 的默认沙箱可能挡住命令行调用，且 `agy` 的 `run_command` 会在 10 秒后将阻塞调用转入后台，所以不作为推荐。 |
| **未集成** | 移除 AskHuman 托管的插件与全局 `mcp_config.json` 中的 `askhuman_mcp`（及旧版 `askhuman`）条目，并清理更早版本留下的共享规则。 |

也可以从命令行切换：

```bash
AskHuman agents mode antigravity mcp
AskHuman agents mode antigravity cli
AskHuman agents mode antigravity none
AskHuman agents mode antigravity
AskHuman agents update antigravity
```

## 插件

插件目录是：

```text
~/.gemini/config/plugins/askhuman/
```

里面有 `plugin.json`、`rules/AGENTS.md`（交互规则）、`hooks.json`（生命周期开启时），以及 AskHuman 的所有权标记 `.askhuman-managed`。MCP server 定义放在全局 `~/.gemini/config/mcp_config.json`，不放在插件目录内。
放进这个目录后 Antigravity 会热加载，无需注册；`agy plugin list` 也能列出它。

- **生命周期追踪**：hooks 把 Antigravity 会话报给 AskHuman，会话会出现在 Agent 控制台，显示「工作中 / 空闲」和标题（取第一条用户请求）。可以在设置页单独关闭。
- **在 Antigravity 里停用插件**：Antigravity 会把停用写进自己的配置。停用后插件里的规则与 hooks 不会运行，而全局 `~/.gemini/config/mcp_config.json` 中的 `askhuman_mcp` 独立生效（如需移除 MCP，请在 AskHuman 中切换模式）。AskHuman 只读检测停用状态，并在设置页、`AskHuman agents`、`AskHuman doctor` 里提示「插件已在 Antigravity 中停用」；它不会改动 Antigravity 的配置。
- **只改 AskHuman 自己的文件**：插件文件只在内容变化时重写；用户改过的文件视为冲突，保持原样。全局 `mcp_config.json` 仅做最小化 JSONC 编辑，保留其它 server、注释与格式。重写文件不会重启运行中的 MCP server，也不会打断在途的提问；但 `mcp_config.json` 的改动要等 Antigravity 重启才作用于已运行的 server。

## 首次授权（MCP 模式，App 与 `agy`）

Antigravity 中 MCP 工具默认「询问」：

- **Antigravity App**：第一次调用 AskHuman 时会弹出原生提示，请选「始终允许」；也可以在 App 的 **Settings → Permissions → MCP tools** 里添加 `askhuman_mcp/*`（App 会将其保存为 `~/.gemini/config/config.json` 中的 `mcp(askhuman_mcp/*)`）。
- **`agy` CLI**：在交互界面运行 `/permissions` 放行，或在 `~/.gemini/antigravity-cli/settings.json` 的 `permissions.allow` 中添加 `"mcp(askhuman_mcp/*)"`（权限优先级为 `Deny > Ask > Allow`，`toolPermission: "strict"` 下仍会询问）。

AskHuman 只读检查这两处配置（绝不写入），未检测到放行时在设置页、`AskHuman agents` 与 `AskHuman doctor` 中提示这一步。

## CLI 模式与规则

规则要求 Agent 直接调用 AskHuman：

```bash
AskHuman "请确认下一步"
```

AskHuman 会自动从宿主注入的环境标记（`ANTIGRAVITY_CONVERSATION_ID` / `ANTIGRAVITY_AGENT`）识别 Antigravity 家族（`todo` / `away` / `--show-last` 等元数据命令另带 `agy` 进程树回退），无需额外前缀参数（为兼容旧版规则，CLI 仍继续接受 `--caller-agent antigravity`）。如果其它 Agent 的会话在继承了 Antigravity 环境变量的终端里运行，其它 Agent 家族标记仍优先，不会误判。

CLI 模式不安装超时 Hook。等待能力取决于所选 Antigravity 客户端提供的命令工具：在 `agy` 中，`run_command` 的同步等待上限为 10 秒，超时后阻塞中的 `AskHuman` 会自动转入后台任务并在人类回答后通过完成通知唤醒会话（异步让出或转入后台不代表人类已回答）。生成的提示词要求等待宿主完成通知而非轮询，仅在完成输出被截断或缺失时才回查任务日志或（在宿主提供时）`manage_task Action=status`；不会假定 IDE 或扩展使用相同的工具名、任务 ID、参数或超时控制。需要前台同步阻塞且避免多余推理轮时，请使用 MCP 模式。

## MCP 模式

全局 `~/.gemini/config/mcp_config.json` 中的 `askhuman_mcp` 条目（额外 `GEMINI_HOME` 目录写入 `<gemini_root>/config/mcp_config.json`）：

```json
{
  "mcpServers": {
    "askhuman_mcp": {
      "command": "/absolute/path/to/AskHuman",
      "args": ["mcp"],
      "timeoutSeconds": 86400,
      "tools": {
        "ask": {
          "eager": true,
          "background": "off"
        },
        "show_last": {
          "eager": true
        }
      }
    }
  }
}
```

server 名称沿用 `askhuman_mcp`，因此现有的 `mcp(askhuman_mcp/*)` 授权、sidecar 规则与工具名（`mcp_askhuman_mcp_*`）全部无缝兼容。将其注册在全局 `mcp_config.json` 中可避开 `agy` 启动阶段的 `[Plugin Policy]` 门控，使 MCP server 在进程冷启动后立即就绪、首轮即提供工具。`timeoutSeconds` 是 AskHuman server 的配置预算，也会影响连接与工具列表操作；它不代表 AskHuman 已验证过真实 24 小时的人类等待。`tools.ask` 声明 `eager: true` 与 `background: "off"`、`tools.show_last` 声明 `eager: true`，让高频提问与恢复工具可直接单轮前台同步调用，避免懒加载探索轮与 10 秒转后台，其余工具保持按需懒加载以节省上下文 token。

插件目录与全局 `mcp_config.json` 均拒绝覆盖符号链接（Windows 同时拒绝重解析点；Unix 上还会校验硬链接与当前用户所有权；若链接的 `mcp_config.json` 已声明完全一致的 `askhuman_mcp` 配置，则视为幂等无操作并保持原样），遇到需改动但受保护的文件时会报告冲突并保持原样；具体所有权与防链接校验实现见 [`antigravity_plugin.rs`](../../src-tauri/src/integrations/antigravity_plugin.rs)（插件目录）与 [`mcp_config.rs`](../../src-tauri/src/integrations/mcp_config.rs)（全局 MCP 配置）。

## 会话与历史

AskHuman 用 Antigravity 宿主给出的**根会话 ID** 区分会话：

- MCP 模式下，每次工具调用都带宿主注入的会话信息，`show_last` 与历史按会话作用域，子会话归到根会话。
- CLI 模式下，环境里的会话 ID 只作候选：提问与 `--whats-next` 会将其发给守护进程，仅在该会话已由生命周期 hook 登记为活会话时才采信；`AskHuman --show-last` 在 CLI 模式下当前总是拒绝项目级回退，恢复不了时请让人类重新确认此前问答。
- 带子 Agent 的任务只显示根会话一行：AskHuman 从父会话的记录里认出子 Agent，把它们的活动并进根会话；结束确认与插话也都对根会话生效。

## 结束确认、插话与 Watch

- **结束时确认**：默认开启，可在「设置 → Agents → Antigravity」或用 `AskHuman agents stop antigravity on|off` 切换。Agent 自然结束一轮时，AskHuman 弹出确认卡：继续（可附一段后续指令）或结束；出错、取消或 24 小时无人答复都按结束处理。带子 Agent 的任务要等整棵任务都结束后才问一次，子 Agent 自己不会弹卡。App 与 `agy` 通用；改这个开关会重写插件文件（规则文件随之重新生成）。
- **插话**：对工作中的会话（App 与 `agy`），在 Mac 控制台、托盘、手机或 IM 的 `/msg` 里发消息，会在 Agent 下一次调用模型之前送达；Agent 正在跑一个很长的工具调用时要等它结束。对空闲或已结束的 App 会话发消息，经 AskHuman 的 sidecar 送进原会话。运行在 Rex 终端里的 `agy` 会话也能收到：空闲时，AskHuman 把消息直接打进 `agy` 的输入框并回车，和你自己在终端里输入一样；输入框里已有你写到一半的草稿时不会发送（`agy` 没有暂存草稿的功能，不会覆盖它）。`agy` 在等后台命令或定时任务时，排队的插话要等它们结束才会被读到，所以这时来自控制台输入框、手机和 IM 的消息同样直接打进终端，打不进去才退回插话队列（会整体覆盖队列的 Mac 插话窗口仍然走队列）。不在 Rex 里的 `agy` 会话没有这条通道。
- **Watch**：手机与 Mac 控制台实时显示会话里的回复和工具步骤。部分模型带有「思考」文字，会显示成带标签的一段。

## 创建任务

Antigravity 也出现在新任务入口里（手机、IM `/new`、Mac 新任务窗口）。有两条路线，**设置 → Agents → Antigravity** 里的「默认运行方式」只决定先用哪一条，用不了时用另一条：

- **App**（仅 macOS）：任务在 Antigravity App 里创建并自动发送。App 没有「在指定文件夹里新建会话」的公开入口，所以 AskHuman 用 App 自己的 **sidecar** 机制：每个文件夹一个小帮手，登记在 `~/.gemini/config/sidecars/`，名字都以 `askhuman-` 开头，在 App 里显示为各自的项目。需要先在设置里**一次性允许「AskHuman 管理 Antigravity sidecar」**；没允许时会明确拒绝，不会偷偷创建。
- **agy（终端）**：打开系统终端，运行 `agy -i <任务>`。`agy` 只对你信任过的目录报告工作目录，没信任的目录里会话仍会出现，但不知道所在文件夹。

权限：

- **Agent 默认**（App 路线）：任务只能做该文件夹 sidecar 里已允许的操作——AskHuman 自己的工具，以及你在设置里为该文件夹添加的规则，其余自动拒绝。你在 Antigravity 里已有的授权不会被改动。
- **YOLO**：App 路线为该文件夹建一个名字带「YOLO」的宽授权 sidecar（命令、读写文件、联网与 MCP 都不再询问），设置页标为「宽授权」，可以一键移除；`agy` 路线加 `--dangerously-skip-permissions`。

管理 sidecar：设置页的 sidecar 列表（连接状态、规则、移除），或命令行：

```bash
AskHuman agents sidecars
AskHuman agents sidecars remove <id>
AskHuman agents sidecars remove --all
```

最多保留 20 个。Antigravity 里已经创建的会话由 Antigravity 管理，AskHuman 不会替你删除。任务入口里的模型清单就是 `agy models` 的列表（没装 `agy` 时只有 Flash Lite / Flash / Pro 三个别名）。

## 平台与客户端范围

- Antigravity 插件、生命周期 hooks、MCP server 与 `agy` 终端新建任务支持 macOS、Linux 与 Windows（Windows 插件目录为 `%USERPROFILE%\.gemini\config\plugins\askhuman\`，通过 `cmd /s /c` 执行 hook 命令，未刷新 `PATH` 时也会回退检测官方安装路径 `%LOCALAPPDATA%\agy\bin\agy.exe`）。
- 宿主契约（hooks 载荷、MCP 元数据、插件加载）已在 macOS（Antigravity App 2.32.1 与 `agy` 1.5.9）和 Windows 11（`agy` 1.6.0）上实测；Linux 沿用同一实现但尚未实测。本文不宣称已通过托管 CI、IDE、扩展验收。
- 插件不保证每个 Antigravity 客户端都会读取规则、提供命令工具或支持 MCP；请在实际使用的 App 或 `agy` 中检查行为。

## 未支持能力

Antigravity 目前没有以下 AskHuman 集成：

- 原生权限拦截
- 上下文恢复 Hook
- Fork
- Windows 与 Linux 上的 App 新建任务（sidecar 与 App 路线仅 macOS；Windows / Linux 默认走 `agy` 终端路线）

## 安全切换模式与迁移

切换模式或从旧版升级时，AskHuman 先校验插件所有权与全局 `mcp_config.json` 格式，再先发布全局 `~/.gemini/config/mcp_config.json`（写入 `askhuman_mcp` 并清理旧键 `askhuman`，CLI / 未集成模式则移除两者），随后再更新插件并退役旧插件内的 `plugins/askhuman/mcp_config.json`，最后清理更早版本留下的共享规则 `~/.gemini/config/rules/askhuman-antigravity.md`。因此升级期间任何时刻都不会出现 MCP 真空；若旧插件里的 `mcp_config.json` 或旧共享规则被你手动改过，AskHuman 会按严格所有权报告冲突并保留原文件。多个文件不是一个原子事务。

如果模式切换报告更新中断或不完整，请检查错误中给出的状态，并显式重试目标模式：

```bash
AskHuman agents mode antigravity mcp
AskHuman agents mode antigravity cli
AskHuman agents mode antigravity none
```

对于符号链接、被外部修改、内容或所有者与本实例账本不一致的文件，AskHuman 会拒绝覆盖。插件所有权与发布顺序契约见 [`antigravity_plugin.rs`](../../src-tauri/src/integrations/antigravity_plugin.rs)，运行时跨模块不变式（标题同步、统一消息路由与协作）见 [架构不变式](../architecture-invariants.md)。
