# 需求：桌面端与 iOS 端新建会话时选择 Skill

> 状态：**已实现（2026-12-05，待桌面/真机走查）**（2026-12-05 起草并经用户三轮对齐 + P0 契约审计定稿，同日完成 P1–P4 全部实现与自动化门禁）。
> 关联计划：`docs/plans/task-skills.md`。
> 范围：桌面端新建任务（托盘 / 待办 ▶ / 控制台 ＋ 共用的 `NewTaskForm`）与 iOS 端新建任务（`NewTaskSheet`），覆盖全部 6 家可启动 Agent（Claude Code、Codex、Cursor、Antigravity、Pi、Grok）。
> 暂不包含：桌面端 Fork 窗口、IM `/new`、会话插话 / 空闲续聊。

---

## 1. 背景与目标

在 Agent CLI 中，用户习惯输入 `/` 快速筛选并选用项目或个人 Skill（如 `/codex-lead`、`/ios-testflight`、`/review`）。本需求把这一体验带到桌面端与 iOS 端的新建会话表单中，并解决三个跨端工程问题：

1. **按「工作区 + Agent + 实际启动路线」准确发现可用 Skill**（项目级、用户级、插件级、内置/系统级，以及旧版 `.claude/commands/*.md`、`.cursor/commands/*.md`）；
2. **统一前端交互，后端按 9 条启动路线准确投递**：UI 统一使用 `/` 触发补全 + 快捷按钮 + 结构化 Chip；启动时由共享 Rust 层翻译为各路线生效的格式，并自动处理「选待办 + 选 Skill」顺序与干净标题；
3. **跨端兼容与隐私不变量**：本地 IPC（`PROTOCOL_VERSION = 6`）与 iOS 线协议（`PROTO`）均不升版本号；本地绝对路径绝不离开 Mac。

---

## 2. 已确认决策（D1–D9）

| 编号 | 主题 | 结论 |
|---|---|---|
| **D1** | 交互形态与承载 | 输入框打 `/` 触发实时筛选补全 + 独立的 Skill 快捷按钮；选中后以**结构化 Chip（有序列表）**挂在任务上；启动时由后端按 Agent 翻译为对应调用语法，并自动排在 Todo 与补充文本之前（或按路线规则置于干净位置）。 |
| **D2** | 多选 Skill | 每次新建会话允许选多个 Skill（上限 8 个）。原生支持多 Skill 的路线全部走原生调用；仅原生展开首个斜线命令的路线（Claude / Pi），第 1 个走原生斜线展开，第 2 个起在正文末尾附 1 行极简读取提示，并在 UI 温和提示。 |
| **D3** | 桌面端表单布局 | 将桌面端 `NewTaskForm` 的「Agent」区块移到「任务」区块上方（与 iOS 对齐），并记住上次提交的 Agent（`localStorage` 键 `askhuman.task.last-agent`），打开即预选可用 Agent，可直接用 `/` 选 Skill。 |
| **D4** | 覆盖范围 | 桌面端新建任务（三入口共用 `NewTaskForm`）+ iOS 新建任务（`NewTaskSheet`），覆盖全部 6 家 Agent。Fork / IM `/new` / 插话续聊不在本期。 |
| **D5** | 发现范围 | 展示分组顺序：**项目 → 用户 → 插件 → 内置/系统**（内置项带「内置」标签，组内按名称排序）。过滤内部专用项（Grok 的 AskHuman 托管 `interaction-protocol`、`user-invocable: false`、Antigravity `disable-slash-command: true`）。保留 `disable-model-invocation: true`（正是供手动触发的 Skill）。兼容旧版单文件 `.claude/commands/*.md` 与 `.cursor/commands/*.md`。 |
| **D6** | 仅选 Skill 启动 | 允许不填任务文字也不选待办，仅凭已选 Skill 直接启动会话（类似 CLI 敲 `/review` 回车）。 |
| **D7** | 切换 Agent / 项目对账 | 切换 Agent 或项目时，按规范名与新目录对账：仍可用的保留；不可用的留在 Chip 区标为「当前不可用」（阻止启动，点 `×` 移除），不静默丢失。加载中或加载失败保持 `checking` 态，仅在权威成功返回后才标 `unavailable`。 |
| **D8** | 非原生展开路线（P0 确认） | 上游入口不自动展开初始文本 `/` 的三条路线（Antigravity Desktop `agentapi`、Cursor Desktop、Cursor CLI）统一采用「不内联 `SKILL.md` 正文 + 在正文末尾附 1 行极简读取提示 + 显式传干净标题」，并在 UI 如实提示，不做脆弱的私有内部 DOM/context hack。 |
| **D9** | 极简提示与标题保护（P0 确认） | 绝不把 `SKILL.md` 正文塞进 prompt；所有指引性读取提示一律放**正文末尾 1 行**，保证第一行始终是用户的真实任务（或原生 `/first <正文>`），且 Antigravity Desktop / Cursor Desktop 显式把用户正文（仅 Skill 时取 `/name`）作为会话标题传入。 |

---

## 3. P0 只读契约审计结论（2026-12-05，零计费、零会话）

| 路线 | 初始提示词斜线展开行为 | 归类（`deliveryMode`） | 证据来源 |
|---|---|---|---|
| **Codex Desktop** | 支持多个 `$name` 文本 + `turnStart.request.input` 结构化 `{"type":"skill","name","path"}` | `nativeMulti` | `codex app-server generate-json-schema` + `skills/list` 实测 56 ms |
| **Codex CLI** | 单参数 `-- PROMPT` 中多个 `$name` 原生展开 | `nativeMulti` | 本地 Codex `core-skills` 解析源码 |
| **Antigravity CLI (`agy -i`)** | `ParseLeading` 循环展开开头连续多个 `/a /b` | `nativeMulti` | 本机 `agy` 二进制反汇编验证 |
| **Grok CLI** | 单条提示词支持多个 `/name`；`grok inspect --json` 隔离只读探针 < 200 ms（含 `userInvocable`、`source`、`projectTrusted`、`invocableAs`） | `nativeMulti` | `~/.grok/docs/user-guide/08-skills.md` + 空临时目录隔离 `--leader-socket` 探针 |
| **Claude Code CLI** | `Ww`/`fM` 仅展开开头单个 `/name`（首个空白切分）；**原生仅扫 `.claude/skills` 与 `.claude/commands`**（`.agents/skills` 仅作导入源） | `firstNativeRestGuided` | 本机 Claude Code 2.1.330 内嵌 JS |
| **Pi CLI** | `_expandSkillCommand` 严格按首个字面 ASCII 空格 `indexOf(" ")` 切分开头单个 `/skill:<name>` | `firstNativeRestGuided` | 本机 Pi 0.84.2 `agent-session.js:953` |
| **Antigravity Desktop (`agentapi`)** | `agentapi new-conversation -- PROMPT` 构造纯文本 `TextOrScopeItem_Text`，服务端 `hydrateSlashCommands` 跳过纯文本 | `guidedAll` | 本机 Antigravity 2.32.1 `language_server` 与 `agentapi --help` |
| **Cursor Desktop** | `createAgent(text, env, options)` 按纯文本提交，不解析 `/` | `guidedAll` | 本机 Cursor 3.30.14 `workbench.glass.main.js` 只读审计 |
| **Cursor CLI** | TUI 挂载竞态：初始位置参数在 `loadCommands` 异步完成前即以 `registry = null` 提交，不展开 `/` | `guidedAll` | 本机 `cursor-agent` 2026.11.22 `8587.index.js` 只读审计 |

---

## 4. 共享 Rust 契约（`src-tauri/src/agents/skill_catalog/`）

### 4.1 公共数据结构与 Tauri JSON 形态

```ts
// 桌面端 Tauri 命令: new_task_skills(workspace: string, kind: AgentKind, forceReload?: boolean)
export type SkillScope = "project" | "user" | "plugin" | "builtin";
export type SkillDeliveryMode = "nativeMulti" | "firstNativeRestGuided" | "guidedAll";

export interface TaskSkillItem {
  name: string;               // 规范名，用于选择、对账、提交与 Chip 显示
  displayName?: string | null; // 与 name 不同时的展示名（如 Codex interface.displayName）
  description?: string | null; // 截断至 ≤ 160 字符的单行简介
  scope: SkillScope;
}

export interface TaskSkillsResult {
  skills: TaskSkillItem[];
  deliveryMode: SkillDeliveryMode;
  truncated: boolean;
}
```

- **Tauri 启动命令 `new_task_launch`**：新增可选参数 `skills?: string[]`（有序规范名数组，空数组或省略等同无 Skill）。
- **错误码**：启动前后端按当前 `(kind, workspace, route)` 重新解析全部 `skills`，任意项不可用即拒绝并返回 `"skillUnavailable"`（不开终端、不建桌面会话、不出队 Todo）。

### 4.2 6 家 Agent 发现规则与去重

所有磁盘扫描共享以下安全边界：允许跟随 symlink 并用 canonical 目录集合防环；最大深度 4；单根最多 1,000 目录；单文件最多读 64 KiB；单次最多输出 200 条（超限置 `truncated = true`）。先按各家真实覆盖优先级去重，再按 `Project → User → Plugin → Builtin`（组内按 `name` 忽略大小写升序）输出。

1. **Codex**：优先调 `codex app-server` 的 `skills/list`（`cwds: [actualCwd]`，`forceReload`），使用 `codex_desktop::catalog_runtime(route, cli_exe)` 对应的 `(executable, codex_home)`；仅保留 `enabled == true`。若 `app-server` 失败或无可执行文件，回退扫描 `<cwd..git_root>/.agents/skills`、`~/.agents/skills`、`<codex_home>/skills`（`.system` 归 `builtin`）。
2. **Claude Code**：扫描 `<cwd..git_root>/.claude/skills/*/SKILL.md`、`<cwd..git_root>/.claude/commands/**/*.md`、`<claude_root>/skills/*/SKILL.md`、`<claude_root>/commands/**/*.md`（**不扫 `.agents/skills`**）。优先级：User > Project，Skill > 同名 Command；过滤 `user-invocable: false`。
3. **Cursor**：扫描项目与用户的 `.cursor/skills`、`.agents/skills`、`.claude/skills`、`.codex/skills`、`.grok/skills` 与 `.cursor/commands/*.md`、`.claude/commands/*.md`，以及内置 `<cursor_root>/skills-cursor/*/SKILL.md`（排除点目录与纯 `alwaysApply: true` 规则）。过滤 AskHuman 托管的 `interaction-protocol` 与 `user-invocable: false`。
4. **Antigravity**：扫描项目 `<cwd..git_root>/.agents/skills`（及 `.agent` / `_agents` / `_agent`）、用户 `<gemini_root>/config/skills` 与 `~/.agents/skills`、内置 `<gemini_root>/antigravity-cli/builtin/skills`（过滤 `disable-slash-command: true` 与 `user-invocable: false`）。优先级：Project > User > Builtin。
5. **Pi**：扫描项目 `<cwd..git_root>/.pi/skills`（含根 `*.md` 与子目录 `SKILL.md`）、`<cwd..git_root>/.agents/skills/*/SKILL.md`；用户 `<pi_root>/skills`（含根 `*.md` 与子目录 `SKILL.md`）、`~/.agents/skills/*/SKILL.md`；以及 `settings.json` 中的本地 `skills` 路径。跳过无 `description` 项；同名先到先得（Project > User）。
6. **Grok**：优先在 `cwd` 执行 `grok inspect --json`（隔离临时 `--leader-socket` 或只读执行，超时 3s），读取 `skills[]`（保留 `userInvocable != false`、优先 `invocableAs` 作 `invoke_name`）；失败时回退扫描 `<cwd..git_root>/{.grok,.agents,.claude,.cursor}/{skills,commands}` 与用户目录。强制排除 AskHuman 托管的 `interaction-protocol`。

**缓存**：进程内按 `(kind, route, cwd)` 缓存 **60 秒**（单飞去重），`forceReload = true` 时绕过缓存并刷新。

### 4.3 提示词拼装与标题规则（D1 / D2 / D6 / D8 / D9）

设：
- `body` = 选中 Todo 时 `<todo原文>`（有补充则 `\n\n<补充>`）；否则 `<用户输入>`；可为空字符串（D6）。
- 用户正文长度校验继续仅对 `body` 强制 **≤ 3,000 Unicode 标量**；最终组合提示词受各路线容量上限保护（`LaunchRecord` 最终提示词上限放宽至 16,000 标量，用户正文仍为 3,000）。
- `MAX_SKILLS_PER_TASK = 8`。
- 指引附注格式（绝不内联 `SKILL.md` 正文）：
  - 单条次级或指引：`[Also read and follow skill: <name> ("<path>")]` 或 `[Read and follow skill: <name> ("<path>")]`
  - 多条：`[Read and follow skills: <name1> ("<path1>"), <name2> ("<path2>")]`

按 `deliveryMode` 拼装（**注意 Pi 空格 + 附件规则**）：

1. **`nativeMulti`**：
   - Codex：前缀为 `$name1 $name2`（无正文直接为 `$name1 $name2`，有正文为 `$name1 $name2\n\n<body>`；Codex Desktop 同时在 `turnStart.request.input` 追加 `{"type":"skill","name":...,"path":...}`）。
   - Antigravity CLI (`agy -i`) / Grok CLI：前缀为 `/invoke1 /invoke2`（无正文为 `/invoke1 /invoke2`，有正文为 `/invoke1 /invoke2 <body>`）。
2. **`firstNativeRestGuided`**（Claude Code / Pi）：
   - 首位 token：Claude 为 `/<name1>`，Pi 为 `/skill:<name1>`。
   - 若无次级 Skill 且无正文且无附件：`<token1>`。
   - 若有正文（或有次级 Skill / 附件）：`<token1> `（**必须单 ASCII 空格**）后接正文，末尾按需跟 `\n\n[Also read and follow skill(s): ...]`。
   - **Pi 仅 Skill + 附件特例**：若 `body` 为空但有附件，拼装在 `<token1>` 与附件说明之间插入单 ASCII 空格而非 `\n\n`，确保 Pi `_expandSkillCommand` 的 `indexOf(" ")` 准确命中。
3. **`guidedAll`**（Antigravity Desktop / Cursor Desktop / Cursor CLI）：
   - 有正文：`<body>\n\n[Read and follow skill(s): <name> ("<path>"), ...]`（**第一行永远是用户正文**）。
   - 仅 Skill 无正文：`Read and follow skill(s): <name> ("<path>"), ...`。
4. **干净会话标题**：
   - Antigravity Desktop（`CreateRequest.title`）与 Cursor Desktop（`Operation::Create.title`）：在存在已选 Skill 时，显式传入从 `body` 截取的标题（首行非空文本，≤ 80 字符）；若 `body` 为空（仅 Skill），传入 `/name1`（或 `/name1, /name2`）。

### 4.4 本地 IPC 与幂等重试

- 本地 IPC `PROTOCOL_VERSION` **保持 6 不变**。
- `codex_desktop::Operation::Create` 仅新增可选字段：
  ```rust
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub skills: Vec<CodexSkillInput>, // { name: String, path: String }
  ```
- 桌面 `pendingCreate`（`localStorage`）与 iOS `task_identity`：**仅在已选 Skill 非空时**把有序 `skills` 名称数组纳入重试身份键，空数组保持与旧版逐字节一致。

---

## 5. iOS 线协议与网关契约（不升 `PROTO`）

所有新增消息与字段均为向后兼容增量，跨语言夹具同步进 `ios/Fixtures/wire-v1/messages.json`：

1. **`Caps.taskSkills`**（`hello.ack`）：`bool`，默认 `false`，为 `false` 时不序列化；Swift `Caps` 自定义 `init(from:)` 缺键默认 `false`。旧 Mac 缺失时手机隐藏全部 Skill UI。
2. **`task.skills.get`**（Phone → Mac）：
   ```json
   { "reqId": "r1", "workspaceId": "w1", "agentKind": "codex", "forceReload": false }
   ```
   （`forceReload` 可选，默认 `false`。）
3. **`task.skills`**（Mac → Phone）：
   ```json
   {
     "reqId": "r1",
     "workspaceId": "w1",
     "agentKind": "codex",
     "status": "ok",
     "deliveryMode": "nativeMulti",
     "truncated": false,
     "skills": [
       { "name": "ios-testflight", "description": "Build and upload TestFlight...", "scope": "project" }
     ]
   }
   ```
   - `status`: `"ok" | "workspaceExpired" | "failed"`
   - `deliveryMode`: `"nativeMulti" | "firstNativeRestGuided" | "guidedAll"`
   - `SkillOption`: `{ name, displayName?, description?, scope }` —— **绝不包含本机路径**。
   - 单次响应上限 200 条、编码预算 64 KiB、简介截断至 160 字符。
4. **`task.create.skills`**（Phone → Mac）：
   ```json
   { ..., "skills": ["codex-lead", "ios-testflight"] }
   ```
   - `#[serde(default, skip_serializing_if = "Vec::is_empty")]`，空时不写出。
   - `Actor::on_task_create` 在 `text.is_empty() && todo_id.is_none() && skills.is_empty()` 时才拒收 `"empty"`；非空 `skills` 参与 `task_identity` 哈希；最多 8 项且拒绝控制字符 / NUL。
   - 缺失或过期返回 `task.status(stage="failed", reason="skillUnavailable" / "workspaceExpired")`。

---

## 6. 桌面端与 iOS 端 UI 规格

### 6.1 桌面端（`src/views/newtask/`）

- **布局顺序（D3）**：项目 → **Agent** → 模型/强度/Fast/Max/Cursor Max → 权限 → 任务（待办 + Skill Chip 栏 + `+ Skill` 按钮 + 输入框 + `/` 补全弹层 + 投递模式提示）。
- **Agent 记忆**：点击启动时记入 `localStorage["askhuman.task.last-agent"]`；首次 readiness 完成且未选 Agent 时恢复上次可用的 Agent，否则选第一个可用 Agent。
- **`useTaskSkills`**：监听 `(selectedProject, selectedKind)`，维护请求代际（`sequence`）防慢响应乱序；提供三态 Chip（`checking` / `available` / `unavailable`）、添加/移除/清空、强制刷新。
- **斜线 `/` 补全**：折叠光标 + 非 IME 组词（`!e.isComposing && e.keyCode !== 229`）+ 词边界（索引 0 或紧跟空白）+ 无空白 `<query>` 触发；支持 `↑/↓/Enter/Tab/Esc`，弹层打开时 `Enter` 选中 Skill 而非提交表单；选中后原地删除 `/<query>` 并保持焦点和光标位置，追加 Chip。
- **提示文案**：
  - `firstNativeRestGuided` 且已选 ≥2 个 Skill：温和提示「`<Agent>` 仅原生展开首个 Skill，其余将在末尾附简短读取提示」。
  - `guidedAll` 且已选 ≥1 个 Skill：温和提示「当前启动路线不支持原生展开斜线命令，将在末尾附简短读取提示」。
  - 存在 `unavailable` Chip：标红/橙，禁用启动按钮，提示先移除不可用项。

### 6.2 iOS 端（`ios/AskHuman/` + `AskHumanKit`）

- **`TaskComposer`**：新增有序 `selectedSkills: [String]`、对账状态计算（`checking` / `available` / `unavailable`）、`hasContent` / `canSubmit` / `draft` 适配仅 Skill 任务。
- **`NewTaskSheet`**：
  - 仅在 Mac 声明 `caps.taskSkills == true`（或已有遗留 Chip）时显示 Skill 区。
  - **入口 1（快捷按钮）**：Task 区块内「Add Skill」行/按钮，打开 `SkillPickerScreen`（`.searchable` 本地搜索 + Project / User / Plugin / Built-in 分组 + 多选勾号 + 刷新）。
  - **入口 2（`/` 实时补全）**：`CaretTextView` 增加 opt-in 回调汇报 `(utf16Range, hasMarkedText)`；非组词且词边界 `/<query>` 时在输入框紧邻区显示最多 5 条匹配候选（+ 查看全部），点选通过 `UITextView` 原生 UTF-16 范围替换掉 `/<query>`，不打断输入法与 emoji 偏移。
  - **Chip 展示**：流式排布已选 `/name ×`，三态视觉，底部按 `deliveryMode` 显示温和提示；`TaskProgressScreen` 展示已选 Skill 摘要。

---

## 7. 验收标准

1. Rust 后端全套单测（6 家发现、symlink/环保护、frontmatter 折叠文本、优先级去重、内部 Skill 过滤、9 条路线 prompt 拼装、Pi 空格+附件、3000 字边界、Codex `UserInput::Skill`、重试回执）+ `cargo clippy -D warnings` 全绿。
2. 桌面前端 Vitest 单测 + `vue-tsc` 全绿。
3. iOS 跨语言 `wire-v1` 夹具在 Rust 与 Swift 双端同时通过；Rust Gateway 测试台全绿；`swift test` 全绿；iOS App 模拟器编译与 UI 测试通过。
4. 通过 `./scripts/install.sh` 装机验证，不触发任何真实计费会话或 Cursor 任务。
