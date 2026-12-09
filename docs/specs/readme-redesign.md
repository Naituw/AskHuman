# 设计规格：README 重新设计（面向用户的产品介绍）

> 状态：**已定稿（2026-12-09）。** owner 在第 5 轮确认了带侧栏的宽图主图与整体方案；三份 README、四张主图、两处 wiki 引用、npm `description` 均已改完，按两个 commit 提交（见 §7），不推送。
> 范围：`README.md`、`README.zh-CN.md`、`packaging/npm/humaninloop/README.md`；联动 `docs/wiki/settings.md` / `settings.en.md` 里对 README 章节名的引用，以及 `packaging/npm/humaninloop/package.json` 的 `description`（随下次发版生效）。
> 外部引用（改结构时必须同步）：
> - `src-tauri/src/onboarding/text.rs`：向导文案「见 README『Install / 安装』」，因此章节名 `Install` / `安装` 保留。
> - `src/views/setup/TasksPage.vue`、`src/views/setup/brandBadges.ts`：Agent 的展示顺序「与 README 一致」：Cursor、Claude Code、Codex、Grok、Pi、Antigravity。
> - `src-tauri/src/attachment_preview.rs`：性能用例引用 `assets/overview.webp`，该文件不能删除或改名。
> - `docs/wiki/settings.md` / `settings.en.md` 链接根 README 的 `#文档` / `#documentation`；npm README 只链接根 README 本身（`#readme`），不依赖章节锚点。

---

## 1. 为什么重写

1. 叙事停在早期的「弹窗 + 4 个 IM」。v0.14 → v0.20 的能力（统一作答窗口、批注、HTML 预览、iPhone App、多 Mac 互联等）没有体现。
2. 结构是「使用手册」：5 步 Usage + CLI 参数 + Antigravity 大段细节 + 程序集成。读者要先学操作，才知道为什么要用。
3. 有事实问题：`docs/development.md` 的链接已失效（`9bd2376b` 修剪文档时删除）；npm README 写「仅 macOS / Linux」，实际已有 Windows x64；npm `description` 与 GitHub About 仍是早期口径。

---

## 2. 写作原则（来自 owner 反馈，优先级最高）

1. **交互优先，远程其次。** AskHuman 首先是 Agent 与人交互方式的升级：弹窗里的 Markdown 与内联图片渲染、网页 Preview、推荐答案、标注与附注等。其次才是随处作答（IM、手机、多 Mac 之间）。**不能宣传成远程控制工具**：很多用户会把 AskHuman 当成一个远程控制 App，要打破这种印象。但远程能力同样重要，应当写清楚，只是不作主打、不排在前面（第 3 轮 owner 澄清：说的是「首先」，不是「只有」）。
2. **简单、聚焦。** 让大多数用户一眼知道这是什么、好在哪。不要什么都往里放；技术细节全部留给 wiki。
3. **不防御。** 不在 README 里写版本号门槛（iOS 17+）、Beta / TestFlight 说明、自备 Broker、实验功能标注等；这些只出现在对应的接入指南里。
4. **视觉要精致。** 保留 banner 与原来的 overview 图；不用 Mermaid（太丑）；`history.webp` 不再使用。
5. **面向用户，不要技术化。** 隐私可以提，但只用面向用户的一两句话。
6. **文风冷静、专业。** 陈述式、说明书口吻；不用反问、口号、感叹和营销腔（第 2 轮对「不在电脑前？同一个问题也会……」样稿的反馈）。
7. **只写 Agent，不写 AI Agent。** 英文 `Agent` / `Agents` 首字母大写，与产品界面和 wiki 一致。

---

## 3. 设计决策表

| 编号 | 决策项 | 结论 | 状态 |
| --- | --- | --- | --- |
| R1 | 产品定位 | 交互方式的升级为主线；随处作答为第二层；不提「远程控制」 | 已定 |
| R2 | 一句话主张 | 候选 B 去掉「AI」：EN `A better way for Agents to ask — and for you to answer.` / 中 `让 Agent 更好地提问，让你更好地回答。` | 已定（第 2 轮） |
| R3 | 不写入 README 的内容 | 离开模式、待办自动衔接、协作风格、配置清理 / 可撤销、实验功能（iCloud 待办同步、Agent 留言、Cursor 会话防护、Cursor Agents 窗口路线）、各类版本 / Beta / 自备 Broker 说明 | 已定 |
| R4 | 隐私表述 | 一句话：发往 iPhone App 的内容端到端加密；不写技术细节 | 已定 |
| R5 | 进阶内容 | CLI 命令速查、程序集成、退出码收敛到文末约 30 行，不新增文档文件 | 已定 |
| R6 | 改动范围 | 两份根 README + npm README + wiki `settings` 两处章节引用 + npm `package.json` description；GitHub About 只给建议文案，由 owner 自己改 | 已定 |
| R7 | 配图 | 保留 `banner.jpg`、`overview.webp`（原理图）；不用 Mermaid；`history.webp`、`channels.webp`（旧 UI + 中文界面）从两份 README 移除并删除文件；主图见 §5 | 已定（第 3 轮） |
| R8 | 语言 | 英文 README 为主 + 简体中文镜像；中文按中文读者习惯重写，不直译 | 默认（未被异议） |
| R9 | 章节名 | 保留名为 `Install` / `安装` 的章节 | 默认（未被异议） |
| R10 | 失效链接 | 「参与开发」用最小构建命令 + `AGENTS.md` / `docs/architecture-invariants.md` 指引代替 `docs/development.md` | 默认（未被异议） |
| R11 | 大纲 | v2：首屏 → 亮点（交互）→ 随处作答 → 支持的 Agent → 安装 → 文档 → 进阶 → 参与开发 · License；iPhone App 不单列，不设 FAQ | 已定（第 2 轮） |
| R12 | 主图制作方式 | 真实窗口组件 + mock 后端，固定内容，可重复生成；不用隔离实例实拍 | 已定（第 3 轮） |
| R14 | 主图构图 | 宽图（约 1.5:1）：统一作答窗口，左侧栏是来自 6 个不同 Agent 的待答请求，选中其中一个（Claude Code），右侧是带图表与两处批注的消息和带推荐答案的提问。第 3 轮的窄长单窗口（约 0.7:1）被否决：「太窄并且长了，这里应该是一个比较宽的图」。为控制高度，主图不放表格、图表只留 p99 一组、提问只有两个选项（要放回表格，估计需把窗口加高到约 760，比例降到约 1.3:1） | 已定（第 4 轮提出，第 5 轮确认） |
| R13 | 收尾 | 删除无引用的 `assets/history.webp`；`src/prototype/readme-hero*` 纳入仓库，供界面改版后重拍 | 已定（第 3 轮）；提交已获同意（第 5 轮） |

---

## 4. 落地的结构

| # | 章节 | 内容 |
| --- | --- | --- |
| 1 | 首屏 | banner、语言切换、一句话主张、一段简介、主图（亮 / 暗两版，随 GitHub 主题切换） |
| 2 | `Highlights` / `亮点` | 4 条：富文本消息、结构化作答、批注、附件 |
| 3 | `Answer from anywhere` / `随处作答` | 两段话 + `overview.webp`：同一请求送到所有已开启的渠道，谁先答以谁为准；iPhone App 与聊天软件里还能看进展、给运行中的会话发消息、新建任务；多台 Mac 共用收件箱；发往 iPhone 的内容端到端加密 |
| 4 | `Supported Agents` / `支持的 Agent` | 一行：Cursor · Claude Code · Codex · Grok · Pi · Antigravity |
| 5 | `Install` / `安装` | `npm i -g askhuman` → `AskHuman setup` → 试问一句；平台与 Linux 前置依赖各一句 |
| 6 | `Documentation` / `文档` | wiki 链接清单（设置、环境变量、iPhone App、聊天软件、Antigravity） |
| 7 | `Advanced` / `进阶` | 命令速查、`--help` 三件套、npm 程序集成与退出码 |
| 8 | `Contributing` / `License` | 最小构建命令 + `AGENTS.md` / `docs/architecture-invariants.md` 指引 + MIT |

---

## 5. 主图与配图的制作方式

`docs/assets/` 里的截图全是中文界面 + 旧版 UI，不适合放进新 README，因此首屏主图重新制作：

- **来源**：仓库的 `src/prototype/` 页面在普通浏览器里渲染**真实的统一作答窗口**（`PopupInboxView`：左侧栏 + 右侧请求），后端用 `mockIPC` 提供 6 个来自不同 Agent 的请求（Claude Code 被选中，其余为 Codex、Cursor、Grok、Antigravity、Pi）。被选中的是一份 Agent 风格的汇报：行内代码、内联图表、推荐答案，以及两条用产品自己的批注层写下的批注。外层 `readme-hero.html` 画 macOS 窗口外框和背景，窗口内容放在 iframe 里（`readme-hero-inbox.html`），这样内容页拿到的是窗口大小的视口，与应用里一致。数据与文案在 `readmeHeroMock.ts`。这些文件只用于开发，不随产品发布（生产构建只有 `src/index.html` 一个入口）。
- **没有采用隔离实例实拍**（owner 已确认，R12）：真实 daemon + GUI 会碰 owner 的 daemon、Keychain 与 Agent 配置，内容也无法固定、无法同时出中英文与亮暗四张。代价是窗口外框是页面里模拟的 macOS 窗口。
- **产物**：`assets/hero-{en,zh}-{light,dark}.webp`，每张 2208×1472、无损；README 里按 900 px 宽显示，用 `<picture>` 随访问者的亮 / 暗主题切换。这些文件走 Git LFS（`.gitattributes`），所以 npm README 引用图片要用 `media.githubusercontent.com/media/...`，`raw.githubusercontent.com` 只会返回 LFS 指针文本。
- **更新方法**（界面改版后重拍）：
  1. `pnpm dev`，打开 `http://localhost:5180/prototype/readme-hero.html?lang=<en|zh>&theme=<light|dark>`（窗口默认 1000×640，可用 `w=`、`h=` 调整；`scene=idle` 不写批注）。
  2. 视口设为 2x 设备像素比（宽高至少放得下 1104×736），对 `.rh-stage` 元素截图。
  3. `cwebp -lossless -z 9 in.png -o assets/hero-<lang>-<theme>.webp`。

---

## 6. 校验

- 用 GitHub 的 Markdown 渲染接口 + `github-markdown-css` 本地预览中英文 README，逐段检查版式（亮 / 暗两种主题下的主图、代码块不横向溢出）。
- 两份 README 与 wiki 里所有相对链接、图片路径均存在。
- `pnpm run typecheck`、`pnpm test` 通过；没有脚本或测试依赖 README 内容。

---

## 7. 收尾与后续

1. 第 3、4 轮反馈（「随处作答」补回的一句、带侧栏宽图的主图）已在第 5 轮由 owner 确认定稿。
2. 提交（第 5 轮 owner 选择拆成两个 commit，不推送）：先 `chore(prototype)`（`src/prototype/` 下的 7 个文件：`readme-hero.html`、`readme-hero-main.ts`、`readme-hero-inbox.html`、`readme-hero-inbox-main.ts`、`readme-hero.css`、`ReadmeHeroFrame.vue`、`readmeHeroMock.ts`），再 `docs(readme)`（README、wiki、npm、主图、设计文档、删除两张旧图）。图片走 Git LFS，推送前确认 `git lfs` 可用。
3. npm 页面的 README 与 `description` 随下次发版生效；发版后检查 npm 页面首图（`media.githubusercontent.com` 地址）能正常显示。
4. GitHub About 建议文案（仅提供文案，由 owner 自己改）：
   - 现状：Description `Human-in-the-loop tool for answering questions from AI agents.`，无 Topics。
   - Description：`A better way for Agents to ask — and for you to answer.`
   - Topics：`human-in-the-loop`、`ai-agents`、`mcp`、`claude-code`、`cursor`、`codex`、`tauri`、`rust`、`cli`
