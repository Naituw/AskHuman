# 实施计划：桌面端与 iOS 端新建会话时选择 Skill

> 关联规格：[`docs/specs/task-skills.md`](../specs/task-skills.md)
> 执行工作区：主工作树（用户 2026-12-05 确认）
> 协作方式：`codex-lead` 编排，按无冲突文件边界并行分片，Lead 负责审校、去防御性冗余、文档同步与最终验收装机。

---

## 分期与并行波次

### P0：只读契约审计（已完成，2026-12-05）

- [x] `codex app-server skills/list` 只读探针（56 ms，21 条结果，涵盖 repo / user / plugin / `.system`）
- [x] 隔离临时目录 + `--leader-socket` 的 `grok inspect --json` 只读探针（< 200 ms）
- [x] 本机只读代码/二进制审计：Cursor Desktop / Cursor CLI / Antigravity Desktop (`agentapi`) / Antigravity CLI (`agy`) / Claude Code / Pi
- [x] 经 AskHuman 与用户确认 `guidedAll`（Antigravity Desktop / Cursor）末尾极简读取提示 + 干净标题方案（D8、D9）

### Wave 1（三路并行，文件零重叠）

- **P1 — Rust 共享后端（`src-tauri/`）**：
  - 抽取 `codex_desktop/models.rs` 的 `AppServer` 为可复用客户端，新增 `list_skills`（限行读上限）
  - 新增 `src-tauri/src/agents/skill_catalog/`：6 家发现器（Codex / Claude / Cursor / Antigravity / Pi / Grok）、YAML frontmatter 解析、60s 单飞缓存、提示词拼装 `compose_task_prompt`、标题提取
  - `codex_desktop/mod.rs`：`Operation::Create` 增量可选字段 `skills: Vec<CodexSkillInput>` + `control_request` 追加 `UserInput::Skill`
  - `integrations/agent_launch.rs`：`LaunchRecord` 最终提示词上限与用户正文 3,000 分离、Pi 空格+附件修复
  - `commands.rs` + `app/mod.rs`：注册 `new_task_skills`，扩展 `new_task_launch` 支持 `skills`、重校验、拼装与干净标题
  - `daemon/runtime/task_launch.rs`：`TaskSpec` 支持 `skills` 与干净标题
  - 门禁：`cargo test`（覆盖所有新模块与受影响模块）+ `cargo clippy -D warnings`

- **P2 — 桌面端 Vue UI（`src/`）**：
  - `src/lib/types.ts`、`src/lib/ipc.ts`：`TaskSkillItem`、`TaskSkillsResult`、`newTaskSkills`、`newTaskLaunch.skills`
  - 新增 `src/views/newtask/useTaskSkills.ts`、`src/views/newtask/slashQuery.ts`（光标词边界检测与替换纯函数）、`src/views/newtask/SkillPickerPopover.vue`
  - 改造 `src/views/newtask/NewTaskForm.vue`：Agent 移至任务上方 + `localStorage` 记忆、Chip 三态与移除、`+ Skill` 按钮、`/` 键盘补全（IME 安全）、温和提示、仅 Skill 启动、`pendingCreate` 仅非空时含 `skills`
  - `src/locales/zh-CN.ts`、`src/locales/en-US.ts`（或相应 locale 文件）中英双语文案
  - 门禁：`npx vitest run` + `npx vue-tsc --noEmit`

- **P3-Swift — iOS 线协议夹具与 `AskHumanKit`（`ios/Fixtures/` + `ios/Packages/AskHumanKit/`）**：
  - 更新 `ios/Fixtures/wire-v1/messages.json`（新增 `caps.taskSkills`、`task.skills.get`、`task.skills`、`task.create` 含 `skills` 与仅 Skill 样本）
  - `AHProtocol`：`Caps.taskSkills`、`TaskSkillsGet`、`TaskSkills`、`SkillOption`、`TaskCreate.skills`、消息注册表与夹具单测
  - `AHCore`：`EngineState` 缓存、`PhoneEngine+Tasks` 拉取与发送、`TaskComposer` 有序 Chip + 三态对账 + `hasContent`/`canSubmit`/`draft`、`AppStore+Agents`、`TaskDraft.skills`
  - `AHMock`：`MockBackend` 演示 Skill 数据与场景
  - 门禁：`swift test`（在 `ios/Packages/AskHumanKit`）

### Wave 2（两路并行，待 Wave 1 完成后启动）

- **P3-Rust — Mac iOS Gateway（`src-tauri/src/ios/` + `src-tauri/src/daemon/runtime/ios*.rs`）**：
  - `ios/wire.rs`：`Caps.task_skills`、`TaskSkillsGet`、`TaskSkills`、`SkillOption`、`TaskCreate.skills`、消息注册与 `wire-v1` 夹具同步验证
  - `ios/gateway/hostapi.rs`、`ios/gateway/tasks.rs`、`ios/gateway/mod.rs`：`on_task_skills_get`、`on_task_create`（允许仅 Skill、`task_identity` 仅非空时纳入 `skills`、校验上限与字符）
  - `daemon/runtime/ios_tasks.rs`、`daemon/runtime/ios.rs`：接入 `skill_catalog`、64 KiB 裁剪、启动重校验与拼装
  - 门禁：`cargo test ios::` + `cargo test daemon::runtime::ios` + `cargo clippy -D warnings`

- **P4 — iOS App SwiftUI 界面与 UI 测试（`ios/AskHuman/` + `ios/AskHumanUITests/` + `ios/project.yml`）**：
  - `CaretTextView.swift`：opt-in 任务编辑器 UTF-16 光标/组词回调与安全范围替换
  - 新增 `SkillPickerScreen.swift`（`.searchable` + 分组多选 + 刷新）与 `SkillSlashHelper.swift`
  - 更新 `NewTaskSheet.swift`（Chip 流式区 + `Add Skill` 入口 + `/` 实时候选条 + 温和提示 + 仅 Skill 启停）、`TaskProgressScreen.swift`、`TaskTexts.swift`、字符串目录
  - `xcodegen generate` + 模拟器构建 + 新增/相关 UI 测试

### Wave 3：Lead 审校、文档同步、全量门禁与装机（已完成，2026-12-05）

- [x] Lead 逐片审校代码与 `git status`（跳过主工作树并存的其它 Rex/设置未提交改动），补充三处打磨：桌面搜索纳入 `description` 关键词、Codex 优先 `interface.shortDescription` / `shortDescription`、Grok 过滤 `disabled: true`、Pi 仅选多 Skill 且无正文无附件时去掉多余空行
- [x] 同步 `docs/overview.md`（新增 `new_task_skills`）与 `docs/overview-ios.md`（`Caps.taskSkills`、`task.skills.get/task.skills`、`TaskCreate.skills` 与 `NewTaskSheet` / `CaretTextView` 交互）
- [x] 宿主机全量门禁通过：
  - 前端：`npx vitest run`（187 文件 / 3,044 测试全绿）+ `npx vue-tsc --noEmit`（0 错误）
  - Swift：`swift test --package-path ios/Packages/AskHumanKit`（全套件 0 失败，含 `AHProtocolTests`、`AHCoreTests`、`AHAppTests` 778 项与跨语言 `wire-v1` 夹具）
  - iOS App：`xcodegen generate` + `xcodebuild build-for-testing` + iPhone 16 Pro Max (iOS 18.5) 4 项新增 UI 测试与 3 项光标/组词回归测试全绿
  - Rust：`skill_catalog`、`ios::`、`codex_desktop`、`agent_launch`、`task_launch`、`invoke`、`new_task`、`daemon::server_impl::ios` 全套测试 + `cargo clippy --all-targets -- -D warnings` 全绿
- [x] 执行 `./scripts/install.sh` 装机并用新安装的 `AskHuman` 交付验收
