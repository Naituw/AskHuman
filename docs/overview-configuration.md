# 配置结构概览

> 本文是 `docs/overview.md` 的专题补充，记录配置模型与读取边界。用户向说明见 `docs/wiki/`，字段真值以 `src-tauri/src/config.rs` 为准。

## 文件与兼容性

- 主配置文件为 `~/.askhuman/config.json`；新位置缺失时回退旧 `~/.humaninloop/config.json`。
- 配置缺字段时取默认值，未知字段忽略，文件缺失或损坏时回退完整默认配置。
- Unix 下配置目录收紧为 `0700`，配置文件收紧为 `0600`。

## 字段地图

- `cursorDesktop.endEscalationsWhileAway` 默认 `false`。Cursor 集成里的「离开时汇报后结束」
  开关让有效离开状态下带理由的升级留成一条[留言](specs/agent-notes.md)，立即返回结束回执，回来后在当前列表点「已收到」，也可以回复
  （「Agent 留言」总开关 `experimental.agentNotes` 关着时，它留成旧的「待阅汇报」卡，点「已阅」）。
  ⚡ 自动待办先执行。普通 ask 和 whats_next 共用此规则，详见
  [带理由升级 §9](specs/away-completion-guidance.md#9-cursor-离开升级转留言)。
- `cursorDesktop.suppressBackgroundCompletionFollowUp`：默认 `false`，字段名沿用；一个开关管 Cursor
  会话防护的四项能力：后台完成续跑拦截、Agents 窗口的运行中会话保护、停滞等待与重试、并行 Agent HTTP/2 连接隔离。
  macOS Cursor 的 CLI/MCP 自动集成有效时，由 Daemon 管理实验性的 Desktop 全局接入；逐窗口、逐守卫原生行为预检
  通过后才修改并报告 active，接入失败时显示 `partial`。有效能力独立保活，不改写
  `general.daemonLifecycle`；None 停止接入但保留偏好，终端 Cursor CLI 不在范围内。
- `cursorDesktop.launchPreference`：`terminal|desktop`，默认 `terminal`；新 Cursor 任务的运行位置。`desktop` 在 macOS 上经 Agents 窗口创建（实验）。偏好只决定两条路谁优先：首选路线不可用、另一条可用时双向自动改用另一条（与 Codex 对称，状态行说明原因）——所以只装了 Cursor Desktop、没有 CLI 也算「能启动」（`integrations/agent_start.rs` 的统一判定）；任务开始后不再改走另一条路径。
- `antigravityDesktop.launchPreference`：`terminal|desktop`，默认 `desktop`；新 Antigravity 任务先用哪条路：`desktop` 是 macOS 上经 App 的全局 sidecar 创建，`terminal` 是 `agy -i`。与 Cursor 同形：偏好只决定谁优先，静态检查选出可用的一条，创建时才暴露的失败（sidecar 建不起来、没上线）直接拒绝并说明原因，不静默换路（规格 `antigravity-deep-integration.md` §12.1）。
- `antigravityDesktop.manageSidecars`：默认 `false`；用户一次性允许 AskHuman 创建、改动和移除 App 路线需要的 sidecar，以及 Antigravity `config.json` 里启用它们的 `sidecars.askhuman-*` 条目（读-改-写，其余字节不动）。关掉它不会移除已有的 sidecar，要用设置页或 `AskHuman agents sidecars remove`。`agy` 路线不需要它；对空闲／已结束的 App 会话发消息（经 sidecar）也要它开着。
- `general`
  - `collaborationStyle`、`collaborationStyleCustomText` 作为默认协作风格。`agentCollaborationStyles` 按六类 Agent 保存 `style` 与 `customText`，缺省 / 空的 `style` 跟随默认，显式自定义使用单家正文。保存与各载体的应用见 [协作风格 §10](specs/collaboration-style.md#10-按-agent-设置协作风格)。
  - `theme`、`language`、`alwaysOnTop`、`appearAnimation`、`windowEffect`（`solid|blur|glass`；配置默认 `blur`，显式 `glass` 在 macOS 26 以下有效值自动解析为 `blur`）
  - `speechLanguage`、`speechShortcut`
  - `historyLimit`（默认 200）与 `popupSound`
  - `menuBarIcon`（`off|active|always`，默认 `always`，macOS/Linux/Windows 桌面；已有显式值保持不变；Dev / 隔离实例把 `always` 当 `active` 运行，见 [菜单栏 D16](specs/menu-bar-tray.md)）
  - `popupPrewarm`（默认 `true`，macOS/Linux/Windows 桌面）
  - `daemonLifecycle`（`activity|keepalive`，默认 `activity`，macOS/Linux/Windows）
  - `quickReplies`（`null` 或字符串数组，默认缺省 = `null`）：弹窗与手机「快捷回复」菜单里的预设。`null` = 从没编辑过，Daemon 在建请求时取出厂 5 条并跟随界面语言（`i18n.rs::quick_reply_factory`）；一旦在设置里编辑就存成用户自己的列表（可以是空数组 = 不要预设）。读取一律经 `sanitize_quick_replies`：去首尾空白、丢空行、每条最多 200 个字符、最多 10 条（`QUICK_REPLIES_MAX` / `QUICK_REPLY_MAX_CHARS`，前端 `settings/quickReplies.ts` 有同样的常量，改要两边一起改）；`save_settings` 落盘前也会再过一遍。每个请求在创建时把解出的列表放进 `AskRequest.quick_replies`（What's next、严格选择与没有菜单的卡片为空），手机从 `AskView.quickReplies` 读到的就是同一份，所以每台 Mac 各用各的配置、手机不编辑。设计见 `docs/specs/special-replies.md` D27
  - `away`（离开模式的桌面外观与推送节奏；模式本身不在配置里，在 `~/.askhuman/state/away.json`）：`capsule`（桌面胶囊，默认 `true`，仅 macOS 有效）、`welcomeBack`（回到电脑时的「欢迎回来」提醒，默认 `true`，仅 macOS）、`pushAfterSecs`（离开期间升级提问等 Mac 空闲多久才推到手机，默认 60，`0` = 立即，上限同 `alertAfterSecs`；取它与 iOS 渠道自己的 `alertAfterSecs` 的较小值，所以只会让推送更早、不会更晚；只在 iOS 渠道开启时有意义）
- `channels.popup`：`enabled`、`width`、`height`、`rememberSize`
- `channels.telegram`：`enabled`、`botToken`、`chatId`、`apiBaseUrl`
- `channels.dingding`：`enabled`、`clientId`、`clientSecret`、`userId`、普通提问/确认/权限卡片模板 ID，以及文本附件内联/转 docx 开关；Agent 任务输入复用普通提问模板
- `channels.feishu`：`enabled`、`appId`、`appSecret`、`openId`、`baseUrl`
- `channels.slack`：`enabled`、`botToken`、`appToken`、`userId`
- `channels.ios`（设置「通信渠道」Tab 的 iOS App 卡）：`enabled`、`host`、`port`（TLS，默认 8883）、`wsPort`（WSS，默认 8084）、`username`（只含字母数字，同时是话题命名空间 `ah/{username}/`）、`password`（进钥匙串）、`relayUrl`、`macName`（留空取电脑名）、`alertAfterSecs`（手机没在看某个提问时，Mac 键盘 / 鼠标空闲满多少秒才推送通知，默认 900，`0` = 立即，上限 86400；改它不会重连 broker）；隐藏的 `insecureLocal` 只给回环测试 broker 用（对非回环地址无效）。手机配对、关注集、推送句柄与流量计数不在 `AppConfig`，存于 `~/.askhuman/ios/`
- `channels.autoActivation`：IM 渠道按需发送，默认 `false`
- `channels.autoEndWatch`：切离活跃 IM 后自动结束该渠道 watch，默认 `true`，仅在 `autoActivation` 开启时生效
- `agentTasks.enabled`：是否允许从手机（iPhone App 的「新任务」）/ IM（`/new`）创建电脑端 Agent 任务（设置里叫「允许从手机 / IM 创建 Agent 任务」），默认 `false`；允许会强制 `daemonLifecycle=keepalive` 并同步 daemon 登录项。它是全局一项，设置里有两处入口，效果相同：每个已启用的远程渠道卡片（Telegram / 钉钉 / 飞书 / Slack / iOS App）底部的开关，以及「高级」Tab；`AskHuman setup` 向导（GUI 在远程回答之后有一屏确认页，只问允不允许，用一张渠道 → Agent 的示意图说明「允许后，你选的这些渠道就能远程创建这些 Agent 的任务」，不检查现在能不能启动；没配远程渠道也会出现，因为这项设置不属于任何渠道；文字版是同一个问题）也能允许（`docs/specs/onboarding.md` D25）。「能不能启动」只有一个判定（`integrations/agent_start.rs`）：Agent CLI 就绪，或 Codex 桌面 App / Cursor Agents 窗口路线可用；手机、IM 与「高级」页的就绪矩阵读它，向导不读。
- `agentTasks.permissionPrompt`：`ask|agent-default|yolo`，默认 `ask`
- `agentTasks.cursorMax.{policy, plan}`：Cursor Max 模式控制。`policy` 为 `enforce-off`（默认，创建任务时强制关闭 Max）或 `inherit`（沿用 Cursor 当前设置，不干预）；`plan` 为 `auto`（默认，读 Cursor 的本地数据判断）、`legacy` 或 `token-based`（新计划无 Max，全部隐藏且不干预）；每次启动读取，改后立即生效
- `experimental.enabled`：显示实验区，默认 `false`（当前实验区里是「Agent 留言」开关与 iCloud 待办同步卡；iOS 渠道不受它控制，2026-11-22 起它的卡片、`channel ios …`、`channel list` 与帮助都对所有人可用）
- `experimental.agentNotes`：Agent 留言（`AskHuman --async`，MCP `ask` 的 `async: true`）的总开关，默认 `false`，设置「实验」页第一张卡「Agent 留言」。与 `experimental.enabled`（只管实验页显不显示）互相独立：显式写 `agentNotes: true` 而不开实验页也生效。关闭时 AskHuman 等于 v0.18.2：Agent 不会被告知有 `--async`、解析按未知选项拒绝它、Cursor 离开汇报用旧的「待阅汇报」卡、排队的插话不并进答案；只管创建，已有的留言照常显示与回复。CLI / MCP 读盘（`AppConfig::agent_notes_enabled()`，不碰钥匙串），Daemon 读热加载的快照；MCP 的工具目录在会话开始时固定，所以对 MCP 只影响之后新开的会话（规格 [agent-notes D24](specs/agent-notes.md)）
- `experimental.verticalQuestions`：多问题纵向同时显示全部问题，默认 `true`（设置「通用」Tab 可关回旧版一次一题；配置键沿用 `experimental.` 前缀）。2026-10-17 起出厂默认由关改为开：新配置与缺该字段的旧配置跟随新默认，已落盘的显式值（含 `false`）不迁移

## 读取入口

- `AppConfig::load()` 解析完整配置和系统钥匙串中的密钥；Daemon、IM 渠道、设置页密钥状态等确需凭据的路径使用它。
- `AppConfig::load_without_secrets()` 只读非密钥配置；语言、主题、历史上限、纯信息命令及窗口创建等路径使用它，避免无关操作触发钥匙串访问。
- `AppConfig::save()` 负责原子写入，并将受管密钥迁移或写入系统钥匙串；只持有非密钥配置的调用不会清空既有密钥。

密钥存储和 macOS 会话边界见 `docs/specs/secret-storage-keychain.md`。

Agent 任务的 workspace 索引独立存于 `~/.askhuman/agent-workspaces.json`，一次性启动记录存于
`~/.askhuman/state/agent-launches/`；二者都不是 `AppConfig`。

轻量界面状态（设置向导里用户明确跳过的域（及拒绝「手机任务」邀请的记录）与对「后台」做过选择的标记，即 `onboarding` 字段；
旧弹窗「配置 IM 渠道」小条的已关闭标记 `imTipDismissed` 只读保留、仍算「远程回答已跳过」）独立存于
`~/.askhuman/ui-state.json`（`src-tauri/src/uistate.rs`）：读失败视为默认、写失败静默，
与用户配置分离以免互相触发保存/迁移逻辑。向导的其余状态都从机器现状推导，不落盘
（`docs/specs/onboarding.md` §4）。
各 Agent 的 capability 偏好也不在 `AppConfig` 里，各自独立成文件：权限审批
`~/.askhuman/permission-preferences.json`、结束确认 `~/.askhuman/stop-preferences.json`、
接管 Claude 内置提问 `~/.askhuman/ask-question-preferences.json`（默认开，见
`docs/specs/claude-ask-user-question.md`）。它们与 `agents mode` 正交：偏好长期保存，
只有 CLI/MCP mode 才把对应 Hook 落到磁盘。
