# 设计规格：消息中超宽代码块、文本块、表格与 Mermaid 的阅读体验优化

> 状态：**已实现（2026-12-05，桌面 P1–P2 与 iOS P3–P4 均已完成、经独立评审修复并通过测试与构建验证）**
> 覆盖端：Desktop（弹窗 / 历史完整支持；确认卡、Agent 控制台等无右侧栏界面自动继承原位优化）+ iOS（`WebMarkdown` 与原生 `MarkdownView` 回落）
> 关联既有：`docs/specs/popup-attachment-preview-panel.md`（同窗右侧预览栏与 `previewWidth`）、`docs/specs/message-annotations.md`（消息附注坐标系）、`docs/specs/popup-find-scopes.md`（页内查找）、`docs/specs/ios-web-markdown.md`（iOS 网页正文与 CSP / 附注）、`docs/specs/ios-large-screen.md`（iPad / iPhone Duo 大屏 720pt 限宽与旋转）

---

## 1. 背景与目标

AskHuman 的消息阅读列天然偏窄（桌面弹窗默认宽 `560px`，正文可用约 `500px`；iPhone 竖屏正文约 `320–370pt`），而 Agent 发来的消息经常包含四类宽内容：

1. **引用文档片段 / 纯文本围栏块**（无语言标记或 `text` / `markdown` / `log` 等）：目前强制 `white-space: pre` 不换行，一整段 150+ 字被截断在右边界，极难阅读。
2. **宽代码块 / ASCII 框图 / 目录树**：不能破坏对齐，但缺少溢出提示与宽屏查看入口，长块底部滚动条不可见。
3. **多列宽表格**：桌面端单元格缺少宽限导致窄列压扁或整体失控；iOS `WebMarkdown` 将整张表锁死在 `max-width: 34em`，5–6 列以上仍被压扁；iOS 原生回落无单元格上限。
4. **宽 Mermaid 图表**：原位缩放触及 12px 下限后只能在小框内横向拖动。

**总体策略**：**「原位素净更好读 + 一键复用现有宽看通道」**——不破坏默认窄窗的紧凑阅读习惯，也不引入杂乱的视觉装饰。

**非目标**：

- 不修改任何线协议与持久化配置（`PROTOCOL_VERSION`、iOS 线协议 `PROTO`、`config.json` 均不变）。
- 不修改现有右侧预览栏的默认宽度（`700px`）与 `channels.popup.previewWidth` 记忆规则。
- 不在展开视图（桌面右栏 / iOS 全屏）中支持直接写消息附注；写附注保留在原消息正文。
- 不为没有右侧栏的桌面界面（确认卡、Agent 控制台等）另造第二套桌面模态浮层。
- 不涉及 IM 渠道（飞书 / 钉钉 / Slack / Telegram）的平台卡片渲染。

---

## 2. 已确认设计决策表

| 编号 | 决策项 | 结论 | 来源 |
|---|---|---|---|
| W1 | 覆盖范围 | Desktop（弹窗 + 历史完整能力；无右栏的 Markdown 界面仅享原位优化）+ iOS（`WebMarkdown` 与原生 `MarkdownView` 回落）；宽 Mermaid 图表纳入同一「展开」入口 | 用户定（第 1、3 轮） |
| W2 | 代码 / 文本块默认换行 | **智能默认换行**：纯文本 / 文档引用 / 日志类围栏块且非对齐框图默认开启软换行；明确编程语言块与 ASCII 框图 / 目录树 / 多列对齐文本默认保持不换行；每块支持一键切换 | 用户定（第 2 轮） |
| W3 | 顶栏显现策略 | **按需素净顶栏**：不溢出且未触发换行的短代码块 / 窄表格保持现有极简外观（无顶栏，仅保留原有复制图标）；仅超宽或触发了自动换行的块显示极简素色顶栏（左仅语言名/尺寸或留空，右为纯文字/图标按钮，**绝不使用彩色 indicator 标签**） | 用户定（第 2、3 轮） |
| W4 | 表格默认形态 | Desktop 与 iOS **统一默认「表格形态」**（修列宽上限/下限 + 长路径断词 + 固定首列），右上角提供一键切「卡片视图」与「展开」 | 用户定（第 2、3 轮） |
| W5 | Desktop 展开宽看 | **复用现有「同窗右侧预览栏」**，完全继承 `channels.popup.previewWidth`（默认 `700px`、弹窗拖宽照常记忆、历史窗口沿用只读规则），不改既有窗口几何规则；与附件 / 本地文件链接共用导航返回栈与 `Esc` / `×` 关闭 | 用户定（第 2、3 轮） |
| W6 | iOS 展开宽看 | **原生全屏阅读器（`fullScreenCover`）**：支持双指缩放 + 2D 平移；仅在打开阅读器时**临时解锁 iPhone 横屏**（支持旋转与一键切横屏，关闭自动恢复竖屏）；iPad 与 iPhone Duo 展开内屏突破 `720pt` 限宽铺满整屏 | 用户定（第 3 轮） |
| W7 | 附注与只读边界 | 展开视图（桌面右栏 & iOS 全屏）定位为**只读宽看 + 自由选字复制**（桌面右栏支持 `⌘F` 页内查找）；写消息附注仍在原消息正文进行，避免双份 DOM 同步复杂度 | 用户定（第 3 轮） |
| W8 | 无右栏桌面界面 | 确认卡（Confirm）、Agent 控制台、设置发布说明、Markdown 附件预览等无右侧栏的界面自动继承原位优化（智能换行 + 表格列宽 / 卡片切换），不另造第二套桌面模态浮层 | 用户定（第 3 轮） |

---

## 3. 原位阅读设计（Desktop + iOS 共用规则）

### 3.1 代码块与文本块（`<pre><code>`）

#### 智能默认换行判定（纯函数，TS 与 Swift 保持同一套规则）

判定某个围栏块 / 缩进块默认是否开启软换行（`defaultWrap`）：

1. **语言白名单**（满足才进入文本判定；其它任何明确语言如 `rust` / `ts` / `swift` / `json` / `yaml` / `diff` / `sh` / `sql` 等一律 `false`）：
   - 空语言（无 info string），或小写后属于：`text`、`txt`、`plain`、`plaintext`、`markdown`、`md`、`log`、`output`、`prompt`、`quote`、`note`、`doc`。
2. **对齐敏感内容排除**（命中任意一条即判为 `false`，保持原始对齐不换行）：
   - **盒绘 / 树状字符**：包含 Unicode 盒绘或流程图符号（`[┌┐└┘├┤┬┴┼─│═║╔╗╚╝╠╣╦╩╬╭╮╰╯]` 或目录树连接符 `├──` / `└──`）。
   - **ASCII 边框**：存在 ≥ 2 行以 `+---+`、`+===+` 或成对 `| ... |` 构成的表格/框图结构。
   - **多列空格对齐**：存在 ≥ 3 行在同一纵向列附近出现内部连续 ≥ 3 个空格（如 `NAME   STATUS   AGE` 终端表格）。
3. **其余情况** → `defaultWrap = true`（如 Agent 引用的文档段落、长报错说明、长 prompt 文本）。
4. **字号与字体**：软换行状态保持等宽字体（`var(--font-mono)`，`white-space: pre-wrap; overflow-wrap: anywhere; word-break: break-word`），避免切换「换行」开关时出现字体跳变。

#### 按需素净顶栏与溢出检测

- 渲染完成后（及 `ResizeObserver` 监听容器宽度变化时）检查每个 `.code-block`：
  - **是否超宽**：测量未换行时的内容宽是否大于容器可用宽（`scrollWidth > clientWidth + 1`）。
  - 若**既不超宽，也未因长行触发自动换行** → 隐藏顶栏，保持现有无边框/悬浮单复制按钮的极简样式。
  - 若**超宽**或**因长行触发了自动换行** → 显示单行素色顶栏（高度 `28px`，极浅底色 + hairline 底边）：
    - 左侧：语言名（如 `rust` / `text`，无语言则留空）。
    - 右侧：纯文字/图标按钮 `换行`（开启时用中性浅灰高亮，不用高饱和色）、`⤢`（展开；无右栏桌面界面隐藏此按钮）、`复制`。
  - 块较高时（如超过可视区高度），顶栏 `position: sticky; top: 0;` 保证滚动到块中部仍可一键操作。
- **横向溢出视觉提示**：当 `<pre>` 处于不换行且可横向滚动状态时，根据 `scrollLeft` 在右侧（未滚到底）与左侧（已向右滚）叠加轻量渐变淡出遮罩（`pointer-events: none`）。

---

### 3.2 表格（`<table>`）

#### 原位列宽与断词修复

- Desktop 与 iOS `WebMarkdown` 统一采用外层容器结构：
  `<div class="table-block"><div class="table-bar" data-find-skip>...</div><div class="table-scroll"><table>...</table></div></div>`
- **解除原有布局缺陷**：
  - Desktop：移除 `table { display: block }`，将 `overflow-x: auto` 上移到 `.table-scroll`，让 `thead` 与 `first-child` 的 `position: sticky` 正常工作。
  - iOS `WebMarkdown`：移除 `table { max-width: 34em }` 总宽死锁，改为单列限宽。
  - iOS 原生 `MarkdownTableView`：给单元格增加合理最大宽（如 `240pt`）并开启自然换行。
- **单元格尺寸约束**：
  - 最小列宽：`min-width: 68px`（iOS `4.5em`），防止窄列被压成单字竖排。
  - 最大列宽：Desktop `max-width: 240px`，iOS `max-width: 16em`，避免单个长描述格把整表拉到极宽。
  - 长路径 / 长标识符：`td code, th code, td a` 启用 `overflow-wrap: anywhere`，允许在超宽时自然折行而不撑破列宽。
- **固定首列（Sticky First Column）**：
  - 仅在表格**发生横向溢出**、列数 `≥ 3` 且首列宽度 ≤ 容器宽度的 `35%` 时启用首列 `position: sticky; left: 0;`（避免超宽首列占满滚动视口）。
  - 向右滚动时，首列右侧显示 `1px` 分割阴影。
- **按需素净顶栏**：
  - 不溢出的窄表（如 2 列简表）不显示顶栏，保持现有极简外观。
  - 发生横向溢出的宽表显示单行素色顶栏：左侧静默显示 `N 列 × M 行`；右侧按钮 `卡片`（切卡片视图）、`⤢`（展开）、`复制`（复制为 Markdown 表格）。

#### 卡片视图（零 DOM 复制，100% 兼容附注与查找）

- **关键技术不变量**：`src/lib/annotations.ts` 与 `src/lib/findInDom.ts` 按文档顺序拼接所有非跳过文本节点计算字符坐标。若为了卡片视图复制一份 DOM，会破坏附注偏移或造成重复命中。
- **实现方式（纯 CSS 响应式变形）**：
  - 渲染 `<table>` 时，为每个 `<tbody> td` 写入 `data-col-label="<对应表头纯文本>"` 属性（属性不产生文本节点）。
  - 切换为卡片视图（给 `.table-block` 加 `.is-card` 类）时，纯 CSS 将 `thead` 视觉隐藏、每个 `tr` 渲染为独立圆角卡片、每个 `td` 以 `td::before { content: attr(data-col-label); }` 显示左列字段名，右侧保留原 `td` 节点。
  - 结果：**DOM 文本节点零增删、字符偏移完全不变**；已有紫色附注高亮、划词加附注、`⌘F` 查找在表格视图与卡片视图间无缝切换。

---

### 3.3 Mermaid 图表

- 保持现有原位渲染、安全沙箱（Desktop `sandbox=""` iframe；iOS `securityLevel: 'strict'`）和 `12px` 最小可见字号缩放下限不变。
- 将右上角按钮组与宽块风格对齐（去除多余视觉噪音）：新增 `⤢`（展开）按钮，与 `源码 / 图表`、`复制` 并列，点击进入右侧预览栏（Desktop）或全屏阅读器（iOS）。

---

## 4. Desktop「展开宽看」设计（复用右侧预览栏）

### 4.1 窗口几何与状态复用（零破坏）

- 完全复用 `popup_preview` / `popup_inbox_geometry` 的右侧预览栏通道：
  - 默认宽度仍为 `700px`（`channels.popup.previewWidth`），用户拉宽 / 调分隔线后按既有 `rememberSize` 规则记忆；打开宽块直接继承当前记忆宽度。
  - 历史窗口沿用既有规则（只读 `previewWidth`，不回写设置）。
  - 关闭右侧栏（`Esc` 或 `×`）照常恢复展开前窗口位置与宽度。

### 4.2 与附件 / 本地文件链接共用面板

- 在前端 `useAttachmentPanelContext` / `AttachmentPreviewPanel` 中扩展一种面板内容项 `inlineBlock`（不涉及后端文件系统读取，不经过 `attachment_owner` 文件授权）：
  - `kind: "code" | "table" | "mermaid"`
  - `id`: 当前请求内的块唯一键（`block:<seg>:<index>`）
  - `title`: 顶栏标题（如 `Rust 代码` / `文本片段` / `表格 · 5 列 × 4 行` / `Mermaid 图表`）
  - 载荷：原文 / HTML / Mermaid 源文 + 当前换行或卡片状态
- **返回栈**：若用户先打开了附件或本地文件链接，再点击左侧消息中的某张表格 `⤢` 展开，顶部显示 `‹ 返回` 按钮，点返回可回到刚才的附件；点击同一块的 `⤢` 再次切换则关闭或聚焦。
- **选中联动**：左侧正文中正在右侧栏展开的块显示 `.is-active` 蓝色细外框（与激活的本地文件链接视觉一致），方便扫视上下文。
- **切换请求 / 切历史条目**：沿用现有预览面板生命周期（弹窗各请求独立保留阅读状态或切换时同步更新，历史切换条目先收起）。

### 4.3 右侧栏内工具与交互

- **代码 / 文本块**：顶栏提供 `换行`、`🔍 查找`（复用现有 `attachment` 查找范围）、`复制`、`×`。
- **表格**：顶栏提供 `卡片 / 表格` 切换、`🔍 查找`、`复制`、`×`；在右侧栏更宽的画布上，若表仍超宽，保留固定首列 + 固定表头。
- **Mermaid 图表**：复用类似 `AttachmentImagePreview` 的缩放控制条（`-` / `缩放%` / `+` / `适应宽`）与拖拽平移，顶栏保留 `源码`、`复制`、`×`；继续使用同一 `sandbox=""` iframe 隔离。

---

## 5. iOS「展开宽看」设计（全屏阅读器 + 临时横屏）

### 5.1 触发与脚本通信

- **WebMarkdown**：点击块顶栏 `⤢` 按钮后，通过新增的显式脚本消息 `expand` 将块元数据与内容发给 Swift（白名单新增 `expand`，保持 `ios-web-markdown.md` W6 的零外网 / CSP 锁死 / 无特权约束）。
- **原生 `MarkdownView` 回落**：`CodeBlock` 与 `MarkdownTableView` 同样接入智能换行、表格单元格上限、卡片切换与 `⤢` 全屏阅读入口，保证 WebContent 不可用或超出 4 槽位时体验不退化。

### 5.2 全屏阅读器（`WideBlockViewer`，`fullScreenCover`）

- **交互画布**：基于 `UIScrollView` 包装（或可缩放容器），支持 **0.5×–3.0× 双指缩放**、双击在「适应宽度 ↔ 100%」间切换、流畅的 **2D 自由平移**，完全脱离外层消息列表的纵向滚动与右滑返回手势冲突。
- **iPhone 临时横屏解锁**：
  - 保持主 App 竖屏锁定（`ios/project.yml` 的 `UISupportedInterfaceOrientations` 维持竖屏）。
  - 弹出 `WideBlockViewer` 时，通过 `AppDelegate.supportedInterfaceOrientationsFor` 临时放开 `.allButUpsideDown`；顶部工具栏提供**一键横 / 竖屏切换按钮**（调用 `UIWindowScene.requestGeometryUpdate`）。
  - 关闭阅读器时立即恢复 `.portrait`，并请求几何切回竖屏，不影响原消息页布局与草稿。
- **iPad & iPhone Duo 展开内屏**：
  - 全屏阅读器不受详情页 `720pt` 居中限宽约束，铺满整个可用窗口宽度，天然支持四向旋转与分屏缩放。
- **顶栏控件**：静默标题 + 模式按钮（代码块：`换行`；表格：`表格 / 卡片` 分段；Mermaid：`图表 / 源码` + `适应宽`）+ 横屏旋转按钮（仅 iPhone）+ `复制` + `完成`。

---

## 6. 不变量与边界检查清单

1. **附注坐标不变性**：所有新增的 `.blk-bar` / `.table-bar` 必须带 `data-find-skip`；卡片视图采用纯 CSS + `data-col-label` 实现，不复制文本节点。
2. **页内查找（`⌘F`）**：顶栏按钮不进入匹配；卡片视图与软换行状态下查找高亮与跳转正常；桌面右侧栏展开的块支持 `attachment` 查找范围。
3. **无障碍（VoiceOver / 键盘）**：所有图标按钮带本地化 `aria-label` / `accessibilityLabel`；切换按钮带 `aria-pressed`；桌面端 `Esc` 关闭右侧栏，焦点回落安全。
4. **性能**：仅在容器宽度或内容变更时经 `ResizeObserver` 批量测量溢出状态；短消息无额外重排负担；iOS 全屏阅读器按需创建、关闭即释放，不增加常驻 WebContent 进程数。
5. **线协议与持久化**：**零协议改动**（不改 `PROTOCOL_VERSION`，不改 iOS 线协议 `PROTO`，不新增 `config.json` 字段）。

---

## 7. 建议实施分期

- **P1 · 共用基础与桌面原位**：智能换行纯函数 + 桌面 `markdown.ts` / `controls.css` / `MarkdownContent.vue`（按需素净顶栏、表格列宽与固定首列、纯 CSS 卡片视图、溢出淡出），附注 / 查找回归测试。
- **P2 · 桌面右侧预览栏集成**：`AttachmentPreviewPanel` 支持 `inlineBlock`（代码 / 表格 / Mermaid）+ 返回栈 + 左侧 `.is-active` 联动 + 弹窗 / 历史窗口验证。
- **P3 · iOS 原位优化**：同步 `WebMarkdown`（`render.js` / `style.css`）与原生 `MarkdownView.swift` 的智能换行、表格列宽、固定首列、纯 CSS 卡片视图与按需顶栏。
- **P4 · iOS 全屏阅读器与临时横屏**：`WideBlockViewer`（双指缩放 + 2D 平移 + iPhone 临时横屏切换 + Duo / iPad 全宽）及模拟器 / 真机验收。

---

## 8. 决策记录（2026-12-05，四轮讨论要点）

- **第 1 轮**：确定全端范围（Desktop 弹窗 / 历史 + iOS WebMarkdown 及原生回落）；明确「文本块」包含无语言或 `text/log/ascii` 围栏块（特别强调 Agent 引用文档片段不换行极难看），并顺带纳入宽 Mermaid 图表的展开能力；用户要求做选型视觉演示再拍板。
- **第 2 轮**：审阅 3 组对比图与交互原型后，选定「智能默认换行 + 顶部轻量栏 + 右缘淡出」、「表格列宽/断词/固定首列 + 一键切卡片/展开」、「Desktop 方案 D1 复用同窗右侧预览栏」；用户明确否决原型里的彩色 indicator 标签（「太乱了显得」），并确认沿用现有右侧栏默认 `700px` 与 `previewWidth` 记忆规则。
- **第 3 轮**：补定 iOS 采用 `fullScreenCover` 全屏阅读器 + 打开时临时解锁 iPhone 横屏 + 双指缩放与 2D 平移（Duo 展开 / iPad 突破 720pt 限宽）；确定「按需素净顶栏」（短块 / 窄表不加顶栏）；确定两端统一默认「表格形态」；确认附件返回栈、展开只读（附注留在原正文）以及无右栏桌面界面仅享原位优化。
- **第 4 轮**：审阅去彩色标签后的定稿视觉示意与完整规格，用户认可方案并要求正式落盘到主工作树的 `docs/specs/wide-markdown-blocks.md`（暂不写代码）。
