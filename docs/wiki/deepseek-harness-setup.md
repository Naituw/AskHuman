# DeepSeek Harness 集成

简体中文 | [English](./deepseek-harness-setup.en.md)

AskHuman 以**一个 DeepSeek Harness（`dsh`）插件**加上一段交互规则来集成它：使用同一个 dsh 主目录的宿主共用这个插件（实测范围见下文「平台与客户端范围」）。会话追踪、插话、权限审批、提问接管、从控制台发消息和新建任务都经由这个插件，它通过一个由 AskHuman 启动的桥接进程与 AskHuman 保持连接。
DeepSeek Harness 目前是预览版（`@deepseek-ai/dsh`）。
打开 **设置 → Agents → DeepSeek Harness**，从三种互斥模式中选择一种：

| 模式 | 行为 |
| --- | --- |
| **CLI**（推荐） | 安装插件与交互规则（让 Agent 调用 AskHuman 命令行），并把 bash 工具单次调用的超时上限放宽到 24 小时。 |
| **MCP** | 安装插件与交互规则，并为 dsh 的 MCP 客户端加一个 `askhuman` server（工具调用超时 24 小时）。 |
| **未集成** | 移除 AskHuman 托管的全部产物。 |

推荐 CLI 的原因是会话归属精确：命令行调用在 dsh 的会话环境里运行，带着所在会话的标识，AskHuman 能把提问准确归到那个会话。MCP 模式下 dsh 不会把宿主环境传给 MCP server，所以插件在每次调用 AskHuman 的 MCP 工具之前，通过一条旁路把会话登记给 AskHuman，同样能归属，只是多了一条链路。

也可以从命令行切换：

```bash
AskHuman agents mode dsh cli
AskHuman agents mode dsh mcp
AskHuman agents mode dsh none
AskHuman agents mode dsh
AskHuman agents update dsh
```

## AskHuman 写入的内容

产物都在 dsh 主目录（默认 `~/.dsh`）里，AskHuman 只改自己的部分：

| 文件 | 内容 |
| --- | --- |
| `AGENTS.md` | 一个受管区块，写入交互规则；区块以外的内容不会改动。 |
| `askhuman/plugin.mjs` | AskHuman 生成的插件，只在内容变化时重写。 |
| `cordis.patch.yml` | 本机补丁文件里的一个受管区块：插件的引用行；CLI 模式再加 bash 工具的 24 小时超时上限，MCP 模式再加 `askhuman` MCP 客户端行。 |

补丁文件是你的文件：区块以外的内容不会被改动。如果它的顶层不是块式列表、使用了 YAML 文档标记，或者区块之外已经有 id 为 `askhuman-plugin`、`askhuman-mcp`、`bash-sandbox` 的行，AskHuman 会报告冲突并保持原样，不会合并。

## 插件做什么

| 能力 | 默认 | 说明 |
| --- | --- | --- |
| 生命周期追踪 | 开 | 会话出现在 Agent 控制台，显示「工作中 / 空闲」与标题；可在设置页单独关闭。 |
| 权限审批 | 开 | dsh 的权限请求交给 AskHuman 作答（弹窗、手机或 IM）；AskHuman 未连接或无法作答时，dsh 照常自己询问。链上排在前面的插件可能先做出决定。 |
| 接管原生提问工具 | 开 | 模型使用 dsh 内置的提问工具时，改在 AskHuman 弹窗或 IM 里作答；关闭卡片会告知模型并允许它再次提问。dsh 带倒计时的提问以及它自己的审批提示仍留在 dsh 里。 |
| 结束／出错时确认 | 开 | 自然完成时询问继续还是结束，整轮出错时显示处理卡片；可在设置页关闭。 |
| 子 Agent 守卫 | 开 | dsh 的子 Agent 不会调用 AskHuman：它们会被告知自己是子 Agent，调用也会被拦下。 |
| 上下文恢复 | 开 | 会话被压缩后，在下一次请求里重新提醒模型遵守交互规则。 |
| 插话 | 随生命周期 | 在控制台、手机或 IM 里给「工作中」的会话发的消息，会在它下一次调用工具时送达：这一次调用被拦下，模型从拦截理由里读到你的话。 |
| 会话标题 | 开 | Agent 给会话命名（`AskHuman agents title`，或 MCP 的 `set_session_title`）后，已连接的宿主把标题写进 dsh 自己的会话列表：立即显示，重启后仍在。没有已连接的宿主时，标题只在 AskHuman 与终端里显示。在「设置 → Agents → 行为 → 会话标题」里关闭「在 Agent 自身界面里显示标题」即可停用。 |

CLI 模式下，bash 工具的超时上限放宽到 24 小时后，dsh 会拦下超时设置不足的 AskHuman 调用，并提示模型用 `timeoutMs: 86400000` 重试。dsh 的 shell 沙箱只允许写工作区，所以插件为每个会话额外登记一处可写目录：AskHuman 保存 `--show-last` 长文本的目录，这是命令行提问与 `--show-last` 在沙箱里需要的全部授权。`AskHuman todo add/done` 之类要写 AskHuman 状态目录的操作不在授权范围内，需要时由 dsh 自己的沙箱授权询问处理。

## 会话

- **Agent 控制台**：dsh 会话显示在 Agent 控制台与手机 App 里；子 Agent 的活动归属到发起它的会话。会话内容由插件镜像成 AskHuman 能读取的转录，保存在 AskHuman 状态目录的 `state/dsh/transcripts` 下，标题、历史和详情都来自它。
- **从控制台发消息**：会话「工作中」时按上面的插话方式送达；「空闲」或已结束时，AskHuman 请一个已连接的宿主把消息放进会话（已结束的会话会被恢复）。会话所属的宿主优先，其次是其它使用同一 dsh 主目录的宿主。附件以文件路径写在消息文本里。没有可用的宿主时消息不会发出，并给出原因。
- **已连接的宿主**：设置页「已连接的 DeepSeek Harness」列出每个宿主及它具备的能力（发消息、新建任务、列出模型、改会话标题）；缺哪一项只关掉那一项。

## 新建任务

Mac 的「新建任务」窗口、手机的「新建任务」和 IM 的 `/new` 与其它 Agent 一致。DeepSeek Harness 有两条路线，在 **设置 → Agents → DeepSeek Harness → 默认运行方式** 选择先用哪一条：

- **优先已运行的 DeepSeek Harness**（默认）：已连接的宿主自己创建任务，任务直接出现在它的界面里。目录还不是 dsh 项目时，AskHuman 会先把它登记为项目。
- **优先 dsh web（终端）**：AskHuman 打开系统终端运行 `dsh web`，待它就绪后在其中创建任务，同样能在 dsh 的界面里实时看到。

这只决定先试哪一条：不可用时会自动改用另一条；任务一旦开始创建就不会再换路线，遇到问题直接提示，不会自动绕过。同一个创建请求被重试时得到同一个会话，不会重复创建。

权限预设：「Agent 默认」交给宿主决定；YOLO 以 dsh 的完全访问预设（`danger-full-access`）启动任务。模型清单取自已连接宿主的模型目录；没有宿主连接时（例如只用终端路线），只有「默认」一项，等宿主连上后才会出现完整清单。

## 自定义 dsh 主目录

AskHuman 不读取环境变量 `DSH_HOME` 来决定安装位置。如果你用另一个 dsh 主目录运行，把它登记为额外配置目录，AskHuman 会像对待 `~/.dsh` 一样在那里安装并管理插件：

```bash
AskHuman agents profile add dsh <目录>
AskHuman agents profile list
```

## 能力探测，而不是版本绑定

插件在启动时探测 dsh 提供的能力（权限与提问钩子、会话恢复、任务创建、模型目录、沙箱授权等），缺哪一项就只关掉对应的那一项，其余照常工作，并在设置页与 `AskHuman doctor` 里说明缺什么。AskHuman 不把功能绑定到某个 dsh 版本：新版本探测下来可用，功能就保持开启。

## 平台与客户端范围

- 宿主契约（插件钩子、事件、会话恢复、MCP 客户端、沙箱授权）在 macOS 上用 DeepSeek Harness 0.2.2-rc.5 的 `dsh web` 观察并验证过。
- 桌面 App、`dsh headless`、Linux 与 Windows 沿用同一实现，尚未实测；本文不宣称它们已通过验收。
- 插件不保证每个 dsh 宿主都提供全部能力；请在实际使用的宿主里检查行为。

## 未支持能力

- 没有宿主在线时向会话发消息：需要至少一个加载了插件的宿主。
- 接管 dsh 带倒计时的提问与它自己的审批提示：它们仍留在 dsh 里。

## 安全切换模式与迁移

切换模式时，AskHuman 只改写自己的受管区块与插件文件；你自己的内容（补丁文件里的其它行、`AGENTS.md` 区块以外的文字）保持原样，遇到冲突的补丁行会停下并报告原因。多个文件不是一个原子事务。

如果切换报告更新中断或不完整，请检查错误里给出的状态，并显式重试目标模式：

```bash
AskHuman agents mode dsh cli
AskHuman agents mode dsh mcp
AskHuman agents mode dsh none
```

行为规格见 [DeepSeek Harness 集成规格](../specs/deepseek-harness-integration.md)。
